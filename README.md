# Baboon.sh, in Rust

A rewrite of [Baboon.sh](https://github.com/sumanthakkala/baboon.sh) (the native macOS app, in
Swift) in Rust. **Pods** are git worktrees across the repositories of a project, one per task;
the app is where the coding agents working in them are run and watched.

One **pod** is one task: a git worktree in every repository the task touches. Agents run in real
terminals inside those worktrees, and the app shows what each one is doing.

## What is here

## The problem

Working today, and checked against the Swift app: projects and their repositories, refresh
(newly cloned repositories join, hand-made worktrees become pods), creating a pod (by name or
ticket identifier), adding a repository to a pod, deleting a pod (stopping what runs in it
first, optionally its branches), a new repository ending in a pod, and the MCP server.

Not here yet, and each says so when asked: the window and everything in it, opening pods in
Cursor, agent sessions and their spend, servers, Linear and Jira, GitHub (publishing, cloning,
listing), updates.

## Use it

```sh
xcode-select --install
brew install rustup && rustup default stable

git clone https://github.com/sumanthakkala/baboon.sh.git
cd baboon.sh
make install
```

This builds the app and puts it in `/Applications`. The first build takes several minutes. To try
it without installing, use `make dev`: it runs a separate copy with its own data.

Then create a project by choosing the folder that holds your repositories. Accessibility is needed
only to manage Cursor windows and dock other apps. GitHub features use your `gh` sign-in or a token
you paste in Settings.

## Check it

```sh
claude mcp add -s user baboon-sh -- /Applications/Baboon.sh.app/Contents/MacOS/baboon mcp
codex mcp add baboon-sh -- /Applications/Baboon.sh.app/Contents/MacOS/baboon mcp
```

`baboon tools` prints their definitions. `delete_pod` removes worktrees and any uncommitted work
in them, so give agents access with that in mind.

## The stages

- Your repositories and worktrees.
- Agent logs: `~/.claude`, `~/.codex`, `~/.factory`, and Crush's databases.
- The process list, to find agents and servers in your worktrees.
- Window titles, if you allow Accessibility.
- Claude Code's stored sign-in, to ask for your plan limits (see below).
