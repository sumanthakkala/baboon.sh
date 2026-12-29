#!/usr/bin/env bash
# Fetches the typefaces the Linux build carries into vendor/fonts: IBM Plex Sans (OFL 1.1), the
# interface's; DejaVu Sans Mono (Bitstream Vera licence), the terminals' and the editor's; and Noto
# Sans Symbols and Symbols 2 (OFL 1.1), for the marks agents print that DejaVu does not have. No
# distribution can be counted on to have them all. A Mac uses its own. Pinned, and checked by digest.
set -euo pipefail
cd "$(dirname "$0")/.."

DEST="vendor/fonts"
PLEX="1.1.0"
PLEX_SHA="fb365d910566e6d199cc2c15579a7dd9a267128e18431a394ed81f1970c69200"
DEJAVU="2.37"
DEJAVU_SHA="7576310b219e04159d35ff61dd4a4ec4cdba4f35c00e002a136f00e96a908b0a"
SYMBOLS="2.003"
SYMBOLS_SHA="0c113cdcf6c31d050b80dac39fba2d804a6985281012e76e9220c0a00da007f3"
SYMBOLS2="2.008"
SYMBOLS2_SHA="346c930bbe8eb946701a05c54e9c11a2094dee1d93c387bf1771c0a3e335688f"
stamp="plex-$PLEX dejavu-$DEJAVU symbols-$SYMBOLS symbols2-$SYMBOLS2"
if [[ -f "$DEST/VERSION" && "$(cat "$DEST/VERSION")" == "$stamp" ]]; then
  exit 0
fi

echo "▸ fetching IBM Plex Sans $PLEX, DejaVu Sans Mono $DEJAVU and Noto's symbols"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL "https://github.com/IBM/plex/releases/download/%40ibm%2Fplex-sans%40$PLEX/ibm-plex-sans.zip" -o "$tmp/plex.zip"
curl -fsSL "https://github.com/dejavu-fonts/dejavu-fonts/releases/download/version_${DEJAVU/./_}/dejavu-fonts-ttf-$DEJAVU.zip" -o "$tmp/dejavu.zip"
noto="https://github.com/notofonts/symbols/releases/download"
curl -fsSL "$noto/NotoSansSymbols-v$SYMBOLS/NotoSansSymbols-v$SYMBOLS.zip" -o "$tmp/symbols.zip"
curl -fsSL "$noto/NotoSansSymbols2-v$SYMBOLS2/NotoSansSymbols2-v$SYMBOLS2.zip" -o "$tmp/symbols2.zip"
digest() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
[[ "$(digest "$tmp/plex.zip")" == "$PLEX_SHA" && "$(digest "$tmp/dejavu.zip")" == "$DEJAVU_SHA" &&
  "$(digest "$tmp/symbols.zip")" == "$SYMBOLS_SHA" && "$(digest "$tmp/symbols2.zip")" == "$SYMBOLS2_SHA" ]] || {
  echo "a font archive is not the one that was pinned" >&2
  exit 1
}

rm -rf "$DEST"
mkdir -p "$DEST"
unzip -qj "$tmp/plex.zip" 'ibm-plex-sans/fonts/complete/ttf/IBMPlexSans-Regular.ttf' \
  'ibm-plex-sans/fonts/complete/ttf/IBMPlexSans-Italic.ttf' 'ibm-plex-sans/fonts/complete/ttf/IBMPlexSans-Medium.ttf' \
  'ibm-plex-sans/fonts/complete/ttf/IBMPlexSans-SemiBold.ttf' 'ibm-plex-sans/fonts/complete/ttf/IBMPlexSans-Bold.ttf' -d "$DEST"
unzip -qj "$tmp/dejavu.zip" '*/ttf/DejaVuSansMono*.ttf' -d "$DEST"
unzip -qj "$tmp/symbols.zip" 'NotoSansSymbols/hinted/ttf/NotoSansSymbols-Regular.ttf' -d "$DEST"
unzip -qj "$tmp/symbols2.zip" 'NotoSansSymbols2/hinted/ttf/NotoSansSymbols2-Regular.ttf' -d "$DEST"
unzip -qp "$tmp/symbols2.zip" OFL.txt > "$DEST/Noto-LICENSE.txt"
unzip -qp "$tmp/plex.zip" ibm-plex-sans/LICENSE.txt > "$DEST/IBM-Plex-LICENSE.txt"
unzip -qp "$tmp/dejavu.zip" '*/LICENSE' > "$DEST/DejaVu-LICENSE.txt"
echo "$stamp" > "$DEST/VERSION"
echo "  $DEST ($(du -sh "$DEST" | cut -f1))"
