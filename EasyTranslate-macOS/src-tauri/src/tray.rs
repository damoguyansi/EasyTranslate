//! 菜单栏图标与右键菜单。

use crate::windows;
use serde_json::json;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(
        app,
        "open",
        "打开 EasyTranslate",
        true,
        Some("CmdOrCtrl+Shift+T"),
    )?;
    let selection = MenuItem::with_id(
        app,
        "selection",
        "划词翻译",
        true,
        Some("CmdOrCtrl+Shift+Y"),
    )?;
    let capture = MenuItem::with_id(app, "capture", "截图", true, Some("CmdOrCtrl+Shift+Z"))?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let json = MenuItem::with_id(app, "json", "JSON 工作台", true, None::<&str>)?;
    let codec = MenuItem::with_id(app, "codec", "编码工具", true, None::<&str>)?;
    let close_pins = MenuItem::with_id(app, "close-pins", "关闭全部钉图", false, None::<&str>)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let settings = MenuItem::with_id(app, "settings", "设置…", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 EasyTranslate", true, Some("CmdOrCtrl+Q"))?;

    let menu = Menu::with_items(
        app,
        &[
            &open,
            &selection,
            &capture,
            &sep1,
            &json,
            &codec,
            &close_pins,
            &sep2,
            &settings,
            &quit,
        ],
    )?;

    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?;

    TrayIconBuilder::with_id("main")
        .icon_templated(icon)
        .tooltip("EasyTranslate")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => {
                let _ = windows::show_popup(app, "tray", json!({}));
            }
            "selection" => {
                crate::translate_selection(app);
            }
            "capture" => {
                crate::capture::start_in_background(app, "annotate");
            }
            "json" => {
                let _ = windows::open_workspace(app, json!({ "tool": "json" }));
            }
            "codec" => {
                let _ = windows::open_workspace(app, json!({ "tool": "codec" }));
            }
            "close-pins" => {
                if let Some(state) = app.try_state::<crate::state::AppState>() {
                    crate::capture::close_all_pins(app, &state);
                }
            }
            "settings" => {
                let _ = windows::show_popup(app, "tray", json!({ "tab": "settings" }));
            }
            "quit" => {
                if let Some(state) = app.try_state::<crate::state::AppState>() {
                    state.flush();
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                let _ = windows::toggle_popup(app, "tray");
            }
        })
        .build(app)?;

    Ok(())
}
