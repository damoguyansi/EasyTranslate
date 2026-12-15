# Phase 7：切换记录（代码切换已完成，发布门禁未完成）

> 2026-12：已执行目录切换。`EasyTranslate-macOS` 为 Tauri 版主工程；旧 Electron 源码与旧发布 workflow 已删除。
> 原清单保留如下，并如实标注本次验收能确认的项。

目标：让 Tauri 版成为主 macOS 工程，旧版源码不再保留，发布链路切到 `tauri-v*`。

## 前置条件

- [x] 切换提交保留在 git 历史中；旧版目录已删除。
- [x] 本地 `cargo test --workspace`、`npm test`、`cargo fmt --check`、`cargo clippy -D warnings`、`npm run build:web` 全绿（本轮验收执行）。
- [x] `EasyTranslate_4.0.0_universal.dmg` 已产出（19.1 MB），`scripts/verify-release.sh` 可校验签名/架构/Info.plist。
- [ ] 已在真实机器上验证：翻译/划词/截图/钉图/Auth 迁移/开机启动。**本次验收未重新做人工交互回归**，只执行自动化门禁与构建。
- [ ] 仓库有推送与 Release 权限（beta 发布需要）。**`tauri-v*` 标签尚未创建/推送**；详见 `docs/release.md`。

## 执行

历史迁移脚本已随 Electron 归档一起删除，目录切换已完成。当时脚本的行为：

1. 旧版目录已删除，不再归档
2. `EasyTranslate-macOS-tauri` → `EasyTranslate-macOS`
3. 更新 `.github/workflows/ci.yml`、`.github/workflows/release-macos.yml` 中的路径
4. 检查是否还有 `EasyTranslate-macOS-tauri` 引用

## 切换后手动更新

- [x] 根 `README.md`：macOS 行改为 Rust + Tauri，下载说明保持 dmg。
- [x] `AGENTS.md`：项目结构、命令（`npm run build:release` / `npm run perf`）、测试说明。
- [x] `.github/release-notes/`：保留 v3 历史，已有 `tauri-v4.0.0.md`。
- [x] 旧 Electron 发布 workflow 已删除。
- [x] 仓库中已无 Electron 源码与构建入口。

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
- 回滚：重装 v3.0.1 dmg（源码已移除，安装包见 Releases）；数据文件未被修改。

## 发布

```bash
git tag tauri-v4.0.0-beta.1
git push origin tauri-v4.0.0-beta.1
```

由 `.github/workflows/release-macos.yml` 在 GitHub runner（自带完整 Xcode）构建 universal 签名 dmg 并发布 prerelease。
当前状态：**tag 未创建/推送**，因此不能标记发布完成。
