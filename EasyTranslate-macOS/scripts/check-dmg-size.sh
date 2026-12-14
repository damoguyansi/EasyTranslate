#!/usr/bin/env bash
# 校验 universal dmg 体积预算（计划 §9）。默认 25 MB。
# 用法：
#   scripts/check-dmg-size.sh [dmg路径] [--budget-mb 25]
#   scripts/check-dmg-size.sh --self-test --budget-mb 25
set -euo pipefail

BUDGET_MB=25
SELF_TEST=0
TARGET=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --budget-mb)
      BUDGET_MB="${2:?--budget-mb 需要数值}"
      shift 2
      ;;
    --self-test)
      SELF_TEST=1
      shift
      ;;
    -h|--help)
      sed -n '2,9p' "$0"
      exit 0
      ;;
    *)
      TARGET="$1"
      shift
      ;;
  esac
done

if ! [[ "$BUDGET_MB" =~ ^[0-9]+$ ]] || [[ "$BUDGET_MB" -le 0 ]]; then
  echo "无效的体积预算：$BUDGET_MB MB" >&2
  exit 2
fi

BUDGET_BYTES=$((BUDGET_MB * 1024 * 1024))

if [[ "$SELF_TEST" -eq 1 ]]; then
  echo "dmg 体积门禁可用：预算 ${BUDGET_MB} MB（${BUDGET_BYTES} bytes）"
  exit 0
fi

if [[ -z "$TARGET" ]]; then
  # 优先 universal 产物；没有时再取任意 dmg（CI arm64 检查）。
  TARGET="$(find src-tauri/target/universal-apple-darwin -type f -name '*.dmg' 2>/dev/null | head -1 || true)"
fi
if [[ -z "$TARGET" ]]; then
  TARGET="$(find src-tauri/target -type f -name '*.dmg' 2>/dev/null | head -1 || true)"
fi
if [[ -z "$TARGET" || ! -f "$TARGET" ]]; then
  echo "找不到 dmg；请先构建 universal 产物或显式传入路径" >&2
  exit 1
fi

SIZE="$(stat -f%z "$TARGET")"
SIZE_MB="$(awk -v bytes="$SIZE" 'BEGIN { printf "%.1f", bytes / 1048576 }')"
if [[ "$SIZE" -gt "$BUDGET_BYTES" ]]; then
  echo "dmg 体积超预算：${TARGET} = ${SIZE_MB} MB（预算 ${BUDGET_MB} MB）" >&2
  exit 1
fi
echo "dmg 体积通过：${TARGET} = ${SIZE_MB} MB（预算 ${BUDGET_MB} MB）"
