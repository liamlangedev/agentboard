# Acceptance results

> Historical record: the results below were obtained with Pi and Hermes, which were removed from AgentBoard at the cutover (step 7). The wording is kept as it was; omp is now the only agent program and the orchestrator replaces Hermes.

Machine: the author's laptop (Intel i5-1145G7, 8 threads, 15 GiB RAM), Ubuntu 24.04, kernel 7.0, X11 + bspwm, Alacritty 0.17, tmux 3.4, git 2.43, bubblewrap 0.9, Pi 1.6.1 (managed install), Hermes 0.23.6. Pi runs used Pi's default model (a cheap, fast one). All tests ran against scratch data (`AGENTBOARD_DATA_DIR=/tmp/...`) and a purpose-made test repository; no existing project was touched. Real Pi runs were made for tests 4-9, 11, 13; a real Hermes run for test 14.

Automated: `cargo test` runs 12 tests (state transitions and guards, approvals, concurrent writers, one-active-run-per-task, dependency cycles, untrusted report ingest incl. symlink/oversize/foreign run id, activity only from explicit signals, repo registration does not modify the repo, start/uncaged authorization, export contents).

| # | Scenario | Result |
|---|---|---|
| 1 | Project without git + research card | **done.** `project create`, `task create --type research`; card shows in GUI and overview. |
| 2 | Register a test git repo without moving/changing it | **done.** `git status` identical before/after (a deliberately dirty file stayed untouched); repo without commits is refused with a clear message (automated test). |
| 3 | CLI creates a task, GUI shows it; GUI change read back by CLI | **done both ways.** CLI-created task appeared in the GUI screenshot; a GUI move (`backlog -> ready`) and a GUI-created task were read by the CLI, the audit log shows `user@gui`. (GUI actions were driven through the test hook `AGENTBOARD_GUI_SCRIPT`, which calls the same code as the buttons/dialogs; I did not click through the dialogs by hand.) |
| 4 | Three tasks, several Pi runs | **done with real Pi.** Five real caged runs (code x3, research x2) incl. parallel ones, plus one real Hermes-requested start. |
| 5 | Two parallel code runs: different worktrees/branches, original checkout untouched | **done.** `ab/<run>/<task>` branches in separate worktrees; both committed inside the cage; `main` still at the initial commit and the dirty file in the original checkout untouched. |
| 6 | Talk to Pi in a terminal; card stays assigned | **done.** Terminal opened via `run terminal`; a prompt was typed into the pane, Pi answered, status went `running -> waiting_for_user` from the real `agent_settled` signal and back. |
| 7 | Close GUI while Pi runs, reopen | **done.** Run stayed `running` through two GUI close/open cycles, still one run for the task, tmux session untouched. Related: killing the runner with SIGKILL -> reconcile marks `interrupted`; the cage took Pi down with it (`--die-with-parent`). |
| 8 | Run ends without final report | **done.** Pi quit with `/quit`: run `exited (0)`, report state "FINAL REPORT MISSING", task stays `in_progress`, `review request` refused. |
| 9 | Report with a not-run test | **done with real Pi.** Pi was asked to send a final report with a `not_run` test; the task view, the evidence issues and the compact overview all list `test not_run: integration test against real SMTP server`. |
| 10 | Two changes to the same file | **done.** Overlap detected for `calc.py`; `git merge-tree` reported real conflicts between two branches; the board says "committed state only, uncommitted/semantic conflicts not checked" and never claims conflict-free integration. |
| 11 | Cage negative test | **done.** From inside a run's cage: `$HOME` empty; canary file in `$HOME` and a file under `~/Projekte/...` hidden; DB, `~/.ssh`, `~/.gnupg`, `~/.pi/agent`, `~/.hermes`, `~/.config` hidden; workspace writable, `/usr` read-only. Git metadata: all branches readable; `.git/config`, `hooks/`, `HEAD`, `packed-refs` read-only; `objects/` writable. Command: `agentboard cage-inspect <run> --canary <path>`. |
| 12 | Cage start made to fail | **done.** (a) `bwrap` replaced by a fake that gives no isolation -> preflight failed, Pi not started, run `failed`, task back to `ready`, no process, no tmux session; (b) missing `bwrap` -> start refused before anything was created. |
| 13 | Review without approval | **done.** Hermes requested review (task -> `review`); Hermes `review approve` and `task move done` refused (exit 5); user approval without a terminal refused; task never became done; nothing merged (`main` unchanged). |
| 14 | Hermes reads compact overview + one detail | **done with real Hermes.** Prompt asked for overview, creating one task, and one task detail; Hermes did exactly that via the skill, summarized counts/risks/overlaps, started nothing, approved nothing. No terminal logs were read (`run peek` was never called). |
| 15 | Export JSON + Markdown | **done.** 7 tasks, dependencies, 5 reports, 5 runs, history per task, decisions, worktree refs with `exists` flags; no credential strings; Markdown marks reports as "agent statement, not proof". |
| 16 | Resource measurement | **done with caveats**, see below. |

## Not done / not verified

- **Explicit uncaged start end-to-end.** The authorization rules are covered by an automated test (non-user actors are refused, nothing is created); since step 4b an uncaged start is the owner's explicit option with no typed word. A real uncaged Pi run was not executed in this session.
- **Hand-clicked GUI dialogs.** Views were verified by screenshots from the app itself (projects, board in full/half/quarter size, task, agents, settings); dialogs and keyboard shortcuts were exercised through code paths and the script hook, not by a human clicking.
- **Hardware access:** not implemented (shown as such in every run's permissions).
- **Merge button:** not implemented by design; merging is manual with git.
- **Automatic notification of a running Hermes session:** not implemented (no tested integration path). Open questions are visible in the GUI; Hermes reads them on request.
- Pi's session logs are written by Pi into the run directory (`sessions/`); AgentBoard stores only structured reports and technical events.

## Resource measurements (test 16)

Conditions: release build, window 1000x560 (floating), projects/board view, one live Pi run in tmux, data from the tests above (about 7 tasks, 8 runs).

- RSS 97 MiB (peak 99 MiB), 6 threads.
- Startup: about 3-4 s of rendering while fonts are loaded and the window settles (~30 frames/s), then the UI thread sleeps. In steady state there are ~15 traced syscalls per 5 s (strace, no input).
- The background watcher thread (checks SQLite `data_version` once a second, reconciles active runs every 5 s) used about 0.02 % of one core.
- The UI is event-driven: it repaints only on input, on a database change, or every 30 s (relative timestamps). No fixed frame rate is requested.
- **Caveat:** my CPU readings of 0-3 % of a core over 5 s windows (about 1.8 % averaged over 60 s) were taken while the test window was under the author's mouse and keyboard; the frame log shows real key and pointer events in those windows. They therefore overstate true idle. I did not get an input-free long run, so no idle CPU figure is claimed.
- CLI: `overview` 52 ms, `task list` 10 ms wall time on the test database.

## Step 5: offline recipes and the evidence view

Historical only: the recipe feature and evidence view described below have since been removed.

Automated, no agent and no model: `crates/agentboard-core/tests/recipes.rs` (19 tests: recompute a known pass and a known failure, tampered and worker-written recipes, owner-only approve and run, every contract violation, timeout, output size, process and memory limits, candidate changed during a run, the cage probe from inside the cage, artifact checks, paired and exploratory comparison, links and the review), `crates/agentboard-cli/tests/recipes.rs` (4 tests through the real binary) and one headless GUI test (case table with failing cases first, a stored plot drawn, the exploratory label). Not verified: a recipe with a real simulator or ML workload, recipes on another machine, a hand-clicked GUI.
