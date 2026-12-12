//! 開發驗證用工具（**只在 debug 建置有作用**，且需設定環境變數 `LINEDRAW_DEVHARNESS_DIR`）。
//! 在沒有螢幕錄製權限的環境下，讓 `tauri dev` 的真實視窗也能被檢查：
//!   * `<dir>/shot-<名稱>.req`   → 擷取主視窗畫面存成 `<dir>/<名稱>.png`（macOS：WKWebView.takeSnapshot）
//!   * `<dir>/eval-<名稱>.js`    → 在主視窗執行這段 JS（可呼叫 `window.__TAURI_INTERNALS__.invoke('dev_report', …)` 把結果寫回）
//!   * `shotlogin-<名稱>.req`／`evallogin-<名稱>.js` → 同上，但對象是登入視窗（label 以 `login-` 開頭）
//! 正式（release）建置不編入輪詢，`dev_report` 指令也會直接拒絕。

use std::path::PathBuf;
use tauri::{AppHandle, Manager};

pub fn dir() -> Option<PathBuf> {
    if !cfg!(debug_assertions) {
        return None;
    }
    std::env::var("LINEDRAW_DEVHARNESS_DIR").ok().map(PathBuf::from)
}

#[tauri::command]
pub fn dev_report(name: String, text: String) -> Result<(), String> {
    let d = dir().ok_or_else(|| "dev harness 未啟用".to_string())?;
    let safe: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    std::fs::write(d.join(format!("report-{safe}.txt")), text).map_err(|e| e.to_string())
}

fn target(app: &AppHandle, login: bool) -> Option<tauri::WebviewWindow> {
    if !login {
        return app.get_webview_window("main");
    }
    app.webview_windows().into_iter().find(|(l, _)| l.starts_with("login-")).map(|(_, w)| w)
}

pub fn start(app: AppHandle) {
    let Some(d) = dir() else { return };
    let _ = std::fs::create_dir_all(&d);
    eprintln!("[DEVHARNESS] 監看 {}（shot-<名稱>.req 擷圖；eval-<名稱>.js 執行 JS；shotlogin-／evallogin- 針對登入視窗）", d.display());
    // WKWebView 在被其他視窗遮住時會暫停 requestAnimationFrame（UI 的 log 面板用 rAF 合併更新），
    // 驗證時讓視窗保持在最上層才能看到真實畫面
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_always_on_top(true);
    }
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(250));
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            let fname = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            for (prefix, login) in [("shot-", false), ("shotlogin-", true)] {
                if let Some(name) = fname.strip_prefix(prefix).and_then(|n| n.strip_suffix(".req")) {
                    let _ = std::fs::remove_file(&path);
                    if let Some(w) = target(&app, login) {
                        snapshot(w, d.join(format!("{name}.tiff")));
                    }
                }
            }
            for (prefix, login) in [("eval-", false), ("evallogin-", true)] {
                if fname.starts_with(prefix) && fname.ends_with(".js") {
                    let js = std::fs::read_to_string(&path).unwrap_or_default();
                    let _ = std::fs::remove_file(&path);
                    if let Some(w) = target(&app, login) {
                        let _ = w.eval(&js);
                    }
                }
            }
        }
    });
}

#[cfg(target_os = "macos")]
fn snapshot(w: tauri::WebviewWindow, out: PathBuf) {
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2_app_kit::NSImage;
    use objc2_foundation::{NSError, NSString};
    use objc2_web_kit::WKWebView;
    let _ = w.with_webview(move |wv| unsafe {
        let view: &WKWebView = &*(wv.inner() as *mut WKWebView);
        let out2 = out.clone();
        let handler = RcBlock::new(move |image: *mut NSImage, _err: *mut NSError| {
            if image.is_null() {
                eprintln!("[DEVHARNESS] 擷圖失敗");
                return;
            }
            let img: Retained<NSImage> = Retained::retain(image).unwrap();
            if let Some(tiff) = img.TIFFRepresentation() {
                let path = NSString::from_str(&out2.to_string_lossy());
                let _ = tiff.writeToFile_atomically(&path, true);
            }
        });
        view.takeSnapshotWithConfiguration_completionHandler(None, &handler);
    });
}

#[cfg(not(target_os = "macos"))]
fn snapshot(_w: tauri::WebviewWindow, _out: PathBuf) {
    eprintln!("[DEVHARNESS] 這個平台不支援擷圖");
}
