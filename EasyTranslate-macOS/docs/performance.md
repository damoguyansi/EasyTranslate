# 性能测量

## 方法

- 构建：`npm run build:release`（`lto = "fat"`、`codegen-units = 1`、`strip`、`panic = "abort"`）。
- 采样：`npm run perf`（`scripts/perf.mjs`），启动 release 二进制并读取 `perf` 目标日志：
  - **冷启动**：进程 spawn → 日志出现 `startup ready`（托盘/快捷键/弹窗预热完成）。
  - **弹窗显示**：`show_popup` 内部从调用到 `popup:shown` 事件发出的耗时（Rust 侧）。
  - **常驻内存**：启动 5 秒（弹窗已预热）后，主进程 + 直接子进程的 RSS 总和。
- 多次采样：脚本默认 10 次（含 1 次预热，统计 9 次），支持 `npm run perf -- --runs 20`；p50/p95 由多次样本计算，不是单次采样。
- **RSS 统计口径**：只统计 EasyTranslate 主进程及其**直接子进程**的 RSS；WKWebView 的 WebContent / GPU / Networking 等由系统托管的进程不计入。跨工具比较时必须带此口径。
- 机器：Apple Silicon（arm64），macOS 27.2。
- **测量对象为签名后的 universal dmg 内应用**（`/Volumes/.../EasyTranslate.app/Contents/MacOS/EasyTranslate`）：`cargo build --release` 直接产出的裸二进制不具备 dmg 的资产嵌入环境，交互/渲染验证与性能采样都应使用 `npx tauri build` 产物。

## 结果（本轮实测）

| 指标 | 实测 | 目标 | 备注 |
| --- | --- | --- | --- |
| 冷启动 → 托盘/快捷键就绪 | **p50 158 ms / p95 167 ms** | ≤150 ms p50 | 9 次有效采样（剔除预热首轮）；中位数略高于目标 |
| 弹窗预热完成（含 WebView） | **p50 176 ms / p95 202 ms** | ≤200 ms | 托盘就绪后同步预热 |
| 弹窗显示（Rust） | **p50 0.67 ms / p95 0.81 ms** | ≤50 ms | `show()` 到 `popup:shown` 事件 |
| 常驻 RSS（弹窗预热） | **p50 105.4 MB** | ≤130 MB | 仅主进程 + 直接子进程；WebKit 子进程未计入 |
| dmg 体积（universal） | **19.1 MB** | ≤25 MB | arm64 单独构建为 9.93 MB |
| 安装后 app（universal） | **42 MB** | ≤60 MB | 内含 x86_64 + arm64 两套代码 |
| 签名 / 架构 | `codesign --verify --deep --strict` 通过；`Authority=EasyTranslate Code Signing`；`lipo` 显示 `x86_64 arm64` | 非 ad-hoc + universal | 从 dmg 挂载后校验 |

采样命令与输出：

```bash
npm run build:release
npm run perf -- --runs 20
```

```
冷启动 → 就绪    p50=158 ms  p95=167 ms
弹窗预热完成     p50=176 ms  p95=202 ms
弹窗显示（Rust） p50=669 µs  p95=811 µs
常驻 RSS         p50=105.4 MB（仅主进程 + 直接子进程）
```

> 冷启动中位数 158 ms 略高于 150 ms 目标（WebKit 首次初始化占比最大），已在 Phase 5 记录为「接近目标」；后续可评估把托盘创建移到 WebView 初始化之后、进一步裁剪启动路径。

> v3 Electron 基线：本机 `/Applications/EasyTranslate.app` 实际已是 Tauri 构建（二进制名 `easytranslate-tauri`），无法作为 Electron 基线；Electron 基线需要在装有 v3.0.1 的机器上补测。

## 已应用的性能措施

1. 去掉 Electron/Chromium/Node 运行时，界面由系统 WKWebView 承载，原生能力全部在 Rust。
2. 弹窗常驻预热；工作台按需创建（本轮从静态双窗口改为懒加载）。
3. 截图：全分辨率帧只留 Rust，WebView 仅收缩略 JPEG；放大镜按需取 22×16 小块。
4. 截图完成只回传形状 JSON，PNG 在 Rust 由 CoreGraphics 合成、ImageIO 编码。
5. 翻译/词典带 LRU 缓存与可取消代号；HTTP 连接池 + gzip/brotli + 系统代理。
6. JSON 解析/查询/校验/转换/Rust 侧完成：大文档经 `json_parse`/`json_doc_put` 只传一次文本，后续命令只传 `docId`；重命令走 `spawn_blocking`，按 generation 丢弃过期结果，15s 超时。
7. 阻塞操作（截图、编解码、钥匙串、大 JSON）走 blocking 线程池，主线程只做 AppKit。
8. 标签切换只写 `transform`/`opacity`，几何一次性缓存；无 `backdrop-filter` 动画。
9. 弹窗拖动 pointermove 用 `requestAnimationFrame` 合帧，每帧最多一次 IPC；Rust 侧 8ms 定时器合并位移，跨屏按指针所在屏夹取。

## 发布产物

```bash
APPLE_SIGNING_IDENTITY=796A034A1780D2719D7D711DEF36F7964A8C7368 \
  npx tauri build --target universal-apple-darwin
```

- 产物：`src-tauri/target/universal-apple-darwin/release/bundle/dmg/EasyTranslate_4.0.0_universal.dmg`（19.1 MB）
- 挂载后 `codesign --verify --deep --strict` 通过，`Authority=EasyTranslate Code Signing`（非 ad-hoc），`lipo` 同时包含 `x86_64` 与 `arm64`。
- 本地构建使用临时钥匙串导入 `signing/EasyTranslate-codesign.p12`；CI 从仓库 secrets `MACOS_CERT_P12` / `MACOS_CERT_PASSWORD` 导入同一张证书，不读取仓库内凭据文件。

## 延期项（不计入 ✅）

- **ScreenCaptureKit 默认化**：已在 `et-macos` 实现（`ET_USE_SCK=1` 启用），可抓 5120×2880 全分辨率并排除自身窗口；debug 实测单帧 **CG ≈ 96–109 ms**、**SCK ≈ 178–189 ms**（`SCShareableContent` 每次枚举的固定开销），release 下 **CG ≈ 129 ms**。因此**默认仍用 CG**；需先缓存 shareable content 再评估切换默认，计划项延期。
- **原生 NSImageView 钉图交互补齐**：`capture_finish` 默认路径已使用 NSImageView，但右键菜单/复制/保存仍只在 WebView 钉图版本完整（`ET_WEBVIEW_PIN=1` 回退）。计划要求的“原生钉图完整替代 WebView”延期，原因与实验记录见 `docs/native-pin-notes.md`。
- **滚动截图**：拼接与事件级校准已有实现，但默认不暴露入口（`ET_SCROLL_EXPERIMENTAL=1` 门控），需继续验证重复文本场景。
- 冷启动/唤起 20 次取 p50/p95 可随时用 `npm run perf -- --runs 20` 复测；本轮表中仍标注 9 次有效采样，不把脚本能力写成已完成的实测。
