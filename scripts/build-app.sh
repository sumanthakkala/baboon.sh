#!/bin/zsh
# Builds Baboon.sh (the Rust app) as a proper .app bundle at build.noindex/Baboon.sh.app.
# It does not install it and does not touch a running copy.
#
#   scripts/build-app.sh [release|debug]
#
# Environment:
#   BABOON_SIGN_IDENTITY     codesign identity (default "Baboon.sh Signing", the local
#                            self-signed one; ad-hoc when it is not in the keychain)
#   BABOON_REQUIRE_IDENTITY=1
#                            fail instead of falling back to ad-hoc signing
set -euo pipefail
cd "$(dirname "$0")/.."

# rustup's cargo, wherever Homebrew put it.
if ! command -v cargo >/dev/null 2>&1; then
  export PATH="/opt/homebrew/opt/rustup/bin:$HOME/.cargo/bin:$PATH"
fi

CONFIG="${1:-release}"
APP_NAME="Baboon.sh"
# `.noindex`: Spotlight skips a folder so named, so a built copy never shows beside an installed app.
BUILD_DIR="build.noindex"
APP="$BUILD_DIR/$APP_NAME.app"
# The bundle's version is the workspace's: one place to change it.
VERSION=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -n 1)
if [[ -z "$VERSION" ]]; then
  echo "no version in Cargo.toml" >&2
  exit 1
fi

typeset -a PROFILE
if [[ "$CONFIG" == "release" ]]; then
  PROFILE=(--release)
  BIN_DIR="target/release"
else
  PROFILE=()
  BIN_DIR="target/debug"
fi
echo "▸ cargo build ${PROFILE[*]:-} (baboon-app, baboon)"
cargo build "${PROFILE[@]}" -p baboon-app -p baboon-cli 2>&1 | tail -n 5

echo "▸ assembling $APP"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN_DIR/baboon-app" "$APP/Contents/MacOS/baboon-app"
# `baboon`: the command line and MCP server, shipped inside the bundle so agents find it next to the app.
cp "$BIN_DIR/baboon" "$APP/Contents/MacOS/baboon"
cp resources/Info.plist "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $(git rev-list --count HEAD 2>/dev/null || echo 1)" "$APP/Contents/Info.plist"
cp resources/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
cp resources/MenuBarIcon*.png "$APP/Contents/Resources/"
echo -n "APPL????" > "$APP/Contents/PkgInfo"
echo "  version $VERSION, architectures: $(lipo -archs "$APP/Contents/MacOS/baboon-app")"

# Signing. macOS ties the Accessibility grant (Docked Apps) to the app's designated requirement:
# with a named identity it survives rebuilds; ad-hoc it is a hash of the binary, so every
# rebuild needs the grant again.
IDENTITY="${BABOON_SIGN_IDENTITY:-Baboon.sh Signing}"
if security find-identity -v -p codesigning 2>/dev/null | grep -q "$IDENTITY"; then
  codesign --force --sign "$IDENTITY" --identifier sh.baboon.app.rust.baboon "$APP/Contents/MacOS/baboon"
  codesign --force --sign "$IDENTITY" --identifier sh.baboon.app.rust "$APP"
  echo "▸ signed with \"$IDENTITY\""
elif [[ "${BABOON_REQUIRE_IDENTITY:-0}" == "1" ]]; then
  echo "signing identity \"$IDENTITY\" not found; refusing to make an ad-hoc build." >&2
  exit 1
else
  codesign --force --sign - --identifier sh.baboon.app.rust.baboon "$APP/Contents/MacOS/baboon"
  codesign --force --sign - --identifier sh.baboon.app.rust "$APP"
  echo "▸ signed ad-hoc"
fi
codesign --verify --strict --deep "$APP"

echo "✓ built $APP"
