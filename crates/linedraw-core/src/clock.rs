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
const MAX_SAMPLES: usize = 20;

pub struct ClockSync {
    clock: Arc<dyn Clock>,
    offset_ms: AtomicI64,
    samples: Mutex<VecDeque<(i64, i64)>>,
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

    /// 以一次 HTTP 往返更新時鐘差估計。
    ///
    /// `Date` 只有秒精度：伺服器在請求處理的那一刻（介於送出與收到之間）的真實時間落在 `[D, D+1000)`，
    /// 所以「伺服器 − 本機」的偏差落在 `[D − 收到時間, D + 1000 − 送出時間)`。保留最近 20 個樣本取交集（不同的秒內相位會把範圍縮小）。
    /// 範圍包含 0 → 視為本機時鐘與伺服器一致（偏差 0；絕大多數電腦有校時）；否則取範圍中點。
    /// 交集為空（時鐘在漂移或樣本不一致）→ 只保留最新的樣本。
    pub fn observe(&self, date_header: &str, sent_raw_ms: i64, received_raw_ms: i64) -> Option<SkewUpdate> {
        let server_ms = Self::parse_http_date(date_header)?;
        let lo = server_ms - received_raw_ms;
        let hi = server_ms + 1000 - sent_raw_ms;
        let warn_before = self.skew_warning();
        let mut s = self.samples.lock().unwrap();
        s.push_back((lo, hi));
        while s.len() > MAX_SAMPLES {
            s.pop_front();
        }
        let (mut l, mut h) = (i64::MIN, i64::MAX);
        for (a, b) in s.iter() {
            l = l.max(*a);
            h = h.min(*b);
        }
        if l >= h {
            let last = *s.back().unwrap();
            s.clear();
            s.push_back(last);
            l = last.0;
            h = last.1;
        }
        let est = if l <= 0 && 0 < h { 0 } else { l + (h - l) / 2 };
        self.offset_ms.store(est, Ordering::SeqCst);
        Some(SkewUpdate { offset_ms: est, warn_before, warn_after: est.abs() > CLOCK_SKEW_WARN_MS })
    }

    /// 測試／重設用
    pub fn set_offset_ms(&self, v: i64) {
        self.offset_ms.store(v, Ordering::SeqCst);
        self.samples.lock().unwrap().clear();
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
