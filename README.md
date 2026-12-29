<p align="center"><img src="docs/images/icon.png" width="112" alt=""></p>

<h1 align="center">Baboon.sh</h1>

<p align="center"><b>Mental clarity while agents build.</b><br>
An open-source agentic development environment for macOS and Linux. Native, fast, written in Rust.</p>

<p align="center">
<a href="https://github.com/sumanthakkala/baboon.sh/releases/latest">Download</a> ·
<a href="https://sumanthakkala.github.io/baboon.sh/demo.mp4">Watch the demo</a> ·
<a href="#install">Install</a> ·
<a href="CONTRIBUTING.md">Contribute</a>
</p>

<p align="center"><a href="https://sumanthakkala.github.io/baboon.sh/demo.mp4"><img src="docs/images/demo.webp" width="860" alt="A pod being made, then opened in Baboon.sh. Click to watch the one-minute demo with sound."></a><br>
<sub>Click to watch the whole demo, with sound. 51 seconds.</sub></p>

## Why

Coding agents changed what one developer can have in progress. Writing the code is no longer the
slow part. Keeping track of it is.

The login fix touches two repositories. The billing export touches three. Each has its own
checkouts, its own terminals, its own editor windows, and somewhere in the pile an agent stopped
twenty minutes ago to ask you a yes or no question.

Editors are built around files, and terminals around commands. Work with agents is built around
**tasks**, so Baboon.sh is too.

## The idea: a pod

**One pod is one task, with everything it needs:**

- its own copy of every repository it touches, as a git worktree
- its own branch
- its own agents and terminals

New task? New pod. Different folders, different branches, so nothing collides. Open a pod and the
whole task is in front of you: who is working, who is waiting for you, what changed line by line,
the commit graph and the files. When the work is merged, delete the pod. The checkouts you work in
stay as they were.

## Where this goes

The more agents can do by themselves, the more a developer's job becomes deciding, reviewing and
steering several pieces of work at once. That needs a place made for it: one that is

- **Yours.** Open source, with no account and no telemetry. Your code stays in your folders, and you
  use the agents and plans you already have.
- **Not tied to one agent.** Claude Code, Codex, Droid and Crush run side by side, as their normal
  interactive CLIs.
- **Open to agents too.** Over MCP and the command line, an agent can make a pod, look at what is
  running and clean up after itself.
- **Fast.** A native window drawn on the GPU, not a web page, and it never waits on git or the
  network.

It does this today. If it is how you want to work, [install it](#install), star it so others find
it, or [help build it](CONTRIBUTING.md).

## What it does

![The Workbench](docs/images/sessions.webp)

- **Pods.** Create a worktree per repository in one step, by name or from a Linear or Jira ticket.
  Worktrees you made by hand are found too. `.env` files can be copied in and a setup command run.
- **Workbench.** One pod on one screen: agents, terminals, changes, files and history in split
  panes.
- **Agents.** Claude Code, Codex, Droid and Crush run as their normal interactive CLIs. The app
  shows which are working, waiting or finished, and can resume past sessions. A conversation view
  shows a session as readable turns.
- **Changes and history.** Stage, discard and commit. An installed agent can write the commit
  message. The commit graph shows each commit's files and diffs.
- **Files.** A file tree and a native editor with folding, find and replace, and a Markdown preview.
- **Terminals and processes.** Real terminals inside the app, or in the terminal app you use.
  Servers and shells are listed per worktree, with their ports.
- **Lock files.** An agent can mark a worktree as taken with a `.agent-ownership.pid.lock` file.
  The app shows it, and the CLI and MCP server refuse to delete that pod. The MCP tool
  has a `force` option.

![Git Ops](docs/images/w-gitops.webp)

- **Git Ops.** Pull requests that are yours or need your review, with checks. Start an agent review
  in its own pod, once or again on new commits. See what GitHub Actions has deployed, and start a
  deploy workflow.
- **Routines.** Run a skill or prompt in a project by hand or on a schedule.

![Silicon Burn](docs/images/w-burn.webp)

- **Silicon Burn.** Tokens, estimated cost and plan limits, read from the agents' own logs.

![Pulse Deck](docs/images/w-pulse.webp)

- **Pulse Deck.** CPU, memory, temperatures, fans, network, battery, clocks and
  weather.
- **Also:** Keep Awake while agents work, a private stash for notes and files, other apps' windows
  docked over a page, encrypted backup and restore, a command palette, a menu bar panel, themes
  and pets.

## macOS and Linux

One source, one version, and every release is for both. On Linux these are missing, and their
buttons and settings are not shown:

- moving and docking other apps' windows (Cursor and terminals still open from a pod)
- fan control, and the readings that depend on a computer's own parts: graphics load, temperatures
  and batteries
- Keep Awake
- the menu bar panel
- encrypted backup to a drive
- updating from inside the app: it says when there is a new version, and the install command
  updates it

Keys are the ones Linux uses: where the Mac has ⌘P, Linux has Ctrl+P. Keyboard Shortcuts, in
the menu, lists them.

## Limits

- macOS 14 or later, or Linux with glibc 2.35 or later (Ubuntu 22.04, Debian 12, Fedora 36). It is
  tested on Ubuntu 22.04 and 24.04. There is no Windows version.
- On Linux it needs a graphics driver with Vulkan.
- On a Mac it is signed with its own certificate and not notarized by Apple, so the first launch of
  a copy downloaded with a browser needs "Open Anyway" once.
- A copy you build yourself is signed ad-hoc, and macOS asks for the Accessibility permission again
  after each rebuild. `make cert` creates a local certificate that avoids this.
- Fan control needs a build signed with a certificate.
- Linear, Jira and deploys are tested against stand-in servers, not the live services.
- Deploys are found by workflow name. The name must say that it deploys and where, such as "Deploy
  Web PROD" or "CD — API (staging)".
- Pull requests cannot be merged from the app.
- Droid's logs have no token counts. Crush's have cost but no tokens.
- Routines run only while the app is open.
- The editor opens files with very long lines as read-only.

## Install

You need git, and macOS 14 or later (Apple silicon or Intel) or Linux (x86_64 or arm64).

**From a terminal.** This downloads the latest release, checks it and installs it. On Ubuntu and
Debian it installs a package and asks for your password; on other Linux systems it installs into
`~/.local`. Run it again to update on Linux. If a library is missing it names it: Fedora 45 needs
`sudo dnf install openssl3-libs` first.

```sh
curl -fsSL https://raw.githubusercontent.com/sumanthakkala/baboon.sh/main/scripts/install.sh | sh
```

**From the package, on Ubuntu or Debian.** Download the `.deb` for your machine from the
[latest release](https://github.com/sumanthakkala/baboon.sh/releases/latest), then:

```sh
sudo apt install ./baboon_*.deb
```

**From the disk image, on a Mac.** Download it from the
[latest release](https://github.com/sumanthakkala/baboon.sh/releases/latest), drag Baboon.sh into
Applications and open it. macOS stops it the first time, because the app is signed but not
registered with Apple:

1. Click **Done**, not **Move to Trash**.
2. In System Settings → Privacy & Security, scroll down and click **Open Anyway**, then confirm.

This is once per Mac. Updates install from inside the app.

**From source.** On Linux, see [Building on Linux](docs/BUILDING-LINUX.md). On a Mac you need
Xcode's command line tools and Rust through [rustup](https://rustup.rs).

```sh
xcode-select --install
brew install rustup && rustup default stable

git clone https://github.com/sumanthakkala/baboon.sh.git
cd baboon.sh
make install
```

The first build takes several minutes. To try it without installing, use `make dev`: it runs a
separate copy with its own data.

Then create a project by choosing the folder that holds your repositories. On a Mac, Accessibility
is needed only to manage Cursor windows and dock other apps. GitHub features use your `gh` sign-in
or a token you paste in Settings.

## Command line

On a Mac `make cli-link` puts `baboon` on your `PATH`; on Linux the package has done it. It talks to
the running app, and starts it if needed.

```sh
baboon project add ~/Projects/acme
baboon pod create "Fix the login flow" --repos api,web
baboon pod create DEMO-123              # from a ticket, with Linear or Jira connected
baboon pods
baboon pod rename fix-the-login-flow "Login, second try"
baboon sessions --pod fix-the-login-flow
baboon pod delete fix-the-login-flow --branches
```

`baboon --help` lists every command.

## MCP server

`baboon mcp` serves 18 tools over stdio, so agents can list, create and delete pods themselves.

```sh
claude mcp add -s user baboon-sh -- /Applications/Baboon.sh.app/Contents/MacOS/baboon mcp
codex mcp add baboon-sh -- /Applications/Baboon.sh.app/Contents/MacOS/baboon mcp
```

On Linux the command is `/usr/bin/baboon mcp`.

`baboon tools` prints their definitions. `delete_pod` removes worktrees and any uncommitted work
in them, so give agents access with that in mind.

## Privacy

There is no account, no telemetry and no Baboon.sh server.

**What it reads on your computer**

- Your repositories and worktrees.
- Agent logs: `~/.claude`, `~/.codex`, `~/.factory`, and Crush's databases.
- The process list, to find agents and servers in your worktrees.
- Window titles, if you allow Accessibility.
- Claude Code's stored sign-in, to ask for your plan limits (see below).

Its data is in `~/Library/Application Support/Baboon.sh Rust`, or `~/.local/share/baboon` on Linux.
Tokens you paste go in your login keychain, or your desktop's keyring. The CLI uses a socket that
only your user can open.

**What it contacts**

| Service | When |
| --- | --- |
| Your git remotes | Fetching, cloning and publishing |
| GitHub | Pull requests, reviews, deploys and avatars; update checks, with no account needed, at launch and every 6 hours (can be turned off) |
| Linear or Jira | Only when connected |
| `api.anthropic.com` | Claude plan limits for Silicon Burn, using Claude Code's sign-in. **On by default**; turn it off in Settings → Silicon Burn |
| `api.open-meteo.com` | Weather on the Pulse Deck, while that page shows |
| Apple, or `speed.cloudflare.com` on Linux | The network speed test, when you run it |

The agents contact their own providers, as they do in any terminal. When you start an agent review
of someone else's pull request, the app posts a comment there
saying a review has begun, unless you untick that in the review sheet.

Building the app also downloads crates from crates.io and file icons from npm.

## How it is built

Rust, with [GPUI](https://www.gpui.rs) for the window and a little Objective-C and C for macOS. What
differs between the systems sits behind the same names, in each crate's `macos` and `linux` folders.

| Crate | What it holds |
| --- | --- |
| `baboon-core` | The engine: projects, pods, worktrees, git, agent sessions, usage, reviews, the state file |
| `baboon-server` | The local API over a Unix socket, and `baboond`, the engine with no window |
| `baboon-ipc` | The socket protocol, its client and the MCP bridge |
| `baboon-cli` | The `baboon` command |
| `baboon-app` | The window |
| `baboon-fan-helper` | The small privileged helper for fan control |
| `baboon-art` | Draws the app icon and menu bar glyph |

The author, Nirmal Akkala, built it by directing coding agents.

Bug reports, ideas and pull requests are welcome. Start with [CONTRIBUTING.md](CONTRIBUTING.md) and
[AGENTS.md](AGENTS.md), or [open an issue](https://github.com/sumanthakkala/baboon.sh/issues).

## Credits and licence

[MIT](LICENSE), © 2026 Nirmal Akkala.

Silicon Burn follows the idea of [CodexBar](https://github.com/steipete/codexbar). Pulse Deck's
sensor code is adapted from [Stats](https://github.com/exelban/stats). Keep Awake follows
[KeepingYouAwake](https://github.com/newmarcel/KeepingYouAwake). The rest is in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

Agent names and logos belong to their owners. Baboon.sh is not affiliated with or endorsed by them.
