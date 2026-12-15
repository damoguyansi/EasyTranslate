//! 验证码命令：账号元数据、批量 tick、增删改与旧版保险箱迁移。

use crate::state::AppState;
use et_core::totp::{self, AccountInput, TotpAccount};
use serde_json::{json, Value};
use tauri::{AppHandle, State};

type CmdResult<T> = Result<T, String>;

/// 下发给前端的账号元数据：**不包含 secret**。
fn metadata(accounts: &[TotpAccount]) -> Vec<Value> {
    accounts
        .iter()
        .map(|a| {
            json!({
                "id": a.id,
                "issuer": a.issuer,
                "account": a.account,
                "algorithm": a.algorithm,
                "digits": a.digits,
                "period": a.period,
                "createdAt": a.created_at,
                "remark": a.remark,
            })
        })
        .collect()
}

fn read_raw(state: &AppState) -> Result<Option<Value>, String> {
    let store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
    Ok(store.vault())
}

fn persist(app: &AppHandle, state: &AppState, accounts: &[TotpAccount]) -> CmdResult<()> {
    let mut stamped = accounts.to_vec();
    crate::sync::prepare_local_change(state, &mut stamped);
    let vault_json = state.vault.save(&stamped)?;
    let mut store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
    store.set_vault(vault_json);
    store.flush();
    drop(store);
    crate::sync::spawn_push(app.clone());
    Ok(())
}

/// 账号读改写全程持有，防止后台同步在此期间用旧列表覆盖保险箱。
fn lock_vault(state: &AppState) -> CmdResult<std::sync::MutexGuard<'_, ()>> {
    state
        .vault_lock
        .lock()
        .map_err(|_| "保险箱状态不可用".to_string())
}

fn load_accounts(state: &AppState) -> CmdResult<(Vec<TotpAccount>, bool)> {
    let raw = read_raw(state)?;
    let (accounts, migrated) = state.vault.load(raw.as_ref())?;
    if migrated {
        // 首次把 Electron v10 数据转为 AES-GCM 存储（迁移不触发云端同步）
        let vault_json = state.vault.save(&accounts)?;
        let mut store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
        store.set_vault(vault_json);
        store.flush();
    }
    Ok((accounts, migrated))
}

#[tauri::command]
pub fn auth_list(state: State<'_, AppState>) -> CmdResult<Value> {
    let _guard = lock_vault(&state)?;
    let (accounts, migrated) = load_accounts(&state)?;
    Ok(json!({
        "accounts": metadata(&accounts),
        "migrated": migrated,
    }))
}

#[tauri::command]
pub fn auth_tick(state: State<'_, AppState>) -> CmdResult<Value> {
    let accounts = match state.vault.cached_accounts() {
        Some(accounts) => accounts,
        None => {
            let _guard = lock_vault(&state)?;
            load_accounts(&state)?.0
        }
    };
    let codes = totp::tick(&accounts, crate::now_ms());
    Ok(json!({ "codes": codes }))
}

fn input_from_value(fields: &Value) -> AccountInput {
    let string = |key: &str| {
        fields
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    AccountInput {
        issuer: string("issuer"),
        account: string("account"),
        secret: string("secret"),
        algorithm: fields
            .get("algorithm")
            .and_then(Value::as_str)
            .map(str::to_string),
        digits: fields
            .get("digits")
            .and_then(Value::as_u64)
            .map(|v| v as u8),
        period: fields
            .get("period")
            .and_then(Value::as_u64)
            .map(|v| v as u32),
    }
}

#[tauri::command]
pub fn auth_add_manual(
    app: AppHandle,
    state: State<'_, AppState>,
    fields: Value,
) -> CmdResult<Value> {
    let _guard = lock_vault(&state)?;
    let (accounts, _) = load_accounts(&state)?;
    let account = totp::create_manual_account(input_from_value(&fields)).map_err(|e| e.message)?;
    let merged = totp::merge_accounts(&accounts, vec![account]);
    persist(&app, &state, &merged)?;
    Ok(json!({ "accounts": metadata(&merged) }))
}

#[tauri::command]
pub fn auth_add_payload(
    app: AppHandle,
    state: State<'_, AppState>,
    text: String,
) -> CmdResult<Value> {
    let incoming = totp::parse_auth_payload(&text).map_err(|e| e.message)?;
    let imported = incoming.len();
    let _guard = lock_vault(&state)?;
    let (accounts, _) = load_accounts(&state)?;
    let merged = totp::merge_accounts(&accounts, incoming);
    persist(&app, &state, &merged)?;
    Ok(json!({ "accounts": metadata(&merged), "imported": imported }))
}

#[tauri::command]
pub fn auth_update(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    issuer: Option<String>,
    account: Option<String>,
    remark: Option<String>,
) -> CmdResult<Value> {
    let _guard = lock_vault(&state)?;
    let (mut accounts, _) = load_accounts(&state)?;
    let Some(item) = accounts.iter_mut().find(|a| a.id == id) else {
        return Err("账号不存在".to_string());
    };
    if let Some(value) = issuer {
        let value = value.trim();
        if !value.is_empty() {
            item.issuer = value.to_string();
        }
    }
    if let Some(value) = account {
        item.account = value.trim().to_string();
    }
    if let Some(value) = remark {
        let normalized = totp::normalize_remark(&value);
        item.remark = if normalized.is_empty() {
            None
        } else {
            Some(normalized)
        };
    }
    persist(&app, &state, &accounts)?;
    Ok(json!({ "accounts": metadata(&accounts) }))
}

#[tauri::command]
pub fn auth_remove(app: AppHandle, state: State<'_, AppState>, id: String) -> CmdResult<Value> {
    let _guard = lock_vault(&state)?;
    let (accounts, _) = load_accounts(&state)?;
    let filtered: Vec<TotpAccount> = accounts.into_iter().filter(|a| a.id != id).collect();
    persist(&app, &state, &filtered)?;
    Ok(json!({ "accounts": metadata(&filtered) }))
}

#[tauri::command]
pub fn auth_reorder(
    app: AppHandle,
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> CmdResult<Value> {
    let _guard = lock_vault(&state)?;
    let (accounts, _) = load_accounts(&state)?;
    let reordered = totp::reorder_accounts(&accounts, &ids);
    persist(&app, &state, &reordered)?;
    Ok(json!({ "accounts": metadata(&reordered) }))
}

/// 从剪贴板读取 otpauth / 迁移链接并导入（二维码图片在 Phase 3 接入）。
#[tauri::command]
pub fn auth_paste(app: AppHandle, state: State<'_, AppState>) -> CmdResult<Value> {
    let _ = &app;
    let text = et_macos::pasteboard::read_text().unwrap_or_default();
    if text.trim().is_empty() {
        return Err("剪贴板为空".to_string());
    }
    let incoming = totp::parse_auth_payload(&text).map_err(|e| e.message)?;
    let imported = incoming.len();
    let _guard = lock_vault(&state)?;
    let (accounts, _) = load_accounts(&state)?;
    let merged = totp::merge_accounts(&accounts, incoming);
    persist(&app, &state, &merged)?;
    Ok(json!({ "accounts": metadata(&merged), "imported": imported }))
}

#[tauri::command]
pub fn auth_migration_status(state: State<'_, AppState>) -> CmdResult<Value> {
    let (has_legacy, has_vault) = {
        let store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
        let vault = store.vault();
        (
            vault.as_ref().and_then(|v| v.get("data")).is_some(),
            vault
                .as_ref()
                .and_then(|v| v.get("v"))
                .and_then(Value::as_u64)
                == Some(3),
        )
    };
    Ok(json!({
        "legacyVault": has_legacy,
        "encryptedVault": has_vault,
        "cachedAccounts": state.vault.cached_accounts().map(|a| a.len()),
    }))
}
