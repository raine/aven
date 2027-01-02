---
title: Work with agents
description: Connect coding agents and other AI integrations to Aven.
---

Aven gives AI agents access to the same local task system you use in the TUI.
Coding agents can inspect project context, find ready or blocked work, create and
edit tasks, manage status, schedules, and relationships, and leave durable
handoff notes. Chat integrations can turn messages or transcripts into tasks
through the CLI and sync them to your other devices.

## Install the aven skill

```sh
aven skill install
```

`aven skill install` writes the bundled skill to every detected coding-agent skill directory. Detection checks Claude Code, OpenCode, Codex, and Pi user directories, plus matching agent config directories in the current workspace.

Use `--agent` to choose explicit targets:

```sh
aven skill install --agent claude
aven skill install --agent opencode
aven skill install --agent codex
aven skill install --agent pi
```

The user skill locations are:

- Claude Code: `~/.claude/skills/aven/SKILL.md`
- OpenCode: `~/.config/opencode/skills/aven/SKILL.md`
- Codex: `~/.codex/skills/aven/SKILL.md`
- Pi: `~/.pi/agent/skills/aven/SKILL.md`

Explicit targets are installed even when the agent directory is absent. The command reports a clear error when no supported agent is detected and no target is provided.

## Set up automatic priming

Run `aven prime` automatically when an agent session starts so its output is
available to the agent from the first model turn.

### Claude Code

Add a `SessionStart` hook to `~/.claude/settings.json`:

```json
{
  "hooks": {
    "SessionStart": [
      {
        "matcher": "",
        "hooks": [
          {
            "type": "command",
            "command": "aven prime"
          }
        ]
      }
    ]
  }
}
```

### Codex

Add this hook to `~/.codex/hooks.json` for all projects, or to
`.codex/hooks.json` in a single repository. If you already have
`SessionStart` hooks, append the matcher object to the existing array.

```json
{
  "hooks": {
    "SessionStart": [
      {
        "matcher": "startup|resume|clear",
        "hooks": [
          {
            "type": "command",
            "command": "aven prime",
            "additionalContextLimit": 8192
          }
        ]
      }
    ]
  }
}
```

Open Codex in the repository and use `/hooks` to review and trust
`aven prime`. Start a new session to load the primer. Codex also refreshes
it when you resume or clear a session.

Codex reads the command's standard output as context. `aven prime` lists up to
30 non-backlog open issues by default and summarizes backlog items as a count;
pass `--limit` (for example `aven prime --limit 15`) if you want a tighter cap.

### Pi

[Pi](https://pi.dev) extensions in `~/.pi/agent/extensions/` apply globally.
Create the directory, then add `~/.pi/agent/extensions/aven-prime.ts`:

```sh
mkdir -p ~/.pi/agent/extensions
```

```typescript
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

export default function (pi: ExtensionAPI) {
  let primeOutput: string | undefined;
  let delivered = false;

  pi.on("session_start", async (event, ctx) => {
    if (event.reason === "reload") return;

    primeOutput = undefined;
    delivered = false;

    const result = await pi.exec("aven", ["prime"], {
      cwd: ctx.cwd,
      timeout: 30_000,
    });

    if (result.code !== 0) {
      ctx.ui.notify(
        `aven prime failed: ${result.stderr.trim() || `exit code ${result.code}`}`,
        "error",
      );
      return;
    }

    primeOutput = result.stdout.trim();
  });

  pi.on("before_agent_start", async () => {
    if (delivered || !primeOutput) return;

    delivered = true;

    return {
      message: {
        customType: "aven-prime",
        content: primeOutput,
        display: false,
      },
    };
  });
}
```

The extension uses two lifecycle events because they serve different purposes.
`session_start` runs `aven prime` once in the session working directory and
caches its output. `before_agent_start` is the point where Pi accepts context
for a model turn, so it injects the cached output as a hidden message on the
first turn only. Reload events are skipped to avoid injecting a second copy into
the same session.

Pi profiles can share the same extension source. For a profile rooted at
`~/.pi-epic`, link its extension directory to the default profile:

```sh
mkdir -p ~/.pi-epic/agent
ln -s ~/.pi/agent/extensions ~/.pi-epic/agent/extensions
```

Both profiles then discover `aven-prime.ts` through their global extension
directory. Run `/reload` in an open Pi session after editing the extension.

Other agent environments can use the same pattern: run `aven prime` at session
start and include its output in the agent context.

## Project context

aven infers the active workspace and project from the current directory. Start an agent from a repository directory and automatic priming loads the matching project context.

Use [Configuration](/configuration/) when directory names, workspace routes, or project path mappings need to be explicit. Use `aven doctor` from the same directory to inspect the active database, workspace, project, and routing decisions.

## Work on tasks with coding agents

A typical workflow looks like this:

1. Capture or triage work in aven.
2. Start your agent from the repository directory.
3. Let the startup hook load aven context.
4. Ask the agent to work on a specific ref, or to choose ready work.
5. Review the code change and the task note the agent leaves behind.

Example prompts:

```txt
Work on APP-7KQ9. Use aven for status and handoff notes.
```

```txt
Pick a ready docs task and complete it.
```

## Durable handoff

Descriptions hold the main task context: problem statement, scope, acceptance criteria, and links.

Notes hold durable handoff context: implementation decisions, blockers, partial progress, and review findings. Agent notes survive chat sessions, branch switches, worktrees, and machine restarts.

:::caution[Protect durable context]
Keep secrets out of titles, descriptions, labels, projects, notes, and logs.
:::

## Skill or prime?

Use the installed skill and priming for different levels of commitment:

| Setup | What the agent receives | Choose it when |
| --- | --- | --- |
| Installed skill | Reusable aven instructions loaded on demand | You want the agent to know how to find tasks, update status, and leave handoff context when the request calls for task management, without adding open-task context to every session. |
| `aven prime` | Live active, ready, and blocked work plus conventions for the current project, with a pointer to `aven skill` | You want the agent to see current task context as part of session startup. |
| Both | On-demand aven CLI guidance everywhere, and live task context in selected sessions | Recommended when aven is part of your workflow: agents load CLI usage only when needed and still see open work up front in tracked repositories. |

`aven prime` does not repeat the full skill text; it points the agent to
`aven skill` for CLI usage. A common setup is to install the skill globally,
then add a project-local `aven prime` hook only in repositories tracked in aven.
That keeps agents aware of aven everywhere and gives them compact open-task
context where it is useful.

## What prime includes

`aven prime` is the live project snapshot for agents. It starts with a pointer
to `aven skill`, summarizes local conventions, and lists up to 30 non-backlog
open issues for the inferred project (configurable with `--limit`).

The listed open work is grouped by pickability:

| Group   | Meaning                                                  |
| ------- | -------------------------------------------------------- |
| Active  | Work already in progress                                 |
| Ready   | Open `todo` and `inbox` work with dependencies resolved  |
| Blocked | Open `todo` and `inbox` work with unresolved blockers    |

`backlog` items are counted in the summary rather than listed individually, so
large backlogs do not crowd out active and ready work.

```txt
Run `aven skill` for CLI usage.

## Local Conventions

Project: aven
Open issue sample: 5
Use sentence case for task titles: capitalize the first word and proper nouns, not every significant word.
Common statuses: active=2, inbox=3.
Common labels: keybindings=1, ux=1.

## Open Issues

Summary: total=5 active=2 ready=3 blocked=0
Top blockers: none.

### Active
AVN-RQ4N status=active title="Investigate task dependencies or epics"
AVN-F74G status=active title="Add full mouse support to the tui"

### Ready
AVN-Z55V status=inbox priority=high title="Add due dates or scheduling"
AVN-CDEQ status=inbox title="Documentation site"
AVN-12YM status=inbox labels=keybindings,ux title="Resolve Ctrl+P keybinding conflict"

### Blocked
(none)
```

## The aven skill

```sh
aven skill
```

`aven skill` emits the reusable agent-facing guidance for operating aven. It teaches agents how to use refs, inspect tasks, update status, create follow-up work, leave notes, handle long Markdown, and avoid unsafe task mutations.

The separate command is useful for debugging or custom agent integrations.

The source guidance lives in [`src/skill.md`](https://github.com/raine/aven/blob/main/src/skill.md).

## Connect MCP clients

Claude Desktop, ChatGPT, and other MCP clients can work with your tasks through
`aven mcp`. See [MCP server](/mcp/).

## Connect chat integrations

OpenClaw and similar AI assistants can turn chat messages or voice notes into
Aven tasks. This is useful for recording ideas as they come up, especially when
you're on the go.

Include the output of `aven skill` in the agent's instructions, then have it call
`aven add` with an explicit workspace and project. If the agent runs on another
machine, `aven sync` shares the created tasks with your other devices.

<div class="telegram-voice-demo">
  <figure class="telegram-voice-demo-light">
    <img
      src="/telegram-voice-task-light.webp"
      alt="Telegram voice message transcribed into an Aven task"
      width="1179"
      height="1585"
      loading="lazy"
    />
  </figure>
  <figure class="telegram-voice-demo-dark">
    <img
      src="/telegram-voice-task-dark.webp"
      alt="Telegram voice message transcribed into an Aven task"
      width="1179"
      height="1585"
      loading="lazy"
    />
  </figure>
</div>

<p class="media-caption">A Telegram voice message is transcribed into a project-scoped Aven task.</p>
