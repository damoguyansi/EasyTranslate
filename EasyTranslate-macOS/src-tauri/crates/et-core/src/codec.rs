//! 编解码：Base64 / URL / HTML 实体 / Unicode 转义 / 时间戳 / 哈希。
//! 行为与错误文案对齐 v3 `src/core/codec.js`。

use crate::error::{CoreError, CoreResult};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc};
use serde::Serialize;
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha512};

/* ---------------- Base64 ---------------- */

fn base64_normalize(input: &str) -> CoreResult<String> {
    let mut s: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    if s.is_empty() {
        return Ok(s);
    }
    s = s.replace('-', "+").replace('_', "/");
    // 校验：只允许标准字符集，且 `=` 只能出现在结尾（最多 2 个）
    let trimmed = s.trim_end_matches('=');
    let pad = s.len() - trimmed.len();
    if pad > 2
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/')
    {
        return Err(CoreError::invalid("不是有效的 Base64 字符串"));
    }
    while s.len() % 4 != 0 {
        s.push('=');
    }
    Ok(s)
}

pub fn base64_encode(text: &str, url_safe: bool) -> String {
    let out = STANDARD.encode(text.as_bytes());
    if url_safe {
        out.replace('+', "-")
            .replace('/', "_")
            .trim_end_matches('=')
            .to_string()
    } else {
        out
    }
}

pub fn base64_decode(input: &str) -> CoreResult<String> {
    let s = base64_normalize(input)?;
    if s.is_empty() {
        return Ok(String::new());
    }
    let bytes = STANDARD
        .decode(s.as_bytes())
        .map_err(|_| CoreError::invalid("不是有效的 Base64 字符串"))?;
    String::from_utf8(bytes).map_err(|_| CoreError::invalid("解码结果不是 UTF-8 文本"))
}

/* ---------------- URL ---------------- */

fn is_unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
        )
}

/// 与 JavaScript `encodeURIComponent` 等价。
pub fn url_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for &b in text.as_bytes() {
        if is_unreserved(b) {
            out.push(b as char);
        } else {
            out.push('%');
            out.push_str(&format!("{b:02X}"));
        }
    }
    out
}

/// 与 JavaScript `decodeURIComponent(text.replace(/\+/g, ' '))` 等价。
pub fn url_decode(text: &str) -> CoreResult<String> {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                if i + 2 >= bytes.len() {
                    return Err(CoreError::invalid("不是有效的 URL 编码"));
                }
                let hi = hex_val(bytes[i + 1]);
                let lo = hex_val(bytes[i + 2]);
                match (hi, lo) {
                    (Some(h), Some(l)) => out.push(h * 16 + l),
                    _ => return Err(CoreError::invalid("不是有效的 URL 编码")),
                }
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| CoreError::invalid("不是有效的 URL 编码"))
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/* ---------------- HTML 实体 ---------------- */

pub fn html_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

pub fn html_unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(idx) = rest.find('&') {
        out.push_str(&rest[..idx]);
        rest = &rest[idx..];
        if let Some((decoded, consumed)) = decode_entity(rest) {
            out.push(decoded);
            rest = &rest[consumed..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

fn decode_entity(s: &str) -> Option<(char, usize)> {
    let end = s.find(';')?;
    if end > 12 {
        return None;
    }
    let body = &s[1..end];
    let consumed = end + 1;
    if let Some(hex) = body.strip_prefix("#x").or_else(|| body.strip_prefix("#X")) {
        let code = u32::from_str_radix(hex, 16).ok()?;
        return char::from_u32(code).map(|c| (c, consumed));
    }
    if let Some(dec) = body.strip_prefix('#') {
        let code: u32 = dec.parse().ok()?;
        return char::from_u32(code).map(|c| (c, consumed));
    }
    let c = match body {
        "quot" => '"',
        "apos" => '\'',
        "lt" => '<',
        "gt" => '>',
        "nbsp" => '\u{a0}',
        "amp" => '&',
        _ => return None,
    };
    Some((c, consumed))
}

/* ---------------- Unicode 转义 ---------------- */

pub fn unicode_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let code = ch as u32;
        if code < 0x80 {
            out.push(ch);
        } else if code <= 0xffff {
            out.push_str(&format!("\\u{code:04x}"));
        } else {
            let v = code - 0x1_0000;
            let hi = (v / 0x400) + 0xd800;
            let lo = (v % 0x400) + 0xdc00;
            out.push_str(&format!("\\u{hi:04x}\\u{lo:04x}"));
        }
    }
    out
}

pub fn unicode_unescape(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() && chars[i + 1] == 'u' {
            // \u{XXXX}
            if i + 2 < chars.len() && chars[i + 2] == '{' {
                if let Some(close) = chars[i + 3..].iter().position(|&c| c == '}') {
                    let hex: String = chars[i + 3..i + 3 + close].iter().collect();
                    if let Ok(code) = u32::from_str_radix(&hex, 16) {
                        out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                        i = i + 3 + close + 1;
                        continue;
                    }
                }
            }
            // \uXXXX（必要时合并代理对）
            if i + 5 < chars.len() {
                let hex: String = chars[i + 2..i + 6].iter().collect();
                if let Ok(code) = u32::from_str_radix(&hex, 16) {
                    if (0xd800..=0xdbff).contains(&code) {
                        // 尝试读取低位
                        if i + 11 < chars.len() && chars[i + 6] == '\\' && chars[i + 7] == 'u' {
                            let lo_hex: String = chars[i + 8..i + 12].iter().collect();
                            if let Ok(lo) = u32::from_str_radix(&lo_hex, 16) {
                                if (0xdc00..=0xdfff).contains(&lo) {
                                    let c = 0x1_0000 + ((code - 0xd800) << 10) + (lo - 0xdc00);
                                    out.push(char::from_u32(c).unwrap_or('\u{fffd}'));
                                    i += 12;
                                    continue;
                                }
                            }
                        }
                        out.push('\u{fffd}');
                        i += 6;
                        continue;
                    }
                    if (0xdc00..=0xdfff).contains(&code) {
                        out.push('\u{fffd}');
                        i += 6;
                        continue;
                    }
                    out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                    i += 6;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/* ---------------- 哈希 ---------------- */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashAlgorithm {
    Sha1,
    Sha256,
    Sha512,
}

impl HashAlgorithm {
    pub fn parse(name: &str) -> CoreResult<Self> {
        match name.trim().to_ascii_uppercase().as_str() {
            "SHA-1" | "SHA1" => Ok(Self::Sha1),
            "SHA-256" | "SHA256" => Ok(Self::Sha256),
            "SHA-512" | "SHA512" => Ok(Self::Sha512),
            other => Err(CoreError::invalid(format!("不支持的哈希算法：{other}"))),
        }
    }
}

pub fn hash_text(text: &str, algorithm: HashAlgorithm) -> String {
    let bytes = text.as_bytes();
    let digest: Vec<u8> = match algorithm {
        HashAlgorithm::Sha1 => Sha1::digest(bytes).to_vec(),
        HashAlgorithm::Sha256 => Sha256::digest(bytes).to_vec(),
        HashAlgorithm::Sha512 => Sha512::digest(bytes).to_vec(),
    };
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/* ---------------- 时间戳 ---------------- */

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimeInfo {
    pub seconds: i64,
    pub millis: i64,
    pub local: String,
    pub iso: String,
    pub relative: String,
}

fn pad2(n: u32) -> String {
    format!("{n:02}")
}

pub fn format_date(dt: &DateTime<Local>) -> String {
    format!(
        "{}-{}-{} {}:{}:{}",
        dt.year(),
        pad2(dt.month()),
        pad2(dt.day()),
        pad2(dt.hour()),
        pad2(dt.minute()),
        pad2(dt.second())
    )
}

/// 解析时间戳或日期字符串，返回统一信息。
pub fn parse_time(input: &str) -> CoreResult<TimeInfo> {
    let raw = input.trim();
    if raw.is_empty() {
        return Err(CoreError::invalid("请输入时间戳或日期"));
    }
    let ms = parse_to_millis(raw).ok_or_else(|| CoreError::invalid("无法识别的时间格式"))?;
    Ok(time_info_from_millis(ms))
}

pub fn time_info_from_millis(ms: i64) -> TimeInfo {
    let dt: DateTime<Local> = Local
        .timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(|| Local.timestamp_millis_opt(0).unwrap());
    let iso = dt
        .with_timezone(&Utc)
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    TimeInfo {
        seconds: ms.div_euclid(1000),
        millis: ms,
        local: format_date(&dt),
        iso,
        relative: relative_time(ms, now_millis()),
    }
}

pub fn now_millis() -> i64 {
    Utc::now().timestamp_millis()
}

fn parse_to_millis(raw: &str) -> Option<i64> {
    // 纯数字：<=10 位按秒，<=13 位按毫秒，更长按微秒/纳秒折算
    let numeric = {
        let body = raw.strip_prefix('-').unwrap_or(raw);
        !body.is_empty()
            && body.chars().all(|c| c.is_ascii_digit() || c == '.')
            && body.matches('.').count() <= 1
    };
    if numeric {
        let n: f64 = raw.parse().ok()?;
        let int_len = raw
            .trim_start_matches('-')
            .split('.')
            .next()
            .unwrap_or("")
            .len();
        return Some(if int_len <= 10 {
            (n * 1000.0).round() as i64
        } else if int_len <= 13 {
            n.round() as i64
        } else {
            (n / 1000.0).round() as i64
        });
    }

    let normalized = raw.replace('T', " ");
    let candidates = [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d",
        "%Y/%m/%d %H:%M:%S",
        "%Y/%m/%d",
    ];
    for fmt in candidates {
        if let Ok(naive) = NaiveDateTime::parse_from_str(&normalized, fmt) {
            return local_from_naive(naive);
        }
        if let Ok(date) = NaiveDate::parse_from_str(&normalized, fmt) {
            let naive = date.and_hms_opt(0, 0, 0)?;
            return local_from_naive(naive);
        }
    }
    // RFC3339 / 带时区
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Some(dt.timestamp_millis());
    }
    // JS `Date.parse` 的宽松形式：`2024-01-02 03:04:05.123`
    if let Ok(naive) = NaiveDateTime::parse_from_str(&normalized, "%Y-%m-%d %H:%M:%S%.3f") {
        return local_from_naive(naive);
    }
    None
}

fn local_from_naive(naive: NaiveDateTime) -> Option<i64> {
    // 夏令时重复时刻取较早的一个；不存在的时刻顺延一小时。
    match Local.from_local_datetime(&naive) {
        chrono::offset::LocalResult::Single(dt) => Some(dt.timestamp_millis()),
        chrono::offset::LocalResult::Ambiguous(a, _) => Some(a.timestamp_millis()),
        chrono::offset::LocalResult::None => Local
            .from_local_datetime(&(naive + chrono::Duration::hours(1)))
            .single()
            .map(|d| d.timestamp_millis()),
    }
}

pub fn relative_time(ms: i64, now: i64) -> String {
    let diff = ((ms - now) as f64 / 1000.0).round() as i64;
    let abs = diff.abs();
    if abs < 5 {
        return "刚刚".to_string();
    }
    let units: [(i64, &str); 6] = [
        (31_536_000, "年"),
        (2_592_000, "个月"),
        (86_400, "天"),
        (3_600, "小时"),
        (60, "分钟"),
        (1, "秒"),
    ];
    for (sec, name) in units {
        if abs >= sec {
            let v = abs / sec;
            return if diff < 0 {
                format!("{v} {name}前")
            } else {
                format!("{v} {name}后")
            };
        }
    }
    "刚刚".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trip() {
        let s = "你好, EasyTranslate 🚀";
        assert_eq!(base64_decode(&base64_encode(s, false)).unwrap(), s);
        let safe = base64_encode("???>>>", true);
        assert!(!safe.contains(['+', '/', '=']));
        assert_eq!(base64_decode(&safe).unwrap(), "???>>>");
        assert!(base64_decode("***").is_err());
        assert!(base64_decode("aGVsbG8=extra=").is_err());
        assert_eq!(base64_decode("").unwrap(), "");
    }

    #[test]
    fn url_html_unicode() {
        assert_eq!(url_decode(&url_encode("a b&c=中")).unwrap(), "a b&c=中");
        assert_eq!(url_encode("a b&c=中"), "a%20b%26c%3D%E4%B8%AD");
        assert_eq!(url_decode("a+b").unwrap(), "a b");
        assert!(url_decode("%zz").is_err());
        assert_eq!(
            html_unescape(&html_escape("<a href=\"x\">&</a>")),
            "<a href=\"x\">&</a>"
        );
        assert_eq!(html_unescape("&#20013;&#x6587;&nbsp;"), "中文\u{a0}");
        assert_eq!(unicode_escape("中a"), "\\u4e2da");
        assert_eq!(unicode_unescape(&unicode_escape("中文😀")), "中文😀");
        assert_eq!(unicode_unescape("\\u{1f600}"), "😀");
        assert_eq!(unicode_unescape("\\ud83d\\ude00"), "😀");
    }

    #[test]
    fn time_parsing() {
        assert_eq!(parse_time("1700000000").unwrap().millis, 1_700_000_000_000);
        assert_eq!(parse_time("1700000000000").unwrap().seconds, 1_700_000_000);
        let t = parse_time("2024-01-02 03:04:05").unwrap();
        assert!(t.local.starts_with("2024-01-02 03:04:05"), "{}", t.local);
        assert!(parse_time("not a date").is_err());
        assert_eq!(relative_time(1000, 1000), "刚刚");
        assert_eq!(relative_time(0, 60_000), "1 分钟前");
        assert_eq!(relative_time(120_000, 0), "2 分钟后");
    }

    #[test]
    fn hashing() {
        assert_eq!(
            hash_text("abc", HashAlgorithm::Sha256),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hash_text("", HashAlgorithm::Sha1),
            "da39a3ee5e6b4b0d3255bfef95601890afd80709"
        );
    }
}
