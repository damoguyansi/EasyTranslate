# 原生钉图（NSImageView）实验记录

目标：用 AppKit 原生视图替换 WebView 钉图，去掉每张钉图的 WebView/JS 开销。

## 已验证可行

- 纯 AppKit 自建窗口（NSWindow + NSImageView + `NSImage::initWithCGImage:size:`）在独立 Swift 程序与 `et_macos::pin_probe` 中都能正确显示 PNG。
- 说明图像解码/绘制链路本身没有问题。

## 未打通：在应用进程内不绘制

尝试了两种接入方式，均失败：

1. **Tauri 原生窗口 + NSImageView 子视图**
   - `tauri::WindowBuilder`（`unstable` feature）+ `ns_window()` + `setContentView`。
   - 现象：窗口出现，但图像空白；用自定义 `drawRect` 填红可确认视图存在且在绘制，但 `NSImage.drawInRect` 输出为空。
2. **完全自建 NSWindow + NSImageView（在主线程回调里创建）**
   - 窗口出现（带阴影、位置/尺寸正确），但图像仍空白。
   - 同一张 PNG 存盘后由 Swift 程序加载可正常显示。

### 已排除

- PNG 解码：`CGImage` 预解码后再交给 `NSImage`，仍空白。
- 文件懒加载：改为 `initWithContentsOfFile` 并保留文件，仍空白。
- 视图子类：去掉自定义 `drawRect`/子类，使用系统 `NSImageView`，仍空白。

### 待验证的方向

- `NSImage` 在应用进程内是否被 AppKit 判定为“无效/空表示”（检查 `image.isValid`、`representations`）。
- 窗口 threading/activation：Tauri 的 `NSApplication` 主循环与 `run_on_main_thread` 的时序，是否需要在 `applicationDidFinishLaunching` 之后再创建窗口。
- 使用 `CALayer.contents = CGImage` 的 layer-hosted 视图替代 `NSImageView`。
- 直接以 `NSWindow` 子类实现拖动/缩放/菜单，绕开 Tauri 窗口系统。

## 当前状态（2026-12 复核）

- `capture_finish` 的默认路径已经创建原生 AppKit 钉图窗口（`et_macos::pin::show`），`ET_WEBVIEW_PIN=1` 可回退到 WebView 钉图。
- 但原生版仍缺少右键菜单、复制、保存等交互；WebView 版功能才完整。因此计划中的“原生 NSImageView 钉图完整替代 WebView”**仍是延期项**，README 不把它标记为 ✅。
- 滚动截图同样暂缓（见 `architecture.md`）。两者都需要单独一轮集中攻关，不应以半成品形式交付。

## 性能预期（实现后）

- 每张钉图不再创建 WebView，只保留位图内存。
- 创建延迟从“WebView 初始化”降到“窗口 + 图像视图”，预计毫秒级。
- 具体收益需在实现后用 `perf` 采样验证，不在此处给未实测数字。