//! 端對端：真實 reqwest ↔ 本機 TCP 假伺服器（模擬 LINE token 端點與優惠券 API），真實時間。
//! 與 flows.rs 的差別：這裡走真的 socket、真的 HTTP 編碼（Content-Length: 0、Date 標頭、逾時、斷線）。

mod support;

use linedraw_core::core::{ArmRequest, FIRE_BIAS_MS};
use linedraw_core::model::*;
use linedraw_core::testing::demo;
use linedraw_core::testing::Step;
use std::time::Duration;
use support::{Harness, Opts};

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}
fn now_req(key: &str, acct: &str) -> ArmRequest {
    ArmRequest { campaign_key: key.into(), account_ids: vec![acct.into()], mode: JobMode::Now, fire_at_ms: None }
}
fn fast() -> Opts {
    Opts { request_timeout: Duration::from_millis(500), retry_interval_override: Some(Duration::from_millis(120)), ..Default::default() }
}

#[tokio::test]
async fn e2e_login_page_login_then_draw_with_503_retries() {
    let h = Harness::real_tcp(fast()).await;
    h.start();
    let key = h.add_campaign(1);
    // 授權頁真的是 HTML，選帳號連結會 302 到 redirect_uri（reqwest 不跟隨）
    let login_id = h.core.add_account_start().await.unwrap();
    let req = h.launcher.last().unwrap();
    assert!(req.url.starts_with(&format!("{}/oauth2/v2.1/authorize?", h.server.as_ref().unwrap().base())));
    let page = reqwest::get(&req.url).await.unwrap();
    assert_eq!(page.status(), 200);
    let html = page.text().await.unwrap();
    assert!(html.contains("假 LINE 登入") && html.contains("Alice"), "{html}");
    let pick = html.split("href=\"").nth(1).unwrap().split('"').next().unwrap().replace("&amp;", "&");
    let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
    let r = client.get(format!("{}{}", h.server.as_ref().unwrap().base(), pick)).send().await.unwrap();
    assert_eq!(r.status(), 302);
    let loc = r.headers()["location"].to_str().unwrap().to_string();
    assert!(loc.starts_with("https://coupon.line-apps.com/liff/") && loc.contains("code="));
    // 殼端攔到導回網址 → 核心換 token
    assert!(h.core.handle_login_redirect(&login_id, &loc));
    assert!(h.sink.wait_until(secs(10), |s| s.login_events().iter().any(|e| e.phase == LoginPhase::Ok)).await);
    let acct = h.core.app_state().accounts[0].id.clone();
    assert_eq!(h.core.app_state().accounts[0].status, AccountStatus::Active);

    // 503 ×2 → 200 WON；Content-Length: 0 的 POST 能通過嚴格的 411 檢查
    h.fake.script_draw(&key, vec![Step::status(503), Step::status(503), Step::won()]);
    let job = h.core.arm_job(now_req(&key, &acct)).await.unwrap().remove(0);
    let done = h.wait_done(&job.id, secs(20)).await;
    assert_eq!((done.state, done.result.as_deref(), done.attempt), (JobState::Done, Some("WON"), 3));
    let posts: Vec<_> = h.fake.requests().into_iter().filter(|r| r.req.method == "POST" && r.req.path.ends_with("/draw")).collect();
    assert_eq!(posts.len(), 3);
    assert!(posts.iter().all(|p| p.req.has_content_length && p.req.body.is_empty() && p.req.header("content-length") == Some("0")));
    assert!(posts.iter().all(|p| p.req.header("authorization").unwrap().starts_with("Bearer eyJ") && p.req.header("accept") == Some("application/json")));
    // token 端點收到的 7 個欄位（假伺服器已嚴格驗證，這裡再確認有收到）
    assert_eq!(h.fake.count("POST", "/oauth2/v2.1/token"), 1);
    let tok = h.fake.requests().into_iter().find(|r| r.req.path.ends_with("/token")).unwrap();
    assert_eq!(tok.req.header("content-type"), Some("application/x-www-form-urlencoded;charset=UTF-8"));
}

#[tokio::test]
async fn e2e_request_timeout_then_status_check_then_resend() {
    let h = Harness::real_tcp(fast()).await;
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, vec![Step::hang(), Step::won()]);
    let job = h.core.arm_job(now_req(&key, &acct)).await.unwrap().remove(0);
    let done = h.wait_done(&job.id, secs(20)).await;
    assert_eq!((done.state, done.attempt), (JobState::Done, 2));
    assert_eq!(h.posts(&key), 2);
    assert!(h.sink.logs().iter().any(|l| l.message.contains("連線逾時")), "逾時有記錄");
    assert!(h.sink.logs().iter().any(|l| l.message.contains("尚未有結果，繼續送出")));
}

#[tokio::test]
async fn e2e_connection_dropped_after_server_processed_does_not_double_draw() {
    let h = Harness::real_tcp(fast()).await;
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, vec![Step::process_then_drop("WON")]);
    let job = h.core.arm_job(now_req(&key, &acct)).await.unwrap().remove(0);
    let done = h.wait_done(&job.id, secs(20)).await;
    assert_eq!(done.result.as_deref(), Some("ALREADY:WON"));
    assert_eq!(h.posts(&key), 1);
}

#[tokio::test]
async fn e2e_server_401_pauses_and_relogin_continues() {
    let h = Harness::real_tcp(fast()).await;
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    h.fake.script_draw(&key, vec![Step::status(503)]);
    let job = h.core.arm_job(now_req(&key, &acct)).await.unwrap().remove(0);
    // 第一次 503 之後伺服器讓 token 失效
    h.wait_job(&job.id, |j| j.attempt >= 1, secs(5)).await;
    h.fake.revoke_user_tokens("alice");
    let paused = h.wait_job(&job.id, |j| j.state == JobState::PausedLogin, secs(10)).await;
    assert!(paused.attempt >= 1);
    assert_eq!(h.account(&acct).status, AccountStatus::NeedsLogin);
    let n = h.posts(&key);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(h.posts(&key), n, "暫停期間不送請求");
    h.relogin(&acct, "alice", None).await.unwrap();
    let done = h.wait_done(&job.id, secs(10)).await;
    assert_eq!(done.result.as_deref(), Some("WON"));
}

#[tokio::test]
async fn e2e_catalog_over_real_http_and_short_link_chain() {
    let h = Harness::real_tcp(fast()).await;
    h.start();
    let cs = demo::seed(&h.fake, h.now());
    h.core.refresh_catalog_and_resolve().await.unwrap();
    assert_eq!(h.core.app_state().campaigns.len(), cs.len());
    // 短網址轉址鏈（真 socket 的 301）
    let base = h.server.as_ref().unwrap().base();
    h.fake.add_short_link("zz", &demo::liff_url(&demo::mock_key(42)));
    let c = h.core.add_custom_campaign(&format!("{base}/s/zz")).await.unwrap();
    assert_eq!(c.key, demo::mock_key(42));
}

#[tokio::test]
async fn e2e_clock_skew_from_real_date_header() {
    let h = Harness::real_tcp(fast()).await;
    h.start();
    h.fake.set_skew_ms(4000);
    let _ = h.login("alice", None).await;
    let off = h.core.clock_offset_ms();
    assert!((3000..=5100).contains(&off), "offset={off}");
    tokio::time::sleep(Duration::from_millis(1300)).await;
    assert!(h.core.app_state().clock_skew_warning);
    assert!(h.log_events().contains(&"CLOCK_SKEW".to_string()));
}

#[tokio::test]
async fn e2e_scheduled_first_post_lands_on_t_plus_fire_bias() {
    let h = Harness::real_tcp(Opts { preflight_lead_ms: Some(1500), ..fast() }).await;
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    // 兩個帳號同時，更貼近真實
    h.fake.add_user("bob2", "Bob2");
    let acct2 = h.login("bob2", None).await;
    let t = h.now() + 3000;
    let jobs = h
        .core
        .arm_job(ArmRequest { campaign_key: key.clone(), account_ids: vec![acct, acct2], mode: JobMode::AtTime, fire_at_ms: Some(t) })
        .await
        .unwrap();
    for j in &jobs {
        let d = h.wait_done(&j.id, secs(15)).await;
        assert_eq!(d.state, JobState::Done);
    }
    let posts: Vec<i64> = h.fake.requests().iter().filter(|r| r.req.method == "POST" && r.req.path.ends_with("/draw")).map(|r| r.at_ms).collect();
    assert_eq!(posts.len(), 2);
    for p in &posts {
        let d = p - t;
        eprintln!("REAL-TIME first POST landed at T{d:+} ms");
        // 安全偏移：第一次 POST 在 T + FIRE_BIAS_MS（500ms）送出，絕不會比 T 早
        assert!((FIRE_BIAS_MS..=FIRE_BIAS_MS + 60).contains(&d), "第一次 POST 應在 T+{FIRE_BIAS_MS}ms（允許 0~60ms 網路與排程延遲），差 {d} ms");
    }
    // 預檢在 T−1.5s（測試把 90 秒縮短成 1.5 秒）
    let gets: Vec<i64> = h.fake.requests().iter().filter(|r| r.req.method == "GET" && r.req.path.ends_with(&key)).map(|r| r.at_ms).collect();
    assert_eq!(gets.len(), 2);
    for g in gets {
        assert!(((t - 1500)..(t - 1500 + 200)).contains(&g), "預檢 GET 時間 T{:+}", g - t);
    }
}

#[tokio::test]
async fn e2e_log_file_is_written_with_milliseconds_and_masked() {
    let h = Harness::real_tcp(Opts { write_logs: true, ..fast() }).await;
    h.start();
    let key = h.add_campaign(1);
    let acct = h.login("alice", None).await;
    let job = h.core.arm_job(now_req(&key, &acct)).await.unwrap().remove(0);
    h.wait_done(&job.id, secs(10)).await;
    let dir = h.dir.path().join("logs");
    let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
    assert_eq!(files.len(), 1);
    let name = files[0].file_name().to_string_lossy().into_owned();
    assert!(regex_like_date_log(&name), "檔名應為 yyyy-MM-dd.log：{name}");
    let text = std::fs::read_to_string(files[0].path()).unwrap();
    assert!(text.contains("LOGIN_OK") && text.contains("RESULT_WON") && text.contains("ARMED"));
    // 每行 `yyyy-MM-dd HH:mm:ss.SSS`
    assert!(text.lines().all(|l| l.len() > 24 && &l[4..5] == "-" && &l[19..20] == "."), "{text}");
    for t in h.seen_tokens() {
        assert!(!text.contains(&t));
    }
}

fn regex_like_date_log(n: &str) -> bool {
    let b = n.as_bytes();
    n.len() == 14 && n.ends_with(".log") && b[4] == b'-' && b[7] == b'-' && b[..4].iter().all(|c| c.is_ascii_digit())
}
