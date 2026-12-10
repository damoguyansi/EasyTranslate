//! 划词读取：通过 Accessibility 直接读取当前聚焦控件的选中文本。

use core_foundation::base::{CFType, TCFType};
use core_foundation::string::CFString;
use std::ffi::c_void;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

type AXUIElementRef = *mut c_void;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: *const c_void,
        value: *mut AXUIElementRef,
    ) -> i32;
}

fn copy_attribute(element: AXUIElementRef, attribute: &str) -> Option<CFType> {
    let attribute = CFString::new(attribute);
    let mut value: AXUIElementRef = std::ptr::null_mut();
    let status = unsafe {
        AXUIElementCopyAttributeValue(
            element,
            attribute.as_concrete_TypeRef() as *const c_void,
            &mut value,
        )
    };
    if status != 0 || value.is_null() {
        return None;
    }
    // SAFETY: CopyAttributeValue 返回 +1 引用，交给 CFType 管理
    Some(unsafe { CFType::wrap_under_create_rule(value as *const c_void) })
}

/// 读取系统当前聚焦元素的选中文本；无辅助功能权限或没有选中内容时返回 `None`。
pub fn read_selected_text() -> Option<String> {
    if !crate::permissions::accessibility_trusted() {
        return None;
    }
    // SAFETY: AXUIElementCreateSystemWide 返回 +1 引用
    let system = unsafe { AXUIElementCreateSystemWide() };
    if system.is_null() {
        return None;
    }
    // 交给 CFType 管理引用，避免泄漏
    let _guard = unsafe { CFType::wrap_under_create_rule(system as *const c_void) };

    let focused = copy_attribute(system, "AXFocusedUIElement")?;
    let text = copy_attribute(focused.as_CFTypeRef() as AXUIElementRef, "AXSelectedText")?;
    let text = text.downcast::<CFString>()?.to_string();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// 读取划词：优先 AX；失败时回退到「模拟 ⌘C + 剪贴板恢复」。
pub fn read_selection() -> Option<String> {
    if let Some(text) = read_selected_text() {
        return Some(text);
    }
    if !crate::permissions::accessibility_trusted() {
        return None;
    }
    copy_via_clipboard()
}

fn unique_marker() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("__easytranslate_{nanos}__")
}

fn send_command_c() {
    use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation};
    use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

    let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
        return;
    };
    if let Ok(down) = CGEvent::new_keyboard_event(source, 8, true) {
        down.set_flags(CGEventFlags::CGEventFlagCommand);
        down.post(CGEventTapLocation::HID);
    }
    if let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) {
        if let Ok(up) = CGEvent::new_keyboard_event(source, 8, false) {
            up.set_flags(CGEventFlags::CGEventFlagCommand);
            up.post(CGEventTapLocation::HID);
        }
    }
}

fn copy_via_clipboard() -> Option<String> {
    let previous_text = crate::pasteboard::read_text();
    let previous_png = crate::pasteboard::read_png();
    let marker = unique_marker();
    if !crate::pasteboard::write_text(&marker) {
        return None;
    }

    send_command_c();

    let deadline = Instant::now() + Duration::from_millis(320);
    let mut copied: Option<String> = None;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
        match crate::pasteboard::read_text() {
            Some(current) if current != marker => {
                copied = Some(current);
                break;
            }
            _ => {}
        }
    }

    // 恢复原剪贴板（优先图片，其次文本）；私有格式无法完整还原，见文档说明
    match (&previous_png, &previous_text) {
        (Some(png), _) => {
            crate::pasteboard::write_png(png);
        }
        (None, Some(text)) => {
            crate::pasteboard::write_text(text);
        }
        _ => {
            crate::pasteboard::write_text("");
        }
    }

    copied
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}
