#!/usr/bin/env bash
# Installs dist/'s .deb on a clean Debian or Ubuntu, as a new user would, and checks that the
# window opens and the command line reaches it. Run as root in a throwaway container:
#
#   docker run --rm -v "$PWD:/baboon:ro" ubuntu:24.04 /baboon/scripts/try-linux-package.sh
set -euo pipefail
[[ -f /.dockerenv && "$(id -u)" == 0 ]] || { echo "this is for a throwaway container" >&2; exit 1; }

export DEBIAN_FRONTEND=noninteractive
DIST="$(cd "$(dirname "$0")/.." && pwd)/dist"
apt-get update -qq
apt-get install -y -qq "$DIST"/baboon_*_"$(dpkg --print-architecture)".deb >/dev/null
# The screen a container does not have.
apt-get install -y -qq xvfb dbus-x11 x11-utils >/dev/null
useradd -m ann
cat > /tmp/try.sh <<'TRY'
set -euo pipefail
export HOME=/home/ann XDG_RUNTIME_DIR=/tmp/run-ann
mkdir -p -m 700 "$XDG_RUNTIME_DIR" "$HOME/work"
git config --global user.name Ann && git config --global user.email ann@example.com
git init -q -b main "$HOME/work/api" && git -C "$HOME/work/api" commit -q --allow-empty -m "Start"
Xvfb :9 -screen 0 1440x900x24 >/dev/null 2>&1 &
export DISPLAY=:9
sleep 1
dbus-run-session -- baboon-app > /tmp/app.log 2>&1 &
for _ in $(seq 60); do
  xwininfo -root -tree 2>/dev/null | grep -q '"Baboon.sh"' && break
  sleep 0.5
done
xwininfo -root -tree | grep '"Baboon.sh"' || { echo "no window" >&2; cat /tmp/app.log >&2; exit 1; }
baboon --version
baboon project add "$HOME/work"
baboon pod create "Fix the login" --repos api
baboon pods | grep -i "fix the login"
baboon pod delete fix-the-login --branches
pkill -x baboon-app
TRY
su ann -s /bin/bash /tmp/try.sh
apt-get remove -y -qq baboon >/dev/null
[[ ! -e /usr/bin/baboon-app && ! -e /usr/share/baboon ]] || { echo "removing the package left files" >&2; exit 1; }
echo "✓ installs, opens, answers and uninstalls"
