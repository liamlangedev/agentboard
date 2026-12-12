# Operations

## Locations (XDG)

| what | default | override |
|---|---|---|
| config | `~/.config/agentboard/config.toml` (optional; defaults otherwise) | `AGENTBOARD_CONFIG` |
| data dir | `~/.local/share/agentboard/` | `paths.data_dir` or `AGENTBOARD_DATA_DIR` |
| database | `<data>/board.sqlite3` (WAL, mode 0600) | |
| run dirs | `<data>/runs/<run-id>/{input,output,artifacts,pi-agent,sessions,workspace,state}` | |
| worktrees | `<data>/worktrees/<project>/<task>/<run>/` | `paths.worktree_dir` |
| exports | `<data>/exports/` | `export --dir` |
| tmux config | `<data>/tmux.conf` (dedicated server `tmux -L agentboard`) | `tmux.socket` |

`agentboard config` prints the effective configuration as TOML; copy what you want to change into the config file.

Useful settings:

```toml
[pi]
model = "provider/model-id"                 # default: Pi's own default
autostart = true                            # send an initial "start the task" message

[cage]
required = true
network = true
git_metadata = "commit"     # commit | readonly | hidden
must_be_hidden = ["/home/me/secret-stuff"]

[terminal]
command = ["alacritty", "--class", "{class},{instance}", "-T", "{title}", "-e"]

[permissions]
allow_noninteractive_start = false   # legacy, ignored: every start needs a human confirmation
```

## Backup and restore

- `agentboard backup [--dest FILE]` writes a consistent copy (`VACUUM INTO`) to `<data>/backups/` and never overwrites.
- Restore: stop GUI/CLI, copy the backup over `board.sqlite3` (delete `-wal`/`-shm` files first).
- Exports (`agentboard export <p>`) are readable snapshots (JSON + Markdown), not a second source of truth.

## Migrations

Schema version lives in `PRAGMA user_version`. New versions only add migrations; data is never deleted by an update. A database written by a newer AgentBoard is refused, not modified.

## Crash recovery

| situation | what happens |
|---|---|
| GUI closed while Pi runs | nothing; the run keeps going in tmux. Reopen the GUI and it reconciles. |
| Pi exits | the runner records the exit code and cause; the pane stays open (`remain-on-exit`) until you close it. |
| runner or Pi killed | reconcile marks the run `interrupted` (both verifiably gone) or `unknown` (Pi still alive). |
| tmux server killed / machine rebooted | `interrupted`; no automatic resume. The worktree, branch, reports and Pi session log stay. |
| state unclear | `unknown`. A new run for the task is refused until you resolve it (`run mark`). |
| two writers change the same task | one wins; the other gets exit 4 / "modified concurrently". |

Worktrees and branches are never deleted by AgentBoard. Clean up with `git worktree remove` / `git branch -D` when you are done.

## Terminal and bspwm

`run terminal <r>` first tries to find an existing window of that run (WM_CLASS instance `ab-<run-id>`) via `bspc` + `xprop` and focuses it. It reports "focused" only if `bspc` confirms the focus; otherwise it opens a new Alacritty attached to the tmux session. `--print` shows the attach command for any other terminal. Inside: `Ctrl-b d` detaches without stopping Pi.
