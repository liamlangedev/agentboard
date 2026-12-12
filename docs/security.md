# Security: cage, permissions, limits

AgentBoard is a local tool, not a formally verified sandbox. This page says exactly what the cage does, how it was tested, and where it ends.

## The cage (bubblewrap)

Every caged run is built from explicit bind mounts only:

| inside | access | why |
|---|---|---|
| `/usr` (+ `/bin`, `/lib`, `/lib64`, `/sbin` symlinks) | ro | programs and libraries |
| selected `/etc` files (resolv.conf, hosts, nsswitch, ssl, ca-certificates, passwd, group, ld.so.cache, alternatives, localtime, gitconfig, mime.types) | ro | DNS, TLS, user names |
| `/opt/pi`, `/opt/node` | ro | the managed Pi release and its Node.js |
| the workspace (worktree, registered folder, or empty private dir) at its real path | **rw** | the task's work |
| git common dir | ro | history, all branches, config, hooks |
| `objects/`, the run's own `refs/heads/ab/<run>/`, its reflog dir, the worktree's metadata dir | **rw** | so Pi can commit on its own branch |
| `/agentboard/in` | ro | task brief |
| `/agentboard/out`, `/agentboard/artifacts`, `/agentboard/sessions` | **rw** | reports/events, evidence, Pi session log of this run only |
| `/agentboard/pi-agent` (+ `models.json` from `~/.pi/agent`, ro) | rw / ro | curated Pi config; **models.json contains your provider API key** |
| `/agentboard/ext/agentboard.ts` | ro | AgentBoard Pi extension |

Also: new user/PID/IPC/UTS/cgroup namespaces (`--unshare-all`), network shared (`--share-net`, configurable), private `/tmp`, `$HOME` is an empty tmpfs, minimal `/dev`, empty environment plus a fixed allowlist (`--clearenv`), `--die-with-parent`.

Not visible: your home directory contents, `~/.ssh`, `~/.gnupg`, `~/.config`, `~/.hermes`, `~/.pi/agent` (except the mounted `models.json`), `~/Schreibtisch`, `~/Projekte`, other runs, the board database, the X11 socket, `/run/user`, hardware devices.

## Fail-closed preflight

Before Pi starts (in `run start` and again inside the runner), the same cage runs a probe that must find: the workspace writable, the brief readable, `/usr` read-only, every path of a must-be-hidden list **absent**, and no hardware device nodes. Any failure, or a missing/unusable `bwrap`, marks the run `failed` and **Pi is not started**. There is no automatic uncaged fallback. An uncaged start exists only as an explicit, typed user decision and is flagged `UNCAGED` in the GUI, CLI, overview, export and evidence issues.

## Tested on this machine

See [acceptance.md](acceptance.md) for full output. Summary:

- canary file in `$HOME` and a file in `~/Projekte/...` → hidden; DB, `~/.ssh`, `~/.pi/agent`, `~/.hermes`, `~/.config` → hidden;
- workspace writable, `/usr` read-only;
- `.git/config`, `.git/hooks/*`, `.git/HEAD`, `packed-refs`, other branches' refs → read-only; `objects/` writable;
- a commit by Pi inside the cage landed on its own branch; `main` and the original checkout stayed untouched;
- replacing `bwrap` with a non-isolating fake → preflight failed, Pi not started, task returned to ready;
- missing `bwrap` → start refused before anything was created.

## Human confirmation

Actor names are audit labels, not authority. Privileged actions require a GUI confirmation or an answer on the controlling terminal; flags, environment variables, JSON, reports and `--yes` cannot provide it. Confirmation is bound to the displayed action and its relevant state, is single-use, and must be repeated if that state changes. Start requests remain available to agents, but do not grant permission to start. In the GUI, the start and completion dialogs already show everything the confirmation covers, so their button is the confirmation; it only counts if the board still matches what the dialog shows. Other actions open a short review dialog first. Used confirmation ids are kept for 30 days.

## Known limits (honest list)

1. **Credentials + network.** Pi needs your provider key and network. Whatever is readable inside the cage (including `models.json` with the key) could be sent out by a malicious or manipulated agent. The cage reduces *what* is readable; it does not prevent exfiltration of that.
2. **Git metadata.** The full history and all branches of a registered repository are readable. The shared object store is writable (for commits), so a hostile agent could add or corrupt objects. Remote URLs with embedded credentials would be readable; the start preview warns if it finds any.
3. **Worktree contents are agent-controlled.** Anything you later *run* from the worktree (Makefiles, scripts, tests) runs as you, outside the cage. Review before executing. Host-side git calls by AgentBoard disable hooks and fsmonitor; your own manual git calls do not.
4. `extensions.worktreeConfig`: if a repo enables it, the agent can write per-worktree git config that affects git commands *you* run there. The preview warns.
5. **Same Unix user.** GUI and terminal confirmations prevent instructed or accidental misuse through ordinary interfaces, not a hostile local process running as you with access to the database or terminal.
6. **Uncaged runs and the runner itself** are outside the cage by definition.
7. Terminal injection (TIOCSTI) is disabled by the kernel here (`dev.tty.legacy_tiocsti=0`); `doctor` warns if that changes. AgentBoard does not use `--new-session` because it would break interactive terminal handling.
8. No automatic secret detection is promised. Reports and events are stored as written by the agent (size- and schema-checked).

## Hermes

The Hermes skill is a behaviour description, not a security mechanism. Hermes can open decisions, send run reports and request starts; privileged actions need a human confirmation.
