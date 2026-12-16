<div align="center">

<img src="docs/assets/banner.svg" alt="AgentBoard: a local Kanban board for AI coding agents that stays under your control" width="100%">

<br>

[![CI](https://github.com/liamlangedev/agentboard/actions/workflows/ci.yml/badge.svg)](https://github.com/liamlangedev/agentboard/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/liamlangedev/agentboard?style=for-the-badge&label=release)](https://github.com/liamlangedev/agentboard/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-stable-dea584?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![egui](https://img.shields.io/badge/GUI-egui%200.31-fabd2f?style=for-the-badge)](https://github.com/emilk/egui)
[![SQLite](https://img.shields.io/badge/SQLite-WAL-83a598?style=for-the-badge&logo=sqlite&logoColor=white)](https://www.sqlite.org/)
[![bubblewrap](https://img.shields.io/badge/cage-bubblewrap-b8bb26?style=for-the-badge&logo=linux&logoColor=white)](https://github.com/containers/bubblewrap)
[![tmux](https://img.shields.io/badge/terminals-tmux-8ec07c?style=for-the-badge&logo=tmux&logoColor=white)](https://github.com/tmux/tmux)
[![License: MIT](https://img.shields.io/badge/license-MIT-d3869b?style=for-the-badge)](LICENSE)

![Linux](https://img.shields.io/badge/Linux-X11-282828?style=flat-square&logo=linux&logoColor=fabd2f)
![local-first](https://img.shields.io/badge/local--first-no%20server%20·%20no%20cloud-282828?style=flat-square)
![human in the loop](https://img.shields.io/badge/human--in--the--loop-you%20approve-282828?style=flat-square)
![Rust LOC](https://img.shields.io/badge/Rust-~28k%20lines-282828?style=flat-square)

**[Why](#-why-agentboard)** · **[How it works](#-how-it-works)** · **[Screenshots](#-screenshots)** · **[The cage](#-the-cage)** · **[Install](#-install)** · **[First task](#-first-task-end-to-end)** · **[Docs](#-documentation)**

<br>

### Your agents do the work. You decide what starts, what counts and what is done.

</div>

<br>

<p align="center">
  <img src="docs/assets/screenshots/board-wide.png" alt="The AgentBoard board: Ideas, Ready, In progress, Review and Done lanes with task cards" width="100%">
</p>

AgentBoard is a native desktop Kanban board (Rust + egui) for working with AI coding agents **without handing over the keys**. Every task gets its own git worktree and branch, every agent runs inside a **bubblewrap cage** in a **real terminal you can watch and talk to**, and nothing is ever marked done, merged or pushed unless **you** do it.

No server, no web dashboard, no cloud database. **One SQLite file is the source of truth.**

**Project knowledge.** Open **Knowledge** to connect research questions, hypotheses, experiments, evidence and decisions across tasks. Review agent proposals and outdated dependencies before relying on them. Workers receive a role-specific selection and can look up more within the project. Use `agentboard knowledge --help` for document import, export, task profiles and context history. [CLI reference](docs/cli.md)

<br>

## ✨ Why AgentBoard

<table>
<tr>
<td width="33%" valign="top">

### 🔒 Caged by default
Each run sees its workspace and nothing else: not your home directory, not `~/.ssh`, not your other projects, not the board database. If the cage can't be verified, the run **does not start**.

</td>
<td width="33%" valign="top">

### 🌿 One worktree per task
Code tasks run on their own branch `ab/<run>/<task>` in a separate worktree. Your checkout is only read and never changed. Overlapping edits between tasks get flagged.

</td>
<td width="33%" valign="top">

### 🖥️ Real terminals
Agents run as interactive `omp` sessions in tmux + Alacritty. Watch them, type to them, press Escape, close the window. Nothing runs where you can't see it.

</td>
</tr>
<tr>
<td width="33%" valign="top">

### ✅ You approve
A finished process, a report and a finished task are three different things. `done` only comes from **your** approval, after you've seen the diff, the tests as reported and every open evidence issue.

</td>
<td width="33%" valign="top">

### 🧭 An orchestrator per project
One resumable omp session per project plans with you through **typed board operations**. It creates ideas and *asks* for starts, and you grant them. It can't approve anything.

</td>
<td width="33%" valign="top">

### 🗄️ Honest by design
It shows `unknown` when it can't know something. Process identity is boot id + pid + start time, never a bare PID. Every change lands in an audit log, along with who made it.

</td>
</tr>
</table>

<br>

## 🧠 How it works

```mermaid
flowchart LR
    you(("🧑 You"))

    subgraph AB["AgentBoard · one SQLite file"]
        direction TB
        gui["🖼️ agentboard-gui<br/><sub>egui, native</sub>"]
        cli["⌨️ agentboard CLI<br/><sub>text + --json</sub>"]
        core["⚙️ agentboard-core<br/><sub>the only rules implementation</sub>"]
        gui --> core
        cli --> core
    end

    orch["🧭 Orchestrator<br/><sub>omp · caged · reads the project</sub>"]

    subgraph W["caged runs · tmux -L agentboard"]
        direction TB
        w1["🔒 omp worker<br/><sub>worktree A · branch ab/r1/t1</sub>"]
        w2["🔒 omp worker<br/><sub>worktree B · branch ab/r2/t2</sub>"]
    end

    you <-->|talk| orch
    you -->|"decide · start · approve"| gui
    orch -->|"typed board ops:<br/>ideas, start requests"| core
    core -->|"git worktree + bwrap"| W
    W -->|"reports · lifecycle signals"| core
    you <-.->|"watch and talk<br/>in a real terminal"| W

    classDef human fill:#fabd2f,stroke:#d79921,color:#1d2021,font-weight:bold
    classDef box fill:#282828,stroke:#504945,color:#ebdbb2
    classDef agent fill:#32302f,stroke:#b8bb26,color:#ebdbb2
    classDef orch fill:#32302f,stroke:#fabd2f,color:#ebdbb2
    class you human
    class gui,cli,core box
    class w1,w2 agent
    class orch orch
    style AB fill:#1d2021,stroke:#504945,color:#ebdbb2
    style W fill:#1d2021,stroke:#b8bb26,color:#b8bb26
```

GUI and CLI never implement rules themselves: both call the same `Board` methods in `agentboard-core` and share the same database. The GUI acts as `user@gui`. The CLI acts as `user` in an interactive terminal and as `script` otherwise. The orchestrator is always `orchestrator`.

### The life of a task

```mermaid
stateDiagram-v2
    direction LR
    [*] --> backlog: idea (you or the orchestrator)
    backlog --> ready: you mark it ready
    ready --> backlog
    ready --> in_progress: you start a caged run
    in_progress --> review: valid final report
    in_progress --> blocked
    blocked --> ready
    blocked --> in_progress
    review --> in_progress: back to work
    review --> done: ✅ only YOUR approval
    done --> [*]

    note right of review
        diff stats, merge state, overlaps,
        tests as reported, open evidence issues
    end note
```

### A run, step by step

```mermaid
sequenceDiagram
    autonumber
    actor You
    participant O as 🧭 Orchestrator
    participant B as ⚙️ Board
    participant R as tmux runner
    participant A as 🔒 omp (caged)

    You->>O: "Let's add CSV export"
    O->>B: create idea, request a start
    B-->>You: Needs you: 1 start request
    You->>B: Start (preview shows cage, model, login, devices)
    B->>R: new git worktree on its own branch
    R->>A: bwrap preflight ✔, then launch omp
    You-->>A: watch, type, steer in the terminal
    A->>B: agentboard_report (final report)
    B-->>You: Review: diff, evidence, open issues
    You->>B: Approve as done (or back to work)
    Note over B: nothing merged, nothing pushed, nothing deleted
```

<br>

## 📸 Screenshots

<table>
<tr>
<td width="50%" valign="top">
<img src="docs/assets/screenshots/task-review.png" alt="Task in review with the evidence block">
<p align="center"><b>Review</b>: what the review is bound to, the tests as reported, and what to check before you approve.</p>
</td>
<td width="50%" valign="top">
<img src="docs/assets/screenshots/start-preview.png" alt="Start preview dialog with cage, network and device chips">
<p align="center"><b>Start preview</b>: cage, network, exact omp version and hardware access, all <i>before</i> anything runs.</p>
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="docs/assets/screenshots/approve-done.png" alt="Approve completion dialog listing open issues">
<p align="center"><b>Approve as done</b>: open issues are listed, and completing anyway is recorded in the history.</p>
</td>
<td width="50%" valign="top">
<img src="docs/assets/screenshots/command-palette.png" alt="Command palette">
<p align="center"><b>Ctrl+K</b>: one palette for commands, projects, tasks and terminals.</p>
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="docs/assets/screenshots/overview.png" alt="Project overview with decisions and recent activity">
<p align="center"><b>Overview</b>: goal, repositories, open decisions, live agents and the audit trail.</p>
</td>
<td width="50%" valign="top">
<img src="docs/assets/screenshots/list.png" alt="Sortable list view of tasks">
<p align="center"><b>List</b>: every matching task, sortable, double-click to open.</p>
</td>
</tr>
</table>

<details>
<summary><b>🪟 Built for tiling window managers</b>: full screen, half tile and quarter tile each get their own layout</summary>
<br>
<p align="center">
<img src="docs/assets/screenshots/board-half.png" alt="Board in a half-width tile" width="48%">
&nbsp;
<img src="docs/assets/screenshots/projects.png" alt="Projects view" width="48%">
</p>

Colors and font come straight from your Alacritty config, so the board matches your terminal. The screenshots use a gruvbox-dark setup.
</details>

<br>

## 🔒 The cage

<p align="center">
  <img src="docs/assets/cage.svg" alt="What a caged run can and cannot see" width="100%">
</p>

Every run, the orchestrator and every Challenge is started from **explicit bind mounts only**, in new user/PID/IPC/UTS/cgroup namespaces, with an empty environment plus an allowlist, an empty tmpfs as `$HOME`, its own `/dev/pts`, and `--die-with-parent`. The omp binary is pinned by path, sha256 and version, and its settings are pinned and verified before every start. Agents get one login token for their run, and it is deleted when the run ends.

> [!IMPORTANT]
> AgentBoard is a local tool, not a formally verified sandbox. Network is **on** by default (configurable) and shown in every preview. The actor check keeps agents and scripts honest, but it is not a boundary against a hostile process running as your own user. The full threat model and its limits are in **[docs/security.md](docs/security.md)**.

<br>

## 🚫 What it deliberately does *not* do

|   | |
|---|---|
| 🙅 | It **never** marks a task done on its own. A finished process, a report and a finished task are three different things. |
| 🙅 | It **never** merges, pushes, deletes branches or worktrees, or installs packages. |
| 🙅 | It **never** silently starts an agent outside the cage. If the cage can't be verified, the run fails. |
| 🙅 | It **never** guesses. If it can't know something, it shows `unknown`. |
| 🙅 | It **never** restarts anything behind your back. `reconcile` only observes and records. |

<br>

## 📦 Install

**Requirements:** Linux x86_64 · `git` · `tmux` 3.2+ · `bubblewrap` · a terminal emulator (default: Alacritty) · a single `omp` binary (tested: 19.4.11).
Optional: `bspc` + `xprop` to focus existing terminal windows.

### Release binary

The tagged release ships both `agentboard` and `agentboard-gui`. The installer downloads the GitHub release archive, verifies its published SHA-256 checksum and installs both binaries into `~/.local/bin` by default.

On Ubuntu 24.04, install the GUI runtime libraries with `sudo apt install libgl1-mesa-dri libxkbcommon-x11-0`. The CLI does not require X11.

```sh
curl -fsSL https://raw.githubusercontent.com/liamlangedev/agentboard/main/scripts/install.sh | bash
agentboard doctor
```

Set `AGENTBOARD_INSTALL_DIR` if you want another destination. Set `AGENTBOARD_VERSION=v0.1.1` to install a specific release.

### Build from source

Requires stable Rust in addition to the runtime dependencies above.

```sh
git clone https://github.com/liamlangedev/agentboard.git
cd agentboard
cargo install --path crates/agentboard-cli   # -> agentboard  (CLI + tmux runner)
cargo install --path crates/agentboard-gui   # -> agentboard-gui
agentboard doctor                            # read-only environment check
```

`agentboard doctor` checks git, tmux, bwrap (with a real smoke test), the AppArmor userns setting, TIOCSTI, the omp binary *inside a test cage*, its flags, pinned settings and extension, devices, terminal, display and disk.

For the complete fresh-install path, see **[Getting started](docs/getting-started.md)**.

<br>

## 🚀 First task, end to end

This is the shortest complete lifecycle: register a real repository, create a task, inspect what will run, start the caged worker, review its result and explicitly approve completion.

```sh
# 1. Create the project and register your existing checkout.
agentboard project create "My tool" --goal "What it should achieve"
agentboard project add-repo p-xxxxxxxxxx ~/Projekte/my-tool --base main

# 2. Create one concrete, ready task.
agentboard task create p-xxxxxxxxxx "Add CSV export" --type code --repo g-xxxxxxxxxx \
    --goal "Export the table as CSV" --acceptance "targeted tests pass" --evidence "test output" --ready

# 3. Inspect the exact program, model, cage, network and device access first.
agentboard run preview t-xxxxxxxxxx

# 4. Start it. AgentBoard creates its branch/worktree and opens the real terminal.
agentboard run start t-xxxxxxxxxx

# 5. Follow work that needs your attention.
agentboard needs-you
agentboard changes p-xxxxxxxxxx

# 6. After the worker exits with a final report, request and inspect the review.
agentboard review request t-xxxxxxxxxx
agentboard review show t-xxxxxxxxxx

# 7. You decide whether the task is done.
agentboard review approve t-xxxxxxxxxx
```

The registered checkout stays in place. Code work happens in the task worktree. Completion approval records your decision in AgentBoard. Merge and push remain explicit git operations outside AgentBoard.

Or run **`agentboard-gui`**. GUI and CLI use the same core library and the same database, so you can create a task in one and continue in the other.

### Release and CI

[GitHub Actions](https://github.com/liamlangedev/agentboard/actions/workflows/ci.yml) runs the [first-task scenario](crates/agentboard-cli/tests/first_task.rs) as a named step: a temporary Git checkout, a real bubblewrap cage and tmux runner, a change with a final report and evidence, and explicit owner approval. The worker is a local stand-in; no model or login is needed. The test verifies that the original checkout remains unchanged.

CI also runs Clippy, the remaining workspace tests, a release build, and CLI and GUI smoke checks against the archive. Version tags repeat the workspace and package checks before publishing the Linux x86_64 archive and its SHA-256 checksum.

The current release history is in **[CHANGELOG.md](CHANGELOG.md)**.

<details>
<summary><b>🧭 Orchestrator, chats, resume and Challenges</b></summary>

<br>

One orchestrator per project: an omp session you talk to in a terminal. It can be resumed. The first open sends it the whole board state, and a resumed one gets only what changed.

```sh
agentboard orchestrator new "My tool"       # bare project (name only) + its orchestrator, which interviews you
agentboard orchestrator open p-xxxxxxxxxx   # attach to the live session, or start/continue it
agentboard run approve q-aaaaaaaaaa q-bbbbbbbbbb q-cccccccccc   # several start requests, one combined preview
agentboard changes p-xxxxxxxxxx             # what agents did since you last looked
agentboard run transcript r-xxxxxxxxxx      # read the conversation of an ended run (no model)
agentboard run chat r-xxxxxxxxxx            # go back into it: omp continues the old session, nothing is sent
agentboard run resume r-xxxxxxxxxx          # carry on: new run, same conversation and workspace
agentboard challenge t-xxxxxxxxxx "the claim you dispute"       # fresh read-only session for one claim
agentboard usage                            # provider windows + tokens per project (read only)
```

Every command accepts `--json` and has stable exit codes. See **[docs/cli.md](docs/cli.md)**.
</details>

<details>
<summary><b>⌨️ Keyboard</b></summary>

<br>

| Key | Action |
|---|---|
| <kbd>Ctrl</kbd>+<kbd>K</kbd> | Command palette: commands, projects, tasks, terminals |
| <kbd>1</kbd> <kbd>2</kbd> <kbd>3</kbd> <kbd>4</kbd> | Projects / Board / Agents / Settings |
| <kbd>/</kbd> | Search tasks across all pages |
| <kbd>F</kbd> / <kbd>L</kbd> | Toggle *Needs you* / live agents |
| <kbd>↑</kbd><kbd>↓</kbd><kbd>←</kbd><kbd>→</kbd> + <kbd>Enter</kbd> | Select / open a task |
| <kbd>PgUp</kbd> / <kbd>PgDn</kbd> | Previous / next nine tasks |
| <kbd>Space</kbd> / <kbd>T</kbd> | Preview / focus the terminal |
| <kbd>N</kbd> · <kbd>R</kbd> | New project or task · refresh |
| <kbd>Esc</kbd> | Close search, preview, filter or dialog / back |

</details>

<br>

## 🏗️ Under the hood

```mermaid
flowchart TB
    core["agentboard-core"]
    subgraph host["host"]
        direction LR
        db[("SQLite · WAL<br/>board.sqlite3")]
        git["git<br/><sub>argv only, hooks off on host calls</sub>"]
        tmux["tmux -L agentboard"]
    end
    core --> db
    core --> git
    core --> tmux
    tmux --> runner["agentboard runner (per run)"]
    runner --> bwrap["bwrap … omp<br/><sub>interactive TUI</sub>"]
    bwrap --> ext["agentboard-omp.ts<br/><sub>report tool + lifecycle signals</sub>"]
    core --> rundir["run dir<br/><sub>input/ output/ artifacts/ sessions/</sub>"]

    classDef c fill:#282828,stroke:#504945,color:#ebdbb2
    classDef g fill:#32302f,stroke:#b8bb26,color:#ebdbb2
    class core,db,git,tmux,runner,rundir c
    class bwrap,ext g
    style host fill:#1d2021,stroke:#504945,color:#a89984
```

| Crate | Role |
|---|---|
| `agentboard-core` | data model, schema + append-only migrations, transition rules, approvals, runs (start / reconcile / stop), cage plan + fail-closed preflight, omp harness, report ingest, git, tmux, review, overview, export, doctor |
| `agentboard-cli` | the `agentboard` binary: human text + `--json`, stable exit codes, hidden `runner` subcommand executed inside tmux |
| `agentboard-gui` | the `agentboard-gui` binary: projects, board, list, overview, task, agents and settings views, event driven (it idles when nothing changes) |
| `pi-extension/` | omp extensions for worker runs (`agentboard_report`) and for the advisory roles (`board_*` tools over a bridge socket) |

**Concurrency:** WAL, `BEGIN IMMEDIATE` writes, optimistic `version` checks, conditional transitions, and a partial unique index that guarantees **at most one possibly-live run per task**.

<br>

## 📚 Documentation

| | |
|---|---|
| 🚀 **[Getting started](docs/getting-started.md)** | install, doctor and one complete task lifecycle |
| 🏛️ **[Architecture](docs/architecture.md)** | components, data model, status model, design decisions, library choices |
| ⌨️ **[CLI reference](docs/cli.md)** | every command, JSON output, exit codes, actors |
| 🔒 **[Security](docs/security.md)** | cage design, what is visible inside, threat model and its limits |
| 🛠️ **[Operations](docs/operations.md)** | data locations, config, backup, migrations, crash recovery, tmux |
| 🧪 **[Acceptance](docs/acceptance.md)** | acceptance tests with results, measurements, known gaps |
| 📝 **[Changelog](CHANGELOG.md)** | user-visible release history |

<br>

## 🧪 Status

> [!NOTE]
> Built and tested on **Ubuntu 24.04 · X11 · bspwm · Alacritty**, with omp 19.4.11 as the only agent program. Hermes and Pi were removed at the cutover; old runs made with Pi stay readable as "pi (removed)". **[docs/acceptance.md](docs/acceptance.md)** says what was actually tested and what is still open.

<br>

<div align="center">

**MIT licensed** · made for people who want to *observe and steer* agents, not hand them the keys

<sub>⭐ If this is how you want to work with agents, star the repo.</sub>

</div>
