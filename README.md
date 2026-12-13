# AgentBoard

A local, native Kanban board (Rust + egui) for working with AI agents **under your control**:

- **you** decide, review and approve;
- the **orchestrator** (an omp session per project, in a terminal) plans and coordinates with you through typed board operations;
- **omp** agents do the hands-on work in real terminal windows (tmux + Alacritty under bspwm) that you can watch and talk to;
- every code task runs in its **own git worktree and branch**;
- every run is **caged with bubblewrap**: it sees its workspace, not your other projects or personal files.

No server, no web dashboard, no cloud database. One SQLite file is the source of truth.

> Status: Ubuntu 24.04 · X11 · bspwm. Hermes and Pi were removed at the cutover (omp is the only agent program); runs made with Pi stay readable as "pi (removed)". See [docs/acceptance.md](docs/acceptance.md) for what was actually tested and what is still open.

## What it deliberately does *not* do

- It never marks a task done on its own. A finished process, a report and a finished task are three different things.
- It never merges, pushes, deletes branches/worktrees or installs packages.
- It never starts an agent outside the cage silently. If the cage cannot be verified, the run fails.
- It shows `unknown` when it cannot know something, instead of guessing.

## Install

Requirements: Rust (stable), `git`, `tmux` (3.2+), `bubblewrap`, a terminal emulator (default: Alacritty), a single `omp` binary (tested: 19.4.11). Optional: `bspc` + `xprop` for focusing existing terminal windows.

```sh
cargo install --path crates/agentboard-cli   # -> agentboard  (CLI + tmux runner)
cargo install --path crates/agentboard-gui   # -> agentboard-gui
agentboard doctor                            # read-only environment check
```

## Quick start

```sh
agentboard project create "My tool" --goal "What it should achieve"
agentboard project add-repo p-xxxxxxxxxx ~/Projekte/my-tool --base main   # only read, never modified; your command, the orchestrator cannot run it
agentboard task create p-xxxxxxxxxx "Add CSV export" --type code --repo g-xxxxxxxxxx \
    --acceptance "unit tests pass" --evidence "test output" --ready
agentboard run start t-xxxxxxxxxx           # starts it and opens a terminal (`run preview` shows the permissions first)
agentboard overview p-xxxxxxxxxx            # compact view (what the orchestrator reads)
agentboard review show t-xxxxxxxxxx         # diff stats, merge state, overlaps, evidence gaps
agentboard review approve t-xxxxxxxxxx      # your explicit approval (one command; agents are refused)
```

One orchestrator per project (an omp session you talk to in a terminal, resumable; the first open sends it the board state, a resumed one only what changed):

```sh
agentboard orchestrator new "My tool"       # bare project (name only) + its orchestrator, which interviews you
agentboard orchestrator open p-xxxxxxxxxx   # attach to the live session, or start/continue it
agentboard run transcript r-xxxxxxxxxx      # read the conversation of an ended run (no model)
agentboard run chat r-xxxxxxxxxx            # go back into it: omp continues the old session, nothing is sent
agentboard run resume r-xxxxxxxxxx          # carry on: a new run of the same task, same conversation and workspace, nothing is sent
agentboard changes p-xxxxxxxxxx            # what agents did since you last looked (raw events)
agentboard run approve q-aaaaaaaaaa q-bbbbbbbbbb q-cccccccccc   # several start requests, one combined preview and one command
agentboard challenge t-xxxxxxxxxx "the claim you dispute"       # fresh read-only session for one claim and its evidence
```

Or just run `agentboard-gui`. GUI and CLI use the same core library and the same database.

The GUI is designed for tiled windows: full screen, a half tile (50% width) and a quarter tile (50% width × 50% height) each get a fitting layout. Colors and font are read from your Alacritty configuration.

## Documentation

- [docs/architecture.md](docs/architecture.md): components, data model, status model, design decisions and library choices
- [docs/cli.md](docs/cli.md): command reference, JSON output, exit codes, actors
- [docs/security.md](docs/security.md): cage design, what is visible inside, threat model and limits
- [docs/operations.md](docs/operations.md): data locations, backup, migrations, crash recovery, tmux
- [docs/acceptance.md](docs/acceptance.md): acceptance tests with results, measurements, known gaps

## License

MIT
