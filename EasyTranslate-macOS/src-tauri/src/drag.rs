//! 弹窗拖动：坐标换算、跨屏夹取与位置持久化。
//!
//! 为什么不用 `data-tauri-drag-region`：popup 是非激活 NSPanel，未聚焦时首击只会聚焦不移动
//! （tauri#11605）；macOS 27.2 上 `performWindowDragWithEvent:` 还有已知的间歇失效（warp#16508）。
//! 因此由前端在可拖区按下鼠标后合帧送屏幕坐标，Rust 负责换算、8ms 合并位移、夹取与落盘。

use crate::state::AppState;
use serde::Serialize;
use serde_json::{json, Value};
use std::time::Duration;
use tauri::{AppHandle, Manager, Monitor, PhysicalPosition};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkArea {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl WorkArea {
    fn contains(self, point: (i32, i32)) -> bool {
        point.0 >= self.x
            && point.0 <= self.x + self.width as i32
            && point.1 >= self.y
            && point.1 <= self.y + self.height as i32
    }

    fn distance(self, point: (i32, i32)) -> i64 {
        let cx = self.x + self.width as i32 / 2;
        let cy = self.y + self.height as i32 / 2;
        (point.0 - cx).abs() as i64 + (point.1 - cy).abs() as i64
    }
}

#[derive(Debug, Clone)]
pub struct ScreenInfo {
    /// 显示器名 + 工作区尺寸/原点；分辨率变化会改变 id，从而触发回正。
    pub id: String,
    pub area: WorkArea,
}

#[derive(Debug, Clone, Copy)]
pub struct DragSession {
    pub start_x: f64,
    pub start_y: f64,
    pub win_x: i32,
    pub win_y: i32,
    pub scale: f64,
    /// 最近一次计算出的目标位置；end 时即使 8ms worker 尚未应用也能落盘。
    pub last: (i32, i32),
    /// 等待 8ms 合并后应用的位置。
    pub pending: Option<(i32, i32)>,
    /// 是否已有 8ms worker 在跑。
    pub worker: bool,
    /// 会话令牌：end/新拖动后旧 worker 即使已取出 pending 也不能再应用。
    pub token: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DragResult {
    pub x: i32,
    pub y: i32,
    pub pinned: bool,
}

fn monitor_area(monitor: &Monitor) -> WorkArea {
    let area = monitor.work_area();
    WorkArea {
        x: area.position.x,
        y: area.position.y,
        width: area.size.width,
        height: area.size.height,
    }
}

fn monitor_id(monitor: &Monitor) -> String {
    let area = monitor_area(monitor);
    let name = monitor
        .name()
        .cloned()
        .unwrap_or_else(|| "display".to_string());
    format!(
        "{}@{}x{}+{}+{}",
        name, area.width, area.height, area.x, area.y
    )
}

fn screens(app: &AppHandle) -> Vec<ScreenInfo> {
    app.available_monitors()
        .map(|monitors| {
            monitors
                .iter()
                .map(|monitor| ScreenInfo {
                    id: monitor_id(monitor),
                    area: monitor_area(monitor),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// 指针所在屏优先；指针不在任何屏时用窗口中心所在屏；再退到最近的屏。
fn choose_screen(
    screens: &[ScreenInfo],
    pointer: Option<(i32, i32)>,
    center: (i32, i32),
) -> Option<&ScreenInfo> {
    if let Some(point) = pointer {
        if let Some(screen) = screens.iter().find(|screen| screen.area.contains(point)) {
            return Some(screen);
        }
    }
    if let Some(screen) = screens.iter().find(|screen| screen.area.contains(center)) {
        return Some(screen);
    }
    if let Some(point) = pointer {
        return screens
            .iter()
            .min_by_key(|screen| screen.area.distance(point));
    }
    screens.first()
}

fn clamp_rect(x: i32, y: i32, w: u32, h: u32, area: WorkArea) -> (i32, i32) {
    let max_x = area.x + area.width as i32 - w as i32;
    let max_y = area.y + area.height as i32 - h as i32;
    (
        x.clamp(area.x, max_x.max(area.x)),
        y.clamp(area.y, max_y.max(area.y)),
    )
}

/// 把窗口矩形夹取到某个显示器工作区内；优先使用指针所在屏幕（而不是窗口中心）。
pub fn clamp_to_work_area(
    app: &AppHandle,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    pointer: Option<(i32, i32)>,
) -> (i32, i32) {
    let screens = screens(app);
    let center = (x + w as i32 / 2, y + h as i32 / 2);
    match choose_screen(&screens, pointer, center) {
        Some(screen) => clamp_rect(x, y, w, h, screen.area),
        None => (x, y),
    }
}

pub fn normalize_position(area: WorkArea, x: i32, y: i32, w: u32, h: u32) -> (f64, f64) {
    let range_x = (area.width as i32 - w as i32).max(0) as f64;
    let range_y = (area.height as i32 - h as i32).max(0) as f64;
    let rel_x = if range_x > 0.0 {
        ((x - area.x) as f64 / range_x).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let rel_y = if range_y > 0.0 {
        ((y - area.y) as f64 / range_y).clamp(0.0, 1.0)
    } else {
        0.5
    };
    (rel_x, rel_y)
}

pub fn denormalize_position(area: WorkArea, rel_x: f64, rel_y: f64, w: u32, h: u32) -> (i32, i32) {
    let range_x = (area.width as i32 - w as i32).max(0) as f64;
    let range_y = (area.height as i32 - h as i32).max(0) as f64;
    (
        area.x + (rel_x.clamp(0.0, 1.0) * range_x).round() as i32,
        area.y + (rel_y.clamp(0.0, 1.0) * range_y).round() as i32,
    )
}

/// 从设置恢复位置：新格式为归一化坐标 + screenId；旧格式（物理 x/y）继续兼容。
/// screenId 找不到时返回 None，让调用方回正到默认锚点。
pub fn restore(app: &AppHandle, w: u32, h: u32) -> Option<(i32, i32)> {
    let state = app.try_state::<AppState>()?;
    let settings = state.settings();
    let position = settings.get("popupPosition")?;
    if let Some(screen_id) = position.get("screenId").and_then(Value::as_str) {
        let screens = screens(app);
        let screen = screens.iter().find(|screen| screen.id == screen_id)?;
        let rel_x = position.get("x").and_then(Value::as_f64)?;
        let rel_y = position.get("y").and_then(Value::as_f64)?;
        return Some(denormalize_position(screen.area, rel_x, rel_y, w, h));
    }
    let x = position.get("x").and_then(Value::as_i64)? as i32;
    let y = position.get("y").and_then(Value::as_i64)? as i32;
    Some(clamp_to_work_area(app, x, y, w, h, None))
}

fn persist(app: &AppHandle, x: i32, y: i32, w: u32, h: u32, pointer: Option<(i32, i32)>) {
    let screens = screens(app);
    let center = (x + w as i32 / 2, y + h as i32 / 2);
    let Some(screen) = choose_screen(&screens, pointer, center) else {
        return;
    };
    let (rel_x, rel_y) = normalize_position(screen.area, x, y, w, h);
    let state = app.state::<AppState>();
    {
        let mut store = match state.store.lock() {
            Ok(store) => store,
            Err(_) => return,
        };
        store.update_settings(&json!({
            "popupPosition": {
                "screenId": screen.id,
                "x": rel_x,
                "y": rel_y
            }
        }));
        store.flush();
    }
}

fn pointer_point(app: &AppHandle) -> Option<(i32, i32)> {
    app.cursor_position()
        .ok()
        .map(|point| (point.x.round() as i32, point.y.round() as i32))
}

/// 8ms 位移合并 worker：每轮只应用最新 pending 位置。
fn apply_loop(app: AppHandle) {
    enum Step {
        Apply(u64, (i32, i32)),
        Idle,
        Stop,
    }
    loop {
        std::thread::sleep(Duration::from_millis(8));
        let Some(state) = app.try_state::<AppState>() else {
            break;
        };
        let step = {
            let mut drag = match state.drag.lock() {
                Ok(drag) => drag,
                Err(_) => break,
            };
            match drag.as_mut() {
                None => Step::Stop,
                Some(session) => match session.pending.take() {
                    Some(position) => {
                        session.last = position;
                        Step::Apply(session.token, position)
                    }
                    None => {
                        session.worker = false;
                        Step::Idle
                    }
                },
            }
        };
        match step {
            Step::Apply(token, (x, y)) => {
                let Some(window) = app.get_webview_window("popup") else {
                    break;
                };
                // end() 可能已经把会话取走；旧 worker 不得覆盖最终位置。
                let current = state
                    .drag
                    .lock()
                    .map(|drag| drag.as_ref().map(|session| session.token) == Some(token))
                    .unwrap_or(false);
                if !current {
                    break;
                }
                if let Err(error) = window.set_position(PhysicalPosition::new(x, y)) {
                    tracing::warn!(%error, "拖动应用位置失败");
                    if let Ok(mut drag) = state.drag.lock() {
                        if let Some(session) = drag.as_mut() {
                            session.worker = false;
                        }
                    }
                    break;
                }
            }
            Step::Idle | Step::Stop => break,
        }
    }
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
    let position = window.outer_position().map_err(|e| e.to_string())?;
    let scale = window.scale_factor().unwrap_or(1.0);
    let pinned = state
        .store
        .lock()
        .map(|store| store.setting("dragPinsPopup").as_bool().unwrap_or(true))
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
            win_x: position.x,
            win_y: position.y,
            scale,
            last: (position.x, position.y),
            pending: None,
            worker: false,
            token: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos() as u64)
                .unwrap_or(1),
        });
    }
    Ok(DragResult {
        x: position.x,
        y: position.y,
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
        pointer_point(app),
    );
    let spawn = {
        let mut drag = state
            .drag
            .lock()
            .map_err(|_| "拖动状态不可用".to_string())?;
        match drag.as_mut() {
            Some(session) => {
                session.last = (x, y);
                session.pending = Some((x, y));
                if session.worker {
                    false
                } else {
                    session.worker = true;
                    true
                }
            }
            None => false,
        }
    };
    if spawn {
        let app = app.clone();
        std::thread::spawn(move || apply_loop(app));
    }
    Ok(DragResult {
        x,
        y,
        pinned: state
            .popup_pinned
            .load(std::sync::atomic::Ordering::Relaxed),
    })
}

pub fn end(app: &AppHandle, state: &AppState, _reason: Option<String>) -> Result<Value, String> {
    let session = {
        let mut drag = state
            .drag
            .lock()
            .map_err(|_| "拖动状态不可用".to_string())?;
        drag.take()
    };
    let window = app
        .get_webview_window("popup")
        .ok_or_else(|| "弹窗未就绪".to_string())?;
    let size = window.outer_size().map_err(|e| e.to_string())?;
    let current = window.outer_position().ok();
    let target = session
        .map(|session| session.last)
        .or_else(|| current.map(|position| (position.x, position.y)));
    if let Some((x, y)) = target {
        let _ = window.set_position(PhysicalPosition::new(x, y));
        persist(app, x, y, size.width, size.height, pointer_point(app));
    }
    let pinned = state
        .popup_pinned
        .load(std::sync::atomic::Ordering::Relaxed);
    Ok(json!({
        "x": target.map(|value| value.0).unwrap_or(0),
        "y": target.map(|value| value.1).unwrap_or(0),
        "pinned": pinned
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(id: &str, x: i32, y: i32, width: u32, height: u32) -> ScreenInfo {
        ScreenInfo {
            id: id.to_string(),
            area: WorkArea {
                x,
                y,
                width,
                height,
            },
        }
    }

    #[test]
    fn drag_math_is_scale_aware() {
        let session = DragSession {
            start_x: 100.0,
            start_y: 100.0,
            win_x: 500,
            win_y: 40,
            scale: 2.0,
            last: (500, 40),
            pending: None,
            worker: false,
            token: 1,
        };
        let dx = ((140.0 - session.start_x) * session.scale).round() as i32;
        let dy = ((110.0 - session.start_y) * session.scale).round() as i32;
        assert_eq!((session.win_x + dx, session.win_y + dy), (580, 60));
    }

    #[test]
    fn pointer_screen_wins_over_window_center() {
        let screens = [
            screen("left", 0, 0, 1920, 1080),
            screen("right", 1920, 0, 2560, 1440),
        ];
        // 窗口中心还在左屏，但指针已经进入右屏：应夹到右屏工作区。
        let chosen = choose_screen(&screens, Some((2300, 200)), (960, 500)).unwrap();
        assert_eq!(chosen.id, "right");
        assert_eq!(clamp_rect(100, 100, 420, 600, chosen.area), (1920, 100));
    }

    #[test]
    fn normalized_position_round_trip_and_clamps() {
        let area = WorkArea {
            x: 100,
            y: 50,
            width: 1600,
            height: 1000,
        };
        let (rx, ry) = normalize_position(area, 100, 50, 400, 600);
        assert_eq!((rx, ry), (0.0, 0.0));
        assert_eq!(denormalize_position(area, rx, ry, 400, 600), (100, 50));
        let (rx, ry) = normalize_position(area, 2000, 2000, 400, 600);
        assert_eq!((rx, ry), (1.0, 1.0));
        assert_eq!(denormalize_position(area, 9.0, -1.0, 400, 600), (1300, 50));
    }
}
