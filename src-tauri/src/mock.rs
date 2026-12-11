//! 模擬模式（`LINEDRAW_MOCK=1`）：在本機起一個假 LINE（token 端點、優惠券 API、授權頁、Funbox／陀螺獵人清單），
//! 讓整個 App（登入視窗、抽選、503 重試、授權到期、排程）不用真實 LINE 就能操作與驗證。
//! 授權頁是本機的假頁面，選一個假帳號即完成登入；導回網址仍由真正的 WebView 導覽攔截取得。
//!
//! 控制端點（用 curl 即時改變伺服器行為）：
//!   /__ctl/script?kind=draw&key=*&steps=503,503,won   接下來的 POST /draw 依序回 503、503、WON（hang／drop／tdwon／d500:503 也可）
//!   /__ctl/revoke?user=alice                          讓某假帳號目前的 token 立刻失效（之後呼叫回 401）
//!   /__ctl/skew?ms=5000                               伺服器時鐘比本機快 5 秒
//!   /__ctl/reset  /__ctl/state

use linedraw_core::clock::{Clock, SystemClock};
use linedraw_core::testing::{demo, FakeLine, FakeServer};
use std::path::PathBuf;
use std::sync::Arc;

pub fn is_mock() -> bool {
    std::env::var("LINEDRAW_MOCK").map(|v| v == "1").unwrap_or(false)
}

pub fn data_dir() -> PathBuf {
    let d = std::env::var("LINEDRAW_DATA_DIR").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir().join("linedraw-mock"));
    if std::env::var("LINEDRAW_MOCK_KEEP").map(|v| v != "1").unwrap_or(true) {
        let _ = std::fs::remove_dir_all(&d);
    }
    d
}

#[allow(dead_code)]
pub struct MockHandle {
    pub server: FakeServer,
    pub fake: Arc<FakeLine>,
}

pub async fn start() -> std::io::Result<MockHandle> {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let fake = FakeLine::new(clock.clone());
    let port = std::env::var("LINEDRAW_MOCK_PORT").unwrap_or_else(|_| "17731".into());
    let server = match FakeServer::start_on(fake.clone(), &format!("127.0.0.1:{port}")).await {
        Ok(s) => s,
        Err(_) => FakeServer::start_on(fake.clone(), "127.0.0.1:0").await?,
    };
    demo::seed(&fake, clock.now_ms());
    eprintln!("[LINEDRAW MOCK] 假 LINE 伺服器：{}（控制端點 {}/__ctl/…）", server.base(), server.base());
    Ok(MockHandle { server, fake })
}
