//! 可注入時鐘與伺服器時間校正（規格 §4、§6）。
//!
//! * `Clock`：本機「牆上時間」來源。正式用 `SystemClock`；測試用 `VirtualClock`（跟著 tokio 暫停時間走）。
//! * `ClockSync`：用 LINE API 回應的 `Date` 標頭估算 `clockOffsetMs = 伺服器 − 本機`，
//!   提供校正後的 `now_ms()` 與「等到某個校正後時刻」的精準睡眠。

use chrono::DateTime;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub trait Clock: Send + Sync {
    /// 本機牆上時間（Unix epoch 毫秒），未校正。
    fn now_ms(&self) -> i64;
    /// 虛擬時鐘（測試）：不可用忙等，否則暫停中的 tokio 時間不會前進。
    fn is_virtual(&self) -> bool {
        false
    }
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
    }
}

/// 測試用：以 `tokio::time` 的（可暫停）時間推進，起點為指定的牆上時間。
/// 搭配 `#[tokio::test(start_paused = true)]`：睡眠自動快轉，時間完全確定。
pub struct VirtualClock {
    base_wall_ms: i64,
    base: tokio::time::Instant,
    skew_ms: AtomicI64,
}

impl VirtualClock {
    pub fn new(base_wall_ms: i64) -> Arc<Self> {
        Arc::new(Self { base_wall_ms, base: tokio::time::Instant::now(), skew_ms: AtomicI64::new(0) })
    }
    /// 讓「本機時鐘」與真實時間差一個固定值（模擬本機時鐘不準）
    pub fn set_skew_ms(&self, skew: i64) {
        self.skew_ms.store(skew, Ordering::SeqCst);
    }
}

impl Clock for VirtualClock {
    fn now_ms(&self) -> i64 {
        self.base_wall_ms + self.base.elapsed().as_millis() as i64 + self.skew_ms.load(Ordering::SeqCst)
    }
    fn is_virtual(&self) -> bool {
        true
    }
}

/// 時鐘差超過這個值要在 UI 顯示警示（規格 §4）
pub const CLOCK_SKEW_WARN_MS: i64 = 2000;
const MAX_SAMPLES: usize = 5;

pub struct ClockSync {
    clock: Arc<dyn Clock>,
    offset_ms: AtomicI64,
    samples: Mutex<VecDeque<i64>>,
}

/// `observe` 的結果：偏差狀態是否改變
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkewUpdate {
    pub offset_ms: i64,
    pub warn_before: bool,
    pub warn_after: bool,
}

impl ClockSync {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self { clock, offset_ms: AtomicI64::new(0), samples: Mutex::new(VecDeque::new()) }
    }

    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    /// 本機牆上時間（未校正）
    pub fn raw_now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    pub fn offset_ms(&self) -> i64 {
        self.offset_ms.load(Ordering::SeqCst)
    }

    pub fn skew_warning(&self) -> bool {
        self.offset_ms().abs() > CLOCK_SKEW_WARN_MS
    }

    /// 校正後的現在時間 = 本機時間 + 時鐘差
    pub fn now_ms(&self) -> i64 {
        self.raw_now_ms() + self.offset_ms()
    }

    /// 解析 HTTP `Date` 標頭（RFC 7231）為 epoch 毫秒
    pub fn parse_http_date(value: &str) -> Option<i64> {
        DateTime::parse_from_rfc2822(value.trim()).ok().map(|d| d.timestamp_millis())
    }

    /// 以一次 HTTP 往返估算時鐘差。`Date` 只有秒精度，所以取「伺服器時間 + 500ms」對「請求中點」；
    /// 保留最近 5 個樣本取中位數，避免單次抖動。
    pub fn observe(&self, date_header: &str, sent_raw_ms: i64, received_raw_ms: i64) -> Option<SkewUpdate> {
        let server_ms = Self::parse_http_date(date_header)?;
        let mid = sent_raw_ms + (received_raw_ms - sent_raw_ms) / 2;
        let sample = server_ms + 500 - mid;
        let warn_before = self.skew_warning();
        let mut s = self.samples.lock().unwrap();
        s.push_back(sample);
        while s.len() > MAX_SAMPLES {
            s.pop_front();
        }
        let mut sorted: Vec<i64> = s.iter().copied().collect();
        sorted.sort_unstable();
        let median = sorted[sorted.len() / 2];
        self.offset_ms.store(median, Ordering::SeqCst);
        Some(SkewUpdate { offset_ms: median, warn_before, warn_after: median.abs() > CLOCK_SKEW_WARN_MS })
    }

    /// 測試／重設用
    pub fn set_offset_ms(&self, v: i64) {
        self.offset_ms.store(v, Ordering::SeqCst);
        let mut s = self.samples.lock().unwrap();
        s.clear();
        s.push_back(v);
    }

    /// 睡到「校正後時間」`target_ms`。回傳 `false` 表示被取消。
    /// 先以不超過 1 秒的區段睡（每段都重新讀時鐘，系統休眠／時鐘跳動也能自我修正），
    /// 最後 20ms 內忙等（Windows 計時器解析度約 1~15ms），讓第一次 POST 準點送出。
    pub async fn sleep_until(&self, target_ms: i64, cancel: &CancellationToken) -> bool {
        loop {
            if cancel.is_cancelled() {
                return false;
            }
            let rem = target_ms - self.now_ms();
            if rem <= 0 {
                return true;
            }
            if rem > 25 || self.clock.is_virtual() {
                let step = if rem > 1000 { 1000 } else if rem > 25 { rem - 20 } else { rem };
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(step.max(1) as u64)) => {}
                    _ = cancel.cancelled() => return false,
                }
            } else {
                tokio::task::yield_now().await;
            }
        }
    }
}
