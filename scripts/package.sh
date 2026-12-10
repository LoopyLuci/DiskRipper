#!/bin/bash
# DiskRipper packaging (Linux/macOS): build the native egui app + CLI and
# produce a versioned distribution archive with checksums.
#
# Output: dist/DiskRipper-<version>-<os>-<arch>.tar.gz (+ .dmg on macOS when
# hdiutil is available). Windows uses scripts/package.ps1.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$ROOT"

VERSION="$(grep -E '^version[[:space:]]*=' Cargo.toml | head -1 | cut -d'"' -f2)"
OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
ARCH="$(uname -m)"
case "$OS" in
  *darwin*) OS=macos ;;
  *linux*) OS=linux ;;
esac

DIST="dist/DiskRipper-${VERSION}-${OS}-${ARCH}"
echo "=== DiskRipper v${VERSION} (${OS}/${ARCH}) ==="
rm -rf "$DIST"
mkdir -p "$DIST/scripts"

echo "Building release binaries..."
cargo build --release -p diskripper-app -p diskripper-core

GUI_BIN="target/release/diskripper-app"
CLI_BIN="target/release/diskripper"
[ -f "$GUI_BIN" ] || { echo "missing GUI binary: $GUI_BIN" >&2; exit 1; }
[ -f "$CLI_BIN" ] || { echo "missing CLI binary: $CLI_BIN" >&2; exit 1; }

cp "$GUI_BIN" "$DIST/DiskRipper"
cp "$CLI_BIN" "$DIST/diskripper"
chmod +x "$DIST/DiskRipper" "$DIST/diskripper"

# Windows raw-disc PowerShell helper (also searched as scripts/raw.ps1
# relative to the executable on Windows builds).
cp scripts/raw.ps1 "$DIST/raw.ps1"
cp scripts/raw.ps1 "$DIST/scripts/raw.ps1"

# MCP server (bundled so `diskripper mcp` works from the extracted archive)
mkdir -p "$DIST/mcp-server"
cp packages/mcp-server/cli.js packages/mcp-server/package.json "$DIST/mcp-server/"

cp LICENSE README.md "$DIST/"

ARCHIVE="dist/DiskRipper-${VERSION}-${OS}-${ARCH}.tar.gz"
tar -czf "$ARCHIVE" -C dist "$(basename "$DIST")"
echo "Created $ARCHIVE"

# Self-check: the archive must contain runnable CLI, GUI and MCP pieces.
TMPCHECK="$(mktemp -d)"
tar -xzf "$ARCHIVE" -C "$TMPCHECK"
PKG_ROOT="$TMPCHECK/$(basename "$DIST")"
"$PKG_ROOT/diskripper" --version >/dev/null
"$PKG_ROOT/diskripper" --mock-hardware hardware demo >/dev/null
test -x "$PKG_ROOT/DiskRipper"
test -f "$PKG_ROOT/mcp-server/cli.js"
python3 scripts/api_smoke.py "$PKG_ROOT/diskripper"
printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"pkg","version":"1"}}}' \
  | "$PKG_ROOT/diskripper" mcp | head -n 1 | grep -q '"name":"diskripper"'
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"pkg","version":"1"}}}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"hardware_demo","arguments":{}}}' \
  | "$PKG_ROOT/diskripper" mcp | grep -q '"passed":true'
rm -rf "$TMPCHECK"
echo "Archive self-check OK (CLI, GUI, MCP server, tool call)"

if [ "$OS" = "macos" ] && command -v hdiutil >/dev/null 2>&1; then
  DMG="dist/DiskRipper-${VERSION}-${OS}-${ARCH}.dmg"
  hdiutil create -volname DiskRipper -srcfolder "$DIST" -ov -format UDZO "$DMG" >/dev/null
  echo "Created $DMG"
fi

# Checksums for everything produced.
(
  cd dist
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum DiskRipper-"${VERSION}"-"${OS}"-"${ARCH}".tar.gz \
      DiskRipper-"${VERSION}"-"${OS}"-"${ARCH}".dmg 2>/dev/null || true
  else
    shasum -a 256 DiskRipper-"${VERSION}"-"${OS}"-"${ARCH}".tar.gz \
      DiskRipper-"${VERSION}"-"${OS}"-"${ARCH}".dmg 2>/dev/null || true
  fi
) > dist/checksums.txt || true

echo "=== Packaging complete: dist/ ==="
ls -la dist/
cat dist/checksums.txt 2>/dev/null || true
