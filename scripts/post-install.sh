#!/bin/zsh
# After copying the app to /Applications: if its designated requirement changed
# since the last install, the Accessibility grant macOS stored is now stale
# (the toggle looks on but the app is not trusted). Reset it so the app can
# prompt for a fresh grant.
set -euo pipefail
APP="/Applications/Baboon.sh.app"
STATE_DIR="$HOME/Library/Application Support/Baboon.sh Rust"
MARK="$STATE_DIR/installed-requirement.txt"
mkdir -p "$STATE_DIR"
# An ad-hoc signature's requirement is printed as a comment: "# designated => cdhash …".
NEW=$(codesign -d -r- "$APP" 2>&1 | sed -n 's/^#* *\(designated .*\)/\1/p')
OLD=$(cat "$MARK" 2>/dev/null || true)
if [[ "$NEW" != "$OLD" ]]; then
  if [[ -n "$OLD" ]]; then
    echo "▸ code requirement changed since last install; resetting Accessibility grant"
    tccutil reset Accessibility sh.baboon.app.rust >/dev/null 2>&1 || true
    echo "  → open Baboon.sh and click Grant… in the banner, then switch it on in System Settings"
  fi
  printf '%s\n' "$NEW" > "$MARK"
fi
