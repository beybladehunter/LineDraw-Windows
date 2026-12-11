use crate::core::{LoginLauncher, LoginWindowRequest};
use crate::model::*;
use std::sync::Mutex;
use std::time::Duration;
use tokio::sync::Notify;

/// 收集 core 事件，並可等待條件成立
#[derive(Default)]
pub struct CollectingSink {
    events: Mutex<Vec<CoreEvent>>,
    notify: Notify,
}

impl EventSink for CollectingSink {
    fn emit(&self, event: CoreEvent) {
        self.events.lock().unwrap().push(event);
        self.notify.notify_waiters();
    }
}

impl CollectingSink {
    pub fn events(&self) -> Vec<CoreEvent> {
        self.events.lock().unwrap().clone()
    }
    pub fn logs(&self) -> Vec<LogEntry> {
        self.events().into_iter().filter_map(|e| if let CoreEvent::Log(l) = e { Some(l) } else { None }).collect()
    }
    pub fn log_events(&self) -> Vec<String> {
        self.logs().into_iter().map(|l| l.event).collect()
    }
    pub fn notices(&self) -> Vec<Notice> {
        self.events().into_iter().filter_map(|e| if let CoreEvent::Notice(n) = e { Some(n) } else { None }).collect()
    }
    pub fn login_events(&self) -> Vec<LoginEvent> {
        self.events().into_iter().filter_map(|e| if let CoreEvent::LoginEvent(n) = e { Some(n) } else { None }).collect()
    }
    pub fn count_events(&self, name: &str) -> usize {
        self.events().iter().filter(|e| e.name() == name).count()
    }
    /// 等到 `pred` 為真（每次有新事件或每 50ms 重新檢查）。逾時回 false。
    pub async fn wait_until(&self, timeout: Duration, mut pred: impl FnMut(&CollectingSink) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if pred(self) {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::select! {
                _ = self.notify.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
        }
    }
}

#[derive(Default)]
pub struct RecordingNotifier {
    pub toasts: Mutex<Vec<String>>,
}

impl Notifier for RecordingNotifier {
    fn notify(&self, _title: &str, body: &str) {
        self.toasts.lock().unwrap().push(body.to_string());
    }
}

impl RecordingNotifier {
    pub fn all(&self) -> Vec<String> {
        self.toasts.lock().unwrap().clone()
    }
}

/// 假的登入視窗：只記錄請求。測試用 `FakeLine::callback_url` 模擬使用者完成登入後被導回的網址。
#[derive(Default)]
pub struct FakeLauncher {
    pub opened: Mutex<Vec<LoginWindowRequest>>,
    pub closed: Mutex<Vec<String>>,
    pub fail_open: Mutex<Option<String>>,
}

impl LoginLauncher for FakeLauncher {
    fn open(&self, req: LoginWindowRequest) -> Result<(), String> {
        if let Some(e) = self.fail_open.lock().unwrap().clone() {
            return Err(e);
        }
        self.opened.lock().unwrap().push(req);
        Ok(())
    }
    fn close(&self, login_id: &str) {
        self.closed.lock().unwrap().push(login_id.to_string());
    }
}

impl FakeLauncher {
    pub fn last(&self) -> Option<LoginWindowRequest> {
        self.opened.lock().unwrap().last().cloned()
    }
}
