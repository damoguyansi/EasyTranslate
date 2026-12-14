# JSON 能力与 IPC 契约

本文对应计划 §4 / §5.14。实现位于：

- `src-tauri/crates/et-core/src/json/`：纯 Rust 解析、查询、Schema、Diff、转换、修复、表格、Smart 格式、路径转换。
- `src-tauri/src/tools.rs`：Tauri 命令（async + `spawn_blocking`）。
- `src-tauri/src/json_docs.rs`：文档池、LRU、generation。
- `src/workspace/main.js` / `json-tools.js`：工作台前端。

## 1. 解析格式

| 模式 | 说明 |
| --- | --- |
| `json` | 严格 JSON |
| `jsonc` | 注释、尾逗号 |
| `json5` | 单引号、无引号键、十六进制等 |
| `jsonl` / `ndjson` | 每行一个 JSON，聚合为数组 |
| `auto` | 依次尝试 JSON → JSONL → JSONC → JSON5 |

`json_parse` 返回实际识别到的 `mode`。

## 2. 文档池（大文档路径）

问题：10 MB 文本在每次查询/校验/对比时都经 IPC 重传，既慢又占内存；同步命令还会占用 Tauri 主线程。

契约：

1. `json_parse{text,mode?}`：完整文本只传一次，返回：
   ```json
   {
     "ok": true,
     "mode": "json",
     "value": {},
     "docId": "doc-1-1",
     "stats": { "ms": 12, "bytes": 10485760, "nodes": 123456 },
     "textStats": { "chars": 10485760, "lines": 200000, "bytes": 10485760 }
   }
   ```
   字段名即 `mode`、`docId`、`stats`、`textStats`。
2. `json_doc_put{text,mode?}`：只需要 docId、不需要树值时使用（例如 Diff 右侧文档）。
3. 后续命令接受 `docId`，同时保留 `text` 兼容入口：
   - `json_query{docId,lang,expression}`
   - `json_schema_validate{docId,schema}`
   - `json_schema_infer{docId}`
   - `json_diff{beforeDocId,afterDocId,mode?}`
   - `json_convert{docId,to,from?}`
   - `json_repair{docId}`
   - `json_table{docId,limit,offset,sort?,desc?,filter?}`
   - `json_format{docId,indent?,sortKeys?,style?}`
   - `json_validate{docId}` / `json_minify{docId}` / `json_flatten{docId}` / `json_unflatten{docId}`
4. `json_doc_drop{docId}` 主动释放；池上限 `MAX_DOCS=8`、`MAX_TOTAL_BYTES=96 MiB`，按 LRU 淘汰。
5. 文档池缓存 `Arc<str>` 文本与 `Arc<Value>` 已解析值，后续命令不重复解析。

前端流程：编辑器 debounce 后调用一次 `json:parse`，缓存 `docId`；工具面板通过 `getDocArg()` 传 docId；解析失败（例如待修复的坏 JSON）自动回退到 `text` 兼容入口。

## 3. 线程、generation 与超时

- 所有重命令为 `async`，实际工作通过 `tauri::async_runtime::spawn_blocking` 执行，Tauri 主线程只做参数/结果搬运。
- 每个命令通道维护 generation：新请求会覆盖旧请求；旧任务即使跑完，也返回：
  ```json
  { "ok": false, "cancelled": true, "error": { "message": "已被更新的请求覆盖" } }
  ```
- 超过 15 秒返回：
  ```json
  { "ok": false, "timeout": true, "error": { "message": "处理超时（15 秒）..." } }
  ```
- 取消是“结果级”的：blocking 任务无法安全强杀；过期结果不会回传/写文档池。

## 4. 统一 stats

除 `json_path`（同步、毫秒级）外，所有 JSON 重命令返回：

```json
"stats": { "ms": 12, "bytes": 10485760, "nodes": 123456 }
```

- `ms`：从派发到 blocking 任务返回的墙钟毫秒（含排队）。
- `bytes`：输入文档字节数；Diff 为两侧之和。
- `nodes`：JSON 值树节点数（对象/数组本身各算一个节点；标量算一个节点）。

前端查询/校验/Diff/转换/表格面板均显示状态 + `ms` + 体积 + 节点数。

## 5. Smart 格式（`json_format` style=smart）

计划允许 fracturedjson 或等价实现。本项目未引入新依赖，在 `format.rs` 实现等价规则：

- 顶层容器始终逐层展开。
- 嵌套的“扁平”容器（直接子项都是标量）在单行不超过 100 字符时保持单行，例如：
  ```json
  {
    "tags": ["a", "b", "c"],
    "meta": {"ok": true, "count": 2}
  }
  ```
- 长数组、嵌套容器继续展开，保持可读性。
- 无法解析时回退到宽松结构排版，并标记 `loose:true`。

## 6. 表格（`json_table`）

- 输入：对象数组 → 列并集；标量数组 → 单列；对象 → key/value 两列。
- `sort`：列名；`desc`：是否降序；`filter`：大小写不敏感的子串筛选（所有列）。
- 排序/筛选在分页前完成；返回 `total`（原始行数）与 `matched`（筛选后行数）。
- 工作台表格面板：表头点击排序、升/降序切换、筛选框、分页、单元格点击复制。

## 7. 路径（`json_path`）

`json_path{nodeId,style,docId?}`：

- `nodeId` 支持 JSONPath（`$.a[0]`）、JSON Pointer（`/a/0`）、jq path（`.a[0]`）、裸路径（`a.b[0]`）。
- `style=jsonpath` 输出 `$...`；`style=jq` 输出 `.a[0]...`。
- 工作台树选中节点后，可用「JSONPath」「jq」按钮复制对应路径。

## 8. 命令清单（JSON）

```text
json_parse / json_doc_put / json_doc_drop / json_stats
json_validate / json_format / json_minify / json_escape / json_unescape
json_query / json_schema_validate / json_schema_infer / json_diff
json_convert / json_repair / json_table / json_flatten / json_unflatten
json_path
```

## 9. 限制与延期

- JSON Pointer 的数字段按数组下标处理，键名恰好是数字时会与下标歧义。
- Smart 格式对超出 `i64/u64` 的大整数会经过 `serde_json::Value`，可能丢失原文精度；默认 pretty 路径仍保留大整数原文。若需要 Smart + 大整数保真，后续需改为基于 token 的排版。
- 15 秒超时后 blocking 任务仍会继续占用线程直到完成；这是 Rust 线程池无法安全强杀的已知限制。
- 表格筛选是简单子串匹配，不支持表达式。
