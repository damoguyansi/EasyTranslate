//! 工具类命令：JSON、编码/时间/哈希、密码。

use et_core::codec;
use et_core::json as json_tools;
use et_core::password::{self, PasswordOptions};
use serde_json::{json, Value};

type CmdResult<T> = Result<T, String>;

#[tauri::command]
pub fn json_validate(text: String) -> CmdResult<Value> {
    match json_tools::validate_json(&text) {
        Ok(()) => Ok(json!({ "ok": true })),
        Err(error) => Ok(json!({ "ok": false, "error": error })),
    }
}

#[tauri::command]
pub fn json_format(
    text: String,
    indent: Option<String>,
    sort_keys: Option<bool>,
) -> CmdResult<Value> {
    let indent = indent.unwrap_or_else(|| "2".to_string());
    match json_tools::format_json(&text, &indent, sort_keys.unwrap_or(false)) {
        Ok(outcome) => Ok(serde_json::to_value(outcome).unwrap_or(Value::Null)),
        Err(error) => Ok(json!({ "ok": false, "error": error })),
    }
}

#[tauri::command]
pub fn json_minify(text: String) -> CmdResult<Value> {
    match json_tools::minify_json(&text) {
        Ok(text) => Ok(json!({ "ok": true, "text": text })),
        Err(error) => Ok(json!({ "ok": false, "error": error })),
    }
}

#[tauri::command]
pub fn json_escape(text: String) -> String {
    json_tools::escape_json_string(&text)
}

#[tauri::command]
pub fn json_unescape(text: String) -> CmdResult<Value> {
    match json_tools::unescape_json_string(&text) {
        Ok(value) => Ok(json!({ "ok": true, "text": value })),
        Err(error) => Ok(json!({ "ok": false, "error": error })),
    }
}

#[tauri::command]
pub fn json_stats(text: String) -> Value {
    serde_json::to_value(json_tools::text_stats(&text)).unwrap_or(Value::Null)
}

#[tauri::command]
pub fn codec_convert(
    mode: String,
    direction: String,
    text: String,
    url_safe: Option<bool>,
) -> CmdResult<Value> {
    let decode = direction == "decode";
    let result = match mode.as_str() {
        "base64" => {
            if decode {
                codec::base64_decode(&text)
            } else {
                Ok(codec::base64_encode(&text, url_safe.unwrap_or(false)))
            }
        }
        "url" => {
            if decode {
                codec::url_decode(&text)
            } else {
                Ok(codec::url_encode(&text))
            }
        }
        "html" => Ok(if decode {
            codec::html_unescape(&text)
        } else {
            codec::html_escape(&text)
        }),
        "unicode" => Ok(if decode {
            codec::unicode_unescape(&text)
        } else {
            codec::unicode_escape(&text)
        }),
        other => Err(et_core::CoreError::invalid(format!(
            "未知的编码类型：{other}"
        ))),
    };
    match result {
        Ok(value) => Ok(json!({ "ok": true, "text": value })),
        Err(error) => Ok(json!({ "ok": false, "error": error })),
    }
}

#[tauri::command]
pub fn time_parse(input: String) -> CmdResult<Value> {
    match codec::parse_time(&input) {
        Ok(info) => Ok(json!({ "ok": true, "info": info })),
        Err(error) => Ok(json!({ "ok": false, "error": error })),
    }
}

#[tauri::command]
pub fn hash_text(text: String, algorithm: String) -> CmdResult<String> {
    let algorithm = codec::HashAlgorithm::parse(&algorithm).map_err(|e| e.message)?;
    Ok(codec::hash_text(&text, algorithm))
}

#[tauri::command]
pub fn password_generate(
    options: Option<PasswordOptions>,
    count: Option<usize>,
) -> CmdResult<Value> {
    let options = options.unwrap_or_default();
    let count = count.unwrap_or(6).min(12);
    let generated = password::generate_many(&options, count).map_err(|e| e.message)?;
    let strength = password::password_strength(&generated[0]);
    Ok(json!({
        "password": generated.first().cloned().unwrap_or_default(),
        "candidates": generated.iter().skip(1).cloned().collect::<Vec<_>>(),
        "strength": strength,
    }))
}

/* ---------------- JSON 扩展：多格式 / 查询 / Schema / Diff / 转换 / 修复 / 表格 ---------------- */

fn parse_for(text: &str, mode: Option<&str>) -> Result<Value, et_core::json::JsonError> {
    match et_core::json::JsonMode::parse(mode.unwrap_or("auto")) {
        Some(mode) => et_core::json::parse_as(text, mode),
        None => et_core::json::parse_auto(text).map(|(value, _)| value),
    }
}

#[tauri::command]
pub fn json_parse(text: String, mode: Option<String>) -> Value {
    match et_core::json::JsonMode::parse(mode.as_deref().unwrap_or("auto")) {
        Some(selected) => match et_core::json::parse_as(&text, selected) {
            Ok(value) => json!({ "ok": true, "value": value, "mode": selected }),
            Err(error) => json!({ "ok": false, "error": error }),
        },
        None => match et_core::json::parse_auto(&text) {
            Ok((value, detected)) => json!({ "ok": true, "value": value, "mode": detected }),
            Err(error) => json!({ "ok": false, "error": error }),
        },
    }
}

#[tauri::command]
pub fn json_query(text: String, lang: String, expression: String) -> Value {
    let value = match parse_for(&text, None) {
        Ok(value) => value,
        Err(error) => return json!({ "ok": false, "error": error }),
    };
    let language = match et_core::json::QueryLang::parse(&lang) {
        Ok(language) => language,
        Err(error) => return json!({ "ok": false, "error": error }),
    };
    match et_core::json::run_query(&value, language, &expression) {
        Ok(outcome) => json!({ "ok": true, "value": outcome.value, "count": outcome.count }),
        Err(error) => json!({ "ok": false, "error": { "message": error.message } }),
    }
}

#[tauri::command]
pub fn json_schema_validate(text: String, schema: String) -> Value {
    let instance = match parse_for(&text, None) {
        Ok(value) => value,
        Err(error) => return json!({ "ok": false, "error": error }),
    };
    let schema_value = match parse_for(&schema, None) {
        Ok(value) => value,
        Err(error) => return json!({ "ok": false, "error": error }),
    };
    match et_core::json::validate_schema(&schema_value, &instance) {
        Ok(issues) => json!({ "ok": issues.is_empty(), "issues": issues }),
        Err(error) => json!({ "ok": false, "error": { "message": error.message } }),
    }
}

#[tauri::command]
pub fn json_schema_infer(text: String) -> Value {
    match parse_for(&text, None) {
        Ok(value) => json!({ "ok": true, "schema": et_core::json::infer_schema(&value) }),
        Err(error) => json!({ "ok": false, "error": error }),
    }
}

#[tauri::command]
pub fn json_diff(before: String, after: String, mode: Option<String>) -> Value {
    let left = match parse_for(&before, mode.as_deref()) {
        Ok(value) => value,
        Err(error) => return json!({ "ok": false, "error": error }),
    };
    let right = match parse_for(&after, mode.as_deref()) {
        Ok(value) => value,
        Err(error) => return json!({ "ok": false, "error": error }),
    };
    let entries = et_core::json::diff(&left, &right);
    json!({ "ok": true, "entries": entries, "count": entries.len() })
}

#[tauri::command]
pub fn json_convert(text: String, to: String, from: Option<String>) -> Value {
    let format = match et_core::json::DataFormat::parse(&to) {
        Ok(format) => format,
        Err(error) => return json!({ "ok": false, "error": { "message": error.message } }),
    };
    let source = match from.as_deref() {
        Some(name) if !name.is_empty() && name != "auto" => {
            match et_core::json::DataFormat::parse(name) {
                Ok(format) => format,
                Err(error) => return json!({ "ok": false, "error": { "message": error.message } }),
            }
        }
        _ => et_core::json::detect_format(&text),
    };
    match et_core::json::convert::convert(&text, source, format) {
        Ok(output) => json!({ "ok": true, "text": output, "from": source, "to": format }),
        Err(error) => json!({ "ok": false, "error": { "message": error.message } }),
    }
}

#[tauri::command]
pub fn json_repair(text: String) -> Value {
    match et_core::json::repair(&text) {
        Ok(outcome) => {
            json!({ "ok": true, "text": outcome.text, "value": outcome.value, "changed": outcome.changed })
        }
        Err(error) => json!({ "ok": false, "error": error }),
    }
}

#[tauri::command]
pub fn json_table(text: String, limit: Option<usize>, offset: Option<usize>) -> Value {
    let value = match parse_for(&text, None) {
        Ok(value) => value,
        Err(error) => return json!({ "ok": false, "error": error }),
    };
    match et_core::json::to_table(&value, limit.unwrap_or(500), offset.unwrap_or(0)) {
        Ok(table) => json!({ "ok": true, "table": table }),
        Err(error) => json!({ "ok": false, "error": { "message": error.message } }),
    }
}

#[tauri::command]
pub fn json_flatten(text: String) -> Value {
    let value = match parse_for(&text, None) {
        Ok(value) => value,
        Err(error) => return json!({ "ok": false, "error": error }),
    };
    json!({ "ok": true, "value": et_core::json::flatten(&value) })
}

#[tauri::command]
pub fn json_unflatten(text: String) -> Value {
    let value = match parse_for(&text, None) {
        Ok(value) => value,
        Err(error) => return json!({ "ok": false, "error": error }),
    };
    match et_core::json::unflatten(&value) {
        Ok(restored) => json!({ "ok": true, "value": restored }),
        Err(error) => json!({ "ok": false, "error": { "message": error.message } }),
    }
}
