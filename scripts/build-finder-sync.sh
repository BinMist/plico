#!/usr/bin/env bash
# 把 Finder Sync 扩展装进已构建的 Plico.app。
#
# 用法：scripts/build-finder-sync.sh [app 路径]
# 默认 app 路径 target/release/bundle/macos/Plico.app，需要先 npm run tauri build -- --bundles app。
#
# 做完三件事：编 appex → 拷进 Contents/PlugIns → 整体重签 + 注册。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="${1:-$ROOT/target/release/bundle/macos/Plico.app}"
SRC="$ROOT/src-tauri/finder-sync"
BUNDLE_ID="app.plico.desktop.FinderSync"
IDENTITY="${PLICO_SIGN_IDENTITY:-}"

if [[ ! -d "$APP" ]]; then
  echo "找不到 $APP，先跑 npm run tauri build -- --bundles app" >&2
  exit 1
fi

# 没有指定身份时，优先用本机 Apple Development 证书，其次退 ad-hoc
if [[ -z "$IDENTITY" ]]; then
  IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null \
    | grep -o '"Apple Development: [^"]*"' | head -1 | tr -d '"')"
  IDENTITY="${IDENTITY:--}"
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

APPEX="$WORK/PlicoFinderSync.appex"
mkdir -p "$APPEX/Contents/MacOS"

echo "→ 编译 PlicoFinderSync (identity: $IDENTITY)"
swiftc -O \
  -target "$(uname -m)-apple-macos12.0" \
  -application-extension \
  -framework Cocoa -framework FinderSync \
  -o "$APPEX/Contents/MacOS/PlicoFinderSync" \
  "$SRC/FinderSync.swift" \
  "$SRC/main.swift"

cp "$SRC/Info.plist" "$APPEX/Contents/Info.plist"

# Finder Sync 必须沙箱化，不沙箱时 pluginkit 会静默忽略，什么都不报
ENTITLEMENTS="$WORK/appex.entitlements"
cat > "$ENTITLEMENTS" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>com.apple.security.app-sandbox</key><true/>
  <key>com.apple.security.files.user-selected.read-write</key><true/>
</dict>
</plist>
PLIST

echo "→ 签名 appex"
codesign --force --sign "$IDENTITY" --entitlements "$ENTITLEMENTS" --timestamp=none "$APPEX"

echo "→ 装进 $(basename "$APP")/Contents/PlugIns"
rm -rf "$APP/Contents/PlugIns/PlicoFinderSync.appex"
mkdir -p "$APP/Contents/PlugIns"
cp -R "$APPEX" "$APP/Contents/PlugIns/"

if [[ "${PLICO_SKIP_FINAL_SIGN:-0}" == "1" ]]; then
  echo "→ 跳过最终签名（由 build-extensions.sh 统一做）"
  exit 0
fi

echo "→ 签名随包的 7zz"
# 7zz 是随 app 分发的外部可执行文件，属于嵌套代码，必须在内层先签好，
# 否则外层 app 的签名校验过不去。
if [ -f "$APP/Contents/Resources/binaries/7zz" ]; then
  codesign --force --sign "$IDENTITY" --timestamp=none "$APP/Contents/Resources/binaries/7zz"
else
  echo "注意：没找到 Contents/Resources/binaries/7zz（bundle.resources 没生效？）" >&2
fi

echo "→ 重签 $APP"
# 不能用 --deep：它会把 app 自己的 entitlements 套到 appex 上，沙箱标记被冲掉，
# pluginkit 就会静默不注册。不加 --deep 时嵌套扩展会按各自的 entitlements 重签。
codesign --force --sign "$IDENTITY" --timestamp=none "$APP"

echo "→ 校验 appex 沙箱标记"
if ! codesign -d --entitlements - "$APP/Contents/PlugIns/PlicoFinderSync.appex" 2>&1 | grep -q app-sandbox; then
  echo "appex 的 app-sandbox 丢了，扩展不会被加载" >&2
  exit 1
fi

echo "→ 注册扩展"
pluginkit -a "$APP/Contents/PlugIns/PlicoFinderSync.appex" || true

echo "→ 当前状态"
pluginkit -m -i "$BUNDLE_ID" || echo "（还没被 Finder 加载，重启 Finder 后再看）"

cat <<'TIP'

扩展已经在磁盘上。第一次启用可以：
  pluginkit -e use -i app.plico.desktop.FinderSync
  killall Finder
然后在「系统设置 → 通用 → 登录项与扩展 → 访达扩展」里勾上 Plico。
TIP