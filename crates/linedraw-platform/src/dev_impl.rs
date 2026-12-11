//! 非 Windows 的開發／測試替代實作：AES-256-GCM＋金鑰檔（0600）。
//! 僅用於在 macOS／Linux 上跑測試與預覽；正式產品在 Windows 走 DPAPI。

use crate::{SecretBox, SecretError};
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use rand::RngCore;
use std::fs;
use std::path::Path;

pub struct FileKeyBox {
    cipher: Aes256Gcm,
}

impl FileKeyBox {
    pub fn open_or_create(dir: &Path) -> Result<Self, SecretError> {
        fs::create_dir_all(dir).map_err(|e| SecretError::KeyFile(e.to_string()))?;
        let path = dir.join("dev-secret.key");
        let key_bytes = match fs::read(&path) {
            Ok(b) if b.len() == 32 => b,
            _ => {
                let mut k = vec![0u8; 32];
                rand::thread_rng().fill_bytes(&mut k);
                fs::write(&path, &k).map_err(|e| SecretError::KeyFile(e.to_string()))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
                }
                k
            }
        };
        Ok(Self { cipher: Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key_bytes)) })
    }
}

impl SecretBox for FileKeyBox {
    fn seal(&self, plain: &[u8]) -> Result<Vec<u8>, SecretError> {
        let mut nonce = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce);
        let ct = self.cipher.encrypt(Nonce::from_slice(&nonce), plain).map_err(|e| SecretError::Seal(e.to_string()))?;
        let mut out = nonce.to_vec();
        out.extend_from_slice(&ct);
        Ok(out)
    }
    fn open(&self, blob: &[u8]) -> Result<Vec<u8>, SecretError> {
        if blob.len() < 13 {
            return Err(SecretError::Open("資料過短".into()));
        }
        let (nonce, ct) = blob.split_at(12);
        self.cipher.decrypt(Nonce::from_slice(nonce), ct).map_err(|_| SecretError::Open("驗證失敗（金鑰不符或資料毀損）".into()))
    }
    fn kind(&self) -> &'static str {
        "file-key(dev)"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_and_tamper() {
        let d = tempfile::tempdir().unwrap();
        let b = FileKeyBox::open_or_create(d.path()).unwrap();
        let sealed = b.seal(b"secret-token").unwrap();
        assert!(!sealed.windows(6).any(|w| w == b"secret"));
        assert_eq!(b.open(&sealed).unwrap(), b"secret-token");
        let mut bad = sealed.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(b.open(&bad).is_err());
        // 重新開啟同一資料夾 → 同一把金鑰
        let b2 = FileKeyBox::open_or_create(d.path()).unwrap();
        assert_eq!(b2.open(&sealed).unwrap(), b"secret-token");
    }
}
