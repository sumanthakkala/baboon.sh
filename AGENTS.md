# Working on Baboon.sh

This repository is a rewrite of the Swift app at `sumanthakkala/baboon.sh`. The Swift app is the
specification: read the Swift source for the behaviour before porting a part, and read its
`AGENTS.md` for the product contracts and performance rules, which apply here too.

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

## Build and test

```sh
cargo build
cargo test
cargo clippy --all-targets      # keep it at no warnings
cargo fmt
```

The Rust toolchain on this Mac is Homebrew's `rustup`: put `/opt/homebrew/opt/rustup/bin` on
`PATH`.
