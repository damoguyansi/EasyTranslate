//! 多格式解析：严格 JSON、JSONC（注释/尾逗号）、JSON5、JSON Lines。

use super::parse::{describe_error, JsonError};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JsonMode {
    Json,
    Jsonc,
    Json5,
    Jsonl,
}

impl JsonMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Jsonc => "jsonc",
            Self::Json5 => "json5",
            Self::Jsonl => "jsonl",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => None,
            "json" => Some(Self::Json),
            "jsonc" => Some(Self::Jsonc),
            "json5" => Some(Self::Json5),
            "jsonl" | "ndjson" => Some(Self::Jsonl),
            _ => None,
        }
    }
}

fn offset_to_line_col(text: &str, offset: usize) -> (usize, usize) {
    let safe = offset.min(text.len());
    let before = &text[..safe];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .map(|l| l.chars().count() + 1)
        .unwrap_or(1);
    (line, column)
}

fn jsonc_error(error: &jsonc_parser::errors::ParseError, text: &str) -> JsonError {
    let (line, column) = offset_to_line_col(text, error.range().start);
    JsonError {
        line: Some(line),
        column: Some(column),
        message: error.kind().to_string(),
    }
}

pub fn parse_jsonl(text: &str) -> Result<Value, JsonError> {
    let mut items = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match serde_json::from_str::<Value>(trimmed) {
            Ok(value) => items.push(value),
            Err(_) => {
                return Err(JsonError {
                    line: Some(index + 1),
                    column: Some(1),
                    message: format!("第 {} 行不是有效 JSON", index + 1),
                })
            }
        }
    }
    if items.is_empty() {
        return Err(JsonError::plain("内容为空"));
    }
    Ok(Value::Array(items))
}

pub fn parse_as(text: &str, mode: JsonMode) -> Result<Value, JsonError> {
    match mode {
        JsonMode::Json => serde_json::from_str(text).map_err(|e| describe_error(&e, text)),
        JsonMode::Jsonc => jsonc_parser::parse_to_serde_value::<Value>(text, &Default::default())
            .map_err(|e| jsonc_error(&e, text)),
        JsonMode::Json5 => json5::from_str(text).map_err(|e| {
            let position = e.position();
            JsonError {
                line: position.map(|p| p.line + 1),
                column: position.map(|p| p.column + 1),
                message: format!("JSON5 解析失败：{e}"),
            }
        }),
        JsonMode::Jsonl => parse_jsonl(text),
    }
}

fn parses(text: &str, mode: JsonMode) -> bool {
    parse_as(text, mode).is_ok()
}

/// 自动识别：JSON → JSONL → JSONC → JSON5。
pub fn parse_auto(text: &str) -> Result<(Value, JsonMode), JsonError> {
    if text.trim().is_empty() {
        return Err(JsonError::plain("内容为空"));
    }
    let first_error = match serde_json::from_str::<Value>(text) {
        Ok(value) => return Ok((value, JsonMode::Json)),
        Err(error) => describe_error(&error, text),
    };

    let has_multiple_lines = text.lines().filter(|l| !l.trim().is_empty()).count() > 1;
    if has_multiple_lines && parses(text, JsonMode::Jsonl) {
        return Ok((parse_as(text, JsonMode::Jsonl)?, JsonMode::Jsonl));
    }
    let has_comments = text.contains("//") || text.contains("/*");
    let order = if has_comments {
        [JsonMode::Jsonc, JsonMode::Json5]
    } else {
        [JsonMode::Json5, JsonMode::Jsonc]
    };
    for mode in order {
        if parses(text, mode) {
            return Ok((parse_as(text, mode)?, mode));
        }
    }
    Err(first_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn jsonc_comments_and_trailing_commas() {
        let text = r#"{
          // 注释
          "a": 1, /* 行内 */
          "b": [1, 2,],
        }"#;
        let value = parse_as(text, JsonMode::Jsonc).unwrap();
        assert_eq!(value, json!({ "a": 1, "b": [1, 2] }));
        let (auto, mode) = parse_auto(text).unwrap();
        assert_eq!(mode, JsonMode::Jsonc);
        assert_eq!(auto, json!({ "a": 1, "b": [1, 2] }));
    }

    #[test]
    fn json5_features() {
        let text = "{ unquoted: 'yes', hex: 0x10, list: [1, 2,], }";
        let value = parse_as(text, JsonMode::Json5).unwrap();
        assert_eq!(value["unquoted"], "yes");
        assert_eq!(value["hex"], 16);
        assert_eq!(value["list"], json!([1, 2]));
        let (_, mode) = parse_auto("{ unquoted: 'yes' }").unwrap();
        assert_eq!(mode, JsonMode::Json5);
    }

    #[test]
    fn jsonl_lines_become_array() {
        let text = "{\"a\":1}\n{\"a\":2}\n\n{\"a\":3}\n";
        let value = parse_as(text, JsonMode::Jsonl).unwrap();
        assert_eq!(value.as_array().unwrap().len(), 3);
        let (_, mode) = parse_auto(text).unwrap();
        assert_eq!(mode, JsonMode::Jsonl);
    }

    #[test]
    fn strict_json_and_errors() {
        let (value, mode) = parse_auto("{\"a\":1}").unwrap();
        assert_eq!(mode, JsonMode::Json);
        assert_eq!(value["a"], 1);
        let error = parse_as("{\n  \"a\" 2\n}", JsonMode::Jsonc).unwrap_err();
        assert!(error.line.is_some());
        assert!(parse_auto("").is_err());
        assert!(parse_auto("hello").is_err());
    }
}
