# Repository Guidelines

## Project Structure & Module Organization

EasyTranslate has three deliverables:

- `EasyTranslate-chrome/`: Chrome/Edge Manifest V3 extension built with Vite and `@crxjs/vite-plugin`.
- `EasyTranslate-macOS/`: **primary** macOS menu-bar app on Rust + Tauri 2 (v4.x), built with Vite + `tauri build`.
- `EasyTranslate-macOS-electron/`: archived Electron menu-bar app (v3.0.1). **Frozen**; only security fixes.
- `assets/logo/`: shared brand source assets used by all targets.

In the app folders, source files live under `src/`. Browser-extension helpers are in `EasyTranslate-chrome/src/lib/`; the Tauri backend is in `EasyTranslate-macOS/src-tauri/src/` with reusable pure-Rust logic in `src-tauri/crates/et-core/` and macOS FFI in `src-tauri/crates/et-macos/`; Electron main-process code lives in `EasyTranslate-macOS-electron/electron/`; packaging resources live under each project's `resources/` (Tauri also uses `src-tauri/resources/` and `src-tauri/icons/`); tests live in `scripts/` (`node:test` for contract/structure checks, `cargo test` for Rust). Treat `dist/`, `node_modules/`, `src-tauri/target/`, local `docs/`, and release archives such as `EasyTranslate-chrome-v*.zip` as generated artifacts unless a release task requires them.

## Build, Test, and Development Commands

Run commands from the relevant subproject directory:

```bash
cd EasyTranslate-chrome && npm install
npm run dev       # start Vite for extension development
npm run build     # build extension output into dist/
npm run preview   # preview built UI

cd EasyTranslate-macOS && npm install
npm run dev          # vite + tauri dev (Rust backend rebuilt on demand)
npm run build:web    # build renderer assets only
npm test             # Node contract/structure tests
npm run test:rust    # cargo test --workspace
npm run build:release # release binary
npm run perf         # cold start / popup latency / RSS sampling
APPLE_SIGNING_IDENTITY=<cert-sha1> npx tauri build --target universal-apple-darwin

cd EasyTranslate-macOS-electron && npm install   # archived Electron app, v3.0.1
npm run dev / npm run dist / npm test
```

## Coding Style & Naming Conventions

Use modern JavaScript ES modules. Follow the existing style: 2-space indentation, semicolons, single quotes, `const`/`let`, and small focused functions. File and directory names are lowercase kebab-case where practical, for example `json-page/` and `storage-ipc.js`. Keep UI files grouped by feature with matching `.html`, `.css`, and `.js` names.

## Testing Guidelines

The macOS package (Tauri) uses `cargo test --workspace` for Rust logic (et-core, et-macos, app command helpers) and Node’s `node:test` with `node:assert/strict` for contract/structure checks (`scripts/test-*.mjs`). Run `npm test` and `npm run test:rust` before changing commands, events, capabilities, windows, packaging, or the JSON engine. `npm run fmt` / `npm run clippy` must stay clean. The archived Electron package keeps its own `npm test`. The Chrome package has no dedicated test command; verify with `npm run build` and manual extension loading via `chrome://extensions`.

## Commit & Pull Request Guidelines

Recent commits use concise Chinese, imperative summaries, often release messages like `发布 v2.0.1：...` or fixes like `修复 ... 的问题`. Keep commits scoped to one concern and mention the target when useful, for example `修复 macOS 截图窗口超时问题`.

Pull requests should include a short description, affected target (`chrome`, `macOS`, or shared assets), test/build commands run, and screenshots for visible UI changes. Link related issues or release tasks when applicable.

## Security & Configuration Tips

Do not commit signing credentials, notarization secrets, or local permission/debug files. For macOS packaging changes, keep entitlements in `EasyTranslate-macOS/resources/` explicit and minimal. For extension changes, avoid broadening Manifest V3 permissions unless the feature requires it.
