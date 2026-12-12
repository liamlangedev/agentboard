# Operations

## Locations (XDG)

| what | default | override |
|---|---|---|
| config | `~/.config/agentboard/config.toml` (optional; defaults otherwise) | `AGENTBOARD_CONFIG` |
| data dir | `~/.local/share/agentboard/` | `paths.data_dir` or `AGENTBOARD_DATA_DIR` |
| database | `<data>/board.sqlite3` (WAL, mode 0600) | |
| run dirs | `<data>/runs/<run-id>/{input,output,artifacts,sessions,workspace,state}` plus `pi-agent/` (Pi runs) or `omp-agent/`, `omp-logs/`, `credentials/` (omp runs; `credentials/token` exists only while the run lives) | |
| worktrees | `<data>/worktrees/<project>/<task>/<run>/` | `paths.worktree_dir` |
| exports | `<data>/exports/` | `export --dir` |
| tmux config | `<data>/tmux.conf` (dedicated server `tmux -L agentboard`) | `tmux.socket` |

`agentboard config` prints the effective configuration as TOML; copy what you want to change into the config file.

Useful settings:

```toml
[pi]
model = "provider/model-id"                 # default: Pi's own default
autostart = true                            # send an initial "start the task" message

[run]
harness = "pi"              # default agent for new runs: pi | omp (per run: --harness / start dialog)

[omp]
model = "openai-codex/gpt-6-luna"           # required for omp runs: there is no default model
thinking = "high"                           # optional: off minimal low medium high xhigh max auto
# binary = "/home/me/.local/bin/omp"        # default: ~/.local/bin/omp, then PATH
# credential_provider = "openai-codex"      # default: the provider part of the model; "none" = no login
# credential_env = "OPENAI_CODEX_OAUTH_TOKEN"  # variable omp reads the token from; known for openai-codex only
# credential_command = ["my-secret-tool", "get", "omp"]   # default: `omp token <provider>`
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
allow_noninteractive_start = false   # legacy, ignored: every start needs a human confirmation
```

## omp: first use

1. `omp login <provider>` once in a normal terminal (your own omp). AgentBoard never reads or copies that login store; for each run it asks `omp token <provider>` on the host and hands the cage one token (see `security.md`).
2. Put `model` (and, for a provider other than `openai-codex`, `credential_env`) into the `[omp]` section, then run `agentboard doctor`: the omp lines must be `ok` (binary and sha256, flags, settings, extension loads).
3. Start with `agentboard run start <task> --harness omp` or choose omp in the start dialog. Type the confirmation after reading the agent, program, model, login and devices lines.
4. omp is pinned by hash per run: updating omp changes the sha256 and the next preview shows it; a version other than 19.4.11 is flagged "not tested". Repeat the functional tests (`cargo test --workspace`) after an update. omp's own update check is switched off in runs.
5. Hot-plugged devices appear for runs started afterwards. Serial ports need your user in `dialout` (and cameras in `video`); AgentBoard does not change groups: `sudo usermod -aG dialout $USER`, then log in again.

## Backup and restore

- `agentboard backup [--dest FILE]` writes a consistent copy (`VACUUM INTO`) to `<data>/backups/` and never overwrites.
- Restore: stop GUI/CLI, copy the backup over `board.sqlite3` (delete `-wal`/`-shm` files first).
- Exports (`agentboard export <p>`) are readable snapshots (JSON + Markdown), not a second source of truth.

## Migrations

Schema version lives in `PRAGMA user_version`. New versions only add migrations; data is never deleted by an update. A database written by a newer AgentBoard is refused, not modified.

## Crash recovery

| situation | what happens |
|---|---|
| GUI closed while the agent runs | nothing; the run keeps going in tmux. Reopen the GUI and it reconciles. |
| the agent (Pi or omp) exits | the runner records the exit code and cause and deletes the login token; the pane stays open (`remain-on-exit`) until you close it. |
| runner or agent killed | reconcile marks the run `interrupted` (both verifiably gone) or `unknown` (agent still alive), and deletes a leftover login token. |
| tmux server killed / machine rebooted | `interrupted`; no automatic resume. The worktree, branch, reports and Pi session log stay. |
| state unclear | `unknown`. A new run for the task is refused until you resolve it (`run mark`). |
| two writers change the same task | one wins; the other gets exit 4 / "modified concurrently". |

Worktrees and branches are never deleted by AgentBoard. Clean up with `git worktree remove` / `git branch -D` when you are done.

## Terminal and bspwm

`run terminal <r>` first tries to find an existing window of that run (WM_CLASS instance `ab-<run-id>`) via `bspc` + `xprop` and focuses it. It reports "focused" only if `bspc` confirms the focus; otherwise it opens a new Alacritty attached to the tmux session. `--print` shows the attach command for any other terminal. Inside: `Ctrl-b d` detaches without stopping the agent. Closing the window of an *idle* worker (waiting for you) ends it after about three seconds; a working one keeps running.
