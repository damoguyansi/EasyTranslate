//! 密码生成：加密安全随机数 + 拒绝采样（无取模偏差），保证每个已选字符类至少出现一次。

use crate::error::{CoreError, CoreResult};
use serde::{Deserialize, Serialize};

pub const CHARSET_NUMBERS: &str = "0123456789";
pub const CHARSET_LOWERCASE: &str = "abcdefghijklmnopqrstuvwxyz";
pub const CHARSET_UPPERCASE: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
pub const CHARSET_SYMBOLS: &str = "!@#$%^&*()_+-=[]{}|;:,.<>?";
pub const SIMILAR_CHARS: &str = "il1Lo0O";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PasswordOptions {
    pub length: usize,
    pub numbers: bool,
    pub lowercase: bool,
    pub uppercase: bool,
    pub symbols: bool,
    pub exclude_similar: bool,
    pub exclude: String,
}

impl Default for PasswordOptions {
    fn default() -> Self {
        Self {
            length: 16,
            numbers: true,
            lowercase: true,
            uppercase: true,
            symbols: false,
            exclude_similar: true,
            exclude: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PasswordStrength {
    pub bits: u32,
    pub level: u8,
    pub label: String,
}

/// 返回 `[0, max)` 的无偏随机整数。
fn random_below(max: usize) -> CoreResult<usize> {
    debug_assert!(max > 0);
    let max = max as u64;
    let limit = ((1u64 << 32) / max) * max;
    loop {
        let value = getrandom::u32().map_err(|_| CoreError::msg("无法获取安全随机数"))?;
        if (value as u64) < limit {
            return Ok((value as u64 % max) as usize);
        }
    }
}

fn banned_set(opts: &PasswordOptions) -> Vec<char> {
    let mut out: Vec<char> = Vec::new();
    if opts.exclude_similar {
        out.extend(SIMILAR_CHARS.chars());
    }
    out.extend(opts.exclude.chars());
    out
}

/// 每个已启用的字符类一份字符池（已剔除被排除字符）。
pub fn build_pools(opts: &PasswordOptions) -> Vec<String> {
    let banned = banned_set(opts);
    let mut pools = Vec::new();
    let groups = [
        (opts.numbers, CHARSET_NUMBERS),
        (opts.lowercase, CHARSET_LOWERCASE),
        (opts.uppercase, CHARSET_UPPERCASE),
        (opts.symbols, CHARSET_SYMBOLS),
    ];
    for (enabled, charset) in groups {
        if !enabled {
            continue;
        }
        let pool: String = charset.chars().filter(|c| !banned.contains(c)).collect();
        if !pool.is_empty() {
            pools.push(pool);
        }
    }
    pools
}

pub fn generate_password(opts: &PasswordOptions) -> CoreResult<String> {
    let length = opts.length.clamp(4, 128);
    let pools = build_pools(opts);
    if pools.is_empty() {
        return Err(CoreError::invalid("没有可用字符，请至少选择一种字符类型"));
    }
    let all: String = pools.concat();
    let all_chars: Vec<char> = all.chars().collect();
    let mut chars: Vec<char> = Vec::with_capacity(length);

    for pool in pools.iter().take(length) {
        let pool_chars: Vec<char> = pool.chars().collect();
        let idx = random_below(pool_chars.len())?;
        chars.push(pool_chars[idx]);
    }
    while chars.len() < length {
        let idx = random_below(all_chars.len())?;
        chars.push(all_chars[idx]);
    }
    // Fisher–Yates 洗牌，打散必选字符的位置
    for i in (1..chars.len()).rev() {
        let j = random_below(i + 1)?;
        chars.swap(i, j);
    }
    Ok(chars.into_iter().collect())
}

/// 一次生成主密码 + 若干候选，避免前端逐条 IPC。
pub fn generate_many(opts: &PasswordOptions, count: usize) -> CoreResult<Vec<String>> {
    let mut out = Vec::with_capacity(count + 1);
    for _ in 0..=count {
        out.push(generate_password(opts)?);
    }
    Ok(out)
}

/// 基于熵估计强度：bits = length * log2(字符池大小)。
pub fn password_strength(password: &str) -> PasswordStrength {
    if password.is_empty() {
        return PasswordStrength {
            bits: 0,
            level: 0,
            label: "—".to_string(),
        };
    }
    let mut pool = 0u32;
    if password.chars().any(|c| c.is_ascii_digit()) {
        pool += 10;
    }
    if password.chars().any(|c| c.is_ascii_lowercase()) {
        pool += 26;
    }
    if password.chars().any(|c| c.is_ascii_uppercase()) {
        pool += 26;
    }
    if password.chars().any(|c| !c.is_ascii_alphanumeric()) {
        pool += 26;
    }
    let pool = pool.max(2) as f64;
    let bits = (password.chars().count() as f64 * pool.log2()).round() as u32;
    let (level, label) = if bits >= 100 {
        (4, "极强")
    } else if bits >= 75 {
        (3, "强")
    } else if bits >= 50 {
        (2, "中等")
    } else {
        (1, "弱")
    };
    PasswordStrength {
        bits,
        level,
        label: label.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_requested_classes() {
        for _ in 0..50 {
            let opts = PasswordOptions {
                length: 12,
                symbols: true,
                exclude: "#".to_string(),
                ..Default::default()
            };
            let pw = generate_password(&opts).unwrap();
            assert_eq!(pw.chars().count(), 12);
            assert!(pw.chars().any(|c| c.is_ascii_digit()));
            assert!(pw.chars().any(|c| c.is_ascii_lowercase()));
            assert!(pw.chars().any(|c| c.is_ascii_uppercase()));
            assert!(pw.chars().any(|c| !c.is_ascii_alphanumeric()));
            assert!(!pw.chars().any(|c| SIMILAR_CHARS.contains(c) || c == '#'));
        }
    }

    #[test]
    fn rejects_empty_pool_and_clamps_length() {
        let none = PasswordOptions {
            numbers: false,
            lowercase: false,
            uppercase: false,
            symbols: false,
            ..Default::default()
        };
        assert!(generate_password(&none).is_err());
        let long = PasswordOptions {
            length: 999,
            ..Default::default()
        };
        assert_eq!(generate_password(&long).unwrap().chars().count(), 128);
        let short = PasswordOptions {
            length: 1,
            ..Default::default()
        };
        assert_eq!(generate_password(&short).unwrap().chars().count(), 4);
    }

    #[test]
    fn strength_levels() {
        assert_eq!(password_strength("").level, 0);
        assert!(password_strength("abc").level >= 1);
        let strong = generate_password(&PasswordOptions {
            length: 24,
            symbols: true,
            ..Default::default()
        })
        .unwrap();
        assert!(password_strength(&strong).level >= 3);
    }

    #[test]
    fn pools_and_many() {
        let pools = build_pools(&PasswordOptions {
            numbers: true,
            lowercase: false,
            uppercase: false,
            symbols: false,
            exclude_similar: true,
            ..Default::default()
        });
        assert_eq!(pools.len(), 1);
        assert_eq!(pools[0], "23456789");
        let many = generate_many(&PasswordOptions::default(), 6).unwrap();
        assert_eq!(many.len(), 7);
        assert_ne!(many[0], many[1]);
    }
}
