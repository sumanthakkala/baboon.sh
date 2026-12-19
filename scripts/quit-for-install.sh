#!/bin/bash
# Run by `make install` before the bundle in /Applications is replaced.
#
# Never replace the bundle under a running copy of the app: that can freeze it and take the
# terminals it hosts — and the agent sessions inside them — down with it. So a running copy is asked to quit first, and while it hosts terminals the
# install refuses, unless FORCE=1 says the loss is accepted.
#
# It also refuses to put this app over a different one of the same name (another bundle
# identifier), unless REPLACE_OTHER=1.
set -u

# BABOON_INSTALL_APP names another place, for trying the guard on a stand-in.
APP="${BABOON_INSTALL_APP:-/Applications/Baboon.sh.app}"
BUNDLE_ID="sh.baboon.app.rust"

if [ -d "$APP" ]; then
  there=$(/usr/libexec/PlistBuddy -c "Print :CFBundleIdentifier" "$APP/Contents/Info.plist" 2>/dev/null || true)
  if [ "$there" != "$BUNDLE_ID" ] && [ "${REPLACE_OTHER:-0}" != "1" ]; then
    echo "$APP is another app (${there:-unknown identifier}), not this one ($BUNDLE_ID)." >&2
    echo "Installing would replace it. If that is what you want: REPLACE_OTHER=1 make install" >&2
    exit 1
  fi
fi

# The installed copy only: a build under test (build.noindex/, another
# data folder) is not in the way.
app_pid=$(ps -axo pid=,comm= | grep -E '^ *[0-9]+ /Applications/Baboon\.sh\.app/Contents/MacOS/baboon-app$' | awk '{print $1}' | head -1)
[ -z "${app_pid:-}" ] && exit 0

# Hosted terminals are the app's child shells; an agent inside one is a grandchild. Claude
# Code's binary is named by its version (2.1.263), so a bare number counts as an agent.
hosted=$(ps -axo pid=,ppid= | awk -v p="$app_pid" '$2 == p { print $1 }')
agents=0
for shell in $hosted; do
  while read -r _pid _ppid path; do
    case "$(basename "$path")" in
      claude|codex|droid|crush) agents=$((agents + 1)) ;;
      *[0-9].[0-9]*) agents=$((agents + 1)) ;;
    esac
  done < <(ps -axo pid=,ppid=,comm= | awk -v s="$shell" '$2 == s')
done

if [ "${FORCE:-0}" != "1" ]; then
  if [ "$agents" -gt 0 ]; then
    echo "Baboon.sh (pid $app_pid) is hosting $agents live agent session(s) in its terminals; installing would end them." >&2
    echo "Pop them out to a terminal app or finish them first, or accept the loss with: FORCE=1 make install" >&2
    exit 1
  fi
  if [ -n "$hosted" ]; then
    echo "Baboon.sh (pid $app_pid) has terminals open; installing would end them. Close them first, or: FORCE=1 make install" >&2
    exit 1
  fi
fi

echo "Quitting Baboon.sh (pid $app_pid) before replacing its bundle…"
# The app's own quit over its socket flushes state and ends hosted terminals cleanly; a
# scripted "quit" only hides the app in the menu bar, and a kill skips the state flush.
"$APP/Contents/MacOS/baboon" call app.quit '{}' >/dev/null 2>&1 \
  || osascript -e 'quit app "Baboon.sh"' >/dev/null 2>&1 || kill "$app_pid" 2>/dev/null
for _ in $(seq 1 50); do
  kill -0 "$app_pid" 2>/dev/null || exit 0
  sleep 0.2
done
echo "Baboon.sh did not quit in 10s; killing it." >&2
kill -9 "$app_pid" 2>/dev/null || true
exit 0
