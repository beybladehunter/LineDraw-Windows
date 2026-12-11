//! 平台層：機密加密保存與阻止睡眠。
//!
//! * Windows：`DpapiBox`（`CryptProtectData`／`CryptUnprotectData`，綁定目前 Windows 使用者）、
//!   `WindowsSleepGuard`（`SetThreadExecutionState`）。**待 Windows 實機驗收**（此機為 macOS，只能型別檢查）。
//! * 其他平台（開發／測試用）：`FileKeyBox`（AES-256-GCM，金鑰放在資料夾內的 0600 檔案，**不等同於 DPAPI 的保護強度**）、
//!   `RecordingSleepGuard`（只記錄狀態，不真的阻止睡眠）。

use std::sync::Arc;

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("加密失敗：{0}")]
    Seal(String),
    #[error("解密失敗：{0}")]
    Open(String),
    #[error("無法讀寫金鑰檔：{0}")]
    KeyFile(String),
}

/// 加密保存機密（id_token）。
pub trait SecretBox: Send + Sync {
    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>, SecretError>;
    fn open(&self, blob: &[u8]) -> Result<Vec<u8>, SecretError>;
    /// 實作名稱，用於診斷（例如 `dpapi`、`file-key(dev)`）
    fn kind(&self) -> &'static str;
}

/// 阻止系統睡眠（排程啟動後）。
pub trait SleepGuard: Send + Sync {
    /// `true`＝要求系統保持喚醒；`false`＝放開。可重複呼叫。
    fn set_prevent_sleep(&self, prevent: bool);
    fn is_preventing(&self) -> bool;
}

#[cfg(windows)]
mod windows_impl;
#[cfg(windows)]
pub use windows_impl::{DpapiBox, WindowsSleepGuard};

#[cfg(not(windows))]
mod dev_impl;
#[cfg(not(windows))]
pub use dev_impl::FileKeyBox;

mod recording;
pub use recording::RecordingSleepGuard;

/// 目前平台的預設加密器。`dir` 只在非 Windows 用來放開發用金鑰檔。
pub fn default_secret_box(dir: &std::path::Path) -> Result<Arc<dyn SecretBox>, SecretError> {
    #[cfg(windows)]
    {
        let _ = dir;
        Ok(Arc::new(DpapiBox))
    }
    #[cfg(not(windows))]
    {
        Ok(Arc::new(FileKeyBox::open_or_create(dir)?))
    }
}

/// 目前平台的預設睡眠阻止器。
pub fn default_sleep_guard() -> Arc<dyn SleepGuard> {
    #[cfg(windows)]
    {
        Arc::new(WindowsSleepGuard::default())
    }
    #[cfg(not(windows))]
    {
        Arc::new(RecordingSleepGuard::default())
    }
}
