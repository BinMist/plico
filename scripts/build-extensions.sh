#!/usr/bin/env bash
# 把两个扩展（Finder Sync + QuickLook）一起装进已构建的 Plico.app，然后统一重签。
#
# 用法：scripts/build-extensions.sh [app 路径]
# 默认 app 路径 target/release/bundle/macos/Plico.app，需要先 npm run tauri build -- --bundles app。
#
# 为什么要合成一步：两个扩展各自的脚本都会在结尾重签整个 app（还会签一次随包的
# 7zz）。先后跑两个脚本时，第二个会把第一个已经签好的 appex 一起封进新签名里，
# 顺序错了就出现「一个扩展在、另一个不在」或者「7zz 签名失效」。这里让两个脚本
# 只负责产 appex 并单独签名（PLICO_SKIP_FINAL_SIGN=1），最后由本脚本统一签嵌套
# 代码与宿主，再校验、注册。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="${1:-$ROOT/target/release/bundle/macos/Plico.app}"
VERSION="$(python3 -c 'import json;print(json.load(open("'"$ROOT"'/src-tauri/tauri.conf.json"))["version"])')"
IDENTITY="${PLICO_SIGN_IDENTITY:-}"

if [[ ! -d "$APP" ]]; then
  echo "找不到 $APP，先跑 npm run tauri build -- --bundles app" >&2
  exit 1
fi

# 和 build-finder-sync.sh 保持同一套身份选择：本机 Apple Development 优先，其次 ad-hoc
if [[ -z "$IDENTITY" ]]; then
  IDENTITY="$(security find-identity -v -p codesigning 2>/dev/null \
    | grep -o '"Apple Development: [^"]*"' | head -1 | tr -d '"')"
  IDENTITY="${IDENTITY:--}"
fi
export PLICO_SIGN_IDENTITY="$IDENTITY"

echo "== 扩展装配开始：${APP}（identity: ${IDENTITY}）"

PLICO_SKIP_FINAL_SIGN=1 "$ROOT/scripts/build-finder-sync.sh" "$APP"
PLICO_SKIP_FINAL_SIGN=1 "$ROOT/scripts/build-quicklook.sh" "$APP"

echo "→ 清单核对"
MISSING=0
for ITEM in PlicoFinderSync.appex PlicoQuickLook.appex; do
  if [[ -d "$APP/Contents/PlugIns/$ITEM" ]]; then
    echo "  ✓ $ITEM"
  else
    echo "  ✗ 缺少 $ITEM" >&2
    MISSING=1
  fi
done
[[ "$MISSING" == "0" ]] || { echo "扩展没装齐，停止" >&2; exit 1; }

echo "→ 签名随包的嵌套二进制"
for BIN in "$APP/Contents/Resources/binaries/7zz" "$APP/Contents/Resources/binaries/rar"; do
  if [[ -f "$BIN" ]]; then
    codesign --force --sign "$IDENTITY" --timestamp=none "$BIN"
    echo "  ✓ $(basename "$BIN")"
  fi
done

echo "→ 重签宿主"
codesign --force --sign "$IDENTITY" --timestamp=none "$APP"

echo "→ 校验签名与沙盒标记"
codesign --verify --strict "$APP"
for ITEM in PlicoFinderSync.appex PlicoQuickLook.appex; do
  if ENT="$(codesign -d --entitlements - "$APP/Contents/PlugIns/$ITEM" 2>&1 || true)" && [[ "$ENT" == *app-sandbox* ]]; then
    echo "  ✓ $ITEM 带 app-sandbox"
  else
    echo "  ✗ $ITEM 的 app-sandbox 丢了，扩展不会被加载" >&2
    exit 1
  fi
done

echo "→ 向 LaunchServices / PlugInKit 注册"
LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
"$LSREGISTER" -f "$APP" >/dev/null 2>&1 || true
for ITEM in PlicoFinderSync.appex PlicoQuickLook.appex; do
  pluginkit -a "$APP/Contents/PlugIns/$ITEM" 2>/dev/null || true
done
qlmanage -r >/dev/null 2>&1 || true

echo "→ 当前注册状态"
for ID in app.plico.desktop.FinderSync app.plico.desktop.quicklook; do
  pluginkit -m -i "$ID" 2>/dev/null | grep -v '^$' || echo "  （$ID 还没被加载，重启 Finder 后再看）"
done

echo "完成：${VERSION} 的两个扩展都在 ${APP} 里"