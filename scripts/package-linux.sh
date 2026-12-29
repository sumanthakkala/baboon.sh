#!/usr/bin/env bash
# Builds Baboon.sh for Linux and packs it into dist/: a .deb for Debian and Ubuntu, and a .tar.gz
# with the same files for everything else.
#
#   scripts/package-linux.sh [release|debug]
#
# Built on Ubuntu 22.04, as the release is (.github/workflows/check.yml), the packages run there
# and on anything newer. What a machine needs to build it is in docs/BUILDING-LINUX.md;
# `make linux` does it all in a container, from a Mac too.
#
# Environment:
#   BABOON_TARGET   a Rust target to build for instead of this machine's
#   DIST            where the packages go (default dist)
set -euo pipefail
cd "$(dirname "$0")/.."

CONFIG="${1:-release}"
DIST="${DIST:-dist}"
VERSION=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -n 1)
[[ -n "$VERSION" ]] || { echo "no version in Cargo.toml" >&2; exit 1; }
TARGET="${BABOON_TARGET:-$(rustc -vV | sed -n 's/^host: //p')}"
case "$TARGET" in
  x86_64-*) ARCH=amd64 ;;
  aarch64-*) ARCH=arm64 ;;
  *) echo "no package for $TARGET" >&2; exit 1 ;;
esac

# Panic messages carry source paths; without this they would carry the builder's home folder.
CARGO_FOLDER="${CARGO_HOME:-$HOME/.cargo}"
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/home --remap-path-prefix=$PWD=/baboon --remap-path-prefix=$CARGO_FOLDER=/cargo"
PROFILE=()
[[ "$CONFIG" == release ]] && PROFILE=(--release)
echo "▸ cargo build ${PROFILE[*]:-} --target $TARGET"
cargo build --locked "${PROFILE[@]}" --target "$TARGET" -p baboon-app -p baboon-cli
BIN="${CARGO_TARGET_DIR:-target}/$TARGET/$CONFIG"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
ROOT="$WORK/root"
SHARE="$ROOT/usr/share"
install -Dm755 "$BIN/baboon-app" "$ROOT/usr/bin/baboon-app"
# `baboon`: the command line and MCP server agents are given.
install -Dm755 "$BIN/baboon" "$ROOT/usr/bin/baboon"
TOOLS=("$ROOT/usr/bin/baboon-app" "$ROOT/usr/bin/baboon")
"${STRIP:-strip}" --strip-unneeded "${TOOLS[@]}"
# Root's home names nobody, and "/root/" is also in an address of the accessibility bus.
PRIVATE=(-e "$CARGO_FOLDER/")
[[ "$HOME" == /root ]] || PRIVATE+=(-e "$HOME/")
if [[ "$CONFIG" == release ]] && LC_ALL=C grep -aqF "${PRIVATE[@]}" "${TOOLS[@]}"; then
  echo "a binary contains the builder's own paths" >&2
  exit 1
fi

install -Dm644 resources/linux/sh.baboon.Baboon.desktop "$SHARE/applications/sh.baboon.Baboon.desktop"
# The icon, drawn by the same program that draws the Mac's.
env -u CARGO_BUILD_TARGET RUSTFLAGS= cargo run --locked -q -p baboon-art -- --no-icns "$WORK/art" >/dev/null
for size in 16 32 128 256 512; do
  install -Dm644 "$WORK/art/AppIcon.iconset/icon_${size}x${size}.png" "$SHARE/icons/hicolor/${size}x${size}/apps/baboon.png"
done
install -Dm644 "$WORK/art/AppIcon.iconset/icon_32x32@2x.png" "$SHARE/icons/hicolor/64x64/apps/baboon.png"

./scripts/fetch-file-icons.sh
./scripts/fetch-fonts.sh
mkdir -p "$SHARE/baboon/file-icons" "$SHARE/baboon/fonts" "$SHARE/doc/baboon"
cp -R vendor/file-icons/icons vendor/file-icons/material-icons.json vendor/file-icons/LICENSE "$SHARE/baboon/file-icons/"
cp vendor/fonts/*.ttf vendor/fonts/*LICENSE.txt "$SHARE/baboon/fonts/"
cp LICENSE "$SHARE/doc/baboon/copyright"
cp THIRD_PARTY_NOTICES.md "$SHARE/doc/baboon/"
python3 scripts/third-party-notices.py texts "$SHARE/doc/baboon/rust-crates.txt"
chmod -R u=rwX,go=rX "$ROOT"

mkdir -p "$DIST"
TAR="$DIST/Baboon.sh-$VERSION-linux-$ARCH.tar.gz"
NAME="baboon-$VERSION"
mkdir "$WORK/$NAME"
cp -R "$ROOT/usr/." "$WORK/$NAME/"
tar -C "$WORK" --owner=0 --group=0 -czf "$TAR" "$NAME"

# What the binaries are linked to, as this system's packages name it; then what they open while
# running, and the programs the app runs.
mkdir -p "$WORK/debian" "$ROOT/DEBIAN"
printf 'Source: baboon\n\nPackage: baboon\nArchitecture: any\n' > "$WORK/debian/control"
LINKED=$(cd "$WORK" && DEB_HOST_ARCH="$ARCH" dpkg-shlibdeps -O "${TOOLS[@]}" | sed -n 's/^shlibs:Depends=//p')
[[ -n "$LINKED" ]] || { echo "dpkg-shlibdeps said nothing" >&2; exit 1; }
cat > "$ROOT/DEBIAN/control" <<CONTROL
Package: baboon
Version: $VERSION
Architecture: $ARCH
Maintainer: Baboon.sh <https://github.com/sumanthakkala/baboon.sh/issues>
Section: devel
Priority: optional
Homepage: https://github.com/sumanthakkala/baboon.sh
Installed-Size: $(du -sk "$ROOT/usr" | cut -f1)
Depends: $LINKED, libvulkan1, mesa-vulkan-drivers | vulkan-icd, libwayland-client0, libwayland-cursor0, libwayland-egl1, git, tzdata, xdg-utils, libsecret-tools, xdg-desktop-portal, xdg-desktop-portal-gtk | xdg-desktop-portal-gnome | xdg-desktop-portal-kde, xclip, wl-clipboard, sound-theme-freedesktop, pulseaudio-utils | pipewire-bin, libglib2.0-bin
Recommends: gnome-keyring | kwalletmanager
Suggests: gh
Description: Workspaces for coding agents, made of git worktrees
 Baboon.sh keeps each task as a pod: one git worktree in every repository the
 task touches, on one branch, with the terminals and coding agents that work
 in it. It shows what each agent is doing, what changed and what it costs.
CONTROL
DEB="$DIST/baboon_${VERSION}_$ARCH.deb"
dpkg-deb --root-owner-group -Zxz --build "$ROOT" "$DEB" >/dev/null

echo "✓ $DEB ($(du -h "$DEB" | cut -f1))"
echo "✓ $TAR ($(du -h "$TAR" | cut -f1))"
echo "  needs glibc $(objdump -T "${TOOLS[@]}" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -n 1)"
