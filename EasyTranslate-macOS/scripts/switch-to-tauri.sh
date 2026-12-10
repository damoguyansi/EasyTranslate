#!/usr/bin/env bash
# Phase 7：把 Electron 版归档、Tauri 版切换为 EasyTranslate-macOS。
# 设计为可重复执行；执行前请确认 git 工作区干净或已提交。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

if [[ ! -d EasyTranslate-macOS-tauri ]]; then
  echo "已切换或找不到 EasyTranslate-macOS-tauri，退出。"
  exit 0
fi

if [[ -e EasyTranslate-macOS-electron ]]; then
  echo "EasyTranslate-macOS-electron 已存在，请先确认后再执行。" >&2
  exit 1
fi

echo "1/4 归档 Electron 版 → EasyTranslate-macOS-electron"
mv EasyTranslate-macOS EasyTranslate-macOS-electron

echo "2/4 Tauri 版成为 EasyTranslate-macOS"
mv EasyTranslate-macOS-tauri EasyTranslate-macOS

echo "3/4 更新发布工作流路径"
sed -i '' 's#EasyTranslate-macOS-tauri#EasyTranslate-macOS#g' .github/workflows/ci-tauri.yml .github/workflows/release-macos-tauri.yml 2>/dev/null || \
  sed -i 's#EasyTranslate-macOS-tauri#EasyTranslate-macOS#g' .github/workflows/ci-tauri.yml .github/workflows/release-macos-tauri.yml

echo "4/4 检查遗留引用"
if grep -R "EasyTranslate-macOS-tauri" --include='*.md' --include='*.yml' --include='*.json' --exclude-dir=node_modules --exclude-dir=target . >/dev/null 2>&1; then
  echo "仍有引用需要手动更新：" >&2
  grep -R "EasyTranslate-macOS-tauri" --include='*.md' --include='*.yml' --include='*.json' --exclude-dir=node_modules --exclude-dir=target . | head -20 >&2
else
  echo "切换完成，无遗留引用。"
fi
