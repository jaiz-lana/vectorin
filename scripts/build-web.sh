#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/dist-web"
WASM_MANIFEST="$ROOT/wasm/Cargo.toml"
WASM_OUT="$ROOT/wasm/target/wasm32-unknown-unknown/release/vectorin_wasm.wasm"
VERSION="$(grep -m1 '^version = ' "$ROOT/Cargo.toml" | sed -E 's/version = "([^"]+)"/\1/')"

echo "==> Building Vectorin WASM engine v${VERSION}..."
cargo build --manifest-path "$WASM_MANIFEST" --target wasm32-unknown-unknown --release

echo "==> Preparing dist-web..."
rm -rf "$OUT"
mkdir -p "$OUT/pkg"

echo "==> Generating JS/WASM bindings with wasm-bindgen..."
wasm-bindgen --target web --no-typescript --out-dir "$OUT/pkg" "$WASM_OUT"

echo "==> Copying frontend assets..."
cp -r "$ROOT/wwwroot/"* "$OUT/"

echo "==> Configuring index.html for Web edition..."
python3 - <<PY
import pathlib
p = pathlib.Path("$OUT/index.html")
html = p.read_text(encoding="utf-8")
html = html.replace('<meta name="token" content="__TOKEN__">', '<meta name="token" content="">\n<meta name="vectorin-mode" content="web">')
html = html.replace('__VERSION__', "$VERSION")
p.write_text(html, encoding="utf-8")
PY

touch "$OUT/.nojekyll"
echo "==> Done: $OUT (WASM size: $(du -h "$OUT/pkg/vectorin_wasm_bg.wasm" | cut -f1))"
