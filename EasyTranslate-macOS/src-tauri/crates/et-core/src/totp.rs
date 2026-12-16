//! TOTP 验证码：otpauth:// 解析、Google Authenticator 迁移导入、账号合并与验证码生成。

use crate::codec::url_decode;
use crate::error::{CoreError, CoreResult};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Sha256, Sha512};

pub const DEFAULT_PERIOD: u32 = 30;
pub const DEFAULT_DIGITS: u8 = 6;
pub const DEFAULT_ALGORITHM: &str = "SHA1";
const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TotpAccount {
    pub id: String,
    pub issuer: String,
    pub account: String,
    pub secret: String,
    pub algorithm: String,
    pub digits: u8,
    pub period: u32,
    #[serde(alias = "created_at")]
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remark: Option<String>,
    /// 同步用最后修改时间（毫秒），不参与 UI 展示。
    #[serde(
        rename = "_ts",
        alias = "updated_at",
        alias = "updatedAt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub updated_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TotpCode {
    pub id: String,
    pub code: String,
    pub remaining: u32,
    pub period: u32,
}

pub fn normalize_secret(secret: &str) -> String {
    secret
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect::<String>()
        .trim_end_matches('=')
        .to_ascii_uppercase()
}

pub fn base32_decode(secret: &str) -> CoreResult<Vec<u8>> {
    let clean = normalize_secret(secret);
    if clean.is_empty()
        || !clean
            .chars()
            .all(|c| c.is_ascii_uppercase() || ('2'..='7').contains(&c))
    {
        return Err(CoreError::invalid("密钥不是有效的 Base32 字符串"));
    }
    let mut bytes = Vec::with_capacity(clean.len() * 5 / 8);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for ch in clean.bytes() {
        let value = B32
            .iter()
            .position(|&b| b == ch)
            .ok_or_else(|| CoreError::invalid("密钥不是有效的 Base32 字符串"))?
            as u32;
        buffer = (buffer << 5) | value;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            bytes.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    Ok(bytes)
}

pub fn base32_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 8 / 5 + 1);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for &b in bytes {
        buffer = (buffer << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(B32[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(B32[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

pub fn make_account_id(secret: &str, issuer: &str, account: &str) -> String {
    format!("{}:{}:{}", issuer, account, normalize_secret(secret))
}

#[derive(Debug, Clone, Default)]
pub struct AccountInput {
    pub issuer: String,
    pub account: String,
    pub secret: String,
    pub algorithm: Option<String>,
    pub digits: Option<u8>,
    pub period: Option<u32>,
}

fn build_account(input: AccountInput) -> CoreResult<TotpAccount> {
    let secret = normalize_secret(&input.secret);
    base32_decode(&secret)?;
    let algorithm = input
        .algorithm
        .unwrap_or_else(|| DEFAULT_ALGORITHM.to_string())
        .to_ascii_uppercase()
        .replace('-', "");
    let digits = input.digits.unwrap_or(DEFAULT_DIGITS);
    let period = input.period.unwrap_or(DEFAULT_PERIOD);
    if !matches!(algorithm.as_str(), "SHA1" | "SHA256" | "SHA512") {
        return Err(CoreError::invalid(format!("不支持的算法：{algorithm}")));
    }
    if !matches!(digits, 6..=8) {
        return Err(CoreError::invalid("验证码位数仅支持 6、7、8 位"));
    }
    if !(5..=300).contains(&period) {
        return Err(CoreError::invalid("刷新周期无效"));
    }
    let issuer = input.issuer.trim().to_string();
    let account = input.account.trim().to_string();
    let label = if !issuer.is_empty() {
        issuer.clone()
    } else if !account.is_empty() {
        account.clone()
    } else {
        "Authenticator".to_string()
    };
    let id = make_account_id(&secret, &issuer, &account);
    Ok(TotpAccount {
        id,
        issuer: label,
        account,
        secret,
        algorithm,
        digits,
        period,
        created_at: crate::codec::now_millis(),
        remark: None,
        updated_at: None,
    })
}

pub fn create_manual_account(fields: AccountInput) -> CoreResult<TotpAccount> {
    if normalize_secret(&fields.secret).is_empty() {
        return Err(CoreError::invalid("请输入密钥"));
    }
    build_account(fields)
}

fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            (
                k.to_string(),
                url_decode(v).unwrap_or_else(|_| v.to_string()),
            )
        })
        .collect()
}

fn query_get<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

pub fn parse_otpauth_uri(uri: &str) -> CoreResult<TotpAccount> {
    let raw = uri.trim();
    if raw.is_empty() {
        return Err(CoreError::invalid("内容为空"));
    }
    let lower = raw.to_ascii_lowercase();
    if !lower.starts_with("otpauth://") {
        return Err(CoreError::invalid("不是有效的 otpauth:// 链接"));
    }
    let rest = &raw["otpauth://".len()..];
    let (head, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (kind, label_raw) = head.split_once('/').unwrap_or((head, ""));
    if !kind.eq_ignore_ascii_case("totp") {
        return Err(CoreError::invalid("仅支持 TOTP 类型"));
    }
    let params = parse_query(query);
    let secret =
        query_get(&params, "secret").ok_or_else(|| CoreError::invalid("缺少 secret 参数"))?;
    let label = url_decode(label_raw).unwrap_or_else(|_| label_raw.to_string());
    let (label_issuer, label_account) = match label.split_once(':') {
        Some((i, a)) => (i.to_string(), a.to_string()),
        None => (String::new(), label.clone()),
    };
    let issuer = query_get(&params, "issuer")
        .map(str::to_string)
        .unwrap_or(label_issuer);
    let digits = query_get(&params, "digits").and_then(|d| d.parse::<u8>().ok());
    let period = query_get(&params, "period").and_then(|p| p.parse::<u32>().ok());
    build_account(AccountInput {
        issuer,
        account: label_account.trim().to_string(),
        secret: secret.to_string(),
        algorithm: query_get(&params, "algorithm").map(str::to_string),
        digits,
        period,
    })
}

/* ---------- Google Authenticator 导出：otpauth-migration://offline?data=... ---------- */

fn read_varint(buf: &[u8], pos: &mut usize) -> CoreResult<u64> {
    let mut result: u64 = 0;
    let mut shift = 0u32;
    loop {
        if *pos >= buf.len() {
            return Err(CoreError::invalid("迁移数据已损坏"));
        }
        let b = buf[*pos];
        *pos += 1;
        result = result.wrapping_add(((b & 0x7f) as u64) << shift);
        if b & 0x80 == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift >= 64 {
            return Err(CoreError::invalid("迁移数据已损坏"));
        }
    }
}

#[derive(Debug)]
enum Field {
    Int(u64),
    Bytes(Vec<u8>),
}

fn read_message(buf: &[u8]) -> CoreResult<Vec<(u64, Field)>> {
    let mut fields = Vec::new();
    let mut pos = 0usize;
    while pos < buf.len() {
        let key = read_varint(buf, &mut pos)?;
        let field = key >> 3;
        let wire = key & 7;
        match wire {
            0 => {
                let v = read_varint(buf, &mut pos)?;
                fields.push((field, Field::Int(v)));
            }
            2 => {
                let len = read_varint(buf, &mut pos)? as usize;
                if pos + len > buf.len() {
                    return Err(CoreError::invalid("迁移数据已损坏"));
                }
                fields.push((field, Field::Bytes(buf[pos..pos + len].to_vec())));
                pos += len;
            }
            5 => {
                if pos + 4 > buf.len() {
                    return Err(CoreError::invalid("迁移数据已损坏"));
                }
                pos += 4;
            }
            1 => {
                if pos + 8 > buf.len() {
                    return Err(CoreError::invalid("迁移数据已损坏"));
                }
                pos += 8;
            }
            _ => return Err(CoreError::invalid("迁移数据已损坏")),
        }
    }
    Ok(fields)
}

fn decode_base64ish(data: &str) -> CoreResult<Vec<u8>> {
    let mut s: String = data
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .replace('-', "+")
        .replace('_', "/");
    while s.len() % 4 != 0 {
        s.push('=');
    }
    STANDARD
        .decode(s.as_bytes())
        .map_err(|_| CoreError::invalid("迁移二维码数据无效"))
}

pub fn parse_migration_uri(uri: &str) -> CoreResult<Vec<TotpAccount>> {
    let raw = uri.trim();
    let (_head, query) = raw.split_once('?').unwrap_or((raw, ""));
    let params = parse_query(query);
    let data =
        query_get(&params, "data").ok_or_else(|| CoreError::invalid("迁移二维码缺少 data 参数"))?;
    let buf = decode_base64ish(data)?;

    let alg_map = ["SHA1", "SHA256", "SHA512"];
    let mut accounts = Vec::new();
    for (field, payload) in read_message(&buf)? {
        if field != 1 {
            continue;
        }
        let Field::Bytes(otp) = payload else { continue };
        let mut secret: Option<Vec<u8>> = None;
        let mut name = String::new();
        let mut issuer = String::new();
        let mut algorithm = 1u64;
        let mut digits = 1u64;
        let mut otp_type = 2u64;
        for (f, value) in read_message(&otp)? {
            match (f, value) {
                (1, Field::Bytes(v)) => secret = Some(v),
                (2, Field::Bytes(v)) => name = String::from_utf8_lossy(&v).to_string(),
                (3, Field::Bytes(v)) => issuer = String::from_utf8_lossy(&v).to_string(),
                (4, Field::Int(v)) => algorithm = v,
                (5, Field::Int(v)) => digits = v,
                (6, Field::Int(v)) => otp_type = v,
                _ => {}
            }
        }
        if otp_type != 2 {
            continue; // 只导入 TOTP
        }
        let Some(secret) = secret else { continue };
        if secret.is_empty() {
            continue;
        }
        let mut account_name = name;
        if !issuer.is_empty() {
            let prefix = format!("{issuer}:");
            if let Some(rest) = account_name.strip_prefix(&prefix) {
                account_name = rest.to_string();
            }
        }
        accounts.push(build_account(AccountInput {
            issuer,
            account: account_name,
            secret: base32_encode(&secret),
            algorithm: Some(
                alg_map
                    .get((algorithm as usize).saturating_sub(1))
                    .unwrap_or(&"SHA1")
                    .to_string(),
            ),
            digits: Some(if digits == 2 { 8 } else { 6 }),
            period: Some(30),
        })?);
    }
    if accounts.is_empty() {
        return Err(CoreError::invalid("迁移二维码中没有可导入的 TOTP 账号"));
    }
    Ok(accounts)
}

pub fn parse_auth_payload(text: &str) -> CoreResult<Vec<TotpAccount>> {
    let raw = text.trim();
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("otpauth-migration:") {
        return parse_migration_uri(raw);
    }
    if lower.starts_with("otpauth:") {
        return Ok(vec![parse_otpauth_uri(raw)?]);
    }
    Err(CoreError::invalid(
        "未识别到 Authenticator 二维码或 otpauth:// 链接",
    ))
}

/// 合并新账号：同 id 覆盖（保留备注），新账号置顶。
pub fn merge_accounts(existing: &[TotpAccount], incoming: Vec<TotpAccount>) -> Vec<TotpAccount> {
    let mut list: Vec<TotpAccount> = existing.to_vec();
    let mut added: Vec<TotpAccount> = Vec::new();
    for mut account in incoming {
        if let Some(idx) = list.iter().position(|a| a.id == account.id) {
            if list[idx].remark.is_some() {
                account.remark = list[idx].remark.clone();
            }
            list.remove(idx);
        }
        added.push(account);
    }
    added.extend(list);
    added
}

pub fn reorder_accounts(accounts: &[TotpAccount], ordered_ids: &[String]) -> Vec<TotpAccount> {
    let mut pool: Vec<TotpAccount> = accounts.to_vec();
    let mut out: Vec<TotpAccount> = Vec::with_capacity(accounts.len());
    for id in ordered_ids {
        if let Some(idx) = pool.iter().position(|a| a.id == *id) {
            out.push(pool.remove(idx));
        }
    }
    out.extend(pool);
    out
}

pub fn totp_remaining(account: &TotpAccount, now_ms: i64) -> u32 {
    let period = if account.period == 0 {
        DEFAULT_PERIOD
    } else {
        account.period
    };
    let secs = now_ms.div_euclid(1000) as u64;
    (period as u64 - (secs % period as u64)) as u32
}

pub fn normalize_remark(value: &str) -> String {
    value.trim().chars().take(20).collect()
}

fn hmac_digest(algorithm: &str, key: &[u8], msg: &[u8]) -> CoreResult<Vec<u8>> {
    macro_rules! sign {
        ($digest:ty) => {{
            let mut mac = Hmac::<$digest>::new_from_slice(key)
                .map_err(|_| CoreError::msg("HMAC 初始化失败"))?;
            mac.update(msg);
            Ok(mac.finalize().into_bytes().to_vec())
        }};
    }
    match algorithm {
        "SHA256" => sign!(Sha256),
        "SHA512" => sign!(Sha512),
        _ => sign!(Sha1),
    }
}

pub fn generate_totp(account: &TotpAccount, now_ms: i64) -> CoreResult<String> {
    let period = if account.period == 0 {
        DEFAULT_PERIOD
    } else {
        account.period
    };
    let counter = (now_ms.div_euclid(1000) as u64) / period as u64;
    let mut msg = [0u8; 8];
    msg[..8].copy_from_slice(&counter.to_be_bytes());
    let key = base32_decode(&account.secret)?;
    let digest = hmac_digest(&account.algorithm, &key, &msg)?;
    let offset = (digest[digest.len() - 1] & 0x0f) as usize;
    if offset + 4 > digest.len() {
        return Err(CoreError::msg("验证码计算失败"));
    }
    let binary = ((digest[offset] & 0x7f) as u32) << 24
        | (digest[offset + 1] as u32) << 16
        | (digest[offset + 2] as u32) << 8
        | digest[offset + 3] as u32;
    let digits = if account.digits == 0 {
        DEFAULT_DIGITS
    } else {
        account.digits
    };
    let modulo = 10u32.pow(digits as u32);
    Ok(format!(
        "{:0width$}",
        binary % modulo,
        width = digits as usize
    ))
}

/// 一次 tick：批量生成所有账号的验证码，避免前端逐条 IPC。
pub fn tick(accounts: &[TotpAccount], now_ms: i64) -> Vec<TotpCode> {
    accounts
        .iter()
        .map(|a| TotpCode {
            id: a.id.clone(),
            code: generate_totp(a, now_ms).unwrap_or_else(|_| "ERROR".to_string()),
            remaining: totp_remaining(a, now_ms),
            period: if a.period == 0 {
                DEFAULT_PERIOD
            } else {
                a.period
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAW: &[u8] = b"12345678901234567890";

    #[test]
    fn rfc6238_vectors() {
        let secret = base32_encode(RAW);
        let account = TotpAccount {
            id: "t".into(),
            issuer: "t".into(),
            account: String::new(),
            secret,
            algorithm: "SHA1".into(),
            digits: 8,
            period: 30,
            created_at: 0,
            remark: None,
            updated_at: None,
        };
        assert_eq!(generate_totp(&account, 59_000).unwrap(), "94287082");
        assert_eq!(
            generate_totp(&account, 1_111_111_109_000).unwrap(),
            "07081804"
        );
        assert_eq!(
            generate_totp(&account, 20_000_000_000_000).unwrap(),
            "65353130"
        );
    }

    #[test]
    fn base32_round_trip_and_validation() {
        let bytes = [0u8, 1, 2, 250, 255, 7];
        assert_eq!(
            base32_decode(&base32_encode(&bytes)).unwrap(),
            bytes.to_vec()
        );
        assert!(base32_decode("!!!").is_err());
        assert_eq!(
            normalize_secret("jbsw y3dp ehpk 3pxp=="),
            "JBSWY3DPEHPK3PXP"
        );
    }

    #[test]
    fn accepts_snake_case_timestamps_from_older_imports() {
        let legacy_shape = serde_json::json!({
            "id": "GitHub::SECRET",
            "issuer": "GitHub",
            "account": "me@example.com",
            "secret": "JBSWY3DPEHPK3PXP",
            "algorithm": "SHA1",
            "digits": 6,
            "period": 30,
            "created_at": 1700000000000_i64,
            "updated_at": 1700000000001_i64
        });
        let account: TotpAccount = serde_json::from_value(legacy_shape).unwrap();
        assert_eq!(account.created_at, 1_700_000_000_000);
        assert_eq!(account.updated_at, Some(1_700_000_000_001));
        let saved = serde_json::to_value(&account).unwrap();
        assert_eq!(saved["createdAt"], 1_700_000_000_000_i64);
        assert_eq!(saved["_ts"], 1_700_000_000_001_i64);
        assert!(saved.get("created_at").is_none());
    }

    #[test]
    fn parses_otpauth_uri() {
        let a = parse_otpauth_uri(
            "otpauth://totp/GitHub:me%40x.com?secret=JBSWY3DPEHPK3PXP&issuer=GitHub&digits=6",
        )
        .unwrap();
        assert_eq!(a.issuer, "GitHub");
        assert_eq!(a.account, "me@x.com");
        assert_eq!(a.digits, 6);
        assert!(parse_otpauth_uri("otpauth://hotp/x?secret=JBSWY3DPEHPK3PXP").is_err());
        assert!(parse_otpauth_uri("https://example.com").is_err());
        assert!(parse_otpauth_uri("otpauth://totp/x").is_err());
    }

    fn varint(mut n: u64) -> Vec<u8> {
        let mut out = Vec::new();
        while n > 127 {
            out.push(((n & 0x7f) | 0x80) as u8);
            n >>= 7;
        }
        out.push(n as u8);
        out
    }

    fn bytes_field(num: u64, bytes: &[u8]) -> Vec<u8> {
        let mut out = varint((num << 3) | 2);
        out.extend(varint(bytes.len() as u64));
        out.extend_from_slice(bytes);
        out
    }

    fn int_field(num: u64, value: u64) -> Vec<u8> {
        let mut out = varint(num << 3);
        out.extend(varint(value));
        out
    }

    #[test]
    fn parses_migration_payload() {
        let mut otp = Vec::new();
        otp.extend(bytes_field(1, RAW));
        otp.extend(bytes_field(2, b"Acme:alice"));
        otp.extend(bytes_field(3, b"Acme"));
        otp.extend(int_field(4, 1));
        otp.extend(int_field(5, 1));
        otp.extend(int_field(6, 2));

        let mut payload = bytes_field(1, &otp);
        payload.extend(int_field(2, 1));
        let data = STANDARD.encode(&payload);
        let uri = format!(
            "otpauth-migration://offline?data={}",
            urlencoding(&data).unwrap()
        );
        let list = parse_migration_uri(&uri).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].issuer, "Acme");
        assert_eq!(list[0].account, "alice");
        assert_eq!(list[0].secret, base32_encode(RAW));
        assert_eq!(parse_auth_payload(&uri).unwrap().len(), 1);
    }

    fn urlencoding(s: &str) -> CoreResult<String> {
        Ok(crate::codec::url_encode(s))
    }

    #[test]
    fn manual_merge_and_reorder() {
        let a = create_manual_account(AccountInput {
            issuer: "A".into(),
            account: "x".into(),
            secret: "JBSW Y3DP EHPK 3PXP".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(a.secret, "JBSWY3DPEHPK3PXP");
        let b = create_manual_account(AccountInput {
            issuer: "B".into(),
            secret: "GEZDGNBV".into(),
            ..Default::default()
        })
        .unwrap();
        let mut with_remark = a.clone();
        with_remark.remark = Some("work".into());
        let merged = merge_accounts(&[with_remark, b.clone()], vec![a.clone()]);
        assert_eq!(merged[0].remark.as_deref(), Some("work"));
        assert_eq!(merged.len(), 2);
        let reordered = reorder_accounts(&merged, std::slice::from_ref(&b.id));
        assert_eq!(reordered[0].id, b.id);
        assert_eq!(totp_remaining(&a, 10_000), 20);
        assert_eq!(normalize_remark("  hello   "), "hello");
    }

    #[test]
    fn tick_batches_codes() {
        let a = create_manual_account(AccountInput {
            issuer: "A".into(),
            secret: "JBSWY3DPEHPK3PXP".into(),
            ..Default::default()
        })
        .unwrap();
        let codes = tick(&[a], 59_000);
        assert_eq!(codes.len(), 1);
        assert_eq!(codes[0].code.len(), 6);
    }
}
