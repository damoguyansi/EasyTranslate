//! 格式化、压缩、排序、转义、统计与降级排版。

use super::parse::{parse_smart, JsonError, Parsed};
use serde::Serialize;
use serde_json::ser::PrettyFormatter;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatOutcome {
    pub text: String,
    pub unwrapped: usize,
    /// 是否为「非标准 JSON 的结构化排版」降级结果。
    pub loose: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonError>,
}

/// 把 "2" / "4" / "tab" 解析为缩进字节；非法值回落到 2 空格。
fn indent_bytes(spec: &str) -> &'static [u8] {
    match spec.trim() {
        "tab" | "Tab" | "\t" => b"\t",
        "0" => b"",
        "1" => b" ",
        "3" => b"   ",
        "4" => b"    ",
        "5" => b"     ",
        "6" => b"      ",
        "7" => b"       ",
        "8" => b"        ",
        _ => b"  ",
    }
}

fn to_pretty(value: &Value, indent: &str) -> Result<String, JsonError> {
    let formatter = PrettyFormatter::with_indent(indent_bytes(indent));
    let mut buf = Vec::with_capacity(128);
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, formatter);
    value
        .serialize(&mut ser)
        .map_err(|e| JsonError::plain(e.to_string()))?;
    String::from_utf8(buf).map_err(|_| JsonError::plain("格式化结果不是有效 UTF-8"))
}

/* ---------- 原样保留标量的格式化 / 压缩（大整数不丢精度） ---------- */

fn tokenize_json(text: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&ch) = chars.peek() {
        match ch {
            c if c.is_whitespace() => {
                chars.next();
            }
            '"' => {
                let mut token = String::from("\"");
                chars.next();
                let mut escaped = false;
                loop {
                    let next = chars.next()?;
                    token.push(next);
                    if escaped {
                        escaped = false;
                    } else if next == '\\' {
                        escaped = true;
                    } else if next == '"' {
                        break;
                    }
                }
                tokens.push(token);
            }
            '{' | '}' | '[' | ']' | ':' | ',' => {
                tokens.push(ch.to_string());
                chars.next();
            }
            _ => {
                let mut token = String::new();
                while let Some(&next) = chars.peek() {
                    if next.is_whitespace() || "{}[]:,\"".contains(next) {
                        break;
                    }
                    token.push(next);
                    chars.next();
                }
                if token.is_empty() {
                    return None;
                }
                tokens.push(token);
            }
        }
    }
    Some(tokens)
}

fn indent_unit(indent: &str) -> &'static str {
    match indent.trim() {
        "tab" | "Tab" | "\t" => "\t",
        "4" => "    ",
        "0" => "",
        _ => "  ",
    }
}

/// 按原始标量文本重新排版（不经过 Value，因此任意长度整数都保持原样）。
pub fn format_preserving_scalars(text: &str, indent: &str) -> Option<String> {
    let tokens = tokenize_json(text)?;
    let unit = indent_unit(indent);
    let mut out = String::with_capacity(text.len() + text.len() / 4);
    let mut level = 0usize;
    let mut index = 0usize;
    while index < tokens.len() {
        let token = tokens[index].as_str();
        match token {
            "{" | "[" => {
                let close = if token == "{" { "}" } else { "]" };
                if tokens.get(index + 1).map(String::as_str) == Some(close) {
                    out.push_str(token);
                    out.push_str(close);
                    index += 2;
                    continue;
                }
                out.push_str(token);
                level += 1;
                out.push('\n');
                for _ in 0..level {
                    out.push_str(unit);
                }
            }
            "}" | "]" => {
                level = level.saturating_sub(1);
                out.push('\n');
                for _ in 0..level {
                    out.push_str(unit);
                }
                out.push_str(token);
            }
            "," => {
                out.push(',');
                out.push('\n');
                for _ in 0..level {
                    out.push_str(unit);
                }
            }
            ":" => out.push_str(": "),
            other => out.push_str(other),
        }
        index += 1;
    }
    // 清理末行多余缩进
    Some(out.trim_end().to_string())
}

/// 压缩但保留标量原文。
pub fn minify_preserving_scalars(text: &str) -> Option<String> {
    let tokens = tokenize_json(text)?;
    Some(tokens.concat())
}

/// 排版风格：pretty（默认逐层缩进）与 smart（短标量容器保持单行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatStyle {
    Pretty,
    Smart,
}

impl FormatStyle {
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "" | "pretty" | "indent" => Some(Self::Pretty),
            "smart" | "compact" => Some(Self::Smart),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pretty => "pretty",
            Self::Smart => "smart",
        }
    }
}

const SMART_MAX_WIDTH: usize = 100;

fn inline_json(value: &Value) -> String {
    match value {
        Value::Array(items) => {
            let body = items.iter().map(inline_json).collect::<Vec<_>>().join(", ");
            format!("[{body}]")
        }
        Value::Object(map) => {
            let body = map
                .iter()
                .map(|(key, value)| {
                    let key = serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_string());
                    format!("{key}: {}", inline_json(value))
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("{{{body}}}")
        }
        other => serde_json::to_string(other).unwrap_or_else(|_| "null".to_string()),
    }
}

/// 标量容器（数组/对象的直接子项都是标量）才允许 smart 单行。
fn is_flat(value: &Value) -> bool {
    match value {
        Value::Array(items) => items
            .iter()
            .all(|item| !item.is_array() && !item.is_object()),
        Value::Object(map) => map
            .values()
            .all(|item| !item.is_array() && !item.is_object()),
        _ => true,
    }
}

fn write_smart(value: &Value, unit: &str, level: usize, out: &mut String) {
    let container = value.is_array() || value.is_object();
    let empty = match value {
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    };
    if !container || empty {
        out.push_str(&inline_json(value));
        return;
    }
    let inline = inline_json(value);
    let pad = unit.repeat(level);
    // 顶层始终展开；嵌套容器只有在“扁平且单行不超宽”时才保持一行。
    let keep_inline = level > 0
        && is_flat(value)
        && inline.chars().count() + pad.chars().count() <= SMART_MAX_WIDTH;
    if keep_inline {
        out.push_str(&inline);
        return;
    }
    match value {
        Value::Array(items) => {
            out.push_str("[\n");
            for (index, item) in items.iter().enumerate() {
                out.push_str(&unit.repeat(level + 1));
                write_smart(item, unit, level + 1, out);
                if index + 1 < items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&pad);
            out.push(']');
        }
        Value::Object(map) => {
            out.push_str("{\n");
            for (index, (key, item)) in map.iter().enumerate() {
                out.push_str(&unit.repeat(level + 1));
                let key = serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_string());
                out.push_str(&key);
                out.push_str(": ");
                write_smart(item, unit, level + 1, out);
                if index + 1 < map.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            out.push_str(&pad);
            out.push('}');
        }
        _ => unreachable!(),
    }
}

/// Smart 紧凑排版：短标量数组/小对象保持单行，结构层仍保留缩进。
pub fn format_smart(value: &Value, indent: &str) -> Result<String, JsonError> {
    let unit =
        String::from_utf8(indent_bytes(indent).to_vec()).unwrap_or_else(|_| "  ".to_string());
    let mut out = String::with_capacity(128);
    write_smart(value, &unit, 0, &mut out);
    Ok(out)
}

pub fn format_json(text: &str, indent: &str, sort_keys: bool) -> Result<FormatOutcome, JsonError> {
    format_json_style(text, indent, sort_keys, FormatStyle::Pretty)
}

pub fn format_json_style(
    text: &str,
    indent: &str,
    sort_keys: bool,
    style: FormatStyle,
) -> Result<FormatOutcome, JsonError> {
    if style == FormatStyle::Smart {
        return match parse_smart(text) {
            Ok(Parsed { value, unwrapped }) => {
                let value = if sort_keys {
                    sort_keys_deep(value)
                } else {
                    value
                };
                Ok(FormatOutcome {
                    text: format_smart(&value, indent)?,
                    unwrapped,
                    loose: false,
                    error: None,
                })
            }
            Err(error) => match format_loose(text, indent) {
                Some(text) => Ok(FormatOutcome {
                    text,
                    unwrapped: 0,
                    loose: true,
                    error: Some(error),
                }),
                None => Err(error),
            },
        };
    }
    // 严格 JSON 且不需要排序：走保真路径，保留大整数/原始字符串
    if !sort_keys && serde_json::from_str::<serde_json::Value>(text).is_ok() {
        if let Some(preserved) = format_preserving_scalars(text, indent) {
            return Ok(FormatOutcome {
                text: preserved,
                unwrapped: 0,
                loose: false,
                error: None,
            });
        }
    }
    match parse_smart(text) {
        Ok(Parsed { value, unwrapped }) => {
            let value = if sort_keys {
                sort_keys_deep(value)
            } else {
                value
            };
            Ok(FormatOutcome {
                text: to_pretty(&value, indent)?,
                unwrapped,
                loose: false,
                error: None,
            })
        }
        Err(error) => match format_loose(text, indent) {
            Some(text) => Ok(FormatOutcome {
                text,
                unwrapped: 0,
                loose: true,
                error: Some(error),
            }),
            None => Err(error),
        },
    }
}

/// 压缩；保留键序。
pub fn minify_json(text: &str) -> Result<String, JsonError> {
    if serde_json::from_str::<serde_json::Value>(text).is_ok() {
        if let Some(preserved) = minify_preserving_scalars(text) {
            return Ok(preserved);
        }
    }
    let parsed = parse_smart(text)?;
    serde_json::to_string(&parsed.value).map_err(|e| JsonError::plain(e.to_string()))
}

pub fn sort_keys_deep(value: Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.into_iter().map(sort_keys_deep).collect()),
        Value::Object(map) => {
            let mut keys: Vec<String> = map.keys().cloned().collect();
            // 与 JS `sort()` 一致：按 Unicode 码点（UTF-8 字节序等价）。
            keys.sort();
            let mut out = Map::with_capacity(keys.len());
            for key in keys {
                let value = map.get(&key).cloned().unwrap_or(Value::Null);
                out.insert(key, sort_keys_deep(value));
            }
            Value::Object(out)
        }
        other => other,
    }
}

/// 转义为 JSON 字符串内容（不含外层引号）。
pub fn escape_json_string(text: &str) -> String {
    let quoted = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
    quoted[1..quoted.len() - 1].to_string()
}

pub fn unescape_json_string(text: &str) -> Result<String, JsonError> {
    let t = text.trim();
    let inner = if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        &t[1..t.len() - 1]
    } else {
        t
    };
    let wrapped = format!("\"{inner}\"");
    serde_json::from_str::<String>(&wrapped)
        .map_err(|_| JsonError::plain("无法去转义：字符串中包含非法转义序列"))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextStats {
    pub chars: usize,
    pub lines: usize,
    pub bytes: usize,
}

pub fn text_stats(text: &str) -> TextStats {
    TextStats {
        chars: text.chars().count(),
        lines: if text.is_empty() {
            0
        } else {
            text.matches('\n').count() + 1
        },
        bytes: text.len(),
    }
}

pub fn format_bytes(bytes: usize) -> String {
    if bytes == 0 {
        return "0 B".to_string();
    }
    let units = ["B", "KB", "MB", "GB"];
    let mut index = 0usize;
    let mut value = bytes as f64;
    while value >= 1024.0 && index < units.len() - 1 {
        value /= 1024.0;
        index += 1;
    }
    let rounded = (value * 10.0).round() / 10.0;
    format!("{rounded} {}", units[index])
}

pub fn value_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn is_identifier(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_' || first == '$') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

/// 生成 JS 访问路径，如 `$.data[0]["a-b"]`。
pub fn join_path(parent: &str, key: &str) -> String {
    if is_identifier(key) {
        format!("{parent}.{key}")
    } else {
        let quoted = serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_string());
        format!("{parent}[{quoted}]")
    }
}

pub fn join_path_index(parent: &str, index: usize) -> String {
    format!("{parent}[{index}]")
}

/// 非标准 JSON 的降级排版：只按结构符号换行缩进，不改内容。
pub fn format_loose(text: &str, indent: &str) -> Option<String> {
    let source = text.trim();
    if source.is_empty() || !source.contains(['{', '}', '[', ']', '(', ')', ',', ';']) {
        return None;
    }
    let unit =
        String::from_utf8(indent_bytes(indent).to_vec()).unwrap_or_else(|_| "  ".to_string());
    let mut out = String::with_capacity(source.len() + source.len() / 4);
    let mut level: isize = 0;
    let mut quote: Option<char> = None;
    let mut escaped = false;

    let newline = |out: &mut String, level: isize| {
        let trimmed = out.trim_end_matches([' ', '\t']).to_string();
        out.clear();
        out.push_str(&trimmed);
        out.push('\n');
        for _ in 0..level.max(0) {
            out.push_str(&unit);
        }
    };

    for ch in source.chars() {
        if let Some(q) = quote {
            out.push(ch);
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
            '"' | '\'' => {
                quote = Some(ch);
                out.push(ch);
            }
            '{' | '[' | '(' => {
                out.push(ch);
                level += 1;
                newline(&mut out, level);
            }
            '}' | ']' | ')' => {
                level = (level - 1).max(0);
                newline(&mut out, level);
                out.push(ch);
            }
            ',' | ';' => {
                out.push(ch);
                newline(&mut out, level);
            }
            ':' => {
                let trimmed = out.trim_end_matches([' ', '\t']).to_string();
                out.clear();
                out.push_str(&trimmed);
                out.push_str(": ");
            }
            c if c.is_whitespace() => {
                if !out.is_empty() && !out.ends_with(char::is_whitespace) {
                    out.push(' ');
                }
            }
            c => out.push(c),
        }
    }

    let cleaned: String = out
        .split('\n')
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if cleaned.is_empty() || cleaned == source {
        None
    } else {
        Some(cleaned)
    }
}

pub const SAMPLE_JSON: &str = r#"{
  "name": "EasyTranslate",
  "version": "4.0.0",
  "features": [
    "翻译",
    "JSON",
    "编码",
    "密码",
    "验证码",
    "截图"
  ],
  "shortcuts": {
    "toggle": "⌘⇧T",
    "selection": "⌘⇧Y",
    "capture": "⌘⇧Z"
  },
  "nested": {
    "escaped": "{\"hello\":\"world\"}",
    "enabled": true,
    "count": 42,
    "empty": null
  }
}"#;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn format_and_minify() {
        let out = format_json(r#"{"b":1,"a":[1,2]}"#, "2", false).unwrap();
        assert_eq!(
            out.text,
            "{\n  \"b\": 1,\n  \"a\": [\n    1,\n    2\n  ]\n}"
        );
        assert_eq!(minify_json("{ \"a\" : 1 }").unwrap(), "{\"a\":1}");
        let sorted = format_json(r#"{"b":1,"a":2}"#, "2", true).unwrap();
        assert_eq!(sorted.text, "{\n  \"a\": 2,\n  \"b\": 1\n}");
        let tabbed = format_json(r#"{"a":[1]}"#, "tab", false).unwrap();
        assert!(tabbed.text.contains("\n\t"));
    }

    #[test]
    fn smart_keeps_flat_containers_on_one_line() {
        let text = r#"{"name":"ET","tags":["a","b","c"],"meta":{"ok":true,"count":2},"nested":{"deep":{"x":1}}}"#;
        let out = format_json_style(text, "2", false, FormatStyle::Smart).unwrap();
        assert!(!out.loose);
        assert!(
            out.text.starts_with("{\n  \"name\": \"ET\","),
            "{}",
            out.text
        );
        assert!(
            out.text.contains("\"tags\": [\"a\", \"b\", \"c\"]"),
            "{}",
            out.text
        );
        assert!(
            out.text.contains("\"meta\": {\"ok\": true, \"count\": 2}"),
            "{}",
            out.text
        );
        assert!(out.text.contains("\"deep\": {\"x\": 1}"), "{}", out.text);
        assert_eq!(FormatStyle::parse("smart"), Some(FormatStyle::Smart));
        assert_eq!(FormatStyle::parse("pretty"), Some(FormatStyle::Pretty));
        assert_eq!(FormatStyle::parse("unknown"), None);
    }

    #[test]
    fn smart_expands_long_arrays() {
        let long: Vec<String> = (0..40).map(|i| format!("\"item-{i}\"")).collect();
        let text = format!("{{\"items\":[{}]}}", long.join(","));
        let out = format_json_style(&text, "2", false, FormatStyle::Smart).unwrap();
        assert!(out.text.contains("\"items\": [\n"));
        assert!(out.text.lines().count() > 10);
    }

    #[test]
    fn loose_format_falls_back() {
        let out = format_json("foo(a=1,b={c:2})", "2", false).unwrap();
        assert!(out.loose);
        assert!(out.text.contains('\n'));
        assert!(out.error.is_some());
        assert!(format_json("   ", "2", false).is_err());
    }

    #[test]
    fn escape_round_trip_and_paths() {
        assert_eq!(
            unescape_json_string(&escape_json_string("a\"b\nc")).unwrap(),
            "a\"b\nc"
        );
        assert!(unescape_json_string("\\q").is_err());
        assert_eq!(join_path("$", "a"), "$.a");
        assert_eq!(join_path("$", "a-b"), "$[\"a-b\"]");
        assert_eq!(join_path_index("$.a", 0), "$.a[0]");
        assert_eq!(value_type(&json!(null)), "null");
        assert_eq!(value_type(&json!({})), "object");
    }

    #[test]
    fn big_integers_keep_precision() {
        // 超过 i64/u64 的整数也必须按原文保留，避免 JS 式精度丢失
        for raw in [
            "9223372036854775807",
            "18446744073709551615",
            "123456789012345678901234567890",
        ] {
            let text = format!("{{\"id\":{raw}}}");
            let formatted = format_json(&text, "2", false).unwrap();
            assert!(
                formatted.text.contains(raw),
                "格式化丢失精度：{}",
                formatted.text
            );
            let minified = minify_json(&text).unwrap();
            assert!(minified.contains(raw), "压缩丢失精度：{minified}");
        }
    }

    #[test]
    fn stats_and_bytes() {
        let s = text_stats("a\nb");
        assert_eq!(s.chars, 3);
        assert_eq!(s.lines, 2);
        assert_eq!(s.bytes, 3);
        assert_eq!(text_stats("").lines, 0);
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(1536), "1.5 KB");
    }

    #[test]
    fn sample_is_valid_and_formatted() {
        let parsed = parse_smart(SAMPLE_JSON).unwrap();
        assert_eq!(parsed.value["name"], "EasyTranslate");
        let reformatted = format_json(SAMPLE_JSON, "2", false).unwrap();
        assert!(!reformatted.loose);
    }
}
