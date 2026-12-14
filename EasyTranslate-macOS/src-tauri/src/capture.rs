//! 截图会话：抓屏 → 缩略预览 → 覆盖层 → 标注合成 → 复制/保存/钉图/识别二维码。
//!
//! 全分辨率帧只在 Rust；发给 WebView 的只有缩略 JPEG 和放大镜小块。

use crate::state::AppState;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use et_macos::annotate::{self, Selection, Shape};
use et_macos::screen::{self, DisplayInfo, Frame};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::ipc::Response;
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, State, WebviewUrl,
    WebviewWindowBuilder,
};

type CmdResult<T> = Result<T, String>;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RectDto {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FinishRequest {
    pub action: String,
    pub rect: RectDto,
    #[serde(default)]
    pub shapes: Vec<Shape>,
    #[serde(default)]
    pub scale_factor: f64,
    /// 窗口截图时附带阴影与圆角
    #[serde(default)]
    pub shadow: bool,
}

struct Session {
    id: u64,
    mode: String,
    display: DisplayInfo,
    rects: Vec<Value>,
    frame: Arc<Frame>,
    preview: Vec<u8>,
}

#[derive(Clone)]
struct PinEntry {
    data_url: String,
    width: f64,
    height: f64,
    zoom: f64,
}

pub struct CaptureManager {
    session: Mutex<Option<Session>>,
    busy: AtomicBool,
    next: AtomicU64,
    pins: Mutex<HashMap<String, PinEntry>>,
}

impl Default for CaptureManager {
    fn default() -> Self {
        Self {
            session: Mutex::new(None),
            busy: AtomicBool::new(false),
            next: AtomicU64::new(1),
            pins: Mutex::new(HashMap::new()),
        }
    }
}

impl CaptureManager {
    pub fn new() -> Self {
        Self::default()
    }

    fn take(&self) -> Option<Session> {
        self.session.lock().ok()?.take()
    }

    fn id(&self) -> Option<u64> {
        self.session.lock().ok()?.as_ref().map(|s| s.id)
    }
}

fn overlay_window(app: &AppHandle) -> CmdResult<tauri::WebviewWindow> {
    if let Some(window) = app.get_webview_window("overlay") {
        return Ok(window);
    }
    let probe = r#"
(function () {
  const send = (message) => { try { window.__TAURI_INTERNALS__.invoke('capture_log', { message: String(message) }); } catch (_) {} };
  window.addEventListener('error', (event) => send('overlay error: ' + (event.message || '') + ' @' + (event.filename || '') + ':' + (event.lineno || 0)), true);
  window.addEventListener('unhandledrejection', (event) => send('overlay rejection: ' + ((event.reason && (event.reason.message || event.reason)) || 'unknown')));
})();
"#;
    let window =
        WebviewWindowBuilder::new(app, "overlay", WebviewUrl::App("capture/index.html".into()))
            .initialization_script(probe)
            .title("EasyTranslate 截图")
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .resizable(false)
            .maximizable(false)
            .minimizable(false)
            .skip_taskbar(true)
            .always_on_top(true)
            .visible(false)
            .build()
            .map_err(|e| e.to_string())?;
    let _ = window.set_visible_on_all_workspaces(true);
    Ok(window)
}

/// 原生覆盖层截图（实验）：抓屏后交给 AppKit 覆盖层，复制结果到剪贴板。
fn show_native_capture(
    app: &AppHandle,
    display: &DisplayInfo,
    frame: std::sync::Arc<Frame>,
) -> CmdResult<()> {
    let png = screen::encode_png(&frame.rgba, frame.width, frame.height)?;
    let scale = display.scale;
    let width = display.width;
    let height = display.height;
    let display_x = display.x;
    let display_y = display.y;
    let copy_app = app.clone();
    let save_app = app.clone();
    let pin_app = app.clone();
    let ocr_app = app.clone();
    let cancel_app = app.clone();
    let copy_frame = frame.clone();
    let shared_frame = frame.clone();
    app.run_on_main_thread(move || {
        let on_copy = Box::new(
            move |x: f64,
                  y: f64,
                  w: f64,
                  h: f64,
                  native_shapes: Vec<et_macos::overlay::NativeShape>| {
                let selection = et_macos::annotate::Selection { x, y, w, h };
                let shapes = convert_native_shapes(native_shapes);
                if let Ok(composed) =
                    et_macos::annotate::compose(&copy_frame, selection, scale, &shapes)
                {
                    if let Ok(png) =
                        screen::encode_png(&composed.rgba, composed.width, composed.height)
                    {
                        et_macos::pasteboard::write_png(&png);
                    }
                }
                if let Some(state) = copy_app.try_state::<AppState>() {
                    state.capture.busy.store(false, Ordering::SeqCst);
                }
                et_macos::overlay::close_all();
            },
        );
        let on_save = {
            let save_frame = shared_frame.clone();
            Box::new(
                move |x: f64,
                      y: f64,
                      w: f64,
                      h: f64,
                      shapes: Vec<et_macos::overlay::NativeShape>| {
                    if let Some(png) =
                        compose_native_selection(&save_frame, x, y, w, h, shapes, scale)
                    {
                        et_macos::overlay::save_png(&png, "截图.png");
                    }
                    if let Some(state) = save_app.try_state::<AppState>() {
                        state.capture.busy.store(false, Ordering::SeqCst);
                    }
                    et_macos::overlay::close_all();
                },
            )
        };
        let on_pin = {
            let pin_frame = shared_frame.clone();
            let dx = display_x;
            let dy = display_y;
            Box::new(
                move |x: f64,
                      y: f64,
                      w: f64,
                      h: f64,
                      shapes: Vec<et_macos::overlay::NativeShape>| {
                    if let Some(png) =
                        compose_native_selection(&pin_frame, x, y, w, h, shapes, scale)
                    {
                        let _ = et_macos::pin::show(&png, dx + x, dy + y);
                    }
                    if let Some(state) = pin_app.try_state::<AppState>() {
                        state.capture.busy.store(false, Ordering::SeqCst);
                    }
                    et_macos::overlay::close_all();
                },
            )
        };
        let on_ocr = {
            let ocr_frame = shared_frame.clone();
            Box::new(
                move |x: f64,
                      y: f64,
                      w: f64,
                      h: f64,
                      _shapes: Vec<et_macos::overlay::NativeShape>| {
                    let png = compose_native_selection(&ocr_frame, x, y, w, h, Vec::new(), scale);
                    let ocr_app = ocr_app.clone();
                    std::thread::spawn(move || {
                        if let Some(png) = png {
                            if let Ok(text) =
                                et_macos::ocr::recognize_text(&png, &["zh-Hans", "en-US"])
                            {
                                let trimmed = text.trim();
                                if !trimmed.is_empty() {
                                    et_macos::pasteboard::write_text(trimmed);
                                }
                            }
                        }
                        let close_app = ocr_app.clone();
                        let _ = ocr_app.run_on_main_thread(move || {
                            if let Some(state) = close_app.try_state::<AppState>() {
                                state.capture.busy.store(false, Ordering::SeqCst);
                            }
                            et_macos::overlay::close_all();
                        });
                    });
                },
            )
        };
        let on_cancel = Box::new(move || {
            if let Some(state) = cancel_app.try_state::<AppState>() {
                state.capture.busy.store(false, Ordering::SeqCst);
            }
            et_macos::overlay::close_all();
        });
        let test_mode = std::env::var_os("ET_NATIVE_CAPTURE_TEST").is_some();
        let config = et_macos::overlay::OverlayConfig {
            png: &png,
            screen_x: 0.0,
            screen_y: 0.0,
            width,
            height,
            preset: if test_mode {
                Some((200.0, (height - 600.0).max(0.0), 600.0, 400.0))
            } else {
                None
            },
            preset_shapes: Vec::new(),
            initial_mouse: if test_mode {
                Some((600.0, 700.0))
            } else {
                None
            },
        };
        if let Err(error) =
            et_macos::overlay::show(config, on_copy, on_save, on_pin, on_ocr, on_cancel)
        {
            tracing::warn!(%error, "原生覆盖层创建失败");
        }
    })
    .map_err(|e| e.to_string())
}

fn compose_native_selection(
    frame: &Frame,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    shapes: Vec<et_macos::overlay::NativeShape>,
    scale: f64,
) -> Option<Vec<u8>> {
    let selection = et_macos::annotate::Selection { x, y, w, h };
    let shapes = convert_native_shapes(shapes);
    let composed = et_macos::annotate::compose(frame, selection, scale, &shapes).ok()?;
    screen::encode_png(&composed.rgba, composed.width, composed.height).ok()
}

fn convert_native_shapes(
    shapes: Vec<et_macos::overlay::NativeShape>,
) -> Vec<et_macos::annotate::Shape> {
    shapes
        .into_iter()
        .map(|shape| match shape {
            et_macos::overlay::NativeShape::Rect { x, y, w, h } => {
                et_macos::annotate::Shape::Rect {
                    x,
                    y,
                    w,
                    h,
                    color: "#0a84ff".to_string(),
                    size: 3.0,
                }
            }
            et_macos::overlay::NativeShape::Ellipse { x, y, w, h } => {
                et_macos::annotate::Shape::Ellipse {
                    x,
                    y,
                    w,
                    h,
                    color: "#0a84ff".to_string(),
                    size: 3.0,
                }
            }
            et_macos::overlay::NativeShape::Arrow { x1, y1, x2, y2 } => {
                et_macos::annotate::Shape::Arrow {
                    x1,
                    y1,
                    x2,
                    y2,
                    color: "#0a84ff".to_string(),
                    size: 3.0,
                }
            }
            et_macos::overlay::NativeShape::Pen { pts } => et_macos::annotate::Shape::Pen {
                pts: pts
                    .into_iter()
                    .map(|(x, y)| et_macos::annotate::Point { x, y })
                    .collect(),
                color: "#0a84ff".to_string(),
                size: 3.0,
            },
            et_macos::overlay::NativeShape::Mosaic { pts, size } => {
                et_macos::annotate::Shape::Mosaic {
                    pts: pts
                        .into_iter()
                        .map(|(x, y)| et_macos::annotate::Point { x, y })
                        .collect(),
                    color: String::new(),
                    size,
                }
            }
            et_macos::overlay::NativeShape::Number { x, y, n } => {
                et_macos::annotate::Shape::Number {
                    x,
                    y,
                    n,
                    color: "#0a84ff".to_string(),
                    size: 3.0,
                }
            }
            et_macos::overlay::NativeShape::Text { x, y, text } => {
                et_macos::annotate::Shape::Text {
                    x,
                    y,
                    text,
                    color: "#ffffff".to_string(),
                    size: 16.0,
                }
            }
        })
        .collect()
}

/// 开始截图：抓取鼠标所在显示器并准备覆盖层。
pub async fn start(app: &AppHandle, mode: &str) -> CmdResult<Value> {
    tracing::info!(mode, "capture start");
    let state = app.state::<AppState>();
    if state.capture.busy.swap(true, Ordering::SeqCst) {
        return Err("截图正在进行中".to_string());
    }
    let mode = mode.to_string();

    if et_macos::permissions::screen_status() != "granted" {
        tracing::warn!("屏幕录制权限未授予，尝试请求");
        let granted = et_macos::permissions::request_screen();
        state.capture.busy.store(false, Ordering::SeqCst);
        if !granted {
            return Err(
                "需要屏幕录制权限：请在系统设置中允许 EasyTranslate，然后重新打开应用".to_string(),
            );
        }
    }

    // 先隐藏自身窗口，避免把弹窗/覆盖层截进去
    if let Some(popup) = app.get_webview_window("popup") {
        if popup.is_visible().unwrap_or(false) {
            let _ = popup.hide();
        }
    }
    if let Some(overlay) = app.get_webview_window("overlay") {
        if overlay.is_visible().unwrap_or(false) {
            let _ = overlay.hide();
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(120));

    let Some(display) = screen::cursor_point().and_then(|(x, y)| screen::display_at(x, y)) else {
        state.capture.busy.store(false, Ordering::SeqCst);
        return Err("没有可用的显示器".to_string());
    };

    let display_for_capture = display;
    let captured = tauri::async_runtime::spawn_blocking(move || {
        let frame = screen::capture_display(display_for_capture)?;
        let (preview_rgba, preview_w, preview_h) = screen::downscale(&frame, 2560);
        let preview = screen::encode_jpeg(&preview_rgba, preview_w, preview_h, 82)?;
        Ok::<_, String>((frame, preview))
    })
    .await
    .map_err(|e| e.to_string())?;

    let (frame, preview) = match captured {
        Ok(value) => value,
        Err(error) => {
            state.capture.busy.store(false, Ordering::SeqCst);
            return Err(error);
        }
    };

    if std::env::var_os("ET_NATIVE_CAPTURE").is_some() {
        let frame = std::sync::Arc::new(frame);
        if let Err(error) = show_native_capture(app, &display, frame) {
            state.capture.busy.store(false, Ordering::SeqCst);
            return Err(error);
        }
        return Ok(json!({ "native": true }));
    }

    let id = state.capture.next.fetch_add(1, Ordering::SeqCst);
    let pid = std::process::id() as i32;
    let windows: Vec<Value> = et_macos::windows::list_on_screen(pid)
        .into_iter()
        .map(|w| {
            json!({
                "x": w.x - display.x,
                "y": w.y - display.y,
                "w": w.w,
                "h": w.h,
                "owner": w.owner,
            })
        })
        .collect();

    let window = overlay_window(app)?;
    tracing::info!(session = id, "overlay window ready");
    window
        .set_position(LogicalPosition::new(display.x, display.y))
        .map_err(|e| e.to_string())?;
    window
        .set_size(LogicalSize::new(display.width, display.height))
        .map_err(|e| e.to_string())?;

    if let Ok(mut slot) = state.capture.session.lock() {
        *slot = Some(Session {
            id,
            mode: mode.clone(),
            display,
            rects: windows.clone(),
            frame: Arc::new(frame),
            preview,
        });
    }

    tracing::info!(?windows, "capture windows listed");
    let _ = window.emit(
        "capture:open",
        json!({
            "session": id,
            "mode": mode,
            "width": display.width,
            "height": display.height,
            "scaleFactor": display.scale,
        }),
    );
    let _ = window.emit(
        "capture:windows",
        json!({ "session": id, "rects": windows }),
    );

    // 兜底：前端若因异常没报到，也把覆盖层显示出来并记录，便于定位问题
    let fallback = window.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(2500));
        let visible = fallback.is_visible().unwrap_or(false);
        tracing::warn!(visible, "overlay visibility check");
        if !visible {
            let _ = fallback.show();
            let _ = fallback.set_focus();
        }
    });

    Ok(json!({
        "session": id,
        "mode": mode,
        "width": display.width,
        "height": display.height,
        "scaleFactor": display.scale,
    }))
}

/// 快捷键/托盘入口：后台启动截图，失败只记录日志。
pub fn start_in_background(app: &AppHandle, mode: &str) {
    let app = app.clone();
    let mode = mode.to_string();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = start(&app, &mode).await {
            tracing::warn!(%error, "启动截图失败");
        }
    });
}

#[tauri::command]
pub async fn capture_start(app: AppHandle, mode: Option<String>) -> CmdResult<Value> {
    start(&app, mode.as_deref().unwrap_or("annotate")).await
}

/// 前端诊断：把覆盖层里的异常写进日志。
#[tauri::command]
pub fn capture_log(message: String) {
    tracing::warn!(target: "capture-js", "{message}");
}

/// 覆盖层页面加载后主动拉取当前会话（避免事件早于页面就绪而丢失）。
#[tauri::command]
pub fn capture_meta(state: State<'_, AppState>) -> CmdResult<Value> {
    let guard = state
        .capture
        .session
        .lock()
        .map_err(|_| "截图会话不可用".to_string())?;
    let Some(session) = guard.as_ref() else {
        return Ok(Value::Null);
    };
    Ok(json!({
        "session": session.id,
        "mode": session.mode,
        "width": session.display.width,
        "height": session.display.height,
        "scaleFactor": session.display.scale,
        "rects": session.rects,
    }))
}

/// 缩略预览（JPEG 原始字节，避免 Base64/JSON 膨胀）。
#[tauri::command]
pub async fn capture_preview(state: State<'_, AppState>) -> CmdResult<Response> {
    let preview = {
        let guard = state
            .capture
            .session
            .lock()
            .map_err(|_| "截图会话不可用".to_string())?;
        guard
            .as_ref()
            .map(|s| s.preview.clone())
            .unwrap_or_default()
    };
    if preview.is_empty() {
        return Err("没有可用的截图预览".to_string());
    }
    Ok(Response::new(preview))
}

/// 放大镜：按 CSS 坐标取 22×16 设备像素的 RGBA。
#[tauri::command]
pub async fn capture_loupe(state: State<'_, AppState>, x: f64, y: f64) -> CmdResult<Response> {
    let rgba = {
        let guard = state
            .capture
            .session
            .lock()
            .map_err(|_| "截图会话不可用".to_string())?;
        let Some(session) = guard.as_ref() else {
            return Err("没有进行中的截图".to_string());
        };
        let scale = session.display.scale;
        let device_x = (x * scale).round() as i32 - 11;
        let device_y = (y * scale).round() as i32 - 8;
        screen::crop(&session.frame, device_x, device_y, 22, 16)
    };
    Ok(Response::new(rgba))
}

/// 前端绘制完第一帧后再显示，避免闪白。
#[tauri::command]
pub fn capture_overlay_ready(
    app: AppHandle,
    state: State<'_, AppState>,
    session: Option<u64>,
) -> CmdResult<()> {
    if let (Some(expected), Some(current)) = (session, state.capture.id()) {
        if expected != current {
            return Err("截图会话已过期".to_string());
        }
    }
    tracing::info!(?session, "overlay ready from webview");
    let window = app
        .get_webview_window("overlay")
        .ok_or_else(|| "覆盖层未就绪".to_string())?;
    window.show().map_err(|e| e.to_string())?;
    let _ = window.set_focus();
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
    Ok(())
}

#[tauri::command]
pub fn capture_cancel(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    state.capture.take();
    state.capture.busy.store(false, Ordering::SeqCst);
    if let Some(window) = app.get_webview_window("overlay") {
        let _ = window.hide();
        let _ = window.emit("capture:reset", json!({}));
    }
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    Ok(())
}

fn timestamp_name(prefix: &str) -> String {
    let now = chrono::Local::now();
    format!("{} {}.png", prefix, now.format("%Y-%m-%d %H.%M.%S"))
}

#[tauri::command]
pub async fn capture_finish(
    app: AppHandle,
    state: State<'_, AppState>,
    request: FinishRequest,
) -> CmdResult<Value> {
    let Some(session) = state.capture.take() else {
        return Err("截图会话已结束".to_string());
    };
    state.capture.busy.store(false, Ordering::SeqCst);

    if let Some(window) = app.get_webview_window("overlay") {
        let _ = window.hide();
        let _ = window.emit("capture:reset", json!({}));
    }
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);

    // 识别二维码：只需要底图，不叠加标注
    if request.action == "qr" {
        let rgba = {
            let frame = session.frame.clone();
            let selection = Selection {
                x: request.rect.x,
                y: request.rect.y,
                w: request.rect.w,
                h: request.rect.h,
            };
            let scale = session.display.scale;
            tauri::async_runtime::spawn_blocking(move || {
                annotate::compose(&frame, selection, scale, &[])
                    .map(|c| (c.rgba, c.width, c.height))
            })
            .await
            .map_err(|e| e.to_string())??
        };
        let text = et_macos::qr::decode_rgba(&rgba.0, rgba.1, rgba.2).unwrap_or_default();
        if text.is_empty() {
            return Ok(
                json!({ "action": "qr", "ok": false, "text": "", "message": "未识别到二维码，请重新框选" }),
            );
        }
        if text.starts_with("otpauth") {
            if let Some(popup) = app.get_webview_window("popup") {
                let _ = popup.emit("auth:qr", json!(text));
                let _ = popup.show();
            }
            return Ok(json!({ "action": "qr", "ok": true, "text": text, "otpauth": true }));
        }
        et_macos::pasteboard::write_text(&text);
        if let Some(popup) = app.get_webview_window("popup") {
            let _ = popup.emit("capture:done", json!({ "message": "二维码内容已复制" }));
        }
        return Ok(json!({ "action": "qr", "ok": true, "text": text, "otpauth": false }));
    }

    let scale = if request.scale_factor > 0.0 {
        request.scale_factor
    } else {
        session.display.scale
    };
    let selection = Selection {
        x: request.rect.x,
        y: request.rect.y,
        w: request.rect.w,
        h: request.rect.h,
    };
    // 文字识别：不叠加标注（避免马赛克/文字遮挡原图内容）
    if request.action == "text" {
        let frame = session.frame.clone();
        let text = tauri::async_runtime::spawn_blocking(move || {
            let composed = annotate::compose(&frame, selection, scale, &[])?;
            let png = screen::encode_png(&composed.rgba, composed.width, composed.height)?;
            et_macos::ocr::recognize_text(&png, &["zh-Hans", "en-US"])
        })
        .await
        .map_err(|e| e.to_string())??;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("没有识别到文字".to_string());
        }
        let copied = et_macos::pasteboard::write_text(trimmed);
        let lines = trimmed.lines().count();
        let message = format!(
            "已识别 {lines} 行文字{}",
            if copied { "，已复制" } else { "" }
        );
        if let Some(popup) = app.get_webview_window("popup") {
            let _ = popup.emit("capture:done", json!({ "message": message }));
        }
        return Ok(json!({ "action": "text", "ok": true, "text": trimmed, "lines": lines }));
    }

    let frame = session.frame.clone();
    let shapes = request.shapes.clone();
    let shadow = request.shadow;
    let (png, composed_width, composed_height, pad) =
        tauri::async_runtime::spawn_blocking(move || {
            let composed = annotate::compose(&frame, selection, scale, &shapes)?;
            let (composed, pad) = if shadow {
                annotate::with_window_shadow(&composed, scale)
            } else {
                (composed, 0)
            };
            let png = screen::encode_png(&composed.rgba, composed.width, composed.height)?;
            Ok::<_, String>((png, composed.width, composed.height, pad))
        })
        .await
        .map_err(|e| e.to_string())??;

    match request.action.as_str() {
        "copy" => {
            et_macos::pasteboard::write_png(&png);
            Ok(json!({ "action": "copy", "ok": true, "bytes": png.len() }))
        }
        "save" => {
            use tauri_plugin_dialog::DialogExt;
            let default_dir = state
                .store
                .lock()
                .ok()
                .map(|store| {
                    store
                        .setting("captureSaveDir")
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                })
                .unwrap_or_default();
            let mut builder = app.dialog().file().set_file_name(timestamp_name("截图"));
            if !default_dir.is_empty() {
                builder = builder.set_directory(default_dir);
            }
            let path = builder
                .add_filter("PNG 图片", &["png"])
                .blocking_save_file()
                .and_then(|file| file.into_path().ok());
            match path {
                Some(path) => {
                    std::fs::write(&path, &png).map_err(|e| format!("保存失败：{e}"))?;
                    Ok(json!({ "action": "save", "ok": true, "path": path.display().to_string() }))
                }
                None => Ok(json!({ "action": "save", "ok": false, "message": "已取消保存" })),
            }
        }
        "pin" => {
            let data_url = format!("data:image/png;base64,{}", B64.encode(&png));
            let padding = pad as f64 / scale;
            let pin_rect = RectDto {
                x: request.rect.x - padding,
                y: request.rect.y - padding,
                w: composed_width as f64 / scale,
                h: composed_height as f64 / scale,
            };
            create_pin_window(&app, &state, &session.display, &pin_rect, &data_url)?;
            Ok(json!({ "action": "pin", "ok": true }))
        }
        other => Err(format!("未知的截图动作：{other}")),
    }
}

fn create_pin_window_native(
    app: &AppHandle,
    state: &State<'_, AppState>,
    display: &DisplayInfo,
    rect: &RectDto,
    data_url: &str,
) -> CmdResult<()> {
    {
        let mut pins = state
            .capture
            .pins
            .lock()
            .map_err(|_| "钉图状态不可用".to_string())?;
        let label = format!("pin-{}", pins.len() + 1);
        pins.insert(
            label,
            PinEntry {
                data_url: data_url.to_string(),
                width: rect.w.max(24.0),
                height: rect.h.max(24.0),
                zoom: 1.0,
            },
        );
    }
    let png = decode_data_url(data_url).ok_or_else(|| "钉图数据损坏".to_string())?;
    if std::env::var_os("ET_PIN_TEST").is_some() {
        let _ = std::fs::write("/tmp/et-pin-min.png", &png);
    }
    let x = display.x + rect.x;
    let y = display.y + rect.y;
    app.run_on_main_thread(move || {
        if let Err(error) = et_macos::pin::show(&png, x, y) {
            tracing::warn!(%error, "原生钉图创建失败");
        }
    })
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn create_pin_window(
    app: &AppHandle,
    state: &State<'_, AppState>,
    display: &DisplayInfo,
    rect: &RectDto,
    data_url: &str,
) -> CmdResult<()> {
    // 原生钉图默认启用；ET_WEBVIEW_PIN=1 可回退到 WebView 版（含右键菜单/复制/保存）
    if std::env::var_os("ET_WEBVIEW_PIN").is_some() {
        return create_pin_window_webview(app, state, display, rect, data_url);
    }
    create_pin_window_native(app, state, display, rect, data_url)
}

fn create_pin_window_webview(
    app: &AppHandle,
    state: &State<'_, AppState>,
    display: &DisplayInfo,
    rect: &RectDto,
    data_url: &str,
) -> CmdResult<()> {
    let (label, index) = {
        let mut pins = state
            .capture
            .pins
            .lock()
            .map_err(|_| "钉图状态不可用".to_string())?;
        let index = pins.len() + 1;
        let label = format!("pin-{index}");
        pins.insert(
            label.clone(),
            PinEntry {
                data_url: data_url.to_string(),
                width: rect.w.max(24.0),
                height: rect.h.max(24.0),
                zoom: 1.0,
            },
        );
        (label, index)
    };
    let _ = index;
    let window = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("pin/index.html".into()))
        .title("钉图")
        .decorations(false)
        .transparent(true)
        .shadow(true)
        .resizable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .visible(false)
        .build()
        .map_err(|e| e.to_string())?;
    let _ = window.set_position(LogicalPosition::new(display.x + rect.x, display.y + rect.y));
    let _ = window.set_size(LogicalSize::new(rect.w.max(24.0), rect.h.max(24.0)));
    let _ = window.set_visible_on_all_workspaces(true);
    Ok(())
}

/// 滚动截图是否启用（实验功能，需 ET_SCROLL_EXPERIMENTAL=1）。
#[tauri::command]
pub fn capture_scroll_enabled() -> bool {
    std::env::var_os("ET_SCROLL_EXPERIMENTAL").is_some()
}

/// 滚动截图：手动滚动 + 事件级增量校准 + 自动拼接（实验功能，需环境变量启用）。
#[allow(dead_code)]
pub async fn capture_scroll(
    app: AppHandle,
    state: State<'_, AppState>,
    rect: RectDto,
    scale_factor: f64,
) -> CmdResult<Value> {
    if std::env::var_os("ET_SCROLL_EXPERIMENTAL").is_none() {
        return Err("滚动截图是实验功能，需设置 ET_SCROLL_EXPERIMENTAL=1 启用".to_string());
    }
    let display = {
        let guard = state
            .capture
            .session
            .lock()
            .map_err(|_| "截图会话不可用".to_string())?;
        guard
            .as_ref()
            .map(|session| session.display)
            .ok_or_else(|| "截图会话不存在".to_string())?
    };
    if rect.w < 24.0 || rect.h < 24.0 {
        return Err("选区太小，无法滚动截图".to_string());
    }
    let scale = if scale_factor > 0.0 {
        scale_factor
    } else {
        display.scale
    };
    let selection = Selection {
        x: rect.x,
        y: rect.y,
        w: rect.w,
        h: rect.h,
    };
    let max_height = (rect.h * scale * 8.0) as usize;

    // 提示用户开始滚动（覆盖层随后隐藏，滚动事件才能到达目标应用）。
    // 使用 Tauri 原生通知插件（UserNotifications），不启动任何外部脚本子进程。
    {
        use tauri_plugin_notification::NotificationExt;
        if let Err(error) = app
            .notification()
            .builder()
            .title("滚动截图进行中")
            .body("请缓慢滚动内容，停止滚动约 1.5 秒后自动完成")
            .show()
        {
            tracing::warn!(%error, "发送滚动截图通知失败");
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(200));

    let monitor = et_macos::scroll_tap::ScrollMonitor::start().ok();
    let result = tauri::async_runtime::spawn_blocking(
        move || -> Result<(et_macos::scroll::Rgba, usize), String> {
            let monitor = monitor;
            let first_frame = et_macos::screen::capture_display(display)?;
            let mut accumulated = et_macos::scroll::crop(&first_frame, selection);
            let mut segments = 1usize;
            let started = std::time::Instant::now();
            let mut last_change = started;
            let mut last_tile: Option<et_macos::scroll::Rgba> = None;
            loop {
                std::thread::sleep(std::time::Duration::from_millis(260));
                if started.elapsed() > std::time::Duration::from_secs(15) {
                    break;
                }
                let frame = et_macos::screen::capture_display(display)?;
                let tile = et_macos::scroll::crop(&frame, selection);
                let diff: f64 = (0..tile.data.len())
                    .step_by(401)
                    .map(|index| {
                        (accumulated.data.get(index).copied().unwrap_or(0) as f64
                            - tile.data[index] as f64)
                            .abs()
                    })
                    .sum::<f64>()
                    / (tile.data.len() / 401).max(1) as f64;
                tracing::info!(
                    diff,
                    acc_h = accumulated.height,
                    elapsed_ms = started.elapsed().as_millis() as u64,
                    "scroll tick"
                );
                // 静态帧（用户暂停或已滚到底）直接跳过，避免自相似内容被误判为位移
                if let Some(previous) = &last_tile {
                    let mut sum = 0f64;
                    let mut count = 0usize;
                    for index in (0..tile.data.len()).step_by(401) {
                        sum += (previous.data[index] as f64 - tile.data[index] as f64).abs();
                        count += 1;
                    }
                    if count > 0 && sum / (count as f64) < 0.8 {
                        last_tile = Some(tile);
                        continue;
                    }
                }
                last_tile = Some(tile.clone());
                let delta = monitor
                    .as_ref()
                    .map(|monitor| monitor.take_delta())
                    .unwrap_or(0);
                let expected = (delta.unsigned_abs() as f64 * scale).round() as usize;
                // 只接受与真实滚动增量匹配的位移；没有增量时不追加，避免重复内容误拼
                let shift = if expected > 8 {
                    et_macos::scroll::find_shift_near(&accumulated, &tile, expected)
                } else {
                    None
                };
                if let Some(shift) = shift {
                    tracing::info!(shift, expected, "scroll shift");
                    if shift >= 8 {
                        et_macos::scroll::append(&mut accumulated, &tile, shift);
                        segments += 1;
                        last_change = std::time::Instant::now();
                        if accumulated.height as usize >= max_height {
                            break;
                        }
                    }
                } else if segments > 1
                    && monitor
                        .as_ref()
                        .map(|monitor| monitor.idle_ms() > 1200)
                        .unwrap_or(true)
                    && last_change.elapsed() > std::time::Duration::from_millis(1500)
                {
                    break;
                }
            }
            if segments <= 1 {
                return Err("没有检测到滚动内容".to_string());
            }
            Ok((accumulated, segments))
        },
    )
    .await
    .map_err(|e| e.to_string())??;

    let (image, segments) = result;
    let png = et_macos::screen::encode_png(&image.data, image.width, image.height)?;
    if std::env::var_os("ET_SCROLL_TEST").is_some() {
        let _ = std::fs::write("/tmp/et-scroll-stitched.png", &png);
    }
    et_macos::pasteboard::write_png(&png);
    let data_url = format!("data:image/png;base64,{}", B64.encode(&png));
    let logical_height = (image.height as f64 / scale).min(display.height * 0.85);
    let pin_rect = RectDto {
        x: rect.x,
        y: rect.y,
        w: rect.w,
        h: logical_height,
    };
    create_pin_window(&app, &state, &display, &pin_rect, &data_url)?;
    if let Some(popup) = app.get_webview_window("popup") {
        let _ = popup.emit(
            "capture:done",
            json!({ "message": format!("滚动截图已拼接 {segments} 段，已复制到剪贴板") }),
        );
    }
    Ok(json!({
        "ok": true,
        "segments": segments,
        "width": image.width,
        "height": image.height
    }))
}

/// 钉图页面加载完成后调用：取回图片并显示窗口。
#[tauri::command]
pub fn pin_ready(window: tauri::WebviewWindow, state: State<'_, AppState>) -> CmdResult<()> {
    let label = window.label().to_string();
    let data_url = state
        .capture
        .pins
        .lock()
        .map_err(|_| "钉图状态不可用".to_string())?
        .get(&label)
        .map(|entry| entry.data_url.clone());
    if let Some(data_url) = data_url {
        let _ = window.emit("pin:image", json!({ "src": data_url }));
    }
    window.show().map_err(|e| e.to_string())?;
    Ok(())
}

/// 钉图拖动：按增量移动窗口。
#[tauri::command]
pub fn pin_move(window: tauri::WebviewWindow, dx: f64, dy: f64) -> CmdResult<()> {
    let position = window.outer_position().map_err(|e| e.to_string())?;
    let scale = window.scale_factor().unwrap_or(1.0);
    window
        .set_position(tauri::PhysicalPosition::new(
            position.x + (dx * scale).round() as i32,
            position.y + (dy * scale).round() as i32,
        ))
        .map_err(|e| e.to_string())
}

fn decode_data_url(url: &str) -> Option<Vec<u8>> {
    let payload = url.strip_prefix("data:image/png;base64,")?;
    B64.decode(payload).ok()
}

/// 缩放钉图：`factor` 为相对当前倍率的增量（>1 放大，<1 缩小），倍率限制 0.2–4。
#[tauri::command]
pub fn pin_resize(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    factor: f64,
) -> CmdResult<f64> {
    let label = window.label().to_string();
    let mut pins = state
        .capture
        .pins
        .lock()
        .map_err(|_| "钉图状态不可用".to_string())?;
    let Some(entry) = pins.get_mut(&label) else {
        return Err("钉图不存在".to_string());
    };
    let zoom = (entry.zoom * factor).clamp(0.2, 4.0);
    entry.zoom = zoom;
    let (width, height) = (entry.width * zoom, entry.height * zoom);
    drop(pins);
    window
        .set_size(LogicalSize::new(width, height))
        .map_err(|e| e.to_string())?;
    Ok(zoom)
}

/// 恢复钉图原始大小。
#[tauri::command]
pub fn pin_reset_size(window: tauri::WebviewWindow, state: State<'_, AppState>) -> CmdResult<()> {
    let label = window.label().to_string();
    let mut pins = state
        .capture
        .pins
        .lock()
        .map_err(|_| "钉图状态不可用".to_string())?;
    let Some(entry) = pins.get_mut(&label) else {
        return Err("钉图不存在".to_string());
    };
    entry.zoom = 1.0;
    let (width, height) = (entry.width, entry.height);
    drop(pins);
    window
        .set_size(LogicalSize::new(width, height))
        .map_err(|e| e.to_string())
}

/// 复制钉图到剪贴板。
#[tauri::command]
pub fn pin_copy(window: tauri::WebviewWindow, state: State<'_, AppState>) -> CmdResult<()> {
    let label = window.label().to_string();
    let data_url = state
        .capture
        .pins
        .lock()
        .map_err(|_| "钉图状态不可用".to_string())?
        .get(&label)
        .map(|entry| entry.data_url.clone())
        .ok_or_else(|| "钉图不存在".to_string())?;
    let png = decode_data_url(&data_url).ok_or_else(|| "钉图数据损坏".to_string())?;
    if et_macos::pasteboard::write_png(&png) {
        Ok(())
    } else {
        Err("写入剪贴板失败".to_string())
    }
}

/// 保存钉图（非阻塞对话框，避免主线程等待）。
#[tauri::command]
pub async fn pin_save(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> CmdResult<Option<String>> {
    use tauri_plugin_dialog::DialogExt;
    let label = window.label().to_string();
    let data_url = state
        .capture
        .pins
        .lock()
        .map_err(|_| "钉图状态不可用".to_string())?
        .get(&label)
        .map(|entry| entry.data_url.clone())
        .ok_or_else(|| "钉图不存在".to_string())?;
    let png = decode_data_url(&data_url).ok_or_else(|| "钉图数据损坏".to_string())?;
    let (tx, rx) = std::sync::mpsc::channel();
    app.dialog()
        .file()
        .set_file_name(timestamp_name("钉图"))
        .add_filter("PNG 图片", &["png"])
        .save_file(move |path| {
            let _ = tx.send(path);
        });
    let picked = tauri::async_runtime::spawn_blocking(move || {
        rx.recv_timeout(std::time::Duration::from_secs(300))
            .ok()
            .flatten()
    })
    .await
    .map_err(|e| e.to_string())?;
    let path = picked.and_then(|file| file.into_path().ok());
    match path {
        Some(path) => {
            std::fs::write(&path, png).map_err(|e| format!("保存失败：{e}"))?;
            Ok(Some(path.display().to_string()))
        }
        None => Ok(None),
    }
}

#[tauri::command]
pub fn pin_close(window: tauri::WebviewWindow, state: State<'_, AppState>) -> CmdResult<()> {
    if let Ok(mut pins) = state.capture.pins.lock() {
        pins.remove(window.label());
    }
    window.close().map_err(|e| e.to_string())
}

/// 关闭全部钉图（托盘菜单与命令共用）。
pub fn close_all_pins(app: &AppHandle, state: &AppState) {
    let labels: Vec<String> = state
        .capture
        .pins
        .lock()
        .map(|mut pins| {
            let labels = pins.keys().cloned().collect();
            pins.clear();
            labels
        })
        .unwrap_or_default();
    for label in labels {
        if let Some(window) = app.get_webview_window(&label) {
            let _ = window.close();
        }
    }
    let _ = app.run_on_main_thread(|| {
        et_macos::pin::close_all();
    });
}

#[tauri::command]
pub fn capture_close_all_pins(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    close_all_pins(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn capture_has_pins(state: State<'_, AppState>) -> CmdResult<bool> {
    Ok(state
        .capture
        .pins
        .lock()
        .map(|pins| !pins.is_empty())
        .unwrap_or(false))
}
