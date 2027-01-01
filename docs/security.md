# Security: cage, permissions, limits

AgentBoard is a local tool, not a formally verified sandbox. This page says exactly what the cage does, how it was tested, and where it ends.

## The cage (bubblewrap)

Every caged run is built from explicit bind mounts only:

| inside | access | why |
|---|---|---|
| `/usr` (+ `/bin`, `/lib`, `/lib64`, `/sbin` symlinks) | ro | programs and libraries |
| selected `/etc` files (resolv.conf, hosts, nsswitch, ssl, ca-certificates, passwd, group, ld.so.cache, alternatives, localtime, gitconfig, mime.types) | ro | DNS, TLS, user names |
| `/opt/omp/omp` | ro | the omp program, exactly the file whose path, sha256 and version the start showed |
| the workspace (worktree, registered folder, or empty private dir) at its real path | **rw** | the task's work |
| git common dir | ro | history, all branches, config, hooks |
| `objects/`, the run's own `refs/heads/ab/<run>/`, its reflog dir, the worktree's metadata dir | **rw** | so the agent can commit on its own branch |
| `/agentboard/in` | ro | task brief |
| `/agentboard/out`, `/agentboard/artifacts`, `/agentboard/sessions` | **rw** | reports/events, evidence, the session log of this run only |
| `/agentboard/omp-agent`, `$HOME/.omp/logs` | rw | omp's own config.yml (pinned settings only), databases, caches, and its log files, all of this run only. Nothing of your `~/.omp` is mounted. |
| `/agentboard/cred/token` | ro, **[CREDENTIALS]** | one access token of your provider login for this run, deleted when the run ends |
| `/agentboard/ext/agentboard-omp.ts` | ro | the AgentBoard extension |
| hardware nodes (`cage.devices = "all"`) | `--dev-bind` | serial, USB, hidraw, i2c, spi, gpio, video and sound nodes that exist at start; see below |

Also: new user/PID/IPC/UTS/cgroup namespaces (`--unshare-all`), network shared (`--share-net`, configurable), private `/tmp`, `$HOME` is an empty tmpfs, a minimal `/dev` of its own (null, zero, random, tty, **its own** `/dev/pts` and `/dev/shm`) plus the hardware nodes below, empty environment plus a fixed allowlist (`--clearenv`), `--die-with-parent`.

Not visible: your home directory contents, `~/.ssh`, `~/.gnupg`, `~/.config`, `~/.hermes`, `~/.omp`, `~/.pi/agent` (Pi is no longer used; still hidden), `~/Schreibtisch`, `~/Projekte`, other runs, the board database, the X11 socket, `/run/user`, `/sys`, block devices, the host's `/dev/pts` and `/dev/shm`, `/dev/input`, `/dev/dri`.

## Advisory sessions: orchestrator and Challenge

Both run in a bubblewrap cage built by `cage::advisory_plan`, with the same fail-closed preflight, pinned omp flags and settings, program hash check and login hand-over as workers (see "omp login"). Differences:

| inside | access | why |
|---|---|---|
| `/agentboard/scratch` | **rw** | its own working directory, the only place it can write besides omp's own state |
| `/agentboard/out`, `/agentboard/omp-agent`, `$HOME/.omp/logs`, `/agentboard/sessions` | rw | lifecycle events and answers, omp's own state, its session (the orchestrator's persists and is continued) |
| `/agentboard/in` | ro | system prompt, opening message (the board state), the Challenge pack |
| the project's repositories and folders (real paths), `<data>/worktrees/<project>` | ro | the orchestrator reads the project; the worktrees show what workers did |
| `/agentboard/bridge` | ro | the socket of the board bridge (orchestrator only) |
| `/agentboard/evidence/<run>` and the runs' worktrees | ro | the primary evidence of a Challenge |
| `/agentboard/cred/token`, `/agentboard/ext/agentboard-advisor.ts`, `/opt/omp/omp` | ro | login of this session, extension, program |

No database (its path is on the must-be-hidden list and checked by the probe), no git write access, no hardware, no other project, no other run, no `sessions/` of workers. Network stays on (as everywhere; the token and the read-only files could be sent out).

**Resume (step 10).** `run resume` is the owner's action like `run start` (`user` only; the preview is shown first; an agent label is refused and there is no request flow). The new run gets the same cage rules as any worker run (own run directory, `input/` read-only, `output/` for reports, a fresh login hand-over, hardware per `[cage] devices`), with the OLD workspace mounted writable: the preview names it and whether it exists, and the start is refused while another live run uses it. Grants of the old run (`--ro/--rw`) are not repeated. The old session log is copied, never mounted into the new cage, so the new run cannot alter the old run's files. A resumed conversation continues with whatever the old session contained, including text an earlier tool result or web page put there: it is as untrusted as it was.

**Reopened chats (step 8).** `run chat` is the owner's action (it hands the login to a session and spends quota). The chat's cage is the advisory cage: no board database, no bridge, no hardware, no board tools; read-write only the old workspace (while it exists) and its own scratch; the old run's `input/` and `output/` are not mounted, so it cannot write reports or events into the run; the old run's `sessions` directory is read-write because omp continues the session there. Grants the old run had (`--extra-rw/ro`) are not repeated. The owner's message to a live orchestrator (`orchestrator message`) is a read-only file inside the cage, labelled as coming from the owner through the board; only the owner (actor `user`) can queue one, and an agent that writes such a file itself gets nowhere (the file directory is read-only inside the cage and ids are checked against the board's own record).

**What the bridge can and cannot do.** The orchestrator's only way to change the board is the bridge (see `architecture.md` for the operations). It runs as `orchestrator@bridge`; the project is fixed by the session record; ids of other projects answer "not found"; undefined arguments and unknown operations are refused and logged (`orchestrator.refused`). There is no operation for what belongs to the owner. Text the orchestrator reads (task texts, reports, files, web pages) cannot make it do those things: starts it requests wait for the owner's combined preview, decisions stay open, tasks never reach done through it, it cannot register paths, and **it creates ideas only**: `task_create` always makes a `backlog` task, `task_move` can only send a task back to `backlog`, `task_update` cannot change a status, so only the owner marks a task ready. It can still do harmful things inside its rights: write misleading tasks, open noisy decisions, queue many start requests, message workers with text that looks authoritative (it is labelled as an agent's message and cannot carry the owner's approval, but a worker may still follow it), or ask the host to create new folders below the projects directory (each is a new, empty git repository; existing paths are never taken over). Everything it creates or changes is shown to you as "new from orchestrator" until you open it, and listed in the change feed (see below).

**Registering paths is the owner's.** `project add-repo` and `add-folder` (CLI and GUI) work only for the actor `user`: registering widens what agents of a project can read, and for folders without a repository what a run writes directly. The only registration without one is the host-created new folder above. A task's `workdir` through the bridge must lie in a registered folder. Not closed: the CLI's `task create --workdir <any existing directory>` (used by Hermes, which is removed in step 7) still accepts any directory, as before.

**Challenge isolation.** It gets the claim, the reports that make the claim, diffs and the runs' artifacts and worktrees, never the author's omp session, logs, event file or terminal. Whether the *content* of reports or artifacts quotes the transcript is outside what the board can check.

**Messages.** The message file is written by the host into a directory the worker's cage sees read-only; the extension reads it. A message is untrusted data for the worker, labelled with its sender; it is never typed into the terminal.

**Project knowledge.** Starting a worker grants read access to that project's knowledge, including source text, proposals and old findings. Its input directory contains a run-specific socket. Only `knowledge_search` and `knowledge_get` are permitted there. The host selects the project and snapshot session. Roles rank context and do not restrict access. Keep secrets and records a worker must not see out of the project. Archiving hides a project from default lists without revoking access by ID.

**Agent proposals.** Workers can include typed items in reports. Only a project’s orchestrator bridge can submit a batch from a conversation. The host checks task and link targets against that project and assigns the origin and `proposed` status. Agents cannot approve, rewrite or link entries. A rejected item invalidates its whole submission. References, statements of observation and suggested relations are untrusted text. AgentBoard neither follows references nor treats them as verified evidence. Audit rankings grant no permissions.

**Retention.** Project knowledge, extraction records and context snapshots persist in SQLite and its backups. A batch can include an agent’s interpretation of a conversation. The audit reads project records locally. When called through the orchestrator, its response is also recorded as a context snapshot and may reach the model provider.

## Hardware devices (`cage.devices`)

Owner decision: all hardware devices are open to every run, with no picker. With `devices = "all"` (default) the cage gets every node of these classes that exists when the start is previewed: serial (`ttyUSB*`, `ttyACM*`, `ttyS*`, `ttyAMA*`, `rfcomm*`, `/dev/serial`), USB (`/dev/bus/usb`), `hidraw*`, `i2c-*`, `spidev*`, `gpiochip*`, video (`video*`, `media*`, `v4l-subdev*`, `/dev/v4l`) and sound (`/dev/snd`). Nodes are passed whether or not your user may open them now; group membership decides (serial ports need `dialout`, cameras `video`; AgentBoard changes neither groups nor udev rules). The start preview says so (`devices: all hardware: …`), with the list. A running cage sees what existed at its start, except that `/dev/bus/usb` shows later USB nodes live; restart the run to pick up other new devices. `devices = "none"` hides all of it.

Consequences you accepted: a run can use camera and microphone, can read raw HID reports (`hidraw` includes input hardware that exposes one), can flash, erase or power-cycle connected boards and debug probes, and can drive buses (I2C, SPI, GPIO) of the machine. Never passed: block devices (disks), `/dev/input` (keyboards), `/dev/dri` and `/dev/fb*` (screen), `uinput`/`uhid`, `/dev/mem`, `/dev/kmsg`, TPM, MTD flash, and the host's `/dev/pts` and `/dev/shm`. `/sys` is not mounted, so tools that enumerate devices through sysfs (`lsusb`, `udevadm`, parts of `pyserial`'s port listing) see less than the device nodes allow.

## Fail-closed preflight

Before the agent starts (in `run start` and again inside the runner), the same cage runs a probe that must find: the workspace writable, the brief readable, `/usr` read-only, every path of a must-be-hidden list **absent**, nothing in `/dev` except the cage's own entries and the planned hardware nodes (deny by default), and no block device. Any failure, or a missing/unusable `bwrap`, marks the run `failed` and **the agent is not started**. For omp the start is also refused when the binary is missing, when `omp --help` lacks a flag AgentBoard relies on (omp silently treats an unknown flag as an extension flag), when omp does not report a pinned setting back as recognised and applied, when the login token cannot be fetched, or when the program no longer matches what the start preview showed (path, sha256 and version; the runner hashes it again). There is no automatic uncaged fallback. An uncaged start exists only as an explicit option of the owner's start and is flagged `UNCAGED` in the GUI, CLI, overview, export and evidence issues.

## Tested on this machine

See [acceptance.md](acceptance.md) for full output. Summary:

- canary file in `$HOME` and a file in `~/Projekte/...` → hidden; DB, `~/.ssh`, `~/.pi/agent`, `~/.hermes`, `~/.config` → hidden;
- workspace writable, `/usr` read-only;
- `.git/config`, `.git/hooks/*`, `.git/HEAD`, `packed-refs`, other branches' refs → read-only; `objects/` writable;
- a commit by the agent inside the cage (recorded when Pi was still a worker) landed on its own branch; `main` and the original checkout stayed untouched;
- replacing `bwrap` with a non-isolating fake → preflight failed, the agent not started, task returned to ready;
- missing `bwrap` → start refused before anything was created.

Tested for omp 19.8.6 without any model call (`cargo test --workspace`; the tests use a stand-in script, and the installed omp with a scripted provider and a fake login):

- the real omp starts in the cage with only AgentBoard's extension, `agentboard_report` is registered, `task` stays enabled; `~/.omp` and `~/.pi` are invisible, no `agent.db` is visible, and without the handed-over token omp has no credential at all (`omp models` shows none; with the token from the mount it shows the provider's models);
- a workspace carrying `.omp/extensions/x.ts`, `.omp/hooks/pre/x.ts`, `.mcp.json` and `AGENTS.md` loads none of it (as a control, the same files are all loaded when the restrictions are switched off by hand);
- a scripted turn through the real omp: reports and lifecycle events arrive, a sub-agent's `agentboard_report` call fails (tool not found), and the provider receives only the scripted requests (without the pinned settings omp sends one extra billed request after every turn, a "composer prediction");
- devices: existing host nodes (`/dev/ttyS0`, `/dev/bus/usb`, … whatever the machine has) are visible as device nodes with `all`, none is visible with `none`, the cage's `/dev/pts` and `/dev/shm` are its own, no block device is ever visible;
- a plot is saved (`matplotlib`, PNG) inside the cage without setup.

## What protects you (there is no confirmation layer)

AgentBoard used to ask for a confirmation (a GUI click or a typed answer on the terminal) before every privileged action. That layer is gone: every action of yours in the GUI or the CLI simply runs, one click or one command, no prompt, no terminal needed. It was removed because the risk you care about is not a clever attack on the board but **drift through too much autonomy**: agents quietly accumulating work you did not ask for. What protects you now:

1. **The cage.** Workers and advisory sessions run in bubblewrap with explicit mounts, no board database, no other project (see above).
2. **Agents have no database access and no CLI.** Workers write report and event *files*; the orchestrator talks to a bridge of typed operations; a Challenge has neither. Only the host process reads and writes the board.
3. **The bridge allowlist.** There is no operation to decide, supersede, start, force, approve, mark done, stop, mark a run, register a path, go uncaged or touch another project; unknown operations and arguments are refused and logged.
4. **Ideas only.** What the orchestrator creates is `backlog` and cannot be made `ready` or changed in status by it; only you mark a task ready, start runs, decide and complete.
5. **Actor checks in the core.** The actor `user` (the GUI, and the CLI in a terminal or with `--actor user`) is trusted. Any other actor (`orchestrator`, `agent`, `script`, a Challenge) is refused for deciding (including recording a decision with an outcome), superseding, forcing a transition, approving completion, marking or stopping or closing a run, starting runs, orchestrators and Challenges, approving or rejecting start requests, registering paths and writing a report as the owner. A refusal exits with code 5 and is not a prompt. Start requests remain available to agents; they grant nothing.
6. **Visibility.** Whatever a non-owner actor creates or changes on a task or a decision is marked until you open it: the chip "new from orchestrator" on the board card, in the task view and in `task list` / `task show`, plus one lowest-priority line in "Needs you" (`new from agents: N tasks, M decisions`) that never blocks anything. The change feed ("Since you last looked" on the project board, `agentboard changes`) lists the raw events since you last opened the project, grouped by actor and kind: new and changed tasks, decisions opened, reports received, runs started and ended, messages sent. A resumed orchestrator is told the same delta. Nothing is summarised.
7. **Data checks that stay.** A review is stale when the selected final report, the state of the work or the evidence issues changed since you looked (`review is stale, look again`), the start preview in the GUI is refused when it changed after it was shown, and the done dialog still lists the open evidence issues and wants them acknowledged. These are consistency checks of what you read, not approvals.

**The same-user limit, honestly.** The actor is a label that the caller supplies (`--actor`, `AGENTBOARD_ACTOR`); the actor `user` is simply trusted, as it originally was. Everything runs as your Unix user. Any process of yours that can run `agentboard --actor user ...`, write to the database, or drive the GUI can do anything you can. That includes an uncaged run, a shell an agent started outside its cage by other means, a script you installed and anything with your session. The actor checks keep Hermes, the orchestrator, workers and scripts honest and make mistakes of those roles impossible by construction; they do not defend against a hostile process of your own user, and the earlier confirmation layer could not either (it only stopped instructed misuse through the ordinary interfaces). If you want a hard boundary there, run the agents under another Unix user; AgentBoard does not do that.

## Candidates and proposals (step 4)

Work folders are agent-written. The candidate capture reads them without following symlinks (the opened descriptor is checked against the tree), records a link out of the tree as rejected and never copies contents. Proposals are text from the agent: they become backlog tasks only through the owner's `proposal keep`; agent actors are refused.

## GitHub (what is sent where)

`gh` and `git push` run on the host, never in a cage, as argv without a shell, with `GIT_TERMINAL_PROMPT=0` and git hooks disabled (as for every host-side git call). What leaves the computer: the git objects of the pushed commits (to your own private GitHub repository) and the repository name (the folder name). `gh auth status`, `gh repo create` and `gh repo view` talk to GitHub with the login `gh` already has; AgentBoard reads, stores and prints no token (`doctor` reports only "logged in" or not). Pushes are plain: no force, no deletion; automatic pushes go only to a remote `gh` confirms is private, and only `ab/...` branches plus the main branch of repositories AgentBoard published itself. The address checked is the one git pushes to; several push addresses are refused. A public repository is never created automatically (`visibility = "public"` is refused). A local scan for secrets and 50 MB blobs runs before every push; it is a cheap net, not a guarantee, so keep credentials out of repositories anyway. Switch everything off with `AGENTBOARD_GITHUB=off` (wins over the config) or `[github] enabled = false`; then no `gh` or `git push` is ever started. This repository's `.cargo/config.toml` sets the switch for all cargo runs.

## Usage display (step 6)

Read only. The one external act is running the host's `omp usage --json`, which makes omp contact the provider with the login omp already has in `~/.omp`; AgentBoard passes no credential, reads no credential file, and discards account emails and ids from the output (they are not stored, logged or shown). It is never run inside a cage. Session journals are read from the run directory only. No new privileged action.

## Known limits (honest list)

1. **Credentials + network.** The agent needs your provider login and network. Whatever is readable inside the cage could be sent out by a malicious or manipulated agent. The cage reduces *what* is readable; it does not prevent exfiltration of that. For Pi that is `models.json` with the provider API key. For omp it is one access token (see "omp login" below). There is no auth proxy and no network-isolated mode in this version.
2. **Git metadata.** The full history and all branches of a registered repository are readable. The shared object store is writable (for commits), so a hostile agent could add or corrupt objects. Remote URLs with embedded credentials would be readable; the start preview warns if it finds any.
3. **Worktree contents are agent-controlled.** Anything you later *run* from the worktree (Makefiles, scripts, tests) runs as you, outside the cage. Review before executing. Host-side git calls by AgentBoard disable hooks and fsmonitor; your own manual git calls do not.
4. `extensions.worktreeConfig`: if a repo enables it, the agent can write per-worktree git config that affects git commands *you* run there. The preview warns.
5. **Same Unix user.** The actor checks stop agents and scripts that use their own label, not a hostile local process running as you with access to the database or the CLI (see "What protects you").
6. **Uncaged runs and the runner itself** are outside the cage by definition.
7. Terminal injection (TIOCSTI) is disabled by the kernel here (`dev.tty.legacy_tiocsti=0`); `doctor` warns if that changes. AgentBoard does not use `--new-session` because it would break interactive terminal handling.
8. No automatic secret detection is promised. Reports and events are stored as written by the agent (size- and schema-checked).
9. **Hardware** (see above): an agent can act on every connected device and on the camera and microphone. Turn it off with `cage.devices = "none"`.
10. **omp's own network traffic was not audited.** The settings that would send unrequested model requests (composer prediction, recap, cache warming) and the update check, telemetry and Spotlight are switched off or restricted by flags and settings; `PI_BUILD_URL` points at a closed local port. omp can still reach third-party services you or the agent trigger (web search, `read` on URLs, slash commands such as `/share`). Fetched text is untrusted data. omp is MIT licensed with a notice requirement; AgentBoard does not bundle it.
11. **A project `.env` file** in the workspace is loaded into omp's environment by omp itself and cannot be switched off (verified in the pinned source). A hostile repository could therefore set provider endpoint variables. The start preview warns when the workspace contains `.env` files; read them first.
12. **The omp program is checked by hash at the runner, not pinned during execution**: a file replaced between that check and `bwrap` opening it would still run. The window is a few milliseconds and needs your own user.

## omp login: how it works and what it risks

omp can encrypt the logins in its own `agent.db` with a master key kept in the desktop's Secret Service keyring (from the pinned source: service `sh.omp.agent`, entry `credential-key`; a keyring daemon runs on this machine; the login store itself was deliberately not read here to see whether yours is encrypted). A cage has no keyring, so such a database cannot be used inside it, and handing over the master key (`omp auth key`) would expose every login you have. Copying an exported store (`omp auth export`) would hand over the long-lived refresh token, and a refresh inside the cage could invalidate the copy you keep on the host (rotating refresh tokens). Passing the token with `--api-key` puts it into `ps`.

What AgentBoard does instead (the least exposed way that works for sessions of several hours): when a run starts, **on the host**, `omp token <provider>` returns the provider's current *access token* (a JWT for `openai-codex`; if less than 12 hours of its life are left, it is refreshed once first, which only changes your own login store). The token is written to `<run>/credentials/token` (directory 0700, file 0600), mounted read-only, read by a launcher into the environment variable the provider's omp reads (`OPENAI_CODEX_OAUTH_TOKEN`; env vars are the lowest-ranked credential source, and the cage has no other). Not exposed: the refresh token, the master key, your other providers' logins, the login database. The token is deleted when the run ends and by `reconcile` after a crash; it is not in the database, the audit log or the run's JSON.

Remaining risk, same class as any provider credential: the agent (and anything it runs, including sub-agents, shell commands and MCP/hook code it writes itself) can read that token and, with network on, send it out. A stolen access token is valid until it expires (for `openai-codex` the token's own `exp` is read and shown in the runner banner; the lifetime was not measured here) and cannot be refreshed by the thief. `omp login` again or logging out of the provider ends it earlier. A host process of your user can read the token file and `/proc/<omp pid>/environ`, like it can read your omp login store.

Unverified without a real model call: that the model request is accepted with an environment-supplied token (verified: omp lists the provider's models as available from it; the request path derives the account id from the token itself).

## Removed: Hermes and Pi

Hermes (the former planner CLI client and its skill) and Pi (the former worker program) were removed at the cutover. The orchestrator replaces Hermes; its limits are described above. Cages of old Pi runs are still readable (`cage-inspect`); no Pi process or credential file (`models.json`) is mounted or read any more. Everything a non-owner actor creates shows as "new" (hover: "new from <actor>") until you open it; deciding, starting, forcing, approving and registering paths are refused for every non-owner actor.