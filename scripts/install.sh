#!/bin/sh
# Installs Baboon.sh from its latest GitHub release, on a Mac or on Linux:
#
#   curl -fsSL https://raw.githubusercontent.com/sumanthakkala/baboon.sh/main/scripts/install.sh | sh
#
# On Debian, Ubuntu and what is made from them it installs the .deb, with apt and sudo; on other
# Linux systems it unpacks into ~/.local, without either. Run it again to update.
#
# Why a Mac shows no Gatekeeper dialog: macOS checks an app for notarization when its files carry the
# quarantine flag, which browsers, Slack and AirDrop set on everything they save. curl sets none.
# This app is signed but not notarized, so downloaded with a browser it needs "Open Anyway" in
# System Settings once per Mac.
#
#   VERSION=0.9.0   install that release instead of the latest
#   DEST=~/Apps     install somewhere other than /Applications (Linux: unpack there, not the .deb)
#   NO_LAUNCH=1     do not open the app afterwards
set -eu

# Everything is in a function called on the last line, so a download cut short runs nothing.
main() {
  REPO=sumanthakkala/baboon.sh
  SYSTEM=$(uname -s)
  case "$SYSTEM" in
    Darwin) check_mac ;;
    Linux) check_linux ;;
    *) fail "Baboon.sh runs on macOS and Linux." ;;
  esac
  RUNNING=$(pgrep -x baboon-app || true)
  [ -z "$RUNNING" ] || fail "Baboon.sh is running. Quit it and run this again, or update from inside the app on a Mac."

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
  case "$SYSTEM $KIND" in
    Darwin*) FILE="Baboon.sh-$VERSION.zip" ;;
    *deb) FILE="baboon_${VERSION}_$ARCH.deb" ;;
    *) FILE="Baboon.sh-$VERSION-linux-$ARCH.tar.gz" ;;
  esac
  echo "▸ downloading Baboon.sh $VERSION"
  for file in "$FILE" "Baboon.sh-$VERSION.sha256"; do
    curl -fsSL -o "$WORK/$file" "$FROM/$file" || fail "Could not download $FROM/$file"
  done
  # Exactly one line, for exactly this file, and it must match.
  (cd "$WORK" && awk -v file="$FILE" '$2 == file' "Baboon.sh-$VERSION.sha256" > sum && [ -s sum ] && $SHA -c sum >/dev/null) ||
    fail "Checksum mismatch: the download is corrupt or not what was published."

  if [ "$SYSTEM" = Darwin ]; then install_mac; else "install_$KIND"; fi
}

check_mac() {
  APP_NAME="Baboon.sh.app"
  KIND=app
  SHA="shasum -a 256"
  DEST="${DEST:-/Applications}"
  # An account that is not an administrator cannot write to /Applications; its own folder works.
  if [ ! -w "$DEST" ] && [ "$DEST" = /Applications ]; then DEST="$HOME/Applications"; fi
  [ "$(sw_vers -productVersion | cut -d. -f1)" -ge 14 ] || fail "Baboon.sh needs macOS 14 or later; this Mac has $(sw_vers -productVersion)."
}

check_linux() {
  SHA="sha256sum"
  case "$(uname -m)" in
    x86_64) ARCH=amd64 ;;
    aarch64 | arm64) ARCH=arm64 ;;
    *) fail "Baboon.sh is built for x86_64 and arm64; this is $(uname -m)." ;;
  esac
  GLIBC=$(getconf GNU_LIBC_VERSION 2>/dev/null | cut -d' ' -f2)
  [ -n "$GLIBC" ] || fail "Baboon.sh needs glibc 2.35 or later, which this system does not use."
  [ "$(printf '%s\n2.35\n' "$GLIBC" | sort -V | head -n 1)" = 2.35 ] || fail "Baboon.sh needs glibc 2.35 or later (Ubuntu 22.04, Debian 12, Fedora 36); this system has $GLIBC."
  KIND=tar
  if [ -z "${DEST:-}" ] && command -v apt-get >/dev/null && command -v dpkg >/dev/null; then KIND=deb; fi
  DEST="${DEST:-$HOME/.local}"
}

install_deb() {
  SUDO=""
  if [ "$(id -u)" != 0 ]; then
    command -v sudo >/dev/null || fail "Installing the package needs root: run this as root, or set DEST=~/.local to unpack it there."
    SUDO=sudo
  fi
  # apt reads the file as its own user, which cannot look into a private temporary folder.
  chmod 755 "$WORK"
  $SUDO apt-get install -y "$WORK/$FILE" || fail "apt could not install the package. If it named packages it cannot find, run \"sudo apt update\" and try again."
  echo "✓ installed Baboon.sh $VERSION"
  open_linux /usr/bin/baboon-app
}

install_tar() {
  tar -xzf "$WORK/$FILE" -C "$WORK"
  FROM="$WORK/baboon-$VERSION"
  [ -x "$FROM/bin/baboon-app" ] || fail "The release archive does not contain Baboon.sh."
  MISSING=$(ldd "$FROM/bin/baboon-app" | awk '/not found/ { print $1 }' | sort -u | tr '\n' ' ')
  [ -z "$MISSING" ] || fail "These libraries are missing; install them with your package manager and run this again: $MISSING"
  mkdir -p "$DEST/bin" "$DEST/share"
  # A program that is running cannot be written over, only replaced.
  for program in baboon baboon-app; do
    cp "$FROM/bin/$program" "$DEST/bin/.$program.new"
    mv "$DEST/bin/.$program.new" "$DEST/bin/$program"
  done
  rm -rf "$DEST/share/baboon"
  cp -R "$FROM/share/." "$DEST/share/"
  # A desktop looks for programs in its own PATH, which may not have this folder.
  sed "s|^Exec=.*|Exec=$DEST/bin/baboon-app|" "$FROM/share/applications/sh.baboon.Baboon.desktop" > "$DEST/share/applications/sh.baboon.Baboon.desktop"
  echo "✓ installed Baboon.sh $VERSION in $DEST"
  case ":$PATH:" in
    *":$DEST/bin:"*) ;;
    *) echo "  $DEST/bin is not in your PATH; add it to use the baboon command" ;;
  esac
  command -v git >/dev/null || echo "  install git as well: Baboon.sh works with it"
  open_linux "$DEST/bin/baboon-app"
}

open_linux() {
  if [ "${NO_LAUNCH:-0}" = 1 ] || [ "$(id -u)" = 0 ]; then return; fi
  if [ -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then return; fi
  nohup "$1" >/dev/null 2>&1 &
  echo "  opening it; it is in your applications as Baboon.sh"
}

install_mac() {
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
