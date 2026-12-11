//! Tauri 应用装配：单实例、全局快捷键、开机启动、托盘、窗口行为与命令注册。

mod auth;
mod auth_commands;
mod capture;
mod commands;
mod drag;
mod legacy_crypto;
mod net;
pub mod selftest;
mod shortcuts;
mod state;
mod store;
mod tools;
mod translate;
mod tray;
mod windows;

pub use state::AppState;
pub use store::Store;

use serde_json::json;
use std::sync::OnceLock;
use std::time::Instant;
use tauri::Manager;

static STARTED_AT: OnceLock<Instant> = OnceLock::new();

/// 进程启动时刻；未初始化时以首次调用为准。
pub fn started_at() -> Instant {
    *STARTED_AT.get_or_init(Instant::now)
}

/// 划词翻译：优先用 Accessibility 直接读取选中文本。
pub(crate) fn translate_selection(app: &tauri::AppHandle) {
    if !et_macos::permissions::accessibility_trusted() {
        et_macos::permissions::request_accessibility();
        let _ = windows::show_popup(
            app,
            "cursor",
            json!({ "tab": "translate", "notice": "accessibility" }),
        );
        return;
    }
    match et_macos::selection::read_selection() {
        Some(text) => {
            let _ = windows::show_popup(app, "cursor", json!({ "tab": "translate", "text": text }));
        }
        None => {
            let _ = windows::show_popup(
                app,
                "cursor",
                json!({ "tab": "translate", "notice": "empty-selection" }),
            );
        }
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn run() {
    let _ = STARTED_AT.set(Instant::now());
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        platform = et_macos::platform_name(),
        "EasyTranslate 启动"
    );

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            let _ = windows::show_popup(app, "cursor", json!({}));
        }))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() != tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        return;
                    }
                    let action = app.try_state::<AppState>().and_then(|state| {
                        state
                            .shortcut_actions
                            .lock()
                            .ok()
                            .and_then(|map| map.get(shortcut).cloned())
                    });
                    match action.as_deref() {
                        Some("toggle") => {
                            let _ = windows::toggle_popup(app, "cursor");
                        }
                        Some("selection") => {
                            translate_selection(app);
                        }
                        Some("capture") => {
                            capture::start_in_background(app, "annotate");
                        }
                        _ => {}
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .setup(|app| {
            let boot = started_at();
            let data_dir = app.path().app_data_dir()?;
            app.manage(AppState::new(data_dir));
            tracing::info!(target: "perf", phase = "state", ms = boot.elapsed().as_millis() as u64, "startup phase");

            #[cfg(target_os = "macos")]
            app.handle()
                .set_activation_policy(tauri::ActivationPolicy::Accessory)?;

            let settings = app.state::<AppState>().settings();
            windows::apply_theme(
                app.handle(),
                settings
                    .get("theme")
                    .and_then(|v| v.as_str())
                    .unwrap_or("system"),
            );

            tray::build(app.handle())?;
            tracing::info!(target: "perf", phase = "tray", ms = boot.elapsed().as_millis() as u64, "startup phase");

            let shortcut_map = settings
                .get("shortcuts")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let failed = shortcuts::apply(app.handle(), &shortcut_map);
            if !failed.is_empty() {
                tracing::warn!(?failed, "部分全局快捷键注册失败");
            }

            tracing::info!(target: "perf", phase = "shortcuts", ms = boot.elapsed().as_millis() as u64, "startup phase");
            // 托盘/快捷键先就绪，再同步预热弹窗（生产包内资产已嵌入，预热即生效）
            tracing::info!(
                target: "perf",
                startup_ms = started_at().elapsed().as_millis() as u64,
                "startup ready"
            );
            if std::env::var_os("ET_NO_PREWARM").is_none() {
                match windows::ensure_popup(app.handle()) {
                    Ok(_) => tracing::info!(
                        target: "perf",
                        popup_ready_ms = started_at().elapsed().as_millis() as u64,
                        "popup prewarmed"
                    ),
                    Err(error) => tracing::warn!(%error, "预热弹窗失败"),
                }
            }

            // 开发自检：ET_WORKSPACE=1 启动后打开工作台（可配合 ET_PANEL / ET_QUERY）
            if let Ok(panel) = std::env::var("ET_WORKSPACE") {
                let panel_kind = if panel.is_empty() || panel == "1" {
                    None
                } else {
                    Some(panel)
                };
                let query = std::env::var("ET_QUERY").ok();
                let text = std::env::var("ET_WORKSPACE_TEXT")
                    .unwrap_or_else(|_| et_core::json::SAMPLE_JSON.to_string());
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(1300));
                    let mut payload = json!({ "tool": "json", "text": text });
                    if let Some(panel) = panel_kind {
                        payload["panel"] = json!(panel);
                    }
                    if let Some(query) = query {
                        payload["query"] = json!(query);
                    }
                    let _ = windows::open_workspace(&handle, payload);
                });
            }

            // 开发自检：ET_NATIVE_OVERLAY=1 打开原生 AppKit 覆盖层（选区 + 复制）
            if std::env::var_os("ET_NATIVE_OVERLAY").is_some() {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(800));
                    let Some(display) = et_macos::screen::active_displays().into_iter().next() else {
                        return;
                    };
                    let Ok(frame) = et_macos::screen::capture_display(display) else { return };
                    let Ok(png) = et_macos::screen::encode_png(&frame.rgba, frame.width, frame.height) else { return };
                    let size = (display.width, display.height);
                    let scale = display.scale;
                    let frame = std::sync::Arc::new(frame);
                    let test_mode = std::env::var_os("ET_NATIVE_OVERLAY_TEST").is_some();
                    let preset = if test_mode {
                        Some((200.0, (size.1 - 600.0).max(0.0), 600.0, 400.0))
                    } else {
                        None
                    };
                    let preset_shapes = if test_mode { vec![
                        et_macos::overlay::NativeShape::Rect {
                            x: 260.0,
                            y: 560.0,
                            w: 220.0,
                            h: 130.0,
                        },
                        et_macos::overlay::NativeShape::Arrow {
                            x1: 520.0,
                            y1: 600.0,
                            x2: 700.0,
                            y2: 700.0,
                        },
                        et_macos::overlay::NativeShape::Mosaic {
                            pts: (0..8)
                                .map(|index| (600.0 + index as f64 * 14.0, 560.0))
                                .collect(),
                            size: 18.0,
                        },
                    ]
                    } else {
                        Vec::new()
                    };
                    let copy_frame = frame.clone();
                    let _ = handle.run_on_main_thread(move || {
                        let on_copy = Box::new(
                            move |x: f64, y: f64, w: f64, h: f64, native_shapes: Vec<et_macos::overlay::NativeShape>| {
                                let selection = et_macos::annotate::Selection { x, y, w, h };
                                let shapes: Vec<et_macos::annotate::Shape> = native_shapes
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
                                        et_macos::overlay::NativeShape::Pen { pts } => {
                                            et_macos::annotate::Shape::Pen {
                                                pts: pts
                                                    .into_iter()
                                                    .map(|(x, y)| et_macos::annotate::Point { x, y })
                                                    .collect(),
                                                color: "#0a84ff".to_string(),
                                                size: 3.0,
                                            }
                                        }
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
                                    })
                                    .collect();
                                if let Ok(composed) = et_macos::annotate::compose(
                                    &copy_frame,
                                    selection,
                                    scale,
                                    &shapes,
                                ) {
                                    if let Ok(png) = et_macos::screen::encode_png(
                                        &composed.rgba,
                                        composed.width,
                                        composed.height,
                                    ) {
                                        et_macos::pasteboard::write_png(&png);
                                        eprintln!(
                                            "[native-overlay] copied {}x{} selection with {} shapes",
                                            w,
                                            h,
                                            shapes.len()
                                        );
                                    }
                                }
                                et_macos::overlay::close_all();
                            },
                        );
                        let on_cancel = Box::new(|| {
                            et_macos::overlay::close_all();
                        });
                        let config = et_macos::overlay::OverlayConfig {
                            png: &png,
                            screen_x: 0.0,
                            screen_y: 0.0,
                            width: size.0,
                            height: size.1,
                            preset,
                            preset_shapes,
                            initial_mouse: if test_mode { Some((600.0, 700.0)) } else { None },
                        };
                        if let Err(error) = et_macos::overlay::show(config, on_copy, on_cancel) {
                            eprintln!("[native-overlay] failed: {error}");
                        }
                    });
                });
            }

            // 开发自检：ET_PIN_TEST=1 截图后直接钉图（原生窗口）
            if std::env::var_os("ET_PIN_TEST").is_some() {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    tauri::async_runtime::block_on(capture::start(&handle, "annotate")).ok();
                    std::thread::sleep(std::time::Duration::from_millis(1200));
                    let state = handle.state::<AppState>();
                    let request = capture::FinishRequest {
                        action: "pin".to_string(),
                        rect: capture::RectDto {
                            x: 380.0,
                            y: 200.0,
                            w: 520.0,
                            h: 360.0,
                        },
                        shapes: Vec::new(),
                        scale_factor: 1.0,
                        shadow: true,
                    };
                    match tauri::async_runtime::block_on(capture::capture_finish(
                        handle.clone(),
                        state,
                        request,
                    )) {
                        Ok(value) => eprintln!("[pin-test] ok {value}"),
                        Err(error) => eprintln!("[pin-test] failed {error}"),
                    }
                });
            }

            // 开发自检：ET_CAPTURE=1 启动后直接进入截图
            if std::env::var_os("ET_CAPTURE").is_some() {
                eprintln!("[dev] ET_CAPTURE 已触发");
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(1200));
                    capture::start_in_background(&handle, "annotate");
                });
            }

            // 开发自检：ET_SHOW_POPUP=1 启动后自动弹出，便于验证窗口/拖动/标签
            if let Ok(value) = std::env::var("ET_SHOW_POPUP") {
                let tab = if value.is_empty() || value == "1" {
                    None
                } else {
                    Some(value)
                };
                let text = std::env::var("ET_SHOW_TEXT").ok();
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(900));
                    let mut payload = json!({});
                    if let Some(tab) = tab {
                        payload["tab"] = json!(tab);
                    }
                    if let Some(text) = text {
                        payload["text"] = json!(text);
                    }
                    let _ = windows::show_popup(&handle, "cursor", payload);
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_info,
            commands::settings_get,
            commands::settings_set,
            commands::popup_show,
            commands::popup_hide,
            commands::popup_toggle,
            commands::popup_set_pinned,
            commands::popup_reset_position,
            commands::popup_drag_start,
            commands::popup_drag_move,
            commands::popup_drag_end,
            commands::workspace_open,
            commands::workspace_meta,
            commands::workspace_toggle_pin,
            commands::draft_get,
            commands::draft_set,
            commands::shortcuts_validate,
            commands::shortcuts_apply,
            commands::shortcuts_suspend,
            commands::shortcuts_resume,
            commands::migration_status,
            commands::migration_ack,
            commands::app_permissions,
            commands::app_open_permission,
            commands::app_open_url,
            commands::app_quit,
            commands::app_log,
            commands::app_uptime_ms,
            translate::translate_run,
            translate::dict_lookup,
            translate::history_list,
            translate::history_add,
            translate::history_remove,
            translate::history_clear,
            translate::speech_speak,
            translate::speech_stop,
            translate::clipboard_write_text,
            translate::clipboard_read,
            tools::json_validate,
            tools::json_format,
            tools::json_minify,
            tools::json_escape,
            tools::json_unescape,
            tools::json_stats,
            tools::codec_convert,
            tools::time_parse,
            tools::hash_text,
            tools::password_generate,
            tools::json_parse,
            tools::json_query,
            tools::json_schema_validate,
            tools::json_schema_infer,
            tools::json_diff,
            tools::json_convert,
            tools::json_repair,
            tools::json_table,
            tools::json_flatten,
            tools::json_unflatten,
            auth_commands::auth_list,
            auth_commands::auth_tick,
            auth_commands::auth_add_manual,
            auth_commands::auth_add_payload,
            auth_commands::auth_update,
            auth_commands::auth_remove,
            auth_commands::auth_reorder,
            auth_commands::auth_paste,
            auth_commands::auth_migration_status,
            capture::capture_start,
            capture::capture_meta,
            capture::capture_log,
            capture::capture_preview,
            capture::capture_loupe,
            capture::capture_overlay_ready,
            capture::capture_cancel,
            capture::capture_finish,
            capture::capture_scroll_enabled,
            capture::capture_close_all_pins,
            capture::capture_has_pins,
            capture::pin_ready,
            capture::pin_move,
            capture::pin_close,
            capture::pin_resize,
            capture::pin_reset_size,
            capture::pin_copy,
            capture::pin_save,
        ])
        .build(tauri::generate_context!())
        .expect("EasyTranslate 初始化失败")
        .run(|app, event| {
            if matches!(
                event,
                tauri::RunEvent::Exit | tauri::RunEvent::ExitRequested { .. }
            ) {
                if let Some(state) = app.try_state::<AppState>() {
                    state.flush();
                }
            }
        });
}
