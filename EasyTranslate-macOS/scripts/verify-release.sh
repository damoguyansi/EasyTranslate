#!/usr/bin/env bash
# 校验 macOS 发布产物：签名、架构、Info.plist、dmg 内容与体积。
# 用法：scripts/verify-release.sh [dmg 或 app 路径]
set -euo pipefail

TARGET="${1:-}"
if [[ -z "$TARGET" ]]; then
  # 默认取 universal 构建产物
  TARGET="$(ls -t src-tauri/target/universal-apple-darwin/release/bundle/dmg/*.dmg 2>/dev/null | head -1 || true)"
fi
if [[ -z "$TARGET" || ! -e "$TARGET" ]]; then
  echo "找不到发布产物，请先执行 npx tauri build --target universal-apple-darwin" >&2
  exit 1
fi

MOUNT=""
cleanup() {
  if [[ -n "$MOUNT" && -d "$MOUNT" ]]; then
    hdiutil detach "$MOUNT" >/dev/null 2>&1 || true
  fi
}
trap cleanup EXIT

if [[ "$TARGET" == *.dmg ]]; then
  echo "挂载 $TARGET"
  MOUNT="$(mktemp -d /tmp/et-verify.XXXXXX)"
  hdiutil attach "$TARGET" -nobrowse -readonly -mountpoint "$MOUNT" >/dev/null
  APP="$MOUNT/EasyTranslate.app"
  if [[ ! -d "$APP" ]]; then
    echo "dmg 中缺少 EasyTranslate.app" >&2
    exit 1
  fi
  if [[ ! -L "$MOUNT/Applications" ]]; then
    echo "dmg 缺少指向 /Applications 的符号链接" >&2
    exit 1
  fi
else
  APP="$TARGET"
fi

echo "1/5 校验签名"
codesign --verify --deep --strict "$APP"

echo "2/5 校验非 ad-hoc 签名"
DETAIL="$(codesign -dvv "$APP" 2>&1 || true)"
if echo "$DETAIL" | grep -q "Signature=adhoc"; then
  echo "应用仍是 ad-hoc 签名，升级后会丢失 TCC 授权" >&2
  exit 1
fi
echo "$DETAIL" | grep -E "Identifier=|Authority=" | sed 's/^/  /'

echo "3/5 校验 universal 架构"
lipo -info "$APP/Contents/MacOS/EasyTranslate" | grep -q "x86_64 arm64" || {
  lipo -info "$APP/Contents/MacOS/EasyTranslate" >&2
  echo "不是 x86_64 + arm64 的 universal 二进制" >&2
  exit 1
}

echo "4/5 校验 Info.plist"
PLIST="$APP/Contents/Info.plist"
test "$(/usr/libexec/PlistBuddy -c 'Print :LSUIElement' "$PLIST")" = "true"
test "$(/usr/libexec/PlistBuddy -c 'Print :LSMinimumSystemVersion' "$PLIST")" = "14.0"

echo "5/5 体积与摘要"
du -sh "$APP"
if [[ "$TARGET" == *.dmg ]]; then
  ls -lh "$TARGET" | awk '{print "  dmg: " $5 " " $9}'
fi
shasum -a 256 "$TARGET" 2>/dev/null | awk '{print "  sha256: " $1}'

echo "发布产物校验通过 ✅"
