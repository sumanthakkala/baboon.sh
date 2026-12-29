# Changelog

Versions follow [semantic versioning](https://semver.org). Before 1.0, a minor version may change
how something works; the state file from an earlier version is always read.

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
