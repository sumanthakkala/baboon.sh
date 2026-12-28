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
#   BABOON_UNIVERSAL=1       build arm64 and x86_64 and join them, so Intel Macs can run it
#                            (needs both targets: rustup target add aarch64-apple-darwin x86_64-apple-darwin)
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

# What the bundle says it needs (LSMinimumSystemVersion) is what the binaries are built for.
export MACOSX_DEPLOYMENT_TARGET=$(/usr/libexec/PlistBuddy -c "Print :LSMinimumSystemVersion" resources/Info.plist)
# Panic messages carry source paths. Without this they would carry this Mac's home folder, and
# so its user's name, into every copy.
CARGO_FOLDER="${CARGO_HOME:-$HOME/.cargo}"
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/home --remap-path-prefix=$PWD=/baboon --remap-path-prefix=$CARGO_FOLDER=/cargo"
export CFLAGS="${CFLAGS:-} -ffile-prefix-map=$PWD=/baboon"

typeset -a PROFILE
if [[ "$CONFIG" == "release" ]]; then
  PROFILE=(--release)
  BIN_DIR="target/release"
else
  PROFILE=()
  BIN_DIR="target/debug"
fi
if [[ "${BABOON_UNIVERSAL:-0}" == "1" ]]; then
  for target in aarch64-apple-darwin x86_64-apple-darwin; do
    if ! rustup target list --installed 2>/dev/null | grep -qx "$target"; then
      echo "a universal build needs the $target target: rustup target add $target" >&2
      exit 1
    fi
    echo "▸ cargo build ${PROFILE[*]:-} --target $target (baboon-app, baboon, baboon-fan-helper)"
    cargo build "${PROFILE[@]}" --target "$target" -p baboon-app -p baboon-cli -p baboon-fan-helper 2>&1 | tail -n 5
  done
  JOINED="target/universal/${CONFIG}"
  mkdir -p "$JOINED"
  for bin in baboon-app baboon baboon-fan-helper; do
    lipo -create "target/aarch64-apple-darwin/${BIN_DIR#target/}/$bin" "target/x86_64-apple-darwin/${BIN_DIR#target/}/$bin" -output "$JOINED/$bin"
  done
  BIN_DIR="$JOINED"
  echo "▸ joined: $(lipo -archs "$BIN_DIR/baboon-app")"
else
  echo "▸ cargo build ${PROFILE[*]:-} (baboon-app, baboon, baboon-fan-helper)"
  cargo build "${PROFILE[@]}" -p baboon-app -p baboon-cli -p baboon-fan-helper 2>&1 | tail -n 5
fi

# The window draws text only when the platform was built with its text system (`font-kit`):
# without it, gpui falls back to one that renders nothing and says so in the binary. The tests
# cannot catch this, since the dev-dependencies turn the feature on for test builds alone.
if LC_ALL=C /usr/bin/grep -aq "compiled without the \`font-kit\` feature" "$BIN_DIR/baboon-app"; then
  echo "baboon-app was built without gpui's text system (font-kit): its window would show no text." >&2
  exit 1
fi

if [[ "$CONFIG" == "release" ]]; then
  for bin in baboon-app baboon baboon-fan-helper; do
    if LC_ALL=C /usr/bin/grep -aqF "$HOME/" "$BIN_DIR/$bin"; then
      echo "$bin contains paths under $HOME; it would carry this user's name into every copy." >&2
      exit 1
    fi
  done
fi

echo "▸ assembling $APP"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN_DIR/baboon-app" "$APP/Contents/MacOS/baboon-app"
# `baboon`: the command line and MCP server, shipped inside the bundle so agents find it next to the app.
cp "$BIN_DIR/baboon" "$APP/Contents/MacOS/baboon"
# The fan helper: the one privileged process, started by launchd from the plist beside it only
# after the user turns fan control on. It answers the app alone, signed as it is.
cp "$BIN_DIR/baboon-fan-helper" "$APP/Contents/MacOS/baboon-fan-helper"
mkdir -p "$APP/Contents/Library/LaunchDaemons"
cp resources/LaunchDaemons/*.plist "$APP/Contents/Library/LaunchDaemons/"
cp resources/Info.plist "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $(git rev-list --count HEAD 2>/dev/null || echo 1)" "$APP/Contents/Info.plist"
cp resources/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
cp resources/MenuBarIcon*.png "$APP/Contents/Resources/"
# The file tree's icons: the Material Icon Theme (vendored by scripts/fetch-file-icons.sh).
# Without it — a build with no network — the tree falls back to the app's own glyphs.
if ./scripts/fetch-file-icons.sh; then
  mkdir -p "$APP/Contents/Resources/file-icons"
  cp -R vendor/file-icons/icons "$APP/Contents/Resources/file-icons/icons"
  cp vendor/file-icons/material-icons.json "$APP/Contents/Resources/file-icons/material-icons.json"
  cp vendor/file-icons/LICENSE "$APP/Contents/Resources/file-icons/LICENSE"
elif [[ "${BABOON_REQUIRE_IDENTITY:-0}" == "1" ]]; then
  echo "the file icons could not be fetched; a release does not ship without them." >&2
  exit 1
else
  echo "  (file icons could not be fetched; building without them)"
fi
# The licences of what the binaries contain travel with them.
mkdir -p "$APP/Contents/Resources/Licenses"
cp LICENSE THIRD_PARTY_NOTICES.md "$APP/Contents/Resources/Licenses/"
python3 scripts/third-party-notices.py texts "$APP/Contents/Resources/Licenses/rust-crates.txt"
echo -n "APPL????" > "$APP/Contents/PkgInfo"
echo "  version $VERSION, architectures: $(lipo -archs "$APP/Contents/MacOS/baboon-app")"

# Signing. macOS ties the Accessibility grant (Docked Apps) to the app's designated requirement:
# with a named identity it survives rebuilds; ad-hoc it is a hash of the binary, so every
# rebuild needs the grant again.
#
# With a named identity the hardened runtime is on: no library can be slipped into the process
# the fan helper takes orders from. resources/entitlements.plist gives back what the terminals
# need. An ad-hoc build goes without, as its helper answers nobody.
source "$(dirname "$0")/signing-keychain.sh"
IDENTITY="${BABOON_SIGN_IDENTITY:-Baboon.sh Signing}"
signing_identity "$IDENTITY"
if [[ -n "$SIGN_HASH" ]]; then
  typeset -a SIGN
  SIGN=(codesign --force --options runtime --sign "$SIGN_HASH" "${SIGN_KEYCHAIN_ARGS[@]}")
  # Notarization wants a secure timestamp; Apple's server has no use for any other signature.
  if [[ "$IDENTITY" == "Developer ID Application"* ]]; then SIGN+=(--timestamp); else SIGN+=(--timestamp=none); fi
  "${SIGN[@]}" --identifier sh.baboon.app.rust.baboon "$APP/Contents/MacOS/baboon"
  "${SIGN[@]}" --identifier sh.baboon.app.rust.fans "$APP/Contents/MacOS/baboon-fan-helper"
  "${SIGN[@]}" --identifier sh.baboon.app.rust --entitlements resources/entitlements.plist "$APP"
  echo "▸ signed with \"$IDENTITY\" (hardened runtime)"
elif [[ "${BABOON_REQUIRE_IDENTITY:-0}" == "1" ]]; then
  echo "signing identity \"$IDENTITY\" not found; refusing to ship an ad-hoc build (it would reset every recipient's Accessibility grant)." >&2
  echo "run scripts/make-signing-cert.sh (or import the shared identity), or set BABOON_SIGN_IDENTITY." >&2
  exit 1
else
  codesign --force --sign - --identifier sh.baboon.app.rust.baboon "$APP/Contents/MacOS/baboon"
  # Ad-hoc, the helper has no certificate to recognise the app by, and answers nobody.
  codesign --force --sign - --identifier sh.baboon.app.rust.fans "$APP/Contents/MacOS/baboon-fan-helper"
  codesign --force --sign - --identifier sh.baboon.app.rust "$APP"
  echo "▸ signed ad-hoc (run scripts/make-signing-cert.sh once to keep Accessibility across rebuilds)"
fi
codesign --verify --strict --deep "$APP"

echo "✓ built $APP"
