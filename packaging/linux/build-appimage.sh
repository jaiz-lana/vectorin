#!/usr/bin/env bash
set -euo pipefail

VERSION="0.0.1"
ARCH="$(uname -m)"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
DIST="$ROOT/dist"
APPDIR="$DIST/Vectorin.AppDir"
mkdir -p "$DIST"

cd "$ROOT"
echo "==> Building Vectorin release binary..."
cargo build --release

echo "==> Preparing AppDir at $APPDIR..."
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" \
         "$APPDIR/usr/share/applications" \
         "$APPDIR/usr/share/icons/hicolor/scalable/apps"

install -m 755 "$ROOT/target/release/vectorin" "$APPDIR/usr/bin/vectorin"
install -m 644 "$ROOT/packaging/debian/vectorin.desktop" "$APPDIR/vectorin.desktop"
install -m 644 "$ROOT/packaging/debian/vectorin.desktop" "$APPDIR/usr/share/applications/vectorin.desktop"
install -m 644 "$ROOT/wwwroot/icon.svg" "$APPDIR/vectorin.svg"
install -m 644 "$ROOT/wwwroot/icon.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/vectorin.svg"

cat > "$APPDIR/AppRun" <<'EOF'
#!/usr/bin/env sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/vectorin" "$@"
EOF
chmod +x "$APPDIR/AppRun"

if command -v appimagetool >/dev/null 2>&1; then
  OUT="$DIST/Vectorin-${VERSION}-${ARCH}.AppImage"
  echo "==> Building AppImage with appimagetool..."
  appimagetool "$APPDIR" "$OUT"
  echo "==> Done: $OUT"
else
  echo "==> appimagetool not found."
  echo "    AppDir is ready at: $APPDIR"
  echo "    Install appimagetool and run: appimagetool \"$APPDIR\" \"$DIST/Vectorin-${VERSION}-${ARCH}.AppImage\""
fi
