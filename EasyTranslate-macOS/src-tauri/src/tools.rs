//! 工具类命令：JSON、编码/时间/哈希、密码。
//!
//! 大 JSON 走文档池：`json_parse` / `json_doc_put` 只传一次完整文本并返回 docId，
//! 后续查询/校验/对比/转换/表格/修复只传 docId。所有 JSON 重命令都在
//! `spawn_blocking` 中执行，并按通道 generation 丢弃过期结果（15s 超时）。

use et_core::codec;
use et_core::json as json_tools;
use et_core::json::{FormatStyle, JsonError, JsonMode, PathStyle, TableQuery};
use et_core::password::{self, PasswordOptions};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::State;

use crate::json_docs::JsonDoc;
use crate::state::AppState;

type CmdResult<T> = Result<T, String>;

const JSON_TIMEOUT: Duration = Duration::from_secs(15);

/* ---------------- 基础工具 ---------------- */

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

/* ---------------- JSON 文档池 ---------------- */

#[derive(Debug)]
enum Input {
    Doc(JsonDoc),
    Text(String),
}

impl Input {
    fn bytes(&self) -> usize {
        match self {
            Self::Doc(doc) => doc.bytes,
            Self::Text(text) => text.len(),
        }
    }

    fn nodes(&self) -> usize {
        match self {
            Self::Doc(doc) => doc.nodes,
            Self::Text(_) => 0,
        }
    }

    fn text(&self) -> Arc<str> {
        match self {
            Self::Doc(doc) => doc.text.clone(),
            Self::Text(text) => Arc::from(text.as_str()),
        }
    }
}

#[derive(Debug, Clone)]
struct Prepared {
    text: Arc<str>,
    value: Arc<Value>,
    mode: String,
    bytes: usize,
    nodes: usize,
}

struct JobOutput {
    value: Value,
    bytes: usize,
    nodes: usize,
}

#[derive(Debug, Clone, Copy)]
struct RunMeta {
    generation: u64,
    ms: u64,
}

enum RunOutcome<T> {
    Done(T, RunMeta),
    Cancelled(RunMeta),
    Timeout(RunMeta),
    Failed(String, RunMeta),
}

fn resolve_input(
    state: &AppState,
    doc_id: Option<String>,
    text: Option<String>,
) -> Result<Input, String> {
    if let Some(id) = doc_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let found = state
            .json_docs
            .lock()
            .map_err(|_| "JSON 文档池不可用".to_string())?
            .get(id);
        if let Some(doc) = found {
            return Ok(Input::Doc(doc));
        }
        if let Some(text) = text.filter(|value| !value.is_empty()) {
            return Ok(Input::Text(text));
        }
        return Err("文档已过期，请重新解析后再试".to_string());
    }
    match text {
        Some(text) if !text.is_empty() => Ok(Input::Text(text)),
        _ => Err("缺少文档内容".to_string()),
    }
}

fn parse_mode(text: &str, mode: Option<&str>) -> Result<(Value, String), JsonError> {
    match JsonMode::parse(mode.unwrap_or("auto")) {
        Some(selected) => {
            let value = json_tools::parse_as(text, selected)?;
            Ok((value, selected.as_str().to_string()))
        }
        None => {
            let (value, detected) = json_tools::parse_auto(text)?;
            Ok((value, detected.as_str().to_string()))
        }
    }
}

fn prepare(input: Input, mode: Option<&str>) -> Result<Prepared, JsonError> {
    match input {
        Input::Doc(doc) => Ok(Prepared {
            text: doc.text,
            value: doc.value,
            mode: doc.mode,
            bytes: doc.bytes,
            nodes: doc.nodes,
        }),
        Input::Text(text) => {
            let (value, mode) = parse_mode(&text, mode)?;
            let nodes = json_tools::count_nodes(&value);
            Ok(Prepared {
                text: Arc::from(text.as_str()),
                value: Arc::new(value),
                mode,
                bytes: text.len(),
                nodes,
            })
        }
    }
}

fn with_prepared<F>(input: Input, mode: Option<&str>, work: F) -> JobOutput
where
    F: FnOnce(&Prepared) -> Value,
{
    let bytes = input.bytes();
    let nodes = input.nodes();
    match prepare(input, mode) {
        Ok(prepared) => JobOutput {
            value: work(&prepared),
            bytes: prepared.bytes,
            nodes: prepared.nodes,
        },
        Err(error) => JobOutput {
            value: json!({ "ok": false, "error": error }),
            bytes,
            nodes,
        },
    }
}

fn stats_json(meta: RunMeta, bytes: usize, nodes: usize) -> Value {
    json!({ "ms": meta.ms, "bytes": bytes, "nodes": nodes })
}

fn attach_stats(mut value: Value, meta: RunMeta, bytes: usize, nodes: usize) -> Value {
    if let Some(map) = value.as_object_mut() {
        map.insert("generation".to_string(), json!(meta.generation));
        map.insert("stats".to_string(), stats_json(meta, bytes, nodes));
    }
    value
}

fn failed_response(message: impl Into<String>, meta: RunMeta, bytes: usize, nodes: usize) -> Value {
    attach_stats(
        json!({ "ok": false, "error": { "message": message.into() } }),
        meta,
        bytes,
        nodes,
    )
}

fn cancelled_response(meta: RunMeta, bytes: usize, nodes: usize) -> Value {
    attach_stats(
        json!({
            "ok": false,
            "cancelled": true,
            "error": { "message": "已被更新的请求覆盖" }
        }),
        meta,
        bytes,
        nodes,
    )
}

fn timeout_response(meta: RunMeta, bytes: usize, nodes: usize) -> Value {
    attach_stats(
        json!({
            "ok": false,
            "timeout": true,
            "error": { "message": "处理超时（15 秒），请缩小文档或表达式" }
        }),
        meta,
        bytes,
        nodes,
    )
}

async fn run_blocking_job<T, F>(
    state: &AppState,
    channel: &str,
    requested: Option<u64>,
    job: F,
) -> RunOutcome<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let generation = match state.json_runs.lock() {
        Ok(mut runs) => runs.begin(channel, requested),
        Err(_) => {
            return RunOutcome::Failed(
                "JSON generation 状态不可用".to_string(),
                RunMeta {
                    generation: 0,
                    ms: 0,
                },
            )
        }
    };
    let started = Instant::now();
    let handle = tauri::async_runtime::spawn_blocking(job);
    match tokio::time::timeout(JSON_TIMEOUT, handle).await {
        Ok(Ok(value)) => {
            let meta = RunMeta {
                generation,
                ms: started.elapsed().as_millis() as u64,
            };
            let current = state
                .json_runs
                .lock()
                .map(|runs| runs.is_current(channel, generation))
                .unwrap_or(false);
            if current {
                RunOutcome::Done(value, meta)
            } else {
                RunOutcome::Cancelled(meta)
            }
        }
        Ok(Err(error)) => RunOutcome::Failed(
            format!("JSON 工作线程失败：{error}"),
            RunMeta {
                generation,
                ms: started.elapsed().as_millis() as u64,
            },
        ),
        Err(_) => RunOutcome::Timeout(RunMeta {
            generation,
            ms: started.elapsed().as_millis() as u64,
        }),
    }
}

fn doc_stats(state: &AppState, doc_id: &str) -> (usize, usize) {
    state
        .json_docs
        .lock()
        .ok()
        .and_then(|mut docs| docs.get(doc_id))
        .map(|doc| (doc.bytes, doc.nodes))
        .unwrap_or((0, 0))
}

/* ---------------- JSON 解析 / 文档池命令 ---------------- */

#[tauri::command]
pub async fn json_parse(
    state: State<'_, AppState>,
    text: String,
    mode: Option<String>,
) -> CmdResult<Value> {
    let bytes = text.len();
    let job_mode = mode.clone();
    let outcome = run_blocking_job(
        state.inner(),
        "parse",
        None,
        move || -> Result<Prepared, JsonError> {
            let (value, mode) = parse_mode(&text, job_mode.as_deref())?;
            let nodes = json_tools::count_nodes(&value);
            Ok(Prepared {
                text: Arc::from(text.as_str()),
                value: Arc::new(value),
                mode,
                bytes: text.len(),
                nodes,
            })
        },
    )
    .await;
    match outcome {
        RunOutcome::Done(Ok(prepared), meta) => {
            let doc_id = state
                .json_docs
                .lock()
                .map_err(|_| "JSON 文档池不可用".to_string())?
                .insert(
                    prepared.text.clone(),
                    prepared.value.clone(),
                    prepared.mode.clone(),
                    prepared.nodes,
                );
            let text_stats =
                serde_json::to_value(json_tools::text_stats(&prepared.text)).unwrap_or(Value::Null);
            Ok(attach_stats(
                json!({
                    "ok": true,
                    "value": prepared.value.as_ref(),
                    "mode": prepared.mode,
                    "docId": doc_id,
                    "textStats": text_stats,
                }),
                meta,
                prepared.bytes,
                prepared.nodes,
            ))
        }
        RunOutcome::Done(Err(error), meta) => Ok(attach_stats(
            json!({ "ok": false, "error": error }),
            meta,
            bytes,
            0,
        )),
        RunOutcome::Cancelled(meta) => Ok(cancelled_response(meta, bytes, 0)),
        RunOutcome::Timeout(meta) => Ok(timeout_response(meta, bytes, 0)),
        RunOutcome::Failed(message, meta) => Ok(failed_response(message, meta, bytes, 0)),
    }
}

#[tauri::command]
pub async fn json_doc_put(
    state: State<'_, AppState>,
    text: String,
    mode: Option<String>,
) -> CmdResult<Value> {
    let bytes = text.len();
    let job_mode = mode.clone();
    let outcome = run_blocking_job(
        state.inner(),
        "doc-put",
        None,
        move || -> Result<Prepared, JsonError> {
            let (value, mode) = parse_mode(&text, job_mode.as_deref())?;
            let nodes = json_tools::count_nodes(&value);
            Ok(Prepared {
                text: Arc::from(text.as_str()),
                value: Arc::new(value),
                mode,
                bytes: text.len(),
                nodes,
            })
        },
    )
    .await;
    match outcome {
        RunOutcome::Done(Ok(prepared), meta) => {
            let doc_id = state
                .json_docs
                .lock()
                .map_err(|_| "JSON 文档池不可用".to_string())?
                .insert(
                    prepared.text.clone(),
                    prepared.value.clone(),
                    prepared.mode.clone(),
                    prepared.nodes,
                );
            Ok(attach_stats(
                json!({
                    "ok": true,
                    "docId": doc_id,
                    "mode": prepared.mode,
                }),
                meta,
                prepared.bytes,
                prepared.nodes,
            ))
        }
        RunOutcome::Done(Err(error), meta) => Ok(attach_stats(
            json!({ "ok": false, "error": error }),
            meta,
            bytes,
            0,
        )),
        RunOutcome::Cancelled(meta) => Ok(cancelled_response(meta, bytes, 0)),
        RunOutcome::Timeout(meta) => Ok(timeout_response(meta, bytes, 0)),
        RunOutcome::Failed(message, meta) => Ok(failed_response(message, meta, bytes, 0)),
    }
}

#[tauri::command]
pub fn json_doc_drop(state: State<'_, AppState>, doc_id: String) -> Value {
    let removed = state
        .json_docs
        .lock()
        .map(|mut docs| docs.remove(&doc_id))
        .unwrap_or(false);
    json!({ "ok": true, "removed": removed })
}

#[tauri::command]
pub fn json_stats(
    state: State<'_, AppState>,
    doc_id: Option<String>,
    text: Option<String>,
) -> Value {
    if let Some(doc_id) = doc_id.as_deref() {
        if let Some(doc) = state
            .json_docs
            .lock()
            .ok()
            .and_then(|mut docs| docs.get(doc_id))
        {
            let mut stats =
                serde_json::to_value(json_tools::text_stats(&doc.text)).unwrap_or(Value::Null);
            if let Some(map) = stats.as_object_mut() {
                map.insert("nodes".to_string(), json!(doc.nodes));
            }
            return stats;
        }
    }
    let text = text.unwrap_or_default();
    let mut stats = serde_json::to_value(json_tools::text_stats(&text)).unwrap_or(Value::Null);
    if let Some(map) = stats.as_object_mut() {
        map.insert("nodes".to_string(), json!(0));
    }
    stats
}

/* ---------------- JSON 查询 / 校验 / 对比 ---------------- */

#[tauri::command]
pub async fn json_query(
    state: State<'_, AppState>,
    doc_id: Option<String>,
    text: Option<String>,
    lang: String,
    expression: String,
) -> CmdResult<Value> {
    let input = resolve_input(state.inner(), doc_id, text)?;
    let bytes = input.bytes();
    let nodes = input.nodes();
    let language = json_tools::QueryLang::parse(&lang).map_err(|e| e.message)?;
    let outcome = run_blocking_job(state.inner(), "query", None, move || {
        with_prepared(input, None, |prepared| {
            match json_tools::run_query(&prepared.value, language, &expression) {
                Ok(result) => json!({
                    "ok": true,
                    "value": result.value,
                    "count": result.count,
                }),
                Err(error) => json!({
                    "ok": false,
                    "error": { "message": error.message },
                }),
            }
        })
    })
    .await;
    Ok(finish_outcome(outcome, bytes, nodes))
}

#[tauri::command]
pub async fn json_schema_validate(
    state: State<'_, AppState>,
    doc_id: Option<String>,
    text: Option<String>,
    schema: String,
) -> CmdResult<Value> {
    let input = resolve_input(state.inner(), doc_id, text)?;
    let bytes = input.bytes();
    let nodes = input.nodes();
    let outcome = run_blocking_job(state.inner(), "schema-validate", None, move || {
        with_prepared(input, None, |prepared| {
            let schema_value = match parse_mode(&schema, None) {
                Ok((value, _)) => value,
                Err(error) => return json!({ "ok": false, "error": error }),
            };
            match json_tools::validate_schema(&schema_value, &prepared.value) {
                Ok(issues) => json!({ "ok": issues.is_empty(), "issues": issues }),
                Err(error) => json!({ "ok": false, "error": { "message": error.message } }),
            }
        })
    })
    .await;
    Ok(finish_outcome(outcome, bytes, nodes))
}

#[tauri::command]
pub async fn json_schema_infer(
    state: State<'_, AppState>,
    doc_id: Option<String>,
    text: Option<String>,
) -> CmdResult<Value> {
    let input = resolve_input(state.inner(), doc_id, text)?;
    let bytes = input.bytes();
    let nodes = input.nodes();
    let outcome = run_blocking_job(state.inner(), "schema-infer", None, move || {
        with_prepared(input, None, |prepared| {
            json!({
                "ok": true,
                "schema": json_tools::infer_schema(&prepared.value),
            })
        })
    })
    .await;
    Ok(finish_outcome(outcome, bytes, nodes))
}

#[tauri::command]
pub async fn json_diff(
    state: State<'_, AppState>,
    before_doc_id: Option<String>,
    after_doc_id: Option<String>,
    before: Option<String>,
    after: Option<String>,
    mode: Option<String>,
) -> CmdResult<Value> {
    let left_input = resolve_input(state.inner(), before_doc_id, before)?;
    let right_input = resolve_input(state.inner(), after_doc_id, after)?;
    let bytes = left_input.bytes() + right_input.bytes();
    let nodes = left_input.nodes() + right_input.nodes();
    let job_mode = mode.clone();
    let outcome = run_blocking_job(state.inner(), "diff", None, move || {
        let left = prepare(left_input, job_mode.as_deref());
        let right = prepare(right_input, job_mode.as_deref());
        match (left, right) {
            (Ok(left), Ok(right)) => {
                let entries = json_tools::diff(&left.value, &right.value);
                JobOutput {
                    value: json!({ "ok": true, "entries": entries, "count": entries.len() }),
                    bytes: left.bytes + right.bytes,
                    nodes: left.nodes + right.nodes,
                }
            }
            (Err(error), _) | (_, Err(error)) => JobOutput {
                value: json!({ "ok": false, "error": error }),
                bytes,
                nodes,
            },
        }
    })
    .await;
    Ok(finish_outcome(outcome, bytes, nodes))
}

/* ---------------- 格式化 / 压缩 / 修复 / 转换 ---------------- */

fn finish_outcome(outcome: RunOutcome<JobOutput>, bytes: usize, nodes: usize) -> Value {
    match outcome {
        RunOutcome::Done(output, meta) => {
            attach_stats(output.value, meta, output.bytes, output.nodes)
        }
        RunOutcome::Cancelled(meta) => cancelled_response(meta, bytes, nodes),
        RunOutcome::Timeout(meta) => timeout_response(meta, bytes, nodes),
        RunOutcome::Failed(message, meta) => failed_response(message, meta, bytes, nodes),
    }
}

#[tauri::command]
pub async fn json_validate(
    state: State<'_, AppState>,
    doc_id: Option<String>,
    text: Option<String>,
) -> CmdResult<Value> {
    let input = resolve_input(state.inner(), doc_id, text)?;
    let bytes = input.bytes();
    let nodes = input.nodes();
    let outcome = run_blocking_job(state.inner(), "validate", None, move || {
        with_prepared(input, None, |prepared| {
            match json_tools::validate_json(&prepared.text) {
                Ok(()) => json!({ "ok": true, "mode": prepared.mode }),
                Err(error) => json!({ "ok": false, "error": error }),
            }
        })
    })
    .await;
    Ok(finish_outcome(outcome, bytes, nodes))
}

#[tauri::command]
pub async fn json_format(
    state: State<'_, AppState>,
    doc_id: Option<String>,
    text: Option<String>,
    indent: Option<String>,
    sort_keys: Option<bool>,
    style: Option<String>,
) -> CmdResult<Value> {
    let input = resolve_input(state.inner(), doc_id, text)?;
    let bytes = input.bytes();
    let nodes = input.nodes();
    let indent = indent.unwrap_or_else(|| "2".to_string());
    let sort_keys = sort_keys.unwrap_or(false);
    let style_name = style.unwrap_or_else(|| "pretty".to_string());
    let format_style = FormatStyle::parse(&style_name)
        .ok_or_else(|| format!("未知的格式化风格：{style_name}（可选 pretty / smart）"))?;
    let outcome = run_blocking_job(state.inner(), "format", None, move || {
        let text = input.text();
        let mut output =
            match json_tools::format_json_style(&text, &indent, sort_keys, format_style) {
                Ok(formatted) => json!({
                    "ok": true,
                    "text": formatted.text,
                    "unwrapped": formatted.unwrapped,
                    "loose": formatted.loose,
                    "error": formatted.error,
                    "style": format_style.as_str(),
                }),
                Err(error) => {
                    json!({ "ok": false, "error": error, "style": format_style.as_str() })
                }
            };
        if let Some(map) = output.as_object_mut() {
            map.insert("inputBytes".to_string(), json!(text.len()));
        }
        JobOutput {
            value: output,
            bytes: text.len(),
            nodes,
        }
    })
    .await;
    Ok(finish_outcome(outcome, bytes, nodes))
}

#[tauri::command]
pub async fn json_minify(
    state: State<'_, AppState>,
    doc_id: Option<String>,
    text: Option<String>,
) -> CmdResult<Value> {
    let input = resolve_input(state.inner(), doc_id, text)?;
    let bytes = input.bytes();
    let nodes = input.nodes();
    let outcome = run_blocking_job(state.inner(), "minify", None, move || {
        let text = input.text();
        let value = match json_tools::minify_json(&text) {
            Ok(text) => json!({ "ok": true, "text": text }),
            Err(error) => json!({ "ok": false, "error": error }),
        };
        JobOutput {
            value,
            bytes: text.len(),
            nodes,
        }
    })
    .await;
    Ok(finish_outcome(outcome, bytes, nodes))
}

#[tauri::command]
pub async fn json_repair(
    state: State<'_, AppState>,
    doc_id: Option<String>,
    text: Option<String>,
) -> CmdResult<Value> {
    let input = resolve_input(state.inner(), doc_id, text)?;
    let bytes = input.bytes();
    let nodes = input.nodes();
    let outcome = run_blocking_job(state.inner(), "repair", None, move || {
        let text = input.text();
        let mut output = match json_tools::repair(&text) {
            Ok(outcome) => json!({
                "ok": true,
                "text": outcome.text,
                "value": outcome.value,
                "changed": outcome.changed,
            }),
            Err(error) => json!({ "ok": false, "error": error }),
        };
        if let Some(map) = output.as_object_mut() {
            map.insert("inputBytes".to_string(), json!(text.len()));
        }
        JobOutput {
            value: output,
            bytes: text.len(),
            nodes,
        }
    })
    .await;
    Ok(finish_outcome(outcome, bytes, nodes))
}

#[tauri::command]
pub async fn json_convert(
    state: State<'_, AppState>,
    doc_id: Option<String>,
    text: Option<String>,
    to: String,
    from: Option<String>,
) -> CmdResult<Value> {
    let input = resolve_input(state.inner(), doc_id, text)?;
    let bytes = input.bytes();
    let nodes = input.nodes();
    let target = json_tools::DataFormat::parse(&to).map_err(|error| error.message)?;
    let source = match from.as_deref() {
        Some(name) if !name.is_empty() && name != "auto" => {
            Some(json_tools::DataFormat::parse(name).map_err(|error| error.message)?)
        }
        _ => None,
    };
    let outcome = run_blocking_job(state.inner(), "convert", None, move || {
        let text = input.text();
        let source = source.unwrap_or_else(|| json_tools::detect_format(&text));
        let value = match json_tools::convert::convert(&text, source, target) {
            Ok(output) => json!({
                "ok": true,
                "text": output,
                "from": source,
                "to": target,
            }),
            Err(error) => json!({ "ok": false, "error": { "message": error.message } }),
        };
        JobOutput {
            value,
            bytes: text.len(),
            nodes,
        }
    })
    .await;
    Ok(finish_outcome(outcome, bytes, nodes))
}

/* ---------------- 表格 / Flatten / 路径 ---------------- */

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri 命令参数与前端契约保持扁平
pub async fn json_table(
    state: State<'_, AppState>,
    doc_id: Option<String>,
    text: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
    sort: Option<String>,
    desc: Option<bool>,
    filter: Option<String>,
) -> CmdResult<Value> {
    let input = resolve_input(state.inner(), doc_id, text)?;
    let bytes = input.bytes();
    let nodes = input.nodes();
    let query = TableQuery {
        limit: limit.unwrap_or(500),
        offset: offset.unwrap_or(0),
        sort: sort
            .filter(|column| !column.trim().is_empty())
            .map(|column| (column, desc.unwrap_or(false))),
        filter: filter.filter(|value| !value.trim().is_empty()),
    };
    let outcome = run_blocking_job(state.inner(), "table", None, move || {
        with_prepared(input, None, |prepared| {
            match json_tools::to_table_query(&prepared.value, &query) {
                Ok(table) => json!({ "ok": true, "table": table }),
                Err(error) => json!({ "ok": false, "error": { "message": error.message } }),
            }
        })
    })
    .await;
    Ok(finish_outcome(outcome, bytes, nodes))
}

#[tauri::command]
pub async fn json_flatten(
    state: State<'_, AppState>,
    doc_id: Option<String>,
    text: Option<String>,
) -> CmdResult<Value> {
    let input = resolve_input(state.inner(), doc_id, text)?;
    let bytes = input.bytes();
    let nodes = input.nodes();
    let outcome = run_blocking_job(state.inner(), "flatten", None, move || {
        with_prepared(
            input,
            None,
            |prepared| json!({ "ok": true, "value": json_tools::flatten(&prepared.value) }),
        )
    })
    .await;
    Ok(finish_outcome(outcome, bytes, nodes))
}

#[tauri::command]
pub async fn json_unflatten(
    state: State<'_, AppState>,
    doc_id: Option<String>,
    text: Option<String>,
) -> CmdResult<Value> {
    let input = resolve_input(state.inner(), doc_id, text)?;
    let bytes = input.bytes();
    let nodes = input.nodes();
    let outcome = run_blocking_job(state.inner(), "unflatten", None, move || {
        with_prepared(input, None, |prepared| {
            match json_tools::unflatten(&prepared.value) {
                Ok(restored) => json!({ "ok": true, "value": restored }),
                Err(error) => json!({ "ok": false, "error": { "message": error.message } }),
            }
        })
    })
    .await;
    Ok(finish_outcome(outcome, bytes, nodes))
}

/// 节点路径：`nodeId`（JSONPath / JSON Pointer / jq path）→ JSONPath 或 jq path。
#[tauri::command]
pub fn json_path(
    state: State<'_, AppState>,
    node_id: String,
    style: String,
    doc_id: Option<String>,
) -> CmdResult<Value> {
    let style = PathStyle::parse(&style).map_err(|error| error.message)?;
    let path = json_tools::node_path(&node_id, style).map_err(|error| error.message)?;
    let (bytes, nodes) = doc_id
        .as_deref()
        .map(|doc_id| doc_stats(state.inner(), doc_id))
        .unwrap_or((0, 0));
    Ok(json!({
        "ok": true,
        "path": path,
        "style": style.as_str(),
        "nodeId": node_id,
        "stats": { "ms": 0, "bytes": bytes, "nodes": nodes },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prepares_text_and_counts_nodes() {
        let prepared = prepare(Input::Text("{\"a\":[1,2],\"b\":null}".to_string()), None).unwrap();
        assert_eq!(prepared.mode, "json");
        assert_eq!(prepared.nodes, 5);
        assert_eq!(prepared.bytes, 20);
    }

    #[test]
    fn prepared_job_runs_query_with_stats() {
        let output = with_prepared(Input::Text("{\"a\":[1,2]}".to_string()), None, |prepared| {
            let result =
                json_tools::run_query(&prepared.value, json_tools::QueryLang::Jsonpath, "$.a[*]")
                    .unwrap();
            json!({ "ok": true, "value": result.value, "count": result.count })
        });
        assert_eq!(output.value["value"], json!([1, 2]));
        assert_eq!(output.value["count"], 2);
        assert_eq!(output.nodes, 4);
        assert_eq!(output.bytes, 11);
    }

    #[test]
    fn stats_shape_is_unified() {
        let meta = RunMeta {
            generation: 7,
            ms: 12,
        };
        let value = attach_stats(json!({ "ok": true }), meta, 1024, 33);
        assert_eq!(value["generation"], 7);
        assert_eq!(value["stats"]["ms"], 12);
        assert_eq!(value["stats"]["bytes"], 1024);
        assert_eq!(value["stats"]["nodes"], 33);
        assert!(cancelled_response(meta, 0, 0)["cancelled"]
            .as_bool()
            .unwrap());
        assert!(timeout_response(meta, 0, 0)["timeout"].as_bool().unwrap());
    }
}
