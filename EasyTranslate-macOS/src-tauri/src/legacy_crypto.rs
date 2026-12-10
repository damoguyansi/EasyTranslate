//! Electron safeStorage（Chromium OSCrypt）兼容解密。
//!
//! macOS 上 Electron 使用：PBKDF2-HMAC-SHA1(password, "saltysalt", 1003, 16) 派生密钥，
//! AES-128-CBC、IV 为 16 个空格、PKCS#7 填充，密文前缀 `v10`。

use aes::Aes128;
use cbc::cipher::block_padding::Pkcs7;
#[cfg(test)]
use cbc::cipher::BlockEncryptMut;
use cbc::cipher::{BlockDecryptMut, KeyIvInit};
use sha1::Sha1;

type Aes128CbcDecryptor = cbc::Decryptor<Aes128>;
#[cfg(test)]
type Aes128CbcEncryptor = cbc::Encryptor<Aes128>;

const SALT: &[u8] = b"saltysalt";
const ITERATIONS: u32 = 1003;
const IV: [u8; 16] = [b' '; 16];
const PREFIX: &[u8] = b"v10";

pub fn derive_key(password: &[u8]) -> [u8; 16] {
    let mut key = [0u8; 16];
    pbkdf2::pbkdf2_hmac::<Sha1>(password, SALT, ITERATIONS, &mut key);
    key
}

pub fn decrypt_v10(encrypted: &[u8], password: &[u8]) -> Result<Vec<u8>, String> {
    if encrypted.len() <= PREFIX.len() || !encrypted.starts_with(PREFIX) {
        return Err("不是 Chromium v10 加密数据".to_string());
    }
    let key = derive_key(password);
    let cipher = Aes128CbcDecryptor::new(&key.into(), &IV.into());
    let mut buffer = encrypted[PREFIX.len()..].to_vec();
    let plain = cipher
        .decrypt_padded_mut::<Pkcs7>(&mut buffer)
        .map_err(|_| "旧版保险箱解密失败（数据可能已损坏）".to_string())?;
    Ok(plain.to_vec())
}

#[cfg(test)]
pub fn encrypt_v10_for_test(plain: &[u8], password: &[u8]) -> Vec<u8> {
    let key = derive_key(password);
    let cipher = Aes128CbcEncryptor::new(&key.into(), &IV.into());
    let mut buffer = vec![0u8; plain.len() + 16];
    buffer[..plain.len()].copy_from_slice(plain);
    let encrypted = cipher
        .encrypt_padded_mut::<Pkcs7>(&mut buffer, plain.len())
        .expect("测试数据长度合法");
    let mut out = PREFIX.to_vec();
    out.extend_from_slice(encrypted);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v10_round_trip() {
        let password = b"keychain-password";
        let payload = r#"[{"id":"A::SECRET","issuer":"A","note":"中文"}]"#.as_bytes();
        let encrypted = encrypt_v10_for_test(payload, password);
        assert!(encrypted.starts_with(b"v10"));
        assert_eq!(decrypt_v10(&encrypted, password).unwrap(), payload);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(decrypt_v10(b"v11abc", b"x").is_err());
        assert!(decrypt_v10(b"", b"x").is_err());
        let mut broken = encrypt_v10_for_test(b"hello world, long enough", b"pw");
        let last = broken.len() - 1;
        broken[last] ^= 0xff;
        assert!(decrypt_v10(&broken, b"pw").is_err());
    }
}
