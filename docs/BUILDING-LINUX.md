# Building on Linux

Baboon.sh is built on Ubuntu 22.04, so what is built runs on any system with glibc 2.35 or later.

## On a Linux machine

You need Rust through [rustup](https://rustup.rs), then:

```sh
git clone https://github.com/sumanthakkala/baboon.sh.git
cd baboon.sh
sudo ./scripts/linux-deps.sh           # the libraries it is built with, from apt
./scripts/fetch-fonts.sh               # the fonts it draws with
cargo run --release -p baboon-app      # build it and run it
make check                             # formatting, lints and every test
./scripts/package-linux.sh release     # the .deb and the .tar.gz, into dist/
```

## On a Mac, or without installing anything

With Docker running:

```sh
make linux-check                       # the checks, in a container
make linux                             # the packages for this machine's kind, into dist/
make linux ARCH=amd64                  # for the other kind: emulated, so slow
```

## Trying a package

This installs what is in `dist/` on a clean Ubuntu, opens the window, makes and deletes a pod, and
uninstalls:

```sh
docker run --rm -v "$PWD:/baboon:ro" ubuntu:24.04 /baboon/scripts/try-linux-package.sh
```

## Releases

`.github/workflows/check.yml` runs the checks on macOS and Ubuntu for every pull request. On main it
also builds the packages for x86_64 and arm64 and tries each on Ubuntu 22.04 and 24.04.
`make release`, run on a Mac, builds the Mac's files, downloads the Linux packages of the same commit
and publishes them together. It stops if that commit's checks have not passed.
