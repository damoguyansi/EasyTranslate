//! 统一错误类型：`code` 给程序分支，`message` 直接展示给用户（中文，与 v3 文案一致）。

use serde::Serialize;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CoreError {
    pub code: &'static str,
    pub message: String,
}

impl CoreError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    /// 通用错误，code 为 `error`。
    pub fn msg(message: impl Into<String>) -> Self {
        Self::new("error", message)
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid", message)
    }

    pub fn too_long(message: impl Into<String>) -> Self {
        Self::new("too_long", message)
    }

    pub fn network(message: impl Into<String>) -> Self {
        Self::new("network", message)
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self::new("timeout", message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new("not_found", message)
    }

    pub fn denied(message: impl Into<String>) -> Self {
        Self::new("denied", message)
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CoreError {}

impl From<serde_json::Error> for CoreError {
    fn from(e: serde_json::Error) -> Self {
        CoreError::msg(e.to_string())
    }
}

impl From<std::string::FromUtf8Error> for CoreError {
    fn from(_: std::string::FromUtf8Error) -> Self {
        CoreError::invalid("解码结果不是 UTF-8 文本")
    }
}

pub type CoreResult<T> = Result<T, CoreError>;
