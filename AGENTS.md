# Working on Baboon.sh

Notes for people and coding agents changing this repository. The README says what the app is and
how the crates fit together.

## Rules

- **The state file is the user's.** Unknown keys are kept (`extra` on every persisted type). A
  file that cannot be read is an error, never a fresh start. A save writes a whole new file and
  renames it into place.
- **Every child process goes through `baboon_core::shell`**, except hosted terminals. At most six
  at once, each with a timeout, output bounded, no credential prompts.
- **The window never waits.** Git, scans and the network run off the window's thread, and it draws
  from snapshots (`baboon-app/src/store.rs`).
- **Agents stay interactive CLI sessions in real terminals.** No headless runs and no API billing
  path. (Commit messages are the exception: they ask an installed CLI for one reply.)
- **Never half-do a destructive thing.** Check everything that can refuse before removing anything.
- **Tests touch nothing real.** Use throwaway repositories, a throwaway data folder
  (`BABOON_HOME`, or a path given to `Engine::open`), and stand-in servers. Use invented names in
  fixtures: `acme`, `DEMO-123`.

- **Both systems, always.** The app is for macOS and Linux from one source. What differs goes in a
  module of the same name under `src/macos` and `src/linux`, or behind a flag in
  `baboon_core::platform`; a feature one system lacks is hidden there, not broken. Write keys and
  system words as a Mac has them and pass them through `baboon_core::say::said`; the render tests
  fail on Linux if a Mac word reaches the screen.

## Build and check

macOS 14 or later, Xcode's command line tools, and rustup's toolchain.

```sh
make check        # formatting, clippy with no warnings, every test
make dev          # build this checkout and run it as "Baboon.sh Dev", with its own data
make dev-stop     # quit it; make dev-fresh also empties its data folder
make install      # build and put the app in /Applications
```

- `make dev` runs beside an installed copy. It has its own bundle identifier, data folder and
  socket (`~/.baboon-dev`). Use it to try a change; do not open `build.noindex/Baboon.sh.app`.
- `make install` replaces the installed app. Agents: run it only when asked. It refuses while the
  app hosts terminals, because installing would end the sessions inside them. `FORCE=1` overrides.
- `make dmg` builds what a release ships, universal and signed, into `dist/`; `make release`
  publishes it. The version is in `Cargo.toml`, the notes in `CHANGELOG.md`. Installed copies only
  accept updates signed with the certificate they carry, so releases keep using the same one.
- The first build compiles GPUI and takes several minutes.
- After changing a dependency, run `make notices`.
- `make linux-check` runs the same checks for Linux in a container, and `make linux` builds the
  packages. [Building on Linux](docs/BUILDING-LINUX.md) has the rest. GitHub Actions runs the
  checks on both systems, and builds and tries the Linux packages for every commit on main;
  `make release` publishes those with the Mac's files, and refuses if either is missing.
