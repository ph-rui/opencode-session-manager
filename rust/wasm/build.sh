#!/usr/bin/env bash
# 重新生成会话页交互的 wasm 与胶水脚本。
#
# 依赖：rustup target add wasm32-unknown-unknown；wasm-bindgen CLI（版本需与
# Cargo.lock 里的 wasm-bindgen 一致）。没有装 CLI 时，退回 wasm-pack 的缓存目录。
set -euo pipefail
cd "$(dirname "$0")"

WASM_BINDGEN="${WASM_BINDGEN:-wasm-bindgen}"
if ! command -v "$WASM_BINDGEN" >/dev/null 2>&1; then
  for candidate in "$HOME"/.cache/.wasm-pack/wasm-bindgen-*/wasm-bindgen; do
    if [ -x "$candidate" ]; then
      WASM_BINDGEN="$candidate"
      break
    fi
  done
fi
if ! command -v "$WASM_BINDGEN" >/dev/null 2>&1 && [ ! -x "$WASM_BINDGEN" ]; then
  echo "找不到 wasm-bindgen；执行 cargo install wasm-bindgen-cli --version 0.2.130" >&2
  exit 1
fi

cargo build --release --target wasm32-unknown-unknown
"$WASM_BINDGEN" \
  target/wasm32-unknown-unknown/release/ocs_wasm.wasm \
  --target no-modules \
  --out-dir pkg \
  --no-typescript

cp pkg/ocs_wasm.js ../static/ocs_wasm.js
cp pkg/ocs_wasm_bg.wasm ../static/ocs_wasm_bg.wasm
printf '\n// 由 wasm/build.sh 追加：加载同目录的 wasm 并执行 start()。\nwasm_bindgen("/ocs_wasm_bg.wasm");\n' >> ../static/ocs_wasm.js
echo "已生成 static/ocs_wasm.js 与 static/ocs_wasm_bg.wasm"
