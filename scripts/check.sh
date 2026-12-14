#!/usr/bin/env bash
# 一键回归：依赖准备 → Rust 测试 → 前端类型检查。
#
#   用法：npm run check
#
# 需要 7zz 与 rar 的那几组用例在没有二进制时会静默跳过，所以这里先把它们
# 准备好再跑，避免"全绿但其实什么都没测"。二进制缓存在 ~/.cache/plico-test，
# 已有的不会被重复下载；想用自己那份就设 PLICO_7ZZ / PLICO_RAR_CLI。
set -uo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cache=${PLICO_TEST_CACHE:-$HOME/.cache/plico-test}
mkdir -p "$cache"

seven_zip_url=https://www.7-zip.org/a/7z2301-mac.tar.xz
rar_url=https://www.rarlab.com/rar/rarmacos-arm-712.tar.gz

fail=0
say() { printf '\n\033[1m%s\033[0m\n' "$1"; }
bad() { printf '  \033[31m✗ %s\033[0m\n' "$1"; fail=1; }
ok() { printf '  \033[32m✓ %s\033[0m\n' "$1"; }

# ---------------------------------------------------------------- 依赖
say "依赖"

seven_zip=${PLICO_7ZZ:-$cache/7zz}
if [ ! -x "$seven_zip" ]; then
  tmp=$(mktemp -d)
  if curl -fsSL --max-time 120 "$seven_zip_url" -o "$tmp/7z.tar.xz" \
    && tar -xJf "$tmp/7z.tar.xz" -C "$tmp" \
    && found=$(find "$tmp" -type f -name 7zz -perm -111 | head -1) \
    && [ -n "$found" ]; then
    cp "$found" "$seven_zip" && chmod +x "$seven_zip"
  fi
  rm -rf "$tmp"
fi
if [ -x "$seven_zip" ] && "$seven_zip" i >/dev/null 2>&1; then
  ok "7zz $(basename "$seven_zip")"
else
  bad "7zz 不可用（$seven_zip）"
fi

rar=${PLICO_RAR_CLI:-$cache/rar}
if [ ! -x "$rar" ]; then
  tmp=$(mktemp -d)
  if curl -fsSL --max-time 120 "$rar_url" -o "$tmp/rar.tar.gz" \
    && tar -xzf "$tmp/rar.tar.gz" -C "$tmp" \
    && found=$(find "$tmp" -type f -name rar -perm -111 | head -1) \
    && [ -n "$found" ]; then
    cp "$found" "$rar" && chmod +x "$rar"
  fi
  rm -rf "$tmp"
fi
if [ -x "$rar" ]; then
  ok "rar $(basename "$rar")"
else
  bad "rar 不可用（$rar）"
fi

# p2 的 RAR 读取用例要一份现成的 .rar 样本，现场压一个出来。
sample=${PLICO_RAR:-$cache/a.rar}
if [ ! -f "$sample" ] && [ -x "$rar" ]; then
  tmp=$(mktemp -d)
  mkdir -p "$tmp/src"
  printf 'plico rar sample\n' > "$tmp/src/a.txt"
  (cd "$tmp" && "$rar" a -idq -r "$sample" src >/dev/null 2>&1)
  rm -rf "$tmp"
fi
if [ -f "$sample" ]; then
  ok "rar 样本 $(basename "$sample")"
else
  bad "rar 样本缺失（$sample）"
fi

if [ "$fail" -ne 0 ]; then
  printf '\n依赖没备齐，先不跑测试。手动指定：PLICO_7ZZ=… PLICO_RAR_CLI=… npm run check\n'
  exit 1
fi

# ---------------------------------------------------------------- Rust
say "Rust"
rust_log=$(mktemp)
( cd "$root" && PLICO_7ZZ="$seven_zip" PLICO_RAR_CLI="$rar" PLICO_RAR="$sample" \
  cargo test --workspace >"$rust_log" 2>&1 )
rust_rc=$?
tail -25 "$rust_log"
if [ "$rust_rc" -eq 0 ]; then
  ok "cargo test --workspace"
else
  grep -E "^(error|warning: unused)|FAILED|panicked at|^test .* FAILED" "$rust_log" | head -20
  bad "cargo test --workspace"
fi
rm -f "$rust_log"

# ---------------------------------------------------------------- 前端
say "前端"
( cd "$root" && npx vue-tsc --noEmit ) || fail=1
if [ "$fail" -eq 0 ]; then ok "vue-tsc --noEmit"; else bad "vue-tsc --noEmit"; fi

say "结论"
if [ "$fail" -eq 0 ]; then
  printf '  \033[32m全部通过\033[0m\n'
else
  printf '  \033[31m有失败项，见上面输出\033[0m\n'
fi
exit "$fail"
