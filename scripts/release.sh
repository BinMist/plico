#!/usr/bin/env bash
# 发一个版本：打包 → 签名 → 生成 latest.json → 传 Gitee Release → 提交 latest.json。
#
# 用法：scripts/release.sh
# 前置：
#   - 三处版本号已经改好（package.json / Cargo.toml / tauri.conf.json）
#   - 更新签名密钥在 ~/.config/plico/updater.key（密码在同目录 updater-key.password）
#   - Gitee 令牌能从钥匙串读出来：security find-internet-password -s gitee.com -w
#
# 产物：
#   target/release/bundle/dmg/Plico_<版本>_aarch64.dmg
#   target/release/bundle/macos/Plico.app.tar.gz（+ .sig，供应用内更新）
#   latest.json（仓库根，raw 端点是更新检查的入口）
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

VERSION="$(python3 -c 'import json;print(json.load(open("src-tauri/tauri.conf.json"))["version"])')"
TAG="v$VERSION"
KEY="$HOME/.config/plico/updater.key"
KEY_PW_FILE="$HOME/.config/plico/updater-key.password"
REPO="binsail/plico"
ARCH="aarch64"
NAME="Plico_${VERSION}_${ARCH}.app.tar.gz"

if [[ ! -f "$KEY" || ! -f "$KEY_PW_FILE" ]]; then
  echo "缺少更新签名密钥：$KEY / $KEY_PW_FILE" >&2
  exit 1
fi

NOTES="${NOTES:-}"
if [[ -z "$NOTES" ]]; then
  NOTES="$(python3 -c 'import json;print(json.load(open("version.json"))["notes"])')"
fi

echo "→ 打包 $VERSION"
export TAURI_SIGNING_PRIVATE_KEY="$(cat "$KEY")"
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="$(cat "$KEY_PW_FILE")"
npm run tauri build -- --bundles app

echo "→ 注入两个扩展（Finder Sync + QuickLook）并重签"
./scripts/build-extensions.sh

echo "→ 用成品 app 打 dmg"
./scripts/package-dmg.sh

APP="target/release/bundle/macos/Plico.app"
TARBALL="target/release/bundle/macos/$NAME"
SIG="$TARBALL.sig"

# app 在注入扩展 + 重签之后体积变了，更新包必须在这之后重打，
# 否则用户装上去的 app 和 dmg 里的不是同一个东西
echo "→ 重新打更新包"
rm -f "$TARBALL" "$SIG"
# COPYFILE_DISABLE + --no-mac-metadata：不加这两个，bsdtar 会把扩展属性写成
# 归档里的 `._Plico.app` 旁支文件，Tauri 的迭代器解包时会直接失败
COPYFILE_DISABLE=1 tar --no-mac-metadata -C "$(dirname "$APP")" -czf "$TARBALL" "Plico.app"
npx tauri signer sign -f "$KEY" -p "$(cat "$KEY_PW_FILE")" "$TARBALL" >/dev/null

SIGNATURE="$(tr -d '\n' < "$SIG")"
PUB_DATE="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

echo "→ 生成 latest.json"
python3 - "$VERSION" "$NAME" "$SIGNATURE" "$PUB_DATE" "$NOTES" <<'PY'
import json, sys
version, name, signature, pub_date, notes = sys.argv[1:6]
data = {
    "version": version,
    "notes": notes,
    "pub_date": pub_date,
    "platforms": {
        "darwin-aarch64": {
            "signature": signature,
            "url": f"https://gitee.com/binsail/plico/releases/download/v{version}/{name}",
        }
    },
}
with open("latest.json", "w") as fh:
    json.dump(data, fh, ensure_ascii=False, indent=2)
    fh.write("\n")
PY

echo "→ 传 Gitee Release $TAG"
TOKEN="$(security find-internet-password -s gitee.com -w)"
API="https://gitee.com/api/v5/repos/$REPO"

RELEASE_ID="$(curl -s "$API/releases/tags/$TAG" | python3 -c 'import json,sys
try:
    print(json.load(sys.stdin).get("id",""))
except Exception:
    print("")')"

if [[ -z "$RELEASE_ID" ]]; then
  RELEASE_ID="$(curl -s -X POST "$API/releases" \
    --data-urlencode "access_token=$TOKEN" \
    --data-urlencode "tag_name=$TAG" \
    --data-urlencode "name=$TAG" \
    --data-urlencode "body=$NOTES" \
    --data-urlencode "target_commitish=main" \
    | python3 -c 'import json,sys;print(json.load(sys.stdin)["id"])')"
  echo "  新建 Release $RELEASE_ID"
fi

for FILE in "$TARBALL" "target/release/bundle/dmg/Plico_${VERSION}_${ARCH}.dmg"; do
  echo "  上传 $(basename "$FILE")"
  # access_token 必须也走 -F：和 multipart 混用 --data-urlencode 会被 Gitee 当表单字段丢掉
  curl -s -X POST "$API/releases/$RELEASE_ID/attach_files" \
    -F "access_token=$TOKEN" \
    -F "file=@$FILE" >/dev/null
done

echo "→ 提交 latest.json 与 version.json"
git add latest.json version.json
git commit -m "release: $TAG" || true
git push origin main

echo "完成：$TAG"
echo "  更新端点 https://gitee.com/binsail/plico/raw/main/latest.json"