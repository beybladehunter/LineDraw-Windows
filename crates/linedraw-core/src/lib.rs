//! LineDraw 核心：協定、授權狀態機、重試引擎、排程、log、清單來源、持久化。
//! 純 Rust，不依賴任何 UI／視窗；可在 macOS／Linux／Windows 單元測試。詳見 `docs/CORE.md`。

pub mod catalog;
pub mod catalog_ops;
pub mod clock;
pub mod core;
pub mod coupon;
pub mod error;
pub mod http;
pub mod jobs;
pub mod keys;
pub mod login;
pub mod logbuf;
pub mod model;
pub mod protocol;
pub mod store;
pub mod testcampaigns;
pub mod testing;

pub use crate::core::{ArmRequest, Core, CoreConfig, CoreDeps, LoginLauncher, LoginWindowRequest};
pub use crate::error::{CoreError, CoreResult};
