//! 结构对比：逐层比较两份 JSON，输出新增/删除/修改的路径。

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffKind {
    Added,
    Removed,
    Changed,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffEntry {
    pub path: String,
    pub kind: DiffKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<Value>,
}

const MAX_ENTRIES: usize = 5000;

fn join(path: &str, segment: &str) -> String {
    if segment.starts_with('[') {
        format!("{path}{segment}")
    } else if segment
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        format!("{path}.{segment}")
    } else {
        format!("{path}[{segment:?}]")
    }
}

fn diff_inner(before: &Value, after: &Value, path: &str, out: &mut Vec<DiffEntry>) {
    if out.len() >= MAX_ENTRIES {
        return;
    }
    match (before, after) {
        (Value::Object(a), Value::Object(b)) => {
            for (key, value) in a {
                match b.get(key) {
                    Some(other) => diff_inner(value, other, &join(path, key), out),
                    None => out.push(DiffEntry {
                        path: join(path, key),
                        kind: DiffKind::Removed,
                        before: Some(value.clone()),
                        after: None,
                    }),
                }
            }
            for (key, value) in b {
                if !a.contains_key(key) {
                    out.push(DiffEntry {
                        path: join(path, key),
                        kind: DiffKind::Added,
                        before: None,
                        after: Some(value.clone()),
                    });
                }
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            let max = a.len().max(b.len());
            for index in 0..max {
                let segment = format!("[{index}]");
                match (a.get(index), b.get(index)) {
                    (Some(left), Some(right)) => {
                        diff_inner(left, right, &join(path, &segment), out)
                    }
                    (Some(left), None) => out.push(DiffEntry {
                        path: join(path, &segment),
                        kind: DiffKind::Removed,
                        before: Some(left.clone()),
                        after: None,
                    }),
                    (None, Some(right)) => out.push(DiffEntry {
                        path: join(path, &segment),
                        kind: DiffKind::Added,
                        before: None,
                        after: Some(right.clone()),
                    }),
                    _ => {}
                }
            }
        }
        (a, b) if a != b => out.push(DiffEntry {
            path: path.to_string(),
            kind: DiffKind::Changed,
            before: Some(a.clone()),
            after: Some(b.clone()),
        }),
        _ => {}
    }
}

pub fn diff(before: &Value, after: &Value) -> Vec<DiffEntry> {
    let mut out = Vec::new();
    diff_inner(before, after, "$", &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detects_add_remove_change() {
        let before = json!({ "a": 1, "b": { "c": 2 }, "list": [1, 2, 3] });
        let after = json!({ "a": 2, "b": { "c": 2, "d": true }, "list": [1, 3] });
        let entries = diff(&before, &after);
        let find = |path: &str| entries.iter().find(|e| e.path == path);

        assert_eq!(find("$.a").unwrap().kind, DiffKind::Changed);
        assert_eq!(find("$.b.d").unwrap().kind, DiffKind::Added);
        assert!(find("$.b.c").is_none());
        // 数组按位置比较：索引 1 由 2 变为 3，索引 2 被删除
        let changed = find("$.list[1]").unwrap();
        assert_eq!(changed.kind, DiffKind::Changed);
        assert_eq!(changed.before, Some(json!(2)));
        assert_eq!(changed.after, Some(json!(3)));
        let removed = find("$.list[2]").unwrap();
        assert_eq!(removed.kind, DiffKind::Removed);
        assert_eq!(removed.before, Some(json!(3)));
    }

    #[test]
    fn identical_documents_have_no_diff() {
        let value = json!({ "a": [1, { "b": null }] });
        assert!(diff(&value, &value).is_empty());
    }

    #[test]
    fn escapes_unusual_keys() {
        let entries = diff(&json!({}), &json!({ "a-b": 1 }));
        assert_eq!(entries[0].path, "$[\"a-b\"]");
        assert_eq!(entries[0].kind, DiffKind::Added);
    }
}
