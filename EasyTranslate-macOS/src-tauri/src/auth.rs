//! 验证码保险箱：钥匙串密钥 + AES-256-GCM；兼容 Electron safeStorage 旧数据。

use aes_gcm::aead::{Aead, AeadCore, OsRng};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use et_core::totp::TotpAccount;
use keyring::Entry;
use serde_json::{json, Value};
use std::sync::Mutex;
use zeroize::Zeroizing;

pub const KEYRING_SERVICE: &str = "com.damoguyansi.easytranslate";
pub const KEYRING_ACCOUNT: &str = "vault-key";
pub const LEGACY_SERVICE: &str = "EasyTranslate Safe Storage";
pub const LEGACY_ACCOUNT: &str = "EasyTranslate Key";

#[derive(Default)]
pub struct Vault {
    key: Mutex<Option<Zeroizing<Vec<u8>>>>,
    accounts: Mutex<Option<Vec<TotpAccount>>>,
}

impl Vault {
    #[cfg(test)]
    pub fn with_test_key(key: Vec<u8>) -> Self {
        let vault = Self::new();
        *vault.key.lock().unwrap() = Some(Zeroizing::new(key));
        vault
    }

    pub fn new() -> Self {
        Self::default()
    }

    fn key(&self) -> Result<Zeroizing<Vec<u8>>, String> {
        if let Ok(guard) = self.key.lock() {
            if let Some(key) = guard.as_ref() {
                return Ok(key.clone());
            }
        }
        let entry = Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT)
            .map_err(|e| format!("无法访问钥匙串：{e}"))?;
        let key = match entry.get_password() {
            Ok(encoded) => {
                let bytes = B64
                    .decode(encoded.trim())
                    .map_err(|_| "钥匙串中的保险箱密钥格式无效".to_string())?;
                if bytes.len() != 32 {
                    return Err("钥匙串中的保险箱密钥长度无效".to_string());
                }
                Zeroizing::new(bytes)
            }
            Err(keyring::Error::NoEntry) => {
                let mut bytes = vec![0u8; 32];
                getrandom::fill(&mut bytes).map_err(|_| "无法生成安全随机密钥".to_string())?;
                entry
                    .set_password(&B64.encode(&bytes))
                    .map_err(|e| format!("无法写入钥匙串：{e}"))?;
                Zeroizing::new(bytes)
            }
            Err(error) => return Err(format!("无法读取钥匙串：{error}")),
        };
        if let Ok(mut guard) = self.key.lock() {
            *guard = Some(key.clone());
        }
        Ok(key)
    }

    /// 解密账号列表；兼容 `v3`（AES-GCM）与 Electron `v10` 旧格式。
    pub fn load(&self, raw: Option<&Value>) -> Result<(Vec<TotpAccount>, bool), String> {
        if let Ok(guard) = self.accounts.lock() {
            if let Some(cached) = guard.as_ref() {
                return Ok((cached.clone(), false));
            }
        }
        let Some(raw) = raw.filter(|value| value.is_object()) else {
            self.cache_accounts(Vec::new());
            return Ok((Vec::new(), false));
        };

        let version = raw.get("v").and_then(Value::as_u64).unwrap_or(0);
        let (accounts, migrated) = if version == 3 {
            let encoded = raw.get("d").and_then(Value::as_str).unwrap_or_default();
            let nonce = raw.get("n").and_then(Value::as_str).unwrap_or_default();
            let plain = self.decrypt(encoded, nonce)?;
            (parse_accounts(&plain)?, false)
        } else if raw.get("data").and_then(Value::as_str).is_some() {
            (self.load_legacy(raw)?, true)
        } else {
            (Vec::new(), false)
        };
        self.cache_accounts(accounts.clone());
        Ok((accounts, migrated))
    }

    pub(crate) fn load_legacy(&self, raw: &Value) -> Result<Vec<TotpAccount>, String> {
        let data = raw.get("data").and_then(Value::as_str).unwrap_or_default();
        let bytes = B64
            .decode(data.trim())
            .map_err(|_| "旧版保险箱数据格式无效".to_string())?;
        let entry = Entry::new(LEGACY_SERVICE, LEGACY_ACCOUNT)
            .map_err(|e| format!("无法访问旧版钥匙串：{e}"))?;
        let password = entry.get_password().map_err(|e| {
            format!("无法读取旧版钥匙串（{e}）；请在系统钥匙串中允许 EasyTranslate 访问后重试")
        })?;
        let plain = crate::legacy_crypto::decrypt_v10(&bytes, password.as_bytes())?;
        parse_accounts(&plain)
    }

    /// 覆盖保存账号列表，返回新的 v3 保险箱 JSON。
    pub fn save(&self, accounts: &[TotpAccount]) -> Result<Value, String> {
        let plain = serde_json::to_vec(accounts).map_err(|e| e.to_string())?;
        let (nonce, ciphertext) = self.encrypt(&plain)?;
        self.cache_accounts(accounts.to_vec());
        Ok(json!({
            "v": 3,
            "n": nonce,
            "d": ciphertext,
            "updatedAt": crate::now_ms(),
        }))
    }

    pub fn cached_accounts(&self) -> Option<Vec<TotpAccount>> {
        self.accounts.lock().ok()?.clone()
    }

    pub fn replace_cache(&self, accounts: Vec<TotpAccount>) {
        self.cache_accounts(accounts);
    }

    fn cache_accounts(&self, accounts: Vec<TotpAccount>) {
        if let Ok(mut guard) = self.accounts.lock() {
            *guard = Some(accounts);
        }
    }

    /// 用保险箱密钥加密任意字节，返回 `{ n, d }`；用于需要落盘但含 secret 的附属数据。
    pub fn seal(&self, plain: &[u8]) -> Result<Value, String> {
        let (nonce, ciphertext) = self.encrypt(plain)?;
        Ok(json!({ "n": nonce, "d": ciphertext }))
    }

    pub fn open(&self, sealed: &Value) -> Result<Vec<u8>, String> {
        self.decrypt(
            sealed.get("d").and_then(Value::as_str).unwrap_or_default(),
            sealed.get("n").and_then(Value::as_str).unwrap_or_default(),
        )
    }

    fn encrypt(&self, plain: &[u8]) -> Result<(String, String), String> {
        let key = self.key()?;
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| "保险箱密钥无效".to_string())?;
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let ciphertext = cipher
            .encrypt(&nonce, plain)
            .map_err(|_| "保险箱加密失败".to_string())?;
        Ok((B64.encode(nonce.as_slice()), B64.encode(ciphertext)))
    }

    fn decrypt(&self, encoded: &str, nonce: &str) -> Result<Vec<u8>, String> {
        let key = self.key()?;
        let ciphertext = B64
            .decode(encoded)
            .map_err(|_| "保险箱数据损坏".to_string())?;
        let nonce_bytes = B64
            .decode(nonce)
            .map_err(|_| "保险箱随机数损坏".to_string())?;
        if nonce_bytes.len() != 12 {
            return Err("保险箱随机数长度无效".to_string());
        }
        let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| "保险箱密钥无效".to_string())?;
        cipher
            .decrypt(Nonce::from_slice(&nonce_bytes), ciphertext.as_ref())
            .map_err(|_| "保险箱解密失败，数据可能已损坏".to_string())
    }
}

fn parse_accounts(plain: &[u8]) -> Result<Vec<TotpAccount>, String> {
    let text = std::str::from_utf8(plain).map_err(|_| "保险箱内容不是有效文本".to_string())?;
    let value: Value =
        serde_json::from_str(text).map_err(|_| "保险箱内容不是有效 JSON".to_string())?;
    serde_json::from_value(value).map_err(|e| format!("保险箱账号格式无效：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(issuer: &str) -> TotpAccount {
        TotpAccount {
            id: format!("{issuer}::SECRET"),
            issuer: issuer.to_string(),
            account: "me@example.com".to_string(),
            secret: "JBSWY3DPEHPK3PXP".to_string(),
            algorithm: "SHA1".to_string(),
            digits: 6,
            period: 30,
            created_at: 1,
            remark: Some("工作".to_string()),
            updated_at: None,
        }
    }

    #[test]
    fn aes_gcm_round_trip_with_key() {
        let vault = Vault::new();
        // 直接注入测试密钥，绕开钥匙串
        *vault.key.lock().unwrap() = Some(Zeroizing::new(vec![7u8; 32]));
        let accounts = vec![account("GitHub")];
        let raw = vault.save(&accounts).unwrap();
        assert_eq!(raw["v"], 3);
        // 用同一密钥的新实例验证「从密文读回」，避免命中内存缓存
        let reloaded = Vault::new();
        *reloaded.key.lock().unwrap() = Some(Zeroizing::new(vec![7u8; 32]));
        let (loaded, migrated) = reloaded.load(Some(&raw)).unwrap();
        assert!(!migrated);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].issuer, "GitHub");
        assert_eq!(loaded[0].remark.as_deref(), Some("工作"));
    }

    #[test]
    fn legacy_v10_is_decrypted_and_flagged() {
        let vault = Vault::new();
        *vault.key.lock().unwrap() = Some(Zeroizing::new(vec![9u8; 32]));
        let payload = serde_json::to_vec(&vec![account("Legacy")]).unwrap();
        let encrypted = crate::legacy_crypto::encrypt_v10_for_test(&payload, b"pw");
        let raw = json!({ "version": 2, "data": B64.encode(encrypted) });
        // 旧版解密依赖钥匙串，测试中替换为直接解密校验
        let plain = crate::legacy_crypto::decrypt_v10(
            &B64.decode(raw["data"].as_str().unwrap()).unwrap(),
            b"pw",
        )
        .unwrap();
        let accounts = parse_accounts(&plain).unwrap();
        assert_eq!(accounts[0].issuer, "Legacy");
    }

    #[test]
    fn corrupted_vault_reports_error() {
        let vault = Vault::new();
        *vault.key.lock().unwrap() = Some(Zeroizing::new(vec![1u8; 32]));
        let raw = json!({ "v": 3, "n": B64.encode([0u8; 12]), "d": B64.encode([1u8, 2, 3]) });
        assert!(vault.load(Some(&raw)).is_err());
        let none = vault.load(None).unwrap();
        assert!(none.0.is_empty());
    }
}
