//! 屏幕窗口枚举：进程内调用 CGWindowListCopyWindowInfo，替代 v3 的 JXA 子进程。
//!
//! 返回顺序为前台 → 后台，供覆盖层做「悬停选中窗口」。

use core_foundation::base::{CFType, TCFType};
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_graphics::display::CGDisplay;
use core_graphics::window::{kCGWindowListExcludeDesktopElements, kCGWindowListOptionOnScreenOnly};

type RawDict = CFDictionary<*const std::ffi::c_void, *const std::ffi::c_void>;

#[derive(Debug, Clone, PartialEq)]
pub struct WindowInfo {
    pub owner: String,
    pub layer: i64,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub pid: i32,
}

const IGNORED_OWNERS: [&str; 5] = [
    "Window Server",
    "Dock",
    "Control Center",
    "SystemUIServer",
    "Notification Center",
];

fn dict_raw(dict: &RawDict, key: &str) -> Option<CFType> {
    let key = CFString::new(key);
    let raw_key = key.as_concrete_TypeRef() as *const std::ffi::c_void;
    let value = dict.find(raw_key)?;
    // SAFETY: CGWindowList 返回的字典在本次调用期间有效
    Some(unsafe { CFType::wrap_under_get_rule(*value) })
}

fn dict_string(dict: &RawDict, key: &str) -> Option<String> {
    dict_raw(dict, key)?
        .downcast::<CFString>()
        .map(|value| value.to_string())
}

fn dict_number(dict: &RawDict, key: &str) -> Option<f64> {
    dict_raw(dict, key)?
        .downcast::<CFNumber>()
        .and_then(|value| value.to_f64())
}

fn dict_bounds(dict: &RawDict) -> Option<(f64, f64, f64, f64)> {
    let bounds = dict_raw(dict, "kCGWindowBounds")?;
    let bounds = bounds.downcast::<RawDict>()?;
    Some((
        dict_number(&bounds, "X")?,
        dict_number(&bounds, "Y")?,
        dict_number(&bounds, "Width")?,
        dict_number(&bounds, "Height")?,
    ))
}

/// 列出屏幕上（layer 0–25、可见、尺寸足够）的窗口；`exclude_pid` 用于排除自身。
pub fn list_on_screen(exclude_pid: i32) -> Vec<WindowInfo> {
    let options = kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements;
    let Some(array) = CGDisplay::window_list_info(options, None) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for index in 0..array.len() {
        let Some(item) = array.get(index) else {
            continue;
        };
        let raw = *item;
        if raw.is_null() {
            continue;
        }
        // SAFETY: 元素是 CGWindowList 返回的 CFDictionary
        let value = unsafe { CFType::wrap_under_get_rule(raw) };
        let Some(dict) = value.downcast::<RawDict>() else {
            continue;
        };

        let owner = dict_string(&dict, "kCGWindowOwnerName").unwrap_or_default();
        if owner.is_empty() {
            continue;
        }
        if IGNORED_OWNERS.contains(&owner.as_str()) || owner.starts_with("EasyTranslate") {
            continue;
        }
        let pid = dict_number(&dict, "kCGWindowOwnerPID").unwrap_or(0.0) as i32;
        if exclude_pid != 0 && pid == exclude_pid {
            continue;
        }
        let layer = dict_number(&dict, "kCGWindowLayer").unwrap_or(0.0) as i64;
        let alpha = dict_number(&dict, "kCGWindowAlpha").unwrap_or(1.0);
        if !(0..=25).contains(&layer) || alpha <= 0.01 {
            continue;
        }
        let Some((x, y, w, h)) = dict_bounds(&dict) else {
            continue;
        };
        if w < 16.0 || h < 16.0 {
            continue;
        }
        out.push(WindowInfo {
            owner,
            layer,
            x,
            y,
            w,
            h,
            pid,
        });
    }
    out
}

/// 激活包含指定全局点（点坐标）的应用，便于把滚动事件发给它。
pub fn activate_app_at(x: f64, y: f64) -> bool {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    for info in list_on_screen(0) {
        if info.pid <= 0 {
            continue;
        }
        if x >= info.x && x <= info.x + info.w && y >= info.y && y <= info.y + info.h {
            if let Some(app) =
                NSRunningApplication::runningApplicationWithProcessIdentifier(info.pid)
            {
                return app.activateWithOptions(NSApplicationActivationOptions::empty());
            }
        }
    }
    false
}

/// 给窗口内容视图设置 macOS 风格圆角（continuous 曲线，视觉上与原生窗口一致）。
pub fn set_rounded_corners(window: *mut std::ffi::c_void, radius: f64) {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::NSWindow;

    if window.is_null() {
        return;
    }
    let ns_window: &NSWindow = unsafe { &*(window as *const NSWindow) };
    let Some(content) = ns_window.contentView() else {
        return;
    };
    unsafe {
        let _: () = msg_send![&content, setWantsLayer: true];
        let layer: *mut AnyObject = msg_send![&content, layer];
        if layer.is_null() {
            return;
        }
        let _: () = msg_send![layer, setCornerRadius: radius];
        let _: () = msg_send![layer, setMasksToBounds: true];
        let curve = objc2_foundation::NSString::from_str("continuous");
        let _: () = msg_send![layer, setCornerCurve: &*curve];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumeration_does_not_panic_and_filters_self() {
        let windows = list_on_screen(std::process::id() as i32);
        for window in &windows {
            assert!(window.w >= 16.0 && window.h >= 16.0);
            assert!((0..=25).contains(&window.layer));
            assert!(!window.owner.is_empty());
            assert!(!window.owner.starts_with("EasyTranslate"));
        }
    }
}
