#![allow(dead_code)]
//! 測試共用：組一個完整的 Core（假 LINE＋事件收集），可用虛擬時鐘（記憶體內假 HTTP）或真 TCP（reqwest＋本機假伺服器）。

use linedraw_core::clock::{Clock, SystemClock, VirtualClock};
use linedraw_core::core::{Core, CoreConfig, CoreDeps};
use linedraw_core::http::{HttpClient, ReqwestClient};
use linedraw_core::model::*;
use linedraw_core::protocol::Urls;
use linedraw_core::testing::{CollectingSink, FakeLauncher, FakeLine, FakeLineHttp, FakeServer, RecordingNotifier};
// FileKeyBox 只存在於非 Windows；用 default_secret_box 讓兩個平台都能編譯（Windows 上走真實 DPAPI）
use linedraw_platform::{default_secret_box, RecordingSleepGuard, SecretBox, SleepGuard};
use std::sync::Arc;
use std::time::Duration;

/// 2026-12-12 12:00:00 UTC
pub const T0: i64 = 1_796_990_400_000;

pub struct Harness {
    pub core: Core,
    pub sink: Arc<CollectingSink>,
    pub notifier: Arc<RecordingNotifier>,
    pub launcher: Arc<FakeLauncher>,
    pub fake: Arc<FakeLine>,
    pub clock: Arc<dyn Clock>,
    pub sleep_guard: Arc<RecordingSleepGuard>,
    pub dir: tempfile::TempDir,
    pub server: Option<FakeServer>,
    http: Arc<dyn HttpClient>,
    cfg: CoreConfig,
}

pub struct Opts {
    pub request_timeout: Duration,
    pub retry_interval_override: Option<Duration>,
    pub write_logs: bool,
    pub preflight_lead_ms: Option<i64>,
    /// 預設關閉：其他測試不想被 10 個測試活動干擾。要測預設活動時設 true。
    pub seed_tests: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Opts { request_timeout: Duration::from_secs(15), retry_interval_override: None, write_logs: false, preflight_lead_ms: None, seed_tests: false }
    }
}

impl Harness {
    /// 虛擬時間：必須搭配 `#[tokio::test(start_paused = true)]`
    pub fn virtual_time() -> Harness {
        Self::virtual_with(Opts::default())
    }

    pub fn virtual_with(o: Opts) -> Harness {
        let clock: Arc<dyn Clock> = VirtualClock::new(T0);
        let fake = FakeLine::new(clock.clone());
        fake.add_user("alice", "Alice");
        fake.add_user("bob", "Bob");
        let http: Arc<dyn HttpClient> = FakeLineHttp::new(fake.clone());
        let mut urls = Urls::default();
        urls.authorize = "http://fake.line/oauth2/v2.1/authorize".into();
        urls.token = "http://fake.line/oauth2/v2.1/token".into();
        urls.coupon_base = "http://fake.line".into();
        urls.funbox_catalog = "http://fake.line/funbox/".into();
        urls.beyblade_catalog = "http://fake.line/api/funbox/data".into();
        urls.link_hosts.push("fake.line".into());
        urls.link_hosts.push("127.0.0.1".into());
        Self::build(clock, fake, http, urls, o, None)
    }

    /// 真實時間＋真 TCP＋reqwest
    pub async fn real_tcp(o: Opts) -> Harness {
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let fake = FakeLine::new(clock.clone());
        fake.add_user("alice", "Alice");
        fake.add_user("bob", "Bob");
        let server = FakeServer::start(fake.clone()).await.unwrap();
        let base = server.base();
        let mut urls = Urls::default();
        urls.authorize = format!("{base}/oauth2/v2.1/authorize");
        urls.token = format!("{base}/oauth2/v2.1/token");
        urls.coupon_base = base.clone();
        urls.funbox_catalog = format!("{base}/funbox/");
        urls.beyblade_catalog = format!("{base}/api/funbox/data");
        urls.link_hosts.push("127.0.0.1".into());
        let http: Arc<dyn HttpClient> = Arc::new(ReqwestClient::new());
        Self::build(clock, fake, http, urls, o, Some(server))
    }

    fn build(clock: Arc<dyn Clock>, fake: Arc<FakeLine>, http: Arc<dyn HttpClient>, urls: Urls, o: Opts, server: Option<FakeServer>) -> Harness {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = CoreConfig::new(dir.path().join("data"));
        cfg.log_dir = if o.write_logs { Some(dir.path().join("logs")) } else { None };
        cfg.urls = urls;
        cfg.request_timeout = o.request_timeout;
        cfg.retry_interval_override = o.retry_interval_override;
        cfg.seed_test_campaigns = o.seed_tests;
        if let Some(p) = o.preflight_lead_ms {
            cfg.preflight_lead_ms = p;
        }
        let sink = Arc::new(CollectingSink::default());
        let notifier = Arc::new(RecordingNotifier::default());
        let launcher = Arc::new(FakeLauncher::default());
        let sleep_guard = Arc::new(RecordingSleepGuard::default());
        let core = Self::make_core(&cfg, &clock, &http, dir.path(), &sink, &notifier, &launcher, &sleep_guard).0;
        Harness { core, sink, notifier, launcher, fake, clock, sleep_guard, dir, server, http, cfg }
    }

    #[allow(clippy::too_many_arguments)]
    fn make_core(cfg: &CoreConfig, clock: &Arc<dyn Clock>, http: &Arc<dyn HttpClient>, dir: &std::path::Path, sink: &Arc<CollectingSink>, notifier: &Arc<RecordingNotifier>, launcher: &Arc<FakeLauncher>, guard: &Arc<RecordingSleepGuard>) -> (Core, ()) {
        let secret: Arc<dyn SecretBox> = default_secret_box(&dir.join("keys")).unwrap();
        let sg: Arc<dyn SleepGuard> = guard.clone();
        let core = Core::new(
            cfg.clone(),
            CoreDeps { clock: clock.clone(), http: http.clone(), secret, events: sink.clone(), notifier: notifier.clone(), launcher: launcher.clone(), sleep_guard: sg },
        )
        .unwrap();
        (core, ())
    }

    fn make(&self) -> (Core, ()) {
        Self::make_core(&self.cfg, &self.clock, &self.http, self.dir.path(), &self.sink, &self.notifier, &self.launcher, &self.sleep_guard)
    }

    /// 模擬 App 重啟：關掉舊 Core，用同一個資料夾建新 Core（事件收集器沿用）
    pub fn restart(&mut self) {
        self.core.shutdown();
        self.core = self.make().0;
        self.core.start();
    }

    pub fn start(&self) {
        self.core.start();
    }

    /// 完整登入流程（不經 WebView）：開視窗 → 模擬使用者完成授權 → 攔截導回網址 → 換 token。回傳帳號 id。
    pub async fn login(&self, user: &str, life_secs: Option<i64>) -> String {
        let login_id = self.core.add_account_start().await.expect("add_account_start");
        self.finish_login(&login_id, user, life_secs).await
    }

    pub async fn relogin(&self, account_id: &str, user: &str, life_secs: Option<i64>) -> Result<String, String> {
        let login_id = self.core.relogin(account_id).await.map_err(|e| e.message)?;
        let before = self.sink.login_events().len();
        let req = self.launcher.last().unwrap();
        let cb = self.fake.callback_url(user, &req.url, life_secs)?;
        assert!(self.core.handle_login_redirect(&login_id, &cb));
        self.wait_login_result(before).await
    }

    async fn finish_login(&self, login_id: &str, user: &str, life_secs: Option<i64>) -> String {
        let before = self.sink.login_events().len();
        let req = self.launcher.last().unwrap();
        assert_eq!(req.login_id, login_id);
        let cb = self.fake.callback_url(user, &req.url, life_secs).unwrap();
        assert!(self.core.handle_login_redirect(login_id, &cb));
        self.wait_login_result(before).await.expect("login ok")
    }

    async fn wait_login_result(&self, before: usize) -> Result<String, String> {
        let ok = self
            .sink
            .wait_until(Duration::from_secs(10), |s| s.login_events().iter().skip(before).any(|e| !matches!(e.phase, LoginPhase::Opened | LoginPhase::Exchanging)))
            .await;
        assert!(ok, "login did not finish");
        let ev = self.sink.login_events().into_iter().skip(before).find(|e| !matches!(e.phase, LoginPhase::Opened | LoginPhase::Exchanging)).unwrap();
        match ev.phase {
            LoginPhase::Ok => Ok(ev.account_id.unwrap()),
            _ => Err(format!("{:?}: {}", ev.phase, ev.message.unwrap_or_default())),
        }
    }

    pub fn account(&self, id: &str) -> Account {
        self.core.app_state().accounts.into_iter().find(|a| a.id == id).expect("account")
    }

    pub fn job(&self, id: &str) -> Job {
        self.core.jobs_snapshot().into_iter().find(|j| j.id == id).expect("job")
    }

    /// 等任務進入某狀態（虛擬時間下用 tokio sleep 快轉）
    pub async fn wait_job(&self, id: &str, pred: impl Fn(&Job) -> bool, max: Duration) -> Job {
        let deadline = tokio::time::Instant::now() + max;
        loop {
            let j = self.job(id);
            if pred(&j) {
                return j;
            }
            assert!(tokio::time::Instant::now() < deadline, "timeout waiting for job; now at {:?}", j);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub async fn wait_done(&self, id: &str, max: Duration) -> Job {
        self.wait_job(id, |j| j.state.is_terminal(), max).await
    }

    pub fn now(&self) -> i64 {
        self.core.now_ms()
    }

    pub fn add_campaign(&self, n: usize) -> String {
        let key = linedraw_core::testing::demo::mock_key(n);
        self.fake.add_campaign(&key, &format!("測試活動 {n}"));
        key
    }

    pub fn log_events(&self) -> Vec<String> {
        self.sink.log_events()
    }

    pub fn count_log(&self, ev: &str) -> usize {
        self.sink.log_events().iter().filter(|e| e.as_str() == ev).count()
    }

    pub fn posts(&self, key: &str) -> usize {
        self.fake.count("POST", &format!("/{key}/draw"))
    }

    /// 所有 log 訊息串在一起（檢查是否外洩機密）
    pub fn all_log_text(&self) -> String {
        self.sink.logs().iter().map(|l| format!("{} {} {}", l.event, l.account_name.clone().unwrap_or_default(), l.message)).collect::<Vec<_>>().join("\n")
    }

    /// fake 收到過的所有 Bearer token（用來檢查它們沒有進 log／檔案）
    pub fn seen_tokens(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .fake
            .requests()
            .iter()
            .filter_map(|r| r.req.header("authorization").and_then(|h| h.strip_prefix("Bearer ")).map(|s| s.to_string()))
            .collect();
        v.sort();
        v.dedup();
        v
    }
}
