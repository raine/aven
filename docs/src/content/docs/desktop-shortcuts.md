---
title: Desktop shortcuts
description: Every default keyboard shortcut in Aven Desktop for macOS and Linux.
---

Press `?` in Aven Desktop to see the shortcuts in effect. This page lists the
defaults. Press the keys of `cmd-p` together, and the keys of `g p` one after the
other. An uppercase letter means Shift.

To change a shortcut, use the name in the Command column with
[`desktop.keys`](/configuration/#desktop-keys) in `config.yaml`.

On keyboard layouts where digits need Shift, such as French AZERTY, `ctrl-1`
through `ctrl-9` may not work on Linux. Bind the views to other keys there, for
example `alt-q: view-queue`.

## General

| Action | macOS | Linux | Command |
| --- | --- | --- | --- |
| New task | `cmd-n`, `a` | `ctrl-n`, `a` | `add-task` |
| New epic | none | none | `add-epic` |
| Search | `cmd-f`, `/` | `ctrl-f`, `/` | `search` |
| Command palette | `cmd-k`, `:` | `ctrl-k`, `:` | `command` |
| Keyboard shortcuts | `?` | `f1`, `?` | `help` |
| Settings | `cmd-,` | `ctrl-,` | `settings` |
| Undo | `cmd-z`, `u` | `ctrl-z`, `u` | `undo` |
| Run the action of the message on screen | `cmd-enter` | `ctrl-enter` | `toast-action` |
| Sync now | `cmd-r`, `S` | `ctrl-r`, `S` | `sync-now` |
| Open sync | none | none | `sync` |
| Review tasks | none | none | `triage` |
| Switch between light and dark | none | none | `toggle-theme` |
| Show or hide the sidebar | `cmd-b`, `g b` | `ctrl-b`, `g b` | `toggle-sidebar` |
| Show or hide the inspector | `cmd-i`, `g d` | `ctrl-i`, `g d` | `toggle-inspector` |

## Move around

| Action | macOS | Linux | Command |
| --- | --- | --- | --- |
| Next task | `j`, `down`, `]` | `j`, `down`, `]` | `move-down` |
| Previous task | `k`, `up`, `[` | `k`, `up`, `[` | `move-up` |
| Top of the list | `g g` | `g g` | `first` |
| Expand the task | `enter` | `enter` | `detail` |
| Close or go back | `escape` | `escape` | `close` |
| Choose a project | `cmd-p`, `g p` | `ctrl-p`, `g p` | `scope-project` |
| All projects | `g a` | `g a` | `scope-all` |
| Choose a workspace | `g w` | `g w` | `workspace-switch` |
| Jump to the blocker | `g B` | `g B` | `go-to-blocker` |
| Jump to the epic | `g e` | `g e` | `go-to-epic` |
| Focus the tasks of an epic | `c` | `c` | `focus-epic-tasks` |

## Views and filters

| Action | macOS | Linux | Command |
| --- | --- | --- | --- |
| Queue | `cmd-1`, `v q` | `ctrl-1`, `v q` | `view-queue` |
| Ready | `cmd-2`, `v y` | `ctrl-2`, `v y` | `view-ready` |
| Inbox | `cmd-3`, `v i` | `ctrl-3`, `v i` | `view-inbox` |
| Upcoming | `cmd-4`, `v p` | `ctrl-4`, `v p` | `view-upcoming` |
| Overdue | `cmd-5`, `v x` | `ctrl-5`, `v x` | `view-overdue` |
| Blocked | `cmd-6`, `v k` | `ctrl-6`, `v k` | `view-blocked` |
| Epics | `cmd-7`, `v e` | `ctrl-7`, `v e` | `view-epics` |
| Recurring tasks | `cmd-8`, `v u` | `ctrl-8`, `v u` | `view-recurring` |
| Done | `cmd-9`, `v d` | `ctrl-9`, `v d` | `view-done` |
| Open | `v o` | `v o` | `view-open` |
| Backlog | `v b` | `v b` | `view-backlog` |
| Todo | `v t` | `v t` | `view-todo` |
| Active | `v a` | `v a` | `view-active` |
| Recent actions | `v r` | `v r` | `view-recent` |
| Conflicts | `v c` | `v c` | `view-conflicts` |
| Search results | `v s` | `v s` | `view-search` |
| List or columns | `v l` | `v l` | `layout-toggle` |
| Group | `v g` | `v g` | `group-picker` |
| Order | `o` | `o` | `order-picker` |
| Filter | `cmd-shift-f` | `ctrl-shift-f` | `filter-picker` |
| Filter by label | `f l` | `f l` | `filter-label` |
| Filter by priority | `f p` | `f p` | `filter-priority` |
| Filter by metadata | `f m` | `f m` | `filter-metadata` |
| Show or hide deleted tasks | `f x` | `f x` | `filter-deleted` |
| Switch between recurring states | `f r` | `f r` | `filter-recurring-lifecycle` |
| Clear filters | `f c` | `f c` | `filter-clear` |

## Change tasks

| Action | macOS | Linux | Command |
| --- | --- | --- | --- |
| Mark done | `cmd-d`, `d` | `ctrl-d`, `d` | `toggle-done` |
| Mark canceled | `x` | `x` | `toggle-canceled` |
| Choose a status | `s` | `s` | `status-picker` |
| Set Inbox | `t i` | `t i` | `status-inbox` |
| Set Backlog | `t b` | `t b` | `status-backlog` |
| Set Todo | `t t` | `t t` | `status-todo` |
| Set Active | `t a` | `t a` | `status-active` |
| Set Done | `t d` | `t d` | `status-done` |
| Set Canceled | `t x` | `t x` | `status-canceled` |
| Move to the previous lane | `<` | `<` | `move-column-left` |
| Move to the next lane | `>` | `>` | `move-column-right` |
| Edit the title | `e t` | `f2`, `e t` | `edit-title` |
| Edit the description | `e d` | `e d` | `edit-description` |
| Move to a project | `cmd-shift-p`, `e j` | `ctrl-shift-p`, `e j` | `edit-project` |
| Choose a priority | `!`, `e p` | `!`, `e p` | `edit-priority` |
| Edit availability | `e a` | `e a` | `edit-availability` |
| Edit the due date | `e u` | `e u` | `edit-due` |
| Edit labels | `e l` | `e l` | `edit-labels` |
| Edit metadata | `e m` | `e m` | `edit-metadata` |
| Add a note | `n` | `n` | `add-note` |
| Paste an image | `cmd-v` | `ctrl-v` | `paste-image` |
| Add a blocker | `t B` | `t B` | `add-dependency` |
| Remove a blocker | `t U` | `t U` | `remove-dependency` |
| Add a related task | `t l` | `t l` | `add-related` |
| Add to an epic | `t c` | `t c` | `add-to-epic` |
| Delete | `cmd-backspace`, `t D` | `delete`, `t D` | `delete` |
| Restore | `t R` | `t R` | `restore` |

## Mark, copy and share

| Action | macOS | Linux | Command |
| --- | --- | --- | --- |
| Mark or unmark | `space` | `space` | `toggle-mark` |
| Mark and move down | `J` | `J` | `extend-marks-down` |
| Mark and move up | `K` | `K` | `extend-marks-up` |
| Mark all visible tasks | `t V` | `t V` | `toggle-mark-all` |
| Clear marks | `t C` | `t C` | `clear-marks` |
| Copy the ref and title | `cmd-c` | `ctrl-c` | `copy-task` |
| Copy the ref | `y r` | `y r` | `copy-ref` |
| Copy the ID | `y i` | `y i` | `copy-id` |
| Copy the title | `y t` | `y t` | `copy-title` |
| Copy the description | `y d` | `y d` | `copy-description` |
| Copy the title and description | `y a` | `y a` | `copy-text` |
| Copy the notes | `y n` | `y n` | `copy-notes` |
| Copy the task as Markdown | `y m` | `y m` | `copy-markdown` |
| Publish as a secret gist | `t g` | `t g` | `create-gist` |
