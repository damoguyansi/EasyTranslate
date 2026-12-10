//! 翻译服务（纯逻辑）：Edge 翻译接口的请求构造、响应解析与 LRU 缓存。
//! 网络请求由 app 层用 reqwest 完成，这里保证可单测、可复用。

use crate::error::{CoreError, CoreResult};
use lru::LruCache;
use serde::Serialize;
use serde_json::Value;
use std::num::NonZeroUsize;
use std::sync::Mutex;

pub const ENDPOINT: &str = "https://edge.microsoft.com/translate/translatetext";
pub const USER_AGENT: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36 Edg/134.0.0.0";
pub const MAX_CHARS: usize = 5000;
pub const CACHE_LIMIT: usize = 200;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Translation {
    pub text: String,
    pub detected: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TranslateRequest {
    pub text: String,
    pub from: String,
    pub to: String,
}

/// 校验并规范化翻译请求（空文本直接返回空结果）。
pub fn prepare(text: &str, from: &str, to: &str) -> CoreResult<Option<TranslateRequest>> {
    let source = text.trim();
    if source.is_empty() {
        return Ok(None);
    }
    if source.chars().count() > MAX_CHARS {
        return Err(CoreError::too_long("文本过长（最多 5000 字）"));
    }
    Ok(Some(TranslateRequest {
        text: source.to_string(),
        from: from.trim().to_string(),
        to: if to.trim().is_empty() {
            "zh-Hans".to_string()
        } else {
            to.trim().to_string()
        },
    }))
}

/// 构造请求 URL：`from` 为空或 `auto` 时不带 `from` 参数（由服务端检测）。
pub fn build_url(from: &str, to: &str) -> String {
    let mut params = vec![
        ("to", to.to_string()),
        ("isEnterpriseClient", "false".to_string()),
    ];
    if !from.is_empty() && from != "auto" {
        params.insert(0, ("from", from.to_string()));
    }
    let query = params
        .iter()
        .map(|(k, v)| format!("{}={}", k, crate::codec::url_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{ENDPOINT}?{query}")
}

pub fn build_body(text: &str) -> String {
    serde_json::to_string(&[text]).unwrap_or_else(|_| "[]".to_string())
}

/// 解析接口返回：`[{detectedLanguage:{language}, translations:[{text}]}]`
pub fn parse_response(data: &Value, fallback_from: &str) -> Translation {
    let item = data.as_array().and_then(|a| a.first());
    let text = item
        .and_then(|i| i.get("translations"))
        .and_then(|t| t.get(0))
        .and_then(|t| t.get("text"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let detected = item
        .and_then(|i| i.get("detectedLanguage"))
        .and_then(|d| d.get("language"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| fallback_from.to_string());
    Translation { text, detected }
}

/// HTTP 状态码 → 中文文案。
pub fn status_error(status: u16) -> CoreError {
    CoreError::new("http", format!("翻译服务异常（{status}）"))
}

pub fn timeout_error() -> CoreError {
    CoreError::timeout("请求超时，请检查网络")
}

pub fn network_error() -> CoreError {
    CoreError::network("网络错误，请检查网络连接")
}

pub struct TranslationCache {
    inner: Mutex<LruCache<String, Translation>>,
}

impl Default for TranslationCache {
    fn default() -> Self {
        Self::new(CACHE_LIMIT)
    }
}

impl TranslationCache {
    pub fn new(capacity: usize) -> Self {
        let cap = NonZeroUsize::new(capacity.max(1)).unwrap();
        Self {
            inner: Mutex::new(LruCache::new(cap)),
        }
    }

    fn key(from: &str, to: &str, text: &str) -> String {
        format!("{from}|{to}|{text}")
    }

    pub fn get(&self, from: &str, to: &str, text: &str) -> Option<Translation> {
        let key = Self::key(from, to, text);
        self.inner.lock().ok()?.get(&key).cloned()
    }

    pub fn put(&self, from: &str, to: &str, text: &str, result: Translation) {
        let key = Self::key(from, to, text);
        if let Ok(mut cache) = self.inner.lock() {
            cache.put(key, result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn url_omits_auto_from() {
        let url = build_url("", "zh-Hans");
        assert!(!url.contains("from="));
        assert!(url.contains("to=zh-Hans"));
        let url = build_url("en", "zh-Hans");
        assert!(url.contains("from=en&to=zh-Hans"));
        let url = build_url("auto", "en");
        assert!(!url.contains("from="));
    }

    #[test]
    fn prepares_and_validates() {
        assert!(prepare("", "", "en").unwrap().is_none());
        let req = prepare("  hello  ", "auto", "zh-Hans").unwrap().unwrap();
        assert_eq!(req.text, "hello");
        assert_eq!(req.to, "zh-Hans");
        let long = "字".repeat(MAX_CHARS + 1);
        assert!(prepare(&long, "", "en").is_err());
        assert_eq!(build_body("hello"), "[\"hello\"]");
    }

    #[test]
    fn parses_response() {
        let data = json!([{ "detectedLanguage": { "language": "en" }, "translations": [{ "text": "你好" }] }]);
        let t = parse_response(&data, "");
        assert_eq!(t.text, "你好");
        assert_eq!(t.detected, "en");
        let empty = parse_response(&json!([]), "fr");
        assert_eq!(empty.text, "");
        assert_eq!(empty.detected, "fr");
    }

    #[test]
    fn cache_round_trip() {
        let cache = TranslationCache::new(2);
        assert!(cache.get("", "en", "hi").is_none());
        cache.put(
            "",
            "en",
            "hi",
            Translation {
                text: "嗨".into(),
                detected: "en".into(),
            },
        );
        assert_eq!(cache.get("", "en", "hi").unwrap().text, "嗨");
    }
}
