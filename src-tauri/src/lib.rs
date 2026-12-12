//! LineDraw Windows 桌面殼（Tauri 2）。邏輯都在 `linedraw-core`，這裡只做：
//! 視窗與系統匣、登入 WebView（`launcher`）、IPC 指令（`commands`）、系統通知（toast）、
//! DPAPI 加密保存與阻止睡眠（`linedraw-platform`）、事件轉送。
//!
//! Windows 專屬路徑（DPAPI、`SetThreadExecutionState`、WebView2 `data_directory`、toast、系統匣）
//! 都標註「待 Windows 實機驗收」；在 macOS 上有可測試的替代（金鑰檔加密、只記錄的睡眠阻止、macOS 通知中心與選單列圖示）。

mod commands;
mod devharness;
mod launcher;
mod mock;

use linedraw_core::core::{Core, CoreConfig, CoreDeps};
use linedraw_core::http::{HttpClient, ReqwestClient};
use linedraw_core::model::{CoreEvent, EventSink, Notifier};
use linedraw_core::protocol::Urls;
use std::sync::{Arc, OnceLock};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};
use tauri_plugin_notification::NotificationExt;

/// 以 tauri `State` 管理的核心
pub struct AppCore(pub Core);

struct TauriSink {
    app: AppHandle,
}

impl EventSink for TauriSink {
    fn emit(&self, ev: CoreEvent) {
        let _ = self.app.emit(ev.name(), ev.payload());
    }
}

/// Windows：toast 通知（`tauri-plugin-notification`，待 Windows 實機驗收；開發版未安裝時 Windows 會以 PowerShell 的身分顯示）。
struct TauriNotifier {
    app: AppHandle,
}

impl Notifier for TauriNotifier {
    fn notify(&self, title: &str, body: &str) {
        if let Err(e) = self.app.notification().builder().title(title).body(body).show() {
            eprintln!("[notify] 無法顯示系統通知：{e}");
        }
    }
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn setup_tray(app: &AppHandle, core: Core) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "顯示 LineDraw", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "結束（排程中的任務將不會開火）", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    let mut b = TrayIconBuilder::with_id("main-tray").tooltip("LineDraw").menu(&menu).show_menu_on_left_click(false);
    if let Some(icon) = app.default_window_icon() {
        b = b.icon(icon.clone());
    }
    b.on_menu_event(move |app, ev| match ev.id().as_ref() {
        "show" => show_main(app),
        "quit" => {
            core.shutdown();
            app.exit(0);
        }
        _ => {}
    })
    .on_tray_icon_event(|tray, ev| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
            show_main(tray.app_handle());
        }
    })
    .build(app)?;
    Ok(())
}

pub fn run() {
    let mock_mode = mock::is_mock();
    let builder = tauri::Builder::default();
    #[cfg(desktop)]
    let builder = if mock_mode {
        builder
    } else {
        // 只允許一個執行個體：排程器與資料夾不能被兩個程序同時使用
        builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
    };
    let app = builder
        .plugin(tauri_plugin_notification::init())
        .setup(move |app| {
            let handle = app.handle().clone();
            let core_cell: Arc<OnceLock<Core>> = Arc::new(OnceLock::new());

            let (data_dir, urls, mock_handle) = if mock_mode {
                let m = tauri::async_runtime::block_on(mock::start())?;
                let base = m.server.base();
                let mut urls = Urls::default();
                urls.authorize = format!("{base}/oauth2/v2.1/authorize");
                urls.token = format!("{base}/oauth2/v2.1/token");
                urls.coupon_base = base.clone();
                urls.funbox_catalog = format!("{base}/funbox/");
                urls.beyblade_catalog = format!("{base}/api/funbox/data");
                urls.link_hosts.push("127.0.0.1".into());
                (mock::data_dir(), urls, Some(m))
            } else {
                // Windows：%APPDATA%\LineDraw（log 在 %APPDATA%\LineDraw\logs\yyyy-MM-dd.log）
                (handle.path().data_dir()?.join("LineDraw"), Urls::default(), None)
            };
            std::fs::create_dir_all(&data_dir)?;

            let mut cfg = CoreConfig::new(data_dir.clone());
            cfg.urls = urls;
            if let Ok(ms) = std::env::var("LINEDRAW_RETRY_INTERVAL_MS") {
                // 僅開發／示範：覆寫重試間隔（產品設定為 1–120 整數秒）
                cfg.retry_interval_override = ms.parse().ok().map(std::time::Duration::from_millis);
            }
            let deps = CoreDeps {
                clock: Arc::new(linedraw_core::clock::SystemClock),
                http: Arc::new(ReqwestClient::new()) as Arc<dyn HttpClient>,
                // Windows：DPAPI；其他平台：開發用 AES-GCM 金鑰檔（不等同 DPAPI 的保護強度）
                secret: linedraw_platform::default_secret_box(&data_dir.join("secrets"))?,
                events: Arc::new(TauriSink { app: handle.clone() }),
                notifier: Arc::new(TauriNotifier { app: handle.clone() }),
                launcher: Arc::new(launcher::TauriLauncher { app: handle.clone(), core: core_cell.clone(), allow_loopback_http: mock_mode }),
                // Windows：SetThreadExecutionState；其他平台只記錄狀態
                sleep_guard: linedraw_platform::default_sleep_guard(),
            };
            let core = tauri::async_runtime::block_on(async { Core::new(cfg, deps) })?;
            let _ = core_cell.set(core.clone());
            core.start();
            app.manage(AppCore(core.clone()));
            if let Some(m) = mock_handle {
                app.manage(m);
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.set_title("LineDraw（模擬模式：本機假 LINE，不連線真實 LINE）");
                }
            }
            #[cfg(desktop)]
            setup_tray(&handle, core.clone())?;
            devharness::start(handle.clone());
            // 啟動時背景同步一次清單（先顯示上次保存的清單；失敗會保留舊清單並在畫面上報錯）
            let c = core.clone();
            tauri::async_runtime::spawn(async move {
                let _ = c.refresh_catalog().await;
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            // 主視窗關閉：有進行中的排程就縮到系統匣繼續跑，否則真的結束
            if window.label() != "main" {
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                let n = window.app_handle().try_state::<AppCore>().map(|c| c.0.active_job_count()).unwrap_or(0);
                if n > 0 {
                    api.prevent_close();
                    let _ = window.hide();
                    let _ = window.app_handle().notification().builder().title("LineDraw").body(format!("仍有 {n} 個排程中的任務，程式縮到系統匣繼續執行。要結束請用系統匣選單。")).show();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_state,
            commands::add_account_start,
            commands::relogin,
            commands::cancel_login,
            commands::remove_account,
            commands::set_source,
            commands::refresh_catalog,
            commands::add_custom_campaign,
            commands::remove_custom_campaign,
            commands::arm_job,
            commands::cancel_job,
            commands::get_settings,
            commands::set_settings,
            commands::get_logs,
            commands::export_logs,
            devharness::dev_report,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            if let Some(c) = handle.try_state::<AppCore>() {
                c.0.shutdown();
            }
        }
    });
}
