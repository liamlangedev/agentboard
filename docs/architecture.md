# Architecture

```
 you ──► agentboard-gui (egui)      Hermes ──► agentboard CLI (+ skill)
              │                                     │
              └──────────────► agentboard-core ◄────┘          (one rules implementation)
                                   │   │   │
                     SQLite (WAL)  │   │   └─ git (argv, hooks/fsmonitor disabled on host calls)
                                   │   └───── tmux -L agentboard  ──►  agentboard runner <run>
                                   │                                     └─ bwrap … pi | omp (interactive TUI)
                                   └───────── run dir: input/ output/ artifacts/ sessions/
                                              + pi-agent/ (Pi) or omp-agent/ omp-logs/ credentials/ (omp)
```

## Crates

| crate | role |
|---|---|
| `agentboard-core` | data model, SQLite schema + migrations, transition rules, approvals, runs (start/reconcile/stop), cage plan + preflight, devices, omp harness (binary identity, pinned settings, login hand-over), report ingest, git, tmux, terminal, review, overview, export, doctor |
| `agentboard-cli` | binary `agentboard`: human text + `--json`, stable exit codes; hidden `runner` subcommand executed inside tmux |
| `agentboard-gui` | binary `agentboard-gui`: projects, board, task, agents, settings views |
| `pi-extension/agentboard.ts` | Pi extension loaded only in AgentBoard runs (`pi -ne -e …`): `agentboard_report` tool + lifecycle signals |
| `pi-extension/agentboard-omp.ts` | the same contract for omp (`omp -e … --no-extensions`); omp's events are mapped, main agent only |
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

- `waiting_for_user` only from explicit signals (`agent_settled`, `ui_prompt_start`, `session_start`) delivered by the extension of either agent; silence changes nothing. For omp, `agent_settled` is written from omp's `session_stop` hook (see "omp as a worker").
- `exited` = exit code 0 = process success only.
- Process identity = (boot id, pid, start time from `/proc/<pid>/stat`). A bare PID is never trusted.
- `reconcile()` (GUI start, every 5 s while runs are active, most CLI reads): runner verifiably alive → fine; runner gone + agent gone → `interrupted`; runner gone but the agent alive → `unknown`; reboot → `interrupted`; not enough information → `unknown`. Nothing is ever restarted. It also deletes login tokens of runs that are no longer active.
- The columns `runs.pi_pid` / `pi_starttime` keep their names from the Pi-only days and mean "the agent process the runner spawned" (bwrap when caged) for Pi and omp alike.
- "Last activity" is `last_event_at`: the time of the last recorded event, never an estimate.

## Runs

1. Preview (read-only): **agent (Pi or omp, and for omp the exact program: path, sha256, version)**, model, status, dependencies, base commit, uncommitted changes in the original checkout (shown, never copied), branch/worktree names, full cage plan (mounts, devices found, the login that would be handed over), blockers.
2. Approval: a human confirmation of the displayed preview, in the GUI or on the controlling terminal (see `security.md`). Non-human actors can only create a **start request**; the user approves it the same way.
3. Reservation in one transaction (run row `starting` + task `in_progress`).
4. Worktree `…/worktrees/<project>/<task>/<run>` on new branch `ab/<run>/<task>` from the documented base commit. Existing branches/paths are never reused.
5. Run dir: `input/brief.md` (task, decisions, rules) and `input/matplotlibrc`, then for Pi the curated `pi-agent/settings.json` (no packages/extensions), for omp `omp-agent/config.yml` (the pinned settings), `omp-logs/` and `credentials/token`; `output/`, `artifacts/`, `sessions/`.
6. omp only: capability checks (required flags in `omp --help`, every pinned setting reported back by `omp config list --scope global --json`), then the login token is fetched on the host. Cage preflight (fail-closed), then `tmux -L agentboard new-session … agentboard runner <run>`.
7. Runner: claims the run (CAS), re-checks the approved omp program (sha256), re-runs the preflight, starts the agent interactively, ingests reports/events every second, records the exit and its cause, deletes the login token, leaves the pane open for reading (`remain-on-exit`). Closing the last window of an idle worker ends it (about three seconds later); a working one keeps running.

## Reports

The agent (Pi or omp) calls the `agentboard_report` tool (extension); the extension writes `output/reports/<ts>-<rand>.json` atomically (tmp + rename) and appends lifecycle events to `output/events.jsonl`. The host validates everything: schema, run/task ids, size caps, list limits; files opened with `O_NOFOLLOW` and their real path verified (no symlink tricks); invalid reports are stored as rejected with the reason. Nothing in a report is ever executed.

## omp as a worker (verified against omp 19.4.11)

The harness is chosen per run (`run start --harness omp`, the Agent selector of the start dialog; `[run] harness` sets the default and stays `pi` until you change it). It is stored on the run (`runs.harness`, migration v4; older runs read as `pi`) and is part of the preview and therefore of the human confirmation.

- **Launch.** Interactive TUI in tmux, same cage rules as Pi (see `security.md`). One omp binary, mounted read-only at `/opt/omp/omp`; the approved path, sha256 and `--version` string are recorded with the run and re-checked by the runner. Flags: `-e <AgentBoard extension> --no-extensions --no-context-files --no-rules --no-skills --no-spotlight --no-judge --no-title --session-dir <run>/sessions --append-system-prompt <brief> --model … [--thinking …] [first message]`. No `--offline` flag is passed so the requested web search and URL reading can use the enabled network; the effect of omp's `--offline` option on those tools was not tested. There is no `--tools` restriction: omp's `task` (sub-agent) tool stays enabled; its sub-agents run in the same cage and inside the same process.
- **Settings.** omp's agent directory is a per-run directory whose `config.yml` holds only the pinned settings (no setup wizard, no update check, no composer prediction or recap requests, no cache warming, no telemetry, no memory, no project MCP servers, no per-command approvals, no automatic issue reports). omp silently ignores a setting name it does not know, so after writing the file AgentBoard asks omp (`config list --scope global --json`, inside a throw-away cage) whether each pinned setting is recognised with the expected value; any miss, and any required flag missing from `omp --help`, refuses the start and names it.
- **Login.** `omp token <provider>` runs on the host (omp's own login store and key vault); the token goes into `credentials/token` (0600) and is mounted read-only. A launcher inside the cage reads it into the environment of the omp process (`OPENAI_CODEX_OAUTH_TOKEN` for `openai-codex`; other providers need `[omp] credential_env`). It is never on a command line, in the database or in the audit log, and it is deleted when the run ends (or by `reconcile` after a crash). A token with less than 12 hours left is refreshed first.
- **Extension signals** (`pi-extension/agentboard-omp.ts`, main agent only; omp's sub-agents also load the extension, so `agentboard_report` is withdrawn from them and every lifecycle handler checks `ctx.agent.kind`):

| omp event | `events.jsonl` kind | board meaning |
|---|---|---|
| `session_start` | `session_start` (+ `report_tool`, `task_tool`: both tools active) | idle at the prompt |
| `agent_start` | `agent_start` | working |
| `session_stop` | `agent_settled` | idle: no turn running **and** no background job (sub-agent) pending |
| `ask` tool, tool approval, plan review | `ui_prompt_start` / `ui_prompt_end` | the human is asked |
| `session_shutdown` | `session_shutdown` | omp is ending (also on SIGTERM) |

  Not available from omp, so never inferred: the reason of a session start, "the user is typing", and any success state. `agent_end` is not used as idle: it also fires while a sub-agent still works. In the event log the kinds appear as `omp.<kind>` (`pi.<kind>` for Pi).
- **Report tool.** Registered top-level (`loadMode: "essential"`); otherwise omp mounts extension tools as shell commands that the model must first run with `--help`.

## Hardware devices and plots

`[cage] devices = "all"` (default) binds every hardware node of fixed classes that exists when the start is previewed into the cage with `--dev-bind`: `ttyUSB*`, `ttyACM*`, `ttyS*`, `ttyAMA*`, `rfcomm*`, `/dev/serial`, `/dev/bus/usb`, `hidraw*`, `i2c-*`, `spidev*`, `gpiochip*`, `video*`, `media*`, `v4l-subdev*`, `/dev/v4l`, `/dev/snd`. Never passed: block devices, `/dev/input`, `/dev/dri`, `/dev/fb*`, `uinput`/`uhid`, `mem`/`kmsg`, TPM, MTD flash, and the host's `/dev/pts` and `/dev/shm` (the cage keeps its own). The list is stored with the run, shown in the preview (`devices: all hardware: serial 32 (0 usable by your user now), …`) and checked by the preflight probe, which treats `/dev` as deny-by-default. `"none"` hides all of it. Group membership is not changed by AgentBoard.

System Matplotlib looks for `/etc/matplotlibrc`, which the cage does not have. Every caged run gets `MATPLOTLIBRC=/agentboard/in` (a run-local file with `backend: Agg`), `MPLBACKEND=Agg` and `MPLCONFIGDIR=/tmp/matplotlib`, so `savefig` works without setup.

## Decisions and library choices

| choice | why |
|---|---|
| egui/eframe 0.31 (glow, x11 only) | native, small, no web stack; immediate-mode fits a frequently changing board. Pinned to a version whose API was verified while building. |
| rusqlite 0.34 with bundled SQLite | no system SQLite needed, WAL + `VACUUM INTO` available |
| tmux with a dedicated socket (`-L agentboard`) | sessions survive GUI restarts; you attach from any terminal; never touches your own tmux sessions |
| Pi and omp in their normal interactive TUI (not RPC, not print mode) | you must be able to steer the agent directly; RPC would replace the terminal. Structured state comes from our own extension instead. |
| omp: `-e` plus `--no-extensions` (not `--trusted-extension`) | the pinned omp 19.4.11 documents `--trusted-extension` but does not list it in `--help`; explicit-only loading with `-e` is what was tested (workspace extensions, hooks, MCP servers and context files stay unloaded) |
| `PI_CODING_AGENT_DIR` = curated per-run dir | Pi loads none of your installed extensions/packages; only `models.json` (provider config incl. API key) is mounted read-only |
| bubblewrap | available, unprivileged user namespaces work on this machine (Ubuntu ships an AppArmor profile for bwrap); no daemon |
| git through argv with `core.hooksPath=/dev/null` and `core.fsmonitor=false` on host calls | the agent controls worktree contents; host-side git must not execute anything from them |
| `git merge-tree --write-tree` for conflict checks | read-only dry run, does not touch any checkout |
| GUI colors/font from `~/.config/alacritty/alacritty.toml` | board and agent terminals look alike; falls back to Gruvbox dark |

## Deviations from the specification

- The run status list was not extended; a separate `start_requests` table models "start requested, waiting for approval".
- The merge itself is manual (git); the board shows diff, merge dry-run and integration state. No merge button in v1.
- Hardware passthrough exists since the omp step (`cage.devices`); runs started before it carry no device list and show none.
