#!/usr/bin/env bash
# Fetches the two typefaces the Linux build carries into vendor/fonts: IBM Plex Sans (OFL 1.1), the
# interface's, and DejaVu Sans Mono (Bitstream Vera licence), the terminals' and the editor's. No
# distribution can be counted on to have both. A Mac uses its own. Pinned, and checked by digest.
set -euo pipefail
cd "$(dirname "$0")/.."

DEST="vendor/fonts"
PLEX="1.1.0"
PLEX_SHA="fb365d910566e6d199cc2c15579a7dd9a267128e18431a394ed81f1970c69200"
DEJAVU="2.37"
DEJAVU_SHA="7576310b219e04159d35ff61dd4a4ec4cdba4f35c00e002a136f00e96a908b0a"
stamp="plex-$PLEX dejavu-$DEJAVU"
if [[ -f "$DEST/VERSION" && "$(cat "$DEST/VERSION")" == "$stamp" ]]; then
  exit 0
fi

echo "▸ fetching IBM Plex Sans $PLEX and DejaVu Sans Mono $DEJAVU"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "https://github.com/IBM/plex/releases/download/%40ibm%2Fplex-sans%40$PLEX/ibm-plex-sans.zip" -o "$tmp/plex.zip"
curl -fsSL "https://github.com/dejavu-fonts/dejavu-fonts/releases/download/version_${DEJAVU/./_}/dejavu-fonts-ttf-$DEJAVU.zip" -o "$tmp/dejavu.zip"
digest() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
[[ "$(digest "$tmp/plex.zip")" == "$PLEX_SHA" && "$(digest "$tmp/dejavu.zip")" == "$DEJAVU_SHA" ]] || {
  echo "a font archive is not the one that was pinned" >&2
  exit 1
}

rm -rf "$DEST"
mkdir -p "$DEST"
unzip -qj "$tmp/plex.zip" 'ibm-plex-sans/fonts/complete/ttf/IBMPlexSans-Regular.ttf' \
  'ibm-plex-sans/fonts/complete/ttf/IBMPlexSans-Italic.ttf' 'ibm-plex-sans/fonts/complete/ttf/IBMPlexSans-Medium.ttf' \
  'ibm-plex-sans/fonts/complete/ttf/IBMPlexSans-SemiBold.ttf' 'ibm-plex-sans/fonts/complete/ttf/IBMPlexSans-Bold.ttf' -d "$DEST"
unzip -qj "$tmp/dejavu.zip" '*/ttf/DejaVuSansMono*.ttf' -d "$DEST"
unzip -qp "$tmp/plex.zip" ibm-plex-sans/LICENSE.txt > "$DEST/IBM-Plex-LICENSE.txt"
unzip -qp "$tmp/dejavu.zip" '*/LICENSE' > "$DEST/DejaVu-LICENSE.txt"
echo "$stamp" > "$DEST/VERSION"
echo "  $DEST ($(du -sh "$DEST" | cut -f1))"
