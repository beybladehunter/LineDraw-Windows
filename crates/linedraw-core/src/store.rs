//! 持久化：每種資料一個 JSON 檔，原子寫入（先寫暫存檔再 rename）。
//!
//! 選擇 JSON 而非 SQLite 的理由：資料量極小（帳號、設定、任務、結果紀錄、清單快取）、
//! 不需要查詢，且可免去 C 編譯依賴與 Windows 上的檔案鎖問題。檔案損毀時會改名備份並以空資料啟動。

use serde::{de::DeserializeOwned, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub struct JsonFile {
    path: PathBuf,
}

impl JsonFile {
    pub fn new(dir: &Path, name: &str) -> Self {
        Self { path: dir.join(name) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 讀取；不存在回 `Ok(None)`；內容損毀 → 備份成 `.corrupt-<秒>` 並回 `Ok(None)`。
    pub fn load<T: DeserializeOwned>(&self) -> Option<T> {
        let bytes = fs::read(&self.path).ok()?;
        match serde_json::from_slice(&bytes) {
            Ok(v) => Some(v),
            Err(_) => {
                let ts = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                let backup = self.path.with_extension(format!("corrupt-{ts}"));
                let _ = fs::rename(&self.path, backup);
                None
            }
        }
    }

    /// 原子寫入（暫存檔＋rename）但不 fsync：任務／紀錄等頻繁更新的資料用，避免在開火時刻被磁碟同步拖慢（實測 fsync 約吃掉 10~20ms）。
    pub fn save<T: Serialize>(&self, value: &T) -> std::io::Result<()> {
        self.write(value, false)
    }

    /// 同上並 fsync：帳號（含加密 token）、設定這類不常變的資料用。
    pub fn save_durable<T: Serialize>(&self, value: &T) -> std::io::Result<()> {
        self.write(value, true)
    }

    fn write<T: Serialize>(&self, value: &T, durable: bool) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("tmp");
        let bytes = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
        {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&bytes)?;
            if durable {
                f.sync_all()?;
            }
        }
        // Windows 的 rename 在目標存在時會失敗（舊版 Rust），先移除再改名；失敗時舊檔仍在
        match fs::rename(&tmp, &self.path) {
            Ok(()) => Ok(()),
            Err(_) => {
                let _ = fs::remove_file(&self.path);
                fs::rename(&tmp, &self.path)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_corruption_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let f = JsonFile::new(dir.path(), "a.json");
        assert!(f.load::<Vec<i32>>().is_none());
        f.save(&vec![1, 2, 3]).unwrap();
        assert_eq!(f.load::<Vec<i32>>(), Some(vec![1, 2, 3]));
        fs::write(f.path(), b"{not json").unwrap();
        assert!(f.load::<Vec<i32>>().is_none());
        assert!(fs::read_dir(dir.path()).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().contains("corrupt")));
    }
}
