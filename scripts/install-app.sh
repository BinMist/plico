#!/usr/bin/env bash
# 把刚构建好的 Plico.app 装进 /Applications 并注册扩展（审查用）。
#
# 用法：npm run install-app   （等价于 scripts/install-app.sh）
# 前置：已跑过 scripts/build-app.sh / npm run app。
#
# 为什么要脚本：装了之后扩展能不能被 pkd 认，取决于「先注册宿主、再注册 appex」。
# 顺序反了 pkd 会报 `plug-ins outside containing apps must be protected by SIP`，
# 看起来像签名或路径问题，实际只是宿主还没被 LaunchServices 认识。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="$ROOT/target/release/bundle/macos/Plico.app"
DST="/Applications/Plico.app"
LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister

[[ -d "$SRC" ]] || { echo "没有 $SRC，先跑 npm run app" >&2; exit 1; }
for ITEM in PlicoFinderSync.appex PlicoQuickLook.appex; do
  [[ -d "$SRC/Contents/PlugIns/$ITEM" ]] || { echo "$SRC 里没有 $ITEM，先跑 npm run app" >&2; exit 1; }
done

echo "→ 停掉正在运行的旧实例"
# 老版本的二进制叫 plico（小写），只匹配 Plico 会留下旧实例和新实例
# 同时存在，用户看到的可能还是旧构建。
pkill -9 -f "^$DST/Contents/MacOS/[Pp]lico" 2>/dev/null || true
sleep 1

echo "→ 覆盖安装"
rm -rf "$DST"
ditto "$SRC" "$DST"

echo "→ 注册宿主（必须在 appex 之前）"
"$LSREGISTER" -f "$DST" >/dev/null 2>&1 || true

echo "→ 注册扩展"
for ITEM in PlicoFinderSync.appex PlicoQuickLook.appex; do
  pluginkit -a "$DST/Contents/PlugIns/$ITEM" >/dev/null 2>&1 || true
done
qlmanage -r >/dev/null 2>&1 || true
sleep 2

echo "→ 注册结果"
for ID in app.plico.desktop.FinderSync app.plico.desktop.quicklook; do
  LINE="$(pluginkit -m -i "$ID" 2>/dev/null | head -1)"
  if [[ -n "$LINE" ]]; then
    echo "  ✓ $LINE"
  else
    echo "  ✗ $ID 没有注册上" >&2
    exit 1
  fi
done

echo "→ 后台启动（不抢焦点）"
(nohup "$DST/Contents/MacOS/Plico" >/tmp/plico-run.log 2>&1 &)
sleep 3
pgrep -f "^$DST/Contents/MacOS/Plico" >/dev/null || { echo "启动失败，看 /tmp/plico-run.log" >&2; exit 1; }
echo "完成：$DST 已在运行"