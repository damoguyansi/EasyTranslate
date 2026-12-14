//! JSON 工具：智能解析（含多层转义）、格式化、压缩、排序、错误定位、降级排版。
//!
//! 后续阶段会在本模块下加入 `query` / `validate` / `diff` / `convert` / `repair` / `table` / `schema`。

use serde_json::Value;

pub mod convert;
pub mod diff;
pub mod format;
pub mod modes;
pub mod parse;
pub mod path;
pub mod query;
pub mod repair;
pub mod schema;
pub mod table;

pub use format::{
    escape_json_string, format_bytes, format_json, format_json_style, format_loose, format_smart,
    join_path, minify_json, sort_keys_deep, text_stats, unescape_json_string, value_type,
    FormatOutcome, FormatStyle, SAMPLE_JSON,
};
pub use parse::{describe_error, looks_like_json, parse_smart, validate_json, JsonError, Parsed};

pub use convert::{detect as detect_format, DataFormat};
pub use diff::{diff, DiffEntry, DiffKind};
pub use modes::{parse_as, parse_auto, JsonMode};
pub use path::{node_path, PathStyle};
pub use query::{run as run_query, QueryLang, QueryOutcome};
pub use repair::{repair, RepairOutcome};
pub use schema::{infer as infer_schema, validate as validate_schema, SchemaIssue};
pub use table::{flatten, to_table, to_table_query, unflatten, Table, TableQuery};

/// 统计 JSON 值树中的节点数（对象/数组本身各算一个节点）。
pub fn count_nodes(value: &Value) -> usize {
    match value {
        Value::Array(items) => 1 + items.iter().map(count_nodes).sum::<usize>(),
        Value::Object(map) => 1 + map.values().map(count_nodes).sum::<usize>(),
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn node_count_covers_containers_and_scalars() {
        assert_eq!(count_nodes(&json!({ "a": [1, 2], "b": null })), 5);
        assert_eq!(count_nodes(&json!(true)), 1);
    }
}
