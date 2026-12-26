---
title: Configuration
description: Configure storage, routing, sync, update checks, TUI columns and commands, and agent intake.
---

aven works without a config file. Add one when defaults are not enough.

```sh
aven config init
```

aven reads `config.yaml` from `AVEN_CONFIG_DIR` when set, otherwise from `~/.config/aven`.

## Externally managed configuration

aven reads symlinked and read-only configuration, but refuses to edit it, including
through explicit settings commands. A symlink at the config file itself is protected
even if its target is writable; on Unix, a regular file with no write permission
bits is protected even when aven runs with elevated privileges.

Make the requested change in your configuration source or config manager instead.
Project path errors include instructions for editing the existing `project.overrides`
sequence. A mapped project rename requires updating those entries before retrying.

`aven server setup` leaves existing `server.yaml` files unchanged. Symlinked
parent directories are supported. The check does not detect externally managed writable regular files or
establish effective access under ACLs and ownership rules.

## Scalar values from scripts and agents

`aven config get` reads these non-secret scalar settings:

| Key | Values |
| --- | --- |
| `sync.enabled` | `true` or `false` |
| `sync.interval_seconds` | Positive integer, with the default resolved to `30` |
| `sync.qr_glyphs` | `auto`, `sextant`, or `half-block` |
| `reminders.enabled` | `true` or `false` |
| `update.automatic_checks` | `true` or `false` |
| `local.db_path` | JSON-quoted path, or `null` when unset |
| `local.image_optimization` | `off`, `paste`, or `on` |

```sh
aven config get sync.enabled
aven config set sync.enabled true
aven config set local.db_path null
```

`aven config set <key> <value>` validates the value, updates only that scalar in
`config.yaml`, and preserves comments and unrelated settings. The write replaces
the file atomically. Use `null` to clear `local.db_path`.

Use `aven doctor` to inspect the active config, database path, workspace, project, sync cursor, daemon wake socket, and routing decisions. Doctor still produces a redacted report when this file is malformed, unreadable, or contains an invalid value. It includes available YAML line and column context without printing config values that may contain secrets.

When configuration prevents startup, run `aven doctor --db /expected/path/to/db.sqlite` to bypass database path resolution while retaining the config finding. Doctor does not rewrite the config, create the selected database, or run database migrations. After correcting the file, rerun doctor before starting an ordinary command. Use `aven doctor --json --fail-on-error` in recovery automation.

## Default project scope

`scope: project` (the default) makes `aven`, `aven tui`, `aven list`, and `aven search` follow the current directory's project. Inference tries a config project override, a project path mapping, then the Git root folder name matching an existing project key or name. If no project matches, these commands silently use workspace scope.

```yaml
scope: workspace
```

Set `scope: workspace` to default to all projects instead. `--all-projects` (`-A`) bypasses inference for one invocation; `--project <key-or-name>` (`-p`) selects a project. Passing `-p` without a value requests inference even with `scope: workspace`. `-p` and `-A` cannot be combined.

Ref-based commands such as `show`, `context`, and `edit`, as well as `project list` and `label list`, are not narrowed by this setting.

## Config shape

```yaml
scope: project

local:
  db_path: "/path/to/aven.sqlite"
  blob_dir: "/path/to/aven-blobs"
  inline_images: auto
  image_optimization: off
  attachment_lifecycle:
    grace_days: 7
    quota_bytes: 10737418240
    preview_quota_bytes: 536870912
    maintenance_limit: 128

workspace:
  default: "personal"
  routes:
    - workspace: "work"
      paths: ["~/work"]

project:
  overrides:
    - project: "aven"
      paths: ["~/code/aven"]

sync:
  enabled: true
  interval_seconds: 30

reminders:
  enabled: false
  digest_time: "09:00"
  due_digest: true
  available: true

update:
  automatic_checks: true

tui:
  appearance: auto
  table:
    columns: [ref, title, labels, metadata, project, status, priority, time]
  sidebar:
    views:
      - queue
      - ready
      - blocked
      - overdue
      - all
      - open
      - inbox
      - active
      - backlog
      - todo
      - upcoming
      - done
      - conflicts
      - epics
      - recurring
      - recent_actions
      - search
  columns:
    - name: "Inbox"
      statuses: [inbox]
    - name: "Backlog"
      statuses: [backlog]
    - name: "Todo"
      statuses: [todo]
    - name: "Active"
      statuses: [active]
    - name: "Done"
      statuses: [done, canceled]
  commands:
    - name: dispatch
      aliases: [custom-dispatch]
      description: "Open the selected task in its tmux workspace"
      program: "~/bin/dispatch-task"
      keys: [z d]
      detail_keys: [z D]
      requires: selected-task
      execution: wait
      on_success: quit

agent:
  task_intake:
    command: "claude"
    args: ["-p", "--no-session-persistence", "--bare", "{prompt}"]
    timeout_seconds: 45
```

## Server settings

`aven server` does not read `config.yaml`. See
[Server configuration](/server-configuration/) for its `server.yaml`, including
AI providers and server image limits.

## Database path

Tasks live in SQLite. aven resolves the database path from `--db`, then `AVEN_DB`, then `local.db_path`, then the default state directory.

Use `local.db_path` when you want an explicit database location:

```yaml
local:
  db_path: "~/tasks/aven.sqlite"
```

## Attachment lifecycle

All image attachment settings are optional. The defaults support normal use without configuration.

### Storage location

`local.blob_dir` selects the directory that stores attachment image files. Absolute paths are used as written. Relative paths are resolved beside the active database. When omitted, Aven creates a sidecar directory beside the database. Use `aven backup` when copying Aven data because copying only the SQLite database does not include these image files.

### Image previews

`local.inline_images` controls whether the TUI draws image previews or shows text labels. Locally available images remain focusable and can open in the operating system viewer in every mode:

| Value | Behavior |
| --- | --- |
| `off` | Always show text labels without inline previews. |
| `auto` | Show previews in supported terminals outside tmux and labels everywhere else. This is the default. |
| `on` | Show previews in supported terminals and enable tmux passthrough. |

Aven uses the iTerm2 inline-image protocol in iTerm2 and the Kitty graphics protocol in Kitty, WezTerm, Ghostty, and Warp. Setting `on` helps these protocols pass through tmux, but cannot add image support to another terminal. Sixel-only terminals show text labels.

Detection uses terminal markers such as `TERM_PROGRAM`, `TERM`, `KITTY_WINDOW_ID`, `WEZTERM_PANE`, `GHOSTTY_RESOURCES_DIR`, and `WARP_TERMINAL_SESSION_UUID`. See [Image attachments](/tui/#image-attachments) for controls and [Troubleshoot image previews](/tips/#troubleshoot-image-previews) for setup help.

### PNG optimization

`local.image_optimization` controls lossless PNG optimization:

| Value | Behavior |
| --- | --- |
| `off` | Preserve images unless `attachment add --optimize` overrides it. This is the default. |
| `paste` | Optimize pasted images. Preserve CLI file attachments and files dropped or picked in Desktop. |
| `on` | Optimize every attached image unless `--no-optimize` overrides it. |

Optimization applies only to PNG files. Aven preserves the original when optimization fails or does not reduce the file size, and validates any optimized file before storage. Cached previews are disposable, regenerate when needed, and are excluded from sync, backup, export, and import.

### Retention and storage limits

| Setting | Default | Purpose |
| --- | --- | --- |
| `grace_days` | 7 days | Minimum age before an unused local image becomes eligible for cleanup. |
| `quota_bytes` | 10 GiB | Maximum unique attachment image storage on one device. |
| `preview_quota_bytes` | 512 MiB | Maximum disposable preview-cache size. |
| `maintenance_limit` | 128 | Maximum files processed in one cleanup run. |

Images used by tasks or attachment operations in progress are protected from cleanup. Identical images share storage and count once toward attachment quotas. The preview cache uses its separate quota and does not count toward image-file quotas. `aven attachment prune` performs a dry run unless you pass `--apply`.

## Workspace routes

A workspace is a task universe. Workspace routes choose the active workspace from the current directory.

```yaml
workspace:
  default: "personal"
  routes:
    - workspace: "work"
      paths: ["~/work"]
```

A `--workspace` flag overrides route inference for one command.

## Project path mappings

Projects commonly map to repositories or directories. By default, aven infers the project from the current repository or directory name.

Project overrides make that inference explicit when a path should belong to a specific project:

```yaml
project:
  overrides:
    - project: "aven"
      paths: ["~/code/aven"]
```

A path belongs to one project per workspace. `aven project path add <project> <path>`
refuses a path already owned by another project. Use `--move` to reassign a managed
mapping; unmanaged overrides must be edited manually. Re-adding a managed path to
its current project leaves the config unchanged.

For monorepos, map separate subdirectories to their projects rather than sharing
the repository root. The deepest matching path wins, and a current-directory
match takes precedence over a Git-root match.

## Sync and daemon settings

Sync is optional, self-hosted, and end-to-end encrypted. The server is chosen
when a database is set up or joined, not in configuration; see
[Sync across devices](/sync/setup/). Enable automatic sync by the daemon:

```yaml
sync:
  enabled: true
  interval_seconds: 30
```

`sync.enabled` is the daemon's switch; Aven Desktop syncs whenever it is open,
and shows **Keep syncing after Aven quits** on when `sync.enabled` is set and,
on macOS, its background agent runs. The top-level `background` key, `on` or
`off`, records whether Aven Desktop on macOS runs that agent; without it, Aven
Desktop leaves any installed daemon as it is. On Linux, Aven Desktop doesn't
read or write `background`. See
[Aven Desktop in the background](/notifications/#aven-desktop-in-the-background).

Device invitation QR codes use Unicode sextants, which make them about half as
wide and two thirds as tall, in terminals known to draw them: Alacritty, kitty,
WezTerm, and Ghostty, including inside tmux. Other terminals get half-block
QR codes. Set `qr_glyphs` to `sextant` or `half-block` when detection chooses
wrong for your terminal or font:

```yaml
sync:
  qr_glyphs: half-block
```

## Automatic update checks

The TUI and Aven Desktop check for releases in the background, and the TUI shows an update badge when a release is available. Set `automatic_checks` to `false` to disable these automatic checks and notifications:

```yaml
update:
  automatic_checks: false
```

Set `AVEN_NO_UPDATE_CHECK=1` to disable automatic checks for one environment. The environment variable takes precedence over `update.automatic_checks`. `aven update` and the TUI's explicit update command are available with either setting.

## TUI appearance

`tui.appearance` picks the TUI's colors. The default, `auto`, asks the
terminal for its background color at startup and uses the light theme on light
backgrounds and the dark theme otherwise. Terminals that don't answer get the
dark theme, unless `COLORFGBG` says the background is light. Set `dark` or
`light` to skip detection, for example when it guesses wrong over SSH or inside
a terminal multiplexer.

```yaml
tui:
  appearance: light
```

Set `terminal` to use your terminal's default text and background colors with
ANSI-colored accents. It follows your terminal color scheme without background
detection.

All themes keep the terminal's own background on the main surface. The
`:theme dark`, `:theme light`, and `:theme terminal` commands select a theme
for the current session without changing your config.
Edit the local config file and restart the TUI to apply changes.

## TUI sidebar views

`tui.sidebar.views` controls which task views appear in the sidebar and their
order. Edit the local config file and restart the TUI to apply changes. The available names are `queue`, `ready`, `blocked`, `overdue`, `all`,
`open`, `inbox`, `active`, `backlog`, `todo`, `upcoming`, `done`, `conflicts`,
`epics`, `recurring`, `recent_actions`, and `search`.

For example, this keeps a compact set of views:

```yaml
tui:
  sidebar:
    views: [queue, ready, upcoming, done]
```

An empty list (`views: []`) hides every task view from the sidebar while keeping
the section headings and project scope navigation. Hidden views remain
available through the command palette, header view menu, and keyboard shortcuts.
Selecting a hidden view keeps it hidden in the sidebar.
Aven rejects unknown or duplicate names. Remove `sidebar` or `views` to restore
the default 17-view order shown in the full config example.

## TUI table columns

`tui.table.columns` sets which task-list columns appear and their order.
Edit the local config file and restart the TUI to apply changes. The default
order is:

```yaml
tui:
  table:
    columns: [ref, title, labels, metadata, project, status, priority, time]
```

List the columns in the order you want them to appear. Remove a name to hide
that column. Add `due` to show deadlines in their own column. Aven rejects empty
lists, unknown names, and duplicates. Omit `columns` to use the default order.

| Name | Content |
| --- | --- |
| `ref` | Task reference, selection and mark indicators, and epic tree markers |
| `title` | Task title, including inline title editing |
| `labels` | Label summary, or child rollup summary in the Epics view |
| `metadata` | The blank-headed indicator column: notes, dependencies, epic relationships, overdue, deleted and deferred markers |
| `project` | Project key |
| `status` | Status icon and text, or icon only with [compact status](#compact-status-column) |
| `priority` | Priority indicator, headed `P` |
| `time` | Contextual time value: `IDLE`, `WHEN`, `DUE`, `ACT`, `TIME`, or `AGE`. When `due` is also shown, this column stays on the view-specific value instead of repeating the deadline |
| `due` | Each task's own due date, always headed `DUE`. Off by default |

The title expands into remaining space when shown. Columns size automatically
and may collapse when empty, even when listed in the configuration. Narrow
tables hide labels; in Epics, the summary stays visible and project is hidden
instead.

Selection and mark indicators appear in `ref`, or in `title` if `ref` is hidden
or too narrow. If neither column has room, the indicators appear in a separate
three-character area at the left of the table. Editing a hidden title opens a
text editor dialog. You can still edit a hidden status with the keyboard, but
there is no status cell to click.

This setting does not change board lanes (`tui.columns`), group ordering, the
selected-task preview, or the separate Recurring and Recent Actions tables.

### Compact status column

`tui.table.compact_status` renders the task list status column as one icon per
task instead of icon and text, and shortens the column header to `S`. This
keeps narrow task lists readable without hiding status. Every status has its own
icon:

| Status | Icon |
| --- | --- |
| `inbox` | `▣` |
| `backlog` | `◌` |
| `todo` | `□` |
| `active` | `●` |
| `done` | `✓` |
| `canceled` | `×` |

```yaml
tui:
  table:
    compact_status: true
```

The option is off by default. It applies to the task list status column,
including epics and their expanded child rows, and to the status marker on
column-board cards. Task details, status pickers, and the selected-task preview
continue to show status text. Hiding `status` from `tui.table.columns` still
hides the column entirely.

## TUI columns

The columns layout groups Aven's semantic statuses into named lanes. Names and order are presentation settings. Task status values remain `inbox`, `backlog`, `todo`, `active`, `done`, and `canceled` across the CLI, sync, queue, dependencies, and agent workflows.

The default board keeps every status visible:

```yaml
tui:
  columns:
    - name: "Inbox"
      statuses: [inbox]
    - name: "Backlog"
      statuses: [backlog]
    - name: "Todo"
      statuses: [todo]
    - name: "Active"
      statuses: [active]
    - name: "Done"
      statuses: [done, canceled]
```

Lanes use workflow-specific ordering. Inbox shows the oldest tasks first, Backlog and Todo sort by priority and then age, Active shows the stalest activity first, and Done shows the most recently completed or canceled tasks first. Custom lanes that combine statuses from different workflow stages preserve the active task-list order.

Customize lane names, order, and grouping by editing this list. Each fixed status must appear exactly once. Aven rejects empty columns, unknown statuses, duplicates, and incomplete mappings so the board cannot hide tasks accidentally.

The first status in each lane is its movement destination. For example, moving a task into the default Done lane sets its status to `done`. Choosing the lane a task already occupies preserves its existing status, including `canceled` within Done.

## TUI keys

`tui.keys` changes the keys of built-in TUI commands. Each entry maps a key to a
command name, or to `none` to unbind the key:

```yaml
tui:
  keys:
    g j: scope-project
    g p: none
    J: move-down
    ";": command
```

To find a command name, press `:` in the TUI and search. Write the name shown
there without the leading colon. Aliases are not accepted. Commands without a
default key, such as `theme`, can be given one.

Keys are written as in [custom command keybindings](/custom-commands/#keybindings):
case-sensitive, with spaces between the keys of a sequence. `Esc` and `?` are
reserved. Quote keys that YAML treats as punctuation, such as `":"`, `"["`, and
`"!"`.

- An entry changes only the key it names. The command keeps its other keys, and
  several entries can name the same command. To move a command, bind the new key
  and set the old one to `none`.
- Binding a key takes it from the built-in command that has it, in the views
  where the new command is available. Binding `g` replaces every default
  sequence that starts with `g`, and binding `d j` replaces the default `d`.
- `none` applies in task lists and in detail. `g: none` unbinds every default
  `g` sequence. Add `g j: scope-project` to leave `g j` as the only one. The
  order of the entries does not matter.
- If two entries bind commands to keys where one starts the other, such as `g`
  and `g j`, the shorter one is ignored.
- A command with no key still runs from the `:` palette. If you unbind `:`, give
  `command` another key first.
- A [custom command](/custom-commands/) keeps its key when an entry wants the
  same one.

Hints, help, and the palette show the keys in effect. An entry with an unknown
command or an invalid key is ignored, and the TUI lists the ignored entries at
startup. Restart the TUI after editing.

Keys inside text fields, dialogs, pickers, the composer, and triage and conflict
review cannot be changed.

## Desktop keys

`desktop.keys` changes the shortcuts of Aven Desktop. Each entry maps a key to a
command name, or to `none` to unbind the key:

```yaml
desktop:
  keys:
    g j: scope-project
    g p: none
    cmd-shift-t: toggle-theme
    "!": none
```

The app applies changes when you save the file, without a restart. Removing an
entry restores the default.

Write a key as `cmd-shift-p`, `ctrl-1`, `alt-x`, `f2`, or `x`:

- The modifiers are `cmd`, `ctrl`, `alt`, and `shift`.
- The named keys are `enter`, `escape`, `tab`, `space`, `backspace`, `delete`,
  `insert`, `home`, `end`, `pageup`, `pagedown`, `up`, `down`, `left`, `right`,
  and `f1` through `f24`.
- Put spaces between the keys of a sequence, as in `g p`.
- An uppercase letter means Shift: `t D` and `t shift-d` are the same key.
- Write a symbol as itself, such as `@` rather than `shift-2`.
- Quote keys that start with punctuation YAML uses, such as `"!"`, `":"`, `"["`,
  and `">"`.

Entries follow these rules:

- An entry changes only the key it names. The command keeps its other keys, and
  several entries can name the same command. To move a command, bind the new key
  and set the old one to `none`.
- Binding a key takes it from the command that has it by default. Binding `g`
  replaces every default sequence that starts with `g`, and binding `d j`
  replaces the default `d`.
- `none` also unbinds the sequences a key starts. `g: none` together with
  `g j: scope-project` leaves `g j` as the only `g` key. The order of the entries
  does not matter.
- If two entries bind commands to keys where one starts the other, such as `g`
  and `g j`, the shorter one is ignored.
- On Linux, entries with `cmd` are skipped, so one file can serve both systems.

Buttons, tooltips, menus, and the palette show your key first. The help lists
every key of a command. Most commands without a key can still be run from the
command palette.

The app ignores an entry with an unknown command, an invalid key, or a key that
cannot be changed, and lists ignored entries in one message. These keys
cannot be changed:

- Quit, close window, and full screen, and on macOS also hide and minimize.
- Keys inside text fields, dialogs, menus, Add Task, the launcher, and reviews. A
  command bound to such a key works in the task list only.

### Default Desktop keys

On keyboard layouts where digits need Shift, such as French AZERTY, `ctrl-1`
through `ctrl-9` may not work on Linux. Bind the views to other keys there, for
example `alt-q: view-queue`.

#### General

| Command | Action | macOS | Linux |
| --- | --- | --- | --- |
| `add-task` | New task | `cmd-n`, `a` | `ctrl-n`, `a` |
| `add-epic` | New epic | none | none |
| `search` | Search | `cmd-f`, `/` | `ctrl-f`, `/` |
| `command` | Command palette | `cmd-k`, `:` | `ctrl-k`, `:` |
| `help` | Keyboard shortcuts | `?` | `f1`, `?` |
| `settings` | Settings | `cmd-,` | `ctrl-,` |
| `undo` | Undo | `cmd-z`, `u` | `ctrl-z`, `u` |
| `toast-action` | Run the action of the message on screen | `cmd-enter` | `ctrl-enter` |
| `sync-now` | Sync now | `cmd-r`, `S` | `ctrl-r`, `S` |
| `sync` | Open sync | none | none |
| `triage` | Review tasks | none | none |
| `toggle-theme` | Switch between light and dark | none | none |
| `toggle-sidebar` | Show or hide the sidebar | `cmd-b`, `g b` | `ctrl-b`, `g b` |
| `toggle-inspector` | Show or hide the inspector | `cmd-i`, `g d` | `ctrl-i`, `g d` |

#### Move around

| Command | Action | macOS | Linux |
| --- | --- | --- | --- |
| `move-down` | Next task | `j`, `down`, `]` | `j`, `down`, `]` |
| `move-up` | Previous task | `k`, `up`, `[` | `k`, `up`, `[` |
| `first` | Top of the list | `g g` | `g g` |
| `detail` | Expand the task | `enter` | `enter` |
| `close` | Close or go back | `escape` | `escape` |
| `scope-project` | Choose a project | `cmd-p`, `g p` | `ctrl-p`, `g p` |
| `scope-all` | All projects | `g a` | `g a` |
| `workspace-switch` | Choose a workspace | `g w` | `g w` |
| `go-to-blocker` | Jump to the blocker | `g B` | `g B` |
| `go-to-epic` | Jump to the epic | `g e` | `g e` |
| `focus-epic-tasks` | Focus the tasks of an epic | `c` | `c` |

#### Views and filters

| Command | Action | macOS | Linux |
| --- | --- | --- | --- |
| `view-queue` | Queue | `cmd-1`, `v q` | `ctrl-1`, `v q` |
| `view-ready` | Ready | `cmd-2`, `v y` | `ctrl-2`, `v y` |
| `view-inbox` | Inbox | `cmd-3`, `v i` | `ctrl-3`, `v i` |
| `view-upcoming` | Upcoming | `cmd-4`, `v p` | `ctrl-4`, `v p` |
| `view-overdue` | Overdue | `cmd-5`, `v x` | `ctrl-5`, `v x` |
| `view-blocked` | Blocked | `cmd-6`, `v k` | `ctrl-6`, `v k` |
| `view-epics` | Epics | `cmd-7`, `v e` | `ctrl-7`, `v e` |
| `view-recurring` | Recurring tasks | `cmd-8`, `v u` | `ctrl-8`, `v u` |
| `view-done` | Done | `cmd-9`, `v d` | `ctrl-9`, `v d` |
| `view-open` | Open | `v o` | `v o` |
| `view-backlog` | Backlog | `v b` | `v b` |
| `view-todo` | Todo | `v t` | `v t` |
| `view-active` | Active | `v a` | `v a` |
| `view-recent` | Recent actions | `v r` | `v r` |
| `view-conflicts` | Conflicts | `v c` | `v c` |
| `view-search` | Search results | `v s` | `v s` |
| `layout-toggle` | List or columns | `v l` | `v l` |
| `group-picker` | Group | `v g` | `v g` |
| `order-picker` | Order | `o` | `o` |
| `filter-picker` | Filter | `cmd-shift-f` | `ctrl-shift-f` |
| `filter-label` | Filter by label | `f l` | `f l` |
| `filter-priority` | Filter by priority | `f p` | `f p` |
| `filter-metadata` | Filter by metadata | `f m` | `f m` |
| `filter-deleted` | Show or hide deleted tasks | `f x` | `f x` |
| `filter-recurring-lifecycle` | Switch between recurring states | `f r` | `f r` |
| `filter-clear` | Clear filters | `f c` | `f c` |

#### Change tasks

| Command | Action | macOS | Linux |
| --- | --- | --- | --- |
| `toggle-done` | Mark done | `cmd-d`, `d` | `ctrl-d`, `d` |
| `toggle-canceled` | Mark canceled | `x` | `x` |
| `status-picker` | Choose a status | `s` | `s` |
| `status-inbox` | Set Inbox | `t i` | `t i` |
| `status-backlog` | Set Backlog | `t b` | `t b` |
| `status-todo` | Set Todo | `t t` | `t t` |
| `status-active` | Set Active | `t a` | `t a` |
| `status-done` | Set Done | `t d` | `t d` |
| `status-canceled` | Set Canceled | `t x` | `t x` |
| `move-column-left` | Move to the previous lane | `<` | `<` |
| `move-column-right` | Move to the next lane | `>` | `>` |
| `edit-title` | Edit the title | `e t` | `f2`, `e t` |
| `edit-description` | Edit the description | `e d` | `e d` |
| `edit-project` | Move to a project | `cmd-shift-p`, `e j` | `ctrl-shift-p`, `e j` |
| `edit-priority` | Choose a priority | `!`, `e p` | `!`, `e p` |
| `edit-availability` | Edit availability | `e a` | `e a` |
| `edit-due` | Edit the due date | `e u` | `e u` |
| `edit-labels` | Edit labels | `e l` | `e l` |
| `edit-metadata` | Edit metadata | `e m` | `e m` |
| `add-note` | Add a note | `n` | `n` |
| `paste-image` | Paste an image | `cmd-v` | `ctrl-v` |
| `add-dependency` | Add a blocker | `t B` | `t B` |
| `remove-dependency` | Remove a blocker | `t U` | `t U` |
| `add-related` | Add a related task | `t l` | `t l` |
| `add-to-epic` | Add to an epic | `t c` | `t c` |
| `delete` | Delete | `cmd-backspace`, `t D` | `delete`, `t D` |
| `restore` | Restore | `t R` | `t R` |

#### Mark, copy and share

| Command | Action | macOS | Linux |
| --- | --- | --- | --- |
| `toggle-mark` | Mark or unmark | `space` | `space` |
| `extend-marks-down` | Mark and move down | `J` | `J` |
| `extend-marks-up` | Mark and move up | `K` | `K` |
| `toggle-mark-all` | Mark all visible tasks | `t V` | `t V` |
| `clear-marks` | Clear marks | `t C` | `t C` |
| `copy-ref` | Copy the ref | `y r` | `y r` |
| `copy-id` | Copy the ID | `y i` | `y i` |
| `copy-title` | Copy the title | `y t` | `y t` |
| `copy-description` | Copy the description | `y d` | `y d` |
| `copy-text` | Copy the title and description | `y a` | `y a` |
| `copy-notes` | Copy the notes | `y n` | `y n` |
| `copy-markdown` | Copy the task as Markdown | `y m` | `y m` |
| `create-gist` | Publish as a secret gist | `t g` | `t g` |

## Custom TUI commands

`tui.commands` adds trusted local programs to the TUI command palette. Commands
receive versioned task and workspace context as JSON through standard input or a
protected terminal-mode context file. They can stay in Aven, refresh application
state, or request orderly shutdown after successful completion.

See [Custom TUI commands](/custom-commands/) for the full configuration schema,
JSON input contract, execution modes, tmux example, troubleshooting, and
security guidance.

## Agent task intake

Natural-language task intake can call an external agent command. Include `{prompt}` in an argument to pass the generated prompt there. When no argument contains `{prompt}`, aven writes the prompt to the command's standard input. Custom system prompts can use `{input}`, `{priorities}`, `{selected_project}`, `{inferred_project}`, `{projects}`, `{labels}`, and `{images}`. A non-empty selected project is authoritative, while the inferred project comes from current-directory routing or the desktop launcher's project hint.

```yaml
agent:
  task_intake:
    command: "claude"
    args: ["-p", "--no-session-persistence", "--bare", "{prompt}"]
    timeout_seconds: 45
```

Images submitted from the desktop launcher are written to a private temporary directory for the duration of the command and removed afterwards. `{images}` lists their file paths, one per line, and the default prompt includes it. `image_args` are placed before `args` when a submission has images: once, with `{image_dir}` replaced by the directory, or once per image when an argument contains `{image}`. Aven refuses an image submission when neither `image_args` nor a prompt containing `{images}` can deliver it. Claude reads the listed files once their directory is allowed:

```yaml
agent:
  task_intake:
    command: "claude"
    image_args: ["--add-dir", "{image_dir}"]
```

[Pi](https://pi.dev) accepts the task-intake prompt through standard input in print mode. This configuration uses Pi's configured default provider and model:

```yaml
agent:
  task_intake:
    command: "pi"
    args:
      - --print
      - --no-session
      - --no-tools
      - --no-extensions
      - --no-skills
      - --no-prompt-templates
      - --no-context-files
      - --no-approve
    timeout_seconds: 300
```

The isolation flags keep task intake independent of project resources and prevent it from creating sessions or invoking tools. Add `--provider` and `--model` arguments when task intake should use a specific authenticated model.

:::tip[Benchmark: OpenAI models]
`--provider openai-codex --model gpt-6.1-sol --thinking low` performed best among OpenAI models in our intake benchmark. It chose the correct project, priority, and existing labels on every run, with a median latency of about three seconds. Higher thinking levels added latency without improving accuracy. `gpt-6-luna` was slightly faster but sometimes invented labels, which makes Aven reject the task.
:::

## Environment overrides

Useful environment overrides include:

| Variable | Purpose |
| --- | --- |
| `AVEN_CONFIG_DIR` | Config directory containing `config.yaml` |
| `AVEN_DB` | SQLite database path |
| `AVEN_NO_UPDATE_CHECK` | Disable automatic update checks and TUI notifications when set to `1`, `true`, or `yes` |
