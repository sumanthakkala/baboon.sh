#!/bin/sh
# Installs Baboon.sh from its latest GitHub release with no Gatekeeper dialog:
#
#   curl -fsSL https://raw.githubusercontent.com/sumanthakkala/baboon.sh/main/scripts/install.sh | sh
#
# Why this avoids the dialog: macOS checks an app for notarization when its files carry the
# quarantine flag, which browsers, Slack and AirDrop set on everything they save. curl sets none.
# This app is signed but not notarized, so downloaded with a browser it needs "Open Anyway" in
# System Settings once per Mac.
#
#   VERSION=0.9.0   install that release instead of the latest
#   DEST=~/Apps     install somewhere other than /Applications
#   NO_LAUNCH=1     do not open the app afterwards
set -eu

# Everything is in a function called on the last line, so a download cut short runs nothing.
main() {
  REPO=sumanthakkala/baboon.sh
  APP_NAME="Baboon.sh.app"
  DEST="${DEST:-/Applications}"
  # An account that is not an administrator cannot write to /Applications; its own folder works.
  if [ ! -w "$DEST" ] && [ "$DEST" = /Applications ]; then DEST="$HOME/Applications"; fi

  [ "$(uname -s)" = Darwin ] || fail "Baboon.sh runs on macOS only."
  [ "$(sw_vers -productVersion | cut -d. -f1)" -ge 14 ] || fail "Baboon.sh needs macOS 14 or later; this Mac has $(sw_vers -productVersion)."
  RUNNING=$(pgrep -x baboon-app || true)
  [ -z "$RUNNING" ] || fail "Baboon.sh is running. Quit it and run this again, or update from Settings → Updates inside the app."

  VERSION="${VERSION:-}"
  if [ -z "$VERSION" ]; then
    # The releases page redirects to the latest one: no API call, so no rate limit.
    LATEST=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest") || fail "Could not reach GitHub."
    case "$LATEST" in
      */releases/tag/v*) VERSION="${LATEST##*/v}" ;;
      *) fail "$REPO has no release yet." ;;
    esac
  fi

  WORK=$(mktemp -d)
  trap 'rm -rf "$WORK"' EXIT
  FROM="https://github.com/$REPO/releases/download/v$VERSION"
  echo "▸ downloading Baboon.sh $VERSION"
  for file in "Baboon.sh-$VERSION.zip" "Baboon.sh-$VERSION.sha256"; do
    curl -fsSL -o "$WORK/$file" "$FROM/$file" || fail "Could not download $FROM/$file"
  done
  (cd "$WORK" && grep '\.zip$' "Baboon.sh-$VERSION.sha256" | shasum -a 256 -c --status -) || fail "Checksum mismatch: the download is corrupt or not what was published."

  ditto -x -k "$WORK/Baboon.sh-$VERSION.zip" "$WORK/unpacked"
  APP="$WORK/unpacked/$APP_NAME"
  [ -d "$APP" ] || fail "The release archive does not contain $APP_NAME."
  codesign --verify --strict --deep "$APP" 2>/dev/null || fail "The app's signature is broken; nothing was installed."

  mkdir -p "$DEST"
  # Copied beside the old app first, so a copy that fails leaves the old one as it was.
  NEW="$DEST/.$APP_NAME.new"
  rm -rf "$NEW"
  ditto "$APP" "$NEW" || { rm -rf "$NEW"; fail "Could not write to $DEST."; }
  rm -rf "${DEST:?}/$APP_NAME"
  mv "$NEW" "$DEST/$APP_NAME"
  echo "✓ installed Baboon.sh $VERSION in $DEST"
  if [ "${NO_LAUNCH:-0}" != "1" ]; then
    open "$DEST/$APP_NAME"
    echo "  opening it"
  fi
}

fail() {
  echo "$*" >&2
  exit 1
}

main
