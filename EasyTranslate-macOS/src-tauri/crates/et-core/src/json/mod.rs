//! JSON 工具：智能解析（含多层转义）、格式化、压缩、排序、错误定位、降级排版。
//!
//! 后续阶段会在本模块下加入 `query` / `validate` / `diff` / `convert` / `repair` / `table` / `schema`。

pub mod convert;
pub mod diff;
pub mod format;
pub mod modes;
pub mod parse;
pub mod query;
pub mod repair;
pub mod schema;
pub mod table;

pub use format::{
    escape_json_string, format_bytes, format_json, format_loose, join_path, minify_json,
    sort_keys_deep, text_stats, unescape_json_string, value_type, FormatOutcome, SAMPLE_JSON,
};
pub use parse::{describe_error, looks_like_json, parse_smart, validate_json, JsonError, Parsed};

pub use convert::{detect as detect_format, DataFormat};
pub use diff::{diff, DiffEntry, DiffKind};
pub use modes::{parse_as, parse_auto, JsonMode};
pub use query::{run as run_query, QueryLang, QueryOutcome};
pub use repair::{repair, RepairOutcome};
pub use schema::{infer as infer_schema, validate as validate_schema, SchemaIssue};
pub use table::{flatten, to_table, unflatten, Table};
