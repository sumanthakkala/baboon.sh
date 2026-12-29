# Changelog

Versions follow [semantic versioning](https://semver.org). Before 1.0, a minor version may change
how something works; the state file from an earlier version is always read.

## Unreleased

- **Ports in the Workbench's sidebar** are those of real servers. The port an agent keeps open for
  its editor extension is no longer shown as one, and a server started from a worktree is listed
  under it even when it runs in another folder.
- **Every port** a running thing serves on can be reached: as many as fit are on its row, the rest
  under the pointer, and a folded list shows its ports on its head.
- **Rows in the sidebar** keep everything under the pointer. A running row or a past session opens
  out to show its whole title; actions stand beside the counts and letters, not over
  them. What runs is said by its icon's tooltip, and its context by the ring's.
- **Compactions** are counted on every agent session in the sidebar, running or past.

## 0.9.2

- **Baboon.sh runs on Linux.** The same app, from the same source: pods, agents, terminals, the
  editor, Git Ops, Silicon Burn, Pulse Deck and the Grotto. There is a `.deb` for Ubuntu and
  Debian and an archive for other systems, both for x86_64 and arm64. Docked apps, fan control, Keep
  Awake, graphics, temperature and battery readings, the menu bar panel and backup stay on the Mac.
- **Tooltips** no longer cover a menu that was just opened.
- **The filter field** can be typed in when a narrow window has folded it to its icon.
- **A question** asked while the New Project sheet is open shows over it, not behind.
- **Long text** in the quit question and the terminal chooser wraps instead of being cut off or
  running out of its card.
- **Changes made while a pod was closed** are counted as soon as it is opened.
- **Free space** on the Pulse Deck is counted the way Settings and the Finder count it.
- **The speed test's dial** moves while a test runs; it stayed empty.
- **A fan's switch** always shows what the helper decided, however quickly it answers.
- **A file rewritten twice in the same instant** shows what was written last.
- **Two settings changed quickly**, one after the other, both stay as they were set on screen.
- **Keep Awake** says in Settings why it could not start.
- **`baboon workbench <folder> --changes`** and `--graph` open that folder's page, not the page of
  the pod's first repository.
- **A process** started with an interpreter's flag keeps its name: `python3 -m http.server`.

## 0.9.1

- **Accessibility that looks on but does not work.** macOS holds the permission to the exact build
  it was given to, so after moving from an older or self-built copy the switch showed as on while
  the app was refused. The app now finds this when it starts and clears the old entry, once; a
  permission that works is never touched. Settings has **Reset & Grant Again** as well.
- **Pods found on disk have readable names.** One that Baboon.sh did not make itself was called by
  its folder's name, `fix-login-flow`; it is now "Fix Login Flow", or its ticket's title when Linear
  or Jira is connected. `baboon pod rename` changes a name from the command line.
- **The window opens where it was left**: its size, its place, its display and full screen, after a
  quit, an update or a reinstall.
- **The top bar** has no box around its tabs: the page showing stands on the theme's accent, the one
  under the pointer on clear glass. Tabs and docked apps answer over the bar's whole height, with no
  gaps between them, and the docked apps' icons are larger.
- **A docked app no longer stays on top** after a pod, another tab or Settings is opened over the
  Docked Apps page: this window comes to the front at once.
- **A test notification**, in Settings → Notifications. Allowing notifications after refusing them no
  longer needs the app restarted.
- **Submenus** no longer show the menu under them through their text, and open to the left when there
  is no room on the right.

## 0.9.0

The first public release.

- **Pods.** One task, one git worktree in every repository it touches, made by name or from a
  Linear or Jira ticket.
- **Workbench.** Agents, terminals, changes, files and history of a pod in split panes. Claude
  Code, Codex, Droid and Crush run as their own interactive CLIs, and the app shows which one is
  working, waiting or done.
- **Git Ops.** Pull requests, agent reviews, and what GitHub Actions has deployed.
- **Silicon Burn, Pulse Deck, Routines and the Grotto.** What agents cost, how the Mac is doing,
  prompts on a schedule, and a private place for notes.
- **Command line and MCP server**, so agents can make and remove pods themselves.
- **Updates** install from inside the app. They need no GitHub account, and are only accepted when
  signed with the same certificate as the copy they replace.

Known limits: macOS 14 or later, and not notarized by Apple, so the first launch needs "Open
Anyway" once. The rest is under [Limits](README.md#limits).
