//! 授權邊界 B1–B9、重試狀態機、排程、持久化——假時鐘（tokio 暫停時間）＋記憶體內假 LINE，不碰真實網路。

mod support;

use linedraw_core::core::{ArmRequest, FIRE_BIAS_MS};
use linedraw_core::model::*;
use linedraw_core::testing::demo;
use linedraw_core::testing::Step;
use serde_json::json;
use std::time::Duration;
use linedraw_platform::SleepGuard;
use support::{Harness, T0};

const MIN: i64 = 60_000;

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn arm_req(key: &str, accts: &[&str], mode: JobMode, fire: Option<i64>) -> ArmRequest {
    ArmRequest { campaign_key: key.into(), account_ids: accts.iter().map(|s| s.to_string()).collect(), mode, fire_at_ms: fire }
}

async fn arm_now(h: &Harness, key: &str, acct: &str) -> Job {
    h.core.arm_job(arm_req(key, &[acct], JobMode::Now, None)).await.expect("arm").remove(0)
}

fn post_times(h: &Harness, key: &str) -> Vec<i64> {
    h.fake.requests().iter().filter(|r| r.req.method == "POST" && r.req.path.contains(&format!("/{key}/draw"))).map(|r| r.at_ms).collect()
}

fn toasts_containing(h: &Harness, s: &str) -> usize {
    h.notifier.all().iter().filter(|t| t.contains(s)).count()
}

fn notices_of(h: &Harness, k: NoticeKind) -> Vec<Notice> {
    h.sink.notices().into_iter().filter(|n| n.kind == k).collect()
}

// ═══ B1／B2：登入與授權狀態 ══════════════════════════════════════════════════════

#[tokio::test(start_paused = true)]
async fn b1_login_saves_account_with_encrypted_token_and_expiry() {
    let mut h = Harness::virtual_time();
    h.start();
    let id = h.login("alice", None).await;
    let a = h.account(&id);
    assert_eq!(a.status, AccountStatus::Active);
    assert_eq!(a.display_name, "Alice");
    assert_eq!(a.expires_at_ms, Some(T0 + 3600 * 1000));
    assert!((3598..=3600).contains(&a.remaining_sec.unwrap()));
    assert!(h.log_events().contains(&"LOGIN_OK".to_string()));
    // 磁碟上不得有明文 token，也沒有 access/refresh token
    let accounts_json = std::fs::read_to_string(h.dir.path().join("data/accounts.json")).unwrap();
    assert!(!accounts_json.contains("eyJ"), "id_token 不得以明文保存");
    assert!(!accounts_json.contains("fake-access-token") && !accounts_json.contains("fake-refresh-token"));
    assert!(accounts_json.contains("tokenBlob") || accounts_json.contains("token_blob"));
    // 重啟後仍是 active，剩餘時間跟著時鐘走
    tokio::time::sleep(secs(100)).await;
    h.restart();
    let a = h.account(&id);
    assert_eq!(a.status, AccountStatus::Active);
    assert!((3497..=3500).contains(&a.remaining_sec.unwrap()), "{:?}", a.remaining_sec);
}

#[tokio::test(start_paused = true)]
async fn b1_b2_expiring_and_expired_reminders_fire_once_each() {
    let h = Harness::virtual_time();
    h.start();
    let id = h.login("alice", Some(700)).await; // expiryWarnMin 預設 10 分鐘 = 600 秒
    assert_eq!(h.account(&id).status, AccountStatus::Active);
    tokio::time::sleep(secs(95)).await; // 剩 605 → 仍 active
    assert_eq!(h.account(&id).status, AccountStatus::Active);
    tokio::time::sleep(secs(10)).await; // 剩 595 → expiring
    let a = h.account(&id);
    assert_eq!(a.status, AccountStatus::Expiring);
    assert!(a.remaining_sec.unwrap() <= 600);
    assert_eq!(notices_of(&h, NoticeKind::TokenExpiring).len(), 1);
    assert_eq!(h.count_log("TOKEN_EXPIRING"), 1);
    assert_eq!(toasts_containing(&h, "的授權剩"), 1, "系統通知");
    tokio::time::sleep(secs(300)).await; // 仍在 expiring，不重複提醒
    assert_eq!(notices_of(&h, NoticeKind::TokenExpiring).len(), 1);
    tokio::time::sleep(secs(300)).await; // 已過期
    let a = h.account(&id);
    assert_eq!(a.status, AccountStatus::NeedsLogin);
    assert_eq!(a.expires_at_ms, None);
    assert_eq!(notices_of(&h, NoticeKind::TokenExpired).len(), 1);
    assert_eq!(h.count_log("TOKEN_EXPIRED"), 1);
    tokio::time::sleep(secs(120)).await;
    assert_eq!(notices_of(&h, NoticeKind::TokenExpired).len(), 1, "不重複");
    // 重新登入後恢復，且下一輪又會提醒（新 token）
    h.relogin(&id, "alice", Some(700)).await.unwrap();
    assert_eq!(h.account(&id).status, AccountStatus::Active);
}

#[tokio::test(start_paused = true)]
async fn warn_threshold_is_configurable() {
    let h = Harness::virtual_time();
    h.start();
    h.core.set_settings(json!({"expiryWarnMin": 1})).unwrap();
    let id = h.login("alice", Some(300)).await;
    tokio::time::sleep(secs(200)).await; // 剩 100s > 60s
    assert_eq!(h.account(&id).status, AccountStatus::Active);
    tokio::time::sleep(secs(50)).await; // 剩 50s
    assert_eq!(h.account(&id).status, AccountStatus::Expiring);
}

// ═══ 設定驗證 ═════════════════════════════════════════════════════════════════════

#[tokio::test(start_paused = true)]
async fn settings_defaults_and_validation() {
    let h = Harness::virtual_time();
    let s = h.core.get_settings();
    assert_eq!((s.retry_enabled, s.retry_interval_sec, s.retry_max_attempts, s.expiry_warn_min, s.relogin_lead_min, s.notifications_enabled), (true, 3, 30, 10, 15, true));
    for bad in [
        json!({"retryIntervalSec": 0}),
        json!({"retryIntervalSec": 121}),
        json!({"retryIntervalSec": 2.5}),
        json!({"retryMaxAttempts": 0}),
        json!({"retryMaxAttempts": 1000}),
        json!({"expiryWarnMin": 51}),
        json!({"reloginLeadMin": 56}),
        json!({"retryEnabled": "yes"}),
        json!({"source": "nope"}),
        json!({"unknown": 1}),
    ] {
        assert!(h.core.set_settings(bad.clone()).is_err(), "{bad}");
    }
    let s = h.core.set_settings(json!({"retryIntervalSec": 120, "retryMaxAttempts": 999, "expiryWarnMin": 50, "reloginLeadMin": 55, "retryEnabled": false, "notificationsEnabled": false})).unwrap();
    assert_eq!((s.retry_interval_sec, s.retry_max_attempts, s.expiry_warn_min, s.relogin_lead_min, s.retry_enabled, s.notifications_enabled), (120, 999, 50, 55, false, false));
    // 失敗的更新不能留下半套
    assert!(h.core.set_settings(json!({"retryIntervalSec": 5, "retryMaxAttempts": 0})).is_err());
    assert_eq!(h.core.get_settings().retry_interval_sec, 120);
}

#[tokio::test(start_paused = true)]
async fn settings_persist_across_restart() {
    let mut h = Harness::virtual_time();
    h.core.set_settings(json!({"retryIntervalSec": 9, "source": "beybladehunter"})).unwrap();
    h.restart();
    let s = h.core.get_settings();
    assert_eq!((s.retry_interval_sec, s.source.as_str()), (9, "beybladehunter"));
}

// ═══ 重試狀態機 ═══════════════════════════════════════════════════════════════════

#[tokio::test(start_paused = true)]
async fn retry_503_three_times_then_200_wins() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, vec![Step::status(503), Step::status(503), Step::status(503), Step::won()]);
    let job = arm_now(&h, &key, &acct).await;
    let done = h.wait_done(&job.id, secs(60)).await;
    assert_eq!(done.state, JobState::Done);
    assert_eq!(done.result.as_deref(), Some("WON"));
    assert_eq!(done.attempt, 4);
    assert_eq!(h.posts(&key), 4);
    // 間隔：上一次回應結束到下一次請求開始 = 3 秒
    let t = post_times(&h, &key);
    for w in t.windows(2) {
        assert!((w[1] - w[0] - 3000).abs() <= 20, "間隔 {} ms", w[1] - w[0]);
    }
    let ev = h.log_events();
    for e in ["ARMED", "PREFLIGHT", "FIRE", "ATTEMPT", "RETRY_WAIT", "RESULT_WON"] {
        assert!(ev.contains(&e.to_string()), "缺 {e}：{ev:?}");
    }
    assert_eq!(h.count_log("RETRY_WAIT"), 3);
    // POST 帶 Bearer id_token，Content-Length 存在（Akamai 411）
    let post = h.fake.requests().into_iter().find(|r| r.req.method == "POST" && r.req.path.ends_with("/draw")).unwrap();
    assert!(post.req.header("authorization").unwrap().starts_with("Bearer eyJ"));
    assert!(post.req.has_content_length);
    assert!(post.req.raw_query.contains("shouldEnsureFriend=true"));
    // 結果寫入紀錄，活動清單顯示 won
    let camp = h.core.app_state().campaigns.into_iter().find(|c| c.key == key).unwrap();
    assert_eq!(camp.my_status, Some(MyStatus::Won));
}

#[tokio::test(start_paused = true)]
async fn retry_exhausted_after_30_attempts_gives_up_and_notifies() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, Step::status(503).repeat(100));
    let job = arm_now(&h, &key, &acct).await;
    assert_eq!(job.max_attempts, 30);
    let t0 = h.now();
    let done = h.wait_done(&job.id, secs(300)).await;
    assert_eq!(done.state, JobState::GaveUp);
    assert_eq!(done.attempt, 30);
    assert_eq!(h.posts(&key), 30, "最多嘗試 30 次（含第一次）");
    assert!(done.message.unwrap().contains("30"));
    let elapsed = h.now() - t0;
    assert!((29 * 3000..29 * 3000 + 500).contains(&elapsed), "29 次間隔 × 3 秒，實際 {elapsed} ms");
    assert_eq!(h.count_log("GAVE_UP"), 1);
    assert_eq!(notices_of(&h, NoticeKind::GaveUp).len(), 1);
    assert_eq!(toasts_containing(&h, "30"), 1);
}

#[tokio::test(start_paused = true)]
async fn interval_and_max_attempts_settings_take_effect() {
    let h = Harness::virtual_time();
    h.start();
    h.core.set_settings(json!({"retryIntervalSec": 7, "retryMaxAttempts": 5})).unwrap();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, Step::status(503).repeat(50));
    let job = arm_now(&h, &key, &acct).await;
    assert_eq!(job.max_attempts, 5);
    let done = h.wait_done(&job.id, secs(120)).await;
    assert_eq!((done.state, done.attempt), (JobState::GaveUp, 5));
    let t = post_times(&h, &key);
    assert_eq!(t.len(), 5);
    for w in t.windows(2) {
        assert!((w[1] - w[0] - 7000).abs() <= 20);
    }
}

#[tokio::test(start_paused = true)]
async fn retry_disabled_records_failure_without_retrying() {
    let h = Harness::virtual_time();
    h.start();
    h.core.set_settings(json!({"retryEnabled": false})).unwrap();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, Step::status(503).repeat(5));
    let job = arm_now(&h, &key, &acct).await;
    assert_eq!(job.max_attempts, 1);
    let done = h.wait_done(&job.id, secs(30)).await;
    assert_eq!(done.state, JobState::GaveUp);
    assert_eq!(h.posts(&key), 1);
    assert!(done.message.unwrap().contains("已關閉"));
    assert_eq!(h.count_log("RETRY_WAIT"), 0);
}

#[tokio::test(start_paused = true)]
async fn retryable_statuses_are_503_502_504_only() {
    for (status, retry) in [(502u16, true), (504, true), (400, false), (403, false), (404, false), (429, false), (500, false)] {
        let h = Harness::virtual_time();
        h.start();
        let key = h.add_campaign(1);
        let acct = h.login("alice", None).await;
        h.fake.script_draw(&key, vec![Step::status(status), Step::won()]);
        let job = arm_now(&h, &key, &acct).await;
        let done = h.wait_done(&job.id, secs(60)).await;
        if retry {
            // 502／504 結果不確定 → 下一次先查狀態（尚未有結果）再送
            assert_eq!((done.state, done.attempt), (JobState::Done, 2), "{status}");
        } else {
            assert_eq!((done.state, done.attempt), (JobState::GaveUp, 1), "{status}");
            let msg = done.message.unwrap();
            assert!(msg.contains(&status.to_string()), "必須顯示原始狀態碼：{msg}");
            assert_eq!(h.posts(&key), 1);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn fatal_error_shows_raw_status_and_first_200_chars() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, vec![Step::status(403)]);
    let job = arm_now(&h, &key, &acct).await;
    let done = h.wait_done(&job.id, secs(30)).await;
    assert!(done.message.unwrap().contains(r#"{"message":"scripted 403"}"#));
}

#[tokio::test(start_paused = true)]
async fn b7_post_processed_but_connection_lost_checks_status_and_never_resends() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    // 伺服器已處理（WON）但回應遺失
    h.fake.script_draw(&key, vec![Step::process_then_drop("WON")]);
    let job = arm_now(&h, &key, &acct).await;
    let done = h.wait_done(&job.id, secs(60)).await;
    assert_eq!(done.state, JobState::Done);
    assert_eq!(done.result.as_deref(), Some("ALREADY:WON"), "查到已有結果就記錄並結束");
    assert_eq!(h.posts(&key), 1, "不得盲目重送");
    assert!(h.log_events().contains(&"RESULT_ALREADY".to_string()));
}

#[tokio::test(start_paused = true)]
async fn b7_timeout_then_status_not_drawn_then_post_again() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, vec![Step::hang(), Step::won()]);
    let job = arm_now(&h, &key, &acct).await;
    let t0 = h.now();
    let done = h.wait_done(&job.id, secs(120)).await;
    assert_eq!((done.state, done.result.as_deref()), (JobState::Done, Some("WON")));
    assert_eq!(h.posts(&key), 2);
    assert_eq!(h.fake.count("GET", &format!("/{key}")), 1 /*預檢*/ + 1 /*逾時後先查*/);
    assert!(h.now() - t0 >= 15_000, "第一次 POST 等到 15 秒逾時");
    assert!(h.sink.logs().iter().any(|l| l.message.contains("尚未有結果，繼續送出")));
}

#[tokio::test(start_paused = true)]
async fn b7_status_check_failure_does_not_blind_resend() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, vec![Step::drop_conn(), Step::won()]);
    // 預檢 GET 成功（第 1 個 GET），逾時後的狀態查詢（第 2 個 GET）失敗 503，再下一輪查到未抽才送
    h.fake.script_get(&key, vec![Step::default_(), Step::status(503)]);
    let job = arm_now(&h, &key, &acct).await;
    let done = h.wait_done(&job.id, secs(60)).await;
    assert_eq!((done.state, done.attempt), (JobState::Done, 3));
    assert_eq!(h.posts(&key), 2, "狀態查詢失敗的那一輪不送 POST");
}

#[tokio::test(start_paused = true)]
async fn b8_existing_result_is_recorded_without_post() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.set_user_status("alice", &key, "LOST");
    let job = arm_now(&h, &key, &acct).await;
    let done = h.wait_done(&job.id, secs(30)).await;
    assert_eq!((done.state, done.result.as_deref()), (JobState::Done, Some("ALREADY:LOST")));
    assert_eq!(h.posts(&key), 0, "已有結果不得送 POST");
    assert!(h.log_events().contains(&"RESULT_ALREADY".to_string()));
    // PENDING 視為未抽
    let key2 = h.add_campaign(2);
    h.fake.set_user_status("alice", &key2, "PENDING");
    let job = arm_now(&h, &key2, &acct).await;
    let done = h.wait_done(&job.id, secs(30)).await;
    assert_eq!(done.result.as_deref(), Some("WON"));
    assert_eq!(h.posts(&key2), 1);
}

#[tokio::test(start_paused = true)]
async fn results_review_and_unknown_status_map_to_review() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, vec![Step::review()]);
    let job = arm_now(&h, &key, &acct).await;
    let done = h.wait_done(&job.id, secs(30)).await;
    assert_eq!(done.result.as_deref(), Some("REVIEW"));
    assert!(h.log_events().contains(&"RESULT_REVIEW".to_string()));
    let camp = h.core.app_state().campaigns.into_iter().find(|c| c.key == key).unwrap();
    assert_eq!(camp.my_status, Some(MyStatus::Review));
}

// ═══ B4：重試期間授權 ═════════════════════════════════════════════════════════════

#[tokio::test(start_paused = true)]
async fn b4_401_midway_pauses_and_same_account_relogin_resumes_automatically() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, vec![Step::status(503), Step::status(503), Step::status(401)]);
    let job = arm_now(&h, &key, &acct).await;
    let paused = h.wait_job(&job.id, |j| j.state == JobState::PausedLogin, secs(60)).await;
    assert_eq!(paused.attempt, 3, "保留已用嘗試次數");
    assert_eq!(h.account(&acct).status, AccountStatus::NeedsLogin);
    assert_eq!(h.posts(&key), 3);
    assert!(h.log_events().contains(&"PAUSED_LOGIN".to_string()));
    assert_eq!(notices_of(&h, NoticeKind::TokenExpired).len(), 1);
    // 暫停期間完全不送請求
    let reqs = h.fake.requests().len();
    tokio::time::sleep(secs(120)).await;
    assert_eq!(h.fake.requests().len(), reqs, "paused_login 期間不得送出任何請求");
    assert_eq!(h.job(&job.id).state, JobState::PausedLogin);
    // 重新登入同一個 LINE 帳號 → 自動接續（腳本已空，預設 WON）
    h.relogin(&acct, "alice", None).await.unwrap();
    let done = h.wait_done(&job.id, secs(30)).await;
    assert_eq!((done.state, done.result.as_deref(), done.attempt), (JobState::Done, Some("WON"), 4));
    assert!(h.log_events().contains(&"RESUMED".to_string()));
    assert_eq!(h.posts(&key), 4);
}

#[tokio::test(start_paused = true)]
async fn b4_relogin_as_a_different_line_account_is_rejected() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, vec![Step::status(401)]);
    let job = arm_now(&h, &key, &acct).await;
    h.wait_job(&job.id, |j| j.state == JobState::PausedLogin, secs(30)).await;
    let err = h.relogin(&acct, "bob", None).await.unwrap_err();
    assert!(err.starts_with("SubMismatch"), "{err}");
    assert!(err.contains("另一個 LINE 帳號"), "{err}");
    assert_eq!(h.account(&acct).status, AccountStatus::NeedsLogin, "原帳號不變");
    assert_eq!(h.account(&acct).display_name, "Alice");
    assert_eq!(h.core.app_state().accounts.len(), 1);
    tokio::time::sleep(secs(30)).await;
    assert_eq!(h.job(&job.id).state, JobState::PausedLogin, "仍在等正確的帳號重新登入");
    // 用對的帳號登入才會接續
    h.relogin(&acct, "alice", None).await.unwrap();
    assert_eq!(h.wait_done(&job.id, secs(30)).await.result.as_deref(), Some("WON"));
}

#[tokio::test(start_paused = true)]
async fn b4_token_expiring_then_expired_during_retry_loop() {
    let h = Harness::virtual_time();
    h.start();
    h.core.set_settings(json!({"expiryWarnMin": 1, "retryMaxAttempts": 999})).unwrap();
    let key = h.add_campaign(1);
    let acct = h.login("alice", Some(150)).await;
    h.fake.script_draw(&key, Step::status(503).repeat(200));
    let t_login = h.now();
    let job = arm_now(&h, &key, &acct).await;
    // 剩 60 秒時：提醒一次（job 層級），繼續重試
    tokio::time::sleep(secs(95)).await;
    let warn: Vec<_> = notices_of(&h, NoticeKind::TokenExpiring);
    assert_eq!(warn.len(), 1, "同一個任務只提醒一次");
    assert!(warn[0].message.contains("登入後會自動接續"), "{}", warn[0].message);
    assert_ne!(h.job(&job.id).state, JobState::PausedLogin);
    let posts_before = h.posts(&key);
    assert!(posts_before > 20, "仍在重試：{posts_before}");
    // 到期：立刻暫停，之後不再有請求
    let paused = h.wait_job(&job.id, |j| j.state == JobState::PausedLogin, secs(120)).await;
    let t_pause = h.now();
    assert!((t_pause - t_login - 150_000).abs() <= 1500, "到期即暫停，實際 {} ms", t_pause - t_login);
    assert!(paused.attempt >= 45);
    let n = h.posts(&key);
    tokio::time::sleep(secs(200)).await;
    assert_eq!(h.posts(&key), n);
    assert_eq!(notices_of(&h, NoticeKind::TokenExpiring).len(), 1);
    assert_eq!(notices_of(&h, NoticeKind::TokenExpired).len(), 1, "只有任務層級那一則，計時器不重複");
    // 重新登入後接續並完成
    h.fake.clear_scripts();
    h.relogin(&acct, "alice", None).await.unwrap();
    let done = h.wait_done(&job.id, secs(30)).await;
    assert_eq!(done.result.as_deref(), Some("WON"));
    assert_eq!(done.attempt, paused.attempt + 1);
}

#[tokio::test(start_paused = true)]
async fn b4_resume_after_campaign_end_gives_up_instead() {
    let h = Harness::virtual_time();
    h.start();
    let cs = demo::seed(&h.fake, h.now());
    h.core.set_source("funbox").unwrap();
    h.core.refresh_catalog_and_resolve().await.unwrap();
    // 第 3 筆（index 2）：20 分鐘前開始、2 小時後結束
    let c = &cs[2];
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&c.key, vec![Step::status(401)]);
    let job = arm_now(&h, &c.key, &acct).await;
    h.wait_job(&job.id, |j| j.state == JobState::PausedLogin, secs(30)).await;
    // 等到活動結束後才重新登入
    tokio::time::sleep(Duration::from_millis((c.end_ms - h.now() + 5 * MIN) as u64)).await;
    h.relogin(&acct, "alice", None).await.unwrap();
    let done = h.wait_done(&job.id, secs(30)).await;
    assert_eq!(done.state, JobState::GaveUp);
    assert!(done.message.unwrap().contains("結束"));
    assert_eq!(h.posts(&c.key), 1);
}

// ═══ B3：排程與授權 ═══════════════════════════════════════════════════════════════

#[tokio::test(start_paused = true)]
async fn b3_schedule_after_token_expiry_marks_waiting_login_and_relogin_time() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", Some(600)).await; // 10 分鐘後過期
    let t = T0 + 120 * MIN;
    let job = h.core.arm_job(arm_req(&key, &[&acct], JobMode::AtTime, Some(t))).await.unwrap().remove(0);
    assert_eq!(job.state, JobState::WaitingLogin);
    // 新 token 活 3600 秒，要撐到 T+60s → 最早 T+60s−3600s = T0+61 分鐘
    assert_eq!(job.relogin_after_ms, Some(T0 + 61 * MIN));
    let msg = job.message.clone().unwrap();
    assert!(msg.contains("此帳號授權會在抽選開始前過期，請在") && msg.contains("之後重新登入"), "{msg}");
    // 立刻有畫面橫幅（Notice）
    assert!(notices_of(&h, NoticeKind::ReloginNeeded).iter().any(|n| n.message.contains("請在")));
    // T−15 分鐘（reloginLeadMin）才發系統通知
    tokio::time::sleep(Duration::from_millis((t - 15 * MIN - h.now() - 5000) as u64)).await;
    assert_eq!(toasts_containing(&h, "請重新登入。"), 0, "還沒到 T−15 分鐘");
    tokio::time::sleep(secs(10)).await;
    assert_eq!(toasts_containing(&h, "請重新登入。"), 1);
    assert_eq!(notices_of(&h, NoticeKind::ReloginNeeded).len(), 2);
    // T−90 秒預檢仍無授權 → skipped_needs_login，通知，不得靜默丟棄
    let done = h.wait_done(&job.id, secs(20 * 60)).await;
    assert_eq!(done.state, JobState::SkippedNeedsLogin);
    assert!(h.now() >= t - 90_000 - 1500 && h.now() <= t - 90_000 + 2500, "預檢時間點：now={} t={}", h.now(), t);
    assert!(h.log_events().contains(&"SKIPPED".to_string()));
    assert_eq!(notices_of(&h, NoticeKind::ReloginNeeded).len(), 3);
    assert_eq!(h.posts(&key), 0);
    assert_eq!(h.fake.count("GET", &format!("/{key}")), 0, "沒有授權就不打 API");
}

#[tokio::test(start_paused = true)]
async fn b3_message_says_relogin_now_when_the_earliest_time_already_passed() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", Some(300)).await;
    let job = h.core.arm_job(arm_req(&key, &[&acct], JobMode::AtTime, Some(T0 + 30 * MIN))).await.unwrap().remove(0);
    assert_eq!(job.state, JobState::WaitingLogin);
    assert!(job.message.unwrap().contains("請現在重新登入"));
}

#[tokio::test(start_paused = true)]
async fn b3_relogin_before_fire_time_returns_to_waiting_and_fires_exactly_at_t() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", Some(600)).await;
    let t = T0 + 90 * MIN;
    let job = h.core.arm_job(arm_req(&key, &[&acct], JobMode::AtTime, Some(t))).await.unwrap().remove(0);
    assert_eq!(job.state, JobState::WaitingLogin);
    tokio::time::sleep(Duration::from_millis((t - 14 * MIN - h.now()) as u64)).await;
    assert_eq!(toasts_containing(&h, "請重新登入。"), 1);
    // 使用者在 T−14 分鐘重新登入（新 token 活到 T+46 分鐘）
    h.relogin(&acct, "alice", None).await.unwrap();
    h.wait_job(&job.id, |j| j.state == JobState::Waiting, secs(5)).await;
    assert!(h.job(&job.id).relogin_after_ms.is_none());
    let done = h.wait_done(&job.id, secs(20 * 60)).await;
    assert_eq!(done.result.as_deref(), Some("WON"));
    // 預檢在 T−90s，第一次 POST 在 T + 安全偏移（FIRE_BIAS_MS）
    let gets: Vec<i64> = h.fake.requests().iter().filter(|r| r.req.method == "GET" && r.req.path.ends_with(&key)).map(|r| r.at_ms).collect();
    assert_eq!(gets.len(), 1);
    assert!((gets[0] - (t - 90_000)).abs() <= 1500, "預檢時間 {}", gets[0] - (t - 90_000));
    let posts = post_times(&h, &key);
    assert_eq!(posts.len(), 1);
    assert!((posts[0] - (t + FIRE_BIAS_MS)).abs() <= 5, "第一次 POST 應在 T+{FIRE_BIAS_MS}ms，差 {} ms", posts[0] - t - FIRE_BIAS_MS);
    let ev = h.log_events();
    let pos = |e: &str| ev.iter().position(|x| x == e).unwrap();
    assert!(pos("ARMED") < pos("PREFLIGHT") && pos("PREFLIGHT") < pos("FIRE") && pos("FIRE") < pos("RESULT_WON"));
}

#[tokio::test(start_paused = true)]
async fn b3_valid_token_schedule_is_waiting_without_any_banner() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    let t = T0 + 30 * MIN;
    let job = h.core.arm_job(arm_req(&key, &[&acct], JobMode::AtTime, Some(t))).await.unwrap().remove(0);
    assert_eq!(job.state, JobState::Waiting);
    assert!(notices_of(&h, NoticeKind::ReloginNeeded).is_empty());
    let done = h.wait_done(&job.id, secs(40 * 60)).await;
    assert_eq!(done.state, JobState::Done);
    assert!((post_times(&h, &key)[0] - (t + FIRE_BIAS_MS)).abs() <= 5);
    assert!(notices_of(&h, NoticeKind::ReloginNeeded).is_empty());
}

#[tokio::test(start_paused = true)]
async fn preflight_401_for_scheduled_job_skips_and_notifies() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    let t = T0 + 10 * MIN;
    let job = h.core.arm_job(arm_req(&key, &[&acct], JobMode::AtTime, Some(t))).await.unwrap().remove(0);
    tokio::time::sleep(secs(60)).await;
    h.fake.revoke_user_tokens("alice"); // 伺服器端讓 token 失效，本機不知道
    let done = h.wait_done(&job.id, secs(20 * 60)).await;
    assert_eq!(done.state, JobState::SkippedNeedsLogin);
    assert_eq!(h.account(&acct).status, AccountStatus::NeedsLogin);
    assert_eq!(h.posts(&key), 0);
    assert!(!notices_of(&h, NoticeKind::ReloginNeeded).is_empty());
}

#[tokio::test(start_paused = true)]
async fn preflight_transient_failure_is_retried_before_fire_time() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_get(&key, vec![Step::status(503), Step::status(503)]);
    let t = T0 + 5 * MIN;
    let job = h.core.arm_job(arm_req(&key, &[&acct], JobMode::AtTime, Some(t))).await.unwrap().remove(0);
    let done = h.wait_done(&job.id, secs(10 * 60)).await;
    assert_eq!(done.result.as_deref(), Some("WON"));
    assert_eq!(h.fake.count("GET", &format!("/{key}")), 3);
    assert!((post_times(&h, &key)[0] - (t + FIRE_BIAS_MS)).abs() <= 5);
    assert_eq!(h.sink.logs().iter().filter(|l| l.event == "PREFLIGHT" && l.level == LogLevel::Warn).count(), 2);
}

// ═══ B9：活動時間 ═════════════════════════════════════════════════════════════════

#[tokio::test(start_paused = true)]
async fn b9_campaign_time_rules() {
    let h = Harness::virtual_time();
    h.start();
    let cs = demo::seed(&h.fake, h.now());
    h.core.set_source("funbox").unwrap();
    h.core.refresh_catalog_and_resolve().await.unwrap();
    let acct = h.login("alice", None).await;
    let now = h.now();
    // 已結束（index 3）：拒絕並說明
    let e = h.core.arm_job(arm_req(&cs[3].key, &[&acct], JobMode::Now, None)).await.unwrap_err();
    assert_eq!(e.code, "campaign_ended");
    assert!(e.message.contains("結束"));
    let e = h.core.arm_job(arm_req(&cs[3].key, &[&acct], JobMode::AtStart, None)).await.unwrap_err();
    assert_eq!(e.code, "campaign_ended");
    // 指定時間早於開始 → 拒絕；晚於結束 → 拒絕
    let c1 = &cs[0];
    let e = h.core.arm_job(arm_req(&c1.key, &[&acct], JobMode::AtTime, Some(now + MIN))).await.unwrap_err();
    assert_eq!(e.code, "fire_before_start");
    let e = h.core.arm_job(arm_req(&c1.key, &[&acct], JobMode::AtTime, Some(c1.end_ms + MIN))).await.unwrap_err();
    assert_eq!(e.code, "fire_after_end");
    let e = h.core.arm_job(arm_req(&c1.key, &[&acct], JobMode::AtTime, None)).await.unwrap_err();
    assert_eq!(e.code, "invalid_request");
    let e = h.core.arm_job(arm_req(&c1.key, &[&acct], JobMode::AtTime, Some(now - 10 * MIN))).await.unwrap_err();
    assert_eq!(e.code, "fire_in_past");
    // 自訂活動沒有開始時間 → at_start 不可用
    let custom = h.add_campaign(99);
    let e = h.core.arm_job(arm_req(&custom, &[&acct], JobMode::AtStart, None)).await.unwrap_err();
    assert_eq!(e.code, "no_start_time");
    // at_start：開火時間 = 活動開始時間，開始前不抽
    let job = h.core.arm_job(arm_req(&c1.key, &[&acct], JobMode::AtStart, None)).await.unwrap().remove(0);
    assert_eq!(job.fire_at_ms, c1.start_ms.unwrap());
    tokio::time::sleep(secs(60)).await;
    assert_eq!(h.posts(&c1.key), 0, "開始前不抽");
    let done = h.wait_done(&job.id, secs(300)).await;
    assert_eq!(done.result.as_deref(), Some("WON"));
    assert!((post_times(&h, &c1.key)[0] - (c1.start_ms.unwrap() + FIRE_BIAS_MS)).abs() <= 5);
    // 立即抽可以在開始前抽（index 1 還沒開始）
    let c2 = &cs[1];
    let job = h.core.arm_job(arm_req(&c2.key, &[&acct], JobMode::Now, None)).await.unwrap().remove(0);
    let done = h.wait_done(&job.id, secs(60)).await;
    assert_eq!(done.result.as_deref(), Some("WON"));
    assert!(h.now() < c2.start_ms.unwrap(), "「立即抽」覆寫開始時間");
}

// ═══ 並行與依序 ═══════════════════════════════════════════════════════════════════

#[tokio::test(start_paused = true)]
async fn accounts_are_unlimited_in_windows() {
    let h = Harness::virtual_time();
    h.start();
    for i in 0..9 {
        h.fake.add_user(&format!("u{i}"), &format!("使用者{i}"));
        h.login(&format!("u{i}"), None).await;
    }
    let st = h.core.app_state();
    assert_eq!(st.accounts.len(), 9);
    assert_eq!(st.max_accounts, None);
}

#[tokio::test(start_paused = true)]
async fn same_campaign_different_accounts_run_in_parallel_up_to_five() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let mut accts = vec![];
    for i in 0..6 {
        h.fake.add_user(&format!("p{i}"), &format!("P{i}"));
        accts.push(h.login(&format!("p{i}"), None).await);
    }
    // 每個 POST 要 1 秒：並行上限 5 → 第 6 個要等下一波
    h.fake.script_draw("*", Step::won().delay(1000).repeat(6));
    // 預檢 GET 不受影響
    let ids: Vec<&str> = accts.iter().map(|s| s.as_str()).collect();
    let t0 = h.now();
    let jobs = h.core.arm_job(arm_req(&key, &ids, JobMode::Now, None)).await.unwrap();
    assert_eq!(jobs.len(), 6);
    for j in &jobs {
        let d = h.wait_done(&j.id, secs(30)).await;
        assert_eq!(d.result.as_deref(), Some("WON"));
    }
    let elapsed = h.now() - t0;
    eprintln!("post times: {:?}", post_times(&h, &key).iter().map(|t| t - t0).collect::<Vec<_>>());
    assert!((2000..2400).contains(&elapsed), "6 個帳號、上限 5 並行 → 兩波，約 2 秒，實際 {elapsed} ms");
    assert_eq!(h.posts(&key), 6);
}

#[tokio::test(start_paused = true)]
async fn same_account_multiple_campaigns_run_sequentially() {
    let h = Harness::virtual_time();
    h.start();
    let (k1, k2) = (h.add_campaign(1), h.add_campaign(2));
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&k1, vec![Step::won().delay(2000)]);
    let j1 = arm_now(&h, &k1, &acct).await;
    let j2 = arm_now(&h, &k2, &acct).await;
    h.wait_done(&j1.id, secs(30)).await;
    h.wait_done(&j2.id, secs(30)).await;
    let (t1, t2) = (post_times(&h, &k1)[0], post_times(&h, &k2)[0]);
    assert!(t2 >= t1 + 2000, "同一帳號依序：第二個活動的 POST 要在第一個完成之後（{t1} → {t2}）");
}

// ═══ 時鐘校正 ═════════════════════════════════════════════════════════════════════

#[tokio::test(start_paused = true)]
async fn clock_skew_is_estimated_from_date_header_and_warned_over_2s() {
    let h = Harness::virtual_time();
    h.start();
    h.fake.set_skew_ms(5000); // 伺服器比本機快 5 秒
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    let off = h.core.clock_offset_ms();
    assert!((5000..=6000).contains(&off), "offset={off}（Date 只有秒精度，取中點 +500ms）");
    tokio::time::sleep(secs(2)).await;
    let st = h.core.app_state();
    assert!(st.clock_skew_warning);
    assert_eq!(st.clock_offset_ms, off);
    assert!(h.log_events().contains(&"CLOCK_SKEW".to_string()));
    assert_eq!(notices_of(&h, NoticeKind::ClockSkew).len(), 1);
    // 授權剩餘時間用校正後的時間：token 以伺服器時間發出，剩餘應接近 3600 秒（而不是被 5 秒偏差吃掉或多算）
    let rem = h.account(&acct).remaining_sec.unwrap();
    assert!((3595..=3600).contains(&rem), "remaining={rem}");
    // 排程以校正後時間開火：伺服器時間 T → 本機（fake 時鐘）約 T−5s
    let t_server = h.fake.server_now_ms() + 10 * MIN;
    let job = h.core.arm_job(arm_req(&key, &[&acct], JobMode::AtTime, Some(t_server))).await.unwrap().remove(0);
    h.wait_done(&job.id, secs(15 * 60)).await;
    let at = post_times(&h, &key)[0]; // fake 的時鐘 = 本機時鐘（未加偏差）
    let shot = at + 5000; // 換成伺服器時間
    assert!((shot - t_server).abs() <= 1000, "以伺服器時間計，POST 與 T 差 {} ms", shot - t_server);
}

#[tokio::test(start_paused = true)]
async fn no_skew_warning_when_clock_is_accurate() {
    let h = Harness::virtual_time();
    h.start();
    let _ = h.login("alice", None).await;
    tokio::time::sleep(secs(2)).await;
    assert!(!h.core.app_state().clock_skew_warning);
    assert!(!h.log_events().contains(&"CLOCK_SKEW".to_string()));
    assert!(h.core.clock_offset_ms().abs() <= 1000);
}

// ═══ 持久化與恢復 ═════════════════════════════════════════════════════════════════

#[tokio::test(start_paused = true)]
async fn schedule_survives_restart_and_fires_on_time() {
    let mut h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    let t = T0 + 10 * MIN;
    let job = h.core.arm_job(arm_req(&key, &[&acct], JobMode::AtTime, Some(t))).await.unwrap().remove(0);
    tokio::time::sleep(secs(60)).await;
    h.restart();
    let j = h.job(&job.id);
    assert_eq!(j.state, JobState::Waiting, "重啟後任務仍在");
    assert_eq!(j.fire_at_ms, t);
    assert!(h.log_events().contains(&"RESUMED".to_string()));
    let done = h.wait_done(&job.id, secs(15 * 60)).await;
    assert_eq!(done.result.as_deref(), Some("WON"));
    assert!((post_times(&h, &key)[0] - (t + FIRE_BIAS_MS)).abs() <= 5);
    assert_eq!(h.posts(&key), 1);
}

#[tokio::test(start_paused = true)]
async fn restart_after_fire_time_resumes_only_while_campaign_still_open() {
    let mut h = Harness::virtual_time();
    h.start();
    let cs = demo::seed(&h.fake, h.now());
    h.core.refresh_catalog_and_resolve().await.unwrap();
    let acct = h.login("alice", None).await;
    let c = &cs[0]; // 3 分鐘後開始、2 小時後結束
    let job = h.core.arm_job(arm_req(&c.key, &[&acct], JobMode::AtStart, None)).await.unwrap().remove(0);
    h.core.shutdown(); // App 關閉
    tokio::time::sleep(secs(10 * 60)).await; // 關著期間錯過了 T
    h.restart();
    let done = h.wait_done(&job.id, secs(120)).await;
    assert_eq!(done.state, JobState::Done, "活動仍在期間內 → 補開火");
    assert!(h.sink.logs().iter().any(|l| l.event == "RESUMED" && l.message.contains("補開火")));
    assert_eq!(h.posts(&c.key), 1);
}

#[tokio::test(start_paused = true)]
async fn restart_after_campaign_ended_does_not_fire() {
    let mut h = Harness::virtual_time();
    h.start();
    let cs = demo::seed(&h.fake, h.now());
    h.core.refresh_catalog_and_resolve().await.unwrap();
    let acct = h.login("alice", Some(36000)).await;
    let c = &cs[0];
    let job = h.core.arm_job(arm_req(&c.key, &[&acct], JobMode::AtStart, None)).await.unwrap().remove(0);
    h.core.shutdown();
    tokio::time::sleep(Duration::from_millis((c.end_ms - h.now() + MIN) as u64)).await;
    h.restart();
    let done = h.wait_done(&job.id, secs(30)).await;
    assert_eq!(done.state, JobState::GaveUp);
    assert_eq!(h.posts(&c.key), 0);
}

#[tokio::test(start_paused = true)]
async fn restart_in_the_middle_of_retries_checks_status_first_and_keeps_attempt_count() {
    let mut h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, Step::status(503).repeat(4));
    let job = arm_now(&h, &key, &acct).await;
    h.wait_job(&job.id, |j| j.attempt >= 3, secs(30)).await;
    h.restart();
    let done = h.wait_done(&job.id, secs(60)).await;
    assert_eq!(done.state, JobState::Done);
    assert!(done.attempt >= 4);
    // 重啟後的第一次嘗試先 GET 狀態
    assert!(h.sink.logs().iter().any(|l| l.event == "ATTEMPT" && l.message.contains("先查詢狀態")));
}

#[tokio::test(start_paused = true)]
async fn paused_job_survives_restart_and_resumes_after_login() {
    let mut h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, vec![Step::status(401)]);
    let job = arm_now(&h, &key, &acct).await;
    h.wait_job(&job.id, |j| j.state == JobState::PausedLogin, secs(30)).await;
    h.restart();
    assert_eq!(h.job(&job.id).state, JobState::PausedLogin);
    h.relogin(&acct, "alice", None).await.unwrap();
    assert_eq!(h.wait_done(&job.id, secs(30)).await.result.as_deref(), Some("WON"));
}

// ═══ 任務管理 ═════════════════════════════════════════════════════════════════════

#[tokio::test(start_paused = true)]
async fn cancel_job_and_duplicates_and_now_requires_login() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    let t = T0 + 30 * MIN;
    let job = h.core.arm_job(arm_req(&key, &[&acct], JobMode::AtTime, Some(t))).await.unwrap().remove(0);
    // 同一帳號同一活動不能重複排程
    assert_eq!(h.core.arm_job(arm_req(&key, &[&acct], JobMode::Now, None)).await.unwrap_err().code, "duplicate_job");
    assert!(h.sleep_guard.is_preventing(), "排程中要阻止系統睡眠");
    h.core.cancel_job(&job.id).unwrap();
    assert_eq!(h.job(&job.id).state, JobState::Cancelled);
    assert_eq!(h.core.cancel_job(&job.id).unwrap_err().code, "job_finished");
    assert_eq!(h.core.cancel_job("nope").unwrap_err().code, "job_not_found");
    tokio::time::sleep(secs(40 * 60)).await;
    assert_eq!(h.posts(&key), 0, "取消後不得開火");
    assert!(!h.sleep_guard.is_preventing(), "沒有進行中的任務就放開睡眠");
    // 授權失效的帳號不能用「立即抽」
    h.fake.revoke_user_tokens("alice");
    h.core.debug_expire_account(&acct);
    assert_eq!(h.core.arm_job(arm_req(&key, &[&acct], JobMode::Now, None)).await.unwrap_err().code, "needs_login");
    assert_eq!(h.core.arm_job(arm_req(&key, &[], JobMode::Now, None)).await.unwrap_err().code, "no_accounts");
    assert_eq!(h.core.arm_job(arm_req(&key, &["zzz"], JobMode::Now, None)).await.unwrap_err().code, "account_not_found");
    assert_eq!(h.core.arm_job(arm_req("bad key!", &[&acct], JobMode::Now, None)).await.unwrap_err().code, "campaign_not_found");
}

#[tokio::test(start_paused = true)]
async fn confirmed_results_are_never_overwritten_but_errors_are() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    // 先失敗（ERROR），再成功 → 覆寫為 WON
    h.fake.script_draw(&key, vec![Step::status(403)]);
    let j1 = arm_now(&h, &key, &acct).await;
    assert_eq!(h.wait_done(&j1.id, secs(30)).await.state, JobState::GaveUp);
    let camp = |h: &Harness| h.core.app_state().campaigns.into_iter().find(|c| c.key == key).unwrap();
    assert_eq!(camp(&h).my_status, None, "ERROR 不算結果");
    let j2 = arm_now(&h, &key, &acct).await;
    assert_eq!(h.wait_done(&j2.id, secs(30)).await.result.as_deref(), Some("WON"));
    assert_eq!(camp(&h).my_status, Some(MyStatus::Won));
    // 伺服器端之後被改成 LOST（不該發生，但紀錄不得被覆寫）
    h.fake.set_user_status("alice", &key, "LOST");
    let j3 = arm_now(&h, &key, &acct).await;
    assert_eq!(h.wait_done(&j3.id, secs(30)).await.result.as_deref(), Some("ALREADY:LOST"));
    assert_eq!(camp(&h).my_status, Some(MyStatus::Won), "確定結果不被覆寫");
    // 重啟後仍在
    let mut h = h;
    h.restart();
    assert_eq!(camp(&h).my_status, Some(MyStatus::Won));
}

#[tokio::test(start_paused = true)]
async fn notifications_disabled_suppresses_toasts_but_keeps_banners() {
    let h = Harness::virtual_time();
    h.start();
    h.core.set_settings(json!({"notificationsEnabled": false})).unwrap();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, Step::status(503).repeat(50));
    h.core.set_settings(json!({"retryMaxAttempts": 2})).unwrap();
    let job = arm_now(&h, &key, &acct).await;
    h.wait_done(&job.id, secs(30)).await;
    assert_eq!(notices_of(&h, NoticeKind::GaveUp).len(), 1, "畫面橫幅仍在");
    assert!(h.notifier.all().is_empty(), "系統通知全部關閉");
}

// ═══ 登入流程 ═════════════════════════════════════════════════════════════════════

#[tokio::test(start_paused = true)]
async fn login_failure_paths() {
    let h = Harness::virtual_time();
    h.start();
    // 另一個登入正在進行
    let l1 = h.core.add_account_start().await.unwrap();
    assert_eq!(h.core.add_account_start().await.unwrap_err().code, "login_in_progress");
    // state 不符 → 拒絕
    let req = h.launcher.last().unwrap();
    let cb = h.fake.callback_url("alice", &req.url, None).unwrap().replace("state=", "state=X");
    assert!(h.core.handle_login_redirect(&l1, &cb));
    let ev = h.sink.login_events();
    assert_eq!(ev.last().unwrap().phase, LoginPhase::Fail);
    assert!(ev.last().unwrap().message.as_ref().unwrap().contains("state"));
    assert!(h.core.app_state().accounts.is_empty());
    assert!(h.launcher.closed.lock().unwrap().contains(&l1));
    // 已結束的登入 id 再導覽 → 不處理
    assert!(!h.core.handle_login_redirect(&l1, &cb));
    // 使用者在 LINE 同意頁拒絕
    let l2 = h.core.add_account_start().await.unwrap();
    assert!(h.core.handle_login_redirect(&l2, &format!("{}&error=access_denied&state=abc", linedraw_core::protocol::REDIRECT_URI)));
    assert_eq!(h.sink.login_events().last().unwrap().phase, LoginPhase::Fail);
    // token 端點 503
    let l3 = h.core.add_account_start().await.unwrap();
    let req = h.launcher.last().unwrap();
    h.fake.script_token(vec![Step::status(503)]);
    let cb = h.fake.callback_url("alice", &req.url, None).unwrap();
    assert!(h.core.handle_login_redirect(&l3, &cb));
    h.sink.wait_until(secs(5), |s| s.login_events().last().map(|e| e.phase == LoginPhase::Fail).unwrap_or(false) && s.login_events().len() >= 7).await;
    let last = h.sink.login_events().into_iter().last().unwrap();
    assert_eq!(last.phase, LoginPhase::Fail);
    assert!(last.message.unwrap().contains("503"));
    assert!(h.core.app_state().accounts.is_empty());
    // 使用者關掉視窗／取消
    let l4 = h.core.add_account_start().await.unwrap();
    h.core.login_window_closed(&l4);
    assert_eq!(h.sink.login_events().last().unwrap().phase, LoginPhase::Cancelled);
    let l5 = h.core.add_account_start().await.unwrap();
    h.core.cancel_login(&l5).unwrap();
    assert_eq!(h.core.cancel_login(&l5).unwrap_err().code, "login_not_found");
    // 開視窗失敗
    *h.launcher.fail_open.lock().unwrap() = Some("webview2 missing".into());
    assert_eq!(h.core.add_account_start().await.unwrap_err().code, "login_window_failed");
    assert!(h.count_log("LOGIN_FAIL") >= 4);
    // 沒留下任何孤兒資料夾
    let profiles = h.dir.path().join("data/profiles");
    assert_eq!(std::fs::read_dir(&profiles).map(|d| d.count()).unwrap_or(0), 0, "取消／失敗的新帳號不留空資料夾");
}

#[tokio::test(start_paused = true)]
async fn adding_the_same_line_account_twice_updates_instead_of_duplicating_and_each_account_has_its_own_profile_dir() {
    let h = Harness::virtual_time();
    h.start();
    let a1 = h.login("alice", None).await;
    h.fake.add_user_with_sub("alice2", "U00000000fakesubalice", "Alice（改名）"); // 與 alice 同一個 sub
    let a1b = h.login("alice2", None).await;
    assert_eq!(a1, a1b);
    let st = h.core.app_state();
    assert_eq!(st.accounts.len(), 1);
    assert_eq!(st.accounts[0].display_name, "Alice（改名）");
    assert!(h.sink.login_events().iter().any(|e| e.message.as_deref().map(|m| m.contains("已在清單中")).unwrap_or(false)));
    // 每帳號獨立的 WebView 資料夾
    let a2 = h.login("bob", None).await;
    let reqs = h.launcher.opened.lock().unwrap().clone();
    let dirs: std::collections::HashSet<_> = reqs.iter().filter(|r| r.profile_id == a2).map(|r| r.profile_dir.clone()).collect();
    assert_eq!(dirs.len(), 1);
    let d2 = dirs.into_iter().next().unwrap();
    let d1 = reqs.iter().find(|r| r.profile_id == a1).unwrap().profile_dir.clone();
    assert_ne!(d1, d2);
    assert!(d1.starts_with(h.dir.path().join("data/profiles")) && d2.starts_with(h.dir.path().join("data/profiles")));
    // 重新登入沿用同一個資料夾（LINE session 還在，常可一鍵完成）
    h.relogin(&a2, "bob", None).await.unwrap();
    assert_eq!(h.launcher.opened.lock().unwrap().last().unwrap().profile_dir, d2);
    // 移除帳號：任務取消、資料夾刪除
    let key = h.add_campaign(1);
    let job = h.core.arm_job(arm_req(&key, &[&a2], JobMode::AtTime, Some(T0 + 20 * MIN))).await.unwrap().remove(0);
    assert!(d2.exists());
    h.core.remove_account(&a2).unwrap();
    assert!(!d2.exists());
    assert_eq!(h.job(&job.id).state, JobState::Cancelled);
    assert_eq!(h.core.app_state().accounts.len(), 1);
    assert_eq!(h.core.remove_account(&a2).unwrap_err().code, "account_not_found");
}

// ═══ 清單來源 ═════════════════════════════════════════════════════════════════════

#[tokio::test(start_paused = true)]
async fn catalog_sources_sync_isolate_and_keep_last_list_on_failure() {
    let mut h = Harness::virtual_time();
    h.start();
    let cs = demo::seed(&h.fake, h.now());
    // Funbox
    h.core.set_source("funbox").unwrap();
    h.core.refresh_catalog_and_resolve().await.unwrap();
    let st = h.core.app_state();
    assert_eq!(st.campaigns.len(), cs.len());
    assert!(st.catalog.last_sync_ms.is_some() && st.catalog.error.is_none());
    assert!(st.campaigns.iter().all(|c| c.source == "funbox" && c.start_ms.is_some() && c.end_ms.is_some() && c.city.is_some()));
    assert_eq!(st.campaigns[0].key, cs[0].key);
    assert_eq!(st.sources.len(), 2);
    // 同步事件
    assert!(h.sink.count_events("catalog_changed") >= 2);
    // 抽一個，Funbox 清單看到 won
    let acct = h.login("alice", None).await;
    let j = arm_now(&h, &cs[2].key, &acct).await;
    h.wait_done(&j.id, secs(30)).await;
    let st = h.core.app_state();
    assert_eq!(st.campaigns.iter().find(|c| c.key == cs[2].key).unwrap().my_status, Some(MyStatus::Won));
    // 切到陀螺獵人：兩個來源的紀錄互相隔離
    h.core.set_source("beybladehunter").unwrap();
    assert!(h.core.app_state().campaigns.is_empty(), "尚未同步過的來源是空的");
    h.core.refresh_catalog_and_resolve().await.unwrap();
    let st = h.core.app_state();
    assert_eq!(st.campaigns.len(), cs.len());
    assert!(st.campaigns.iter().all(|c| c.source == "beybladehunter"));
    assert_eq!(st.campaigns.iter().find(|c| c.key == cs[2].key).unwrap().my_status, None, "另一個來源的結果不外洩");
    assert_eq!(h.core.get_settings().source, "beybladehunter");
    // 陀螺獵人 draws 為空陣列（目前真實狀況）是合法的
    h.fake.set_bh_json(r#"{"stores":[],"draws":[]}"#.into());
    h.core.refresh_catalog_and_resolve().await.unwrap();
    assert!(h.core.app_state().campaigns.is_empty());
    h.fake.set_bh_json(demo::beyblade_json(&cs));
    h.core.refresh_catalog_and_resolve().await.unwrap();
    // 來源失敗：保留上次清單，明確報錯
    h.fake.set_bh_json("<html>oops</html>".into());
    let err = h.core.refresh_catalog().await.unwrap_err();
    assert_eq!(err.code, "catalog_failed");
    let st = h.core.app_state();
    assert_eq!(st.campaigns.len(), cs.len(), "保留上次清單");
    assert!(st.catalog.error.as_ref().unwrap().message.contains("JSON"));
    assert!(!st.catalog.syncing);
    // 失敗不是靜默的：log 也有
    assert!(h.sink.logs().iter().any(|l| l.event == "CATALOG" && l.level == LogLevel::Error));
    // 選擇與清單快取在重啟後保留
    h.restart();
    let st = h.core.app_state();
    assert_eq!(st.settings.source, "beybladehunter");
    assert_eq!(st.campaigns.len(), cs.len());
    h.core.set_source("funbox").unwrap();
    assert_eq!(h.core.app_state().campaigns.iter().find(|c| c.key == cs[2].key).unwrap().my_status, Some(MyStatus::Won));
}

#[tokio::test(start_paused = true)]
async fn manual_custom_campaign_by_key_link_and_short_url() {
    let h = Harness::virtual_time();
    h.start();
    let key = demo::mock_key(7);
    h.fake.add_campaign(&key, "手動新增的活動");
    let c = h.core.add_custom_campaign(&key).await.unwrap();
    assert_eq!((c.key.as_str(), c.source.as_str()), (key.as_str(), "custom"));
    // 同一個 key 以直鏈／短網址再加 → 不重複
    let c2 = h.core.add_custom_campaign(&demo::liff_url(&key)).await.unwrap();
    assert_eq!(c2.key, key);
    h.fake.add_short_link("m7", &demo::liff_url(&key));
    let c3 = h.core.add_custom_campaign("http://127.0.0.1:9/s/m7").await.unwrap();
    assert_eq!(c3.key, key);
    assert_eq!(h.core.app_state().campaigns.iter().filter(|c| c.key == key).count(), 1);
    assert_eq!(h.core.add_custom_campaign("hello").await.unwrap_err().code, "invalid_input");
    // 自訂活動在兩個來源都看得到
    h.core.set_source("beybladehunter").unwrap();
    assert!(h.core.app_state().campaigns.iter().any(|c| c.key == key));
    // 預檢取得標題後更新名稱
    let acct = h.login("alice", None).await;
    let j = arm_now(&h, &key, &acct).await;
    h.wait_done(&j.id, secs(30)).await;
    assert_eq!(h.core.app_state().campaigns.iter().find(|c| c.key == key).unwrap().title, "手動新增的活動");
}

// ═══ log ═════════════════════════════════════════════════════════════════════════

#[tokio::test(start_paused = true)]
async fn no_token_code_or_verifier_leaks_into_logs_events_exports_or_files() {
    let h = Harness::virtual_time();
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, vec![Step::status(503), Step::status(503), Step::won()]);
    let job = arm_now(&h, &key, &acct).await;
    h.wait_done(&job.id, secs(30)).await;
    let tokens = h.seen_tokens();
    assert!(!tokens.is_empty());
    let token_req = h.fake.requests().into_iter().find(|r| r.req.path.ends_with("/token")).unwrap();
    let form: std::collections::HashMap<String, String> = url::form_urlencoded::parse(&token_req.req.body).into_owned().collect();
    let mut secrets = tokens.clone();
    secrets.push(form["code"].clone());
    secrets.push(form["code_verifier"].clone());
    let log_text = h.all_log_text();
    let events_json = serde_json::to_string(&h.sink.events().iter().map(|e| e.payload()).collect::<Vec<_>>()).unwrap();
    let exported = {
        let r = h.core.export_logs().unwrap();
        assert!(r.entries > 5 && r.filename.starts_with("linedraw-log-"));
        std::fs::read_to_string(r.path).unwrap()
    };
    let mut disk = String::new();
    fn walk(p: &std::path::Path, out: &mut String) {
        for e in std::fs::read_dir(p).unwrap().flatten() {
            let path = e.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().map(|x| x != "key").unwrap_or(true) {
                out.push_str(&String::from_utf8_lossy(&std::fs::read(&path).unwrap()));
            }
        }
    }
    walk(h.dir.path(), &mut disk);
    for s in &secrets {
        for (name, hay) in [("log", &log_text), ("events", &events_json), ("export", &exported), ("disk", &disk)] {
            assert!(!hay.contains(s.as_str()), "{name} 含有機密：{}…", &s[..8]);
        }
    }
    // 即使有人把 token 塞進訊息，logger 也會遮罩
    let t = &tokens[0];
    let masked = linedraw_core::logbuf::mask_secrets(&format!("Authorization: Bearer {t} id_token={t}"));
    assert!(!masked.contains(t.as_str()) && masked.contains("eyJhbG…"), "{masked}");
}
