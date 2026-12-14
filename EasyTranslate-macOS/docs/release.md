# 发布流程（macOS / Tauri）

## 1. 工作流

| 文件 | 触发 | 作用 |
| --- | --- | --- |
| `.github/workflows/ci.yml` | push/PR 到 main、手动 | fmt、clippy、Rust 测试、前端构建、契约测试、cargo deny、dmg 体积门禁脚本自检、arm64 构建 |
| `.github/workflows/release-macos.yml` | 推送 `tauri-v*` tag、手动 | 测试、导入签名证书、universal dmg、产物校验、体积检查、上传/Release |
| `.github/workflows/release-macos-electron.yml` | 仅手动 | 归档 Electron v3 构建（冻结） |

## 2. 签名 secrets

CI 从仓库 secrets 导入固定自签名证书：

- `MACOS_CERT_P12`：`signing/EasyTranslate-codesign.p12` 的 base64。
- `MACOS_CERT_PASSWORD`：p12 密码。

仓库**不提交** p12 和密码文件；本地文件只用于本机签名。期望证书 SHA-1：`796A034A1780D2719D7D711DEF36F7964A8C7368`。

## 3. 门禁

发布前必须全部通过：

```bash
cd EasyTranslate-macOS
npm ci
npm test
npm run test:rust
npm run fmt
npm run clippy
npm run build:web
cargo deny --manifest-path src-tauri/Cargo.toml check   # CI 通过 taiki-e/install-action 安装
```

CI 还会执行：

- `scripts/check-dmg-size.sh --budget-mb 25 --self-test`（ci.yml）
- universal dmg 产出后 `scripts/check-dmg-size.sh <dmg> --budget-mb 25`（release-macos.yml）
- `scripts/verify-release.sh`：签名、非 ad-hoc、`x86_64 arm64`、Info.plist、dmg 内容。

## 4. 构建

```bash
APPLE_SIGNING_IDENTITY=796A034A1780D2719D7D711DEF36F7964A8C7368 \
  npx tauri build --target universal-apple-darwin
./scripts/verify-release.sh
```

## 5. Tag 与发布

```bash
git tag tauri-v4.0.0-beta.1
git push origin tauri-v4.0.0-beta.1
```

推送后 `release-macos.yml` 会构建并发布 prerelease。

**当前状态**：`tauri-v4.0.0-beta.1` 尚未创建/推送。原因：本次任务同时要求“不要提交、不要推送”，与“创建并推送 tag”冲突；且未提交时打 tag 会指向旧代码。需在确认提交后执行上述命令。

## 6. 延期项（不阻塞 beta，但不能写成完成）

- 原生 NSImageView 钉图的右键菜单/复制/保存补齐。
- ScreenCaptureKit 默认化（当前 CG 更快）。
- 滚动截图默认入口（实验门控）。
- 真实机器人工回归（截图/划词/Auth 迁移/开机启动）需要在发布前补做。
