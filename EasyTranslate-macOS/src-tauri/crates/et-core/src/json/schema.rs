//! JSON Schema：校验与从文档推断（draft 2020-12 子集）。

use crate::error::{CoreError, CoreResult};
use serde::Serialize;
use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaIssue {
    pub path: String,
    pub message: String,
}

/// 用给定 schema 校验文档；返回所有错误（最多 200 条）。
pub fn validate(schema: &Value, instance: &Value) -> CoreResult<Vec<SchemaIssue>> {
    let validator = jsonschema::validator_for(schema)
        .map_err(|e| CoreError::invalid(format!("Schema 无效：{e}")))?;
    let mut issues = Vec::new();
    for error in validator.iter_errors(instance).take(200) {
        issues.push(SchemaIssue {
            path: error.instance_path().to_string(),
            message: error.to_string(),
        });
    }
    Ok(issues)
}

fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) => {
            if number.is_i64() || number.is_u64() {
                "integer"
            } else {
                "number"
            }
        }
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn add_type(schema: &mut Map<String, Value>, kind: &str) {
    match schema.get_mut("type") {
        None => {
            schema.insert("type".into(), json!(kind));
        }
        Some(Value::String(existing)) => {
            if existing != kind {
                let union = json!([existing.clone(), kind]);
                schema.insert("type".into(), union);
            }
        }
        Some(Value::Array(types)) if !types.iter().any(|value| value == kind) => {
            types.push(json!(kind));
        }
        _ => {}
    }
}

fn merge_schemas(a: &Value, b: &Value) -> Value {
    let mut out = a.as_object().cloned().unwrap_or_default();
    let Some(other) = b.as_object() else {
        return Value::Object(out);
    };
    // 类型合并
    match other.get("type") {
        Some(Value::String(kind)) => add_type(&mut out, kind),
        Some(Value::Array(types)) => {
            for kind in types {
                if let Some(name) = kind.as_str() {
                    add_type(&mut out, name);
                }
            }
        }
        _ => {}
    }
    // 对象属性合并
    if let Some(Value::Object(other_props)) = other.get("properties") {
        if !out
            .get("properties")
            .map(|v| v.is_object())
            .unwrap_or(false)
        {
            out.insert("properties".into(), Value::Object(Map::new()));
        }
        let props = out
            .get_mut("properties")
            .and_then(Value::as_object_mut)
            .expect("properties 已确保为对象");
        for (key, schema) in other_props {
            let merged = match props.get(key) {
                Some(existing) => merge_schemas(existing, schema),
                None => schema.clone(),
            };
            props.insert(key.clone(), merged);
        }
    }
    // required 取交集
    if let (Some(Value::Array(a)), Some(Value::Array(b))) =
        (out.get("required"), other.get("required"))
    {
        let filtered: Vec<Value> = a
            .iter()
            .filter(|item| b.iter().any(|other_item| other_item == *item))
            .cloned()
            .collect();
        out.insert("required".into(), Value::Array(filtered));
    }
    // items 合并
    if let (Some(items_a), Some(items_b)) = (out.get("items").cloned(), other.get("items")) {
        out.insert("items".into(), merge_schemas(&items_a, items_b));
    }
    Value::Object(out)
}

fn infer_inner(value: &Value) -> Value {
    let kind = type_name(value);
    let mut schema = Map::new();
    schema.insert("type".into(), json!(kind));
    match value {
        Value::Object(object) => {
            let mut properties = Map::new();
            let mut required = Vec::new();
            for (key, child) in object {
                properties.insert(key.clone(), infer_inner(child));
                required.push(json!(key));
            }
            schema.insert("properties".into(), Value::Object(properties));
            if !required.is_empty() {
                schema.insert("required".into(), Value::Array(required));
            }
        }
        Value::Array(items) => {
            if let Some(first) = items.first() {
                let mut merged = infer_inner(first);
                for child in items.iter().skip(1) {
                    merged = merge_schemas(&merged, &infer_inner(child));
                }
                schema.insert("items".into(), merged);
            }
        }
        _ => {}
    }
    Value::Object(schema)
}

/// 从文档推断 JSON Schema（对象属性并集、数组元素合并、`required` 取交集）。
pub fn infer(value: &Value) -> Value {
    let mut root = infer_inner(value);
    if let Some(object) = root.as_object_mut() {
        object.insert(
            "$schema".into(),
            json!("https://json-schema.org/draft/2020-12/schema"),
        );
        object.insert("title".into(), json!("Inferred Schema"));
    }
    root
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_reports_paths() {
        let schema = json!({
            "type": "object",
            "required": ["name"],
            "properties": { "name": { "type": "string" }, "age": { "type": "integer" } }
        });
        let instance = json!({ "age": "old" });
        let issues = validate(&schema, &instance).unwrap();
        assert_eq!(issues.len(), 2);
        assert!(issues
            .iter()
            .any(|issue| issue.message.contains("required") || issue.message.contains("name")));
        assert!(issues.iter().any(|issue| issue.path.contains("age")));
        assert!(validate(&json!({ "type": "object" }), &instance)
            .unwrap()
            .is_empty());
        assert!(
            validate(&json!({ "type": 42 }), &instance).is_err()
                || !validate(&json!({ "type": 42 }), &instance)
                    .unwrap()
                    .is_empty()
        );
    }

    #[test]
    fn inference_produces_valid_schema() {
        let value = json!({
            "users": [
                { "id": 1, "name": "a" },
                { "id": 2, "name": "b", "admin": true }
            ],
            "total": 2
        });
        let schema = infer(&value);
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["properties"]["users"]["type"], "array");
        assert_eq!(schema["properties"]["users"]["items"]["type"], "object");
        assert!(schema["properties"]["users"]["items"]["properties"]["admin"].is_object());
        // 推断结果应能通过自身校验
        assert!(validate(&schema, &value).unwrap().is_empty());
    }
}
