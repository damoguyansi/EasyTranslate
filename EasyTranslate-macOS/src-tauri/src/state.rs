//! 应用全局状态：存储、弹窗固定态、失焦抑制、拖动会话、快捷键映射。

use crate::auth::Vault;
use crate::capture::CaptureManager;
use crate::drag::DragSession;
use crate::json_docs::{JsonDocs, JsonRuns};
use crate::store::Store;
use crate::sync::SyncState;
use et_core::dictionary::DictionaryCache;
use et_core::translator::TranslationCache;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64};
use std::sync::Mutex;

pub struct AppState {
    pub store: Mutex<Store>,
    pub store_dir: PathBuf,
    pub popup_pinned: AtomicBool,
    pub suppress_blur_until: AtomicI64,
    pub drag: Mutex<Option<DragSession>>,
    /// JSON 大文档池：文本 + 已解析 Value，前端只传 docId。
    pub json_docs: Mutex<JsonDocs>,
    /// JSON 命令通道的 generation，新请求覆盖旧结果。
    pub json_runs: Mutex<JsonRuns>,
    /// 已注册的快捷键：Shortcut → action 名
    pub shortcut_actions: Mutex<HashMap<tauri_plugin_global_shortcut::Shortcut, String>>,
    pub translate_cache: TranslationCache,
    pub dict_cache: DictionaryCache,
    pub vault: Vault,
    /// 本地保险箱「读 → 改 → 写」的互斥锁：账号增删改与同步合并都要持有，避免互相覆盖。
    /// 只覆盖本地读写，不跨网络请求；加锁顺序：sync.lock → vault_lock → store。
    pub vault_lock: Mutex<()>,
    /// 翻译请求代号：只有最新一次的结果会被返回
    pub translate_generation: AtomicU64,
    pub capture: CaptureManager,
    /// 最近一次工作台打开载荷，供页面加载后拉取（避免事件早于页面就绪）
    pub workspace_payload: Mutex<Option<serde_json::Value>>,
    pub sync: SyncState,
}

impl AppState {
    pub fn new(store_dir: PathBuf) -> Self {
        let store = Store::load(store_dir.clone());
        Self {
            store: Mutex::new(store),
            store_dir,
            popup_pinned: AtomicBool::new(false),
            suppress_blur_until: AtomicI64::new(0),
            drag: Mutex::new(None),
            json_docs: Mutex::new(JsonDocs::default()),
            json_runs: Mutex::new(JsonRuns::default()),
            shortcut_actions: Mutex::new(HashMap::new()),
            translate_cache: TranslationCache::default(),
            dict_cache: DictionaryCache::default(),
            vault: Vault::new(),
            vault_lock: Mutex::new(()),
            translate_generation: AtomicU64::new(0),
            capture: CaptureManager::new(),
            workspace_payload: Mutex::new(None),
            sync: SyncState::default(),
        }
    }

    pub fn suppress_blur_for(&self, ms: i64) {
        self.suppress_blur_until
            .store(crate::now_ms() + ms, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn blur_suppressed(&self) -> bool {
        crate::now_ms()
            < self
                .suppress_blur_until
                .load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn settings(&self) -> serde_json::Value {
        self.store.lock().map(|s| s.settings()).unwrap_or_default()
    }

    pub fn flush(&self) {
        if let Ok(mut store) = self.store.lock() {
            store.flush();
        }
    }
}
