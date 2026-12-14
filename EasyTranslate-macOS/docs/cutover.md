# Phase 7：切换记录（代码切换已完成，发布门禁未完成）

> 2026-12：已执行目录切换。`EasyTranslate-macOS` 为 Tauri 版主工程，Electron 版归档在 `EasyTranslate-macOS-electron/`。
> 原清单保留如下，并如实标注本次验收能确认的项。

目标：让 Tauri 版成为主 macOS 工程，Electron 版归档保留，发布链路切到 `tauri-v*`。

## 前置条件

- [x] 已完成一次可回滚的提交（切换会移动目录）：仓库历史保留 `EasyTranslate-macOS-electron/` 与切换提交。
- [x] 本地 `cargo test --workspace`、`npm test`、`cargo fmt --check`、`cargo clippy -D warnings`、`npm run build:web` 全绿（本轮验收执行）。
- [x] `EasyTranslate_4.0.0_universal.dmg` 已产出（19.1 MB），`scripts/verify-release.sh` 可校验签名/架构/Info.plist。
- [ ] 已在真实机器上验证：翻译/划词/截图/钉图/Auth 迁移/开机启动。**本次验收未重新做人工交互回归**，只执行自动化门禁与构建。
- [ ] 仓库有推送与 Release 权限（beta 发布需要）。**`tauri-v*` 标签尚未创建/推送**；详见 `docs/release.md`。

## 执行

历史脚本（现已不需要重复执行，目录已完成切换）：

```bash
./scripts/switch-to-tauri.sh
```

脚本行为（当时）：

1. `EasyTranslate-macOS` → `EasyTranslate-macOS-electron`
2. `EasyTranslate-macOS-tauri` → `EasyTranslate-macOS`
3. 更新 `.github/workflows/ci.yml`、`.github/workflows/release-macos.yml` 中的路径
4. 检查是否还有 `EasyTranslate-macOS-tauri` 引用

## 切换后手动更新

- [x] 根 `README.md`：macOS 行改为 Rust + Tauri，下载说明保持 dmg。
- [x] `AGENTS.md`：项目结构、命令（`npm run build:release` / `npm run perf`）、测试说明。
- [x] `.github/release-notes/`：保留 v3 历史，已有 `tauri-v4.0.0.md`。
- [x] 旧工作流 `release-macos.yml` 已重命名为 `release-macos-electron.yml` 且仅手动触发。
- [x] `EasyTranslate-macOS-electron/` 不再被 CI 构建。

## 验证

```bash
cd EasyTranslate-macOS
npm ci
npm test && npm run test:rust
npm run fmt && npm run clippy
npm run build:web
APPLE_SIGNING_IDENTITY=<cert-sha1> npx tauri build --target universal-apple-darwin
```

- 产物校验：`./scripts/verify-release.sh`（签名 / 非 ad-hoc / 双架构 / Info.plist / dmg 内容与体积）。
- [ ] 安装 dmg，确认菜单栏图标、快捷键、划词、截图、Auth 迁移、开机自启（本次未人工复验）。
- [ ] 覆盖安装后确认「屏幕录制 / 辅助功能」授权保持（本次未人工复验）。
- 回滚：重装 v3.0.1 dmg；旧版目录仍在 `EasyTranslate-macOS-electron/`，数据文件未被修改。

## 发布

```bash
git tag tauri-v4.0.0-beta.1
git push origin tauri-v4.0.0-beta.1
```

由 `.github/workflows/release-macos.yml` 在 GitHub runner（自带完整 Xcode）构建 universal 签名 dmg 并发布 prerelease。
当前状态：**tag 未创建/推送**，因此不能标记发布完成。
