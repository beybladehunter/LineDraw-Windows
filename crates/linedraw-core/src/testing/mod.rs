//! 測試與示範用工具：假 LINE（token 端點＋優惠券 API，可程式化回 503／401／逾時）、
//! 本機 TCP 假伺服器、事件收集器、假登入視窗。**絕不連線真實 LINE。**

pub mod collect;
pub mod demo;
pub mod fake_line;
pub mod server;

pub use collect::{CollectingSink, FakeLauncher, RecordingNotifier};
pub use fake_line::{FakeLine, FakeLineHttp, Step};
pub use server::FakeServer;
