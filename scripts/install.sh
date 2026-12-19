#!/bin/sh
# Installs Baboon.sh from its latest GitHub release with no Gatekeeper dialog.
#
# Run it from Terminal, on a Mac where the GitHub CLI is signed in (`brew install gh`, `gh auth login`):
#
#   gh api -H 'Accept: application/vnd.github.raw' repos/sumanthakkala/baboon.sh/contents/scripts/install.sh | sh
#
# Why this avoids the dialog: macOS only runs Gatekeeper on files that carry the quarantine flag,
# which browsers, Slack and AirDrop set on everything they save. The GitHub CLI sets none, so an
# app downloaded this way is not assessed at all, and "Apple could not verify…" never appears —
# the app is not notarized, so it would otherwise need "Open Anyway"
# in System Settings once per Mac.
#
#   VERSION=0.4.3   install that release instead of the latest
#   DEST=~/Apps     install somewhere other than /Applications
#   NO_LAUNCH=1     do not open the app afterwards
set -eu

REPO=sumanthakkala/baboon.sh
DEST="${DEST:-/Applications}"
APP_NAME="Baboon.sh.app"

command -v gh >/dev/null 2>&1 || { echo "This needs the GitHub CLI: brew install gh && gh auth login, then run it again." >&2; exit 1; }
gh auth status >/dev/null 2>&1 || { echo "Sign in to GitHub first: gh auth login, then run it again." >&2; exit 1; }
RUNNING=$(pgrep -x baboon-app || true)
if [ -n "$RUNNING" ]; then
  echo "Baboon.sh is already running (pid $RUNNING). Quit it and run this again, or update from Settings → Updates inside the app." >&2
  exit 1
fi

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
TAG="${VERSION:+v$VERSION}"
echo "▸ downloading ${TAG:-the latest release} of $REPO"
# shellcheck disable=SC2086  # an empty TAG must vanish, not become an empty argument
gh release download $TAG --repo "$REPO" --pattern '*.zip' --pattern '*.sha256' --dir "$WORK"
ZIP=$(ls "$WORK"/*.zip)
(cd "$WORK" && shasum -a 256 -c --ignore-missing --status ./*.sha256) || { echo "checksum mismatch: the download is corrupt or not what was published" >&2; exit 1; }

ditto -x -k "$ZIP" "$WORK/unpacked"
APP="$WORK/unpacked/$APP_NAME"
[ -d "$APP" ] || { echo "the release archive does not contain $APP_NAME" >&2; exit 1; }
# gh sets no quarantine flag; clear one anyway in case the archive was ever saved by a browser.
xattr -dr com.apple.quarantine "$APP" 2>/dev/null || true
VERSION_INSTALLED=$(/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" "$APP/Contents/Info.plist")

mkdir -p "$DEST"
rm -rf "$DEST/$APP_NAME"
ditto "$APP" "$DEST/$APP_NAME"      # ditto keeps the signature and extended attributes intact
echo "✓ installed Baboon.sh $VERSION_INSTALLED in $DEST"
if [ "${NO_LAUNCH:-0}" != "1" ]; then
  open "$DEST/$APP_NAME"
  echo "  opening it; the first launch of a new version can take 10–20 seconds"
fi
