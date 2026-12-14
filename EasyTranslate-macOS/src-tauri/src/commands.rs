//! Tauri 命令层：前端唯一入口。薄适配，业务逻辑在 et-core / store / windows。

use crate::drag;
use crate::shortcuts;
use crate::state::AppState;
use crate::windows;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_autostart::ManagerExt as AutostartExt;

type CmdResult<T> = Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn login_item_enabled(app: &AppHandle) -> bool {
    app.autolaunch().is_enabled().unwrap_or(false)
}

fn set_login_item(app: &AppHandle, enabled: bool) {
    let manager = app.autolaunch();
    let result = if enabled {
        manager.enable()
    } else {
        manager.disable()
    };
    if let Err(e) = result {
        tracing::warn!(error = %e, "设置开机启动失败");
    }
}

/* ---------------- 应用 / 设置 ---------------- */

#[tauri::command]
pub fn app_info(app: AppHandle, state: State<'_, AppState>) -> CmdResult<Value> {
    let store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
    Ok(json!({
        "version": app.package_info().version.to_string(),
        "platform": "darwin",
        "storePath": store.path().display().to_string(),
        "schemaVersion": crate::store::SCHEMA_VERSION,
    }))
}

#[tauri::command]
pub fn settings_get(app: AppHandle, state: State<'_, AppState>) -> CmdResult<Value> {
    let (settings, migration, store_path) = {
        let store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
        (
            store.settings(),
            store.migration(),
            store.path().display().to_string(),
        )
    };
    Ok(json!({
        "settings": settings,
        "platform": "darwin",
        "version": app.package_info().version.to_string(),
        "loginItem": login_item_enabled(&app),
        "migration": migration,
        "storePath": store_path,
    }))
}

#[tauri::command]
pub fn settings_set(app: AppHandle, state: State<'_, AppState>, patch: Value) -> CmdResult<Value> {
    let (next, failed, theme_changed) = {
        let mut store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
        let previous = store.settings();
        let next = store.update_settings(&patch);
        store.flush();
        let shortcuts_changed = previous.get("shortcuts") != next.get("shortcuts");
        let failed = if shortcuts_changed {
            shortcuts::apply(&app, next.get("shortcuts").unwrap_or(&Value::Null))
        } else {
            Vec::new()
        };
        let theme_changed = previous.get("theme") != next.get("theme");
        (next, failed, theme_changed)
    };

    if theme_changed {
        windows::apply_theme(
            &app,
            next.get("theme")
                .and_then(Value::as_str)
                .unwrap_or("system"),
        );
    }
    if let Some(enabled) = patch.get("launchAtLogin").and_then(Value::as_bool) {
        set_login_item(&app, enabled);
    }
    if let Err(e) = app.emit("settings:changed", next.clone()) {
        tracing::warn!(error = %e, "广播设置失败");
    }

    Ok(json!({
        "settings": next,
        "failed": failed,
        "loginItem": login_item_enabled(&app),
    }))
}

/* ---------------- 弹窗 / 工作台 ---------------- */

#[tauri::command]
pub fn popup_show(app: AppHandle, anchor: Option<String>) -> CmdResult<()> {
    windows::show_popup(&app, anchor.as_deref().unwrap_or("cursor"), json!({}))
}

#[tauri::command]
pub fn popup_hide(app: AppHandle) -> CmdResult<()> {
    windows::hide_popup(&app)
}

#[tauri::command]
pub fn popup_toggle(app: AppHandle, anchor: Option<String>) -> CmdResult<()> {
    windows::toggle_popup(&app, anchor.as_deref().unwrap_or("cursor"))
}

#[tauri::command]
pub fn popup_reset_position(app: AppHandle) -> CmdResult<()> {
    windows::reset_popup_position(&app)
}

/// 原生窗口拖动：交给系统（performWindowDragWithEvent），光标锁定、无 IPC 跟随延迟。
#[tauri::command]
pub fn window_start_drag(window: tauri::WebviewWindow) -> CmdResult<()> {
    window.start_dragging().map_err(|e| e.to_string())
}

/// 窗口拖动开始：返回当前窗口逻辑坐标。
#[tauri::command]
pub fn window_drag_start(window: tauri::WebviewWindow) -> CmdResult<Value> {
    let position = window.outer_position().map_err(|e| e.to_string())?;
    let scale = window.scale_factor().unwrap_or(1.0);
    Ok(json!({
        "x": position.x as f64 / scale,
        "y": position.y as f64 / scale
    }))
}

/// 窗口拖动：移动到逻辑坐标。
#[tauri::command]
pub fn window_drag_move(window: tauri::WebviewWindow, x: f64, y: f64) -> CmdResult<()> {
    window
        .set_position(tauri::LogicalPosition::new(x, y))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn popup_set_pinned(app: AppHandle, pinned: bool) -> CmdResult<bool> {
    Ok(windows::set_pinned(&app, pinned))
}

#[tauri::command]
pub fn popup_drag_start(
    app: AppHandle,
    state: State<'_, AppState>,
    x: f64,
    y: f64,
) -> CmdResult<Value> {
    let result = drag::start(&app, &state, x, y)?;
    Ok(serde_json::to_value(result).unwrap_or(Value::Null))
}

#[tauri::command]
pub fn popup_drag_move(
    app: AppHandle,
    state: State<'_, AppState>,
    x: f64,
    y: f64,
) -> CmdResult<Value> {
    let result = drag::r#move(&app, &state, x, y)?;
    Ok(serde_json::to_value(result).unwrap_or(Value::Null))
}

#[tauri::command]
pub fn popup_drag_end(
    app: AppHandle,
    state: State<'_, AppState>,
    reason: Option<String>,
) -> CmdResult<Value> {
    drag::end(&app, &state, reason)
}

#[tauri::command]
pub fn workspace_open(app: AppHandle, payload: Option<Value>) -> CmdResult<()> {
    let payload = payload.unwrap_or_else(|| json!({}));
    windows::open_workspace(&app, payload)
}

#[tauri::command]
pub fn workspace_meta(state: State<'_, AppState>) -> CmdResult<Value> {
    let payload = state
        .workspace_payload
        .lock()
        .map_err(|_| "工作台状态不可用".to_string())?
        .clone();
    Ok(payload.unwrap_or(Value::Null))
}

#[tauri::command]
pub fn workspace_toggle_pin(app: AppHandle) -> CmdResult<bool> {
    windows::toggle_workspace_pin(&app)
}

/* ---------------- 草稿 ---------------- */

#[tauri::command]
pub fn draft_get(state: State<'_, AppState>, key: String) -> CmdResult<String> {
    let store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
    Ok(store.draft(&key))
}

#[tauri::command]
pub fn draft_set(state: State<'_, AppState>, key: String, value: String) -> CmdResult<()> {
    let mut store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
    store.set_draft(&key, &value);
    store.flush();
    Ok(())
}

/* ---------------- 快捷键 ---------------- */

#[tauri::command]
pub fn shortcuts_validate(accelerator: String) -> bool {
    shortcuts::is_valid_accelerator(&accelerator)
}

#[tauri::command]
pub fn shortcuts_apply(app: AppHandle, state: State<'_, AppState>, map: Value) -> CmdResult<Value> {
    let next = {
        let mut store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
        let next = store.update_settings(&json!({ "shortcuts": map }));
        store.flush();
        next
    };
    let failed = shortcuts::apply(&app, next.get("shortcuts").unwrap_or(&Value::Null));
    Ok(json!({ "settings": next, "failed": failed }))
}

#[tauri::command]
pub fn shortcuts_suspend(app: AppHandle) -> CmdResult<()> {
    shortcuts::suspend(&app);
    Ok(())
}

#[tauri::command]
pub fn shortcuts_resume(app: AppHandle) -> CmdResult<Value> {
    let failed = shortcuts::resume(&app);
    Ok(json!({ "failed": failed }))
}

/* ---------------- 迁移 / 权限 / 系统 ---------------- */

#[tauri::command]
pub fn migration_status(state: State<'_, AppState>) -> CmdResult<Value> {
    let store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
    Ok(store.migration())
}

#[tauri::command]
pub fn migration_ack(state: State<'_, AppState>) -> CmdResult<()> {
    let mut store = state.store.lock().map_err(|_| "存储不可用".to_string())?;
    store.ack_migration_notice();
    store.flush();
    Ok(())
}

#[tauri::command]
pub fn app_permissions() -> CmdResult<Value> {
    Ok(json!({
        "screen": et_macos::permissions::screen_status(),
        "accessibility": et_macos::permissions::accessibility_trusted(),
    }))
}

#[tauri::command]
pub fn app_open_permission(app: AppHandle, kind: String) -> CmdResult<()> {
    let pane = match kind.as_str() {
        "screen" => "Privacy_ScreenCapture",
        "accessibility" => "Privacy_Accessibility",
        _ => return Err("未知的权限类型".to_string()),
    };
    if kind == "screen" {
        // 触发系统授权弹窗；授权后需要重启应用生效
        et_macos::permissions::request_screen();
    }
    let url = format!("x-apple.systempreferences:com.apple.preference.security?{pane}");
    open_url(&url)?;
    windows::show_popup(&app, "cursor", json!({ "tab": "settings" })).ok();
    Ok(())
}

#[tauri::command]
pub fn app_open_url(url: String) -> CmdResult<()> {
    if !url.starts_with("https://") {
        return Err("只允许打开 HTTPS 链接".to_string());
    }
    open_url(&url)
}

fn open_url(url: &str) -> CmdResult<()> {
    std::process::Command::new("open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(err)
}

/// 开发自检开关：返回已启用的 ET_* 测试标记（仅 dev 使用）。
#[tauri::command]
pub fn dev_flags() -> Vec<String> {
    let mut flags = Vec::new();
    for (env, name) in [
        ("ET_SYNC_BROWSE_TEST", "browse"),
        ("ET_HOME_AUTOTEST", "home"),
    ] {
        if std::env::var_os(env).is_some() {
            flags.push(name.to_string());
        }
    }
    flags
}

/// 前端诊断日志（调试用，不影响功能）。
#[tauri::command]
pub fn app_log(message: String) {
    tracing::warn!(target: "app-js", "{}", message);
}

#[tauri::command]
pub fn app_quit(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    state.flush();
    app.exit(0);
    Ok(())
}

/// 调试用：当前进程运行时长（毫秒），用于前端排查启动路径。
#[tauri::command]
pub fn app_uptime_ms() -> u64 {
    crate::started_at().elapsed().as_millis() as u64
}
