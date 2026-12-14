//! Auth 端到端加密同步：口令 → Argon2id → AES-256-GCM，密文文件放进用户选择的云盘目录。
//!
//! 合并粒度到账号：每个账号带 `_ts` 时间戳，删除记 tombstone，避免整文件覆盖丢数据。

use aes_gcm::aead::{Aead, AeadCore, OsRng};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use et_core::totp::TotpAccount;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use zeroize::Zeroizing;

use crate::auth::KEYRING_SERVICE;
use crate::state::AppState;
use tauri::{Emitter, Manager};

pub const SYNC_FILE: &str = "easytranslate-auth.sync";
const KEYCHAIN_ACCOUNT: &str = "sync-kek";
const DEFAULT_M: u32 = 65536;
const DEFAULT_T: u32 = 3;
const DEFAULT_P: u32 = 1;

type CmdResult<T> = Result<T, String>;

#[derive(Default)]
pub struct SyncState {
    pub kek: Mutex<Option<Zeroizing<Vec<u8>>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SyncPayload {
    pub v: u32,
    #[serde(rename = "updatedAt")]
    pub updated_at: i64,
    pub accounts: Vec<TotpAccount>,
    #[serde(default)]
    pub tombstones: BTreeMap<String, i64>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn account_ts(account: &TotpAccount) -> i64 {
    account.updated_at.unwrap_or(0)
}

fn derive_kek(
    passphrase: &str,
    salt: &[u8],
    m: u32,
    t: u32,
    p: u32,
) -> Result<Zeroizing<Vec<u8>>, String> {
    let params = Params::new(m, t, p, Some(32)).map_err(|e| format!("同步参数无效：{e}"))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = Zeroizing::new(vec![0u8; 32]);
    argon
        .hash_password_into(passphrase.as_bytes(), salt, &mut key)
        .map_err(|e| format!("口令派生失败：{e}"))?;
    Ok(key)
}

fn encrypt_payload(key: &[u8], payload: &SyncPayload) -> Result<Value, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| "同步密钥无效".to_string())?;
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let plain = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
    let encrypted = cipher
        .encrypt(&nonce, plain.as_slice())
        .map_err(|_| "同步加密失败".to_string())?;
    Ok(json!({
        "v": 1,
        "n": B64.encode(nonce),
        "d": B64.encode(encrypted),
    }))
}

fn decrypt_payload(key: &[u8], raw: &Value) -> Result<SyncPayload, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| "同步密钥无效".to_string())?;
    let nonce = raw.get("n").and_then(Value::as_str).unwrap_or_default();
    let data = raw.get("d").and_then(Value::as_str).unwrap_or_default();
    let nonce = B64
        .decode(nonce)
        .map_err(|_| "同步文件损坏（nonce）".to_string())?;
    let data = B64
        .decode(data)
        .map_err(|_| "同步文件损坏（data）".to_string())?;
    let plain = cipher
        .decrypt(Nonce::from_slice(&nonce), data.as_slice())
        .map_err(|_| "同步口令不正确，或文件已损坏".to_string())?;
    serde_json::from_slice(&plain).map_err(|e| format!("同步内容格式无效：{e}"))
}

/// 按账号合并本地与远端：时间戳较新者胜出，tombstone 删除优先。
pub fn merge(
    local: &[TotpAccount],
    local_tombstones: &BTreeMap<String, i64>,
    remote: &SyncPayload,
) -> (Vec<TotpAccount>, BTreeMap<String, i64>) {
    let mut accounts: BTreeMap<String, TotpAccount> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    for account in local {
        if !accounts.contains_key(&account.id) {
            order.push(account.id.clone());
        }
        accounts.insert(account.id.clone(), account.clone());
    }
    for account in &remote.accounts {
        match accounts.get(&account.id) {
            Some(existing) if account_ts(existing) >= account_ts(account) => {}
            _ => {
                if !accounts.contains_key(&account.id) {
                    order.push(account.id.clone());
                }
                accounts.insert(account.id.clone(), account.clone());
            }
        }
    }
    let mut tombstones = local_tombstones.clone();
    for (id, ts) in &remote.tombstones {
        let entry = tombstones.entry(id.clone()).or_insert(*ts);
        if *ts > *entry {
            *entry = *ts;
        }
    }
    let mut merged = Vec::with_capacity(accounts.len());
    for id in order {
        let Some(account) = accounts.get(&id) else {
            continue;
        };
        let deleted_at = tombstones.get(&id).copied().unwrap_or(0);
        if deleted_at >= account_ts(account) && deleted_at > 0 {
            continue;
        }
        merged.push(account.clone());
    }
    (merged, tombstones)
}

/// 两端在上次同步后都改过同一账号、且内容不同 → 冲突（合并时取时间戳较新者）。
pub fn detect_conflicts(
    local: &[TotpAccount],
    remote: &[TotpAccount],
    last_sync: i64,
) -> Vec<String> {
    let mut conflicts = Vec::new();
    for local_account in local {
        if account_ts(local_account) <= last_sync {
            continue;
        }
        let Some(remote_account) = remote.iter().find(|item| item.id == local_account.id) else {
            continue;
        };
        if account_ts(remote_account) <= last_sync {
            continue;
        }
        let changed = local_account.secret != remote_account.secret
            || local_account.issuer != remote_account.issuer
            || local_account.account != remote_account.account
            || local_account.remark != remote_account.remark;
        if changed {
            conflicts.push(local_account.id.clone());
        }
    }
    conflicts
}

fn sync_config(store: &crate::store::Store) -> Value {
    store.setting("sync")
}

fn config_of(state: &AppState) -> Result<Value, String> {
    let store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
    Ok(sync_config(&store))
}

pub fn enabled_and_dir(config: &Value) -> Option<PathBuf> {
    if config.get("enabled").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let dir = config.get("dir").and_then(Value::as_str)?;
    Some(PathBuf::from(dir))
}

fn load_local(state: &AppState) -> Result<(Vec<TotpAccount>, BTreeMap<String, i64>), String> {
    let raw = state
        .store
        .lock()
        .map_err(|_| "存储不可用".to_string())?
        .vault();
    let (accounts, _) = state.vault.load(raw.as_ref())?;
    let tombstones = config_of(state)?
        .get("tombstones")
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();
    Ok((accounts, tombstones))
}

fn save_local(
    state: &AppState,
    accounts: &[TotpAccount],
    tombstones: &BTreeMap<String, i64>,
) -> Result<(), String> {
    let vault_json = state.vault.save(accounts)?;
    let mut store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
    store.set_vault(vault_json);
    store.update_settings(&json!({
        "sync": { "tombstones": serde_json::to_value(tombstones).unwrap_or(Value::Null) }
    }));
    store.flush();
    state.vault.replace_cache(accounts.to_vec());
    Ok(())
}

fn current_payload(
    state: &AppState,
    accounts: &[TotpAccount],
    tombstones: &BTreeMap<String, i64>,
) -> SyncPayload {
    let _ = state;
    SyncPayload {
        v: 1,
        updated_at: now_ms(),
        accounts: accounts.to_vec(),
        tombstones: tombstones.clone(),
    }
}

/// 把本地改动打时间戳、记录删除墓碑；返回是否有实际变化。
pub fn prepare_local_change(state: &AppState, accounts: &mut [TotpAccount]) {
    let previous = state.vault.cached_accounts();
    let now = now_ms();
    let mut tombstones: BTreeMap<String, i64> = state
        .store
        .lock()
        .ok()
        .map(|store| store.setting("sync"))
        .and_then(|config| config.get("tombstones").cloned())
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();

    let mut changed = false;
    for account in accounts.iter_mut() {
        let stamp = match previous.as_ref().and_then(|list| {
            list.iter().find(|old| old.id == account.id).map(|old| {
                old.secret != account.secret
                    || old.issuer != account.issuer
                    || old.account != account.account
                    || old.remark != account.remark
            })
        }) {
            Some(true) | None => {
                changed |= account.updated_at.is_none();
                now
            }
            Some(false) => account.updated_at.unwrap_or(now),
        };
        account.updated_at = Some(stamp);
        tombstones.remove(&account.id);
    }
    if let Some(previous) = previous {
        for old in previous {
            if !accounts.iter().any(|account| account.id == old.id) {
                tombstones.insert(old.id, now);
                changed = true;
            }
        }
    }
    if changed {
        if let Ok(mut store) = state.store.lock() {
            store.update_settings(&json!({
                "sync": { "tombstones": serde_json::to_value(&tombstones).unwrap_or(Value::Null) }
            }));
            store.flush();
        }
    }
}

fn remember_key(key: &[u8]) -> Result<(), String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYCHAIN_ACCOUNT)
        .map_err(|e| format!("无法访问钥匙串：{e}"))?;
    entry
        .set_password(&B64.encode(key))
        .map_err(|e| format!("写入钥匙串失败：{e}"))
}

fn forget_key() {
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, KEYCHAIN_ACCOUNT) {
        let _ = entry.delete_credential();
    }
}

fn load_remembered_key() -> Option<Zeroizing<Vec<u8>>> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, KEYCHAIN_ACCOUNT).ok()?;
    let encoded = entry.get_password().ok()?;
    let bytes = B64.decode(encoded.trim()).ok()?;
    if bytes.len() == 32 {
        Some(Zeroizing::new(bytes))
    } else {
        None
    }
}

/// 从钥匙串恢复同步密钥（启用「记住此设备」时）。
#[tauri::command]
pub fn sync_restore(state: tauri::State<'_, AppState>) -> CmdResult<bool> {
    let config = config_of(&state)?;
    if !config
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Ok(false);
    }
    if config.get("remember").and_then(Value::as_bool) != Some(true) {
        return Ok(false);
    }
    if state
        .sync
        .kek
        .lock()
        .map(|kek| kek.is_some())
        .unwrap_or(false)
    {
        return Ok(true);
    }
    let Some(key) = load_remembered_key() else {
        return Ok(false);
    };
    *state
        .sync
        .kek
        .lock()
        .map_err(|_| "同步状态不可用".to_string())? = Some(key);
    Ok(true)
}

fn write_remote(dir: &Path, key: &[u8], payload: &SyncPayload) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("无法创建同步目录：{e}"))?;
    let encrypted = encrypt_payload(key, payload)?;
    let target = dir.join(SYNC_FILE);
    let temp = dir.join(format!("{SYNC_FILE}.tmp"));
    std::fs::write(
        &temp,
        serde_json::to_vec_pretty(&encrypted).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("写入同步文件失败：{e}"))?;
    std::fs::rename(&temp, &target).map_err(|e| format!("替换同步文件失败：{e}"))?;
    Ok(())
}

fn read_remote(dir: &Path, key: &[u8]) -> Result<Option<SyncPayload>, String> {
    let path = dir.join(SYNC_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("读取同步文件失败：{error}")),
    };
    let raw: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("同步文件格式无效：{e}"))?;
    decrypt_payload(key, &raw).map(Some)
}

pub fn unlock(state: &AppState, passphrase: &str) -> CmdResult<()> {
    let config = config_of(state)?;
    let salt = config
        .get("salt")
        .and_then(Value::as_str)
        .ok_or_else(|| "尚未启用同步".to_string())?;
    let salt = B64.decode(salt).map_err(|_| "同步配置损坏".to_string())?;
    let m = config
        .get("m")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_M as u64) as u32;
    let t = config
        .get("t")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_T as u64) as u32;
    let p = config
        .get("p")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_P as u64) as u32;
    let key = derive_kek(passphrase, &salt, m, t, p)?;
    if let Some(dir) = enabled_and_dir(&config) {
        if read_remote(&dir, &key)?.is_none() {
            // 首次解锁但远端为空：允许，后续推送会创建
        }
    }
    let remember = config
        .get("remember")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if remember {
        let _ = remember_key(&key);
    }
    *state
        .sync
        .kek
        .lock()
        .map_err(|_| "同步状态不可用".to_string())? = Some(key);
    Ok(())
}

pub fn sync_now(state: &AppState) -> CmdResult<Value> {
    match sync_now_inner(state) {
        Ok(result) => {
            if let Ok(mut store) = state.store.lock() {
                store.update_settings(&json!({
                    "sync": { "lastSync": now_ms(), "lastError": Value::Null }
                }));
                store.flush();
            }
            Ok(result)
        }
        Err(error) => {
            if let Ok(mut store) = state.store.lock() {
                store.update_settings(&json!({
                    "sync": { "lastError": error.clone() }
                }));
                store.flush();
            }
            Err(error)
        }
    }
}

fn sync_now_inner(state: &AppState) -> CmdResult<Value> {
    let config = config_of(state)?;
    let dir = enabled_and_dir(&config).ok_or_else(|| "同步未启用".to_string())?;
    let key = state
        .sync
        .kek
        .lock()
        .map_err(|_| "同步状态不可用".to_string())?
        .clone()
        .ok_or_else(|| "同步已锁定，请先输入同步口令".to_string())?;

    let (local, tombstones) = load_local(state)?;
    let config = config_of(state)?;
    let last_sync = config.get("lastSync").and_then(Value::as_i64).unwrap_or(0);
    let remote = read_remote(&dir, &key)?;
    let (mut merged, merged_tombstones, conflicts, pending) = match remote {
        Some(remote) => {
            let conflicts = detect_conflicts(&local, &remote.accounts, last_sync);
            let pending = conflict_details(&local, &remote.accounts, &conflicts);
            let (merged, merged_tombstones) = merge(&local, &tombstones, &remote);
            (merged, merged_tombstones, conflicts, pending)
        }
        None => (local.clone(), tombstones.clone(), Vec::new(), Vec::new()),
    };
    // 冲突账号先保留本机版本，等用户选择后再写入云端
    for id in &conflicts {
        if let Some(local_account) = local.iter().find(|item| &item.id == id) {
            for slot in merged.iter_mut() {
                if &slot.id == id {
                    *slot = local_account.clone();
                }
            }
        }
    }
    if let Ok(mut store) = state.store.lock() {
        store.update_settings(&json!({
            "sync": {
                "lastConflicts": conflicts,
                "pendingConflicts": pending
            }
        }));
        store.flush();
    }
    save_local(state, &merged, &merged_tombstones)?;
    let payload = current_payload(state, &merged, &merged_tombstones);
    write_remote(&dir, &key, &payload)?;

    Ok(json!({
        "accounts": merged.len(),
        "updatedAt": payload.updated_at,
        "conflicts": conflicts.len()
    }))
}

pub fn spawn_push(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        if let Some(state) = app.try_state::<AppState>() {
            let config = match state.store.lock() {
                Ok(store) => store.setting("sync"),
                Err(_) => return,
            };
            if enabled_and_dir(&config).is_none() {
                return;
            }
            let unlocked = state
                .sync
                .kek
                .lock()
                .map(|kek| kek.is_some())
                .unwrap_or(false);
            if !unlocked {
                return;
            }
            if let Err(error) = sync_now(&state) {
                let _ = app.emit("sync:error", json!({ "message": error }));
            } else {
                let _ = app.emit("sync:changed", json!({}));
            }
        }
    });
}

/* ------------------------------ 命令 ------------------------------ */

fn conflict_details(local: &[TotpAccount], remote: &[TotpAccount], ids: &[String]) -> Vec<Value> {
    ids.iter()
        .filter_map(|id| {
            let local_account = local.iter().find(|item| &item.id == id)?;
            let remote_account = remote.iter().find(|item| &item.id == id)?;
            Some(json!({
                "id": id,
                "issuer": local_account.issuer,
                "account": local_account.account,
                "localTs": account_ts(local_account),
                "remoteTs": account_ts(remote_account),
                "local": local_account,
                "remote": remote_account,
            }))
        })
        .collect()
}

/// 列出待处理的冲突账号。
#[tauri::command]
pub fn sync_conflicts(state: tauri::State<'_, AppState>) -> CmdResult<Value> {
    let config = config_of(&state)?;
    Ok(json!({
        "conflicts": config.get("pendingConflicts").cloned().unwrap_or_else(|| json!([]))
    }))
}

/// 解决单个冲突：choice = "local"（保留本机）或 "remote"（保留云端）。
pub fn resolve_conflict(state: &AppState, id: &str, choice: &str) -> CmdResult<Value> {
    let config = config_of(state)?;
    let dir = enabled_and_dir(&config).ok_or_else(|| "同步未启用".to_string())?;
    let key = state
        .sync
        .kek
        .lock()
        .map_err(|_| "同步状态不可用".to_string())?
        .clone()
        .ok_or_else(|| "同步已锁定".to_string())?;
    let _ = (&dir, &key);
    let (mut local, tombstones) = load_local(state)?;
    let pending_entry = config
        .get("pendingConflicts")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.get("id").and_then(Value::as_str) == Some(id))
        })
        .cloned();
    let chosen_source = pending_entry
        .as_ref()
        .and_then(|entry| {
            entry.get(if choice == "remote" {
                "remote"
            } else {
                "local"
            })
        })
        .cloned();
    if let Some(source) = chosen_source {
        let Ok(mut chosen) = serde_json::from_value::<TotpAccount>(source) else {
            return Err("冲突数据损坏".to_string());
        };
        chosen.updated_at = Some(now_ms());
        match local.iter_mut().find(|item| item.id == id) {
            Some(entry) => *entry = chosen,
            None => local.push(chosen),
        }
    } else if let Some(entry) = local.iter_mut().find(|item| item.id == id) {
        entry.updated_at = Some(now_ms());
    }
    save_local(state, &local, &tombstones)?;
    let pending: Vec<Value> = config
        .get("pendingConflicts")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|item| item.get("id").and_then(Value::as_str) != Some(id))
        .collect();
    if let Ok(mut store) = state.store.lock() {
        store.update_settings(&json!({
            "sync": { "pendingConflicts": pending }
        }));
        store.flush();
    }
    let result = sync_now(state)?;
    Ok(result)
}

#[tauri::command]
pub fn sync_resolve(
    state: tauri::State<'_, AppState>,
    id: String,
    choice: String,
) -> CmdResult<Value> {
    resolve_conflict(&state, &id, &choice)
}

#[tauri::command]
pub fn sync_status(state: tauri::State<'_, AppState>) -> CmdResult<Value> {
    let config = config_of(&state)?;
    let dir = config
        .get("dir")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let enabled = config
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let unlocked = state
        .sync
        .kek
        .lock()
        .map(|kek| kek.is_some())
        .unwrap_or(false);
    let file_exists = !dir.is_empty() && Path::new(&dir).join(SYNC_FILE).exists();
    Ok(json!({
        "enabled": enabled,
        "dir": dir,
        "unlocked": unlocked,
        "fileExists": file_exists,
        "lastSync": config.get("lastSync").and_then(Value::as_i64).unwrap_or(0),
        "remember": config.get("remember").and_then(Value::as_bool).unwrap_or(false),
        "lastError": config.get("lastError").and_then(Value::as_str).unwrap_or(""),
        "lastConflicts": config
            .get("lastConflicts")
            .and_then(Value::as_array)
            .map(|items| items.len())
            .unwrap_or(0),
    }))
}

/// 推荐同步目录：优先 iCloud Drive，否则用户主目录下的 EasyTranslateSync。
#[tauri::command]
pub fn sync_default_dir() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let icloud = Path::new(&home).join("Library/Mobile Documents/com~apple~CloudDocs");
    if icloud.is_dir() {
        icloud.join("EasyTranslate").display().to_string()
    } else {
        Path::new(&home)
            .join("EasyTranslateSync")
            .display()
            .to_string()
    }
}

/// 应用内目录浏览：列出一级子目录，供设置页选择同步目录。
#[tauri::command]
pub fn sync_browse(path: Option<String>) -> CmdResult<Value> {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut dir = PathBuf::from(path.unwrap_or_else(|| home.clone()));
    while !dir.is_dir() {
        match dir.parent().map(PathBuf::from) {
            Some(parent) => dir = parent,
            None => {
                dir = PathBuf::from(&home);
                break;
            }
        }
    }
    let mut dirs = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_dir() {
                continue;
            }
            dirs.push(json!({
                "name": name,
                "path": entry.path().display().to_string(),
            }));
        }
    }
    dirs.sort_by(|a, b| {
        a.get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase()
            .cmp(
                &b.get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_lowercase(),
            )
    });
    dirs.truncate(300);
    Ok(json!({
        "path": dir.display().to_string(),
        "parent": dir.parent().map(|parent| parent.display().to_string()),
        "dirs": dirs,
    }))
}

#[tauri::command]
pub async fn sync_pick_dir(
    app: tauri::AppHandle,
    window: tauri::WebviewWindow,
) -> CmdResult<Option<String>> {
    use tauri_plugin_dialog::DialogExt;
    // 非阻塞选择器：设置父窗口，避免对话框出现在其他窗口后面
    let (tx, rx) = std::sync::mpsc::channel();
    app.dialog()
        .file()
        .set_parent(&window)
        .pick_folder(move |path| {
            let _ = tx.send(path);
        });
    let picked = tauri::async_runtime::spawn_blocking(move || {
        rx.recv_timeout(std::time::Duration::from_secs(300))
            .ok()
            .flatten()
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(picked
        .and_then(|file| file.into_path().ok())
        .map(|path| path.display().to_string()))
}

#[tauri::command]
pub fn sync_enable(
    state: tauri::State<'_, AppState>,
    dir: String,
    passphrase: String,
    remember: Option<bool>,
) -> CmdResult<Value> {
    let remember = remember.unwrap_or(false);
    if passphrase.trim().len() < 8 {
        return Err("同步口令至少 8 位".to_string());
    }
    let dir_path = PathBuf::from(&dir);
    std::fs::create_dir_all(&dir_path).map_err(|e| format!("无法创建同步目录：{e}"))?;
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|_| "无法生成随机盐".to_string())?;
    let key = derive_kek(&passphrase, &salt, DEFAULT_M, DEFAULT_T, DEFAULT_P)?;
    let (local, tombstones) = load_local(&state)?;
    let payload = current_payload(&state, &local, &tombstones);
    write_remote(&dir_path, &key, &payload)?;
    {
        let mut store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
        store.update_settings(&json!({
            "sync": {
                "enabled": true,
                "dir": dir,
                "salt": B64.encode(salt),
                "m": DEFAULT_M,
                "t": DEFAULT_T,
                "p": DEFAULT_P,
                "lastSync": now_ms(),
                "remember": remember,
            }
        }));
        store.flush();
    }
    if remember {
        let _ = remember_key(&key);
    } else {
        forget_key();
    }
    *state
        .sync
        .kek
        .lock()
        .map_err(|_| "同步状态不可用".to_string())? = Some(key);
    Ok(json!({ "enabled": true, "accounts": local.len() }))
}

#[tauri::command]
pub fn sync_disable(state: tauri::State<'_, AppState>) -> CmdResult<()> {
    let mut store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
    store.update_settings(&json!({
        "sync": { "enabled": false, "lastSync": 0 }
    }));
    store.flush();
    drop(store);
    *state
        .sync
        .kek
        .lock()
        .map_err(|_| "同步状态不可用".to_string())? = None;
    forget_key();
    Ok(())
}

#[tauri::command]
pub fn sync_unlock(state: tauri::State<'_, AppState>, passphrase: String) -> CmdResult<Value> {
    unlock(&state, &passphrase)?;
    sync_now(&state)
}

#[tauri::command]
pub fn sync_run(state: tauri::State<'_, AppState>) -> CmdResult<Value> {
    sync_now(&state)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(id: &str, ts: i64, secret: &str) -> TotpAccount {
        TotpAccount {
            id: id.to_string(),
            issuer: id.to_string(),
            account: "me".to_string(),
            secret: secret.to_string(),
            algorithm: "SHA1".to_string(),
            digits: 6,
            period: 30,
            created_at: 0,
            remark: None,
            updated_at: Some(ts),
        }
    }

    #[test]
    fn merge_keeps_newer_and_union() {
        let local = vec![account("a", 100, "AAA"), account("b", 50, "BBB")];
        let remote = SyncPayload {
            v: 1,
            updated_at: 200,
            accounts: vec![account("a", 90, "OLD"), account("c", 120, "CCC")],
            tombstones: BTreeMap::new(),
        };
        let (merged, _) = merge(&local, &BTreeMap::new(), &remote);
        let ids: Vec<&str> = merged.iter().map(|item| item.id.as_str()).collect();
        assert!(ids.contains(&"a") && ids.contains(&"b") && ids.contains(&"c"));
        let a = merged.iter().find(|item| item.id == "a").unwrap();
        assert_eq!(a.secret, "AAA");
    }

    #[test]
    fn tombstones_remove_old_accounts() {
        let local = vec![account("a", 100, "AAA"), account("b", 50, "BBB")];
        let mut tombstones = BTreeMap::new();
        tombstones.insert("b".to_string(), 80);
        let remote = SyncPayload::default();
        let (merged, _) = merge(&local, &tombstones, &remote);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].id, "a");
    }

    #[test]
    fn sync_now_writes_and_merges() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("et-sync-test-{stamp}"));
        let sync_dir = root.join("cloud");
        std::fs::create_dir_all(&root).unwrap();
        let mut state = AppState::new(root.join("store"));
        state.vault = crate::auth::Vault::with_test_key(vec![7u8; 32]);
        let accounts = vec![account("a", 100, "AAA")];
        save_local(&state, &accounts, &BTreeMap::new()).unwrap();

        let passphrase = "correct horse battery";
        let salt = [9u8; 16];
        let key = derive_kek(passphrase, &salt, 4096, 1, 1).unwrap();
        state.store.lock().unwrap().update_settings(&json!({
            "sync": {
                "enabled": true,
                "dir": sync_dir.display().to_string(),
                "salt": B64.encode(salt),
                "m": 4096,
                "t": 1,
                "p": 1
            }
        }));
        *state.sync.kek.lock().unwrap() = Some(key.clone());

        let result = sync_now(&state).unwrap();
        assert_eq!(result["accounts"], 1);
        assert!(sync_dir.join(SYNC_FILE).exists());
        let remote = read_remote(&sync_dir, key.as_slice()).unwrap().unwrap();
        assert_eq!(remote.accounts.len(), 1);
        assert_eq!(remote.accounts[0].secret, "AAA");

        let mut more = accounts.clone();
        more.push(account("b", 200, "BBB"));
        save_local(&state, &more, &BTreeMap::new()).unwrap();
        let result = sync_now(&state).unwrap();
        assert_eq!(result["accounts"], 2);
        let remote = read_remote(&sync_dir, key.as_slice()).unwrap().unwrap();
        assert_eq!(remote.accounts.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unlock_then_sync_pulls_remote() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("et-sync-pull-{stamp}"));
        let sync_dir = root.join("cloud");
        std::fs::create_dir_all(&sync_dir).unwrap();
        let passphrase = "correct horse battery";
        let salt = [3u8; 16];
        let key = derive_kek(passphrase, &salt, 4096, 1, 1).unwrap();

        let mut device_a = AppState::new(root.join("store-a"));
        device_a.vault = crate::auth::Vault::with_test_key(vec![1u8; 32]);
        let accounts = vec![account("a", 100, "AAA")];
        save_local(&device_a, &accounts, &BTreeMap::new()).unwrap();
        device_a.store.lock().unwrap().update_settings(&json!({
            "sync": {
                "enabled": true,
                "dir": sync_dir.display().to_string(),
                "salt": B64.encode(salt),
                "m": 4096,
                "t": 1,
                "p": 1
            }
        }));
        *device_a.sync.kek.lock().unwrap() = Some(key.clone());
        sync_now(&device_a).unwrap();

        let mut device_b = AppState::new(root.join("store-b"));
        device_b.vault = crate::auth::Vault::with_test_key(vec![2u8; 32]);
        save_local(&device_b, &[], &BTreeMap::new()).unwrap();
        device_b.store.lock().unwrap().update_settings(&json!({
            "sync": {
                "enabled": true,
                "dir": sync_dir.display().to_string(),
                "salt": B64.encode(salt),
                "m": 4096,
                "t": 1,
                "p": 1
            }
        }));
        unlock(&device_b, passphrase).unwrap();
        sync_now(&device_b).unwrap();
        let (local, _) = load_local(&device_b).unwrap();
        assert_eq!(local.len(), 1);
        assert_eq!(local[0].secret, "AAA");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sync_failure_records_last_error() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("et-sync-fail-{stamp}"));
        std::fs::create_dir_all(&root).unwrap();
        let mut state = AppState::new(root.join("store"));
        state.vault = crate::auth::Vault::with_test_key(vec![5u8; 32]);
        save_local(&state, &[], &BTreeMap::new()).unwrap();
        let salt = [1u8; 16];
        state.store.lock().unwrap().update_settings(&json!({
            "sync": {
                "enabled": true,
                "dir": root.join("missing-dir").join("sub"),
                "salt": B64.encode(salt),
                "m": 4096,
                "t": 1,
                "p": 1
            }
        }));
        *state.sync.kek.lock().unwrap() =
            Some(derive_kek("pass phrase", &salt, 4096, 1, 1).unwrap());
        // 把目录位置指向一个文件，制造写入失败
        let blocker = root.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        state.store.lock().unwrap().update_settings(&json!({
            "sync": { "dir": blocker.display().to_string() }
        }));
        assert!(sync_now(&state).is_err());
        let config = config_of(&state).unwrap();
        assert!(!config
            .get("lastError")
            .and_then(Value::as_str)
            .unwrap_or("")
            .is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn browse_lists_only_visible_directories() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("et-sync-browse-{stamp}"));
        std::fs::create_dir_all(root.join("zeta")).unwrap();
        std::fs::create_dir_all(root.join("alpha")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::write(root.join("file.txt"), b"x").unwrap();
        let result = sync_browse(Some(root.display().to_string())).unwrap();
        let names: Vec<&str> = result["dirs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["alpha", "zeta"]);
        assert_eq!(result["path"], root.display().to_string());
        let fallback = sync_browse(Some(root.join("nope/child").display().to_string())).unwrap();
        assert_eq!(fallback["path"], root.display().to_string());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn detect_conflicts_after_last_sync() {
        let local = vec![account("a", 100, "LOCAL"), account("b", 100, "SAME")];
        let remote = vec![account("a", 120, "REMOTE"), account("b", 120, "SAME")];
        let conflicts = detect_conflicts(&local, &remote, 50);
        assert_eq!(conflicts, vec!["a".to_string()]);
        let none = detect_conflicts(&local, &remote, 150);
        assert!(none.is_empty());
    }

    fn conflict_fixture(
        root: &Path,
        local_secret: &str,
    ) -> (AppState, AppState, Zeroizing<Vec<u8>>) {
        let sync_dir = root.join("cloud");
        std::fs::create_dir_all(&sync_dir).unwrap();
        let salt = [4u8; 16];
        let key = derive_kek("pass phrase", &salt, 4096, 1, 1).unwrap();

        let mut device_a = AppState::new(root.join("store-a"));
        device_a.vault = crate::auth::Vault::with_test_key(vec![9u8; 32]);
        let remote_payload = SyncPayload {
            v: 1,
            updated_at: 1,
            accounts: vec![account("a", 120, "REMOTE")],
            tombstones: BTreeMap::new(),
        };
        write_remote(&sync_dir, &key, &remote_payload).unwrap();

        let mut device_b = AppState::new(root.join("store-b"));
        device_b.vault = crate::auth::Vault::with_test_key(vec![8u8; 32]);
        save_local(
            &device_b,
            &[account("a", 100, local_secret)],
            &BTreeMap::new(),
        )
        .unwrap();
        device_b.store.lock().unwrap().update_settings(&json!({
            "sync": {
                "enabled": true,
                "dir": sync_dir.display().to_string(),
                "salt": B64.encode(salt),
                "m": 4096,
                "t": 1,
                "p": 1,
                "lastSync": 0
            }
        }));
        *device_b.sync.kek.lock().unwrap() = Some(key.clone());
        (device_a, device_b, key)
    }

    #[test]
    fn conflict_blocks_until_resolved() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("et-sync-conflict-{stamp}"));
        std::fs::create_dir_all(&root).unwrap();
        let (_device_a, device_b, key) = conflict_fixture(&root, "LOCAL");
        let sync_dir = root.join("cloud");

        let result = sync_now(&device_b).unwrap();
        assert_eq!(result["conflicts"], 1);
        let (local, _) = load_local(&device_b).unwrap();
        assert_eq!(local[0].secret, "LOCAL", "冲突账号应保留本机版本");

        resolve_conflict(&device_b, "a", "remote").unwrap();
        let (local, _) = load_local(&device_b).unwrap();
        assert_eq!(local[0].secret, "REMOTE", "选择云端后应使用云端版本");
        let remote = read_remote(&sync_dir, key.as_slice()).unwrap().unwrap();
        assert_eq!(remote.accounts[0].secret, "REMOTE");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn conflict_resolve_local_wins() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("et-sync-conflict-local-{stamp}"));
        std::fs::create_dir_all(&root).unwrap();
        let (_device_a, device_b, key) = conflict_fixture(&root, "LOCAL");
        let sync_dir = root.join("cloud");
        sync_now(&device_b).unwrap();
        resolve_conflict(&device_b, "a", "local").unwrap();
        let (local, _) = load_local(&device_b).unwrap();
        assert_eq!(local[0].secret, "LOCAL");
        let remote = read_remote(&sync_dir, key.as_slice()).unwrap().unwrap();
        assert_eq!(remote.accounts[0].secret, "LOCAL", "保留本机后应推送到云端");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn encrypt_round_trip() {
        let key = derive_kek("correct horse battery", b"0123456789abcdef", 4096, 1, 1).unwrap();
        let payload = SyncPayload {
            v: 1,
            updated_at: 1,
            accounts: vec![account("a", 1, "AAA")],
            tombstones: BTreeMap::new(),
        };
        let encrypted = encrypt_payload(&key, &payload).unwrap();
        let decrypted = decrypt_payload(&key, &encrypted).unwrap();
        assert_eq!(decrypted.accounts.len(), 1);
        let bad = derive_kek("wrong passphrase", b"0123456789abcdef", 4096, 1, 1).unwrap();
        assert!(decrypt_payload(&bad, &encrypted).is_err());
    }
}
