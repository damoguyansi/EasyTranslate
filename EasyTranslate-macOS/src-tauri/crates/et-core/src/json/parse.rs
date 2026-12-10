//! 解析与错误定位：严格 JSON、多层转义 JSON、宽松转义修复。

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JsonError {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
    pub message: String,
}

impl JsonError {
    pub fn plain(message: impl Into<String>) -> Self {
        Self {
            line: None,
            column: None,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Parsed {
    pub value: Value,
    pub unwrapped: usize,
}

pub fn looks_like_json(text: &str) -> bool {
    let t = text.trim();
    (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']'))
}

fn is_quoted(text: &str) -> bool {
    let t = text.trim();
    t.len() >= 2 && t.starts_with('"') && t.ends_with('"')
}

/// 从 serde_json 的错误中提取位置并翻译为中文文案。
pub fn describe_error(error: &serde_json::Error, text: &str) -> JsonError {
    let raw = error.to_string();
    let l = error.line();
    let c = error.column();
    let (line, column) = if l == 0 || c == 0 {
        // 位置缺失（如内容为空）时按文本末尾估算
        let lines: Vec<&str> = text.split('\n').collect();
        (
            Some(lines.len()),
            Some(
                lines
                    .last()
                    .map(|line| line.chars().count() + 1)
                    .unwrap_or(1),
            ),
        )
    } else {
        (Some(l), Some(c))
    };
    let message = translate_message(&raw);
    JsonError {
        line,
        column,
        message,
    }
}

fn translate_message(raw: &str) -> String {
    let cleaned = raw
        .split(" at line ")
        .next()
        .unwrap_or(raw)
        .trim()
        .to_string();
    let m = cleaned.as_str();
    if m.starts_with("EOF while parsing a value") {
        return "内容为空".to_string();
    }
    if m.starts_with("EOF while parsing") {
        return "内容不完整，可能缺少结束括号".to_string();
    }
    if m.starts_with("key must be a string") {
        return "属性名必须使用双引号".to_string();
    }
    if m.starts_with("expected `,` or `}`") {
        return "缺少 ',' 或 '}'".to_string();
    }
    if m.starts_with("expected `,` or `]`") {
        return "缺少 ',' 或 ']'".to_string();
    }
    if m.starts_with("expected `:`") {
        return "缺少 ':'".to_string();
    }
    if m.starts_with("control character") {
        return "字符串中包含未转义的控制字符".to_string();
    }
    if m.starts_with("trailing characters") {
        return "JSON 结束后还有多余内容".to_string();
    }
    if m.starts_with("invalid escape") {
        return "字符串中包含非法转义序列".to_string();
    }
    if m.starts_with("number out of range") {
        return "数字超出可表示范围".to_string();
    }
    if m.starts_with("expected value")
        || m.starts_with("expected ident")
        || m.starts_with("expected")
    {
        return format!("意外的字符（{m}）");
    }
    cleaned
}

fn strip_outer_quotes(text: &str) -> &str {
    let t = text.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        &t[1..t.len() - 1]
    } else {
        t
    }
}

/// 松散反转义：v3 只在出现转义序列时启用，避免把正常内容改坏。
fn decode_loose_escaped(text: &str) -> String {
    let has_escape = text.contains("\\\"")
        || text.contains("\\\\")
        || text.contains("\\n")
        || text.contains("\\r")
        || text.contains("\\t")
        || text.contains("\\b")
        || text.contains("\\f")
        || text.contains("\\/");
    if !has_escape {
        return String::new();
    }
    text.replace("\\\"", "\"")
        .replace("\\n", "\n")
        .replace("\\r", "\r")
        .replace("\\t", "\t")
        .replace("\\\\", "\\")
}

/// 智能解析：支持被字符串包裹 / 多层转义的 JSON。
pub fn parse_smart(text: &str) -> Result<Parsed, JsonError> {
    let source = text;
    if source.trim().is_empty() {
        return Err(JsonError::plain("内容为空"));
    }
    let mut candidate = source.trim().to_string();
    let mut first_error: Option<JsonError> = None;

    for depth in 0..5usize {
        match serde_json::from_str::<Value>(&candidate) {
            Ok(value) => {
                if let Value::String(inner) = &value {
                    if looks_like_json(inner) || is_quoted(inner) {
                        candidate = inner.trim().to_string();
                        continue;
                    }
                }
                return Ok(Parsed {
                    value,
                    unwrapped: depth,
                });
            }
            Err(e) => {
                if first_error.is_none() {
                    first_error = Some(describe_error(&e, &candidate));
                }
                let unquoted = strip_outer_quotes(&candidate);
                let loose = decode_loose_escaped(unquoted);
                if !loose.is_empty() && loose != candidate {
                    candidate = loose;
                    continue;
                }
                break;
            }
        }
    }

    Err(first_error.unwrap_or_else(|| JsonError::plain("无法解析")))
}

pub fn validate_json(text: &str) -> Result<(), JsonError> {
    serde_json::from_str::<Value>(text)
        .map(|_| ())
        .map_err(|e| describe_error(&e, text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwraps_multi_layer_escaped_json() {
        let inner = serde_json::json!({ "a": 1 });
        // 一层转义
        let once = serde_json::to_string(&inner).unwrap();
        let parsed = parse_smart(&once).unwrap();
        assert_eq!(parsed.value, inner);
        assert_eq!(parsed.unwrapped, 0);

        // 两层转义（字符串里再套字符串）
        let twice = serde_json::to_string(&once).unwrap();
        assert_eq!(parse_smart(&twice).unwrap().unwrapped, 1);

        // 三层转义
        let thrice = serde_json::to_string(&twice).unwrap();
        let parsed = parse_smart(&thrice).unwrap();
        assert_eq!(parsed.value, inner);
        assert_eq!(parsed.unwrapped, 2);
    }

    #[test]
    fn reports_line_and_column() {
        let bad = validate_json("{\n  \"a\": 1,\n  \"b\" 2\n}").unwrap_err();
        assert_eq!(bad.line, Some(3));
        assert!(bad.message.contains("':'"), "{}", bad.message);
        assert!(validate_json("").is_err());
    }

    #[test]
    fn looks_like_json_helper() {
        assert!(looks_like_json("{ }"));
        assert!(looks_like_json("[1]"));
        assert!(!looks_like_json("hello"));
    }
}
