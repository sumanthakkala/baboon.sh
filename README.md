# Baboon.sh, in Rust

A native macOS app for running many coding agents across many repositories.

One **pod** is one task: a git worktree in every repository the task touches. Agents run in real
terminals inside those worktrees, and the app shows what each one is doing.

## What is here

## The problem

A task often touches several repositories. Working on several tasks at once means several checkouts
of each, an editor window for every one, and terminals scattered between them. It gets hard to
tell which window belongs to which task, and which agent has stopped to ask you something.

Baboon.sh keeps each task together. You make a pod, start agents in it, see who is waiting, review
the changes, and delete the pod when the work is done.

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

## Run the app

```sh
baboon project add ~/Projects/acme
baboon pod create "Fix the login flow" --repos api,web
baboon pod create DEMO-123              # from a ticket, with Linear or Jira connected
baboon pods
baboon sessions --pod fix-the-login-flow
baboon pod delete fix-the-login-flow --branches
```

## Check it

```sh
claude mcp add -s user baboon-sh -- /Applications/Baboon.sh.app/Contents/MacOS/baboon mcp
codex mcp add baboon-sh -- /Applications/Baboon.sh.app/Contents/MacOS/baboon mcp
```

`baboon tools` prints their definitions. `delete_pod` removes worktrees and any uncommitted work
in them, so give agents access with that in mind.

## The stages

There is no account, no telemetry and no Baboon.sh server.


- Your repositories and worktrees.
- Agent logs: `~/.claude`, `~/.codex`, `~/.factory`, and Crush's databases.
- The process list, to find agents and servers in your worktrees.
- Window titles, if you allow Accessibility.
- Claude Code's stored sign-in, to ask for your plan limits (see below).
