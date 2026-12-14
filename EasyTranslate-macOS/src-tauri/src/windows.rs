//! 窗口管理：菜单栏弹窗（预热常驻）、工作台（按需显示）、主题与失焦隐藏。

use crate::drag::{clamp_to_work_area, restore as restore_popup_position};
use crate::state::AppState;
use serde_json::{json, Value};
use std::time::Instant;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewWindow};

/// 按需创建菜单栏弹窗（托盘就绪后后台预热，避免阻塞启动）。
pub fn ensure_popup(app: &AppHandle) -> Result<WebviewWindow, String> {
    if let Some(window) = app.get_webview_window("popup") {
        return Ok(window);
    }
    let window = tauri::WebviewWindowBuilder::new(
        app,
        "popup",
        tauri::WebviewUrl::App("popup/index.html".into()),
    )
    .title("EasyTranslate")
    .inner_size(420.0, 600.0)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .decorations(false)
    .transparent(true)
    .shadow(true)
    .always_on_top(true)
    .skip_taskbar(true)
    .visible(false)
    .accept_first_mouse(true)
    .hidden_title(true)
    .visible_on_all_workspaces(true)
    .effects(tauri::utils::config::WindowEffectsConfig {
        effects: vec![tauri::window::Effect::Popover],
        state: Some(tauri::window::EffectState::Active),
        radius: None,
        color: None,
        interactive: false,
    })
    .build()
    .map_err(|e| e.to_string())?;
    attach_popup_behaviour(app);
    apply_round_corners(app, window.label(), 13.0);
    Ok(window)
}

/// 异步给窗口内容加原生圆角（AppKit 操作必须主线程）。
fn apply_round_corners(app: &AppHandle, label: &str, radius: f64) {
    let Some(window) = app.get_webview_window(label) else {
        return;
    };
    let Ok(pointer) = window.ns_window() else {
        return;
    };
    let pointer = pointer as usize;
    let app = app.clone();
    let _ = app.run_on_main_thread(move || {
        et_macos::windows::set_rounded_corners(pointer as *mut std::ffi::c_void, radius);
    });
}

fn popup_window(app: &AppHandle) -> Result<WebviewWindow, String> {
    ensure_popup(app)
}

fn cursor_point(app: &AppHandle) -> (f64, f64) {
    app.cursor_position()
        .map(|p| (p.x, p.y))
        .unwrap_or((0.0, 0.0))
}

/// 光标所在显示器的工作区（物理像素）。
fn work_area_at(app: &AppHandle, x: f64, y: f64) -> Option<(i32, i32, u32, u32)> {
    let monitors = app.available_monitors().ok()?;
    let point = (x as i32, y as i32);
    let found = monitors.iter().find(|m| {
        let p = m.position();
        let s = m.size();
        point.0 >= p.x
            && point.0 <= p.x + s.width as i32
            && point.1 >= p.y
            && point.1 <= p.y + s.height as i32
    });
    let monitor = found.or_else(|| monitors.first())?;
    let area = monitor.work_area();
    Some((
        area.position.x,
        area.position.y,
        area.size.width,
        area.size.height,
    ))
}

fn position_popup(app: &AppHandle, anchor: &str) -> Result<(), String> {
    let window = popup_window(app)?;
    let size = window.outer_size().map_err(|e| e.to_string())?;
    let (width, height) = (size.width, size.height);
    let (cursor_x, cursor_y) = cursor_point(app);

    let (x, y) = if anchor == "tray" {
        let area = work_area_at(app, cursor_x, cursor_y).unwrap_or((0, 0, 0, 0));
        (
            (cursor_x.round() as i32 - width as i32 / 2).max(area.0 + 8),
            (cursor_y.round() as i32 + 24).max(area.1 + 4),
        )
    } else if let Some(pos) = restore_popup_position(app, width, height) {
        pos
    } else if let Some((ax, ay, aw, ah)) = work_area_at(app, cursor_x, cursor_y) {
        (
            ax + (aw as i32 - width as i32) / 2,
            ay + (ah as f64 * 0.16).round() as i32,
        )
    } else {
        (400, 200)
    };

    let (cx, cy) = clamp_to_work_area(app, x, y, width, height, None);
    window
        .set_position(PhysicalPosition::new(cx, cy))
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn show_popup(app: &AppHandle, anchor: &str, payload: Value) -> Result<(), String> {
    let started = Instant::now();
    let window = popup_window(app)?;
    let visible = window.is_visible().unwrap_or(false);
    if !visible {
        position_popup(app, anchor)?;
    }
    let state = app.state::<AppState>();
    state.suppress_blur_for(300);
    window.show().map_err(|e| e.to_string())?;
    let _ = window.set_focus();
    let mut message = payload;
    if !message.is_object() {
        message = json!({});
    }
    message["at"] = json!(crate::now_ms());
    window
        .emit("popup:shown", message)
        .map_err(|e| e.to_string())?;
    tracing::info!(
        target: "perf",
        show_popup_us = started.elapsed().as_micros() as u64,
        "popup shown"
    );
    Ok(())
}

pub fn hide_popup(app: &AppHandle) -> Result<(), String> {
    let window = popup_window(app)?;
    if window.is_visible().unwrap_or(false) {
        window.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn toggle_popup(app: &AppHandle, anchor: &str) -> Result<(), String> {
    let window = popup_window(app)?;
    let visible = window.is_visible().unwrap_or(false);
    let focused = window.is_focused().unwrap_or(false);
    if visible && focused {
        hide_popup(app)
    } else {
        show_popup(app, anchor, json!({}))
    }
}

/// 双击标题栏：清除记住的位置，回到默认锚点。
pub fn reset_popup_position(app: &AppHandle) -> Result<(), String> {
    if let Some(state) = app.try_state::<AppState>() {
        if let Ok(mut store) = state.store.lock() {
            store.update_settings(&json!({ "popupPosition": null }));
            store.flush();
        }
    }
    let window = popup_window(app)?;
    if window.is_visible().unwrap_or(false) {
        position_popup(app, "cursor")?;
    }
    Ok(())
}

pub fn set_pinned(app: &AppHandle, pinned: bool) -> bool {
    let state = app.state::<AppState>();
    state
        .popup_pinned
        .store(pinned, std::sync::atomic::Ordering::Relaxed);
    pinned
}

pub fn apply_theme(app: &AppHandle, theme: &str) {
    let value = match theme {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    };
    app.set_theme(value);
}

/// 按需创建工作台窗口（未打开时不占用 WebView 内存）。
fn ensure_workspace(app: &AppHandle) -> Result<WebviewWindow, String> {
    if let Some(window) = app.get_webview_window("workspace") {
        return Ok(window);
    }
    let window = tauri::WebviewWindowBuilder::new(
        app,
        "workspace",
        tauri::WebviewUrl::App("workspace/index.html".into()),
    )
    .title("EasyTranslate 工作台")
    .inner_size(1180.0, 760.0)
    .min_inner_size(720.0, 460.0)
    .visible(false)
    .decorations(true)
    .title_bar_style(tauri::TitleBarStyle::Overlay)
    .hidden_title(true)
    .traffic_light_position(tauri::LogicalPosition::new(14.0, 14.0))
    .transparent(true)
    .effects(tauri::utils::config::WindowEffectsConfig {
        effects: vec![tauri::window::Effect::Sidebar],
        state: Some(tauri::window::EffectState::FollowsWindowActiveState),
        radius: None,
        color: None,
        interactive: false,
    })
    .build()
    .map_err(|e| e.to_string())?;
    Ok(window)
}

pub fn open_workspace(app: &AppHandle, payload: Value) -> Result<(), String> {
    if let Some(state) = app.try_state::<AppState>() {
        if let Ok(mut slot) = state.workspace_payload.lock() {
            *slot = Some(payload.clone());
        }
    }
    let window = ensure_workspace(app)?;
    window
        .emit("workspace:open", payload)
        .map_err(|e| e.to_string())?;
    // 全屏应用所在的 Space 也能看到工作台
    let _ = window.set_visible_on_all_workspaces(true);
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
    window.show().map_err(|e| e.to_string())?;
    let _ = window.set_focus();
    Ok(())
}

pub fn toggle_workspace_pin(app: &AppHandle) -> Result<bool, String> {
    let window = ensure_workspace(app)?;
    let next = !window.is_always_on_top().unwrap_or(false);
    window.set_always_on_top(next).map_err(|e| e.to_string())?;
    Ok(next)
}

/// 失焦隐藏：固定时或刚显示后的抑制窗口内不触发；延迟 80ms 复查焦点，避免菜单/对话框误判。
pub fn attach_popup_behaviour(app: &AppHandle) {
    let Some(window) = app.get_webview_window("popup") else {
        return;
    };
    let handle = app.clone();
    window.on_window_event(move |event| match event {
        tauri::WindowEvent::Focused(false) => {
            if let Some(state) = handle.try_state::<AppState>() {
                if state
                    .popup_pinned
                    .load(std::sync::atomic::Ordering::Relaxed)
                    || state.blur_suppressed()
                {
                    return;
                }
            }
            let handle = handle.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(80));
                let Some(window) = handle.get_webview_window("popup") else {
                    return;
                };
                if let Some(state) = handle.try_state::<AppState>() {
                    if state
                        .popup_pinned
                        .load(std::sync::atomic::Ordering::Relaxed)
                        || state.blur_suppressed()
                    {
                        return;
                    }
                }
                if !window.is_focused().unwrap_or(false) {
                    let _ = window.hide();
                }
            });
        }
        // 分辨率 / 缩放变化：延迟到拖动结束后再按 screenId + 归一化坐标回正。
        tauri::WindowEvent::ScaleFactorChanged { .. } => {
            let handle = handle.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(160));
                let Some(state) = handle.try_state::<AppState>() else {
                    return;
                };
                if state
                    .drag
                    .lock()
                    .map(|drag| drag.is_some())
                    .unwrap_or(false)
                {
                    return;
                }
                if let Some(window) = handle.get_webview_window("popup") {
                    if window.is_visible().unwrap_or(false) {
                        let _ = position_popup(&handle, "restore");
                    }
                }
            });
        }
        _ => {}
    });
}
