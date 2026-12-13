# CLI reference (`agentboard`)

Every command accepts `--json` (machine-readable output on stdout, errors as JSON on stderr) and `--actor <name>`.

## Actors

| actor | how | may |
|---|---|---|
| `user` | default in an interactive terminal (stdin+stdout are TTYs), or `--actor user` / `AGENTBOARD_ACTOR=user` | everything, with one command and no prompt, with or without a terminal |
| `script` | default when not interactive | read, create ideas and tasks, standard transitions, request starts |
| `orchestrator`, `agent`, other names | `--actor <name>` | same as `script` |

Only `user` decides (also recording a decision with `--outcome`), supersedes decisions, forces a transition (`--force`), approves completion, writes a report as the owner (`report submit`), registers repositories and folders, starts runs (`run start`, `run approve`, combined starts), starts or opens an orchestrator and starts Challenges, rejects start requests and stops, marks or closes runs. Every other actor is refused with exit code 5 (`run start` by a non-user actor creates a start request instead and exits 5). There is no prompt and no confirmation flag: the actions of `user` just run. Things you read before them are separate commands: `run preview`, `review show`.

**Limit:** the actor is a label the caller supplies and all actors run as the same Unix user. A process of yours that runs `agentboard --actor user ...` can do what you can. The checks keep the orchestrator, workers and scripts honest; they are not a boundary against a hostile process running as you (see `security.md`).

What agents created or changed is shown as `[new]` in `task list`, `task show` and `decision list` until you open it (`task show` also names the actor: "new from <actor>", "created by ..."): `task show` as `user` clears the task's marker after printing it (`seen [<project>]` clears everything of a project). Only the owner clears markers; an agent reading the list changes nothing.

## Exit codes

| code | meaning |
|---|---|
| 0 | ok |
| 1 | other error |
| 2 | invalid input |
| 3 | not found |
| 4 | conflict / not allowed in the current state (includes version conflicts and an already active run) |
| 5 | approval required (e.g. an agent asked for a start: a request was created) |
| 6 | environment problem (git, tmux, bwrap, omp, cage preflight) |
| 7 | database error |
| 8 | I/O error |

## Commands

```
project list | show <p> | create <name> [--description --goal]
        update <p> [--name --description --goal --architecture --version]
        add-repo <p> <path> [--label --base]       # read-only registration; the owner's command
        add-folder <p> <path> [--label]            # the owner's command
decision add <p> <title> [--body --task --outcome] | list <p> [--open]
         decide <d> <outcome> | supersede <d> [--note]
task create <p> <title> [--type --description --goal --inputs --constraints --acceptance
                         --evidence --contract --repo --workdir --depends-on ... --ready]
     list <p> [--status --limit --offset] | show <t> | history <t>
     update <t> [fields... --version] | move <t> <status> [--reason --force --version]
     dep add|remove <t> <depends-on>
overview <p> [--page --page-size]          # compact; what the orchestrator reads
report list <t> | show <b> | submit <t> --summary ... [--type --test "desc::result" ...]
run preview <t> [--harness omp --base --model --uncaged --ro PATH --rw PATH]
    start <t> [same + --no-terminal] | request <t> [--note]
    requests [--project --all] | approve <q>... | reject <q>
        # several ids: the combined preview is printed (stderr), then one run each (all reserved in one transaction)
    list [--project --task --active] | status <r> | reports <r>
    terminal <r> [--print]                 # focus/open a terminal, or print the attach command
    stop <r> | mark <r> --status interrupted|unknown --reason ... [--force] | close <r>
    messages <r>                           # messages the orchestrator sent to this run, with their state
    peek <r> [--lines N]                   # terminal tail; detail level C, only on request
    chat <r> [--preview --model --no-terminal]   # ENDED run: reopen its conversation (omp continues the old session in a new cage)
    transcript <r> [--full]                # the run's omp session log, readable; no model, no cage
review show <t> [--final <b>] | diff <r> [--max-bytes] | request <t> [--reason --force] | approve <t> [--note --ack-open-issues --final <b>]
needs-you [project]                        # what waits for you, most urgent first (same list as the GUI)
changes [project] [--since <time>]         # raw events since you last looked (see below)
seen [project]                             # mark what agents created or changed as seen
proposal list [--project --task --report --all] | keep <b> <n> | dismiss <b> <n> [--note]
report show <b> [--raw]                    # --raw: the file exactly as the agent wrote it
orchestrator open <p> [--model --no-terminal]   # attach to the live session, else start/continue it
             new <name> [--model --no-terminal] # bare project (name only) + its orchestrator
             list [--project]
             close <session>               # remove the left-over tmux window of an ENDED orchestrator/Challenge/chat session
             message <p> "<text>" [--task t]   # tell the LIVE orchestrator something (as from the owner, via the board)
             transcript <p|o-id> [--full]  # its omp session log, readable
challenge <t|b id> "<claim>" [--model --no-terminal]   # fresh read-only session for ONE claim
challenges list [--project --pending] | approve <o> [--model] | reject <o> [--note] | show <o>
           chat <o> [--preview --model --no-terminal] | transcript <o> [--full]   # an ended Challenge: reopen / read its conversation
cage-inspect <r> [--canary PATH ...]       # what the cage of a run can see/write
reconcile | doctor | export <p> [--dir] | backup [--dest] | config | log [--project --task --run --limit --offset]
```

`--harness omp` is accepted and changes nothing: omp is the only agent program (`--harness pi`, the removed Pi, is refused with a message, exit 2; an old `[run] harness = "pi"` makes every start refuse). The preview (`run preview`, the start dialog), which for omp also shows the exact program (`Agent: omp omp/19.4.11, sha256 …`, `Program: <path>`), the model, the login that is handed over and the devices. `run list` shows the agent of each run. For omp, `--model` overrides `[omp] model` (there is no default model). `doctor` checks omp separately: binary found, `--version` printed inside a bwrap test cage, required flags, pinned settings recognised, and that the real omp loads the AgentBoard extension (no model, no network, no login).

### Orchestrator, messages, Challenge

- `orchestrator open <project> [--task <t>]`: one orchestrator per project. `--task` names that task in the opening (or delta) message of a session that starts or continues (the GUI button "Discuss with orchestrator"); If its session is live, nothing new starts: the command attaches, and with `--task` (as the owner) it first **tells the live session** about the task (see `orchestrator message`). Otherwise it starts or continues the omp session of the project (`--continue`); the GUI shows what it gets first (the exact omp program, model, the login that is handed over, what it may read, that it can write only its scratch directory). A **first** open sends it the full board state; a **resumed** session receives only what changed since its last open (the raw events and the full text of the changed tasks, decisions and reports) plus one line saying that `board_overview` returns the full state. `orchestrator new <name>` creates a project with only a name and opens its orchestrator, which runs the start interview. Closing the terminal of an idle orchestrator ends it (about three seconds later); a working one keeps running; the omp session stays on disk.
- The orchestrator talks to the board only through typed operations of its own project (see `architecture.md`), as the fixed actor `orchestrator`. It creates ideas (status `backlog`) only; marking a task ready is yours. Whatever else it asks for waits for you: `run request` entries show up under `run requests`; `run approve q1 q2 q3` starts several together.
- `run messages <r>` lists the messages sent to a worker with `queued`, `delivered` or `delivery unknown`; `run status` and `task show` include them. A message reaches a busy worker after its current tool call (omp `steer`), an idle one at its next turn.
- `challenge <task-or-report-id> "<claim>"` creates a Challenge request and starts it (as `user`; another actor leaves the request waiting for you). The orchestrator can only request one (`challenge_request`); `challenges list --pending` shows them, `challenges approve <o>` starts one, `challenges reject <o>` declines. The session's answer is stored as a draft note on the task (`task show`), labelled as agent output and never as a verdict.

### Old chats, transcripts, closing (step 8)

- `run chat <run>` (owner only; `--preview` prints what it would do): reopens the conversation of an **ended** omp run. omp starts again on the run's own session directory with `--continue` in a **new cage** (same pinned flags and settings, same login hand-over, no board tools, no database, no hardware, network as configured). **Nothing is sent when it opens**: no autostart message, the agent waits for you. The workspace of the old run (worktree or folder) is writable inside the chat only while it still exists on disk; otherwise the chat has no workspace and the preview says so. Git metadata follows `[cage] git_metadata` as for the run. The task, the run and its reports do not change and nothing the chat does is reported to the board; the board records only `chat.opened` / `chat.ended` events with times in the run's history (shown by `run status` and in the task's History) and one row of kind `chat`. A live chat is only attached to. Refused with the reason for a live run (use `run terminal`), a Pi-era run, or a run without a session log. `challenges chat <id>` does the same for an ended Challenge (evidence stays read-only).
- `run transcript <run> [--full]`, `challenges transcript <id>`, `orchestrator transcript <project|session>`: the omp session log printed in order (user, assistant, thinking, tool calls and results, model changes). Needs no model, no cage and no tmux. Tool output and tool arguments longer than 2000 characters are clipped with a visible marker (`[... clipped: 2000 of N characters shown; the full text is available with --full]`); what the user and the agent said is never clipped. A journal that is not omp-style JSONL (for example from a removed Pi run) prints `format not readable`.
- `orchestrator close <session>` (owner only): removes the tmux window an **ended** advisory session left behind. A live session is refused. Ended sessions normally leave nothing: the runner removes its tmux session when omp exits (immediately when no window is attached, otherwise when the last window goes away; a session that failed before any window attached keeps it three seconds), and `reconcile` removes dead panes of runners that were killed.
- `orchestrator message <project> "<text>" [--task <t>]` (owner only): queues a message for the **live** orchestrator. The host writes a small file into `<data>/orchestrators/<project>/input/messages/`; the advisor extension polls it and hands it to omp `steer`ed into the running turn while the agent is busy, or for the next turn (`nextTurn`) while it is idle, labelled "message from the OWNER, sent through the board, not typed in this terminal". Receipts (`message_delivered`, `message_acknowledged`) make the state `queued` → `delivered`; a message of an ended session without a receipt reads `delivery unknown`. `orchestrator open --task` on a live session sends exactly this ("Discuss with orchestrator" in the GUI).

### Review binding, Needs you, proposals (step 4)

- `review show <task>` is bound to a **selected final report** (default: the latest valid final of the latest run; `--final <report>` picks another) and shows the candidate (git branch, HEAD commit, digest of the dirty tree, or a file manifest for folders without git), whether the review is bound or `UNBOUND` (history from before candidates, user-written finals), the changed/new files with sizes, the artifacts of the run, the tests as reported (with `evidence file present / NOT found / not checked`), the reports of the run in order, open proposals and Challenge notes. A final of an earlier run never satisfies review of a later run.
- `review approve` prints what the review is bound to (stderr), then approves. If the selected final, the candidate digest or the issue list changed between your look and the approval it fails with `review is stale, look again`. Approving unbound history works and is marked `[UNBOUND: ...]` in the history.
- `needs-you [project]` lists, in this order: start requests and requested Challenges; a blocking worker question (with `working` / `idle` / `ended`); open decisions; tasks in review with a final; failed or unknown runs; messages with `delivery unknown`; last, one line per project `new from agents: N tasks, M decisions` for what agents created or changed and you have not opened (it never blocks anything). Proposals never appear.
- `proposal keep <report> <n>` makes at most one backlog task per (report, proposal number), linked to the source task and report; `dismiss` records the decision. Numbers count from 1. Both are owner actions: one command, no prompt; an agent actor is refused. Repeating them fails.

### What changed since you looked

`changes [project]` prints the raw events (id, time, kind, task or run, message as logged) grouped by project, then actor, then kind: tasks, decisions, reports, runs, messages, requests, evidence (recipe attempts, links, source claims), sessions. Without `--since` it shows what happened after the last time *you* looked at the project (listing its tasks or `overview` as `user` is looking; the marker moves when you run `changes` as `user`, an agent asking does not move it). `--since` takes an RFC 3339 time, a date (UTC) or an age (`30m`, `2h`, `3d`) and moves nothing. No summary is written.

### Usage (step 6, read only)

- `agentboard usage [project] [--refresh]`: the provider's windows from `omp usage --json` (percent used, reset time, age of the answer; cached 60 s; `unknown (reason)` if omp is missing, fails, times out or prints something unrecognised) and token totals per project from the runs' session logs. A cost estimate appears only with `[prices."provider/model"]` in the config (`input`, `cache_read`, `output` per million tokens) and is labelled as an estimate. Runs without a readable log are counted as unknown, not as zero.
- `agentboard run show <run>` (same as `run status`) ends with the run's usage; `--json` has `usage` (tokens, per model, cost).

### Recipes and evidence (step 5)

A recipe recomputes a measurement **without any model** in a fresh cage with no network, no credentials, no board database, no devices and no agent program, and the result is shown as raw material next to what a worker claimed. Pin, run and link are the owner's actions (`--actor user`, no prompt); other actors get exit code 5. Looking (show, preview, attempts, compare) is open to everyone.

- `recipe show <dir|name>`: name, version, entry command (argv, no shell), sha256 of the recipe's files, parameters, limits, expected case count and `TRUSTED` or `UNTRUSTED`. A bare name means `<data dir>/recipes/<name>`.
- `recipe approve <dir|name>`: prints the same facts, then pins exactly those files. Any later change of any file (also an added file) makes the recipe untrusted again; restoring the exact bytes restores the pin. A worker may write a recipe; it cannot run until you approve it.
- `recipe list`: pinned recipes.
- `recipe preview <recipe> --candidate <run|c-id|digest> [--param k=v ...]`: recipe and digest, candidate (id, digest, folder), parameters after defaults and range checks, the declared input files with sha256, limits, case count and the cage summary. `BLOCKED:` lines say why it would not start (untrusted recipe, an input pattern matching nothing). Starts nothing.
- `recipe run <recipe> --candidate ... [--param k=v ...]`: prints the preview, then runs and prints the attempt. `--candidate` takes a run id (captures the run's work now), a candidate id or a digest of at least 12 hex characters; a stored candidate must still match its work folder exactly or the command fails (`changed since candidate`). A repeat is a new attempt id; nothing is reused.
- `recipe attempts <task>`, `recipe attempt <id>`: the list, and one attempt with the reproducibility record (recipe, candidate, inputs and inventory digests, parameters, environment, times), anomalies, the case table (missing, invalid, duplicate and failed cases first, then ok), artifact hashes and the tail of what the recipe printed. `--json` gives all of it.
- `recipe compare <a> <b>`: a **paired** table (`new failure`, `unpaired`, `still failing`, `fixed`, `still clean` by case id) only if recipe version and files, inputs digest, parameters and case inventory all match; otherwise two separate tables under `exploratory, not paired: <fields> differ`. A case without a usable result on either side is `unpaired`, never an improvement.
- `recipe link <report> <n> <attempt> [--disposition open|accepted|disputed]`, `recipe unlink <report> <n>`: the owner ties entry *n* (from 0, see `review show`) of a final report's tests to an attempt of the same task and records whether the attempt covers the claim. The report text is never changed. `recipe artifact <sha256> <file>` writes a stored artifact out.
- `source add <task> <claim> --type <t> [--url --revision --at --passage --conditions --conflicting]`, `source list <task>`, `source state <id> not_checked|reachable|supported|contradicted`: a source-claim record. Owner or agent may write one; only the owner sets the state. The board checks shape (a locator is an http(s) URL or a DOI), not truth.

`review show` lists the attempts of the task (marked `[older state of the work]` when the candidate changed since) and, under each reported test, the four facts separately: reported result, evidence present, independent result of the linked attempt, owner disposition.

IDs: `p-` project, `t-` task, `r-` run, `d-` decision, `g-` repository, `q-` start request, `b-` report, `m-` message, `o-` orchestrator/Challenge session, `n-` note, `c-` candidate, `a-` recipe attempt, `s-` source claim, each followed by 10 base32 characters. Titles are never used as identifiers.
