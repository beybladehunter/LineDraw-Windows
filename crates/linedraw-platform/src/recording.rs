use crate::SleepGuard;
use std::sync::atomic::{AtomicBool, Ordering};

/// 非 Windows 的替代：只記錄「是否被要求阻止睡眠」，供測試與 UI 狀態使用。
#[derive(Default)]
pub struct RecordingSleepGuard {
    on: AtomicBool,
}

impl SleepGuard for RecordingSleepGuard {
    fn set_prevent_sleep(&self, prevent: bool) {
        self.on.store(prevent, Ordering::SeqCst);
    }
    fn is_preventing(&self) -> bool {
        self.on.load(Ordering::SeqCst)
    }
}
