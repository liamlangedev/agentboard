# Getting started

This guide takes a fresh AgentBoard install through one complete task lifecycle.

## Install

For the tagged Linux x86_64 release:

```sh
curl -fsSL https://raw.githubusercontent.com/liamlangedev/agentboard/main/scripts/install.sh | bash
```

The installer verifies the release archive against its published SHA-256 file and installs `agentboard` and `agentboard-gui` into `~/.local/bin` by default. Set `AGENTBOARD_INSTALL_DIR` to choose another destination.

The GUI needs X11 and OpenGL. On Ubuntu 24.04, install its runtime libraries with `sudo apt install libgl1-mesa-dri libxkbcommon-x11-0`.

From a source checkout:

```sh
cargo install --path crates/agentboard-cli
cargo install --path crates/agentboard-gui
```

## Check the host

Run:

```sh
agentboard doctor
```

The doctor checks the tools and security assumptions AgentBoard relies on, including git, tmux, bubblewrap, the configured terminal, the omp binary and its AgentBoard extension.

Resolve failed checks before starting a worker. A failed cage preflight blocks the run instead of silently falling back to an uncaged process.

## Create a project around an existing repository

```sh
agentboard project create "Example project" --goal "Improve this repository with reviewed agent work"
```

Copy the project id printed by the create command, then register an existing git checkout:

```sh
agentboard project add-repo p-xxxxxxxxxx /absolute/path/to/repository --base main
```

Registering a repository does not move it or modify the checkout.

## Create one task

```sh
agentboard task create p-xxxxxxxxxx "Add CSV export" \
  --type code \
  --repo g-xxxxxxxxxx \
  --goal "Export the table as CSV" \
  --acceptance "targeted tests pass" \
  --evidence "test output" \
  --ready
```

## Preview before anything runs

```sh
agentboard run preview t-xxxxxxxxxx
```

The preview shows the exact omp program and model, cage state, network policy, hardware visibility and workspace before a process starts.

## Start and watch the worker

```sh
agentboard run start t-xxxxxxxxxx
```

AgentBoard creates a dedicated branch and worktree, starts the worker through the verified cage and opens the tmux-backed terminal. You can watch it and steer it directly.

Useful commands while it is active:

```sh
agentboard needs-you
agentboard changes p-xxxxxxxxxx
agentboard run list
```

## Review the result

After the worker exits with a final report, move the task to review and inspect the result:

```sh
agentboard review request t-xxxxxxxxxx
agentboard review show t-xxxxxxxxxx
```

The review surfaces the bound run and report, git state, reported tests, evidence gaps and overlapping files.

If the result is acceptable:

```sh
agentboard review approve t-xxxxxxxxxx
```

Only the owner can approve completion. AgentBoard leaves merge decisions with you; on its own it only pushes to private repositories (docs/operations.md, GitHub).

## Use the GUI for the same flow

```sh
agentboard-gui
```

The GUI and CLI call the same core rules and use the same database. A task created in one appears in the other.

## After the first task

- `agentboard orchestrator new "Project name"` starts a resumable project-level planning session.
- `agentboard run resume <run>` continues an ended worker with the same conversation and workspace.
- `agentboard run transcript <run>` opens a read-only conversation view.
- `agentboard challenge <task-or-report> "claim"` starts an independent read-only challenge session.
- `agentboard backup` and `agentboard export <project>` provide local backup and export paths.

See `docs/cli.md`, `docs/security.md` and `docs/operations.md` for exact behavior and operational details.
