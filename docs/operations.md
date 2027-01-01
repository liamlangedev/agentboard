# Operations

## Locations (XDG)

| what | default | override |
|---|---|---|
| config | `~/.config/agentboard/config.toml` (optional; defaults otherwise) | `AGENTBOARD_CONFIG` |
| data dir | `~/.local/share/agentboard/` | `paths.data_dir` or `AGENTBOARD_DATA_DIR` |
| database | `<data>/board.sqlite3` (WAL, mode 0600) | |
| run dirs | `<data>/runs/<run-id>/{input,output,artifacts,sessions,workspace,state}` plus `omp-agent/`, `omp-logs/`, `credentials/` (`credentials/token` exists only while the run lives); runs from before the cutover may have a `pi-agent/` (kept, never read) | |
| orchestrator of a project | `<data>/orchestrators/<project-id>/{input,output,scratch,sessions,omp-agent,omp-logs,bridge,credentials}`; `sessions/` is the omp session that continues at every open; `credentials/token` exists only while a session lives | |
| Challenge | `<data>/challenges/<o-id>/` (same layout; `input/pack/` is the evidence pack) | |
| messages to a worker | `<data>/runs/<run-id>/input/messages/<seq>-<id>.json` | |
| worktrees | `<data>/worktrees/<project>/<task>/<run>/` | `paths.worktree_dir` |
| exports | `<data>/exports/` | `export --dir` |
| tmux config | `<data>/tmux.conf` (dedicated server `tmux -L agentboard`) | `tmux.socket` |

`agentboard config` prints the effective configuration as TOML; copy what you want to change into the config file.

Useful settings:

```toml
[run]
harness = "omp"             # the only agent program; "pi" is refused when a run is started

[omp]
model = "openai-codex/gpt-6-luna"           # optional: without it omp's own default model (modelRoles.default of its global config) is used; the preview shows it
thinking = "high"                           # optional: off minimal low medium high xhigh max auto
# binary = "/home/me/.local/bin/omp"        # default: ~/.local/bin/omp, then PATH
# credential_provider = "openai-codex"      # default: the provider part of the model; "none" = no login
# credential_env = "OPENAI_CODEX_OAUTH_TOKEN"  # variable omp reads the token from; known for openai-codex only
# credential_command = ["my-secret-tool", "get", "omp"]   # default: `omp token <provider>`
# models_yml = "/home/me/.config/agentboard/models.yml"  # custom omp providers, copied into each run's agent dir; read the token with `!printenv <credential_env>`
autostart = true                            # send an initial "start the task" message

[cage]
required = true
network = true
devices = "all"             # all | none: serial, USB, hid, i2c, spi, gpio, video, sound nodes
git_metadata = "commit"     # commit | readonly | hidden
must_be_hidden = ["/home/me/secret-stuff"]

[terminal]
command = ["alacritty", "--class", "{class},{instance}", "-T", "{title}", "-e"]

[permissions]
allow_noninteractive_start = false   # legacy, ignored: only the actor `user` starts runs
```

## omp: first use

1. `omp login <provider>` once in a normal terminal (your own omp). AgentBoard never reads or copies that login store; for each run it asks `omp token <provider>` on the host and hands the cage one token (see `security.md`).
2. Put `model` (and, for a provider other than `openai-codex`, `credential_env`) into the `[omp]` section, then run `agentboard doctor`: the omp lines must be `ok` (binary and sha256, flags, settings, extension loads).
3. Start with `agentboard run start <task>` (`--harness omp` is accepted, anything else is refused) or the Start button. The start dialog (or `run preview`) shows the agent, program, model, login and devices first; "Start" is one click, the CLI command one command.
4. omp is pinned by hash per run: updating omp changes the sha256 and the next preview shows it; a version other than 19.8.6 is flagged "not tested". Repeat the functional tests (`cargo test --workspace`) after an update. omp's own update check is switched off in runs.
5. Hot-plugged devices appear for runs started afterwards. Serial ports need your user in `dialout` (and cameras in `video`); AgentBoard does not change groups: `sudo usermod -aG dialout $USER`, then log in again.

## Orchestrator: first use

1. The same prerequisites as for omp workers (`omp login`, `[omp] model`, `agentboard doctor`).
2. `agentboard orchestrator new "<name>"` (or the GUI button "New project with orchestrator") creates a project with only a name and opens its orchestrator, which interviews you. For an existing project: `orchestrator open <p>` or the "Orchestrator" button on its board. "Discuss with orchestrator" on an idea card (or in the task view) opens it the same way and, when a session starts or continues, names that task in its opening message (`orchestrator open <p> --task <t>`); an already open session is only attached to and is not told. The GUI shows what it gets before you press Open; the CLI command just starts it (as `user`). Attaching to a live session starts nothing.
3. It cannot register folders or repositories: register them yourself (`project add-folder`, the owner's command) or let it create a new folder (`board_create_project_folder`, below `[paths] projects_dir`, default `~/Agentboard`).
4. What it asks for appears as start requests (Agents view / `run requests`); tick several and start them with one click. Messages to running workers and Challenge requests are shown on the run, on the task and in the Agents view.
5. Closing the terminal of an idle orchestrator ends it; reopening continues the omp session with current project knowledge and changes since the last open. Large boards get a compact index with details available on demand. The omp session is never deleted by AgentBoard (`<data>/orchestrators/<project>/sessions/`).

## Reviewing research

Open a project’s **Research** tab or search for **Research** in the command palette. **View changes** compares knowledge with your previous Research visit. Opening the board or using `knowledge overview --since 7d` does not consume those changes. The GUI stores a separate visit marker for each project in `<data>/gui/<project-id>.research`. The first visit shows all entries. A database-only backup does not include these markers.

Use **Next experiments** for suggested investigations, **All actions** for review and maintenance suggestions, and **Audit issues** for the underlying checks. Open an entry to compare its history, citations and links before changing its status. A board decision uses the ordinary owner decision dialog. Editing a technical decision in Knowledge does not resolve a board decision.

## Board filters

Select a counter to filter the cards. Select it again or choose **All** to clear the filter. **Needs you** includes requests, reviews and file overlaps. **Decisions** also shows open decisions without a task. **Live** includes workers waiting for input, not runs with an unknown state. **Blocked** includes unfinished dependencies (hover **↳** for details). **Changes** lists events since your previous visit, including events without a task.

Use `/` to search across all pages, `F` for Needs you, `L` for live workers and `Esc` to clear. Select a task with the arrow keys, then use `Space` to preview it, `T` for its terminal or `Enter` to open it. `Ctrl+K` searches commands, projects, tasks and terminals.

The board shows nine cards per lane. Use the lane arrows or `Page Up` / `Page Down` to switch pages. Ideas and Ready show queue positions; In progress numbers the current attention order. Click a lane heading to fold it for this project. Searches and filters temporarily reveal folded lanes. **List** shows all matching tasks without paging. Click a heading to change the sort order or double-click a row to open the task.

## Leftover recipe data

The removed recipe feature may have left `<data>/recipes`, `<data>/recipe-runs` or `<data>/evidence` on disk. `agentboard doctor` reports these directories and their sizes. They are never automatically deleted; delete them by hand if no longer needed.


## Usage display and prices (step 6)

The Agents view shows the 5-hour and 7-day windows of your provider accounts as `omp usage` reports them (fetched at most once every 15 minutes, with its age). It needs omp installed and logged in on the host; otherwise it says `unknown` and why. To get a cost estimate add to `config.toml` (prices are yours to keep current; any currency):

```toml
[prices."openai-codex/gpt-6-luna"]
input = 1.5       # per million tokens
cache_read = 0.15
output = 6.0
```

Token totals come from the runs' session logs (`data/runs/<id>/sessions`); deleting a run directory makes its usage unknown.
The Agents tab shows elapsed time, last event and model. Worker rows also show token use, estimated cost when priced, and the last tool recorded in the session log (not necessarily still running). Live Git workspaces show the number of files changed since the base, including untracked files. This is not a historical count for ended runs.

## Going back into an old conversation (step 8)

Double-click a card or list row to reach **Chats** at the top of the task. Each worker run and started Challenge has its own row, live sessions first. **Terminal** connects to a running agent. **Join chat** returns to an already reopened conversation; reopening the same log does not add another row. Scroll within Chats for older sessions.

Sessions stay on disk: `<data>/runs/<run>/sessions` (workers), `<data>/orchestrators/<project>/sessions`, `<data>/challenges/<id>/sessions`. No process exists for an ended session, so nothing runs and nothing is kept in tmux.
- Read it: GUI "Transcript" on an ended run (task view and Agents view) or `agentboard run transcript <run> [--full]`. No model, no cage.
- Continue it: GUI "Open chat" (shows the preview first) or `agentboard run chat <run>`. omp starts again in a new cage on that session; nothing is sent to it. The chat directory `<data>/chats/<id>` holds only its own scratch, lifecycle events and brief. Its login token lives in `<data>/chats/<id>/credentials/token` while it runs and is deleted when it ends (also swept by `reconcile`).
- Real-omp check for the owner (no model needed to see the start): `agentboard run chat <run> --preview`, then `agentboard run chat <run> --no-terminal`, `tmux -L agentboard attach -t =ab-<chat id>`: omp shows the old conversation and waits; type nothing and close the window, it ends about three seconds later and `agentboard run status <run>` lists the chat.

## Carrying on after you quit omp (step 10)

Pressing Escape in omp stops the current turn; the card goes from "working" to "idle" within a few seconds (omp's final `agent_end`, see `architecture.md`). Ctrl+C / closing the window ends the run. To carry on in the same conversation and workspace use **Resume** (task card or task view; `agentboard run resume <run>`): a NEW run of the same task, the old session log copied and continued with `--continue`, the old worktree reused (refused when it is gone or another live run uses it), the worker extension and brief loaded so reports keep arriving on the task, nothing sent when it opens. **New run** (the old "Start") begins a fresh conversation in a new workspace. For a read-only look use Transcript; to talk about the old run without touching the task use Open chat.
- Preview first: `agentboard run resume <run> --preview` (GUI: the Resume dialog) shows the run it continues, the workspace and whether it exists, the model, the mounts and the login.
- Real-omp check for the owner: see the end of the step 10 report. In short: `agentboard run resume <run> --preview`, then `agentboard run resume <run>`, attach with `agentboard run terminal <new run>`; omp shows the old conversation and waits.

## GitHub (on by default)

```toml
[github]
enabled = true          # AGENTBOARD_GITHUB=off in the environment wins over this
visibility = "private"  # the only value created automatically; "public" is refused
auto_push = true        # push ab/... run branches and new project folders automatically
binary = "gh"
```

What happens by default, with `gh` installed and logged in (`gh auth login`, once):
- A project folder the orchestrator creates (`create_project_folder`) gets a **private** GitHub repository named like the folder. A detached `agentboard github auto` process does the network work, so neither the GUI nor the orchestrator waits for it.
- When a worker run ends with commits on its `ab/...` branch, that branch is pushed, but only if `origin` exists and `gh repo view` confirms it is private (answer cached for a minute).
- Repositories you registered with `project add-repo` are **never published automatically**. `agentboard project show`, `github status` and one low-priority "needs you" line per project say `no GitHub copy` or `N commits only on this computer`, with the command to fix it. The count uses local refs only.
- In a repository AgentBoard published (new folder or `github publish`), the main branch follows at the end of each run. The default branch of any other repository is never pushed automatically. GitHub counts commits in the contribution graph only once they are on the default branch, so `ab/...` branches do not show there until you merge them. `agentboard github push <repo-id>` pushes at once.
- Before the first and every later push a local check looks at the commits to be pushed: private keys, common token formats (GitHub, GitLab, AWS, Slack, Anthropic, Google, Stripe, npm), `.env` files, SSH key files, and blobs above 50 MB. A hit stops the push and names file and commit, never the secret.
- A failure (offline, `gh` missing, not logged in, secret found) never breaks the local action. It is recorded as event `github.failed`, shows once in "needs you", and disappears after a later push worked. There is no retry loop.

The worker brief still says workers do not merge or push: the push is done by the host after the run, never by the agent in the cage.

## Backup and restore

- `agentboard backup [--dest FILE]` writes a consistent copy (`VACUUM INTO`) of the database only to `<data>/backups/` and never overwrites. It does not include run directories or session logs: copy those yourself if needed.
- Restore: stop GUI/CLI, copy the backup over `board.sqlite3` (delete `-wal`/`-shm` files first).
- Exports (`agentboard export <p>`) are readable snapshots (JSON + Markdown), not a second source of truth.

## Migrations

Schema version lives in `PRAGMA user_version`. A database written by a newer AgentBoard is refused, not modified. Migrations preserve unrelated board data.

Schema v6 (step 4) adds `reports.raw_body`, `candidates` and `proposal_decisions`; old reports keep their order and are read as report schema 1; history from before it reads as unbound in a review.

Schema v10 removes the obsolete recipe and source-claim tables; their files on disk are left untouched.

Schemas v12 and v13 add project knowledge, context history and reversible archiving. Versions 14 and 15 retain where each new knowledge proposal came from and keep the agent’s original references separate from later edits. Existing reports are not replayed. Back up the database before upgrading both binaries together. Earlier binaries cannot open the migrated database.

## After the cutover: Hermes and Pi are gone

- AgentBoard no longer starts Hermes or Pi, has no `hermes` command and no Hermes skill. `agentboard doctor` warns once when the configuration still has `[pi]` or `[hermes]` sections; they are ignored and can be deleted. `[run] harness` must be `omp` (or absent).
- Runs made with Pi stay in the database (`runs.harness = 'pi'`) and show as "pi (removed)" in the history. Their reports, diffs, candidates and session files stay readable; `export`, `backup`, `reconcile`, `run show` and `cage-inspect` work for them. Reconcile only checks whether their processes are still alive; it never starts or interprets a Pi process. The columns `pi_pid` / `pi_starttime` keep their names.
- Your own `~/.pi`, `~/.hermes` and `~/.omp` are untouched; AgentBoard still hides `~/.pi/agent` and `~/.hermes` from every cage.

## Crash recovery

| situation | what happens |
|---|---|
| GUI closed while the agent runs | nothing; the run keeps going in tmux. Reopen the GUI and it reconciles. |
| an orchestrator, Challenge or chat session ends | its tmux session is removed (at once when no window is attached; otherwise when the last window goes away); the conversation stays on disk. A left-over window: `agentboard orchestrator close <session>` or "Close" in the Agents view. |
| the agent (omp) of a worker run exits | the runner records the exit code and cause and deletes the login token; the pane stays open (`remain-on-exit`) until you close it. |
| runner or agent killed | reconcile marks the run `interrupted` (both verifiably gone) or `unknown` (agent still alive), and deletes a leftover login token. |
| tmux server killed / machine rebooted | `interrupted`; no automatic resume. The worktree, branch, reports and the session log stay. |
| orchestrator or Challenge session killed / runner gone | `reconcile` marks it `interrupted` (or `unknown` if omp still seems alive) and deletes its login token; the omp session directory stays and the next open continues it. |
| a message to a worker that ended before it was delivered | shown as `delivery unknown`; never resent. |
| state unclear | `unknown`. A new run for the task is refused until you resolve it (`run mark`). |
| two writers change the same task | one wins; the other gets exit 4 / "modified concurrently". |

Worktrees and branches are never deleted by AgentBoard. Clean up with `git worktree remove` / `git branch -D` when you are done.

## Terminal and bspwm

`run terminal <r>` first tries to find an existing window of that run (WM_CLASS instance `ab-<run-id>`) via `bspc` + `xprop` and focuses it. It reports "focused" only if `bspc` confirms the focus; otherwise it opens a new Alacritty attached to the tmux session. `--print` shows the attach command for any other terminal. Inside: `Ctrl-b d` detaches without stopping the agent. Closing the window of an *idle* worker (waiting for you) ends it after about three seconds; a working one keeps running.
