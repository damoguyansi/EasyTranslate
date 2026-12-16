# EasyTranslate macOS（Rust + Tauri）架构

> 状态：Phase 0–5 完成；JSON 工作台（查询/校验/对比/转换/表格/jq/JSONPath）已接入 Rust。原生钉图交互补齐、ScreenCaptureKit 默认化列为延期项（见 `performance.md`、`native-pin-notes.md`）。

## 1. 分层

```
src/                        WKWebView 页面（保留 v3 UI）
  app/bridge.js             invoke / listen 封装 + 浏览器预览 mock + 旧通道适配
  app/tabs.js               标签滑块、键盘导航、尺寸缓存
  app/drag.js               拖动指针采样（Rust 负责坐标换算与夹取）
  popup/ workspace/ capture/ ui/
src-tauri/src/              Tauri 应用层
  lib.rs                    插件、启动顺序、命令注册
  state.rs                  全局状态（存储、引脚、拖动、快捷键映射）
  store.rs                  设置/历史/草稿/保险箱 + v3 数据导入
  windows.rs                弹窗/工作台、定位、主题、失焦隐藏
  drag.rs                   拖动会话、指针屏夹取、8ms 合并、归一化位置 + screenId
  json_docs.rs              JSON 文档池（Arc 文本/Value）与 generation
  tray.rs                   托盘图标与菜单
  shortcuts.rs              全局快捷键注册与冲突检测
  commands.rs               前端唯一入口（薄适配）
  net.rs                    HTTP 客户端（连接池/压缩/超时/系统代理）
  translate.rs              翻译、词典、历史、朗读、剪贴板命令
  tools.rs                  JSON / 编码 / 哈希 / 时间戳 / 密码命令（JSON 重命令 async + spawn_blocking）
  auth.rs                   保险箱（钥匙串 + AES-256-GCM）
  auth_commands.rs          TOTP 账号增删改查、tick、v10 迁移
  legacy_crypto.rs          Electron safeStorage v10 解密
  capture.rs                截图会话、覆盖层、合成/复制/保存/钉图/二维码
  selftest.rs               --selftest 无界面自检
src-tauri/crates/et-core/   纯 Rust 业务核心（可单测，无平台依赖）
  language / codec / password / totp / dictionary / translator / geometry
  json/  parse · format · modes(JSONC/JSON5/JSONL) · query(JSONPath/JMESPath) ·
         schema(校验/推断) · diff · convert(YAML/TOML/CSV/XML) · repair · table(表格/Flatten)
src-tauri/crates/et-macos/  macOS 原生能力
  screen / windows / annotate / qr / selection / pasteboard / speech / permissions
```

线程约定：AppKit 只在主线程；网络与定时走 Tokio；截图、编解码、QR、大 JSON 解析、标注合成、钥匙串走 `spawn_blocking`。主线程不做重 CPU 工作。

## 2. 窗口模型

| 窗口 | 层级 | 行为 |
| --- | --- | --- |
| `popup` 420×600 | popUpMenu / NSPanel 非激活 | 失焦隐藏、可固定、可拖动、跨 Space 可见 |
| `workspace` 1180×760 | 普通窗口 + Overlay 标题栏 | 关闭隐藏、可置顶（Phase 5 改为空闲销毁） |
| `overlay`（运行时创建） | 置顶 + 跨 Space | 截图覆盖层：缩略预览 + 标注，禁止拖动 |
| `pin-*` | floating | 钉图窗口，独立 WebView（原生 NSImageView 版本列入 Phase 5） |

弹窗定位：托盘点击 → 光标下方居中；其余 → 上次拖动位置，否则光标屏幕 16% 高度居中；全部经 `clamp_to_work_area` 夹取。

## 3. 拖动

- 触发区：`[data-drag-surface]`（标题栏、标签栏），且不在交互元素上。
- 阈值 3px，位移采样合并到 `requestAnimationFrame`，每帧最多一次 IPC；15s 兜底结束。
- Rust 侧按窗口 `scale_factor` 把逻辑位移换算成物理像素，8ms 定时器合并 pending 位移，跨屏按**指针所在屏**夹取后 `set_position`。
- 结束后写入 `settings.popupPosition = { screenId, x, y }`（x/y 为工作区内归一化坐标）；显示器移除/分辨率变化导致 screenId 不匹配时，下次显示回正到默认锚点。
- 拖动即固定（`dragPinsPopup`，默认 true），与服务端无状态交互一致。
- 不使用 `data-tauri-drag-region`：非激活 NSPanel 未聚焦时首击只聚焦（tauri#11605）；macOS 27.2 上 `performWindowDragWithEvent:` 存在间歇失效（warp#16508）。

## 4. 标签块

- 两级头部：40px 标题栏（拖动 + 品牌 + 动作）+ 44px 标签栏（玻璃滑块 pill）。
- 仅在 `transform` / `width` 上做动画，切换前一次性缓存几何；`ResizeObserver` 处理尺寸变化。
- 容器查询：≤400px 隐藏文字只留图标，≤340px 进一步压缩并隐藏截图入口。
- 可达性：`role=tablist/tab`、`aria-selected`、方向键/Home/End、焦点环；`prefers-reduced-motion` 与 `prefers-contrast` 降级。

## 5. IPC 契约

命令统一 snake_case、参数 camelCase、错误返回中文文案。前端通过 `src/app/bridge.js` 调用：

| 领域 | 命令 |
| --- | --- |
| 设置 | `settings_get` / `settings_set` / `app_info` |
| 弹窗 | `popup_show` / `popup_hide` / `popup_toggle` / `popup_set_pinned` |
| 拖动 | `popup_drag_start` / `popup_drag_move` / `popup_drag_end` |
| 工作台 | `workspace_open` / `workspace_meta` / `workspace_toggle_pin` |
| 草稿 | `draft_get` / `draft_set` |
| 快捷键 | `shortcuts_validate` / `shortcuts_apply` / `shortcuts_suspend` / `shortcuts_resume` |
| 迁移/系统 | `migration_status` / `migration_ack` / `app_permissions` / `app_open_permission` / `app_open_url` / `app_quit` |
| 翻译/词典 | `translate_run`（可取消、LRU）/ `dict_lookup` |
| 历史 | `history_list` / `history_add` / `history_remove` / `history_clear` |
| 朗读/剪贴板 | `speech_speak` / `speech_stop` / `clipboard_write_text` / `clipboard_read` |
| 工具 | `json_validate` / `json_format` / `json_minify` / `json_escape` / `json_unescape` / `json_stats` / `codec_convert` / `time_parse` / `hash_text` / `password_generate` |
| JSON 扩展 | `json_parse`（auto/json/jsonc/json5/jsonl）/ `json_query`（JSONPath/JMESPath）/ `json_schema_validate` / `json_schema_infer` / `json_diff` / `json_convert`（YAML/TOML/CSV/XML）/ `json_repair` / `json_table` / `json_flatten` / `json_unflatten` |
| 验证码 | `auth_list` / `auth_tick` / `auth_add_manual` / `auth_add_payload` / `auth_update` / `auth_remove` / `auth_reorder` / `auth_paste` / `auth_migration_status` |
| 截图 | `capture_start` / `capture_meta` / `capture_preview`（Raw JPEG）/ `capture_loupe`（Raw RGBA）/ `capture_overlay_ready` / `capture_cancel` / `capture_finish` |
| 钉图 | `pin_ready` / `pin_move` / `pin_close` / `capture_close_all_pins` / `capture_has_pins` |

事件：`popup:shown`、`settings:changed`、`workspace:open`，后续增加 `capture:*`、`auth:*`、`migration:notice`。

## 5.1 截图流程（Phase 3）

1. 快捷键/托盘 → `capture_start`：检查屏幕录制权限 → 隐藏弹窗/覆盖层 → 等 120ms。
2. `CGEvent` 取鼠标全局坐标 → 选定显示器 → `CGDisplayCreateImage` 抓全分辨率帧（RGBA，留在 Rust）。
3. 缩略图长边 ≤2560 → JPEG(q82) 通过 Raw Response 给覆盖层；`CGWindowListCopyWindowInfo` 进程内枚举窗口 → 归一化为覆盖层本地坐标。
4. 覆盖层页面加载后 `capture_meta` 拉取会话（避免事件早于页面丢失），取预览、绘制、`capture_overlay_ready` 后显示。
5. 放大镜按需 `capture_loupe` 取 22×16 设备像素 RGBA；前端放大显示并取中心色。
6. 完成时前端只回传 `{action, rect, shapes, scaleFactor}`：Rust 用 CoreGraphics/CoreText 在选区原分辨率合成（矩形/椭圆/箭头/画笔/马赛克取色/文字/序号），ImageIO/image 编码 PNG。
7. `copy` 写剪贴板、`save` 走系统保存面板、`pin` 创建钉图窗口、`qr` 用 rqrr 解码（缩放/反色/旋转多轮尝试）。

抓屏：默认 `CGDisplayCreateImage`（实测更快），`ET_USE_SCK=1` 可切到 ScreenCaptureKit（已验证 5120×2880 全分辨率、可排除自身窗口）；SCK 链接需要 CLT 的 Swift 运行库路径，已在 `et-macos/build.rs` 中补齐。钉图默认使用原生 AppKit 窗口（NSImageView + NSBitmapImageRep），拖动/滚轮缩放/双击关闭；`ET_WEBVIEW_PIN=1` 可回退到 WebView 钉图（含右键菜单/复制/保存）。原生版的菜单与复制保存仍未补齐，因此“原生钉图完整替代 WebView”按计划列为延期项，不标记完成。

## 5.1.1 划词翻译

- 主路径：`AXUIElementCreateSystemWide` → 聚焦元素 → `AXSelectedText`，不碰剪贴板。
- 无辅助功能权限时调用 `AXIsProcessTrustedWithOptions`（带 Prompt）触发系统授权，并让弹窗提示去设置页。
- 未选中文本时提示「没有读取到选中文本」。
- 回退路径：AX 读不到时，写入唯一标记 → `CGEvent` 发送 ⌘C → 轮询剪贴板（≤320ms）→ 恢复原内容；优先恢复图片，其次文本（私有格式无法完整还原）。

## 5.1.2 滚动截图（暂缓）

`et-macos::scroll` 已实现帧裁剪、垂直位移检测（全幅搜索 + 置信度）与拼接，并带单测。实测在重复文本（如连续相似行）上仍可能错位——需要接入 `CGEventTap` 监听真实滚动增量做事件级校准后再开放 UI；当前不暴露入口，避免输出错误图片。

## 5.2 JSON 能力（Phase 4）

- 解析：严格 JSON、JSONC（注释/尾逗号）、JSON5（单引号/无引号键/十六进制）、JSONL；`json_parse` 自动识别并返回实际模式。
- 查询：JSONPath（`jsonpath-rust`）、JMESPath（`jmespath`）与 jq（`jaq-core` + `jaq-json` + `jaq-std`），返回结果与命中数。
- 校验：JSON Schema draft 2020-12（`jsonschema`），返回路径 + 文案；`json_schema_infer` 从文档推断（类型并集、属性并集、required 取交集），推断结果可自校验。
- 对比：按对象键/数组下标逐层比较，输出 `added/removed/changed` 与路径（最多 5000 条）。
- 互转：JSON ↔ YAML / TOML / CSV / XML；CSV 采用列并集与转义，TOML 要求对象根节点，XML 统一包 `<root>` 且文本按字符串解析。
- 文档池：`json_parse` / `json_doc_put` 只接收一次完整文本，返回 `docId`；后续 `json_query` / `json_schema_validate` / `json_diff` / `json_convert` / `json_repair` / `json_table` / `json_format` 等命令接受 `docId`（保留 `text` 兼容入口），避免 10MB 文本反复过 IPC。
- 线程与取消：JSON 重命令 `async` + `spawn_blocking`；每通道 generation，新请求覆盖旧结果；15s 超时返回 `timeout:true`，过期任务返回 `cancelled:true`。
- 统一返回 `stats{ms,bytes,nodes}`；节点数为 JSON 值树节点数。
- `json_path{nodeId,style}`：`nodeId` 支持 JSONPath / JSON Pointer / jq path，`style=jsonpath|jq` 输出对应路径。
- `json_format` 的 `style=smart`：短标量数组/小对象保持单行（等价 Smart 紧凑格式，不引入 fracturedjson 依赖）。
- `json_table` 支持 `sort`/`desc`/`filter`，排序/筛选在分页前完成；工作台提供表头点击排序、筛选框、分页与单元格复制。
- 修复：先尝试正常解析，再依次走 JSONC/JSON5/启发式清洗（去注释、去尾逗号、补括号），不破坏合法文档。
- 表格：数组对象 → 列并集 + 分页行数据；`flatten/unflatten` 支持 `a.b`、`a[0]` 路径。
- 弹窗 JSON 已切到 Rust；工作台提供查询/校验/对比/转换/表格五个面板，编辑器校验、格式化、压缩、转义、排序与编码转换也全部走 Rust。
- 对齐 jsontool.cn 的能力：修复、Unicode 编码/解码、JSON↔XML 智能转换、实时行列错误提示；格式化和压缩走「保真路径」（不经过 Value，任意长度整数与原始字符串逐字保留）。


## 6. 存储与迁移

- 新存储：`~/Library/Application Support/com.damoguyansi.easytranslate/store.json`，`schemaVersion: 4`，目录 0700 / 文件 0600，临时文件 + rename 原子写。
- 首次启动读取旧文件（只读）：优先 Electron 实际 userData 目录 `~/Library/Application Support/easytranslate-macos/easytranslate.json`（`authAccountsEncrypted` / `translateHistory` / `theme`）；同时兼容旧文档中的 `EasyTranslate/easytranslate-v3.json`。已有 `store.json` 但缺迁移标记时做一次性回填（不覆盖用户已改的设置/历史/草稿）。
- 归一化 `translate.foreign_target → foreignTarget`、`translate.auto_copy → autoCopy`；未知键丢弃，缺失键用默认值补齐。
- 保险箱：钥匙串（`com.damoguyansi.easytranslate` / `vault-key`）保存 32 字节密钥，AES-256-GCM 加密；首次打开 Auth 时解密 Electron safeStorage `v10`（PBKDF2-SHA1/saltysalt/1003 + AES-128-CBC）并与现有 v3 账号按 id 合并后改存新格式，失败不覆盖旧数据。
- 账号元数据（不含 secret）下发给前端，验证码由 `auth_tick` 每秒批量计算；密钥只在 Rust 内存中。

## 7. 性能约束

- 前端不重复解析：JSON 校验/格式化/查询在 Rust（Phase 2+）。
- 图片不经过 JSON/Base64：截图预览与放大镜走 Raw Response（Phase 3）。
- 标签切换与拖动的每帧工作量恒定，无布局读取。
- release：`lto=fat`、`codegen-units=1`、`strip`、`panic=abort`。

## 8. 验证

```bash
npm test          # 结构/契约测试（命令、事件、配置、版本）
npm run fmt       # cargo fmt --check
npm run clippy    # clippy -D warnings（et-core）
npm run test:rust # et-core 单测
npm run build:web # 前端构建
cargo build --manifest-path src-tauri/Cargo.toml
ET_SHOW_POPUP=1 npm run dev   # 启动后自动弹出弹窗，便于目视检查
ET_SHOW_POPUP=translate ET_SHOW_TEXT="hello world" npm run dev   # 预填文本验证翻译链路
./src-tauri/target/debug/easytranslate --selftest   # 无界面自检（含真实翻译/词典请求）
```
