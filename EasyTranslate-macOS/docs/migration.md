# 从 v3（Electron）迁移到 v4（Tauri）

## 1. 数据

- 旧版实际目录：`~/Library/Application Support/easytranslate-macos/`
  - `easytranslate.json`：Electron 的 `electron-store` 数据，顶层 `authAccountsEncrypted` 保存旧保险箱密文，`translateHistory`、`theme` 保存历史与主题。
- 兼容候选目录：`~/Library/Application Support/EasyTranslate/` 与 `easytranslate/`，其中的 `easytranslate-v3.json`（设置/历史/草稿/vault）或 `easytranslate.json` 也会被识别，按顺序取第一个存在的旧文件。
- 新 Store：`EasyTranslate` 的 Tauri app_data_dir 下 `store.json`，schemaVersion=4。
- 首次启动只读旧文件，不修改；导入后旧文件保留，可用于回滚。
- 导入内容：设置（主题/快捷键/翻译/密码/截图目录等）、翻译历史（最多 50 条）、草稿、Auth 保险箱密文。
- Auth 保险箱：Electron v10 safeStorage 密文在 Rust 侧解密后，与新版 v3 保险箱按账号 id 合并，再用钥匙串 + AES-256-GCM 保存；旧账号顺序优先，同 id 以新版内容为准。首次打开 Auth 可能弹钥匙串授权。

## 2. 签名与 TCC

- v3.0.1 起使用固定自签名证书；v4 继续使用同一张证书，升级后「屏幕录制 / 辅助功能」授权保持有效。
- 本机签名：把 `signing/EasyTranslate-codesign.p12` 导入钥匙串，使用 `.github/workflows/release-macos.yml` 中相同的 SHA-1。
- CI 签名：从仓库 secrets 导入，不读取仓库内凭据：
  - `MACOS_CERT_P12`：p12 的 base64。
  - `MACOS_CERT_PASSWORD`：p12 密码。
- `signing/EasyTranslate-codesign.p12` 与 `signing/p12-password.txt` 已从 git 索引移除并加入 `.gitignore`；本地文件保留供签名。

## 3. 验证清单

自动化（本轮已执行）：

- [x] `npm test`
- [x] `npm run test:rust`
- [x] `npm run fmt`
- [x] `npm run clippy`
- [x] `npm run build:web`

人工（需要真实桌面会话，本轮未重新执行）：

- [ ] 菜单栏图标、全局快捷键（唤出/划词/截图）
- [ ] 划词翻译在 Safari/Chrome/微信等应用
- [ ] 截图：窗口悬停、7 种标注、放大镜取色、复制/保存/钉图、QR
- [ ] Auth 迁移后 TOTP 正常、旧数据文件未被修改
- [ ] 开机启动
- [ ] 覆盖安装后屏幕录制/辅助功能授权仍有效

## 4. 回滚

1. 退出 v4。
2. 安装 v3.0.1 dmg（旧源码已移除，安装包见 GitHub Releases）。
3. v3 读取原 `easytranslate-v3.json`；v4 的 `store.json` 不会被 v3 修改。
4. 如 v4 已写入新数据，回滚不会自动反向迁移；需要人工比对。

## 5. 范围变更说明

Auth 端到端加密同步（`src-tauri/src/sync.rs`）不属于原计划 §2.3（原定不做云同步）；计划内没有依据，按实现阶段追加的范围变更处理。它不会阻塞 v3→v4 数据迁移；若该功能并非你追加的需求，可按 README「计划范围变更」一节的回退步骤移除。

## 6. 已知迁移风险

- 旧版私有剪贴板格式无法完整还原（只影响划词翻译回退路径）。
- v3 的密码设置字段如与 v4 schema 不同，会走 `normalize_settings` 合并；未知字段保留但不保证被 UI 使用。
- 钥匙串条目迁移失败时，Auth 会提示重新输入/导入；不会删除旧密文。
