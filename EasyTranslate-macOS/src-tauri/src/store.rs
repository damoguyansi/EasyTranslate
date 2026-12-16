//! 轻量 JSON 存储：内存读取 + 防抖原子写入；首次启动从 Electron v3 导入数据（只读旧文件）。

use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

pub const SCHEMA_VERSION: u64 = 4;
pub const HISTORY_LIMIT: usize = 50;
pub const DRAFT_MAX_CHARS: usize = 2_000_000;
pub const STORE_FILE: &str = "store.json";

pub fn default_settings() -> Value {
    json!({
        "theme": "system",
        "launchAtLogin": false,
        "shortcuts": {
            "toggle": "CommandOrControl+Shift+T",
            "selection": "CommandOrControl+Shift+Y",
            "capture": "CommandOrControl+Shift+Z"
        },
        "translate": { "foreignTarget": "en", "autoCopy": false },
        "password": null,
        "lastTab": "translate",
        "homeTabs": ["translate", "password", "auth", "json", "codec"],
        "captureSaveDir": "",
        "popupPosition": null,
        "dragPinsPopup": true,
        "json": { "mode": "text", "indent": 2, "queryLang": "jsonpath", "smartFormat": false }
    })
}

/// 与 v3 `deepMerge` 等价：只合并普通对象，其余情况以 patch 为准。
pub fn deep_merge(base: &Value, patch: &Value) -> Value {
    match (base, patch) {
        (Value::Object(b), Value::Object(p)) => {
            let mut out = b.clone();
            for (key, value) in p {
                let merged = match out.get(key) {
                    Some(existing) => deep_merge(existing, value),
                    None => value.clone(),
                };
                out.insert(key.clone(), merged);
            }
            Value::Object(out)
        }
        (_, patch) => patch.clone(),
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 旧版 Electron 实际使用的 userData 目录是 package name 对应的
/// `~/Library/Application Support/easytranslate-macos`；同时保留文档里出现过的
/// `EasyTranslate` / `easytranslate` 目录作为兼容候选，按优先级依次查找。
pub fn legacy_app_support_dirs() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME") else {
        return Vec::new();
    };
    let base = PathBuf::from(home).join("Library/Application Support");
    ["easytranslate-macos", "EasyTranslate", "easytranslate"]
        .into_iter()
        .map(|name| base.join(name))
        .collect()
}

fn read_json(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// 把 v3 / v2 的设置字段归一化为当前 schema。
pub fn normalize_settings(raw: &Value) -> Value {
    let mut cleaned = raw.clone();
    if let Some(translate) = cleaned.get_mut("translate").and_then(Value::as_object_mut) {
        if let Some(v) = translate.remove("foreign_target") {
            translate.entry("foreignTarget").or_insert(v);
        }
        if let Some(v) = translate.remove("auto_copy") {
            translate.entry("autoCopy").or_insert(v);
        }
    }
    deep_merge(&default_settings(), &cleaned)
}

fn normalize_history(raw: &Value) -> Vec<Value> {
    raw.as_array()
        .map(|items| {
            items
                .iter()
                .filter(|h| h.get("source").is_some() && h.get("target").is_some())
                .take(HISTORY_LIMIT)
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Debug, Default)]
pub struct LegacyImport {
    pub settings: Option<Value>,
    pub history: Vec<Value>,
    pub vault: Option<Value>,
    pub drafts: Map<String, Value>,
    pub source: Option<PathBuf>,
}

/// 读取旧数据（不改动旧文件）。优先 v3，其次 v2。
pub fn read_legacy(dir: &Path) -> LegacyImport {
    let v3 = dir.join("easytranslate-v3.json");
    if let Some(data) = read_json(&v3) {
        let mut import = LegacyImport {
            source: Some(v3),
            ..Default::default()
        };
        if let Some(settings) = data.get("settings") {
            import.settings = Some(normalize_settings(settings));
        }
        import.history = data
            .get("history")
            .map(normalize_history)
            .unwrap_or_default();
        import.vault = data
            .get("vault")
            .filter(|v| v.get("data").is_some())
            .cloned();
        if let Some(drafts) = data.get("drafts").and_then(Value::as_object) {
            import.drafts = drafts.clone();
        }
        return import;
    }

    let v2 = dir.join("easytranslate.json");
    if let Some(data) = read_json(&v2) {
        let mut import = LegacyImport {
            source: Some(v2),
            ..Default::default()
        };
        if let Some(history) = data.get("translateHistory") {
            import.history = normalize_history(history);
        }
        if let Some(vault) = data
            .get("authAccountsEncrypted")
            .filter(|v| v.get("data").is_some())
        {
            import.vault = Some(json!({
                "version": vault.get("version").cloned().unwrap_or(json!(1)),
                "data": vault.get("data").cloned().unwrap_or(Value::Null),
                "updatedAt": now_ms()
            }));
        }
        if let Some(theme) = data.get("theme").and_then(Value::as_str) {
            if theme == "light" || theme == "dark" {
                import.settings = Some(normalize_settings(&json!({ "theme": theme })));
            }
        }
        if let Some(drafts) = data.get("drafts").and_then(Value::as_object) {
            import.drafts = drafts.clone();
        }
        return import;
    }

    LegacyImport::default()
}

/// 依次检查多个候选目录，返回第一个存在的旧版数据文件。
pub fn read_legacy_from_dirs(dirs: &[PathBuf]) -> LegacyImport {
    for dir in dirs {
        let import = read_legacy(dir);
        if import.source.is_some() {
            return import;
        }
    }
    LegacyImport::default()
}

/// 只回填用户尚未在新版里改过的默认设置；已有非默认值保持不变。
fn fill_untouched_defaults(current: &mut Value, legacy: &Value, defaults: &Value) {
    if let (Some(current_map), Some(legacy_map), Some(default_map)) = (
        current.as_object_mut(),
        legacy.as_object(),
        defaults.as_object(),
    ) {
        for (key, legacy_value) in legacy_map {
            match (current_map.get_mut(key), default_map.get(key)) {
                (Some(current_value), Some(default_value)) => {
                    fill_untouched_defaults(current_value, legacy_value, default_value);
                }
                (None, _) => {
                    current_map.insert(key.clone(), legacy_value.clone());
                }
                _ => {}
            }
        }
    } else if current == defaults {
        *current = legacy.clone();
    }
}

/// 对已经被旧版错误路径创建过 store.json 的用户做一次性回填：
/// 设置只填补未改动的默认值，历史仅在为空时导入，草稿只补缺失键，保险箱为空时接管旧密文。
fn backfill_legacy(data: &mut Value, legacy: &LegacyImport) {
    if let Some(legacy_settings) = &legacy.settings {
        let defaults = default_settings();
        if let Some(settings) = data.get_mut("settings") {
            fill_untouched_defaults(settings, legacy_settings, &defaults);
        }
    }
    let history_empty = data
        .get("history")
        .and_then(Value::as_array)
        .map(|items| items.is_empty())
        .unwrap_or(true);
    if history_empty && !legacy.history.is_empty() {
        data["history"] = json!(legacy.history);
    }
    if !legacy.drafts.is_empty() {
        if !data["drafts"].is_object() {
            data["drafts"] = json!({});
        }
        if let Some(drafts) = data["drafts"].as_object_mut() {
            for (key, value) in &legacy.drafts {
                drafts.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
    }
    if let Some(legacy_vault) = &legacy.vault {
        let vault_empty = data
            .get("vault")
            .map(|vault| {
                vault.is_null()
                    || vault
                        .as_object()
                        .map(|object| object.is_empty())
                        .unwrap_or(false)
            })
            .unwrap_or(true);
        if vault_empty {
            data["vault"] = legacy_vault.clone();
        }
    }
}

/// 应用数据存储。
pub struct Store {
    dir: PathBuf,
    path: PathBuf,
    data: Value,
    dirty: bool,
    pub warning: Option<String>,
}

impl Store {
    pub fn load(dir: PathBuf) -> Self {
        // 单元测试不读取真实 HOME 下的数据，避免测试被本机旧数据污染。
        let legacy_dirs = if cfg!(test) {
            Vec::new()
        } else {
            legacy_app_support_dirs()
        };
        Self::load_with_legacy_dirs(dir, legacy_dirs)
    }

    /// 指定旧版目录（`None` 表示不导入），便于测试与迁移诊断。
    pub fn load_with_legacy(dir: PathBuf, legacy_dir: Option<PathBuf>) -> Self {
        Self::load_with_legacy_dirs(dir, legacy_dir.into_iter().collect())
    }

    /// 指定多个旧版候选目录（按顺序取第一个存在的旧文件）。
    pub fn load_with_legacy_dirs(dir: PathBuf, legacy_dirs: Vec<PathBuf>) -> Self {
        let path = dir.join(STORE_FILE);
        let legacy = read_legacy_from_dirs(&legacy_dirs);
        if let Some(data) = read_json(&path) {
            let mut data = Self::normalize_document(data);
            let mut dirty = false;
            // 旧版曾把 store.json 建在了新目录，但迁移路径写错导致数据没导入。
            // 首次加载新版时补做一次回填；已有的迁移标记不重复处理。
            if legacy.source.is_some() && data.pointer("/migration/electronV3").is_none() {
                backfill_legacy(&mut data, &legacy);
                let vault_present = legacy.vault.is_some();
                data["migration"] = json!({
                    "electronV3": {
                        "at": now_ms(),
                        "source": legacy.source.as_ref().map(|p| p.display().to_string()),
                        "history": data["history"].as_array().map(|a| a.len()).unwrap_or(0),
                        "vault": vault_present,
                        "vaultMerged": !vault_present,
                        "notified": false
                    }
                });
                dirty = true;
            }
            let mut store = Self {
                dir,
                path,
                data,
                dirty,
                warning: None,
            };
            store.flush();
            return store;
        }

        let vault_present = legacy.vault.is_some();
        let mut data = Self::normalize_document(json!({
            "schemaVersion": SCHEMA_VERSION,
            "settings": legacy.settings.clone().unwrap_or_else(default_settings),
            "history": legacy.history.clone(),
            "vault": legacy.vault.clone(),
            "drafts": legacy.drafts.clone(),
        }));
        if legacy.source.is_some() {
            data["migration"] = json!({
                "electronV3": {
                    "at": now_ms(),
                    "source": legacy.source.as_ref().map(|p| p.display().to_string()),
                    "history": data["history"].as_array().map(|a| a.len()).unwrap_or(0),
                    "vault": vault_present,
                    "vaultMerged": !vault_present,
                    "notified": false
                }
            });
        }
        let mut store = Self {
            dir,
            path,
            data,
            dirty: legacy.source.is_some(),
            warning: None,
        };
        store.flush();
        store
    }

    fn normalize_document(mut data: Value) -> Value {
        if !data.is_object() {
            data = json!({});
        }
        let settings = data
            .get("settings")
            .map(normalize_settings)
            .unwrap_or_else(default_settings);
        let history = data
            .get("history")
            .map(normalize_history)
            .unwrap_or_default();
        let vault = match data.get("vault") {
            Some(v) if v.is_object() => v.clone(),
            _ => Value::Null,
        };
        let drafts = data.get("drafts").cloned().unwrap_or_else(|| json!({}));
        let mut out = data;
        out["schemaVersion"] = json!(SCHEMA_VERSION);
        out["settings"] = settings;
        out["history"] = json!(history);
        out["vault"] = vault;
        out["drafts"] = drafts;
        out
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn data(&self) -> &Value {
        &self.data
    }

    pub fn settings(&self) -> Value {
        self.data
            .get("settings")
            .cloned()
            .unwrap_or_else(default_settings)
    }

    /// 读取嵌套设置，`pointer` 支持 `shortcuts/capture` 或 `/shortcuts/capture`。
    pub fn setting(&self, pointer: &str) -> Value {
        let pointer = if pointer.starts_with('/') {
            pointer.to_string()
        } else {
            format!("/{pointer}")
        };
        self.data
            .get("settings")
            .and_then(|settings| settings.pointer(&pointer))
            .cloned()
            .unwrap_or(Value::Null)
    }

    pub fn update_settings(&mut self, patch: &Value) -> Value {
        let current = self.settings();
        let next = deep_merge(&current, patch);
        self.data["settings"] = next.clone();
        self.dirty = true;
        next
    }

    pub fn history(&self) -> Vec<Value> {
        self.data
            .get("history")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub fn add_history(&mut self, source: &str, target: &str, from: &str, to: &str) -> Vec<Value> {
        if source.is_empty() || target.is_empty() {
            return self.history();
        }
        let mut list: Vec<Value> = self
            .history()
            .into_iter()
            .filter(|h| {
                !(h.get("source").and_then(Value::as_str) == Some(source)
                    && h.get("to").and_then(Value::as_str) == Some(to))
            })
            .collect();
        list.insert(
            0,
            json!({
                "source": source,
                "target": target,
                "from": from,
                "to": to,
                "ts": now_ms()
            }),
        );
        list.truncate(HISTORY_LIMIT);
        self.data["history"] = json!(list);
        self.dirty = true;
        self.history()
    }

    pub fn remove_history(&mut self, ts: i64) -> Vec<Value> {
        let list: Vec<Value> = self
            .history()
            .into_iter()
            .filter(|h| h.get("ts").and_then(Value::as_i64) != Some(ts))
            .collect();
        self.data["history"] = json!(list);
        self.dirty = true;
        self.history()
    }

    pub fn clear_history(&mut self) -> Vec<Value> {
        self.data["history"] = json!([]);
        self.dirty = true;
        Vec::new()
    }

    pub fn vault(&self) -> Option<Value> {
        self.data.get("vault").filter(|v| v.is_object()).cloned()
    }

    pub fn set_vault(&mut self, vault: Value) {
        self.data["vault"] = vault;
        self.dirty = true;
        self.flush();
    }

    pub fn draft(&self, key: &str) -> String {
        self.data
            .get("drafts")
            .and_then(|d| d.get(key))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    pub fn set_draft(&mut self, key: &str, value: &str) {
        if value.chars().count() > DRAFT_MAX_CHARS {
            return;
        }
        if !self.data["drafts"].is_object() {
            self.data["drafts"] = json!({});
        }
        self.data["drafts"][key] = json!(value);
        self.dirty = true;
    }

    pub fn migration(&self) -> Value {
        self.data.get("migration").cloned().unwrap_or(Value::Null)
    }

    pub fn ack_migration_notice(&mut self) {
        if let Some(v3) = self
            .data
            .get_mut("migration")
            .and_then(|m| m.get_mut("electronV3"))
        {
            v3["notified"] = json!(true);
            self.dirty = true;
        }
    }

    /// 旧版 Electron 保险箱是否还等待合并进当前的 v3 保险箱。
    pub fn legacy_vault_pending(&self) -> bool {
        let has_vault = self
            .data
            .pointer("/migration/electronV3/vault")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let merged = self
            .data
            .pointer("/migration/electronV3/vaultMerged")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        has_vault && !merged
    }

    /// 标记旧版保险箱已经解密并合并完成。
    pub fn mark_legacy_vault_merged(&mut self, accounts: usize) {
        if let Some(v3) = self
            .data
            .get_mut("migration")
            .and_then(|migration| migration.get_mut("electronV3"))
        {
            v3["vaultMerged"] = json!(true);
            v3["vaultAccounts"] = json!(accounts);
            self.dirty = true;
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// 原子写入：临时文件 + rename；权限 0600。
    pub fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        let result = (|| -> std::io::Result<()> {
            fs::create_dir_all(&self.dir)?;
            let tmp = self.path.with_extension("json.tmp");
            fs::write(&tmp, serde_json::to_vec(&self.data).unwrap_or_default())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
            }
            fs::rename(&tmp, &self.path)?;
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.dirty = false;
                self.warning = None;
            }
            Err(e) => {
                self.warning = Some(format!("存储写入失败：{e}"));
                tracing::error!(error = %e, "store flush failed");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("et-store-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_and_deep_merge() {
        let dir = temp_dir("defaults");
        let store = Store::load_with_legacy(dir.clone(), None);
        let settings = store.settings();
        assert_eq!(settings["shortcuts"]["toggle"], "CommandOrControl+Shift+T");
        assert_eq!(settings["theme"], "system");
        let merged = deep_merge(&json!({"a": {"b": 1, "c": 2}}), &json!({"a": {"b": 3}}));
        assert_eq!(merged, json!({"a": {"b": 3, "c": 2}}));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn updates_persist_and_history_dedupes() {
        let dir = temp_dir("persist");
        let mut store = Store::load_with_legacy(dir.clone(), None);
        store.update_settings(&json!({ "shortcuts": { "capture": "Alt+A" } }));
        assert_eq!(store.setting("shortcuts/capture"), json!("Alt+A"));
        assert_eq!(
            store.setting("shortcuts/toggle"),
            json!("CommandOrControl+Shift+T")
        );

        store.add_history("hi", "你好", "en", "zh-Hans");
        store.add_history("hi", "嗨", "en", "zh-Hans");
        assert_eq!(store.history().len(), 1);
        assert_eq!(store.history()[0]["target"], "嗨");
        store.flush();

        let reloaded = Store::load_with_legacy(dir.clone(), None);
        assert_eq!(reloaded.setting("shortcuts/capture"), json!("Alt+A"));
        assert_eq!(reloaded.history().len(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn imports_legacy_v3_without_touching_it() {
        let dir = temp_dir("legacy");
        let legacy_dir = temp_dir("legacy-src");
        let legacy_path = legacy_dir.join("easytranslate-v3.json");
        let legacy = json!({
            "settings": {
                "theme": "dark",
                "translate": { "foreign_target": "ja", "auto_copy": true },
                "shortcuts": { "capture": "Alt+Z" }
            },
            "history": [{ "source": "a", "target": "b", "from": "en", "to": "zh-Hans", "ts": 1 }],
            "vault": { "version": 2, "data": "ENC", "updatedAt": 1 },
            "drafts": { "popup-json": "{}" }
        });
        fs::write(&legacy_path, serde_json::to_vec(&legacy).unwrap()).unwrap();

        // 直接走 read_legacy，避免依赖真实 HOME。
        let import = read_legacy(&legacy_dir);
        assert_eq!(import.history.len(), 1);
        assert_eq!(import.vault.unwrap()["data"], "ENC");
        assert_eq!(import.drafts["popup-json"], "{}");
        let settings = import.settings.unwrap();
        assert_eq!(settings["theme"], "dark");
        assert_eq!(settings["translate"]["foreignTarget"], "ja");
        assert_eq!(settings["translate"]["autoCopy"], true);
        assert_eq!(settings["shortcuts"]["capture"], "Alt+Z");
        assert_eq!(settings["shortcuts"]["toggle"], "CommandOrControl+Shift+T");

        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(legacy_dir);
    }

    #[test]
    fn imports_real_electron_v2_store_from_candidate_dir() {
        let dir = temp_dir("v2-new");
        let legacy_dir = temp_dir("v2-legacy");
        let legacy_path = legacy_dir.join("easytranslate.json");
        let legacy = json!({
            "authAccountsEncrypted": { "version": 1, "data": "djEwTEGACY", "updatedAt": 1 },
            "theme": "light",
            "translateHistory": [
                { "source": "hi", "target": "你好", "from": "en", "to": "zh-Hans", "ts": 2 }
            ]
        });
        let raw_before = serde_json::to_vec(&legacy).unwrap();
        fs::write(&legacy_path, &raw_before).unwrap();

        let store = Store::load_with_legacy_dirs(dir.clone(), vec![legacy_dir.clone()]);
        assert_eq!(store.settings()["theme"], "light");
        assert_eq!(store.history().len(), 1);
        assert_eq!(store.vault().unwrap()["data"], "djEwTEGACY");
        assert_eq!(
            fs::read(&legacy_path).unwrap(),
            raw_before,
            "旧文件不应被改写"
        );
        let migration = store.migration();
        assert_eq!(migration["electronV3"]["vault"], true);
        assert!(store.legacy_vault_pending());
        assert!(migration["electronV3"]["source"]
            .as_str()
            .unwrap()
            .ends_with("easytranslate.json"));

        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(legacy_dir);
    }

    #[test]
    fn backfills_existing_store_and_preserves_user_values() {
        let dir = temp_dir("backfill-new");
        let legacy_dir = temp_dir("backfill-legacy");
        {
            let mut store = Store::load_with_legacy_dirs(dir.clone(), Vec::new());
            store.update_settings(&json!({ "theme": "dark" }));
            store.add_history("new", "新记录", "en", "zh-Hans");
            store.set_draft("existing", "new-value");
            store.flush();
        }
        let legacy = json!({
            "authAccountsEncrypted": { "version": 1, "data": "djEwOLD", "updatedAt": 1 },
            "theme": "light",
            "translateHistory": [
                { "source": "old", "target": "旧记录", "from": "en", "to": "zh-Hans", "ts": 1 }
            ],
            "drafts": { "existing": "old-value", "legacy-only": "old-draft" }
        });
        fs::write(
            legacy_dir.join("easytranslate.json"),
            serde_json::to_vec(&legacy).unwrap(),
        )
        .unwrap();

        let store = Store::load_with_legacy_dirs(dir.clone(), vec![legacy_dir.clone()]);
        assert_eq!(
            store.settings()["theme"],
            "dark",
            "用户已改过的设置不被覆盖"
        );
        assert_eq!(store.history().len(), 1, "已有新历史不被旧历史覆盖");
        assert_eq!(store.history()[0]["source"], "new");
        let data = store.data();
        assert_eq!(data["drafts"]["existing"], "new-value");
        assert_eq!(data["drafts"]["legacy-only"], "old-draft");
        assert_eq!(store.vault().unwrap()["data"], "djEwOLD");
        assert!(store.migration()["electronV3"]["vault"].as_bool().unwrap());
        assert!(store.legacy_vault_pending());

        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(legacy_dir);
    }

    #[test]
    fn drafts_are_bounded_and_keys_isolated() {
        let dir = temp_dir("drafts");
        let mut store = Store::load_with_legacy(dir.clone(), None);
        store.set_draft("popup-json", "{ \"a\": 1 }");
        assert_eq!(store.draft("popup-json"), "{ \"a\": 1 }");
        assert_eq!(store.draft("workspace-json"), "");
        let huge = "x".repeat(DRAFT_MAX_CHARS + 1);
        store.set_draft("workspace-json", &huge);
        assert_eq!(store.draft("workspace-json"), "");
        let _ = fs::remove_dir_all(dir);
    }
}
