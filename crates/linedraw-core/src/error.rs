//! 核心的統一錯誤型別。IPC 錯誤格式為 `{ "error": { "code", "message" } }`。

use serde::Serialize;
use std::fmt;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CoreError {
    pub code: String,
    pub message: String,
}

impl CoreError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into() }
    }
    /// 契約格式：`{"error":{"code","message"}}`
    pub fn to_ipc_json(&self) -> serde_json::Value {
        serde_json::json!({ "error": { "code": self.code, "message": self.message } })
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.code, self.message)
    }
}

impl std::error::Error for CoreError {}

pub type CoreResult<T> = Result<T, CoreError>;

/// 取字串前 `n` 個字元（避免在多位元組字元中間切開）。
pub fn head_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
