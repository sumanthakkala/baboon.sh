#!/usr/bin/env bash
# Builds or checks the Linux version in a container, on a Mac or on Linux. Needs Docker.
#
#   scripts/linux.sh package [release|debug]   the .deb and .tar.gz, into dist/
#   scripts/linux.sh check                     formatting, lints and every test
#   scripts/linux.sh shell                     a shell in the container
#
#   ARCH=amd64|arm64   the machine to build for (default: this one's). The other kind is
#                      emulated, which is slow: the release's builders do both natively.
#
# What is compiled is kept in Docker volumes, named baboon-linux-*, not in target/.
set -euo pipefail
cd "$(dirname "$0")/.."

case "${ARCH:-$(uname -m)}" in
  amd64 | x86_64) ARCH=amd64 ;;
  arm64 | aarch64) ARCH=arm64 ;;
  *) echo "ARCH is amd64 or arm64" >&2; exit 1 ;;
esac
command -v docker >/dev/null || { echo "Docker is needed: https://docs.docker.com/get-docker/" >&2; exit 1; }

IMAGE="baboon-linux-build:$ARCH"
docker run --rm --platform "linux/$ARCH" ubuntu:22.04 true 2>/dev/null || {
  echo "Docker cannot run $ARCH programs here. Switch on its emulation, or build on such a machine; the" >&2
  echo "release's builders make both kinds (.github/workflows/check.yml)." >&2
  exit 1
}
docker build -q --platform "linux/$ARCH" -t "$IMAGE" -f scripts/linux.Dockerfile scripts >/dev/null
run() {
  docker run --rm --platform "linux/$ARCH" -v "$PWD:/baboon" -w /baboon \
    -v "baboon-linux-target-$ARCH:/target" -v "baboon-linux-registry-$ARCH:/root/.cargo/registry" "$@"
}
case "${1:-package}" in
  package) run "$IMAGE" ./scripts/package-linux.sh "${2:-release}" ;;
  check) run "$IMAGE" bash -c './scripts/fetch-fonts.sh && cargo fmt --check && cargo clippy --locked --workspace --all-targets -- -D warnings && cargo test --locked --workspace' ;;
  shell) run -it "$IMAGE" bash ;;
  *) sed -n '2,12p' "$0" >&2; exit 1 ;;
esac
