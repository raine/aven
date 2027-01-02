# Aven CLI Primer

`aven` is a local-first task manager. Use it to find and inspect work, maintain
task state, create follow-up tasks, and leave durable handoff context.

Do not create tasks unless the user asks or active agent instructions enable
automatic task creation.

## Basics

- Run commands from the repository whose tasks you want. Aven infers the
  workspace and project from the current directory.
- Use `aven doctor` when workspace, database, or project routing is unclear.
- Add `--workspace <name-or-key>` when a command must target another workspace.
- Let Aven infer the project unless the user specifies one or inference is
  incorrect.
- Run `aven <command> --help` for flags or operations not covered here.
- Status values are `inbox`, `backlog`, `todo`, `active`, `done`, and
  `canceled`.
- Priority values are `none`, `low`, `medium`, `high`, and `urgent`.
- Prefer human-readable output. Use `--json` for scripts and structured
  integrations.

## Task refs

- Use the refs printed by Aven, preferably qualified refs such as `APP-7KQ9`.
- The suffix identifies the task. The project prefix is display context, so it
  can change when the task changes projects or its project prefix is edited.
- Bare suffix refs work when unambiguous. If Aven reports `ambiguous-ref`, retry
  with a longer suffix.
- Task refs identify the user's local tasks. Keep them out of commit messages,
  PR descriptions, and external systems.

## Find and inspect work

```sh
aven list --ready
aven list --open --project app --label bug
aven list --blocked
aven list --upcoming
aven list --overdue
aven list --deleted
aven search --project app "auth bug"
aven context APP-7KQ9
aven show APP-7KQ9 --full
```

- `list` and `search` default to the project inferred from the current directory,
  or the whole workspace when no project matches. Use `--all-projects` (`-A`)
  for duplicate checks across projects or requests for "all my tasks".
  `--project <key-or-name>` selects a project explicitly; `scope: workspace` in
  config changes the default. Ref-based commands remain workspace-wide.
- Use `list --ready` when choosing work. It excludes blocked tasks and epics.
- Use `show <ref>` for a one-line status check.
- Use `context <ref>` before acting. It prints the full description, metadata,
  relations, and recent notes. When earlier notes are left out, it lists them
  one per line and ends with a `read=` command that prints their bodies in one
  call.
- Search includes done and canceled tasks. Add `--all` to search deleted tasks.
- List commands accept filters such as `--status`, `--priority`, `--label`,
  `--metadata`, and `--project`. Use `--limit` to bound large results.

## Update tasks and leave handoff context

```sh
aven edit APP-7KQ9 --status active
aven edit APP-7KQ9 --title "Clearer title" --priority medium
aven note APP-7KQ9 --stdin <<'EOF'
Implemented the parser and documented the remaining edge case.
EOF
aven edit APP-7KQ9 --status done
```

- Mark work `active` when starting it, leave blocked or unfinished work open and
  report the current state, and mark `done` only when the work is complete.
- Use `canceled` only when the user says the issue is no longer needed.
- Notes are append-style durable context for decisions, blockers, partial
  progress, and review findings. Keep scratch work elsewhere.
- Inspect dependency and conflict context before changing status or task order.
- `aven delete <ref>` soft-deletes a task. Recover it with
  `aven restore <ref>`.

## Create tasks

```sh
aven add "Fix conflict display" --status todo --priority high --label bug
aven add "Review migration plan" --metadata review-state=pending
aven add "Document retry behavior" --description-stdin <<'EOF'
Explain when retries are safe and add examples for each failure mode.

Acceptance criteria:
- The guide distinguishes transient and permanent failures.
- Every retry example is runnable.
EOF
```

- Plain tasks default to `inbox` with priority `none`; setting `medium`, `high`,
  or `urgent` with no explicit status defaults to `todo`.
- For unblocked `todo` tasks, priority maps to queue sections: `urgent` → Needs
  action, `high` → Focus, `medium` → Soon, and `low`/`none` → Later (deadlines,
  conflicts, and queue rules can override).
- Phrasing intent: "up next" / "do soon" → `--status todo --priority medium`;
  "do this next" / "top priority" → `--status todo --priority high`; "someday" /
  "later" → `--status backlog`; "add to my todo list" → `--status todo`.
  Preserve explicit status and priority choices; leave unspecified values at
  their defaults.
- Include enough context for a follow-up task to stand alone (rationale, scope,
  acceptance criteria, related tasks when established); do not invent missing
  details.
- Use `--description-stdin`, `--description-file`, `note --stdin`, or
  `note --file` for long Markdown instead of shell-escaping it.
- Capture and report the ref printed by `aven add`.
- Keep secrets out of titles, descriptions, labels, projects, metadata, notes,
  and logs.

## Relationships and scheduling

```sh
aven dep add APP-7KQ9 APP-7KQ0
aven related add APP-7KQ9 APP-7KQ0
aven related list APP-7KQ9
aven add "Improve onboarding" --epic
aven epic add APP-7KQ9 APP-7KQ0
aven edit APP-7KQ9 --available-at tomorrow
aven edit APP-7KQ9 --due "next monday"
```

- `dep add <blocked> <blocker>` expresses execution order.
- `related add <task> <other>` creates a symmetric context link (neither order
  nor containment). Use `related remove` to unlink.
- `epic add <child> <epic>` groups related work without blocking the child.
- `available_at` defers attention until a date/time; `due_on` is a deadline and
  does not hide the task. Inspect with `list --upcoming` and `list --overdue`.
- Set metadata with `--metadata key=value`, remove with `--remove-metadata key`,
  and filter with `--metadata key=value` or `--has-metadata key`.

## More commands

Run `aven <command> --help` for subcommands, flags, and examples:

- **Cross-workspace moves (`aven move`)**: preserves task IDs; the destination
  project must exist and linked tasks must move together.
- **Bulk edits (`aven bulk-update`)**: preview broad mutations with `--dry-run`
  first.
- **Safe long-text edits (`aven text`)**: use `text get` / `text diff` /
  `text set --if-sha256 HASH` to avoid overwriting concurrent edits.
- **Sync conflicts (`aven conflict`)**: inspect variants with `conflict show`
  and `conflict diff` before resolving; never resolve in bulk or assume the
  newest, local, or remote value is correct.
- **Recurring tasks (`aven recur`, `add --repeat`)**: use `RCR-...` series refs
  for recurrence commands (edits affect future occurrences) and ordinary task
  refs to complete projected occurrences with `edit <ref> --status done`.
- **Attachments (`aven attachment`)**: keeps image bytes outside descriptions;
  pass the exact attachment ID printed by `attachment add` or `attachment list`.
