//! 弹窗拖动：坐标换算、跨屏夹取与位置持久化。
//!
//! 为什么不用 `data-tauri-drag-region`：popup 是非激活 NSPanel，未聚焦时首击只会聚焦不移动
//! （tauri#11605）；macOS 27.2 上 `performWindowDragWithEvent:` 还有已知的间歇失效（warp#16508）。
//! 因此由前端在可拖区按下鼠标后送屏幕坐标，Rust 负责换算、夹取与落盘，拖动本身不依赖系统拖动循环。

use crate::state::AppState;
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, PhysicalPosition};

#[derive(Debug, Clone, Copy)]
pub struct DragSession {
    pub start_x: f64,
    pub start_y: f64,
    pub win_x: i32,
    pub win_y: i32,
    pub scale: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DragResult {
    pub x: i32,
    pub y: i32,
    pub pinned: bool,
}

/// 把窗口矩形夹取到某个显示器工作区内；优先使用窗口中心所在屏幕。
pub fn clamp_to_work_area(app: &AppHandle, x: i32, y: i32, w: u32, h: u32) -> (i32, i32) {
    let monitors = match app.available_monitors() {
        Ok(m) if !m.is_empty() => m,
        _ => return (x, y),
    };
    let center = (x + w as i32 / 2, y + h as i32 / 2);
    let mut best = &monitors[0];
    let mut best_score = i64::MAX;
    for monitor in &monitors {
        let p = monitor.position();
        let s = monitor.size();
        let inside = center.0 >= p.x
            && center.0 <= p.x + s.width as i32
            && center.1 >= p.y
            && center.1 <= p.y + s.height as i32;
        let score = if inside {
            0
        } else {
            let dx = (center.0 - (p.x + s.width as i32 / 2)).abs() as i64;
            let dy = (center.1 - (p.y + s.height as i32 / 2)).abs() as i64;
            dx + dy
        };
        if score < best_score {
            best_score = score;
            best = monitor;
        }
    }
    let area = best.work_area();
    let max_x = area.position.x + area.size.width as i32 - w as i32;
    let max_y = area.position.y + area.size.height as i32 - h as i32;
    (
        x.clamp(area.position.x, max_x.max(area.position.x)),
        y.clamp(area.position.y, max_y.max(area.position.y)),
    )
}

pub fn start(
    app: &AppHandle,
    state: &AppState,
    screen_x: f64,
    screen_y: f64,
) -> Result<DragResult, String> {
    let window = app
        .get_webview_window("popup")
        .ok_or_else(|| "弹窗未就绪".to_string())?;
    let pos = window.outer_position().map_err(|e| e.to_string())?;
    let scale = window.scale_factor().unwrap_or(1.0);
    let pinned = state
        .store
        .lock()
        .map(|s| s.setting("dragPinsPopup").as_bool().unwrap_or(true))
        .unwrap_or(true);
    if pinned {
        state
            .popup_pinned
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if let Ok(mut drag) = state.drag.lock() {
        *drag = Some(DragSession {
            start_x: screen_x,
            start_y: screen_y,
            win_x: pos.x,
            win_y: pos.y,
            scale,
        });
    }
    Ok(DragResult {
        x: pos.x,
        y: pos.y,
        pinned: state
            .popup_pinned
            .load(std::sync::atomic::Ordering::Relaxed),
    })
}

pub fn r#move(
    app: &AppHandle,
    state: &AppState,
    screen_x: f64,
    screen_y: f64,
) -> Result<DragResult, String> {
    let session = {
        let drag = state
            .drag
            .lock()
            .map_err(|_| "拖动状态不可用".to_string())?;
        *drag
    };
    let Some(session) = session else {
        return Ok(DragResult {
            x: 0,
            y: 0,
            pinned: state
                .popup_pinned
                .load(std::sync::atomic::Ordering::Relaxed),
        });
    };
    let window = app
        .get_webview_window("popup")
        .ok_or_else(|| "弹窗未就绪".to_string())?;
    let dx = ((screen_x - session.start_x) * session.scale).round() as i32;
    let dy = ((screen_y - session.start_y) * session.scale).round() as i32;
    let size = window.outer_size().map_err(|e| e.to_string())?;
    let (x, y) = clamp_to_work_area(
        app,
        session.win_x + dx,
        session.win_y + dy,
        size.width,
        size.height,
    );
    window
        .set_position(PhysicalPosition::new(x, y))
        .map_err(|e| e.to_string())?;
    Ok(DragResult {
        x,
        y,
        pinned: state
            .popup_pinned
            .load(std::sync::atomic::Ordering::Relaxed),
    })
}

pub fn end(app: &AppHandle, state: &AppState) -> Result<Value, String> {
    if let Ok(mut drag) = state.drag.lock() {
        *drag = None;
    }
    let window = app
        .get_webview_window("popup")
        .ok_or_else(|| "弹窗未就绪".to_string())?;
    let pos = window.outer_position().map_err(|e| e.to_string())?;
    let pinned = state
        .popup_pinned
        .load(std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut store) = state.store.lock() {
        store.update_settings(&json!({
            "popupPosition": { "x": pos.x, "y": pos.y }
        }));
        store.flush();
    }
    Ok(json!({ "x": pos.x, "y": pos.y, "pinned": pinned }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_math_is_scale_aware() {
        let session = DragSession {
            start_x: 100.0,
            start_y: 100.0,
            win_x: 500,
            win_y: 40,
            scale: 2.0,
        };
        let dx = ((140.0 - session.start_x) * session.scale).round() as i32;
        let dy = ((110.0 - session.start_y) * session.scale).round() as i32;
        assert_eq!((session.win_x + dx, session.win_y + dy), (580, 60));
    }
}
