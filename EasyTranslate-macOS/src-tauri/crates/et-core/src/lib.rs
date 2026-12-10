//! EasyTranslate 纯 Rust 业务核心。
//!
//! 这里只放与平台无关的逻辑，便于在任意机器上直接 `cargo test`：
//! 语言检测、编解码、JSON、密码、TOTP、词典解析、翻译请求构造、截图几何。

pub mod codec;
pub mod dictionary;
pub mod error;
pub mod geometry;
pub mod json;
pub mod language;
pub mod password;
pub mod totp;
pub mod translator;

pub use error::{CoreError, CoreResult};
