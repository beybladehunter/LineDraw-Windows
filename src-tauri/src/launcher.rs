//! 登入視窗：獨立的 WebView，每帳號獨立的資料夾（cookie／storage 隔離），以導覽攔截取得授權碼（規格 §3.1）。
//!
//! 作法與 `poc/linedraw2-rust-agent`（在 Mac 上跑通）相同：`on_navigation` 看到導向
//! `https://coupon.line-apps.com/liff/` 就回傳 false（阻止載入）並把網址交給核心驗證 state、換 token。
//! 本程式不讀取、不記錄、不自動點擊使用者在 LINE 網頁上輸入的任何內容。
//!
//! **Windows 專屬行為（待 Windows 實機驗收）**：WebView2 的 `data_directory`（每帳號獨立的 user data folder）、
//! `NavigationStarting` 對伺服器轉址跳轉也會觸發攔截、視窗關閉時的清理。

use linedraw_core::core::{Core, LoginLauncher, LoginWindowRequest};
use linedraw_core::protocol::is_redirect_target;
use std::sync::{Arc, OnceLock};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

pub struct TauriLauncher {
    pub app: AppHandle,
    pub core: Arc<OnceLock<Core>>,
    /// mock 模式：登入頁在本機 http://127.0.0.1，需要放行
    pub allow_loopback_http: bool,
}

fn label_for(login_id: &str) -> String {
    format!("login-{}", login_id.chars().filter(|c| c.is_ascii_alphanumeric()).take(16).collect::<String>())
}

impl LoginLauncher for TauriLauncher {
    fn open(&self, req: LoginWindowRequest) -> Result<(), String> {
        let url = url::Url::parse(&req.url).map_err(|e| e.to_string())?;
        let label = label_for(&req.login_id);
        let core = self.core.clone();
        let login_id = req.login_id.clone();
        let allow_http = self.allow_loopback_http;
        let nav_core = core.clone();
        let nav_login = login_id.clone();
        #[allow(unused_mut)]
        let mut builder = WebviewWindowBuilder::new(&self.app, &label, WebviewUrl::External(url))
            .title(&req.title)
            .inner_size(480.0, 860.0)
            .min_inner_size(400.0, 600.0)
            .center()
            // Windows：每帳號獨立的 WebView2 user data folder
            .data_directory(req.profile_dir.clone())
            .on_navigation(move |u| {
                if is_redirect_target(u.as_str()) {
                    if let Some(c) = nav_core.get() {
                        c.handle_login_redirect(&nav_login, u.as_str());
                    }
                    return false; // 阻止載入：那裡本來就沒有我們的伺服器在接
                }
                match u.scheme() {
                    "https" | "about" => true,
                    "http" => allow_http && matches!(u.host_str(), Some("127.0.0.1") | Some("localhost")),
                    _ => false,
                }
            });
        // macOS（開發環境）：WKWebView 不支援 data_directory，改用 profile 識別碼做隔離，行為上等價
        #[cfg(target_os = "macos")]
        {
            if let Ok(id) = uuid::Uuid::parse_str(&req.profile_id) {
                builder = builder.profile_identifier(*id.as_bytes());
            }
        }
        let window = builder.build().map_err(|e| e.to_string())?;
        let close_core = core;
        let close_login = login_id;
        window.on_window_event(move |ev| {
            if matches!(ev, WindowEvent::Destroyed) {
                if let Some(c) = close_core.get() {
                    c.login_window_closed(&close_login);
                }
            }
        });
        Ok(())
    }

    fn close(&self, login_id: &str) {
        // 可能是在視窗自己的導覽回呼裡被呼叫：交給另一個執行緒關，避免在事件處理中銷毀視窗而卡死
        let app = self.app.clone();
        let label = label_for(login_id);
        tauri::async_runtime::spawn(async move {
            if let Some(w) = app.get_webview_window(&label) {
                let _ = w.destroy();
            }
        });
    }
}
