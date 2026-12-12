//! 排程器與抽選重試引擎（規格 §4 B1–B9、§5、§6）。
//!
//! 每個任務（帳號 × 活動）是一個 tokio 任務：
//!   等待 →（T−90s）預檢 → 準點開火（T 時刻第一次 POST）→ 嘗試迴圈（503／逾時重試）→ 結束
//! 授權失效時在任何階段轉 `paused_login`／`skipped_needs_login`／`waiting_login`，重新登入後自動接續。
//! 所有狀態變化都持久化（`jobs.json`），App 重啟後由 `restore_jobs` 恢復。

use crate::core::*;
use crate::coupon::Failure;
use crate::error::{CoreError, CoreResult};
use crate::logbuf::LogBuilder;
use crate::model::*;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// 迴圈各階段的去向
enum Flow {
    /// 繼續下一階段
    Go,
    /// 任務已結束（done／gave_up／skipped／cancelled）
    Done,
    /// 授權失效，轉 paused_login 等待重新登入
    Pause,
}

enum WaitEnd {
    Elapsed,
    Cancelled,
    AuthLost,
    Ended,
}

/// 一次重試等待中，檢查授權與活動期間的最大間隔（規格 §4 B4：每 10 秒）
const CHECK_STEP_MS: i64 = 10_000;
/// 預檢時授權至少要撐過開火時刻這麼久
const FIRE_MARGIN_MS: i64 = 2_000;
/// App 重啟時，預定時間已過、活動結束時間不明：晚於這個時間就不補開火
const LATE_RESUME_MS: i64 = 5 * 60_000;

impl Inner {
    // ── 任務記錄操作 ───────────────────────────────────────────────────────────

    pub(crate) fn job(&self, id: &str) -> Option<JobRecord> {
        self.state.lock().unwrap().jobs.iter().find(|j| j.rec.job.id == id).map(|j| j.rec.clone())
    }

    fn update_job<R>(&self, id: &str, f: impl FnOnce(&mut JobRecord) -> R) -> Option<R> {
        let r = {
            let mut st = self.state.lock().unwrap();
            let e = st.jobs.iter_mut().find(|j| j.rec.job.id == id)?;
            let r = f(&mut e.rec);
            self.save_jobs(&st);
            r
        };
        self.emit_jobs();
        Some(r)
    }

    fn is_terminal(&self, id: &str) -> bool {
        self.job(id).map(|r| r.job.state.is_terminal()).unwrap_or(true)
    }

    /// 帶上帳號名稱與活動名稱的 log
    fn lb(&self, b: LogBuilder, r: &JobRecord) -> LogBuilder {
        b.account(self.account_name(&r.job.account_id)).campaign(r.campaign_title.clone())
    }

    fn retry_interval(&self) -> Duration {
        if let Some(d) = self.cfg.retry_interval_override {
            return d;
        }
        Duration::from_secs(self.state.lock().unwrap().settings.retry_interval_sec as u64)
    }

    fn settings(&self) -> Settings {
        self.state.lock().unwrap().settings.clone()
    }

    // ── 結束狀態 ───────────────────────────────────────────────────────────────

    fn finish_cancelled(&self) -> Flow {
        // 狀態已由 cancel_job 設為 cancelled（或是整個 Core 關閉，保留狀態待下次恢復）
        Flow::Done
    }

    fn finish_result(&self, id: &str, status: &str, ticket: Option<&str>, already: bool, note: &str) -> Flow {
        let Some(r) = self.job(id) else { return Flow::Done };
        let result = if already { format!("ALREADY:{status}") } else { status.to_string() };
        let (event, human) = if already {
            ("RESULT_ALREADY", format!("既有狀態 {status}"))
        } else {
            match status {
                "WON" => ("RESULT_WON", "中籤".to_string()),
                "LOST" => ("RESULT_LOST", "未中籤".to_string()),
                other => ("RESULT_REVIEW", format!("待確認（{other}）")),
            }
        };
        let ticket_s = ticket.map(|t| format!("，票券 {}…", t.chars().take(8).collect::<String>())).unwrap_or_default();
        let msg = format!("{human}{ticket_s}{}", if note.is_empty() { String::new() } else { format!("（{note}）") });
        let now = self.now();
        self.update_job(id, |x| {
            x.job.state = JobState::Done;
            x.job.result = Some(result.clone());
            x.job.message = Some(msg.clone());
            x.job.next_retry_at_ms = None;
            x.ended_ms = Some(now);
        });
        self.upsert_record(&r, status, ticket, &msg);
        let b = LogBuilder::info(event, msg.clone()).attempt(r.job.attempt, r.job.max_attempts);
        self.log(self.lb(b, &r));
        self.toast(&format!("{}：{} → {}", self.account_name(&r.job.account_id), r.campaign_title, human));
        self.emit_catalog();
        Flow::Done
    }

    fn give_up(&self, id: &str, reason: &str) -> Flow {
        let Some(r) = self.job(id) else { return Flow::Done };
        if r.job.state.is_terminal() {
            return Flow::Done;
        }
        let now = self.now();
        self.update_job(id, |x| {
            x.job.state = JobState::GaveUp;
            x.job.message = Some(reason.to_string());
            x.job.next_retry_at_ms = None;
            x.ended_ms = Some(now);
        });
        self.upsert_record(&r, "ERROR", None, reason);
        self.log(self.lb(LogBuilder::error("GAVE_UP", reason.to_string()).attempt(r.job.attempt, r.job.max_attempts), &r));
        let name = self.account_name(&r.job.account_id);
        self.notice(NoticeKind::GaveUp, Some(&r.job.account_id), &format!("「{name}」{}：{reason}", r.campaign_title), true);
        self.emit_catalog();
        Flow::Done
    }

    fn skip_needs_login(&self, id: &str, reason: &str) -> Flow {
        let Some(r) = self.job(id) else { return Flow::Done };
        if r.job.state.is_terminal() {
            return Flow::Done;
        }
        let now = self.now();
        self.update_job(id, |x| {
            x.job.state = JobState::SkippedNeedsLogin;
            x.job.message = Some(reason.to_string());
            x.ended_ms = Some(now);
        });
        self.log(self.lb(LogBuilder::warn("SKIPPED", reason.to_string()), &r));
        // 不得靜默丟棄：畫面橫幅＋系統通知
        let name = self.account_name(&r.job.account_id);
        self.notice(NoticeKind::ReloginNeeded, Some(&r.job.account_id), &format!("「{name}」{}：{reason}", r.campaign_title), true);
        Flow::Done
    }

    /// 結果紀錄：確定結果（WON／LOST）不被覆寫；ERROR／PENDING／REVIEW 可被更新
    fn upsert_record(&self, r: &JobRecord, status: &str, ticket: Option<&str>, message: &str) {
        let now = self.now();
        let mut st = self.state.lock().unwrap();
        let key = r.job.campaign_key.clone();
        let acct = r.job.account_id.clone();
        if let Some(existing) = st.records.iter_mut().find(|x| x.source == r.source && x.account_id == acct && x.campaign_key == key) {
            if matches!(existing.status.as_str(), "WON" | "LOST") {
                return;
            }
            existing.status = status.to_string();
            existing.ticket = ticket.map(|t| t.to_string());
            existing.updated_ms = now;
            existing.message = message.to_string();
        } else {
            st.records.push(DrawRecord {
                source: r.source.clone(),
                account_id: acct,
                campaign_key: key,
                status: status.to_string(),
                ticket: ticket.map(|t| t.to_string()),
                updated_ms: now,
                message: message.to_string(),
            });
        }
        self.save_records(&st);
    }

    // ── 授權相關 ───────────────────────────────────────────────────────────────

    /// B4：授權剩餘 ≤ 門檻時，同一個任務只提醒一次
    fn check_warn(&self, id: &str, exp: i64, now: i64) {
        let warn_ms = self.settings().expiry_warn_min as i64 * 60_000;
        if exp - now > warn_ms {
            return;
        }
        let Some(r) = self.job(id) else { return };
        if r.warned {
            return;
        }
        self.update_job(id, |x| x.warned = true);
        {
            let mut st = self.state.lock().unwrap();
            if let Some(a) = st.accounts.iter_mut().find(|a| a.rec.id == r.job.account_id) {
                a.warned_exp = Some(exp);
            }
        }
        let name = self.account_name(&r.job.account_id);
        self.log(self.lb(
            LogBuilder::warn("TOKEN_EXPIRING", format!("授權剩 {}，即將過期；仍會繼續重試，過期後暫停，重新登入後自動接續", fmt_remaining(exp - now))),
            &r,
        ));
        self.notice(NoticeKind::TokenExpiring, Some(&r.job.account_id), &format!("「{name}」授權即將過期，請重新登入，登入後會自動接續抽選"), true);
    }

    /// B4：到期或 401 → 立刻停止送出請求，任務轉 paused_login（保留已用次數）
    fn enter_pause(&self, id: &str, why: &str) -> Flow {
        let Some(r) = self.job(id) else { return Flow::Done };
        if r.job.state.is_terminal() {
            return Flow::Done;
        }
        {
            let mut st = self.state.lock().unwrap();
            if let Some(a) = st.accounts.iter_mut().find(|a| a.rec.id == r.job.account_id) {
                a.expired_notified_exp = a.rec.expires_at_ms;
            }
        }
        let name = self.account_name(&r.job.account_id);
        let msg = format!("{why}；已停止對該帳號送出請求，已用嘗試 {}/{}，重新登入同一個 LINE 帳號後會自動接續", r.job.attempt, r.job.max_attempts);
        self.update_job(id, |x| {
            x.job.state = JobState::PausedLogin;
            x.job.message = Some(msg.clone());
            x.job.next_retry_at_ms = None;
        });
        self.log(self.lb(LogBuilder::warn("PAUSED_LOGIN", msg).attempt(r.job.attempt, r.job.max_attempts), &r));
        self.notice(NoticeKind::TokenExpired, Some(&r.job.account_id), &format!("「{name}」的授權已過期，抽選已暫停。請重新登入，登入後會自動接續"), true);
        self.tick();
        Flow::Pause
    }

    /// 暫停中等待重新登入。回傳 `true`＝已恢復，應繼續；`false`＝任務已結束。
    async fn pause_wait(self: &Arc<Self>, id: &str, cancel: &CancellationToken) -> bool {
        let mut rx = self.acct_epoch.subscribe();
        loop {
            if cancel.is_cancelled() {
                return false;
            }
            let Some(r) = self.job(id) else { return false };
            if r.job.state.is_terminal() {
                return false;
            }
            let now = self.now();
            if let Some(end) = r.end_ms {
                if now >= end {
                    self.give_up(id, &format!("活動已於 {} 結束，不再抽選", fmt_hm(end)));
                    return false;
                }
            }
            if self.valid_auth(&r.job.account_id).is_some() {
                if r.job.attempt >= r.job.max_attempts && r.preflighted {
                    self.give_up(id, &format!("重新登入時嘗試次數已用盡（{}/{}）", r.job.attempt, r.job.max_attempts));
                    return false;
                }
                self.update_job(id, |x| {
                    x.job.state = JobState::Drawing;
                    x.job.message = Some("已重新登入，自動接續".into());
                    x.warned = false;
                });
                self.log(self.lb(
                    LogBuilder::info("RESUMED", format!("已重新登入，自動接續抽選（已用 {}/{} 次）", r.job.attempt, r.job.max_attempts)).attempt(r.job.attempt, r.job.max_attempts),
                    &r,
                ));
                return true;
            }
            let wake = r.end_ms.unwrap_or(now + 60_000).min(now + 60_000);
            tokio::select! {
                ok = self.sync.sleep_until(wake, cancel) => { if !ok { return false; } }
                _ = rx.changed() => {}
            }
        }
    }

    // ── 階段 A：等待到預檢時間（B3） ───────────────────────────────────────────

    async fn wait_until_preflight(self: &Arc<Self>, id: &str, cancel: &CancellationToken) -> bool {
        let mut rx = self.acct_epoch.subscribe();
        loop {
            if cancel.is_cancelled() {
                return false;
            }
            let Some(r) = self.job(id) else { return false };
            if r.job.state.is_terminal() {
                return false;
            }
            let now = self.now();
            let t = r.job.fire_at_ms;
            let settings = self.settings();
            let exp = self.valid_auth(&r.job.account_id).map(|(_, e)| e);
            let sufficient = exp.map(|e| e >= t + self.cfg.auth_buffer_ms).unwrap_or(false);
            // 狀態：授權涵蓋開火時間 → waiting；否則 waiting_login
            let desired = if sufficient { JobState::Waiting } else { JobState::WaitingLogin };
            if r.job.state != desired {
                let after = relogin_after_ms(t, self.cfg.auth_buffer_ms);
                self.update_job(id, |x| {
                    x.job.state = desired;
                    if sufficient {
                        x.job.relogin_after_ms = None;
                        x.job.message = Some("授權已涵蓋開火時間".into());
                    } else {
                        x.job.relogin_after_ms = Some(after);
                        x.job.message = Some(relogin_message(after, now));
                    }
                });
                if sufficient && r.job.state == JobState::WaitingLogin {
                    self.log(self.lb(LogBuilder::info("RESUMED", "授權已涵蓋開火時間，任務恢復為等待中"), &r));
                }
            }
            // T − reloginLeadMin：系統通知＋橫幅「請重新登入」
            let lead_at = t - settings.relogin_lead_min as i64 * 60_000;
            if !sufficient && !r.relogin_notified && now >= lead_at {
                self.update_job(id, |x| x.relogin_notified = true);
                let name = self.account_name(&r.job.account_id);
                let after = relogin_after_ms(t, self.cfg.auth_buffer_ms);
                self.log(self.lb(
                    LogBuilder::warn("TOKEN_EXPIRING", format!("距離抽選開始約 {} 分鐘，此帳號授權無法撐到開始，請重新登入", ((t - now).max(0) + 59_999) / 60_000)),
                    &r,
                ));
                self.notice(NoticeKind::ReloginNeeded, Some(&r.job.account_id), &format!("「{name}」{}：請重新登入。{}", r.campaign_title, relogin_message(after, now)), true);
            }
            let pre_at = t - self.cfg.preflight_lead_ms;
            if now >= pre_at {
                return true;
            }
            let mut wake = pre_at;
            if !sufficient && !r.relogin_notified {
                wake = wake.min(lead_at.max(now + 1));
            }
            tokio::select! {
                ok = self.sync.sleep_until(wake, cancel) => { if !ok { return false; } }
                _ = rx.changed() => {}
            }
        }
    }

    // ── 階段 B：預檢（T − 90 秒） ─────────────────────────────────────────────

    async fn preflight(self: &Arc<Self>, id: &str, cancel: &CancellationToken) -> Flow {
        let Some(r) = self.job(id) else { return Flow::Done };
        let scheduled = r.job.mode != JobMode::Now;
        let t = r.job.fire_at_ms;
        self.update_job(id, |x| x.job.state = JobState::Preflight);
        let lead = (t - self.now()).max(0);
        self.log(self.lb(
            LogBuilder::info(
                "PREFLIGHT",
                if scheduled {
                    format!("預檢：確認授權、查詢活動狀態、校正時鐘、暖連線（距開火 {:.1} 秒）", lead as f64 / 1000.0)
                } else {
                    "預檢：確認授權並查詢活動狀態".into()
                },
            ),
            &r,
        ));
        loop {
            if cancel.is_cancelled() {
                return self.finish_cancelled();
            }
            let now = self.now();
            if let Some(end) = r.end_ms {
                if now >= end {
                    return self.give_up(id, &format!("活動已於 {} 結束，不再抽選", fmt_hm(end)));
                }
            }
            let Some((token, exp)) = self.valid_auth(&r.job.account_id) else {
                return if scheduled {
                    self.skip_needs_login(id, "預檢時仍沒有有效授權，已略過這次抽選。請重新登入後視需要按「立即抽」")
                } else {
                    self.enter_pause(id, "沒有有效授權")
                };
            };
            if scheduled && exp <= t + FIRE_MARGIN_MS {
                return self.skip_needs_login(id, "授權會在抽選開始前過期，已略過這次抽選。請重新登入後視需要按「立即抽」");
            }
            let call = self.coupon.get_status(&token, &r.job.campaign_key).await;
            let http = call.http_status;
            match call.result {
                Ok(st) => {
                    if let Some(title) = &st.title {
                        self.update_custom_title(&r.job.campaign_key, title);
                    }
                    let msg = format!(
                        "活動「{}」{}，目前狀態 {}",
                        st.title.clone().unwrap_or_else(|| "（無標題）".into()),
                        st.is_lottery.map(|b| if b { "為抽選活動" } else { "不是抽選活動" }).unwrap_or(""),
                        st.lottery_status.clone().unwrap_or_else(|| "尚未抽".into())
                    );
                    self.log(self.lb(LogBuilder::info("PREFLIGHT", msg).http(http).elapsed(call.elapsed_ms), &r));
                    if let Some(existing) = st.existing_result() {
                        // B8：已有結果 → 記錄既有狀態，不送 POST
                        return self.finish_result(id, &existing, None, true, "之前已抽過，未送出 POST");
                    }
                    self.upsert_record(&r, "PENDING", None, "尚未抽選");
                    self.update_job(id, |x| x.preflighted = true);
                    return Flow::Go;
                }
                Err(Failure::Unauthorized) => {
                    self.mark_forced_login(&r.job.account_id);
                    self.log(self.lb(LogBuilder::warn("PREFLIGHT", "預檢收到 401：授權無效").http(http).elapsed(call.elapsed_ms), &r));
                    return if scheduled {
                        self.skip_needs_login(id, "預檢時授權無效（401），已略過這次抽選。請重新登入後視需要按「立即抽」")
                    } else {
                        self.enter_pause(id, "授權無效（401）")
                    };
                }
                Err(Failure::Fatal { status, body_head }) => {
                    return self.give_up(id, &format!("預檢失敗，HTTP {status}：{body_head}"));
                }
                Err(f @ Failure::Transient { .. }) => {
                    self.log(self.lb(LogBuilder::warn("PREFLIGHT", format!("預檢查詢失敗：{}", f.describe())).http(http).elapsed(call.elapsed_ms), &r));
                    if scheduled && self.now() < t - 5_000 {
                        let wake = (self.now() + 3_000).min(t - 5_000);
                        if !self.sync.sleep_until(wake, cancel).await {
                            return self.finish_cancelled();
                        }
                        continue;
                    }
                    // 來不及再查：開火後第一次嘗試前先 GET（B7／B8，不盲目送 POST）
                    self.update_job(id, |x| {
                        x.uncertain = true;
                        x.preflighted = true;
                    });
                    return Flow::Go;
                }
            }
        }
    }

    // ── 階段 C：嘗試迴圈 ───────────────────────────────────────────────────────

    async fn wait_retry(self: &Arc<Self>, id: &str, cancel: &CancellationToken, next: i64) -> WaitEnd {
        loop {
            if cancel.is_cancelled() {
                return WaitEnd::Cancelled;
            }
            let Some(r) = self.job(id) else { return WaitEnd::Cancelled };
            if r.job.state.is_terminal() {
                return WaitEnd::Cancelled;
            }
            let now = self.now();
            if let Some(end) = r.end_ms {
                if now >= end {
                    return WaitEnd::Ended;
                }
            }
            let Some((_, exp)) = self.valid_auth(&r.job.account_id) else { return WaitEnd::AuthLost };
            self.check_warn(id, exp, now);
            if now >= next {
                return WaitEnd::Elapsed;
            }
            let warn_at = exp - self.settings().expiry_warn_min as i64 * 60_000;
            let mut wake = next.min(now + CHECK_STEP_MS).min(exp);
            if !r.warned && warn_at > now {
                wake = wake.min(warn_at);
            }
            if let Some(end) = r.end_ms {
                wake = wake.min(end);
            }
            if !self.sync.sleep_until(wake.max(now + 1), cancel).await {
                return WaitEnd::Cancelled;
            }
        }
    }

    /// 暫時性失敗後的共同處理：重試關閉／次數用盡／等待下一次
    async fn after_transient(self: &Arc<Self>, id: &str, cancel: &CancellationToken, f: &Failure) -> Flow {
        let Some(r) = self.job(id) else { return Flow::Done };
        let settings = self.settings();
        if !settings.retry_enabled {
            return self.give_up(id, &format!("{}；自動重試已關閉，不再重試", f.describe()));
        }
        if r.job.attempt >= r.job.max_attempts {
            return self.give_up(id, &format!("最多嘗試 {} 次（含第一次）已用盡，最後一次：{}", r.job.max_attempts, f.describe()));
        }
        let wait = self.retry_interval();
        let next = self.now() + wait.as_millis() as i64;
        self.update_job(id, |x| {
            x.job.state = JobState::RetryWait;
            x.job.next_retry_at_ms = Some(next);
        });
        self.log(self.lb(
            LogBuilder::warn("RETRY_WAIT", format!("{:.1} 秒後重試（下一次為第 {}/{} 次）", wait.as_secs_f64(), r.job.attempt + 1, r.job.max_attempts))
                .attempt(r.job.attempt, r.job.max_attempts),
            &r,
        ));
        match self.wait_retry(id, cancel, next).await {
            WaitEnd::Elapsed => Flow::Go,
            WaitEnd::Cancelled => self.finish_cancelled(),
            WaitEnd::AuthLost => self.enter_pause(id, "授權已過期"),
            WaitEnd::Ended => {
                let end = r.end_ms.map(fmt_hm).unwrap_or_default();
                self.give_up(id, &format!("活動已於 {end} 結束，不再抽選"))
            }
        }
    }

    async fn draw_loop(self: &Arc<Self>, id: &str, cancel: &CancellationToken) -> Flow {
        let Some(first) = self.job(id) else { return Flow::Done };
        let sem = self.batch_semaphore(&first.batch_id);
        loop {
            if cancel.is_cancelled() {
                return self.finish_cancelled();
            }
            let Some(r) = self.job(id) else { return Flow::Done };
            if r.job.state.is_terminal() {
                return Flow::Done;
            }
            let now = self.now();
            if let Some(end) = r.end_ms {
                if now >= end {
                    return self.give_up(id, &format!("活動已於 {} 結束，不再抽選", fmt_hm(end)));
                }
            }
            let Some((token, exp)) = self.valid_auth(&r.job.account_id) else { return self.enter_pause(id, "授權已過期") };
            self.check_warn(id, exp, now);
            if r.job.attempt >= r.job.max_attempts {
                return self.give_up(id, &format!("最多嘗試 {} 次（含第一次）已用盡", r.job.max_attempts));
            }
            let n = r.job.attempt + 1;
            let max = r.job.max_attempts;
            self.update_job(id, |x| {
                x.job.attempt = n;
                x.job.state = JobState::Drawing;
                x.job.next_retry_at_ms = None;
            });
            let key = r.job.campaign_key.clone();

            // B7：上一次結果不確定 → 先 GET 狀態，已有結果就記錄並結束，不盲目重送
            if r.uncertain {
                let call = {
                    let _p = sem.acquire().await;
                    self.coupon.get_status(&token, &key).await
                };
                let http = call.http_status;
                match call.result {
                    Ok(st) => {
                        if let Some(existing) = st.existing_result() {
                            self.log(self.lb(
                                LogBuilder::info("ATTEMPT", "上一次請求結果不確定，已先查詢狀態：伺服器已有結果，不再重送").attempt(n, max).http(http).elapsed(call.elapsed_ms),
                                &r,
                            ));
                            return self.finish_result(id, &existing, None, true, "請求逾時／中斷後查詢發現已有結果，未重送");
                        }
                        self.update_job(id, |x| x.uncertain = false);
                        self.log(self.lb(
                            LogBuilder::info("ATTEMPT", "上一次請求結果不確定，已先查詢狀態：尚未有結果，繼續送出").attempt(n, max).http(http).elapsed(call.elapsed_ms),
                            &r,
                        ));
                    }
                    Err(Failure::Unauthorized) => {
                        self.mark_forced_login(&r.job.account_id);
                        self.log(self.lb(LogBuilder::warn("ATTEMPT", "狀態查詢收到 401").attempt(n, max).http(http).elapsed(call.elapsed_ms), &r));
                        return self.enter_pause(id, "授權無效（401）");
                    }
                    Err(Failure::Fatal { status, body_head }) => {
                        self.log(self.lb(LogBuilder::error("ATTEMPT", format!("狀態查詢失敗：HTTP {status}")).attempt(n, max).http(http).elapsed(call.elapsed_ms), &r));
                        return self.give_up(id, &format!("狀態查詢失敗，HTTP {status}：{body_head}"));
                    }
                    Err(f @ Failure::Transient { .. }) => {
                        // 查不到就不能確定，仍不盲目重送：這次嘗試算失敗，等下一輪再查
                        self.log(self.lb(
                            LogBuilder::warn("ATTEMPT", format!("狀態查詢失敗：{}（結果仍不確定，不重送）", f.describe())).attempt(n, max).http(http).elapsed(call.elapsed_ms),
                            &r,
                        ));
                        match self.after_transient(id, cancel, &f).await {
                            Flow::Go => continue,
                            other => return other,
                        }
                    }
                }
            }

            // POST /draw
            let call = {
                let _p = sem.acquire().await;
                self.coupon.draw(&token, &key).await
            };
            let http = call.http_status;
            match call.result {
                Ok(d) => {
                    self.log(self.lb(LogBuilder::info("ATTEMPT", format!("POST /draw 完成：{}", d.lottery_status)).attempt(n, max).http(http).elapsed(call.elapsed_ms), &r));
                    return self.finish_result(id, &d.lottery_status, d.user_ticket_id.as_deref(), false, "");
                }
                Err(Failure::Unauthorized) => {
                    self.mark_forced_login(&r.job.account_id);
                    self.log(self.lb(LogBuilder::warn("ATTEMPT", "POST /draw 收到 401：授權無效或已過期").attempt(n, max).http(http).elapsed(call.elapsed_ms), &r));
                    return self.enter_pause(id, "授權無效（401）");
                }
                Err(Failure::Fatal { status, body_head }) => {
                    self.log(self.lb(LogBuilder::error("ATTEMPT", format!("POST /draw 失敗（不可重試）：{body_head}")).attempt(n, max).http(http).elapsed(call.elapsed_ms), &r));
                    return self.give_up(id, &format!("HTTP {status}：{body_head}"));
                }
                Err(f @ Failure::Transient { uncertain, .. }) => {
                    self.update_job(id, |x| x.uncertain = uncertain);
                    self.log(self.lb(
                        LogBuilder::warn("ATTEMPT", format!("POST /draw 暫時性失敗：{}{}", f.describe(), if uncertain { "（結果不確定，下次先查狀態）" } else { "" }))
                            .attempt(n, max)
                            .http(http)
                            .elapsed(call.elapsed_ms),
                        &r,
                    ));
                    match self.after_transient(id, cancel, &f).await {
                        Flow::Go => continue,
                        other => return other,
                    }
                }
            }
        }
    }

    // ── 任務主流程 ─────────────────────────────────────────────────────────────

    pub(crate) async fn run_job(self: Arc<Self>, id: String) {
        let Some(cancel) = self.state.lock().unwrap().jobs.iter().find(|j| j.rec.job.id == id).map(|j| j.cancel.clone()) else { return };
        let Some(rec) = self.job(&id) else { return };
        if rec.job.mode != JobMode::Now && !rec.preflighted && rec.job.state != JobState::PausedLogin && !self.wait_until_preflight(&id, &cancel).await {
            return;
        }
        loop {
            if cancel.is_cancelled() || self.is_terminal(&id) {
                return;
            }
            let Some(rec) = self.job(&id) else { return };
            if rec.job.state == JobState::PausedLogin && !self.pause_wait(&id, &cancel).await {
                return;
            }
            // 同一帳號的多個活動依序（§5）。暫停／等待登入期間不占鎖。
            let lock = self.account_lock(&rec.job.account_id);
            let _guard = match lock.clone().try_lock_owned() {
                Ok(g) => g,
                Err(_) => {
                    self.log(self.lb(LogBuilder::info("PREFLIGHT", "同一帳號的前一個抽選尚未結束，依序等待"), &rec));
                    tokio::select! {
                        g = lock.lock_owned() => g,
                        _ = cancel.cancelled() => return,
                    }
                }
            };
            let Some(rec) = self.job(&id) else { return };
            if !rec.preflighted {
                match self.preflight(&id, &cancel).await {
                    Flow::Go => {}
                    Flow::Done => return,
                    Flow::Pause => continue,
                }
            }
            let Some(rec) = self.job(&id) else { return };
            if !rec.fired {
                if rec.job.mode != JobMode::Now {
                    // 以單調時鐘等到 T + 安全偏移（用校正後的時間）才送出第一次 POST：
                    // 時鐘校正只有 1 秒精度，寧可晚半秒，也不要比活動開始時間早送
                    if !self.sync.sleep_until(rec.job.fire_at_ms + self.cfg.fire_bias_ms, &cancel).await {
                        return;
                    }
                }
                let off = self.sync.offset_ms();
                let now = self.now();
                self.update_job(&id, |x| x.fired = true);
                self.log(self.lb(
                    LogBuilder::info(
                        "FIRE",
                        if rec.job.mode == JobMode::Now {
                            format!("開火（立即抽；從按下到送出 {} ms，與伺服器時鐘差 {:+} ms）", now - rec.job.fire_at_ms, off)
                        } else {
                            format!("開火（預定 {}，距預定時間 {:+} ms，含 +{} ms 安全偏移，與伺服器時鐘差 {:+} ms）", fmt_hms(rec.job.fire_at_ms), now - rec.job.fire_at_ms, self.cfg.fire_bias_ms, off)
                        },
                    ),
                    &rec,
                ));
            }
            match self.draw_loop(&id, &cancel).await {
                Flow::Done => return,
                // Pause：離開本輪（釋放帳號鎖）後回到迴圈頂端等待重新登入
                Flow::Go | Flow::Pause => continue,
            }
        }
    }

    // ── arm／cancel／restore ──────────────────────────────────────────────────

    pub(crate) async fn arm_job(self: &Arc<Self>, req: ArmRequest) -> CoreResult<Vec<Job>> {
        if req.account_ids.is_empty() {
            return Err(CoreError::new("no_accounts", "請至少選一個帳號"));
        }
        let mut seen = std::collections::HashSet::new();
        for a in &req.account_ids {
            if !seen.insert(a.clone()) {
                return Err(CoreError::new("invalid_request", "帳號重複"));
            }
            if !self.state.lock().unwrap().accounts.iter().any(|x| x.rec.id == *a) {
                return Err(CoreError::new("account_not_found", "找不到選取的帳號"));
            }
        }
        let camp = self.find_campaign(&req.campaign_key).await?;
        let now = self.now();
        // B9：活動時間
        if let Some(end) = camp.end_ms {
            if now >= end {
                return Err(CoreError::new("campaign_ended", format!("這個活動已於 {} 結束，無法再抽選", fmt_hm(end))));
            }
        }
        let fire_at = match req.mode {
            JobMode::Now => now,
            JobMode::AtStart => camp.start_ms.ok_or_else(|| CoreError::new("no_start_time", "這個活動沒有開始時間，請改用「指定時間」或「立即抽」"))?,
            JobMode::AtTime => {
                let t = req.fire_at_ms.ok_or_else(|| CoreError::new("invalid_request", "請指定開火時間"))?;
                if t < now - 1000 {
                    return Err(CoreError::new("fire_in_past", "指定的時間已經過了"));
                }
                if let Some(end) = camp.end_ms {
                    if t >= end {
                        return Err(CoreError::new("fire_after_end", format!("指定的時間晚於活動結束時間（{}）", fmt_hm(end))));
                    }
                }
                if let Some(start) = camp.start_ms {
                    if t < start {
                        return Err(CoreError::new("fire_before_start", format!("指定的時間早於活動開始時間（{}），開始前不抽；要提前請用「立即抽」", fmt_hm(start))));
                    }
                }
                t
            }
        };
        let settings = self.settings();
        let max_attempts = if settings.retry_enabled { settings.retry_max_attempts } else { 1 };
        // 重複與授權檢查
        {
            let st = self.state.lock().unwrap();
            for a in &req.account_ids {
                if st.jobs.iter().any(|j| j.rec.job.account_id == *a && j.rec.job.campaign_key == camp.key && !j.rec.job.state.is_terminal()) {
                    let name = st.accounts.iter().find(|x| x.rec.id == *a).map(|x| x.rec.display_name.clone()).unwrap_or_default();
                    return Err(CoreError::new("duplicate_job", format!("「{name}」已經有一個進行中的任務在抽這個活動")));
                }
            }
        }
        if req.mode == JobMode::Now {
            let missing: Vec<String> = req.account_ids.iter().filter(|a| self.valid_auth(a).is_none()).map(|a| self.account_name(a)).collect();
            if !missing.is_empty() {
                return Err(CoreError::new("needs_login", format!("這些帳號的授權已失效，請先重新登入：{}", missing.join("、"))));
            }
        }
        let batch_id = uuid::Uuid::new_v4().to_string();
        let mut jobs = Vec::new();
        let mut marker_notices: Vec<(String, String)> = vec![];
        for a in &req.account_ids {
            let exp = self.valid_auth(a).map(|(_, e)| e);
            let sufficient = exp.map(|e| e >= fire_at + self.cfg.auth_buffer_ms).unwrap_or(false);
            let (state, relogin_after, message) = if req.mode == JobMode::Now {
                (JobState::Preflight, None, None)
            } else if sufficient {
                (JobState::Waiting, None, None)
            } else {
                // B3：授權撐不到開始 → 立刻標示「請在 HH:mm 之後重新登入」，任務為 waiting_login
                let after = relogin_after_ms(fire_at, self.cfg.auth_buffer_ms);
                let msg = relogin_message(after, now);
                marker_notices.push((a.clone(), msg.clone()));
                (JobState::WaitingLogin, Some(after), Some(msg))
            };
            let job = Job {
                id: uuid::Uuid::new_v4().to_string(),
                campaign_key: camp.key.clone(),
                account_id: a.clone(),
                state,
                fire_at_ms: fire_at,
                attempt: 0,
                max_attempts,
                next_retry_at_ms: None,
                result: None,
                message,
                relogin_after_ms: relogin_after,
                mode: req.mode,
            };
            jobs.push(JobRecord {
                job,
                source: camp.source.clone(),
                batch_id: batch_id.clone(),
                campaign_title: camp.title.clone(),
                start_ms: camp.start_ms,
                end_ms: camp.end_ms,
                uncertain: false,
                warned: false,
                relogin_notified: false,
                preflighted: false,
                fired: false,
                created_ms: now,
                ended_ms: None,
            });
        }
        {
            let mut st = self.state.lock().unwrap();
            for j in &jobs {
                st.jobs.push(JobEntry { rec: j.clone(), cancel: CancellationToken::new() });
            }
            self.save_jobs(&st);
        }
        for j in &jobs {
            let desc = match req.mode {
                JobMode::Now => "立即抽".to_string(),
                JobMode::AtStart => format!("活動開始時間 {}", fmt_hms(fire_at)),
                JobMode::AtTime => format!("指定時間 {}", fmt_hms(fire_at)),
            };
            self.log(self.lb(
                LogBuilder::info(
                    "ARMED",
                    format!(
                        "已排程（{desc}）。T−{} 秒預檢；最多嘗試 {} 次（含第一次），間隔 {} 秒{}",
                        self.cfg.preflight_lead_ms / 1000,
                        j.job.max_attempts,
                        settings.retry_interval_sec,
                        if settings.retry_enabled { "" } else { "（自動重試已關閉）" }
                    ),
                ),
                j,
            ));
        }
        self.emit_jobs();
        for (acct, msg) in marker_notices {
            self.notice(NoticeKind::ReloginNeeded, Some(&acct), &format!("「{}」{}：{}", self.account_name(&acct), camp.title, msg), false);
        }
        for j in &jobs {
            let me = self.clone();
            let id = j.job.id.clone();
            self.handle.spawn(async move { me.run_job(id).await });
        }
        Ok(jobs.into_iter().map(|j| j.job).collect())
    }

    pub(crate) fn cancel_job(&self, id: &str, reason: &str) -> CoreResult<()> {
        let (token, rec) = {
            let st = self.state.lock().unwrap();
            let e = st.jobs.iter().find(|j| j.rec.job.id == id).ok_or_else(|| CoreError::new("job_not_found", "找不到這個任務"))?;
            (e.cancel.clone(), e.rec.clone())
        };
        if rec.job.state.is_terminal() {
            return Err(CoreError::new("job_finished", "這個任務已經結束，無法取消"));
        }
        token.cancel();
        let now = self.now();
        self.update_job(id, |x| {
            x.job.state = JobState::Cancelled;
            x.job.message = Some(reason.to_string());
            x.job.next_retry_at_ms = None;
            x.ended_ms = Some(now);
        });
        self.log(self.lb(LogBuilder::info("CANCEL", format!("任務已取消（{reason}）")), &rec));
        Ok(())
    }

    /// App 重啟：恢復持久化的任務（規格 §6）
    pub(crate) fn restore_jobs(self: &Arc<Self>) {
        let now = self.now();
        let ids: Vec<String> = self.state.lock().unwrap().jobs.iter().filter(|j| !j.rec.job.state.is_terminal()).map(|j| j.rec.job.id.clone()).collect();
        if ids.is_empty() {
            return;
        }
        self.log(LogBuilder::info("RESUMED", format!("App 啟動：恢復 {} 個未完成的任務", ids.len())));
        for id in ids {
            let Some(r) = self.job(&id) else { continue };
            // 還沒開火就已過預定時間：活動仍在期間內才補開火
            if !r.fired && r.job.mode != JobMode::Now && now > r.job.fire_at_ms {
                let late = now - r.job.fire_at_ms;
                let ok = match r.end_ms {
                    Some(end) => now < end,
                    None => late <= LATE_RESUME_MS,
                };
                if !ok {
                    self.give_up(&id, "App 重啟時已錯過預定的抽選時間（活動已結束或延遲過久），沒有補開火");
                    continue;
                }
                self.log(self.lb(LogBuilder::warn("RESUMED", format!("App 重啟時已過預定時間 {:.0} 秒，活動仍在期間內，立即補開火", late as f64 / 1000.0)), &r));
            }
            if matches!(r.job.state, JobState::Drawing | JobState::RetryWait) {
                // 重啟時可能有請求還在飛：下一次嘗試前先查狀態
                self.update_job(&id, |x| x.uncertain = true);
            }
            let me = self.clone();
            self.handle.spawn(async move { me.run_job(id).await });
        }
        self.emit_jobs();
    }
}

/// 最早可以重新登入的時間：新 token 活 3600 秒，要撐到 `T + 緩衝`，所以是 `T + 緩衝 − 3600s`，無條件進位到分鐘
pub fn relogin_after_ms(fire_at: i64, buffer_ms: i64) -> i64 {
    let t = fire_at + buffer_ms - 3_600_000;
    (t + 59_999).div_euclid(60_000) * 60_000
}

pub fn relogin_message(after_ms: i64, now: i64) -> String {
    if after_ms > now {
        format!("此帳號授權會在抽選開始前過期，請在 {} 之後重新登入", fmt_hm(after_ms))
    } else {
        "此帳號授權會在抽選開始前過期，請現在重新登入".to_string()
    }
}

impl Core {
    pub async fn arm_job(&self, req: ArmRequest) -> CoreResult<Vec<Job>> {
        self.inner.arm_job(req).await
    }
    pub fn cancel_job(&self, job_id: &str) -> CoreResult<()> {
        self.inner.cancel_job(job_id, "使用者取消")
    }
}
