//! macOS 原生能力层（按阶段接入）。
//!
//! - `pasteboard`：NSPasteboard 文本读写
//! - `speech`：NSSpeechSynthesizer 朗读
//! - `permissions`：屏幕录制 / 辅助功能状态
//! - `screen` / `windows` / `panel` / `pin`：Phase 3 接入

pub mod annotate;
pub mod icloud;
pub mod ocr;
pub mod overlay;
pub mod pasteboard;
pub mod permissions;
pub mod pin;
pub mod qr;
pub mod screen;
pub mod scroll;
pub mod scroll_tap;
pub mod selection;
pub mod speech;
pub mod windows;

/// 当前平台标识，供启动日志与调试使用。
pub fn platform_name() -> &'static str {
    "macos"
}
