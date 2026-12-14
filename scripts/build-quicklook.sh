#!/usr/bin/env bash
# 把 QuickLook 预览扩展装进已构建的 Plico.app。
#
# 用法：scripts/build-quicklook.sh [app 路径]
#
# 和 Finder Sync 扩展不同，QuickLook 扩展必须是沙盒进程（pkd 会拒绝未沙盒的
# appex），所以这里单独带一份 entitlements 重签。实测 ad-hoc 签名就能被系统
# 加载——前提是 Plico.app 位于 /Applications（放在 /tmp 会被 pkd 以
# “plug-ins outside containing apps must be protected by SIP” 拒掉）。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="${1:-$ROOT/target/release/bundle/macos/Plico.app}"
SRC="$ROOT/src-tauri/quicklook"
VERSION="$(python3 -c 'import json;print(json.load(open("'"$ROOT"'/src-tauri/tauri.conf.json"))["version"])')"
BUNDLE_ID="app.plico.desktop.quicklook"
IDENTITY="${PLICO_SIGN_IDENTITY:--}"

if [[ ! -d "$APP" ]]; then
  echo "找不到 $APP，先跑 npm run tauri build -- --bundles app" >&2
  exit 1
fi

echo "→ 编译 plico-ql 静态库"
cargo build -q --release -p plico-ql
LIB="$ROOT/target/release/libplico_ql.a"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

APPEX="$APP/Contents/PlugIns/PlicoQuickLook.appex"
rm -rf "$APPEX"
mkdir -p "$APPEX/Contents/MacOS" "$APPEX/Contents/Resources"

echo "→ 编译 QuickLook 扩展 (identity: $IDENTITY)"
clang -O2 -fobjc-arc -fmodules \
  -framework Cocoa -framework Quartz \
  -Wl,-e,_NSExtensionMain -Wl,-undefined,dynamic_lookup \
  -o "$APPEX/Contents/MacOS/PlicoQuickLook" \
  "$SRC/Preview.m" "$LIB"

cat > "$APPEX/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
	<key>CFBundleDevelopmentRegion</key><string>zh_CN</string>
	<key>CFBundleIdentifier</key><string>${BUNDLE_ID}</string>
	<key>CFBundleName</key><string>PlicoQuickLook</string>
	<key>CFBundleDisplayName</key><string>Plico 预览</string>
	<key>CFBundleExecutable</key><string>PlicoQuickLook</string>
	<key>CFBundlePackageType</key><string>XPC!</string>
	<key>CFBundleShortVersionString</key><string>${VERSION}</string>
	<key>CFBundleVersion</key><string>1</string>
	<key>LSMinimumSystemVersion</key><string>12.0</string>
	<key>NSExtension</key><dict>
		<key>NSExtensionPointIdentifier</key><string>com.apple.quicklook.preview</string>
		<key>NSExtensionPrincipalClass</key><string>PlicoPreview</string>
		<key>NSExtensionAttributes</key><dict>
			<key>QLSupportedContentTypes</key><array>
				<string>public.zip-archive</string>
				<string>org.7-zip.7-zip-archive</string>
				<string>com.rarlab.rar-archive</string>
				<string>public.tar-archive</string>
				<string>org.gnu.gnu-zip-tar-archive</string>
				<string>org.bzip.bzip2-tar-archive</string>
				<string>org.tukaani.xz-tar-archive</string>
				<string>org.gnu.gnu-zip-archive</string>
				<string>public.bzip2-archive</string>
				<string>org.tukaani.xz-archive</string>
				<string>com.facebook.zstd-archive</string>
			</array>
			<key>QLSupportsSearchableItems</key><false/>
		</dict>
	</dict>
</dict></plist>
PLIST

cat > "$WORK/entitlements.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
	<key>com.apple.security.app-sandbox</key><true/>
	<key>com.apple.security.files.user-selected.read-only</key><true/>
</dict></plist>
PLIST

echo "→ 签名扩展（带沙盒 entitlements）"
codesign -f -s "$IDENTITY" --entitlements "$WORK/entitlements.plist" "$APPEX"

if [[ "${PLICO_SKIP_FINAL_SIGN:-0}" != "1" ]]; then
  echo "→ 重签宿主"
  codesign -f -s "$IDENTITY" "$APP"
  codesign --verify --strict "$APP" || true
fi

echo "→ 向 LaunchServices / PlugInKit 注册"
LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
"$LSREGISTER" -f "$APP" >/dev/null 2>&1 || true
pluginkit -a "$APPEX" 2>/dev/null || true
qlmanage -r >/dev/null 2>&1 || true

echo "完成：$APPEX"
