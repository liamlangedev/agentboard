# Architecture

```
 you ──► agentboard-gui (egui)      Hermes ──► agentboard CLI (+ skill)
              │                                     │
              └──────────────► agentboard-core ◄────┘          (one rules implementation)
                                   │   │   │
                     SQLite (WAL)  │   │   └─ git (argv, hooks/fsmonitor disabled on host calls)
                                   │   └───── tmux -L agentboard  ──►  agentboard runner <run>
                                   │                                     └─ bwrap … pi (interactive TUI)
                                   └───────── run dir: input/ output/ artifacts/ pi-agent/ sessions/
```

## Crates

| crate | role |
|---|---|
| `agentboard-core` | data model, SQLite schema + migrations, transition rules, approvals, runs (start/reconcile/stop), cage plan + preflight, report ingest, git, tmux, terminal, review, overview, export, doctor |
| `agentboard-cli` | binary `agentboard`: human text + `--json`, stable exit codes; hidden `runner` subcommand executed inside tmux |
| `agentboard-gui` | binary `agentboard-gui`: projects, board, task, agents, settings views |
| `pi-extension/agentboard.ts` | Pi extension loaded only in AgentBoard runs (`pi -ne -e …`): `agentboard_report` tool + lifecycle signals |
| `hermes-skill/agentboard` | behaviour rules for Hermes (not a security mechanism) |

The GUI and the CLI never implement rules themselves; both call `Board` methods. The GUI acts as actor `user@gui`; the CLI's actor is `user` in an interactive terminal, `script` otherwise, or whatever `--actor`/`AGENTBOARD_ACTOR` declares (`hermes`).

## Data model (SQLite)

`projects`, `repositories` (registered git repos), `work_folders`, `decisions` (open/decided/superseded), `tasks` (+ `task_deps`), `runs`, `reports`, `start_requests`, `events` (audit log of every mutation and every technical event). Schema version in `PRAGMA user_version`; migrations are append-only. A newer schema than the binary knows is refused.

Concurrency: WAL, `busy_timeout` 10 s, writes in `BEGIN IMMEDIATE` transactions, optimistic `version` checks for edits, conditional updates (`… WHERE status = old`) for transitions, and a partial unique index guaranteeing **at most one possibly-live run per task** (`starting`, `running`, `waiting_for_user`, `unknown`).

## Status model

Task status (business): `backlog → ready → in_progress → review → done`, plus `blocked`.
Standard transitions: backlog→ready, ready→in_progress, in_progress→review, in_progress→blocked, blocked→ready|in_progress, review→in_progress, review→done.

- `→ review` requires a valid structured **final report** (agent or user). Missing evidence is listed.
- `→ done` only through `approve_done`: human actor, task in review, no active run, every open evidence issue explicitly acknowledged (recorded in the history), integration state noted (never implied).
- Any other transition is an override: human actor only, documented reason, recorded.
- Starting a run moves `ready → in_progress`; a failed start moves it back. Runs never move tasks to review or done.

Run status (technical): `starting, running, waiting_for_user, exited, failed, interrupted, unknown`.

- `waiting_for_user` only from explicit Pi signals (`agent_settled`, `ui_prompt_start`) delivered by the extension; silence changes nothing.
- `exited` = exit code 0 = process success only.
- Process identity = (boot id, pid, start time from `/proc/<pid>/stat`). A bare PID is never trusted.
- `reconcile()` (GUI start, every 5 s while runs are active, most CLI reads): runner verifiably alive → fine; runner gone + Pi gone → `interrupted`; runner gone but Pi alive → `unknown`; reboot → `interrupted`; not enough information → `unknown`. Nothing is ever restarted.
- "Last activity" is `last_event_at`: the time of the last recorded event, never an estimate.

## Runs

1. Preview (read-only): status, dependencies, base commit, uncommitted changes in the original checkout (shown, never copied), branch/worktree names, full cage plan, blockers.
2. Approval: a human confirmation of the displayed preview, in the GUI or on the controlling terminal (see `security.md`). Non-human actors can only create a **start request**; the user approves it the same way.
3. Reservation in one transaction (run row `starting` + task `in_progress`).
4. Worktree `…/worktrees/<project>/<task>/<run>` on new branch `ab/<run>/<task>` from the documented base commit. Existing branches/paths are never reused.
5. Run dir: `input/brief.md` (task, decisions, rules), curated `pi-agent/settings.json` (no packages/extensions), `output/`, `artifacts/`, `sessions/`.
6. Cage preflight (fail-closed), then `tmux -L agentboard new-session … agentboard runner <run>`.
7. Runner: claims the run (CAS), re-runs the preflight, starts Pi interactively, ingests reports/events every second, records the exit and its cause, leaves the pane open for reading (`remain-on-exit`).

## Reports

Pi calls the `agentboard_report` tool (extension); the extension writes `output/reports/<ts>-<rand>.json` atomically (tmp + rename) and appends lifecycle events to `output/events.jsonl`. The host validates everything: schema, run/task ids, size caps, list limits; files opened with `O_NOFOLLOW` and their real path verified (no symlink tricks); invalid reports are stored as rejected with the reason. Nothing in a report is ever executed.

## Decisions and library choices

| choice | why |
|---|---|
| egui/eframe 0.31 (glow, x11 only) | native, small, no web stack; immediate-mode fits a frequently changing board. Pinned to a version whose API was verified while building. |
| rusqlite 0.34 with bundled SQLite | no system SQLite needed, WAL + `VACUUM INTO` available |
| tmux with a dedicated socket (`-L agentboard`) | sessions survive GUI restarts; you attach from any terminal; never touches your own tmux sessions |
| Pi in its normal interactive TUI (not RPC) | you must be able to steer Pi directly; RPC would replace the terminal. Structured state comes from our own Pi extension instead. |
| `PI_CODING_AGENT_DIR` = curated per-run dir | Pi loads none of your installed extensions/packages; only `models.json` (provider config incl. API key) is mounted read-only |
| bubblewrap | available, unprivileged user namespaces work on this machine (Ubuntu ships an AppArmor profile for bwrap); no daemon |
| git through argv with `core.hooksPath=/dev/null` and `core.fsmonitor=false` on host calls | the agent controls worktree contents; host-side git must not execute anything from them |
| `git merge-tree --write-tree` for conflict checks | read-only dry run, does not touch any checkout |
| GUI colors/font from `~/.config/alacritty/alacritty.toml` | board and agent terminals look alike; falls back to Gruvbox dark |

## Deviations from the specification

- The run status list was not extended; a separate `start_requests` table models "start requested, waiting for approval".
- The merge itself is manual (git); the board shows diff, merge dry-run and integration state. No merge button in v1.
- Hardware passthrough is not implemented (shown as such in every run's permissions).
