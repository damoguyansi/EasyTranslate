//! 翻译 / 词典 / 历史 / 朗读 / 剪贴板命令。

use crate::state::AppState;
use et_core::dictionary::{self, DictionaryEntry};
use et_core::translator;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use tauri::{AppHandle, State};

type CmdResult<T> = Result<T, String>;

/// 翻译：Rust 完成校验、缓存、请求与检测；`nonce` 用于丢弃过期结果。
#[tauri::command]
pub async fn translate_run(
    state: State<'_, AppState>,
    text: String,
    from: Option<String>,
    to: Option<String>,
    nonce: Option<u64>,
) -> CmdResult<Value> {
    let from = from.unwrap_or_default();
    let to = to.unwrap_or_else(|| "zh-Hans".to_string());
    let Some(request) = translator::prepare(&text, &from, &to).map_err(|e| e.message)? else {
        return Ok(json!({ "text": "", "detected": from }));
    };

    let generation = match nonce {
        Some(nonce) => {
            state.translate_generation.store(nonce, Ordering::SeqCst);
            nonce
        }
        None => state.translate_generation.fetch_add(1, Ordering::SeqCst) + 1,
    };

    if let Some(hit) = state
        .translate_cache
        .get(&request.from, &request.to, &request.text)
    {
        return Ok(json!({ "text": hit.text, "detected": hit.detected, "cached": true }));
    }

    let url = translator::build_url(&request.from, &request.to);
    let body = translator::build_body(&request.text);
    let response = crate::net::client()
        .post(url)
        .header("Content-Type", "application/json; charset=UTF-8")
        .header("Accept", "*/*")
        .body(body)
        .send()
        .await
        .map_err(|error| {
            if error.is_timeout() {
                translator::timeout_error().message
            } else {
                translator::network_error().message
            }
        })?;

    if !response.status().is_success() {
        return Err(translator::status_error(response.status().as_u16()).message);
    }

    let data: Value = response
        .json()
        .await
        .map_err(|_| translator::network_error().message)?;

    if state.translate_generation.load(Ordering::SeqCst) != generation {
        return Err("cancelled".to_string());
    }

    let parsed = translator::parse_response(&data, &request.from);
    state
        .translate_cache
        .put(&request.from, &request.to, &request.text, parsed.clone());
    Ok(json!({ "text": parsed.text, "detected": parsed.detected }))
}

/// 词典：仅对单词/短语查询，失败静默返回 null。
#[tauri::command]
pub async fn dict_lookup(
    state: State<'_, AppState>,
    text: String,
) -> CmdResult<Option<DictionaryEntry>> {
    let query = text.trim().to_string();
    if !dictionary::is_lookup_candidate(&query) {
        return Ok(None);
    }
    if let Some(cached) = state.dict_cache.get(&query) {
        return Ok(cached);
    }
    let url = format!(
        "{}?q={}&jsonversion=2&client=mobile",
        dictionary::ENDPOINT,
        et_core::codec::url_encode(&query)
    );
    let result = match crate::net::client()
        .get(&url)
        .timeout(std::time::Duration::from_secs(6))
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => match response.json::<Value>().await {
            Ok(data) => dictionary::parse_youdao(&data, &query),
            Err(_) => None,
        },
        _ => None,
    };
    state.dict_cache.put(&query, result.clone());
    Ok(result)
}

/* ---------------- 历史 ---------------- */

#[tauri::command]
pub fn history_list(state: State<'_, AppState>) -> CmdResult<Vec<Value>> {
    let store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
    Ok(store.history())
}

#[tauri::command]
pub fn history_add(
    state: State<'_, AppState>,
    source: String,
    target: String,
    from: String,
    to: String,
) -> CmdResult<Vec<Value>> {
    let mut store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
    let list = store.add_history(&source, &target, &from, &to);
    store.flush();
    Ok(list)
}

#[tauri::command]
pub fn history_remove(state: State<'_, AppState>, ts: i64) -> CmdResult<Vec<Value>> {
    let mut store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
    let list = store.remove_history(ts);
    store.flush();
    Ok(list)
}

#[tauri::command]
pub fn history_clear(state: State<'_, AppState>) -> CmdResult<Vec<Value>> {
    let mut store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
    let list = store.clear_history();
    store.flush();
    Ok(list)
}

/* ---------------- 朗读 / 剪贴板 ---------------- */

#[tauri::command]
pub fn speech_speak(app: AppHandle, text: String, lang: String) -> CmdResult<()> {
    app.run_on_main_thread(move || et_macos::speech::speak(&text, &lang))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn speech_stop(app: AppHandle) -> CmdResult<()> {
    app.run_on_main_thread(et_macos::speech::stop)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn clipboard_write_text(text: String) -> CmdResult<bool> {
    Ok(et_macos::pasteboard::write_text(&text))
}

#[tauri::command]
pub fn clipboard_read() -> CmdResult<Value> {
    Ok(json!({ "text": et_macos::pasteboard::read_text().unwrap_or_default(), "image": null }))
}
