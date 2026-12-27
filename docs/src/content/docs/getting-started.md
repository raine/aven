---
title: Getting started
description: Install Aven Desktop or the terminal app and start using Aven.
---

## Install

### Aven Desktop for macOS

[Download Aven for Mac](/download/#mac) and drag it to Applications. Aven Desktop
includes `aven` for the terminal and updates itself. It needs macOS 13 or later.

[Download for Apple silicon](https://github.com/raine/aven/releases/latest/download/Aven-arm64.dmg).
Intel Mac? [Download for Intel](https://github.com/raine/aven/releases/latest/download/Aven-amd64.dmg).

Or install it with Homebrew:

```sh
brew install --cask raine/aven/aven
```

Open Aven from Applications. Setup adds `aven` to your terminal. If you already
use Aven in the terminal, setup moves that install over and keeps your tasks and
sync.

### Aven Desktop for Linux

Aven Desktop runs on x86-64 and ARM64 Linux with glibc 2.35 or later, such as
Ubuntu 22.04 and Debian 12 or newer, under Wayland or X11. See
[Download](/download/#linux). Install it for your user:

```sh
curl -fsSL https://raw.githubusercontent.com/raine/aven/main/scripts/install-desktop | bash
```

The installer puts the app in `~/.local/share/aven/desktop`, links
`~/.local/bin/aven` to it for the terminal, and adds Aven to your applications
menu. Run it again to update. If `~/.local/bin/aven` is already a terminal
install, the installer stops and explains how to remove it first; your tasks
and settings stay where they are.

To uninstall, keeping your tasks, settings and sync credentials:

```sh
curl -fsSL https://raw.githubusercontent.com/raine/aven/main/scripts/install-desktop | bash -s -- --uninstall
```

### Terminal only

These install `aven` without the app, on macOS and Linux.

Use the install script:

```sh
curl -fsSL https://raw.githubusercontent.com/raine/aven/main/scripts/install | bash
```

Or install with Homebrew:

```sh
brew install raine/aven/aven
```

Or install the prebuilt release binary with Nix:

```sh
nix profile install https://github.com/raine/aven/releases/latest/download/aven-nix.tar.gz
```

You can also download [release binaries](https://github.com/raine/aven/releases/latest) directly.

### Build from source

The `aven` crate on crates.io is no longer updated. Use one of the installs above,
or build the terminal app from a [release tag](https://github.com/raine/aven/releases).
Replace `<tag>` with the tag you want to install:

```sh
cargo install --git https://github.com/raine/aven --tag <tag> --locked
```

To replace an existing Cargo installation, add `--force`. `aven update` prints
this command with the latest release tag for Cargo installs.

## Terminal font

Some TUI icons require a [Nerd Font](https://www.nerdfonts.com/). Install one and
select it as the font in your terminal profile. Without it, some icons may appear
as blanks or boxes.

## Open Aven

```sh
aven
```

Tasks live in a local SQLite database.

The TUI is the human interface for aven. It opens to the queue, which highlights tasks that need attention.

Use [Configuration](/configuration/) later when you want a specific database path, workspace routes, or project path mappings. Use `aven doctor` when config or database routing is unclear.

## Explore the demo

```sh
aven demo
```

Every demo run starts from the same sample data, and changes are discarded on
exit.

## First session

1. Press `a` to add a task.
2. Fill in the title. Add a description, project, status, or priority when useful, and attach a screenshot or diagram when visual context helps.
3. Press `Enter` on a task to open its detail view, including image previews in supported terminals.
4. Use `s` to change status, `d` to mark done, and `u` to undo a TUI change.
5. Press `?` for help or `:` for the command palette.

## Agent setup

Install the aven skill so coding agents can learn the task workflow on demand:

```sh
aven skill install
```

For repositories where agents should start with live task context, configure automatic priming so the agent session receives `aven prime` output at startup.

See [Work with agents](/agents/) for automatic priming in Claude Code,
[Codex](/agents/#codex), and Pi, plus chat integrations, example prompts,
and handoff notes.

## Phone apps

Aven for [iPhone](https://apps.apple.com/app/aven-tasks/id6811171767) and
[Android](https://play.google.com/store/apps/details?id=fi.zendit.aven) carries
the same queue to your phone. The apps pair with sync, so
[set up sync](/sync/setup/) first, then [add the phone](/sync/setup/#add-a-device)
as a device. See [the mobile apps](https://aventasks.dev/mobile/).

## Next steps

- Read [Concepts](/concepts/) to learn the task model.
- Read [Using the TUI](/tui/) for navigation, views, filters, and shortcuts.
- Look up [Desktop shortcuts](/desktop-shortcuts/) for the keys in Aven Desktop.
- Read [Organizing tasks](/organize-tasks/) to choose among projects, labels, epics,
  dependencies, and workspaces.
- Read [Scheduling tasks](/schedule-tasks/) to defer work or set deadlines.
- Read [Recurring tasks](/recurring-tasks/) to set up work that returns on a schedule.
- Read [Work with agents](/agents/) for coding agents and chat integrations.
- Read [Sync across devices](/sync/setup/) and [Back up and restore](/backups/) when
  using Aven on several devices.
- Read [Configuration](/configuration/) for workspace routes, project path
  mappings, sync defaults, or a specific database path.
