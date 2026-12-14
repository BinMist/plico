#!/usr/bin/env bash
# 用已经注入访达扩展、重签好的 Plico.app 重新打 dmg。
#
# 为什么不用 `tauri build --bundles dmg`：Tauri 打 dmg 时用的是它自己刚产出的 app，
# 而访达扩展是之后才由 build-finder-sync.sh 注入的 —— 那样打出来的 dmg 里没有扩展。
# 这里直接复用 Tauri 生成的 bundle_dmg.sh，源换成成品的 app。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$ROOT/target/release/bundle/macos/Plico.app"
VERSION="$(python3 -c 'import json;print(json.load(open("'"$ROOT"'/src-tauri/tauri.conf.json"))["version"])')"
ARCH="${ARCH:-aarch64}"
SCRIPT="$ROOT/target/release/bundle/dmg/bundle_dmg.sh"
OUT="$ROOT/target/release/bundle/dmg/Plico_${VERSION}_${ARCH}.dmg"

if [[ ! -d "$APP" ]]; then
  echo "找不到 $APP，先跑 build-finder-sync.sh" >&2
  exit 1
fi
for ITEM in PlicoFinderSync.appex PlicoQuickLook.appex; do
  if [[ ! -d "$APP/Contents/PlugIns/$ITEM" ]]; then
    echo "$APP 里缺少 $ITEM；先跑 scripts/build-extensions.sh" >&2
    exit 1
  fi
done
if [[ ! -x "$SCRIPT" ]]; then
  echo "找不到 $SCRIPT；先跑一次 npm run tauri build -- --bundles dmg 生成它" >&2
  exit 1
fi

rm -f "$OUT"
# 布局沿用 Tauri 的默认值：图标在左上，Applications 快捷方式在右侧
"$SCRIPT" \
  --volname "Plico" \
  --icon "Plico.app" 180 170 \
  --app-drop-link 480 170 \
  --window-size 660 400 \
  --hide-extension "Plico.app" \
  --icon-size 128 \
  "$OUT" \
  "$APP"

echo "dmg: $OUT"