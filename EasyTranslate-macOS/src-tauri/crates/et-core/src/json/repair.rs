//! JSON 修复：把缺引号、单引号、注释、尾逗号、缺括号等「几乎 JSON」修成合法 JSON。
//!
//! 修复策略（逐级尝试，避免把合法文档改坏）：
//! 1. 原样智能解析（含多层转义）
//! 2. JSONC（注释 / 尾逗号）
//! 3. JSON5（单引号 / 无引号键 / 十六进制）
//! 4. 启发式清洗后再试：去注释 → 去尾逗号 → 补齐括号

use super::modes::{parse_as, JsonMode};
use super::parse::{parse_smart, JsonError};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairOutcome {
    pub value: Value,
    pub text: String,
    pub changed: bool,
}

fn strip_comments(text: &str) -> String {
    let bytes: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    while index < bytes.len() {
        let ch = bytes[index];
        if let Some(q) = quote {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            index += 1;
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            out.push(ch);
            index += 1;
            continue;
        }
        if ch == '/' && index + 1 < bytes.len() {
            if bytes[index + 1] == '/' {
                while index < bytes.len() && bytes[index] != '\n' {
                    index += 1;
                }
                continue;
            }
            if bytes[index + 1] == '*' {
                index += 2;
                while index + 1 < bytes.len() && !(bytes[index] == '*' && bytes[index + 1] == '/') {
                    index += 1;
                }
                index = (index + 2).min(bytes.len());
                continue;
            }
        }
        out.push(ch);
        index += 1;
    }
    out
}

fn strip_trailing_commas(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if let Some(q) = quote {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            index += 1;
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
            out.push(ch);
            index += 1;
            continue;
        }
        if ch == ',' {
            let mut lookahead = index + 1;
            while lookahead < chars.len() && chars[lookahead].is_whitespace() {
                lookahead += 1;
            }
            if lookahead < chars.len() && (chars[lookahead] == '}' || chars[lookahead] == ']') {
                index += 1;
                continue;
            }
        }
        out.push(ch);
        index += 1;
    }
    out
}

fn balance_brackets(text: &str) -> String {
    let mut stack: Vec<char> = Vec::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in text.chars() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '{' => stack.push('}'),
            '[' => stack.push(']'),
            '}' | ']' if stack.last() == Some(&ch) => {
                stack.pop();
            }
            _ => {}
        }
    }
    let mut out = text.trim_end().to_string();
    while let Some(closer) = stack.pop() {
        out.push(closer);
    }
    out
}

fn normalize(value: Value) -> Result<String, JsonError> {
    serde_json::to_string_pretty(&value).map_err(|e| JsonError::plain(e.to_string()))
}

pub fn repair(text: &str) -> Result<RepairOutcome, JsonError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(JsonError::plain("内容为空"));
    }

    if let Ok(parsed) = parse_smart(trimmed) {
        return Ok(RepairOutcome {
            text: normalize(parsed.value.clone())?,
            value: parsed.value,
            changed: false,
        });
    }
    for mode in [JsonMode::Jsonc, JsonMode::Json5] {
        if let Ok(value) = parse_as(trimmed, mode) {
            return Ok(RepairOutcome {
                text: normalize(value.clone())?,
                value,
                changed: true,
            });
        }
    }

    let cleaned = balance_brackets(&strip_trailing_commas(&strip_comments(trimmed)));
    for mode in [JsonMode::Json5, JsonMode::Jsonc] {
        if let Ok(value) = parse_as(&cleaned, mode) {
            return Ok(RepairOutcome {
                text: normalize(value.clone())?,
                value,
                changed: true,
            });
        }
    }
    if let Ok(parsed) = parse_smart(&cleaned) {
        return Ok(RepairOutcome {
            text: normalize(parsed.value.clone())?,
            value: parsed.value,
            changed: true,
        });
    }

    Err(JsonError::plain("无法修复：请检查缺失的引号或括号"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repairs_common_mistakes() {
        let broken = r#"{ name: 'EasyTranslate', list: [1, 2,], }"#;
        let outcome = repair(broken).unwrap();
        assert!(outcome.changed);
        assert_eq!(outcome.value["name"], "EasyTranslate");
        assert_eq!(outcome.value["list"], json!([1, 2]));
    }

    #[test]
    fn repairs_comments_and_missing_brace() {
        let broken = "{ // 注释\n  \"a\": 1,\n  \"b\": [1, 2],\n";
        let outcome = repair(broken).unwrap();
        assert!(outcome.changed);
        assert_eq!(outcome.value["a"], 1);
        assert_eq!(outcome.value["b"], json!([1, 2]));
    }

    #[test]
    fn leaves_valid_json_untouched_flag() {
        let outcome = repair(r#"{"a":1}"#).unwrap();
        assert!(!outcome.changed);
        assert_eq!(outcome.value, json!({ "a": 1 }));
    }

    #[test]
    fn rejects_empty_and_hopeless() {
        assert!(repair("   ").is_err());
        assert!(repair("这不是 JSON").is_err());
    }
}
