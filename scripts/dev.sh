#!/bin/zsh
# A test copy of the app built from this checkout, run beside the installed one.
#
#   scripts/dev.sh start   build, then launch "Baboon.sh Dev" (make dev)
#   scripts/dev.sh stop    quit it (make dev-stop)
#   scripts/dev.sh fresh   stop it and empty its data folder, so the next start is a first launch
#
# The copy never meets the installed app: its own bundle identifier and name (so the Dock and
# ⌘-Tab tell them apart, and LaunchServices never opens one for the other), its own data folder
# and socket (BABOON_HOME, default ~/.baboon-dev), and no restored windows. It is taken out of
# LaunchServices again when it stops, so Spotlight and Launchpad only ever list the installed
# app. Its own `baboon` command reaches it with the same BABOON_HOME:
#
#   BABOON_HOME=~/.baboon-dev "build.noindex/Baboon.sh Dev.app/Contents/MacOS/baboon" pods
#
# Accessibility is granted per app: the copy asks for its own grant, and needs it again after
# every rebuild while the build is signed ad-hoc (make cert keeps one identity across builds).
set -euo pipefail
cd "$(dirname "$0")/.."

DEV_HOME="${BABOON_HOME:-$HOME/.baboon-dev}"
# Absolute, so the process is found by its path whatever folder `make` ran from.
DEV_APP="$PWD/build.noindex/Baboon.sh Dev.app"
DEV_ID="sh.baboon.app.rust.dev"
case "$DEV_HOME" in
  "$HOME"|"$HOME/"|"$HOME/Library/Application Support/"*|/|"")
    echo "BABOON_HOME=$DEV_HOME is not a place for a test copy; leave it unset for ~/.baboon-dev" >&2
    exit 2 ;;
esac
LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister

dev_pid() {
  # comm is the whole path, spaces and all: compare from the second field to the end.
  ps -axo pid=,comm= | awk -v exe="$DEV_APP/Contents/MacOS/baboon-app" 'substr($0, index($0, $2)) == exe { print $1 }' | head -1
}

stop() {
  local pid
  pid=$(dev_pid)
  if [[ -n "$pid" ]]; then
    # The app's own quit flushes its state and ends its terminals cleanly.
    BABOON_HOME="$DEV_HOME" "$DEV_APP/Contents/MacOS/baboon" call app.quit '{}' >/dev/null 2>&1 || kill "$pid" 2>/dev/null || true
    for _ in $(seq 1 50); do kill -0 "$pid" 2>/dev/null || break; sleep 0.2; done
    kill -0 "$pid" 2>/dev/null && { echo "the dev copy (pid $pid) did not quit in 10s; killing it" >&2; kill -9 "$pid" 2>/dev/null || true; }
    echo "stopped the dev copy (pid $pid)"
  fi
  [[ -d "$DEV_APP" ]] && "$LSREGISTER" -u "$DEV_APP" >/dev/null 2>&1 || true
}

case "${1:-start}" in
  start)
    stop
    ./scripts/build-app.sh "${BABOON_DEV_CONFIG:-release}"
    rm -rf "$DEV_APP"
    cp -R build.noindex/Baboon.sh.app "$DEV_APP"
    # The build copy itself is never launched, and is never listed beside the installed app.
    "$LSREGISTER" -u "$PWD/build.noindex/Baboon.sh.app" >/dev/null 2>&1 || true
    plist="$DEV_APP/Contents/Info.plist"
    /usr/libexec/PlistBuddy -c "Set :CFBundleIdentifier $DEV_ID" "$plist"
    /usr/libexec/PlistBuddy -c "Set :CFBundleName Baboon.sh Dev" "$plist"
    /usr/libexec/PlistBuddy -c "Set :CFBundleDisplayName Baboon.sh Dev" "$plist"
    codesign --force --sign - --identifier "$DEV_ID.baboon" "$DEV_APP/Contents/MacOS/baboon" 2>/dev/null
    codesign --force --sign - --identifier "$DEV_ID.fans" "$DEV_APP/Contents/MacOS/baboon-fan-helper" 2>/dev/null
    codesign --force --sign - --identifier "$DEV_ID" "$DEV_APP" 2>/dev/null
    mkdir -p "$DEV_HOME"
    log="$DEV_HOME/dev.log"
    # The binary itself, not `open`: LaunchServices would hand the launch to whichever copy it
    # knows first.
    BABOON_HOME="$DEV_HOME" nohup "$DEV_APP/Contents/MacOS/baboon-app" -ApplePersistenceIgnoreState YES >"$log" 2>&1 &
    disown
    sleep 1
    pid=$(dev_pid)
    if [[ -z "$pid" ]]; then
      echo "the dev copy did not start; its log:" >&2
      tail -n 20 "$log" >&2
      exit 1
    fi
    echo "✓ Baboon.sh Dev is running (pid $pid), data in $DEV_HOME, log in $log"
    echo "  stop it with: make dev-stop"
    ;;
  stop)
    stop
    ;;
  fresh)
    stop
    rm -rf "$DEV_HOME"
    echo "emptied $DEV_HOME"
    ;;
  *)
    echo "usage: scripts/dev.sh [start|stop|fresh]" >&2
    exit 2
    ;;
esac
