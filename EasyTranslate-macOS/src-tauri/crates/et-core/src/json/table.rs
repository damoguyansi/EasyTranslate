//! 表格投影与结构操作：数组对象 → 表格、Flatten/Unflatten。

use crate::error::{CoreError, CoreResult};
use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
    pub total: usize,
}

/// 把数组对象投影为表格；标量数组退化为单列；对象按键值投影为两列。
pub fn to_table(value: &Value, limit: usize, offset: usize) -> CoreResult<Table> {
    let (columns, all_rows) = match value {
        Value::Array(items) if items.iter().all(|item| item.is_object()) => {
            let mut columns: Vec<String> = Vec::new();
            for item in items {
                if let Some(object) = item.as_object() {
                    for key in object.keys() {
                        if !columns.contains(key) {
                            columns.push(key.clone());
                        }
                    }
                }
            }
            let rows: Vec<Vec<Value>> = items
                .iter()
                .map(|item| {
                    let object = item.as_object().cloned().unwrap_or_default();
                    columns
                        .iter()
                        .map(|column| object.get(column).cloned().unwrap_or(Value::Null))
                        .collect()
                })
                .collect();
            (columns, rows)
        }
        Value::Array(items) => {
            let rows = items.iter().map(|item| vec![item.clone()]).collect();
            (vec!["value".to_string()], rows)
        }
        Value::Object(object) => {
            let rows: Vec<Vec<Value>> = object
                .iter()
                .map(|(key, value)| vec![Value::String(key.clone()), value.clone()])
                .collect();
            (vec!["key".to_string(), "value".to_string()], rows)
        }
        other => {
            return Ok(Table {
                columns: vec!["value".to_string()],
                rows: vec![vec![other.clone()]],
                total: 1,
            })
        }
    };

    let total = all_rows.len();
    let start = offset.min(total);
    let rows = all_rows
        .into_iter()
        .skip(start)
        .take(limit.max(1))
        .collect();
    Ok(Table {
        columns,
        rows,
        total,
    })
}

fn flatten_inner(value: &Value, prefix: &str, out: &mut Map<String, Value>) {
    match value {
        Value::Object(object) if !object.is_empty() => {
            for (key, child) in object {
                let path = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                flatten_inner(child, &path, out);
            }
        }
        Value::Array(items) if !items.is_empty() => {
            for (index, child) in items.iter().enumerate() {
                let path = format!("{prefix}[{index}]");
                flatten_inner(child, &path, out);
            }
        }
        other => {
            out.insert(prefix.to_string(), other.clone());
        }
    }
}

/// 展平：`{"a":{"b":1},"c":[1,2]}` → `{"a.b":1,"c[0]":1,"c[1]":2}`。
pub fn flatten(value: &Value) -> Value {
    if value.is_null()
        || (value.is_object() && value.as_object().map(|o| o.is_empty()).unwrap_or(false))
    {
        return Value::Object(Map::new());
    }
    let mut out = Map::new();
    flatten_inner(value, "", &mut out);
    Value::Object(out)
}

/// 还原展平结果：支持 `a.b`、`a[0]`、`a.b[1].c` 三种写法。
pub fn unflatten(value: &Value) -> CoreResult<Value> {
    let object = value
        .as_object()
        .ok_or_else(|| CoreError::invalid("展平数据需要是对象"))?;
    let mut root = Value::Object(Map::new());
    for (path, leaf) in object {
        let segments = parse_path(path)?;
        insert_at(&mut root, &segments, leaf)?;
    }
    Ok(root)
}

fn insert_at(target: &mut Value, segments: &[Segment], leaf: &Value) -> CoreResult<()> {
    let Some((first, rest)) = segments.split_first() else {
        *target = leaf.clone();
        return Ok(());
    };
    match first {
        Segment::Key(key) => {
            if !target.is_object() {
                *target = Value::Object(Map::new());
            }
            let map = target.as_object_mut().unwrap();
            let entry = map.entry(key.clone()).or_insert(Value::Null);
            insert_at(entry, rest, leaf)?;
        }
        Segment::Index(index) => {
            if !target.is_array() {
                *target = Value::Array(Vec::new());
            }
            let array = target.as_array_mut().unwrap();
            while array.len() <= *index {
                array.push(Value::Null);
            }
            insert_at(&mut array[*index], rest, leaf)?;
        }
    }
    Ok(())
}

enum Segment {
    Key(String),
    Index(usize),
}

fn parse_path(path: &str) -> CoreResult<Vec<Segment>> {
    let mut segments = Vec::new();
    let mut chars = path.chars().peekable();
    let mut key = String::new();
    let flush = |key: &mut String, segments: &mut Vec<Segment>| {
        if !key.is_empty() {
            segments.push(Segment::Key(std::mem::take(key)));
        }
    };
    while let Some(ch) = chars.next() {
        match ch {
            '.' => flush(&mut key, &mut segments),
            '[' => {
                flush(&mut key, &mut segments);
                let mut digits = String::new();
                for next in chars.by_ref() {
                    if next == ']' {
                        break;
                    }
                    digits.push(next);
                }
                let index: usize = digits
                    .trim()
                    .parse()
                    .map_err(|_| CoreError::invalid(format!("无效的数组下标：[{digits}]")))?;
                segments.push(Segment::Index(index));
            }
            other => key.push(other),
        }
    }
    flush(&mut key, &mut segments);
    Ok(segments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn table_columns_union_and_paging() {
        let value = json!([
            { "id": 1, "name": "a" },
            { "id": 2, "extra": true }
        ]);
        let table = to_table(&value, 10, 0).unwrap();
        assert_eq!(table.columns, vec!["id", "name", "extra"]);
        assert_eq!(table.total, 2);
        assert_eq!(table.rows[1][2], json!(true));
        assert_eq!(table.rows[0][2], Value::Null);

        let page = to_table(&value, 1, 1).unwrap();
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0][0], json!(2));
    }

    #[test]
    fn table_scalar_and_object_forms() {
        assert_eq!(
            to_table(&json!([1, 2]), 10, 0).unwrap().columns,
            vec!["value"]
        );
        let object = to_table(&json!({ "a": 1 }), 10, 0).unwrap();
        assert_eq!(object.columns, vec!["key", "value"]);
        assert_eq!(object.rows[0][0], json!("a"));
    }

    #[test]
    fn flatten_and_unflatten_round_trip() {
        let value = json!({ "a": { "b": 1 }, "c": [1, 2], "d": { "e": [ { "f": true } ] } });
        let flat = flatten(&value);
        assert_eq!(flat["a.b"], 1);
        assert_eq!(flat["c[1]"], 2);
        assert_eq!(flat["d.e[0].f"], true);
        assert_eq!(unflatten(&flat).unwrap(), value);
        assert!(unflatten(&json!({ "a[x]": 1 })).is_err());
    }
}
