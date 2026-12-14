//! JSON 文档池与请求代际。
//!
//! 大文档只在 `json_parse` / `json_doc_put` 时通过 IPC 传一次，后续查询/校验/对比/
//! 转换/表格/修复都只传 `docId`。文档池同时缓存已解析的 `Value`，避免每次操作重复解析。
//!
//! 每个命令通道维护一个 generation：新请求会覆盖旧请求的返回值；`spawn_blocking`
//! 任务本身无法被强制中断，但过期结果不会回传给前端。

use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

/// 最多保留的文档数（超出按 LRU 淘汰）。
pub const MAX_DOCS: usize = 8;
/// 文档池总字节上限；单个超限文档仍会保留，但会清掉其它文档。
pub const MAX_TOTAL_BYTES: usize = 96 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct JsonDoc {
    pub id: String,
    pub text: Arc<str>,
    pub value: Arc<Value>,
    pub mode: String,
    pub bytes: usize,
    pub nodes: usize,
    pub last_used: u64,
}

#[derive(Default)]
pub struct JsonDocs {
    sequence: u64,
    clock: u64,
    total_bytes: usize,
    docs: HashMap<String, JsonDoc>,
}

impl JsonDocs {
    pub fn insert(
        &mut self,
        text: Arc<str>,
        value: Arc<Value>,
        mode: String,
        nodes: usize,
    ) -> String {
        self.sequence += 1;
        self.clock += 1;
        let id = format!("doc-{:x}-{:x}", self.sequence, self.clock);
        let bytes = text.len();
        let doc = JsonDoc {
            id: id.clone(),
            text,
            value,
            mode,
            bytes,
            nodes,
            last_used: self.clock,
        };
        if let Some(previous) = self.docs.insert(id.clone(), doc) {
            self.total_bytes = self.total_bytes.saturating_sub(previous.bytes);
        }
        self.total_bytes += bytes;
        self.evict(&id);
        id
    }

    pub fn get(&mut self, id: &str) -> Option<JsonDoc> {
        self.clock += 1;
        let clock = self.clock;
        let doc = self.docs.get_mut(id)?;
        doc.last_used = clock;
        Some(doc.clone())
    }

    pub fn remove(&mut self, id: &str) -> bool {
        match self.docs.remove(id) {
            Some(doc) => {
                self.total_bytes = self.total_bytes.saturating_sub(doc.bytes);
                true
            }
            None => false,
        }
    }

    pub fn len(&self) -> usize {
        self.docs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    fn evict(&mut self, keep: &str) {
        while self.docs.len() > MAX_DOCS || self.total_bytes > MAX_TOTAL_BYTES {
            let Some(oldest) = self
                .docs
                .values()
                .filter(|doc| doc.id != keep)
                .min_by_key(|doc| doc.last_used)
                .map(|doc| doc.id.clone())
            else {
                break;
            };
            self.remove(&oldest);
        }
    }
}

#[derive(Default)]
pub struct JsonRuns {
    next: u64,
    latest: HashMap<String, u64>,
}

impl JsonRuns {
    /// 开始一次请求：返回全局递增的 generation，并把它记为通道最新。
    pub fn begin(&mut self, channel: &str, requested: Option<u64>) -> u64 {
        let requested = requested.unwrap_or(0);
        self.next = self.next.saturating_add(1).max(requested);
        let generation = self.next;
        self.latest.insert(channel.to_string(), generation);
        generation
    }

    pub fn is_current(&self, channel: &str, generation: u64) -> bool {
        self.latest.get(channel).copied() == Some(generation)
    }

    pub fn current(&self, channel: &str) -> u64 {
        self.latest.get(channel).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn doc(text: &str, nodes: usize) -> (Arc<str>, Arc<Value>, String, usize) {
        (
            Arc::from(text),
            Arc::new(json!({ "text": text })),
            "json".to_string(),
            nodes,
        )
    }

    #[test]
    fn pool_round_trip_and_lru_eviction() {
        let mut docs = JsonDocs::default();
        let mut ids = Vec::new();
        for index in 0..MAX_DOCS + 2 {
            let (text, value, mode, nodes) = doc(&format!("{{\"i\":{index}}}"), 2);
            ids.push(docs.insert(text, value, mode, nodes));
        }
        assert_eq!(docs.len(), MAX_DOCS);
        assert!(docs.get(&ids[0]).is_none(), "最旧文档应被淘汰");
        assert!(docs.get(ids.last().unwrap()).is_some());
    }

    #[test]
    fn pool_remove_releases_bytes() {
        let mut docs = JsonDocs::default();
        let (text, value, mode, nodes) = doc("{\"a\":1}", 2);
        let id = docs.insert(text, value, mode, nodes);
        assert_eq!(docs.total_bytes(), 7);
        assert!(docs.remove(&id));
        assert_eq!(docs.total_bytes(), 0);
        assert!(!docs.remove(&id));
    }

    #[test]
    fn generation_supersedes_old_requests() {
        let mut runs = JsonRuns::default();
        let first = runs.begin("query", None);
        assert!(runs.is_current("query", first));
        let second = runs.begin("query", None);
        assert!(second > first);
        assert!(!runs.is_current("query", first));
        assert!(runs.is_current("query", second));
        // 通道之间互不影响
        let other = runs.begin("table", None);
        assert!(runs.is_current("query", second));
        assert!(runs.is_current("table", other));
        // 前端传入更大的 generation 时采用它
        assert_eq!(runs.begin("query", Some(999)), 999);
    }
}
