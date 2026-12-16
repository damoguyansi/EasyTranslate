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
use std::sync::Mutex;
use zeroize::Zeroizing;

use crate::auth::KEYRING_SERVICE;
use crate::state::AppState;
use crate::sync_remote::{is_conflict, RemoteKind, SYNC_FILE, WEBDAV_PASSWORD_ACCOUNT};
use tauri::{Emitter, Manager};

const KEYCHAIN_ACCOUNT: &str = "sync-kek";
const DEFAULT_M: u32 = 65536;
const DEFAULT_T: u32 = 3;
const DEFAULT_P: u32 = 1;
/// 远端文件里的 KDF 参数不可信：下限防恶意服务器降级后离线爆破，上限防超大内存拖垮进程。
#[cfg(not(test))]
const MIN_M: u32 = 19_456;
#[cfg(test)]
const MIN_M: u32 = 4096;
#[cfg(not(test))]
const MIN_T: u32 = 2;
#[cfg(test)]
const MIN_T: u32 = 1;
const MAX_M: u32 = 1 << 20;
const MAX_T: u32 = 10;
const MAX_P: u32 = 8;

type CmdResult<T> = Result<T, String>;

#[derive(Default)]
pub struct SyncState {
    pub kek: Mutex<Option<Zeroizing<Vec<u8>>>>,
    /// 串行化所有同步入口，避免自动推送/手动同步并发写坏本地或远端。
    pub lock: Mutex<()>,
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

#[derive(Clone, Debug)]
pub struct KdfParams {
    pub salt: Vec<u8>,
    pub m: u32,
    pub t: u32,
    pub p: u32,
}

impl KdfParams {
    fn from_config(config: &Value) -> Option<Self> {
        let salt = B64
            .decode(config.get("salt").and_then(Value::as_str)?)
            .ok()?;
        if salt.len() != 16 {
            return None;
        }
        Some(Self {
            salt,
            m: config
                .get("m")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_M as u64) as u32,
            t: config
                .get("t")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_T as u64) as u32,
            p: config
                .get("p")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_P as u64) as u32,
        })
    }

    /// 新设备从远端密文里读 KDF 参数（salt 随密文存储，不是秘密）。
    /// 旧文件缺 salt 时返回 `Ok(None)`；参数超出安全范围时报错。
    fn from_remote(raw: &Value) -> Result<Option<Self>, String> {
        let Some(salt) = raw
            .get("s")
            .and_then(Value::as_str)
            .and_then(|value| B64.decode(value).ok())
            .filter(|salt| salt.len() == 16)
        else {
            return Ok(None);
        };
        let field = |key: &str, default: u32| {
            raw.get(key)
                .and_then(Value::as_u64)
                .unwrap_or(default as u64)
        };
        let (m, t, p) = (
            field("m", DEFAULT_M),
            field("t", DEFAULT_T),
            field("p", DEFAULT_P),
        );
        let in_range = (MIN_M as u64..=MAX_M as u64).contains(&m)
            && (MIN_T as u64..=MAX_T as u64).contains(&t)
            && (1..=MAX_P as u64).contains(&p);
        if !in_range {
            return Err(format!(
                "云端同步文件的口令派生参数异常（m={m}, t={t}, p={p}），已拒绝使用"
            ));
        }
        Ok(Some(Self {
            salt,
            m: m as u32,
            t: t as u32,
            p: p as u32,
        }))
    }

    fn random() -> Result<Self, String> {
        let mut salt = vec![0u8; 16];
        getrandom::fill(&mut salt).map_err(|_| "无法生成随机盐".to_string())?;
        Ok(Self {
            salt,
            m: DEFAULT_M,
            t: DEFAULT_T,
            p: DEFAULT_P,
        })
    }

    /// 旧版同步文件没有携带 KDF 参数，salt 只保存在旧电脑的 settings.sync 里。
    /// 旧版实现始终使用默认的 m/t/p，因此这里允许用户只补填 Base64 salt。
    fn from_legacy_salt(salt_b64: &str) -> Option<Self> {
        let salt = B64.decode(salt_b64.trim()).ok()?;
        if salt.len() != 16 {
            return None;
        }
        Some(Self {
            salt,
            m: DEFAULT_M,
            t: DEFAULT_T,
            p: DEFAULT_P,
        })
    }

    fn derive(&self, passphrase: &str) -> Result<Zeroizing<Vec<u8>>, String> {
        derive_kek(passphrase, &self.salt, self.m, self.t, self.p)
    }
}

/// 解析远端密文的 KDF 参数：优先用密文自带的；旧格式没有时依次尝试用户填写的旧 salt、
/// 本机旧版配置里的 salt/m/t/p。返回 `Ok(None)` 表示三方都没有可用参数；
/// 密文自带参数超出安全范围时返回 Err（由 `KdfParams::from_remote` 拒绝）。
fn params_for_remote(
    raw: &Value,
    local_config: &Value,
    legacy_salt: Option<&str>,
) -> Result<Option<KdfParams>, String> {
    if let Some(params) = KdfParams::from_remote(raw)? {
        return Ok(Some(params));
    }
    if let Some(params) = legacy_salt
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(KdfParams::from_legacy_salt)
    {
        return Ok(Some(params));
    }
    Ok(KdfParams::from_config(local_config))
}

fn missing_legacy_salt_error() -> String {
    "云端同步文件来自旧版本且缺少 salt；本机也没有旧版同步配置。请先在原来启用同步的电脑升级并重新同步，或在「旧版同步修复」中填入旧电脑 store.json 的 settings.sync.salt（Base64）".to_string()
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

fn encrypt_payload(key: &[u8], payload: &SyncPayload, params: &KdfParams) -> Result<Value, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| "同步密钥无效".to_string())?;
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let plain = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
    let encrypted = cipher
        .encrypt(&nonce, plain.as_slice())
        .map_err(|_| "同步加密失败".to_string())?;
    Ok(json!({
        "v": 1,
        "s": B64.encode(&params.salt),
        "m": params.m,
        "t": params.t,
        "p": params.p,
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

/// 同一账号在两端内容不同 → 冲突（与时钟无关，避免设备时间偏差漏判）。
pub fn detect_conflicts(local: &[TotpAccount], remote: &[TotpAccount]) -> Vec<String> {
    let mut conflicts = Vec::new();
    for local_account in local {
        let Some(remote_account) = remote.iter().find(|item| item.id == local_account.id) else {
            continue;
        };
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

/// 冲突记录的明文部分：只留展示用元数据，`local` / `remote`（含 secret）另行加密存放。
fn pending_metadata(pending: &[Value]) -> Vec<Value> {
    pending
        .iter()
        .map(|item| {
            let mut item = item.clone();
            if let Some(object) = item.as_object_mut() {
                object.remove("local");
                object.remove("remote");
            }
            item
        })
        .collect()
}

/// 4.0.0 曾把含 secret 的冲突详情明文写进 store.json；启动时剔除（不碰钥匙串）。
pub fn scrub_plaintext_conflicts(state: &AppState) {
    let Ok(mut store) = state.store.lock() else {
        return;
    };
    let pending = store.setting("sync/pendingConflicts");
    let Some(items) = pending.as_array() else {
        return;
    };
    if !items
        .iter()
        .any(|item| item.get("local").is_some() || item.get("remote").is_some())
    {
        return;
    }
    store.update_settings(&json!({
        "sync": { "pendingConflicts": pending_metadata(items) }
    }));
    store.flush();
}

/// 前端字段可能扁平或嵌套，统一成 RemoteKind 期望的结构。
fn normalize_provider(provider: &Value) -> Result<Value, String> {
    let kind = provider.get("kind").and_then(Value::as_str).unwrap_or("");
    let nested = |key: &str, field: &str| {
        provider
            .get(key)
            .and_then(|value| value.get(field))
            .or_else(|| provider.get(field))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    match kind {
        "icloud" => Ok(json!({ "kind": "icloud" })),
        "webdav" => Ok(json!({
            "kind": "webdav",
            "webdav": {
                "url": nested("webdav", "url"),
                "username": nested("webdav", "username"),
            },
            "password": provider.get("password").and_then(Value::as_str).unwrap_or(""),
        })),
        _ => Err("请选择同步服务".to_string()),
    }
}

fn webdav_password() -> Option<String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, WEBDAV_PASSWORD_ACCOUNT).ok()?;
    entry.get_password().ok()
}

fn remember_webdav_password(password: &str) -> Result<(), String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, WEBDAV_PASSWORD_ACCOUNT)
        .map_err(|e| format!("无法访问钥匙串：{e}"))?;
    entry
        .set_password(password)
        .map_err(|e| format!("写入钥匙串失败：{e}"))
}

fn forget_webdav_password() {
    if let Ok(entry) = keyring::Entry::new(KEYRING_SERVICE, WEBDAV_PASSWORD_ACCOUNT) {
        let _ = entry.delete_credential();
    }
}

fn remote_for(state: &AppState) -> Result<(RemoteKind, Value), String> {
    let config = config_of(state)?;
    if config.get("enabled").and_then(Value::as_bool) != Some(true) {
        return Err("同步未启用".to_string());
    }
    let password = webdav_password();
    let remote = RemoteKind::from_config(&config, password)?;
    Ok((remote, config))
}

#[cfg(test)]
fn remote_read_payload(
    remote: &RemoteKind,
    key: &[u8],
) -> Result<Option<(SyncPayload, Option<String>)>, String> {
    let Some((bytes, etag)) = remote.read()? else {
        return Ok(None);
    };
    let raw: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("同步文件格式无效：{e}"))?;
    Ok(Some((decrypt_payload(key, &raw)?, etag)))
}

fn remote_write_payload(
    remote: &RemoteKind,
    key: &[u8],
    payload: &SyncPayload,
    params: &KdfParams,
    if_match: Option<&str>,
) -> Result<Option<String>, String> {
    let encrypted = encrypt_payload(key, payload, params)?;
    let bytes = serde_json::to_vec(&encrypted).map_err(|e| e.to_string())?;
    remote.write(&bytes, if_match)
}

fn sync_config(store: &crate::store::Store) -> Value {
    store.setting("sync")
}

fn config_of(state: &AppState) -> Result<Value, String> {
    let store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
    Ok(sync_config(&store))
}

/// 旧版本账号可能没有 _ts：用 created_at 作为初始时间，避免合并时被当成 0 覆盖。
fn normalize_local_timestamps(state: &AppState) -> Result<(), String> {
    let _vault_guard = lock_vault(state)?;
    let (mut accounts, tombstones) = load_local(state)?;
    let mut changed = false;
    for account in &mut accounts {
        if account.updated_at.is_none() {
            account.updated_at = Some(account.created_at.max(0));
            changed = true;
        }
    }
    if changed {
        save_local(state, &accounts, &tombstones)?;
    }
    Ok(())
}

fn lock_vault(state: &AppState) -> Result<std::sync::MutexGuard<'_, ()>, String> {
    state
        .vault_lock
        .lock()
        .map_err(|_| "保险箱状态不可用".to_string())
}

fn load_local(state: &AppState) -> Result<(Vec<TotpAccount>, BTreeMap<String, i64>), String> {
    // 走 Auth 的同一入口：先把旧版 Electron 保险箱迁移/合并到 v3，再参与同步，
    // 避免同步先读到空保险箱并把旧账号覆盖掉。
    let (accounts, _) = crate::auth_commands::load_accounts(state)?;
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
    let max_ts = previous
        .as_ref()
        .map(|list| {
            list.iter()
                .filter_map(|item| item.updated_at)
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0);
    // 时钟回拨时也保证本地时间戳单调递增
    let now = now_ms().max(max_ts.saturating_add(1));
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
    // 「记住此设备」里的密钥可能来自旧同步配置。先拿它实际解一次云端文件；
    // 解不开就丢弃旧的记住密钥并回到锁定状态，让用户用新口令解锁，
    // 而不是顶着「已解锁」的状态一直同步失败。
    if let Ok((remote, _)) = remote_for(&state) {
        if let Ok(Some((bytes, _))) = remote.read() {
            if let Ok(raw) = serde_json::from_slice::<Value>(&bytes) {
                if raw.get("d").is_some() && decrypt_payload(&key, &raw).is_err() {
                    forget_key();
                    return Ok(false);
                }
            }
        }
    }
    *state
        .sync
        .kek
        .lock()
        .map_err(|_| "同步状态不可用".to_string())? = Some(key);
    Ok(true)
}

pub fn unlock(state: &AppState, passphrase: &str) -> CmdResult<()> {
    let config = config_of(state)?;
    let enabled = config.get("enabled").and_then(Value::as_bool) == Some(true);
    // 远端不可达时无法校验，只能先按本机参数解锁；能读到远端就必须解密成功
    let remote_raw: Option<Value> = if enabled {
        remote_for(state)
            .ok()
            .and_then(|(remote, _)| remote.read().ok().flatten())
            .and_then(|(bytes, _)| serde_json::from_slice(&bytes).ok())
    } else {
        None
    };
    let remote_params = match &remote_raw {
        Some(raw) => KdfParams::from_remote(raw)?,
        None => None,
    };
    let params = remote_params
        .clone()
        .or_else(|| KdfParams::from_config(&config))
        .ok_or_else(|| "尚未启用同步".to_string())?;
    let key = params.derive(passphrase)?;
    if let Some(raw) = &remote_raw {
        decrypt_payload(&key, raw)?;
    }
    if let Some(remote_params) = remote_params {
        if let Ok(mut store) = state.store.lock() {
            store.update_settings(&json!({
                "sync": {
                    "salt": B64.encode(&remote_params.salt),
                    "m": remote_params.m,
                    "t": remote_params.t,
                    "p": remote_params.p,
                }
            }));
            store.flush();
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
    let _guard = state
        .sync
        .lock
        .lock()
        .map_err(|_| "同步状态不可用".to_string())?;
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
            // 云端口令已变化或本机旧密钥已失效：清掉内存与钥匙串中的旧密钥，
            // 让 UI 回到「需要输入口令」，下次解锁会按远端密文里的新 KDF 参数派生。
            if error.contains("口令不正确") || error.contains("同步密钥无效") {
                if let Ok(mut kek) = state.sync.kek.lock() {
                    *kek = None;
                }
                forget_key();
            }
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

fn retryable_sync_error(error: &str) -> bool {
    const RETRY: [&str; 6] = [
        "连接失败",
        "上传失败",
        "读取失败",
        "请求过于频繁",
        "timed out",
        "timeout",
    ];
    RETRY.iter().any(|keyword| error.contains(keyword))
}

fn decrypt_remote_entries(
    remote: &RemoteKind,
    key: &[u8],
) -> Result<Vec<(SyncPayload, Option<String>, String)>, String> {
    let mut out = Vec::new();
    for entry in remote.read_all()? {
        let raw: Value = serde_json::from_slice(&entry.bytes)
            .map_err(|e| format!("同步文件 {} 格式无效：{e}", entry.name))?;
        let payload = decrypt_payload(key, &raw)?;
        out.push((payload, entry.etag, entry.name));
    }
    Ok(out)
}

fn payload_equivalent(left: &SyncPayload, right: &SyncPayload) -> bool {
    let accounts_equal =
        serde_json::to_value(&left.accounts).ok() == serde_json::to_value(&right.accounts).ok();
    accounts_equal && left.tombstones == right.tombstones
}

fn sync_once(
    state: &AppState,
    key: &[u8],
    remote: &RemoteKind,
    params: &KdfParams,
) -> CmdResult<Value> {
    let entries = decrypt_remote_entries(remote, key)?;
    let vault_guard = lock_vault(state)?;
    let (local, tombstones) = load_local(state)?;
    let mut merged = local.clone();
    let mut merged_tombstones = tombstones.clone();
    let mut conflicts: Vec<String> = Vec::new();
    let mut pending: Vec<Value> = Vec::new();
    let mut etag: Option<String> = None;
    let mut main_payload: Option<SyncPayload> = None;
    let mut remote_count = 0;

    for (remote_payload, entry_etag, name) in entries {
        remote_count += remote_payload.accounts.len();
        let entry_conflicts = detect_conflicts(&local, &remote_payload.accounts);
        conflicts.extend(entry_conflicts.clone());
        pending.extend(conflict_details(
            &local,
            &remote_payload.accounts,
            &entry_conflicts,
        ));
        let (next, next_tombstones) = merge(&merged, &merged_tombstones, &remote_payload);
        merged = next;
        merged_tombstones = next_tombstones;
        if name == SYNC_FILE {
            etag = entry_etag;
            main_payload = Some(remote_payload.clone());
        }
    }
    conflicts.sort();
    conflicts.dedup();
    pending.sort_by(|a, b| {
        a.get("id")
            .and_then(Value::as_str)
            .cmp(&b.get("id").and_then(Value::as_str))
    });
    pending.dedup_by(|a, b| {
        a.get("id").and_then(Value::as_str) == b.get("id").and_then(Value::as_str)
    });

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
    save_local(state, &merged, &merged_tombstones)?;
    let sealed = state.vault.seal(json!(pending).to_string().as_bytes())?;
    if let Ok(mut store) = state.store.lock() {
        store.update_settings(&json!({
            "sync": {
                "lastConflicts": conflicts,
                "pendingConflicts": pending_metadata(&pending),
                "pendingSealed": sealed
            }
        }));
        store.flush();
    }
    // 本地已落盘；上传不持锁，期间的本地改动会由它自己的 spawn_push 再同步一次
    drop(vault_guard);
    let payload = current_payload(state, &merged, &merged_tombstones);
    let unchanged = main_payload
        .as_ref()
        .map(|main| payload_equivalent(main, &payload))
        .unwrap_or(false);
    if !unchanged || etag.is_none() {
        remote_write_payload(remote, key, &payload, params, etag.as_deref())?;
    }
    Ok(json!({
        "accounts": merged.len(),
        "updatedAt": payload.updated_at,
        "conflicts": conflicts.len(),
        "remoteAccounts": remote_count,
        "skippedUpload": unchanged
    }))
}

fn sync_now_inner(state: &AppState) -> CmdResult<Value> {
    let key = state
        .sync
        .kek
        .lock()
        .map_err(|_| "同步状态不可用".to_string())?
        .clone()
        .ok_or_else(|| "同步已锁定，请先输入同步口令".to_string())?;
    let (remote, config) = remote_for(state)?;
    let params =
        KdfParams::from_config(&config).ok_or_else(|| "同步配置损坏（缺少 salt）".to_string())?;

    let mut delay = std::time::Duration::from_millis(300);
    for attempt in 0..3 {
        match sync_once(state, &key, &remote, &params) {
            Ok(result) => return Ok(result),
            Err(error) if is_conflict(&error) && attempt < 2 => continue,
            Err(error) if retryable_sync_error(&error) && attempt < 2 => {
                std::thread::sleep(delay);
                delay *= 2;
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    Err("同步冲突（远端同时被修改），请重试".to_string())
}

/// 每 120 秒后台拉取一次（已启用且已解锁时）。
pub fn spawn_periodic(app: tauri::AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(120));
        let Some(state) = app.try_state::<AppState>() else {
            continue;
        };
        let enabled = state
            .store
            .lock()
            .ok()
            .map(|store| store.setting("sync"))
            .and_then(|config| config.get("enabled").and_then(Value::as_bool))
            .unwrap_or(false);
        let unlocked = state
            .sync
            .kek
            .lock()
            .map(|kek| kek.is_some())
            .unwrap_or(false);
        if !enabled || !unlocked {
            continue;
        }
        match sync_now(&state) {
            Ok(_) => {
                let _ = app.emit("sync:changed", json!({}));
            }
            Err(error) => {
                let _ = app.emit("sync:error", json!({ "message": error }));
            }
        }
    });
}

pub fn spawn_push(app: tauri::AppHandle) {
    std::thread::spawn(move || {
        if let Some(state) = app.try_state::<AppState>() {
            let config = match state.store.lock() {
                Ok(store) => store.setting("sync"),
                Err(_) => return,
            };
            if config.get("enabled").and_then(Value::as_bool) != Some(true) {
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
async fn block_on_state<T, F>(app: tauri::AppHandle, task: F) -> CmdResult<T>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> CmdResult<T> + Send + 'static,
{
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = handle.state::<AppState>();
        task(&state)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn sync_run(app: tauri::AppHandle) -> CmdResult<Value> {
    block_on_state(app, sync_now).await
}

#[tauri::command]
pub async fn sync_unlock(app: tauri::AppHandle, passphrase: String) -> CmdResult<Value> {
    block_on_state(app, move |state| sync_unlock_impl(state, &passphrase)).await
}

#[tauri::command]
pub async fn sync_enable(
    app: tauri::AppHandle,
    provider: Value,
    passphrase: String,
    remember: Option<bool>,
    legacy_salt: Option<String>,
) -> CmdResult<Value> {
    block_on_state(app, move |state| {
        sync_enable_impl(state, provider, passphrase, remember, legacy_salt)
    })
    .await
}

#[tauri::command]
pub async fn sync_preview(
    app: tauri::AppHandle,
    provider: Value,
    passphrase: String,
    legacy_salt: Option<String>,
) -> CmdResult<Value> {
    block_on_state(app, move |state| {
        sync_preview_impl(state, provider, passphrase, legacy_salt)
    })
    .await
}

#[tauri::command]
pub async fn sync_update_webdav_password(
    app: tauri::AppHandle,
    password: String,
) -> CmdResult<Value> {
    block_on_state(app, move |state| {
        let config = config_of(state)?;
        if config.get("kind").and_then(Value::as_str) != Some("webdav") {
            return Err("当前不是 WebDAV 同步".to_string());
        }
        if password.trim().is_empty() {
            return Err("密码不能为空".to_string());
        }
        let mut candidate = config.clone();
        candidate["enabled"] = json!(true);
        let remote = RemoteKind::from_config(&candidate, Some(password.clone()))?;
        remote.test()?;
        remember_webdav_password(&password)?;
        if config.get("enabled").and_then(Value::as_bool) == Some(true) {
            let _ = sync_now(state);
        }
        Ok(json!({ "ok": true }))
    })
    .await
}

#[tauri::command]
pub async fn sync_resolve(app: tauri::AppHandle, id: String, choice: String) -> CmdResult<Value> {
    block_on_state(app, move |state| sync_resolve_impl(state, id, choice)).await
}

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
    let _ = remote_for(state)?;
    let _ = state
        .sync
        .kek
        .lock()
        .map_err(|_| "同步状态不可用".to_string())?
        .clone()
        .ok_or_else(|| "同步已锁定".to_string())?;
    let vault_guard = lock_vault(state)?;
    let config = config_of(state)?;
    let (mut local, tombstones) = load_local(state)?;
    let stored = config
        .get("pendingSealed")
        .filter(|value| value.is_object());
    let mut sealed_pending: Vec<Value> = match stored {
        Some(sealed) => serde_json::from_slice(&state.vault.open(sealed)?)
            .map_err(|_| "冲突数据损坏".to_string())?,
        None => Vec::new(),
    };
    let pending_entry = sealed_pending
        .iter()
        .find(|item| item.get("id").and_then(Value::as_str) == Some(id))
        .cloned();
    if pending_entry.is_none() && choice == "remote" {
        return Err("这条冲突记录已失效，请先点击「立即同步」重新检测".to_string());
    }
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
    sealed_pending.retain(|item| item.get("id").and_then(Value::as_str) != Some(id));
    let sealed = state
        .vault
        .seal(json!(sealed_pending).to_string().as_bytes())?;
    if let Ok(mut store) = state.store.lock() {
        store.update_settings(&json!({
            "sync": { "pendingConflicts": pending, "pendingSealed": sealed }
        }));
        store.flush();
    }
    // sync_now 会先拿 sync.lock 再拿 vault_lock，这里必须先释放，避免反序加锁死锁
    drop(vault_guard);
    let result = sync_now(state)?;
    Ok(result)
}

fn sync_resolve_impl(state: &AppState, id: String, choice: String) -> CmdResult<Value> {
    resolve_conflict(state, &id, &choice)
}

#[tauri::command]
pub async fn sync_reset_legacy(app: tauri::AppHandle, provider: Value) -> CmdResult<Value> {
    block_on_state(app, move |_state| sync_reset_legacy_impl(provider)).await
}

/// 仅归档「明确是旧格式且不含 salt」的 auth.sync：先写 `.legacy-<ts>.bak`，再移除原文件。
/// 新格式、损坏文件或不像同步文件的 JSON 都拒绝处理。
fn sync_reset_legacy_impl(provider: Value) -> CmdResult<Value> {
    let mut config = normalize_provider(&provider)?;
    let password = config
        .get("password")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(webdav_password);
    config["enabled"] = json!(true);
    let remote = RemoteKind::from_config(&config, password)?;
    let Some((bytes, _)) = remote.read()? else {
        return Ok(json!({ "archived": false, "backups": [] }));
    };
    let raw: Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("远端 auth.sync 不是有效 JSON，未做改动：{e}"))?;
    if KdfParams::from_remote(&raw)?.is_some() {
        return Err("云端同步文件已携带新格式参数，不需要归档；未做改动".to_string());
    }
    let looks_like_legacy = raw.get("v").and_then(Value::as_u64) == Some(1)
        && raw.get("n").and_then(Value::as_str).is_some()
        && raw.get("d").and_then(Value::as_str).is_some();
    if !looks_like_legacy {
        return Err("云端 auth.sync 不是可识别的旧版同步文件，未做改动".to_string());
    }
    let backups = remote.archive_legacy(now_ms())?;
    Ok(json!({ "archived": !backups.is_empty(), "backups": backups }))
}

/// 合并预览：不写任何数据，返回云端/本机账号数与潜在冲突。
fn sync_preview_impl(
    state: &AppState,
    provider: Value,
    passphrase: String,
    legacy_salt: Option<String>,
) -> CmdResult<Value> {
    let mut config = normalize_provider(&provider)?;
    let password = config
        .get("password")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(webdav_password);
    config["enabled"] = json!(true);
    let remote = RemoteKind::from_config(&config, password)?;
    let entries = remote.read_all()?;
    let local_config = config_of(state)?;
    if entries.is_empty() {
        let (local, _) = load_local(state)?;
        return Ok(json!({
            "hasRemote": false,
            "remoteAccounts": 0,
            "localAccounts": local.len(),
            "added": 0,
            "localOnly": local.len(),
            "conflicts": 0
        }));
    }
    let local = load_local(state)?.0;
    let mut remote_accounts = Vec::new();
    for entry in entries {
        let raw: Value = serde_json::from_slice(&entry.bytes)
            .map_err(|e| format!("同步文件 {} 格式无效：{e}", entry.name))?;
        let params = params_for_remote(&raw, &local_config, legacy_salt.as_deref())?
            .ok_or_else(missing_legacy_salt_error)?;
        let key = params.derive(&passphrase)?;
        let payload = decrypt_payload(&key, &raw)?;
        remote_accounts.extend(payload.accounts);
    }
    let local_ids: std::collections::HashSet<&str> =
        local.iter().map(|item| item.id.as_str()).collect();
    let remote_ids: std::collections::HashSet<&str> = remote_accounts
        .iter()
        .map(|item| item.id.as_str())
        .collect();
    let added = remote_ids.difference(&local_ids).count();
    let local_only = local_ids.difference(&remote_ids).count();
    let mut conflicts = 0;
    for local_account in &local {
        if let Some(remote_account) = remote_accounts
            .iter()
            .find(|item| item.id == local_account.id)
        {
            if local_account.secret != remote_account.secret
                || local_account.issuer != remote_account.issuer
                || local_account.account != remote_account.account
                || local_account.remark != remote_account.remark
            {
                conflicts += 1;
            }
        }
    }
    Ok(json!({
        "hasRemote": true,
        "remoteAccounts": remote_accounts.len(),
        "localAccounts": local.len(),
        "added": added,
        "localOnly": local_only,
        "conflicts": conflicts
    }))
}

#[tauri::command]
pub fn sync_status(state: tauri::State<'_, AppState>) -> CmdResult<Value> {
    let config = config_of(&state)?;
    let enabled = config
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let kind = config.get("kind").and_then(Value::as_str).unwrap_or("");
    // 状态查询不读钥匙串，避免每次打开设置/Auth 都触发系统授权
    let label = match kind {
        "icloud" => "iCloud Drive".to_string(),
        "webdav" => {
            let url = config
                .get("webdav")
                .and_then(|value| value.get("url"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if url.is_empty() {
                "WebDAV".to_string()
            } else {
                format!("WebDAV · {url}")
            }
        }
        "" if config.get("dir").and_then(Value::as_str).is_some() => "本地文件夹（旧）".to_string(),
        "" => "未配置".to_string(),
        _ => "本地文件夹（旧）".to_string(),
    };
    let unlocked = state
        .sync
        .kek
        .lock()
        .map(|kek| kek.is_some())
        .unwrap_or(false);
    Ok(json!({
        "enabled": enabled,
        "kind": kind,
        "label": label,
        "icloudAvailable": crate::sync_remote::icloud_available(),
        "webdav": {
            "url": config.get("webdav").and_then(|v| v.get("url")).and_then(Value::as_str).unwrap_or(""),
            "username": config.get("webdav").and_then(|v| v.get("username")).and_then(Value::as_str).unwrap_or(""),
        },
        "unlocked": unlocked,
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

#[tauri::command]
pub async fn sync_test(provider: Value) -> CmdResult<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut config = normalize_provider(&provider)?;
        let password = config
            .get("password")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or_else(webdav_password);
        config["enabled"] = json!(true);
        let remote = RemoteKind::from_config(&config, password)?;
        let message = remote.test()?;
        Ok(json!({ "ok": true, "label": remote.label(), "message": message }))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn sync_enable_impl(
    state: &AppState,
    provider: Value,
    passphrase: String,
    remember: Option<bool>,
    legacy_salt: Option<String>,
) -> CmdResult<Value> {
    let remember = remember.unwrap_or(false);
    if passphrase.trim().len() < 8 {
        return Err("同步口令至少 8 位".to_string());
    }
    let provider = normalize_provider(&provider)?;
    let kind = provider.get("kind").and_then(Value::as_str).unwrap_or("");
    if !matches!(kind, "icloud" | "webdav") {
        return Err("请选择同步服务".to_string());
    }
    let password = provider
        .get("password")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(webdav_password);
    let mut candidate = provider.clone();
    candidate["enabled"] = json!(true);
    candidate["kind"] = json!(kind);
    let remote = RemoteKind::from_config(&candidate, password.clone())?;
    let label = remote.label();
    remote.test()?;

    // KDF 参数随密文存储：新设备可直接从远端取 salt，不再依赖本机配置
    let existing = config_of(state)?;
    let remote_raw = remote.read()?;
    let params = match &remote_raw {
        Some((bytes, _)) => {
            let raw: Value =
                serde_json::from_slice(bytes).map_err(|e| format!("同步文件格式无效：{e}"))?;
            params_for_remote(&raw, &existing, legacy_salt.as_deref())?
                .ok_or_else(missing_legacy_salt_error)?
        }
        None => KdfParams::from_config(&existing).unwrap_or(KdfParams::random()?),
    };
    let key = params.derive(&passphrase)?;

    // 先确认远端是否已有数据、口令是否匹配；绝不盲目覆盖
    if let Some((bytes, _)) = &remote_raw {
        let raw: Value =
            serde_json::from_slice(bytes).map_err(|e| format!("同步文件格式无效：{e}"))?;
        if decrypt_payload(&key, &raw).is_err() {
            return Err(
                "云端已有同步数据，但同步口令不一致。请输入该云端原来的口令；如已无法找回，请先备份后清空云端 auth.sync 再启用"
                    .to_string(),
            );
        }
    }
    normalize_local_timestamps(state)?;

    // 先写钥匙串，失败则不落配置
    let mut wrote_password = false;
    if kind == "webdav" {
        if let Some(password) = password.as_deref().filter(|value| !value.is_empty()) {
            remember_webdav_password(password)?;
            wrote_password = true;
        }
    } else {
        forget_webdav_password();
    }
    if remember {
        if let Err(error) = remember_key(&key) {
            if wrote_password {
                forget_webdav_password();
            }
            return Err(error);
        }
    } else {
        forget_key();
    }

    let save_result = (|| -> CmdResult<()> {
        let mut store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
        let mut sync = json!({
            "enabled": true,
            "kind": kind,
            "salt": B64.encode(&params.salt),
            "m": params.m,
            "t": params.t,
            "p": params.p,
            "lastSync": now_ms(),
            "lastError": Value::Null,
            "lastConflicts": [],
            "pendingConflicts": [],
            "remember": remember,
        });
        if kind == "webdav" {
            sync["webdav"] = provider.get("webdav").cloned().unwrap_or(Value::Null);
        }
        store.update_settings(&json!({ "sync": sync }));
        store.flush();
        Ok(())
    })();
    if let Err(error) = save_result {
        if wrote_password {
            forget_webdav_password();
        }
        if remember {
            forget_key();
        }
        return Err(error);
    }

    *state
        .sync
        .kek
        .lock()
        .map_err(|_| "同步状态不可用".to_string())? = Some(key);

    match sync_now(state) {
        Ok(result) => Ok(json!({
            "enabled": true,
            "label": label,
            "accounts": result.get("accounts").and_then(Value::as_u64).unwrap_or(0),
            "conflicts": result.get("conflicts").and_then(Value::as_u64).unwrap_or(0),
        })),
        Err(error) => {
            // 首次同步失败：回滚配置与运行时密钥；WebDAV 凭据保留，便于重试
            if let Ok(mut store) = state.store.lock() {
                store.update_settings(&json!({
                    "sync": { "enabled": false, "lastError": error.clone() }
                }));
                store.flush();
            }
            if let Ok(mut kek) = state.sync.kek.lock() {
                *kek = None;
            }
            forget_key();
            Err(error)
        }
    }
}

#[tauri::command]
pub async fn sync_disable(state: tauri::State<'_, AppState>) -> CmdResult<()> {
    let _guard = state
        .sync
        .lock
        .lock()
        .map_err(|_| "同步状态不可用".to_string())?;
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
    forget_webdav_password();
    Ok(())
}

fn sync_unlock_impl(state: &AppState, passphrase: &str) -> CmdResult<Value> {
    unlock(state, passphrase)?;
    sync_now(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync_remote::SYNC_FILE;
    use std::path::Path;

    fn folder(dir: &Path) -> RemoteKind {
        RemoteKind::Folder {
            dir: dir.to_path_buf(),
        }
    }

    fn test_params() -> KdfParams {
        KdfParams {
            salt: b"0123456789abcdef".to_vec(),
            m: 4096,
            t: 1,
            p: 1,
        }
    }

    fn read_payload(dir: &Path, key: &[u8]) -> Option<SyncPayload> {
        let (bytes, _) = folder(dir).read().ok()??;
        let raw: Value = serde_json::from_slice(&bytes).ok()?;
        decrypt_payload(key, &raw).ok()
    }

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
        let remote = read_payload(&sync_dir, key.as_slice()).unwrap();
        assert_eq!(remote.accounts.len(), 1);
        assert_eq!(remote.accounts[0].secret, "AAA");

        let mut more = accounts.clone();
        more.push(account("b", 200, "BBB"));
        save_local(&state, &more, &BTreeMap::new()).unwrap();
        let result = sync_now(&state).unwrap();
        assert_eq!(result["accounts"], 2);
        let remote = read_payload(&sync_dir, key.as_slice()).unwrap();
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
    fn stale_sync_key_is_cleared_after_decrypt_failure() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("et-sync-stale-key-{stamp}"));
        let sync_dir = root.join("cloud");
        std::fs::create_dir_all(&sync_dir).unwrap();
        let params = test_params();
        let remote_key = params.derive("new passphrase").unwrap();
        let payload = SyncPayload {
            v: 1,
            updated_at: 1,
            accounts: vec![account("a", 1, "AAA")],
            tombstones: BTreeMap::new(),
        };
        remote_write_payload(&folder(&sync_dir), &remote_key, &payload, &params, None).unwrap();

        let mut state = AppState::new(root.join("store"));
        state.vault = crate::auth::Vault::with_test_key(vec![5u8; 32]);
        save_local(&state, &[], &BTreeMap::new()).unwrap();
        state.store.lock().unwrap().update_settings(&json!({
            "sync": {
                "enabled": true,
                "dir": sync_dir.display().to_string(),
                "salt": B64.encode(&params.salt),
                "m": params.m,
                "t": params.t,
                "p": params.p
            }
        }));
        // 模拟旧版本/旧口令遗留在内存里的已解锁密钥。
        *state.sync.kek.lock().unwrap() =
            Some(derive_kek("old passphrase", &params.salt, params.m, params.t, params.p).unwrap());
        let error = sync_now(&state).unwrap_err();
        assert!(error.contains("口令不正确") || error.contains("文件已损坏"));
        assert!(
            state.sync.kek.lock().unwrap().is_none(),
            "旧密钥必须被清掉，UI 才会要求重新输入口令"
        );
        assert!(config_of(&state).unwrap()["lastError"]
            .as_str()
            .unwrap()
            .contains("口令"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn merges_icloud_conflict_copies() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("et-sync-copies-{stamp}"));
        let sync_dir = root.join("cloud");
        std::fs::create_dir_all(&sync_dir).unwrap();
        let params = test_params();
        let key = params.derive("pass phrase").unwrap();

        let mut state = AppState::new(root.join("store"));
        state.vault = crate::auth::Vault::with_test_key(vec![4u8; 32]);
        save_local(&state, &[], &BTreeMap::new()).unwrap();
        let payload_a = SyncPayload {
            v: 1,
            updated_at: 1,
            accounts: vec![account("a", 10, "AAA")],
            tombstones: BTreeMap::new(),
        };
        remote_write_payload(&folder(&sync_dir), &key, &payload_a, &params, None).unwrap();
        let payload_b = SyncPayload {
            v: 1,
            updated_at: 2,
            accounts: vec![account("b", 20, "BBB")],
            tombstones: BTreeMap::new(),
        };
        let encrypted = encrypt_payload(&key, &payload_b, &params).unwrap();
        std::fs::write(
            sync_dir.join("auth.sync 2"),
            serde_json::to_vec(&encrypted).unwrap(),
        )
        .unwrap();
        state.store.lock().unwrap().update_settings(&json!({
            "sync": {
                "enabled": true,
                "kind": "folder",
                "dir": sync_dir.display().to_string(),
                "salt": B64.encode(&params.salt),
                "m": params.m,
                "t": params.t,
                "p": params.p
            }
        }));
        *state.sync.kek.lock().unwrap() = Some(key);
        sync_now(&state).unwrap();
        let (local, _) = load_local(&state).unwrap();
        assert_eq!(local.len(), 2, "冲突副本中的账号应被合并");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn normalizes_flat_and_nested_providers() {
        let flat = normalize_provider(&json!({
            "kind": "webdav",
            "url": "https://dav.example.com/dav",
            "username": "user",
            "password": "pass"
        }))
        .unwrap();
        assert_eq!(flat["webdav"]["url"], "https://dav.example.com/dav");
        assert_eq!(flat["webdav"]["username"], "user");
        let nested = normalize_provider(&json!({
            "kind": "webdav",
            "webdav": { "url": "https://dav2.example.com", "username": "u2" },
            "password": "p2"
        }))
        .unwrap();
        assert_eq!(nested["webdav"]["url"], "https://dav2.example.com");
        assert_eq!(
            normalize_provider(&json!({ "kind": "icloud" })).unwrap()["kind"],
            "icloud"
        );
        assert!(normalize_provider(&json!({ "kind": "s3" })).is_err());
    }

    #[test]
    fn kdf_params_travel_with_ciphertext() {
        let params = test_params();
        let key = params.derive("pass phrase").unwrap();
        let payload = SyncPayload {
            v: 1,
            updated_at: 1,
            accounts: vec![account("a", 1, "AAA")],
            tombstones: BTreeMap::new(),
        };
        let encrypted = encrypt_payload(&key, &payload, &params).unwrap();
        let parsed = KdfParams::from_remote(&encrypted).unwrap().unwrap();
        assert_eq!(parsed.salt, params.salt);
        assert_eq!(parsed.m, params.m);
        let key_b = parsed.derive("pass phrase").unwrap();
        assert_eq!(
            decrypt_payload(&key_b, &encrypted).unwrap().accounts.len(),
            1
        );
    }

    #[test]
    fn legacy_remote_without_salt_falls_back_to_local_config_or_explicit_salt() {
        let params = test_params();
        let key = params.derive("pass phrase").unwrap();
        let payload = SyncPayload {
            v: 1,
            updated_at: 1,
            accounts: vec![account("a", 1, "AAA")],
            tombstones: BTreeMap::new(),
        };
        let mut legacy_remote = encrypt_payload(&key, &payload, &params).unwrap();
        let object = legacy_remote.as_object_mut().unwrap();
        for key in ["s", "m", "t", "p"] {
            object.remove(key);
        }
        assert!(KdfParams::from_remote(&legacy_remote).unwrap().is_none());

        let old_local_config = json!({
            "salt": B64.encode(&params.salt),
            "m": params.m,
            "t": params.t,
            "p": params.p
        });
        let resolved = params_for_remote(&legacy_remote, &old_local_config, None)
            .unwrap()
            .unwrap();
        assert_eq!(resolved.salt, params.salt);
        assert_eq!(resolved.m, params.m);
        assert_eq!(resolved.t, params.t);
        assert_eq!(resolved.p, params.p);
        let resolved_key = resolved.derive("pass phrase").unwrap();
        assert_eq!(
            decrypt_payload(&resolved_key, &legacy_remote)
                .unwrap()
                .accounts
                .len(),
            1
        );

        let salt = [6u8; 16];
        let explicit =
            params_for_remote(&legacy_remote, &json!({}), Some(B64.encode(salt).as_str()))
                .unwrap()
                .unwrap();
        assert_eq!(explicit.salt, salt);
        assert!(params_for_remote(&legacy_remote, &json!({}), None)
            .unwrap()
            .is_none());

        // 新格式仍以密文自带参数为准，不被旧 salt 干扰。
        let modern = encrypt_payload(&key, &payload, &params).unwrap();
        let modern_params =
            params_for_remote(&modern, &old_local_config, Some(B64.encode(salt).as_str()))
                .unwrap()
                .unwrap();
        assert_eq!(modern_params.salt, params.salt);
    }

    #[test]
    fn normalizes_missing_timestamps_to_created_at() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("et-sync-ts-{stamp}"));
        std::fs::create_dir_all(&root).unwrap();
        let mut state = AppState::new(root.join("store"));
        state.vault = crate::auth::Vault::with_test_key(vec![6u8; 32]);
        let mut legacy = account("legacy", 0, "OLD");
        legacy.updated_at = None;
        legacy.created_at = 12345;
        save_local(&state, &[legacy], &BTreeMap::new()).unwrap();
        normalize_local_timestamps(&state).unwrap();
        let (accounts, _) = load_local(&state).unwrap();
        assert_eq!(accounts[0].updated_at, Some(12345));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn two_machines_merge_over_icloud_path() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("et-sync-icloud-{stamp}"));
        let cloud = root.join("cloud/EasyTranslate/auth.sync");
        std::fs::create_dir_all(cloud.parent().unwrap()).unwrap();
        let params = test_params();
        let key = params.derive("pass phrase").unwrap();

        let mut device_a = AppState::new(root.join("store-a"));
        device_a.vault = crate::auth::Vault::with_test_key(vec![1u8; 32]);
        save_local(&device_a, &[account("a", 100, "AAA")], &BTreeMap::new()).unwrap();
        device_a.store.lock().unwrap().update_settings(&json!({
            "sync": {
                "enabled": true,
                "kind": "icloud",
                "icloud": { "path": cloud.display().to_string() },
                "salt": B64.encode(&params.salt),
                "m": params.m,
                "t": params.t,
                "p": params.p
            }
        }));
        *device_a.sync.kek.lock().unwrap() = Some(key.clone());
        sync_now(&device_a).unwrap();

        let mut device_b = AppState::new(root.join("store-b"));
        device_b.vault = crate::auth::Vault::with_test_key(vec![2u8; 32]);
        save_local(&device_b, &[account("b", 200, "BBB")], &BTreeMap::new()).unwrap();
        device_b.store.lock().unwrap().update_settings(&json!({
            "sync": {
                "enabled": true,
                "kind": "icloud",
                "icloud": { "path": cloud.display().to_string() },
                "salt": B64.encode(&params.salt),
                "m": params.m,
                "t": params.t,
                "p": params.p
            }
        }));
        *device_b.sync.kek.lock().unwrap() = Some(key);
        sync_now(&device_b).unwrap();
        let (local, _) = load_local(&device_b).unwrap();
        assert_eq!(local.len(), 2, "两台机器的账号应合并");
        let (local_a, _) = load_local(&device_a).unwrap();
        assert_eq!(local_a.len(), 1);
        sync_now(&device_a).unwrap();
        assert_eq!(load_local(&device_a).unwrap().0.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wrong_passphrase_never_overwrites_remote() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("et-sync-wrong-key-{stamp}"));
        std::fs::create_dir_all(&dir).unwrap();
        let key_a = derive_kek("passphrase-a", b"0123456789abcdef", 4096, 1, 1).unwrap();
        let key_b = derive_kek("passphrase-b", b"0123456789abcdef", 4096, 1, 1).unwrap();
        let payload = SyncPayload {
            v: 1,
            updated_at: 1,
            accounts: vec![account("a", 1, "AAA")],
            tombstones: BTreeMap::new(),
        };
        remote_write_payload(&folder(&dir), &key_a, &payload, &test_params(), None).unwrap();
        let error = remote_read_payload(&folder(&dir), &key_b).unwrap_err();
        assert!(error.contains("口令不正确") || error.contains("文件已损坏"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_conflicts_after_last_sync() {
        let local = vec![account("a", 100, "LOCAL"), account("b", 100, "SAME")];
        let remote = vec![account("a", 120, "REMOTE"), account("b", 120, "SAME")];
        let conflicts = detect_conflicts(&local, &remote);
        assert_eq!(conflicts, vec!["a".to_string()]);
        let same = vec![account("b", 120, "SAME")];
        assert!(detect_conflicts(&local, &same).is_empty());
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
        remote_write_payload(
            &folder(&sync_dir),
            &key,
            &remote_payload,
            &test_params(),
            None,
        )
        .unwrap();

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
        let plain = serde_json::to_string(&config_of(&device_b).unwrap()).unwrap();
        assert!(
            !plain.contains("REMOTE") && !plain.contains("LOCAL"),
            "冲突详情不得以明文出现在设置里"
        );

        resolve_conflict(&device_b, "a", "remote").unwrap();
        let (local, _) = load_local(&device_b).unwrap();
        assert_eq!(local[0].secret, "REMOTE", "选择云端后应使用云端版本");
        let remote = read_payload(&sync_dir, key.as_slice()).unwrap();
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
        let remote = read_payload(&sync_dir, key.as_slice()).unwrap();
        assert_eq!(remote.accounts[0].secret, "LOCAL", "保留本机后应推送到云端");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remote_kdf_params_out_of_range_are_rejected() {
        let params = test_params();
        let payload = SyncPayload::default();
        let mut raw = encrypt_payload(&[0u8; 32], &payload, &params).unwrap();
        raw["m"] = json!(8);
        assert!(KdfParams::from_remote(&raw).is_err());
        raw["m"] = json!(u64::from(u32::MAX) + 1);
        assert!(KdfParams::from_remote(&raw).is_err());
        raw["m"] = json!(4096);
        raw["t"] = json!(0);
        assert!(KdfParams::from_remote(&raw).is_err());
        raw.as_object_mut().unwrap().remove("s");
        assert!(KdfParams::from_remote(&raw).unwrap().is_none());
    }

    #[test]
    fn unlock_rejects_wrong_passphrase() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("et-sync-unlock-{stamp}"));
        let sync_dir = root.join("cloud");
        std::fs::create_dir_all(&sync_dir).unwrap();
        let params = test_params();
        let key = params.derive("pass phrase").unwrap();
        let payload = SyncPayload::default();
        remote_write_payload(&folder(&sync_dir), &key, &payload, &params, None).unwrap();

        let state = AppState::new(root.join("store"));
        state.store.lock().unwrap().update_settings(&json!({
            "sync": { "enabled": true, "dir": sync_dir.display().to_string() }
        }));
        assert!(unlock(&state, "wrong passphrase").is_err());
        assert!(state.sync.kek.lock().unwrap().is_none(), "错误口令不得解锁");
        unlock(&state, "pass phrase").unwrap();
        assert!(state.sync.kek.lock().unwrap().is_some());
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
        let encrypted = encrypt_payload(&key, &payload, &test_params()).unwrap();
        let decrypted = decrypt_payload(&key, &encrypted).unwrap();
        assert_eq!(decrypted.accounts.len(), 1);
        let bad = derive_kek("wrong passphrase", b"0123456789abcdef", 4096, 1, 1).unwrap();
        assert!(decrypt_payload(&bad, &encrypted).is_err());
    }
}
