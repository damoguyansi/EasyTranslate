//! 剪贴板：NSPasteboard 文本读写。

use objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeString};
use objc2_foundation::NSString;

pub fn read_text() -> Option<String> {
    let pasteboard = NSPasteboard::generalPasteboard();
    let value = unsafe { pasteboard.stringForType(NSPasteboardTypeString) }?;
    Some(value.to_string())
}

pub fn write_text(text: &str) -> bool {
    let pasteboard = NSPasteboard::generalPasteboard();
    unsafe {
        pasteboard.clearContents();
        pasteboard.setString_forType(&NSString::from_str(text), NSPasteboardTypeString)
    }
}

/// 把 PNG 写入剪贴板（同时保留文本类型清空语义）。
pub fn write_png(bytes: &[u8]) -> bool {
    let pasteboard = NSPasteboard::generalPasteboard();
    let data = objc2_foundation::NSData::with_bytes(bytes);
    unsafe {
        pasteboard.clearContents();
        pasteboard.setData_forType(Some(&data), NSPasteboardTypePNG)
    }
}

/// 读取剪贴板中的 PNG 数据。
pub fn read_png() -> Option<Vec<u8>> {
    let pasteboard = NSPasteboard::generalPasteboard();
    let data = unsafe { pasteboard.dataForType(NSPasteboardTypePNG) }?;
    Some(data.to_vec())
}
