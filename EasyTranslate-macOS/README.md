# EasyTranslate · macOS（Rust + Tauri）

> 开发中：Phase 0–4 完成（含工作台 JSON 面板）；Phase 5 性能接近目标；原生钉图交互补齐、ScreenCaptureKit 默认化延期；发布链路进行中。
> 旧版 Electron 实现已归档到 [`../EasyTranslate-macOS-electron/`](../EasyTranslate-macOS-electron)（v3.0.1）。

用 Rust + Tauri 2 重写 macOS 菜单栏工具箱，目标是更低的常驻内存、更快的唤起与截图，以及把翻译、JSON、编码、密码、TOTP、截图标注全部下沉到 Rust。

## 已有能力（Phase 4）

- 菜单栏图标 + 右键菜单（打开、划词、截图、JSON 工作台、编码工具、设置、退出）
- 单实例、开机启动、全局快捷键（注册/冲突检测/录制暂停恢复）
- 弹窗与工作台窗口、原生材质、深浅色跟随
- **弹窗可鼠标拖动**（rAF 合帧、按指针所在屏夹取、归一化坐标 + screenId 位置记忆、拖动即固定、双击标题栏复位）
- **顶部标签块重做**（玻璃滑块、窄窗图标模式、键盘可达、Reduce Motion 降级）
- 设置/历史/草稿存储与 **v3 数据自动导入**（只读旧文件）
- 翻译 / 词典 / 历史 / 朗读：Rust 请求（连接池、系统代理、超时、LRU、可取消）+ 系统语音朗读
- 划词翻译：Accessibility 直读选中文本；个别应用回退到模拟 ⌘C 并在读取后恢复剪贴板，权限缺失时引导授权
- 密码：Rust 无偏随机一次生成主密码 + 候选 + 熵
- 验证码：钥匙串 + AES-256-GCM 保险箱、每秒批量 tick（secret 不下发前端）、Electron v10 自动迁移
- `et-core`：语言检测、编解码、JSON、密码、TOTP、词典、翻译、截图几何；Rust 全仓共 110 项单元测试（app 28 + et-core 68 + et-macos 14；重构前为 96 项）
- 截图：全屏覆盖层、窗口悬停、放大镜取色、7 种标注、复制/保存/钉图、二维码识别（Rust 合成原分辨率 PNG）
- JSON：JSONC/JSON5/JSONL、JSONPath / JMESPath / jq 查询、Schema 校验与推断、结构 Diff、YAML/TOML/CSV/XML 互转、宽松修复、Smart 紧凑格式、`json_path`（JSONPath ↔ jq path）、表格投影/排序/筛选/Flatten；大文档走 docId 文档池，查询/校验/对比/转换/表格/修复在 `spawn_blocking` 执行并返回 `stats{ms,bytes,nodes}`
- 自检：`--selftest` 无界面验证 JSON/编码/TOTP/截图合成与真实翻译、词典请求

## 命令

```bash
npm install
npm run dev          # tauri dev（自动启动 Vite）
npm run build:web    # 只构建前端
npm run test:rust    # 全部 Rust 单测
npm run build:release # release 二进制
npm run perf          # 冷启动 / 弹窗延迟 / RSS 采样
npm test             # 结构/契约测试
npm run fmt          # cargo fmt --check
npm run clippy       # clippy -D warnings
./src-tauri/target/debug/easytranslate --selftest   # 自检（需先 cargo build）
ET_SHOW_POPUP=1 npm run dev   # 启动后自动弹出弹窗，便于目视检查
```

要求：macOS 14+、Xcode Command Line Tools、Rust ≥ 1.82、Node ≥ 20。

打包（universal dmg，需要签名证书）：

```bash
# 本机：把 signing/EasyTranslate-codesign.p12 导入钥匙串后
APPLE_SIGNING_IDENTITY=796A034A1780D2719D7D711DEF36F7964A8C7368 \
  npx tauri build --target universal-apple-darwin
```

CI 使用 `.github/workflows/release-macos.yml`，从仓库 secrets（`MACOS_CERT_P12` / `MACOS_CERT_PASSWORD`）导入同一张固定证书，产物为 `EasyTranslate-<version>-universal.dmg`。仓库不再提交 `signing/*.p12` 与密码文件，签名时使用本机文件或 CI secrets。

## 目录

```
src/                 前端（保留 v3 UI；新增 app/bridge、app/tabs、app/drag）
src-tauri/src/       Tauri 应用层（窗口/托盘/快捷键/存储/拖动/命令）
src-tauri/crates/et-core/   纯 Rust 业务核心
src-tauri/crates/et-macos/  macOS 原生能力（按阶段接入）
scripts/             结构与契约测试
docs/                架构说明
```

## 阶段

| 阶段 | 内容 | 状态 |
| --- | --- | --- |
| 0 | 脚手架、et-core、配置、基线 | ✅ |
| 1 | 外壳：托盘/窗口/快捷键/存储/迁移 | ✅ |
| 1.5 | 弹窗拖动 + 标签块 | ✅ |
| 2 | JSON 基础、编码/哈希/时间、密码、Auth 与保险箱迁移 | ✅ |
| 3 | 截图、标注合成、QR、钉图 | ⚠️ 抓屏/标注/QR 完成；原生 NSImageView 钉图仍延期（右键菜单/复制/保存未补齐，见 `docs/native-pin-notes.md`）；ScreenCaptureKit 默认化延期（CG 更快，见 `docs/performance.md`） |
| 4 | JSON 扩展（JSONC/JSON5/JSONL、查询、Schema、Diff、表格、YAML/TOML/CSV/XML 互转、修复） | ✅ |
| 5 | 性能加固（启动/唤起/RSS 基准） | 🟡 冷启动中位数 158 ms，略高于 150 ms 目标 |
| 6 | universal 签名构建、CI、beta | 进行中（本地已产出签名 universal dmg；CI 工作流已加） |
| 7 | 替换旧目录、发布 v4.0.0 | 🟡 目录已切换；`tauri-v4.0.0-beta.1` tag 未创建/推送 |
| 8 | 微信对齐：窗口阴影 ✅ / 原生覆盖层（选区/7 种标注/工具条/放大镜取色/复制/保存/钉图/OCR，可用 ET_NATIVE_CAPTURE=1 接管截图）✅ / 原生钉图交互补齐（延期）/ 滚动拼接（实验门控，未开放） | 进行中 |

## 计划范围变更

- **Auth 端到端加密同步**：计划 §2.3 原定“不做云同步”。仓库后续提交（`5b45c66` 起）加入了 Argon2id + AES-256-GCM 的目录同步（`src-tauri/src/sync.rs`、设置页与 Auth 状态条）。计划内没有该条目，按“实现阶段追加的范围变更”处理；如果它不是你后来追加的需求，按下一节步骤回退。发布说明需单独标注，验收对照表不把它算作原计划完成项。
- 回退方式：删除 `src-tauri/src/sync.rs`、`lib.rs` 中的 `sync::*` 注册、`state.rs` 的 `sync` 字段、`src-tauri/Cargo.toml` 的 `argon2`/`aes-gcm` 等依赖，以及 `src/popup/index.html`/`settings.js`/`auth.js` 的同步入口。该功能是增量模块，回退不影响翻译/JSON/截图等计划内能力。

## 文档

- [`docs/architecture.md`](docs/architecture.md)：分层、窗口、IPC、截图与 JSON 架构
- [`docs/json-features.md`](docs/json-features.md)：JSON 能力、文档池、命令契约、stats 与取消
- [`docs/migration.md`](docs/migration.md)：v3 数据迁移、签名与回滚
- [`docs/release.md`](docs/release.md)：CI、cargo deny、dmg 体积门禁、tag 发布
- [`docs/performance.md`](docs/performance.md)：性能测量方法与统计口径

## 权限

- 屏幕录制：截图需要（Phase 3 接入）
- 辅助功能：划词翻译需要（通过 Accessibility 直接读取选中文本）

签名沿用同一张固定自签名证书（本机 `signing/EasyTranslate-codesign.p12`，CI 从仓库 secrets 导入），升级后「屏幕录制 / 辅助功能」授权保持有效。凭据文件不入库，见 `.gitignore` 与 `signing/README.md`。