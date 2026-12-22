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
# 打包 + 注入两个 appex + 统一签名 + 自检，全在这一步里；
# 不要退回裸 `tauri build`——那样出的包 PlugIns 是空的，扩展在发布产物里直接失踪。
./scripts/build-app.sh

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

echo "→ 同步 GitHub Release ${TAG}（第二下载源）"
# GitHub 的 API 不接受匿名写，令牌同样从钥匙串取；没有就跳过，不影响 Gitee 主通道：
#   security add-internet-password -s github.com -a BinMist -w <token> -U
GH_TOKEN="$(security find-internet-password -s github.com -w 2>/dev/null || true)"
if [[ -z "$GH_TOKEN" ]]; then
  echo "  跳过：钥匙串里没有 github.com 的令牌" >&2
else
  GH_API="https://api.github.com/repos/BinMist/plico"
  GH_RID="$(curl -s -H "Authorization: Bearer $GH_TOKEN" "$GH_API/releases/tags/$TAG" \
    | python3 -c 'import json,sys
try:
    print(json.load(sys.stdin).get("id","") or "")
except Exception:
    print("")')"

  if [[ -z "$GH_RID" ]]; then
    # body 里带安装说明：从 GitHub 过来的人多半是第一次见到这个 app
    BODY_FILE="$(mktemp)"
    python3 -c '
import json, sys
notes, tag, version, out = sys.argv[1:5]
text = notes + (
    "\n\n### 安装\n"
    "1. 下载 `.dmg`，拖进「应用程序」。\n"
    "2. 首次打开被拦时右键 → 打开（未做 Developer ID 公证，当前 ad-hoc 签名）。\n"
    "3. 仅 Apple Silicon（arm64）。\n\n"
    "应用内「检查更新」仍以 Gitee 为源，这里的产物是同一份构建。"
)
json.dump({"tag_name": tag, "target_commitish": "main", "name": "Plico " + version,
           "body": text, "draft": False, "prerelease": False},
          open(out, "w"), ensure_ascii=False)
' "$NOTES" "$TAG" "$VERSION" "$BODY_FILE"
    GH_RID="$(curl -s -X POST -H "Authorization: Bearer $GH_TOKEN" \
      -H "Accept: application/vnd.github+json" "$GH_API/releases" \
      -d @"$BODY_FILE" \
      | python3 -c 'import json,sys;print(json.load(sys.stdin).get("id") or "")')"
    rm -f "$BODY_FILE"
    if [[ -z "$GH_RID" ]]; then
      echo "  GitHub Release 创建失败（不影响 Gitee）" >&2
    else
      echo "  新建 GitHub Release $GH_RID"
    fi
  fi

  if [[ -n "$GH_RID" ]]; then
    for FILE in "$TARBALL" "target/release/bundle/dmg/Plico_${VERSION}_${ARCH}.dmg"; do
      ASSET="$(basename "$FILE")"
      echo "  上传 GitHub $ASSET"
      # 同名资产已存在时直接 POST 会 422，先查再决定是补传还是跳过
      EXISTS="$(curl -s -H "Authorization: Bearer $GH_TOKEN" \
        "$GH_API/releases/$GH_RID/assets" \
        | python3 -c "import json,sys
name='$ASSET'
print('yes' if any(a.get('name')==name for a in (json.load(sys.stdin) or [])) else '')")"
      if [[ "$EXISTS" == "yes" ]]; then
        echo "    已存在，跳过"
        continue
      fi
      curl -s -X POST -H "Authorization: Bearer $GH_TOKEN" \
        -H "Content-Type: application/octet-stream" --data-binary "@$FILE" \
        "https://uploads.github.com/repos/BinMist/plico/releases/$GH_RID/assets?name=$ASSET" \
        | python3 -c "import json,sys
d=json.load(sys.stdin)
print('    ', d.get('state') or d.get('message'))"
    done
  fi
fi


echo "→ 提交 latest.json 与 version.json"
git add latest.json version.json
git commit -m "release: $TAG" || true
git push origin main
# 两个远端保持同一提交；别人的 clone 没有 github 远端就跳过
if git remote get-url github >/dev/null 2>&1; then
  git push github main
fi

echo "完成：$TAG"
echo "  Gitee   https://gitee.com/$REPO/releases/tag/$TAG"
echo "  GitHub  https://github.com/BinMist/plico/releases/tag/$TAG"
echo "  更新端点 https://gitee.com/binsail/plico/raw/main/latest.json"