//! 命令列示範：本機假 LINE（TCP）＋真實 reqwest＋真實時間，跑一遍「登入 → 排程 → 503 重試 → 授權到期 → 重新登入 → 接續」，
//! 把 Log 印在終端機。完全不連線真實 LINE。
//!
//! 執行：`cargo run -p linedraw-core --example mock_demo`

use linedraw_core::clock::{Clock, SystemClock};
use linedraw_core::core::{ArmRequest, Core, CoreConfig, CoreDeps};
use linedraw_core::http::{HttpClient, ReqwestClient};
use linedraw_core::logbuf::format_line;
use linedraw_core::model::*;
use linedraw_core::protocol::Urls;
use linedraw_core::testing::{demo, CollectingSink, FakeLauncher, FakeLine, FakeServer, RecordingNotifier, Step};
use linedraw_platform::{default_secret_box, RecordingSleepGuard};
use std::sync::Arc;
use std::time::Duration;

struct Printer(CollectingSink);
impl EventSink for Printer {
    fn emit(&self, e: CoreEvent) {
        match &e {
            CoreEvent::Log(l) => println!("{}", format_line(l)),
            CoreEvent::Notice(n) => println!("                              >>> 橫幅 [{:?}] {}", n.kind, n.message),
            _ => {}
        }
        self.0.emit(e);
    }
}

fn step(s: &str) {
    println!("\n━━ {s}");
}

#[tokio::main]
async fn main() {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let fake = FakeLine::new(clock.clone());
    let server = FakeServer::start(fake.clone()).await.unwrap();
    let base = server.base();
    let cs = demo::seed(&fake, clock.now_ms());
    let dir = std::env::temp_dir().join(format!("linedraw-demo-{}", std::process::id()));
    let mut cfg = CoreConfig::new(dir.clone());
    cfg.log_dir = Some(dir.join("logs"));
    let mut urls = Urls::default();
    urls.authorize = format!("{base}/oauth2/v2.1/authorize");
    urls.token = format!("{base}/oauth2/v2.1/token");
    urls.coupon_base = base.clone();
    urls.funbox_catalog = format!("{base}/funbox/");
    urls.beyblade_catalog = format!("{base}/api/funbox/data");
    cfg.urls = urls;
    cfg.retry_interval_override = Some(Duration::from_millis(700));
    cfg.preflight_lead_ms = 5_000; // 示範用：預檢提前 5 秒（正式為 90 秒）
    let sink = Arc::new(Printer(CollectingSink::default()));
    let launcher = Arc::new(FakeLauncher::default());
    let core = Core::new(
        cfg,
        CoreDeps {
            clock,
            http: Arc::new(ReqwestClient::new()) as Arc<dyn HttpClient>,
            secret: default_secret_box(&dir.join("keys")).unwrap(),
            events: sink.clone(),
            notifier: Arc::new(RecordingNotifier::default()),
            launcher: launcher.clone(),
            sleep_guard: Arc::new(RecordingSleepGuard::default()),
        },
    )
    .unwrap();
    core.start();

    step("1. 同步清單（Funbox 來源，本機假站）");
    core.refresh_catalog_and_resolve().await.unwrap();
    println!("清單 {} 筆", core.app_state().campaigns.len());

    step("2. 登入兩個帳號（模擬使用者在授權頁完成登入；一個授權只有 25 秒）");
    let mut ids = vec![];
    for (user, life) in [("alice", 25i64), ("bob", 3600)] {
        let login = core.add_account_start().await.unwrap();
        let req = launcher.last().unwrap();
        let cb = fake.callback_url(user, &req.url, Some(life)).unwrap();
        core.handle_login_redirect(&login, &cb);
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    for a in core.app_state().accounts {
        println!("帳號 {} 狀態 {:?} 剩餘 {:?} 秒", a.display_name, a.status, a.remaining_sec);
        ids.push(a.id);
    }

    step("3. 立即抽：兩個帳號，伺服器先回 503×4 再成功（自動重試）");
    let key = cs[2].key.clone();
    fake.script_draw(&key, vec![Step::status(503), Step::status(503), Step::status(503), Step::status(503)]);
    let jobs = core.arm_job(ArmRequest { campaign_key: key.clone(), account_ids: ids.clone(), mode: JobMode::Now, fire_at_ms: None }).await.unwrap();
    wait_all(&core, &jobs).await;

    step("4. 排程：Alice 的授權 25 秒後過期，排在 40 秒後 → waiting_login；Bob 正常");
    let key2 = demo::mock_key(50); // 沒有時間資訊的「手動新增」活動，才能指定任意開火時間
    fake.add_campaign(&key2, "手動新增的示範活動");
    let t = core.now_ms() + 40_000;
    let jobs = core.arm_job(ArmRequest { campaign_key: key2.clone(), account_ids: ids.clone(), mode: JobMode::AtTime, fire_at_ms: Some(t) }).await.unwrap();
    for j in &jobs {
        println!("任務 {} → {:?} {}", core.app_state().accounts.iter().find(|a| a.id == j.account_id).unwrap().display_name, j.state, j.message.clone().unwrap_or_default());
    }
    println!("（Alice 重新登入，授權 1 小時）");
    tokio::time::sleep(Duration::from_secs(28)).await;
    let alice = ids[0].clone();
    let login = core.relogin(&alice).await.unwrap();
    let req = launcher.last().unwrap();
    let cb = fake.callback_url("alice", &req.url, Some(3600)).unwrap();
    core.handle_login_redirect(&login, &cb);
    wait_all(&core, &jobs).await;

    step("5. 結果");
    for j in core.jobs_snapshot() {
        println!("{:>14?}  {:?}  attempt {}/{}  {}", j.state, j.result, j.attempt, j.max_attempts, j.message.unwrap_or_default());
    }
    let (path, n) = (core.export_logs().unwrap().path, core.get_logs(None, None).len());
    println!("\nlog 已匯出（{n} 筆，已遮罩）：{path}\nlog 檔：{}", dir.join("logs").display());
    core.shutdown();
}

async fn wait_all(core: &Core, jobs: &[Job]) {
    let ids: Vec<_> = jobs.iter().map(|j| j.id.clone()).collect();
    for _ in 0..600 {
        if core.jobs_snapshot().iter().filter(|j| ids.contains(&j.id)).all(|j| j.state.is_terminal()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    println!("（逾時，仍有任務未結束）");
}
