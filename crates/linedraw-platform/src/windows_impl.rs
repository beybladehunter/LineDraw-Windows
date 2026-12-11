//! Windows 專屬實作。**待 Windows 實機驗收**：此檔在 macOS 上只能做型別檢查
//! （`cargo check --target x86_64-pc-windows-msvc -p linedraw-platform`），尚未在真實 Windows 上執行過。

use crate::{SecretBox, SecretError, SleepGuard};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Foundation::{LocalFree, HLOCAL};
use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB};
use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};

/// DPAPI（`CryptProtectData`）：資料只能由同一個 Windows 使用者在同一台機器解開。
pub struct DpapiBox;

fn to_blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
}

unsafe fn take_blob(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
    LocalFree(out.pbData as HLOCAL);
    v
}

impl SecretBox for DpapiBox {
    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>, SecretError> {
        unsafe {
            let input = to_blob(plain);
            let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
            let ok = CryptProtectData(&input, null(), null(), null(), null(), 0, &mut out);
            if ok == 0 {
                return Err(SecretError::Seal(format!("CryptProtectData 失敗（GetLastError={}）", std::io::Error::last_os_error())));
            }
            Ok(take_blob(out))
        }
    }
    fn open(&self, blob: &[u8]) -> Result<Vec<u8>, SecretError> {
        unsafe {
            let input = to_blob(blob);
            let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
            let ok = CryptUnprotectData(&input, null_mut(), null(), null(), null(), 0, &mut out);
            if ok == 0 {
                return Err(SecretError::Open(format!("CryptUnprotectData 失敗（{}）", std::io::Error::last_os_error())));
            }
            Ok(take_blob(out))
        }
    }
    fn kind(&self) -> &'static str {
        "dpapi"
    }
}

/// `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)`：保持系統不進入睡眠（螢幕可關閉）。
/// 此旗標是「每個執行緒」的狀態：必須由同一個執行緒設定與放開，所以交給一條專用執行緒處理。
#[derive(Default)]
pub struct WindowsSleepGuard {
    on: AtomicBool,
    worker: std::sync::OnceLock<std::sync::mpsc::Sender<bool>>,
}

impl WindowsSleepGuard {
    fn worker(&self) -> &std::sync::mpsc::Sender<bool> {
        self.worker.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel::<bool>();
            std::thread::Builder::new()
                .name("linedraw-sleep-guard".into())
                .spawn(move || {
                    while let Ok(prevent) = rx.recv() {
                        let flags = if prevent { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS };
                        unsafe {
                            SetThreadExecutionState(flags);
                        }
                    }
                    unsafe {
                        SetThreadExecutionState(ES_CONTINUOUS);
                    }
                })
                .expect("sleep guard thread");
            tx
        })
    }
}

impl SleepGuard for WindowsSleepGuard {
    fn set_prevent_sleep(&self, prevent: bool) {
        self.on.store(prevent, Ordering::SeqCst);
        let _ = self.worker().send(prevent);
    }
    fn is_preventing(&self) -> bool {
        self.on.load(Ordering::SeqCst)
    }
}
