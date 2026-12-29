#!/usr/bin/env bash
# Fetches the Material Icon Theme (the file and folder icons most VS Code and Cursor users see in
# the explorer; MIT) into vendor/file-icons, for the Workbench's file tree. Pinned; re-run after
# bumping VERSION. Kept: the SVGs and the mapping from file names, extensions and folder names to
# them. Without it the tree falls back to system symbols.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION="5.38.1"
DEST="vendor/file-icons"
if [[ -f "$DEST/VERSION" && "$(cat "$DEST/VERSION")" == "$VERSION" && -f "$DEST/material-icons.json" ]]; then
  exit 0
fi

echo "▸ fetching material-icon-theme $VERSION"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "https://registry.npmjs.org/material-icon-theme/-/material-icon-theme-$VERSION.tgz" -o "$tmp/icons.tgz"
tar -xzf "$tmp/icons.tgz" -C "$tmp" package/icons package/dist/material-icons.json package/LICENSE
rm -rf "$DEST"
mkdir -p "$DEST"
cp -R "$tmp/package/icons" "$DEST/icons"
cp "$tmp/package/dist/material-icons.json" "$DEST/material-icons.json"
cp "$tmp/package/LICENSE" "$DEST/LICENSE"

echo "$VERSION" > "$DEST/VERSION"
echo "  material-icon-theme $VERSION → $DEST ($(du -sh "$DEST" | cut -f1))"
