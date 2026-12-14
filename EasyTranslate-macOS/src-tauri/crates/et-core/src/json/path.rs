//! 节点路径转换：JSONPath ↔ jq path。
//!
//! `nodeId` 接受 JSONPath（`$.a[0]`）、JSON Pointer（`/a/0`）、jq path（`.a[0]`）
//! 或裸路径（`a.b[0]`）。前端树节点直接使用 JSONPath 作为 nodeId。

use crate::error::{CoreError, CoreResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathStyle {
    JsonPath,
    Jq,
}

impl PathStyle {
    pub fn parse(name: &str) -> CoreResult<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "" | "jsonpath" | "json-path" => Ok(Self::JsonPath),
            "jq" | "jq-path" => Ok(Self::Jq),
            other => Err(CoreError::invalid(format!("不支持的路径风格：{other}"))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::JsonPath => "jsonpath",
            Self::Jq => "jq",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Key(String),
    Index(usize),
}

fn parse_quoted(content: &str) -> CoreResult<String> {
    let trimmed = content.trim();
    if trimmed.starts_with('"') {
        return serde_json::from_str::<String>(trimmed)
            .map_err(|_| CoreError::invalid(format!("无效的键名：{trimmed}")));
    }
    if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        let inner = &trimmed[1..trimmed.len() - 1];
        return Ok(inner.replace("\\'", "'").replace("\\\\", "\\"));
    }
    Err(CoreError::invalid(format!("无效的键名：{trimmed}")))
}

/// 找到 `[` 对应的 `]`，字符串内的 `]` 不参与配对。
fn bracket_end(text: &str) -> CoreResult<usize> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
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
            ']' => return Ok(index),
            _ => {}
        }
    }
    Err(CoreError::invalid("路径缺少匹配的 ']'"))
}

fn parse_bracket(text: &str) -> CoreResult<(Segment, usize)> {
    let end = bracket_end(text)?;
    let content = &text[1..end];
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Err(CoreError::invalid("路径中的 [] 不能为空"));
    }
    let segment = if trimmed.starts_with('"') || trimmed.starts_with('\'') {
        Segment::Key(parse_quoted(trimmed)?)
    } else if let Ok(index) = trimmed.parse::<usize>() {
        Segment::Index(index)
    } else if trimmed == "*" {
        return Err(CoreError::invalid("不支持通配符路径，请选择具体节点"));
    } else {
        Segment::Key(trimmed.to_string())
    };
    Ok((segment, end + 1))
}

fn parse_pointer(text: &str) -> Vec<Segment> {
    text.trim_start_matches('/')
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(|segment| {
            let decoded = segment.replace("~1", "/").replace("~0", "~");
            match decoded.parse::<usize>() {
                Ok(index) => Segment::Index(index),
                Err(_) => Segment::Key(decoded),
            }
        })
        .collect()
}

fn parse_node(node_id: &str) -> CoreResult<Vec<Segment>> {
    let text = node_id.trim();
    if text.is_empty() || text == "$" || text == "." {
        return Ok(Vec::new());
    }
    if text.starts_with('/') {
        return Ok(parse_pointer(text));
    }
    let mut rest = text.strip_prefix('$').unwrap_or(text);
    let mut segments = Vec::new();
    while !rest.is_empty() {
        if let Some(stripped) = rest.strip_prefix('.') {
            rest = stripped;
            if rest.is_empty() {
                break;
            }
            continue;
        }
        if rest.starts_with('[') {
            let (segment, consumed) = parse_bracket(rest)?;
            segments.push(segment);
            rest = &rest[consumed..];
            continue;
        }
        let end = rest.find(['.', '[']).unwrap_or(rest.len());
        let key = &rest[..end];
        if key.is_empty() {
            return Err(CoreError::invalid("路径中包含空键名"));
        }
        segments.push(Segment::Key(key.to_string()));
        rest = &rest[end..];
    }
    Ok(segments)
}

fn is_identifier(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_' || first == '$') {
        return false;
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$')
}

fn quote(key: &str) -> String {
    serde_json::to_string(key).unwrap_or_else(|_| "\"\"".to_string())
}

fn render_jsonpath(segments: &[Segment]) -> String {
    let mut out = String::from("$");
    for segment in segments {
        match segment {
            Segment::Key(key) if is_identifier(key) => {
                out.push('.');
                out.push_str(key);
            }
            Segment::Key(key) => {
                out.push('[');
                out.push_str(&quote(key));
                out.push(']');
            }
            Segment::Index(index) => {
                out.push('[');
                out.push_str(&index.to_string());
                out.push(']');
            }
        }
    }
    out
}

fn render_jq(segments: &[Segment]) -> String {
    if segments.is_empty() {
        return ".".to_string();
    }
    let mut out = String::new();
    for segment in segments {
        match segment {
            Segment::Key(key) if is_identifier(key) => {
                out.push('.');
                out.push_str(key);
            }
            Segment::Key(key) => {
                if out.is_empty() {
                    out.push('.');
                }
                out.push('[');
                out.push_str(&quote(key));
                out.push(']');
            }
            Segment::Index(index) => {
                if out.is_empty() {
                    out.push('.');
                }
                out.push('[');
                out.push_str(&index.to_string());
                out.push(']');
            }
        }
    }
    out
}

pub fn node_path(node_id: &str, style: PathStyle) -> CoreResult<String> {
    let segments = parse_node(node_id)?;
    Ok(match style {
        PathStyle::JsonPath => render_jsonpath(&segments),
        PathStyle::Jq => render_jq(&segments),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_jsonpath_to_jq() {
        assert_eq!(
            node_path("$.store.book[0].title", PathStyle::Jq).unwrap(),
            ".store.book[0].title"
        );
        assert_eq!(
            node_path("$.a[0][\"b-c\"]", PathStyle::Jq).unwrap(),
            ".a[0][\"b-c\"]"
        );
        assert_eq!(
            node_path("$.a[\"b-c\"]", PathStyle::JsonPath).unwrap(),
            "$.a[\"b-c\"]"
        );
    }

    #[test]
    fn accepts_pointer_and_bare_paths() {
        assert_eq!(
            node_path("/a/0/b-c", PathStyle::JsonPath).unwrap(),
            "$.a[0][\"b-c\"]"
        );
        assert_eq!(
            node_path("a.b[2]", PathStyle::JsonPath).unwrap(),
            "$.a.b[2]"
        );
        assert_eq!(node_path("$", PathStyle::Jq).unwrap(), ".");
        assert!(node_path("$.a[", PathStyle::Jq).is_err());
        assert!(PathStyle::parse("xml").is_err());
    }
}
