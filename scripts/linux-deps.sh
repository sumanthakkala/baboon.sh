#!/usr/bin/env bash
# Installs what Debian or Ubuntu needs to build, test and package Baboon.sh. Rust comes from
# rustup (https://rustup.rs). Used by the release's builders and by scripts/linux.Dockerfile.
set -euo pipefail

SUDO=()
[[ "$(id -u)" == 0 ]] || SUDO=(sudo)
PACKAGES=(
  # Compiling and linking
  build-essential clang mold cmake pkg-config curl ca-certificates git python3 unzip file
  # What the window and the engine are linked to
  libssl-dev libsqlite3-dev libdbus-1-dev libfontconfig-dev libfreetype-dev libvulkan-dev
  libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev libxcb1-dev
  libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxcb-randr0-dev
  # The tests: they draw with Mesa's software Vulkan, and use these tools
  mesa-vulkan-drivers tzdata sqlite3 lsof procps zsh
  # The package
  dpkg-dev
)
"${SUDO[@]}" apt-get update -qq
"${SUDO[@]}" env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "${PACKAGES[@]}"
