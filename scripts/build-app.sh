#!/usr/bin/env bash
# 一条命令出「能直接装、扩展齐全」的 app：打包 → 注入两个 appex → 统一签名 → 自检。
#
# 用法：scripts/build-app.sh [--no-updater-keys]
#   npm run app  等价于不加参数跑本脚本。
#
# 为什么要有这个脚本：`npm run tauri build -- --bundles app` 本身不认 appex，
# 出的是空 PlugIns 的裸包。此前每次审查都是手动 tauri build 再手动补扩展，
# 漏一步就得到「访达里没有 Plico 菜单、快速预览不生效」的包，而且看不出来。
# 现在 tauri build 之后固定接装配与自检，自检不过直接非零退出。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

WITH_KEYS=1
for ARG in "$@"; do
  case "$ARG" in
    --no-updater-keys) WITH_KEYS=0 ;;
    *) echo "未知参数：$ARG" >&2; exit 2 ;;
  esac
done

VERSION="$(python3 -c 'import json;print(json.load(open("src-tauri/tauri.conf.json"))["version"])')"
APP="target/release/bundle/macos/Plico.app"

if [[ "$WITH_KEYS" == "1" ]]; then
  KEY="$HOME/.config/plico/updater.key"
  KEY_PW_FILE="$HOME/.config/plico/updater-key.password"
  if [[ -f "$KEY" && -f "$KEY_PW_FILE" ]]; then
    export TAURI_SIGNING_PRIVATE_KEY="$(cat "$KEY")"
    export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="$(cat "$KEY_PW_FILE")"
  else
    echo "注意：没有更新签名密钥，本次不产出 ${VERSION} 的更新包签名" >&2
  fi
fi

echo "== 1/3 打包 app（${VERSION}）"
# 仓库里不含 7zz 二进制（见 scripts/fetch-7zz.sh 里的说明），缺了就补上再打包，
# 否则 tauri 会静默地把 Resources/binaries/7zz 漏掉
./scripts/fetch-7zz.sh
npm run tauri build -- --bundles app

echo "== 2/3 注入 Finder Sync + QuickLook 扩展"
./scripts/build-extensions.sh "$APP"

echo "== 3/3 自检"
fail() { echo "  ✗ $1" >&2; exit 1; }
[[ -d "$APP" ]] || fail "没有 $APP"

for ITEM in PlicoFinderSync.appex PlicoQuickLook.appex; do
  P="$APP/Contents/PlugIns/$ITEM"
  [[ -d "$P" ]] || fail "缺少 ${ITEM}（装配没生效）"
  codesign --verify --strict "$P" >/dev/null 2>&1 || fail "$ITEM 签名校验不过"
  # 先收全再匹配：`codesign ... | grep -q` 会在 grep 提前退出时把 codesign 打成
  # SIGPIPE，配合 pipefail 整条流水线就是 141，看起来像「没有 app-sandbox」
  ENT="$(codesign -d --entitlements - "$P" 2>&1 || true)"
  case "$ENT" in *app-sandbox*) ;; *) fail "$ITEM 没有 app-sandbox" ;; esac
  echo "  ✓ $ITEM"
done

codesign --verify --strict "$APP" >/dev/null 2>&1 || fail "宿主签名校验不过"
[[ -f "$APP/Contents/Resources/binaries/7zz" ]] || fail "随包的 7zz 丢了"

# 同样不能 `awk ... exit`：提前关管道会把 codesign 打成 SIGPIPE
SIGINFO="$(codesign -dv --verbose=4 "$APP" 2>&1 || true)"
IDENTITY="$(printf '%s\n' "$SIGINFO" | awk -F= '/^Authority=/{if(!a){print $2;a=1}}')"
TEAM="$(printf '%s\n' "$SIGINFO" | awk -F= '/^TeamIdentifier=/{if(!t){print $2;t=1}}')"
echo "  ✓ 宿主签名：${IDENTITY:-adhoc}（Team ${TEAM:-none}）"

echo "完成：${APP}（${VERSION}，扩展齐全）"