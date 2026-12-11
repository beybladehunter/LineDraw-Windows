//! Log（規格 §9）：App 內保留最近 2000 筆、毫秒時間戳、事件欄位、遮罩、檔案輸出、匯出。
//!
//! 檔案輸出：`<log_dir>/yyyy-MM-dd.log`（Windows 為 `%APPDATA%\LineDraw\logs`），依本機日期分檔，啟動時清掉超過保留天數的舊檔。
//! 所有進入 log 的文字都會先過 `mask_secrets`：token／授權碼／verifier／Bearer 一律「前 6 碼＋…」。

use crate::model::{CoreEvent, EventSink, LogEntry, LogLevel};
use chrono::{Local, TimeZone};
use regex::Regex;
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub const RING_CAPACITY: usize = 2000;
pub const FILE_RETENTION_DAYS: u64 = 30;

fn short(s: &str) -> String {
    let head: String = s.chars().take(6).collect();
    format!("{head}…")
}

/// 遮罩機密：JWT、Bearer、`code=`／`code_verifier=`／`id_token=`…（URL 參數或 JSON 欄位）。
pub fn mask_secrets(input: &str) -> String {
    static JWT: OnceLock<Regex> = OnceLock::new();
    static BEARER: OnceLock<Regex> = OnceLock::new();
    static PARAM: OnceLock<Regex> = OnceLock::new();
    static JSONF: OnceLock<Regex> = OnceLock::new();
    let jwt = JWT.get_or_init(|| Regex::new(r"eyJ[0-9A-Za-z_-]{6,}\.[0-9A-Za-z_-]{4,}\.?[0-9A-Za-z_-]*").unwrap());
    let bearer = BEARER.get_or_init(|| Regex::new(r"(?i)(bearer\s+)([^\s,;]+)").unwrap());
    let param = PARAM.get_or_init(|| {
        Regex::new(r"(?i)\b(code|code_verifier|id_token|access_token|refresh_token|verifier|token)=([^&\s#]+)").unwrap()
    });
    let jsonf = JSONF.get_or_init(|| {
        Regex::new(r#"(?i)("(?:id_token|access_token|refresh_token|code_verifier|code|token)"\s*:\s*")([^"]+)(")"#).unwrap()
    });
    let s = jwt.replace_all(input, |c: &regex::Captures| short(&c[0])).into_owned();
    let s = bearer.replace_all(&s, |c: &regex::Captures| format!("{}{}", &c[1], short(&c[2]))).into_owned();
    let s = param.replace_all(&s, |c: &regex::Captures| format!("{}={}", &c[1], short(&c[2]))).into_owned();
    jsonf.replace_all(&s, |c: &regex::Captures| format!("{}{}{}", &c[1], short(&c[2]), &c[3])).into_owned()
}

/// 單行文字格式（檔案與匯出共用）：
/// `2026-12-11 22:30:15.123 INFO  ATTEMPT  [帳號] [活動] http=503 3/30 120ms 訊息`
pub fn format_line(e: &LogEntry) -> String {
    let ts = Local
        .timestamp_millis_opt(e.ts_ms)
        .single()
        .map(|d| d.format("%Y-%m-%d %H:%M:%S%.3f").to_string())
        .unwrap_or_else(|| e.ts_ms.to_string());
    let lvl = match e.level {
        LogLevel::Info => "INFO ",
        LogLevel::Warn => "WARN ",
        LogLevel::Error => "ERROR",
    };
    let mut s = format!("{ts} {lvl} {:<14}", e.event);
    if let Some(a) = &e.account_name {
        s.push_str(&format!(" [{a}]"));
    }
    if let Some(c) = &e.campaign {
        s.push_str(&format!(" [{c}]"));
    }
    if let Some(h) = e.http_status {
        s.push_str(&format!(" http={h}"));
    }
    if let (Some(a), Some(m)) = (e.attempt, e.max_attempts) {
        s.push_str(&format!(" {a}/{m}"));
    }
    if let Some(ms) = e.elapsed_ms {
        s.push_str(&format!(" {ms}ms"));
    }
    s.push(' ');
    s.push_str(&e.message);
    s
}

/// 組裝一筆 log 的建構器
#[derive(Debug, Clone, Default)]
pub struct LogBuilder {
    pub level: Option<LogLevel>,
    pub event: String,
    pub account_name: Option<String>,
    pub campaign: Option<String>,
    pub http_status: Option<u16>,
    pub attempt: Option<u32>,
    pub max_attempts: Option<u32>,
    pub elapsed_ms: Option<u64>,
    pub message: String,
}

impl LogBuilder {
    pub fn new(level: LogLevel, event: &str, message: impl Into<String>) -> Self {
        Self { level: Some(level), event: event.to_string(), message: message.into(), ..Default::default() }
    }
    pub fn info(event: &str, message: impl Into<String>) -> Self {
        Self::new(LogLevel::Info, event, message)
    }
    pub fn warn(event: &str, message: impl Into<String>) -> Self {
        Self::new(LogLevel::Warn, event, message)
    }
    pub fn error(event: &str, message: impl Into<String>) -> Self {
        Self::new(LogLevel::Error, event, message)
    }
    pub fn account(mut self, name: impl Into<String>) -> Self {
        self.account_name = Some(name.into());
        self
    }
    pub fn campaign(mut self, c: impl Into<String>) -> Self {
        self.campaign = Some(c.into());
        self
    }
    pub fn http(mut self, s: Option<u16>) -> Self {
        self.http_status = s;
        self
    }
    pub fn attempt(mut self, n: u32, max: u32) -> Self {
        self.attempt = Some(n);
        self.max_attempts = Some(max);
        self
    }
    pub fn elapsed(mut self, ms: u64) -> Self {
        self.elapsed_ms = Some(ms);
        self
    }
}

struct Inner {
    seq: u64,
    ring: VecDeque<LogEntry>,
}

pub struct Logger {
    inner: Mutex<Inner>,
    sink: Arc<dyn EventSink>,
    clock: Arc<dyn crate::clock::Clock>,
    dir: Option<PathBuf>,
    file_lock: Mutex<()>,
}

impl Logger {
    /// `dir = None` 表示不寫檔（測試）
    pub fn new(sink: Arc<dyn EventSink>, clock: Arc<dyn crate::clock::Clock>, dir: Option<PathBuf>) -> Self {
        if let Some(d) = &dir {
            let _ = fs::create_dir_all(d);
            prune_old_files(d, FILE_RETENTION_DAYS);
        }
        Self { inner: Mutex::new(Inner { seq: 0, ring: VecDeque::with_capacity(RING_CAPACITY) }), sink, clock, dir, file_lock: Mutex::new(()) }
    }

    pub fn log(&self, b: LogBuilder) -> LogEntry {
        let ts_ms = self.clock.now_ms();
        let entry = {
            let mut g = self.inner.lock().unwrap();
            g.seq += 1;
            let e = LogEntry {
                seq: g.seq,
                ts_ms,
                level: b.level.unwrap_or(LogLevel::Info),
                event: b.event,
                account_name: b.account_name.map(|s| mask_secrets(&s)),
                campaign: b.campaign.map(|s| mask_secrets(&s)),
                http_status: b.http_status,
                attempt: b.attempt,
                max_attempts: b.max_attempts,
                elapsed_ms: b.elapsed_ms,
                message: mask_secrets(&b.message),
            };
            if g.ring.len() >= RING_CAPACITY {
                g.ring.pop_front();
            }
            g.ring.push_back(e.clone());
            e
        };
        self.write_file(&entry);
        self.sink.emit(CoreEvent::Log(entry.clone()));
        entry
    }

    fn write_file(&self, e: &LogEntry) {
        let Some(dir) = &self.dir else { return };
        let _g = self.file_lock.lock().unwrap();
        let day = Local.timestamp_millis_opt(e.ts_ms).single().map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_else(|| "unknown".into());
        let path = dir.join(format!("{day}.log"));
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{}", format_line(e));
        }
    }

    pub fn get(&self, since_seq: Option<u64>, limit: Option<usize>) -> Vec<LogEntry> {
        let g = self.inner.lock().unwrap();
        let it = g.ring.iter().filter(|e| since_seq.map(|s| e.seq > s).unwrap_or(true)).cloned();
        match limit {
            // limit：回傳「最新」的 limit 筆
            Some(n) => {
                let all: Vec<LogEntry> = it.collect();
                let skip = all.len().saturating_sub(n);
                all.into_iter().skip(skip).collect()
            }
            None => it.collect(),
        }
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().ring.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 匯出（已遮罩）成文字檔，回傳路徑與筆數
    pub fn export_to(&self, out_dir: &Path) -> std::io::Result<(PathBuf, usize)> {
        fs::create_dir_all(out_dir)?;
        let entries = self.get(None, None);
        let stamp = Local.timestamp_millis_opt(self.clock.now_ms()).single().map(|d| d.format("%Y%m%d-%H%M%S").to_string()).unwrap_or_default();
        let path = out_dir.join(format!("linedraw-log-{stamp}.txt"));
        let mut f = fs::File::create(&path)?;
        for e in &entries {
            // 寫入前再遮罩一次（保險）
            writeln!(f, "{}", mask_secrets(&format_line(e)))?;
        }
        Ok((path, entries.len()))
    }
}

fn prune_old_files(dir: &Path, keep_days: u64) {
    let cutoff = std::time::SystemTime::now() - std::time::Duration::from_secs(keep_days * 86400);
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().map(|x| x == "log").unwrap_or(false) {
                if let Ok(m) = e.metadata().and_then(|m| m.modified()) {
                    if m < cutoff {
                        let _ = fs::remove_file(p);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::SystemClock;

    struct Null;
    impl EventSink for Null {
        fn emit(&self, _: CoreEvent) {}
    }

    const JWT: &str = "eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiJ1YjgzNTYyIiwiZXhwIjoxfQ.c2lnbmF0dXJlLWJ5dGVz";

    #[test]
    fn masks_jwt_bearer_params_and_json() {
        let s = format!("Authorization: Bearer {JWT} and id_token={JWT} code=ABCDEFGHIJKLMNOP&state=x code_verifier=zzzzzzzzzzzzzzzz");
        let m = mask_secrets(&s);
        assert!(!m.contains(JWT));
        assert!(!m.contains("ABCDEFGHIJKLMNOP"));
        assert!(!m.contains("zzzzzzzzzzzzzzzz"));
        assert!(m.contains("eyJhbG…"), "{m}");
        assert!(m.contains("code=ABCDEF…"));
        let j = mask_secrets(r#"{"id_token":"abcdefghijklmnopqrstuvwxyz","access_token":"0123456789abcdef"}"#);
        assert!(j.contains(r#""id_token":"abcdef…""#), "{j}");
        assert!(j.contains(r#""access_token":"012345…""#), "{j}");
    }

    #[test]
    fn ring_keeps_latest_2000_and_sequences() {
        let l = Logger::new(Arc::new(Null), Arc::new(SystemClock), None);
        for i in 0..2105 {
            l.log(LogBuilder::info("ATTEMPT", format!("n{i}")));
        }
        assert_eq!(l.len(), 2000);
        let all = l.get(None, None);
        assert_eq!(all.first().unwrap().seq, 106);
        assert_eq!(all.last().unwrap().seq, 2105);
        assert_eq!(l.get(Some(2100), None).len(), 5);
        assert_eq!(l.get(None, Some(3)).len(), 3);
        assert_eq!(l.get(None, Some(3)).last().unwrap().seq, 2105);
    }

    #[test]
    fn writes_file_masked_and_exports() {
        let dir = tempfile::tempdir().unwrap();
        let l = Logger::new(Arc::new(Null), Arc::new(SystemClock), Some(dir.path().join("logs")));
        l.log(LogBuilder::info("ATTEMPT", format!("token {JWT}")).account("小明").http(Some(503)).attempt(3, 30).elapsed(120));
        let files: Vec<_> = fs::read_dir(dir.path().join("logs")).unwrap().collect();
        assert_eq!(files.len(), 1);
        let content = fs::read_to_string(files[0].as_ref().unwrap().path()).unwrap();
        assert!(content.contains("ATTEMPT") && content.contains("http=503") && content.contains("3/30") && content.contains("120ms"));
        assert!(!content.contains(JWT));
        let (p, n) = l.export_to(&dir.path().join("export")).unwrap();
        assert_eq!(n, 1);
        assert!(!fs::read_to_string(p).unwrap().contains(JWT));
    }
}
