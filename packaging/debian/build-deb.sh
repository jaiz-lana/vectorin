#!/usr/bin/env bash
set -euo pipefail

VERSION="0.0.1"
ARCH="$(dpkg --print-architecture 2>/dev/null || echo amd64)"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
DIST="$ROOT/dist"
mkdir -p "$DIST"

cd "$ROOT"
echo "==> Building Vectorin release binary..."
cargo build --release

if command -v cargo-deb >/dev/null 2>&1; then
  echo "==> Packaging with cargo-deb..."
  cargo deb --no-build --output "$DIST/vectorin_${VERSION}_${ARCH}.deb"
else
  echo "==> cargo-deb not found; falling back to dpkg-deb..."
  PKG="$ROOT/dist/.deb-stage"
  rm -rf "$PKG"
  mkdir -p "$PKG/DEBIAN" \
           "$PKG/usr/bin" \
           "$PKG/usr/share/applications" \
           "$PKG/usr/share/icons/hicolor/scalable/apps" \
           "$PKG/usr/share/doc/vectorin"

  cat > "$PKG/DEBIAN/control" <<EOF
Package: vectorin
Version: ${VERSION}
Section: graphics
Priority: optional
Architecture: ${ARCH}
Depends: libc6, libgcc-s1, xdg-utils, xdg-desktop-portal
Recommends: chromium | google-chrome-stable | firefox-esr | firefox
Maintainer: Jaiz <jaiz-lana@users.noreply.github.com>
Description: Vectorin — fast, private raster-to-vector converter & editor
 Converts raster images into clean, editable Bezier vector shapes (SVG, PDF,
 EPS, AI, DXF, EMF) using a multi-core Rust tracing engine and runs in any
 modern browser with optional multi-provider AI Vector assistance.
EOF

  install -m 755 "$ROOT/target/release/vectorin" "$PKG/usr/bin/vectorin"
  install -m 644 "$ROOT/packaging/debian/vectorin.desktop" "$PKG/usr/share/applications/vectorin.desktop"
  install -m 644 "$ROOT/wwwroot/icon.svg" "$PKG/usr/share/icons/hicolor/scalable/apps/vectorin.svg"
  install -m 644 "$ROOT/README.md" "$PKG/usr/share/doc/vectorin/README.md"
  install -m 644 "$ROOT/THIRD_PARTY_NOTICES.md" "$PKG/usr/share/doc/vectorin/THIRD_PARTY_NOTICES.md"

  dpkg-deb --build --root-owner-group "$PKG" "$DIST/vectorin_${VERSION}_${ARCH}.deb"
  rm -rf "$PKG"
fi

echo "==> Done: $DIST/vectorin_${VERSION}_${ARCH}.deb"
