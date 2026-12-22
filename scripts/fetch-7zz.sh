#!/usr/bin/env bash
# 把随包分发的 7zz 拉下来放到 src-tauri/binaries/7zz。
#
# 为什么不在仓库里放这个二进制：它是 7-Zip 官方的 macOS arm64 构建（LGPL + unRAR
# 限制），5.4 MB 的第三方二进制没必要进版本库，也不该让仓库的许可证看起来像是
# 在授权这份二进制本身。仓库里只留它对应的许可证文本（7zz-License.txt /
# LGPL-2.1.txt），二进制在本地按需下载。
#
# 用法：scripts/fetch-7zz.sh [--force]
#   npm run fetch-7zz 等价于不带参数跑本脚本。
#   已有可执行文件时直接返回（想换版本加 --force）。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TARGET="$ROOT/src-tauri/binaries/7zz"
URL="${PLICO_7ZZ_URL:-https://www.7-zip.org/a/7z2301-mac.tar.xz}"

FORCE=0
for ARG in "$@"; do
  case "$ARG" in
    --force) FORCE=1 ;;
    *) echo "未知参数：$ARG" >&2; exit 2 ;;
  esac
done

if [[ -x "$TARGET" && "$FORCE" == "0" ]]; then
  echo "✓ 7zz 已在 $TARGET （$(du -h "$TARGET" | cut -f1)），跳过下载"
  exit 0
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

echo "→ 下载 $(basename "$URL")"
curl -fsSL --max-time 180 "$URL" -o "$TMP/7z.tar.xz"
tar -xJf "$TMP/7z.tar.xz" -C "$TMP"

FOUND="$(find "$TMP" -type f -name 7zz -perm -111 | head -1)"
[[ -n "$FOUND" ]] || { echo "✗ 压缩包里没找到 7zz" >&2; exit 1; }

mkdir -p "$(dirname "$TARGET")"
cp "$FOUND" "$TARGET"
chmod +x "$TARGET"

"$TARGET" i >/dev/null 2>&1 || { echo "✗ 7zz 无法运行（架构不对？）" >&2; exit 1; }
echo "✓ 已就位 $TARGET （$(du -h "$TARGET" | cut -f1)）"
