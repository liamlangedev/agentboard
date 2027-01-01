# Architecture

```
 you ──► agentboard-gui (egui)      you / scripts ──► agentboard CLI
              │                                     │
              └──────────────► agentboard-core ◄────┘          (one rules implementation)
                                   │   │   │
                     SQLite (WAL)  │   │   └─ git (argv, hooks/fsmonitor disabled on host calls)
                                   │   └───── tmux -L agentboard  ──►  agentboard runner <run>
                                   │                                     └─ bwrap … omp (interactive TUI)
                                   ├───────── run dir: input/ output/ artifacts/ sessions/
                                   │            + omp-agent/ omp-logs/ credentials/
                                   └───────── orchestrators/<project>/ and challenges/<o-id>/ (advisory omp sessions)
                                                 bridge socket served by the session's runner (orchestrator only)
```

## Crates

| crate | role |
|---|---|
| `agentboard-core` | advisory sessions (orchestrator, Challenge), the board bridge, messages to workers, combined starts, data model, SQLite schema + migrations, transition rules, approvals, runs (start/reconcile/stop), cage plan + preflight, devices, omp harness (binary identity, pinned settings, login hand-over), report ingest, git, tmux, terminal, review, overview, export, doctor |
| `agentboard-cli` | binary `agentboard`: human text + `--json`, stable exit codes; hidden `runner` subcommand executed inside tmux |
| `agentboard-gui` | binary `agentboard-gui`: projects, board, tasks, Knowledge, Research, agents and settings |
| `pi-extension/agentboard-omp.ts` | worker reports, read-only knowledge lookup and lifecycle signals |
| `pi-extension/agentboard-advisor.ts` | omp extension of the advisory roles: lifecycle signals, the `board_*` tools (client of the bridge socket) or `challenge_answer` |

The GUI and the CLI never implement rules themselves; both call `Board` methods. The GUI acts as actor `user@gui`; the CLI's actor is `user` in an interactive terminal, `script` otherwise, or whatever `--actor`/`AGENTBOARD_ACTOR` declares (`orchestrator`, `agent`, ...).

## Data model (SQLite)

`projects`, `repositories` (registered git repos), `work_folders`, `decisions` (open/decided/superseded), `tasks` (+ `task_deps`), `runs`, `reports`, `start_requests`, `run_messages` (messages to running workers), `advisory_runs` (orchestrator and Challenge sessions), `task_notes` (Challenge answers), `events` (audit log of every mutation and every technical event). Schema version in `PRAGMA user_version`; migrations are append-only. A newer schema than the binary knows is refused.

Concurrency: WAL, `busy_timeout` 10 s, writes in `BEGIN IMMEDIATE` transactions, optimistic `version` checks for edits, conditional updates (`… WHERE status = old`) for transitions, and a partial unique index guaranteeing **at most one possibly-live run per task** (`starting`, `running`, `waiting_for_user`, `unknown`).

## Status model

Task status (business): `backlog → ready → in_progress → review → done`, plus `blocked`.
Standard transitions: backlog→ready, ready→backlog (an idea again; nothing was started), ready→in_progress, in_progress→review, in_progress→blocked, blocked→ready|in_progress, review→in_progress, review→done.

- `→ review` requires a valid structured **final report** (agent or user). Missing evidence is listed.
- `→ done` only through `approve_done`: the actor `user`, task in review, no active run, every open evidence issue explicitly acknowledged (recorded in the history), integration state noted (never implied).
- Any other transition is an override: the actor `user` only, documented reason, recorded.
- Starting a run moves `ready → in_progress`; a failed start moves it back. Runs never move tasks to review or done.

Run status (technical): `starting, running, waiting_for_user, exited, failed, interrupted, unknown`.

- `waiting_for_user` only from explicit signals (`agent_settled`, `ui_prompt_start`, `session_start`) delivered by the extension of either agent; silence changes nothing. For omp, `agent_settled` is written from omp's `session_stop` hook, or, for a turn that Escape aborted (no `session_stop`), from omp's final `agent_end` (see "omp as a worker").
- `exited` = exit code 0 = process success only.
- Process identity = (boot id, pid, start time from `/proc/<pid>/stat`). A bare PID is never trusted.
- `reconcile()` (GUI start, every 5 s while runs are active, most CLI reads): runner verifiably alive → fine; runner gone + agent gone → `interrupted`; runner gone but the agent alive → `unknown`; reboot → `interrupted`; not enough information → `unknown`. Nothing is ever restarted. It also deletes login tokens of runs that are no longer active.
- The columns `runs.pi_pid` / `pi_starttime` keep their names from the Pi-only days and mean "the agent process the runner spawned" (bwrap when caged); reconcile reads them the same way for old Pi runs (liveness only).
- "Last activity" is `last_event_at`: the time of the last recorded event, never an estimate.

## Runs

1. Preview (read-only): **agent (omp: the exact program: path, sha256, version)**, model, status, dependencies, base commit, uncommitted changes in the original checkout (shown, never copied), branch/worktree names, full cage plan (mounts, devices found, the login that would be handed over), blockers.
2. Start: the owner reads the preview (GUI start dialog, button "Start"; `run preview` in the CLI) and starts with one click or one command; there is no confirmation step after it (see `security.md`). Other actors can only create a **start request**; the owner starts it the same way (`run approve`, or "Review & approve" in the GUI).
3. Reservation in one transaction (run row `starting` + task `in_progress`).
4. Worktree `…/worktrees/<project>/<task>/<run>` on new branch `ab/<run>/<task>` from the documented base commit. A START never reuses existing branches or paths. A **resume** (below) reuses the old run's workspace on purpose.
5. Run dir: `input/brief.md` (task, decisions, rules) and `input/matplotlibrc`, then `omp-agent/config.yml` (the pinned settings), `omp-logs/` and `credentials/token`; `output/`, `artifacts/`, `sessions/`.
6. Capability checks (required flags in `omp --help`, every pinned setting reported back by `omp config list --scope global --json`), then the login token is fetched on the host. Cage preflight (fail-closed), then `tmux -L agentboard new-session … agentboard runner <run>`.
7. Runner: claims the run (CAS), re-checks the previewed omp program (sha256), re-runs the preflight, starts the agent interactively, ingests reports/events every second, records the exit and its cause, deletes the login token, leaves the pane open for reading (`remain-on-exit`). (Advisory sessions do not: their tmux session is removed when omp ends, see step 8.) Closing the last window of an idle worker ends it (about three seconds later); a working one keeps running.

### Resume (step 10)

"Start" is a new conversation in a new workspace. **Resume** continues the conversation **and** the workspace of an ended omp run, so the owner can pick up after quitting omp, closing the window, or any other end of a run.

- A resumed run is a **new run record** of the same task with `runs.resumed_from` = the old run (migration v11). The old run is not changed (its row, session log and reports stay as they ended; only its event history gains `run.resumed`). Reports, events, the end-of-run candidate capture and the one-live-run-per-task rule work unchanged for the new run; resuming a resumed run chains.
- Workspace: the old run's worktree (or registered folder, or private workspace) is used as it is, writable, with its old branch `ab/<first run>/<task>`. The "never reused" rule exists so a new run cannot clobber another run's files; here the reuse is explicit, started by the owner and shown in the preview. Refused (with the reason, "New run" stays possible) when the workspace is gone, when the git metadata of the worktree is gone, or when another **live** run uses the same folder. The git mounts of the cage follow the run that created the worktree (`resume.rs::worktree_owner_id`).
- Conversation: the old run's `sessions/` directory is **copied** into the new run's own `sessions/` and omp starts with `--continue` on it. A copy (instead of mounting the old directory as `run chat` does) keeps the old run pristine, lets a second resume of the same run continue from the same point, and keeps each run's transcript whole. The cost is disk space for the duplicated logs.
- Nothing is sent when omp opens, whatever `[omp] autostart` says: the agent waits for the owner. The worker extension and the task brief (with a "RESUMED run" section and the new run id) are loaded, so `agentboard_report` works for the new run.
- Model: the old run's, unless chosen; the program identity, the login hand-over, the cage plan and the mounts are recomputed like for every start. Extra paths the old run was granted are not granted again (the preview says so). The start is the owner's action (`user` only; other actors are refused, there is no request flow for it).
- Refused with the reason: a run that is still live, a Pi-era run, a run without a session log, a task that is not ready or in progress. `run status` and the GUI show `resume: possible` or the reason.

## Reports

The agent (omp) calls the `agentboard_report` tool (extension); the extension writes `output/reports/<ts>-<rand>.json` atomically (tmp + rename) and appends lifecycle events to `output/events.jsonl`. The host validates everything: schema, run/task ids, size caps, list limits; files opened with `O_NOFOLLOW` and their real path verified (no symlink tricks); invalid reports are stored as rejected with the reason. Nothing in a report is ever executed.

## omp as a worker (verified against omp 19.8.6)

omp is the only agent program (Pi was removed at the cutover; `--harness pi` and `[run] harness = "pi"` are refused). The harness is stored on the run (`runs.harness`, migration v4); runs from before the cutover read as `pi` and show as "pi (removed)": they stay fully readable (reports, diffs, candidates, session files, export, backup, reconcile, cage-inspect), nothing can be started from them.

- **Launch.** Interactive TUI in tmux, cage rules in `security.md`. One omp binary, mounted read-only at `/opt/omp/omp`; the approved path, sha256 and `--version` string are recorded with the run and re-checked by the runner. Flags: `-e <AgentBoard extension> --no-extensions --no-context-files --no-rules --no-skills --no-spotlight --no-judge --no-title --session-dir <run>/sessions --append-system-prompt <brief> --model … [--thinking …] [first message]`. No `--offline` flag is passed so the requested web search and URL reading can use the enabled network; the effect of omp's `--offline` option on those tools was not tested. There is no `--tools` restriction: omp's `task` (sub-agent) tool stays enabled; its sub-agents run in the same cage and inside the same process.
- **Settings.** omp's agent directory is a per-run directory whose `config.yml` holds only the pinned settings (no setup wizard, no update check, no composer prediction or recap requests, no cache warming, no telemetry, no memory, no project MCP servers, no per-command approvals, no automatic issue reports). omp silently ignores a setting name it does not know, so after writing the file AgentBoard asks omp (`config list --scope global --json`, inside a throw-away cage) whether each pinned setting is recognised with the expected value; any miss, and any required flag missing from `omp --help`, refuses the start and names it.
- **Login.** `omp token <provider>` runs on the host (omp's own login store and key vault); the token goes into `credentials/token` (0600) and is mounted read-only. A launcher inside the cage reads it into the environment of the omp process (`OPENAI_CODEX_OAUTH_TOKEN` for `openai-codex`; other providers need `[omp] credential_env`). It is never on a command line, in the database or in the audit log, and it is deleted when the run ends (or by `reconcile` after a crash). A token with less than 12 hours left is refreshed first.
- **Extension signals** (`pi-extension/agentboard-omp.ts`, main agent only; omp's sub-agents also load the extension, so `agentboard_report` is withdrawn from them and every lifecycle handler checks `ctx.agent.kind`):

| omp event | `events.jsonl` kind | board meaning |
|---|---|---|
| `session_start` | `session_start` (+ `report_tool`, `task_tool`: both tools active) | idle at the prompt |
| `agent_start` | `agent_start` | working |
| `session_stop` | `agent_settled` (`source: session_stop`) | idle: no turn running **and** no background job (sub-agent) pending |
| `agent_end` **without** `willContinue`/`awaitingAsyncWork`, when `session_stop` did not fire for the turn | `agent_settled` (`source: agent_end`, `aborted`, `subagents_running` when > 0) | idle after Escape or a provider error |
| `ask` tool, tool approval, plan review | `ui_prompt_start` / `ui_prompt_end` | the human is asked |
| `session_shutdown` | `session_shutdown` | omp is ending (also on SIGTERM) |

  Not available from omp, so never inferred: the reason of a session start, "the user is typing", and any success state. `agent_end` WITH `willContinue` (or `awaitingAsyncWork`) is not used as idle: omp sends it while a sub-agent still works. **Escape** (verified with the real omp, scripted provider): omp fires no `session_stop` for an aborted turn, but its last `agent_end` carries neither flag, so the extension settles on it, once per turn (during a tool call, during an `ask` prompt, and while waiting for a background sub-agent). If Escape ends the wait for a sub-agent, omp lets the sub-agent run on; the settle event then says `subagents_running: N` (kept in the history) and the board shows idle, because omp itself is waiting for the owner. In the event log the kinds appear as `omp.<kind>` (`pi.<kind>` for Pi).
- **Report tool.** Registered top-level (`loadMode: "essential"`); otherwise omp mounts extension tools as shell commands that the model must first run with `--help`.

## Hardware devices and plots

`[cage] devices = "all"` (default) binds every hardware node of fixed classes that exists when the start is previewed into the cage with `--dev-bind`: `ttyUSB*`, `ttyACM*`, `ttyS*`, `ttyAMA*`, `rfcomm*`, `/dev/serial`, `/dev/bus/usb`, `hidraw*`, `i2c-*`, `spidev*`, `gpiochip*`, `video*`, `media*`, `v4l-subdev*`, `/dev/v4l`, `/dev/snd`. Never passed: block devices, `/dev/input`, `/dev/dri`, `/dev/fb*`, `uinput`/`uhid`, `mem`/`kmsg`, TPM, MTD flash, and the host's `/dev/pts` and `/dev/shm` (the cage keeps its own). The list is stored with the run, shown in the preview (`devices: all hardware: serial 32 (0 usable by your user now), …`) and checked by the preflight probe, which treats `/dev` as deny-by-default. `"none"` hides all of it. Group membership is not changed by AgentBoard.

System Matplotlib looks for `/etc/matplotlibrc`, which the cage does not have. Every caged run gets `MATPLOTLIBRC=/agentboard/in` (a run-local file with `backend: Agg`), `MPLBACKEND=Agg` and `MPLCONFIGDIR=/tmp/matplotlib`, so `savefig` works without setup.

## Orchestrator, messages and Challenge (step 3)

**Orchestrator.** One resumable session per project (`orchestrator open`, GUI button "Orchestrator"). Its first message includes the board state, or the changes since the last open when resuming. Large boards get a compact index instead: after 128 events in scope or 48,000 bytes of board text, the agent can look up details with `board_history`, `board_task_show` or `board_overview`. Each opening also includes current project knowledge. A second open attaches to the live session. Closing the terminal of an idle session ends it; a working one keeps running.

**Knowledge and research.** Research questions can stay open across many tasks. Link an experiment to a hypothesis with `tests`, a finding to the hypothesis with `supports` or `contradicts`, and a summary to its sources with `derived_from`. Use a source reference for primary evidence and record conditions and limitations in the body. Completing a task does not endorse its findings. Supersede obsolete entries instead of overwriting history.

**Structured proposals.** A worker can supply `knowledge` in a v2 report of any type. An orchestrator can send `items` through `board_knowledge_propose_batch` during a conversation. Both paths accept the same item format. The agent identifies the individual claims. AgentBoard does not run another model over free text or transcripts. A final research report with no items still yields one proposed finding from its summary.

| Field | Rule |
|---|---|
| `kind`, `title` | One of `finding`, `observation`, `hypothesis`, `failure`, `question`, `unknown`, `risk`, `source` and a nonblank title of at most 200 characters. |
| `body`, `source`, `evidence` | Optional. Up to 20,000 characters for the body and 18,000 for the two references together. The complete worker report must fit in 256 KiB. |
| `basis` | Optional. `observed` or `cited` requires a reference. A hypothesis cannot be `observed`. `inferred` and `speculated` cannot describe an observation. |
| `relations` | Up to eight suggested links per item, each with a `relation` and a `target`. Use an existing entry in this project or `#N` for another item in this list, numbered from 1. |

A list holds at most 24 items. An invalid item rejects the entire report or batch. The host stores proposals in one transaction, including the report for worker submissions. It records the run, report and task or the orchestrator session and optional task. `knowledge_extractions` preserves the original references and suggested link targets separately from owner edits. Repeating an item with the same content, task and references within that run or session reuses the first proposal. Only the owner can turn a suggestion into an edge or change a proposal’s status.

**Research dashboard.** The audit uses the current project graph. It flags explicit conflicts, gaps in citations or testing, stale dependencies, pending reviews and disconnected entries. A machine-generated report or session ID alone does not count as a citation for a new extraction. A question that an open technical decision explicitly `depends_on` takes priority over an incidental connection. Possible duplicates come from a bounded comparison of titles and body excerpts. Check `duplicate_search_limited` for skipped candidates. None of these checks establish truth, modify knowledge or start work.

The Research tab tracks visits independently of the board. It reads a project’s latest event ID and changes in one snapshot so edits in the same millisecond remain distinct. The previous visit stays fixed while the dashboard refreshes. Board requests and technical decisions can be linked one-to-one, but each retains its own review status. The upgrade preserves only unambiguous open pairs sharing a project, task and exact title. New links require the owner; a matching title alone never groups new records.

**Context selection.** Worker task type chooses a profile unless the owner overrides it. Direct task and dependency links, project goals, text matches, related concepts from co-occurring titles and nearby graph nodes contribute to the selection. Profiles vary the preferred kinds, traversal depth and byte budget. The budget applies to the knowledge supplement, not the task brief or the model's total context window. Proposed and superseded entries are excluded from automatic selection. Workers can retrieve further entries with `agentboard_knowledge`; the orchestrator also has history, review, context and proposal tools. Snapshots preserve the actual prepared brief or opening and subsequent knowledge reads, not proof of what the model attended to.

**Bridge.** The cage has no database and no `agentboard` binary. The runner of the session serves a unix socket (`<dir>/bridge/b.sock`, mounted read-only into the cage) and executes typed requests on the host as the fixed actor `orchestrator@bridge`. The project comes from the session record, never from a request; every id in a request must belong to it; arguments are parsed strictly (an argument that does not exist is refused and recorded as `orchestrator.refused`). The extension registers one tool per operation:

| group | operations |
|---|---|
| compass | `compass_show`, `compass_add`, `compass_move` (`fixed` and `rejected` only with the owner's words as `quote`) |
| read | `overview`, `task_show`, `report_show`, `run_show`, `run_diff`, `artifact_list`, `artifact_read`, `roots`, `history` |
| read knowledge | `knowledge_search`, `knowledge_get`, `knowledge_history`, `knowledge_review`, `knowledge_audit`, `knowledge_context` |
| propose knowledge | `knowledge_propose`, `knowledge_propose_batch` (host-selected orchestrator session only) |
| edit | `project_update`, `task_create` (always `backlog`), `task_update` (no status), `task_dep`, `task_order`, `task_move` (only back to `backlog`, never forced), `task_drop` (needs the owner's own words as `quote`), `decision_open` (never decided) |
| ask the owner | `run_request`, `run_request_cancel` (only its own), `challenge_request` |
| workers | `run_message` |
| host | `create_project_folder` (a NEW folder below `[paths] projects_dir`, `git init`, empty first commit, registered; existing paths are refused) |

There is no operation for deciding, superseding, starting, approving, marking done, forcing, registering paths, stopping, uncaged runs, extra mounts or another project; the core refuses those actions for the bridge's actor as well (`require_user`), and the orchestrator creates ideas only: no way to make a task `ready`. A task's `workdir` must lie inside a folder the owner registered.

**Combined start.** `run approve q1 q2 q3` (CLI) and "Review & start N together" (GUI, tick requests in the Agents view) show ONE combined preview (`batchpreview.rs`: every run with agent, model, cage, base, workdir; the union of warnings; same-file overlap notes: tasks sharing a repository or directly sharing a folder, and existing same-file findings of their earlier runs) and start all of them with one click or command. `start_runs_batch` reserves all runs, moves the tasks and approves the requests in ONE transaction (all or none; two concurrent starts cannot both win), then launches each run on its own: a failure to launch marks only that run failed (the CLI exits 6 then). A batch that contains an uncaged run is refused (start that run alone).

**Messages to workers.** `run_messages` (id, run, sequence, sender, text, created, delivered, acknowledged). `send_run_message` accepts a live omp run only, writes the message as a file `input/messages/<seq>-<id>.json` (the input directory is read-only inside the cage) and records `run.message_queued`. The worker's AgentBoard extension polls that directory every second (managed timer), hands each new message to omp with `pi.sendMessage({customType, content, display: true, attribution: "agent"}, {deliverAs: "steer"})` while the main agent is working (omp queues it after the current tool call, so it is part of the very next model request of the running turn; verified with the real omp and a scripted provider) and `{deliverAs: "nextTurn"}` while it is idle (it joins the context of the next turn; no turn is started), never terminal keystrokes, never a shell. The message is labelled as coming from the orchestrator agent and as not being the owner's approval. The extension writes `message_delivered` (handed to omp, with `delivery: steer|nextTurn`) and `message_acknowledged` when the next model turn of the main agent starts. The host turns the receipts into `delivered_at` / `acknowledged_at`. State shown everywhere: `queued` (no receipt, run alive), `delivered`, `delivery unknown` (no receipt and the run is over; also when the extension reported a failure). Nothing is ever resent. Limits: omp decides when a turn starts; "delivered" means omp has it for the next model request, not that the model acted on it; omp's `followUp` (after the whole run) is not used; Pi workers do not receive messages (the owner is moving to omp).

**Challenge.** `challenge <task-or-report> "<claim>"` records a request (`advisory_runs`, kind `challenge`, status `requested`), builds a pack on start (`claim.md`, `task.md`, the reports that make the claim, a complete diff and changed-file list per run, `runs.md`, `evidence.md`) and starts a fresh omp session whose cage has the pack and the runs' artifact directories and worktrees read-only: never `sessions/`, `omp-logs/`, the event log or any terminal capture of the author. It answers through the `challenge_answer` tool; the host stores each answer as a `task_notes` entry labelled "AGENT OUTPUT ... Not a verdict". The orchestrator can only request one; starting is the owner's action (`start_challenge`, actor `user`).

## Old chats, transcripts, messages to a live orchestrator (step 8)

- **Chat** (`chat.rs`): a row of `advisory_runs` with kind `chat` (migration v9 widens the CHECK by rebuilding the table with all rows copied; new columns `source_run_id`, `source_advisory_id`, `workspace`, `workspace_mode`; one live chat per source by a partial unique index). It reuses everything of the advisory sessions: `launch_advisory`, the `advisory-runner` (`--continue`, no `@opening.md`), reconcile, events ingest, terminal, close. Its cage is `cage::advisory_plan` with the **old run's `sessions` directory** mounted as `/agentboard/sessions`, the old workspace writable (plus git metadata as for workers) when it exists, a chat directory `<data>/chats/<id>` of its own (`input/brief.md` = the old brief plus a note that the session was reopened, `output` for lifecycle events, `omp-agent`, scratch) and the advisor extension with role `chat` (lifecycle events only, no tools). The run's `input/` and `output/` are not mounted, so a chat can neither write reports nor events into the run.
- **Transcript** (`transcript.rs`): reads `*.jsonl` below a sessions directory; entries of type `message` (user, assistant text/thinking/toolCall, toolResult), `model_change`, `session`, `compaction`, `session_exit`. Anything else is skipped; a log without any recognisable entry is "format not readable".
- **Ending**: the advisory runner removes its tmux session when omp has ended (no window attached: at once; a window attached: when it detaches); `reconcile_advisory` kills dead panes of ended sessions; `close_advisory` removes a leftover live window on request.
- **Messages to a live orchestrator** (`advisory.rs`, table `advisory_messages`, `pi-extension/agentboard-advisor.ts`): same transport as worker messages (file, poll every second, `steer` or `nextTurn`, receipts in `events.jsonl`, ingest keeps only the message id and the delivery word). The input directory of an orchestrator is cleaned at each start so an old file cannot be delivered again.

## Review binding, Needs you, proposals (step 4)

- **Candidates** (`candidate.rs`, table `candidates`): the state of a run's work folder as data: git branch + HEAD + digest over the dirty tree (status entries with content hash, size, mode; deletions as `missing`), or a manifest of the files for folders that are not a git root (exclusions: `.git`, caches, session dirs, secrets-like names; they are listed, not hashed). Limits: 20000 files, depth 40, files over 64 MiB are not read (size and mtime stand in). Paths are checked, symlinks are never followed and one that points out of the tree is recorded as rejected (an evidence issue). SHA-256 is built in (`sha256.rs`). Captured at run end (`run_end`, from the runner; `run_end_observed` when reconcile or `run mark` notices the end later), when a review is opened (`review`), provisional while the run lives. Only hashes and metadata are stored.
- **Selected final and binding** (`binding.rs`): default = latest valid final of the latest run (a user-written final received after that run started also counts); `evidence_issues_for` and the review use the selected one. `ReviewStamp` = (final id, candidate digest, issues) is plain data; `approve_done_selected` refuses with `review is stale, look again` when the live stamp differs from the one shown. A review is *bound* when the selected final's run has a candidate sealed at its end; otherwise `UNBOUND` with the reason, and approval records that in the history event (`binding` data, `[UNBOUND: ...]` in the message).
- **Reports v2**: `agentboard.report.v2` adds `schema_version` and `proposals[]` (`title, observation, proposed_experiment, expected_benefit, cost_or_downside, evidence_ref, scope`; at most 20, title 200 and fields 4000 characters). v1 stays valid. The file as written is kept in `reports.raw_body` (`report show --raw`), so fields a build does not know are not lost. Reports are ordered by arrival (`received_at`, then insertion order).
- **Proposals** (`proposals.rs`, table `proposal_decisions`, primary key (report, number)): keep creates one backlog task and a `proposal` note, in one transaction with the decision row; a second keep, a re-ingested report or a concurrent keep cannot create another task.
- **Needs you** (`needsyou.rs`): one function derived from the database; GUI (board panel) and CLI render the same items and line.
- Schema v6 is additive (`reports.raw_body`, `candidates`, `proposal_decisions`).

## Visibility of what agents change (step 4b)

- **No confirmation layer.** The confirmation types, the binding to a displayed state and the nonce table are gone (migration v7 drops the table). Privileged core functions check the actor (`board::require_user`); the GUI and the CLI run the owner's actions directly. The informational dialogs remain: the start preview (button "Start"), the combined start preview, the done dialog with the open evidence issues and the acknowledge checkbox, the orchestrator and Challenge previews.
- **Markers** (migration v7): `tasks.created_by`, `tasks.agent_touched_by/at`, `tasks.seen_by_owner_at` and the same three on `decisions`. `log_event` sets `agent_touched_*` whenever an actor other than `user` and `runner` writes a `task.*` or `decision.*` event for the row. An item is unseen while `seen_by_owner_at` is older than `agent_touched_at`. Opening a task (GUI task view, `task show` as `user`) or "mark all seen" (`seen`, GUI "Mark all seen") sets it. Old rows read as seen; `created_by` of old tasks is recovered from the event log.
- **Change feed** (`visibility.rs`): `Board::changes_after(project, event_id)`, `changes_since(project, time)`, `changes_since_last_look(project)` read the `events` table and keep the kinds that are changes for the owner (tasks, decisions, reports, runs started and ended, messages, requests, sessions; no probes or credentials). `project_looks` holds, per project, when and after which event the owner last looked (the GUI sets it when the project board opens and shows what came after the previous marker; `overview` and `task list` as `user` set it in the CLI).
- **Orchestrator delta**: `orchestrator_opens` holds the last open of the project's orchestrator (time and newest event id it was told about).
- **Needs you** gets category `agent_new` (priority 7): one item per project with unseen agent items; it never blocks anything.

## Usage display (step 6, read only)

`crates/agentboard-core/src/usage.rs`. Nothing limits, warns or blocks; every number says where it comes from.

- **Provider windows.** The host runs `omp usage --json` (omp's own command; no arguments besides these, no credential on the command line, never in a cage). The JSON (`reports[].limits[]` with `window.label`, `window.resetsAt`, `amount.usedFraction`, `status`) is parsed defensively; account emails and ids in it are never read or stored (accounts of one provider are only numbered). The answer is cached for 60 s per omp binary; the cache keeps the time it was fetched and the display shows that age. The GUI fetches in a background thread and never blocks a frame. Missing binary, non-zero exit, no answer in 20 s, non-JSON or unrecognised structure, or no account: `unknown (reason)` and no numbers, never the previous answer. Verified format: omp 19.4.11 (the plain-text output is not parsed).
- **Per-run tokens.** All `*.jsonl` files below `<run dir>/sessions` (omp journals; old Pi journals are read the same way): every record with `message.role = "assistant"` and a `usage` object counts as one model call; `input`, `cacheRead`, `cacheWrite` and `output` are summed, also per model (`provider/model`). Lines that are not JSON are counted and reported, not summed. No journal or none readable: `unknown`, never 0. Results are cached by file size and modification time. Not covered: orchestrator and Challenge sessions (they are not runs). The journal's own `cost` fields are ignored.
- **Cost.** Only when `[prices."<model>"]` (`input`, `cache_read`, `output`, per million tokens, any currency) is configured: tokens times the price of the model name `provider/model` or, failing that, the bare model name. Models without an entry are listed as not priced and not counted. Cache-write tokens are shown in JSON but not priced. There is no built-in table.
- Shown in: the Agents view (provider windows and per-run details), the task view (per run), the project Overview (per project), `agentboard usage`, `agentboard run show <run>`.

## Decisions and library choices

| choice | why |
|---|---|
| egui/eframe 0.31 (glow, x11 only) | native, small, no web stack; immediate-mode fits a frequently changing board. Pinned to a version whose API was verified while building. |
| rusqlite 0.34 with bundled SQLite | no system SQLite needed, WAL + `VACUUM INTO` available |
| tmux with a dedicated socket (`-L agentboard`) | sessions survive GUI restarts; you attach from any terminal; never touches your own tmux sessions |
| omp in its normal interactive TUI (not RPC, not print mode) | you must be able to steer the agent directly; RPC would replace the terminal. Structured state comes from our own extension instead. |
| omp: `-e` plus `--no-extensions` (not `--trusted-extension`) | the pinned omp 19.8.6 does not list `--trusted-extension` in `--help` (19.4.11 did not either); explicit-only loading with `-e` is what was tested (workspace extensions, hooks, MCP servers and context files stay unloaded) |
| `PI_CODING_AGENT_DIR` = per-run dir (omp reads this name too) | omp loads none of your installed extensions or settings; only the pinned `config.yml` exists there |
| bubblewrap | available, unprivileged user namespaces work on this machine (Ubuntu ships an AppArmor profile for bwrap); no daemon |
| git through argv with `core.hooksPath=/dev/null` and `core.fsmonitor=false` on host calls | the agent controls worktree contents; host-side git must not execute anything from them |
| `git merge-tree --write-tree` for conflict checks | read-only dry run, does not touch any checkout |
| GUI colors/font from `~/.config/alacritty/alacritty.toml` | board and agent terminals look alike; falls back to Gruvbox dark |

## Compass check and Compass page

`compass_check(project)` (`agentboard-core/src/compass_check.rs`) is the cheap staleness check. It is deterministic, local and read only: no model, no writes, a few milliseconds on hundreds of entries. It returns at most 10 flags, most important first: a point that is both rejected and next/idea/fixed (equal or nearly equal text, negations excluded), an empty goal, a reference that is gone, changed after the last confirmation or whose task or decision is settled, a date that has passed, a goal older than a newer fixed point, a decision open for more than 14 days, and next points untouched for 7 days or fixed points unconfirmed for 30 days (collected into one flag when there are more than three). A date counts only if it lay ahead of the text when the text was written, so history ("decided on 2026-02-01") and version numbers (`v1.12.26`) stay quiet, and `rejected` points may keep old dates. The brief ends with at most three flags, under "Check with the owner when it fits (do not interrupt for this)".

A second stage with a cheap model is not built. Each flag carries `message`, `command`, the compass entry and an `evidence` string, so `agentboard --json compass check <project>` can be passed as it is to a small model that only has to say "real" or "noise" per flag.

The GUI shows the Compass as the first tab of a project and opens on it: goal (edited in place), mode, the flags as a slim line, then Fixed, Rejected, Next, Open and Ideas as plain lists. Writes go through `Action::Compass` as the owner (`user@gui`, no quote needed). The check runs when the project data is loaded, not per frame.

## Deviations from the specification

- The run status list was not extended; a separate `start_requests` table models "start requested, waiting for approval".
- The merge itself is manual (git); the board shows diff, merge dry-run and integration state. No merge button in v1.
- Hardware passthrough exists since the omp step (`cage.devices`); runs started before it carry no device list and show none.

## Dropped tasks

A dropped task is a row in the side table `dropped_tasks(task_id, reason, quote, dropped_by, dropped_at)`, like `archived_projects`: the `tasks.status` constraint stays untouched, the card keeps its status and `restore_task` only deletes the row. `Board::list_tasks` leaves dropped tasks out; `dropped_tasks(project)` lists them (newest first) and `list_all_tasks` returns both (the export uses it). `get_task` fills `Task.dropped`. Moves, starts, start requests and reviews of a dropped task are refused with the restore command (`Task::require_live`); a dropped dependency never blocks, it only adds a warning. Agents learn from it through the list "Dropped (do not propose again)" in the orchestrator's board text and the compass brief. Events: `task.dropped`, `task.restored`. Raw SQL over `tasks` must add `AND id NOT IN (SELECT task_id FROM dropped_tasks)` when it means live cards.
