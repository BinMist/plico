#!/usr/bin/env bash
# 生成测试用归档样本。小体积样本直接入库，大文件与畸形样本由本脚本现造，
# 避免仓库里塞二进制大文件（见 docs/dev-plan.md 第 8 节）。
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
fixtures="$root/tests/fixtures"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

mkdir -p "$fixtures" "$work/src/photos/2024" "$work/src/docs"

printf 'Plico 归档引擎测试样本\n' > "$work/src/readme.txt"
printf 'hello archive\n' > "$work/src/docs/notes.md"
# 中文与 emoji 文件名：macOS 上 zip 默认 UTF-8，正好覆盖编码路径
printf '中文内容\n' > "$work/src/docs/中文说明.txt"
printf 'emoji\n' > "$work/src/photos/2024/IMG_😀.jpg"

(cd "$work/src" && zip -q -r "$fixtures/sample.zip" .)
(cd "$work/src" && tar -cf "$fixtures/sample.tar" .)
(cd "$work/src" && tar -czf "$fixtures/sample.tar.gz" .)

# 路径穿越攻击样本：用 Python 的 zipfile 直接写 ../ 条目，
# 系统 zip 命令会拒绝这种路径，构造不出攻击面。
python3 - "$fixtures/traversal.zip" <<'PY'
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], "w") as zf:
    zf.writestr("../../escape.txt", "pwned\n")
    zf.writestr("/etc/passwd", "root:x:0:0\n")
PY

echo "fixtures 已生成："
ls -1 "$fixtures"