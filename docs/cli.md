# CLI reference (`agentboard`)

Every command accepts `--json` (machine-readable output on stdout, errors as JSON on stderr) and `--actor <name>`.

## Connect an agent program

An agent that is only told "look at AgentBoard" gets no guidance. `connect` gives every session of a program the **compass brief**: goal, settled, rejected and next points of the project in the current folder. Without `--yes` it only shows what it would change; `--remove` takes it out again. Only you (`user`) can run it.

```sh
agentboard connect claude --yes       # Claude Code
agentboard connect omp --yes          # your own omp sessions
agentboard connect agents-md --yes    # any other program: a block in ./AGENTS.md (or --path <folder>)
```

| program | what changes | when the agent gets the brief |
|---|---|---|
| `claude` | a `SessionStart` hook in `~/.claude/settings.json` (other settings stay as they are, a dated backup is kept next to the file) and, through `claude mcp add --scope user`, the MCP server `agentboard` | new, resumed, cleared and compacted sessions |
| `omp` | `~/.omp/agent/extensions/agentboard-brief.ts` | with every prompt, as part of the system prompt, so it survives compaction |
| `agents-md` | a marked block with static text; it asks the agent to run `compass brief` itself | when the agent follows the instruction |

The project is found from the folder, so it needs one: `agentboard project add-folder <p> <path>` or `add-repo`. `connect` lists projects without a folder. If a folder belongs to several projects, the agent gets their IDs instead of a brief.

The adapters call `agentboard hook session-start [--format claude|text]`. It reads the board read-only and never disturbs a session: without a matching project, a board or a matching database version it prints nothing and exits 0. Sessions that AgentBoard starts itself (workers, orchestrator) get the brief at the top of their first message or task brief, without `connect`.

[AGENTS.md](../AGENTS.md) describes how an agent should work with the board.

## External agents over MCP

`agentboard mcp` speaks newline-delimited JSON-RPC on stdin/stdout. There is no daemon, provider login or agent run. `connect claude` registers it for every folder; other MCP clients can start the same command. To share one project, or only some cards, register it for one directory:

```sh
claude mcp add --transport stdio --scope local agentboard -- agentboard mcp --project p-abcdefghij --task t-abcdefghij
```

- **Project.** Without `--project` it is the project of the folder in which the server starts. With no match or several, the server still runs and each tool answers with the reason. `--project <p>` pins one project in every folder. Start a new session after you register a folder.
- **Cards.** Repeat `--task <t>` (needs `--project`) to share only these cards and their directly linked knowledge. Unknown or foreign IDs prevent startup. Project-wide audits, ranking, graph edges and the goal are unavailable then, and `get_compass` returns only points whose `--ref` is a shared card. This is record filtering, not redaction: shared text may itself mention other work.
- **Writing.** Read-only by default. `--allow-proposals` permits `propose_knowledge` (always proposed; needs a shared task ID in card mode) and, only without card limits, `record_compass` (`fixed` and `rejected` need your words as `quote`) and `create_task` (backlog only). No owner actions; `--actor` grants nothing here. Writes are attributed to `orchestrator@mcp`.
- **The scope limits MCP tools only.** A client with ordinary access to your shell or files is not confined by this server. Data returned to a client may reach its model provider.

MCP `get_task` defaults to `brief`; `full` returns the stored card, not the CLI's additional run and report history.

## Actors

| actor | how | may |
|---|---|---|
| `user` | default in an interactive terminal (stdin+stdout are TTYs), or `--actor user` / `AGENTBOARD_ACTOR=user` | everything, with one command and no prompt, with or without a terminal |
| `script` | default when not interactive | read, create ideas and tasks, standard transitions, request starts |
| `orchestrator` | `--actor orchestrator` | same as `script`, plus propose project knowledge |
| `agent`, other names | `--actor <name>` | same as `script` |

Only `user` decides (also recording a decision with `--outcome`), supersedes decisions, forces a transition (`--force`), approves completion, writes a report as the owner (`report submit`), registers repositories and folders, starts runs (`run start`, `run approve`, combined starts), starts or opens an orchestrator and starts Challenges, rejects start requests and stops, marks or closes runs. Every other actor is refused with exit code 5 (`run start` by a non-user actor creates a start request instead and exits 5). There is no prompt and no confirmation flag: the actions of `user` just run. Things you read before them are separate commands: `run preview`, `review show`.

**Limit:** the actor is a label the caller supplies and all actors run as the same Unix user. A process of yours that runs `agentboard --actor user ...` can do what you can. The checks keep the orchestrator, workers and scripts honest; they are not a boundary against a hostile process running as you (see `security.md`).

What agents created or changed is shown as `[new]` in `task list`, `task show` and `decision list` until you open it (`task show` also names the actor: "new from <actor>", "created by ..."): `task show` (default or `--view full`) as `user` clears the task's marker after printing it (`seen [<project>]` clears everything of a project). Only the owner clears markers; an agent reading the list changes nothing.

**Blocks.** For open-ended work agents collect options instead of building the first literal solution. A block is one option for one part of a direction:

```bash
agentboard block add "$p" "Wristband" "Signal" "Motion sensor" --gives "hand motion" --needs "radio link" --effort "5 EUR"
agentboard block update <id> --stage researched --evidence "datasheet"   # idea, researched, tried, works; evidence from researched on
agentboard block pick <id> | out <id> | reset <id>                       # the owner; an agent needs --quote
agentboard block list "$p"                                               # also says what the picked blocks still need
```

`gives` and `needs` are comma-separated words; the same word connects two blocks. Agents may keep at most six live options per part. MCP (`list_blocks`, `record_block`), the orchestrator (`board_block_list`, `board_block_add`) and the `blocks` field of worker reports write the same blocks; none of them can pick.

**Dropping cards.** `task drop <id> --reason "..." [--quote "<owner's words>"]` takes a card off the board without deleting it; `task restore <id> [--quote ..]` brings it back in the status it had; `task list <project> --dropped` shows the dropped ones with their reason. You (`user`) can always do it, any other actor needs `--quote` with your own words. It is refused while the task has an active run, and a dropped card cannot be moved, started, requested or reviewed until it is restored. Dropped cards disappear from `task list`, the overview and the needs-you list, stay in exports (marked `dropped`), and are named with their reason in the orchestrator's board text and the compass brief ("Dropped (do not propose again)", newest 15). A task that depends on a dropped card is not blocked: `task move` and the start preview warn "dependency ... was dropped".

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
        archive <p> | archived | restore <p>
        update <p> [--name --description --goal --architecture --version]
        add-repo <p> <path> [--label --base]       # read-only registration; the owner's command
        add-folder <p> <path> [--label]            # the owner's command
compass brief [<p>] [--path <folder>] | show <p>
        add <p> fixed|rejected|next|open|idea <text> [--reason --quote --ref]
        move <e> <section> [--reason --quote] | confirm <e> [--quote] | remove <e> [--reason --quote]
        mode <p> [explore|build] [--quote]
connect claude|omp|agents-md [--path <folder>] [--remove] [--yes]
hook session-start [--format claude|text]          # called by agent programs
mcp [--project <p> [--task <t> ...]] [--allow-proposals]
knowledge create <p> <kind> <title> [--body --status --source --task]
          list <p> [--kind --status --limit --offset] | search <p> <query> [same filters]
          show <p> <k> | history <p> <k> | review <p>
          proposals <p> [--run <r> | --advisory <o>]
          audit <p> | overview <p> [--since <time>]
          update <p> <k> --version <revision> [--kind --title --body --status --source --task]
          link <p> <from> <relation> <to> | unlink <p> <from> <relation> <to> | edges <p> <k>
          import <p> <path> [--title --task --status] | export <p> [--output <file>]
          context <p> [--task <t> --role <role>] | snapshots <p> <session>
          profile <p> <t> <role> [--budget <bytes>]
decision add <p> <title> [--body --task --outcome] | list <p> [--open]
         decide <d> <outcome> | supersede <d> [--note]
         link <d> <k> | unlink <d>
task create <p> <title> [--type --description --goal --inputs --constraints --acceptance
                         --evidence --contract --repo --workdir --depends-on ... --ready]
     list <p> [--status --limit --offset] | show <t> [--view brief|description|inputs|full] | history <t>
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

`--harness omp` is accepted and changes nothing: omp is the only agent program (`--harness pi`, the removed Pi, is refused with a message, exit 2; an old `[run] harness = "pi"` makes every start refuse). The preview (`run preview`, the start dialog), which for omp also shows the exact program (`Agent: omp omp/19.4.11, sha256 …`, `Program: <path>`), the model, the login that is handed over and the devices. `run list` shows the agent of each run. For omp, `--model` overrides `[omp] model`; without either, the model is omp's own default (`modelRoles.default` of its GLOBAL configuration, read with `omp config list --scope global` in a neutral directory, so it is the same wherever AgentBoard was started; a `<cwd>/.omp` project layer never supplies it), shown in the preview exactly as it is passed to `--model`. `doctor` checks omp separately: binary found, `--version` printed inside a bwrap test cage, required flags, pinned settings recognised, and that the real omp loads the AgentBoard extension (no model, no network, no login).

### Archived projects

`project archive <p>` hides an old project from `project list`. `project archived` lists hidden projects; `project restore <p>` puts one back. Only `user` can archive or restore. Archiving **does not delete data or restrict access**: commands that take a project ID still work.

### Project knowledge

Every knowledge command takes the project ID first. A node has a stable `k-…` ID, a revision, a kind, a title, a status, optional text (`--body`), provenance (`--source`) and an optional link to a task (`--task`). `create` defaults to `proposed`. Only `user` and `orchestrator` can create nodes through the CLI; the orchestrator can only propose. Only `user` can promote, edit, import, change links or set task profiles. As elsewhere, pass `--actor user` explicitly when acting as the owner in a pipeline.

```sh
agentboard --actor orchestrator knowledge create "$p" finding "Cold starts are slower" \
  --body "Median 65 ms versus 12 ms warm" --source "Benchmark log, run 7" --task "$t"
agentboard knowledge review "$p"
agentboard knowledge show "$p" "$k"
agentboard --actor user knowledge update "$p" "$k" --version 1 --status supported
agentboard knowledge search "$p" "cold start" --kind finding --limit 10
agentboard --actor user knowledge link "$p" "$k" supports "$hypothesis"
agentboard knowledge history "$p" "$k"
```

- `list` shows recent entries; `search` combines literal word prefixes (all must match). Both can filter by kind and status. Default page size 50, maximum 200; `--offset` skips matches. `show` includes incoming and outgoing links. Links are directional: `A supports B` and `B depends_on A` both say that a change to A may affect B. Remove a link by giving `unlink` the **same** IDs in the **same** order and the same relation.
- `review` lists proposals, disputed claims and entries made stale by upstream changes. Read the source and links, then use `update` with the revision you inspected (`vN` in text, `revision` in JSON). A conflicting revision fails with exit 4. Unspecified fields stay unchanged. `--task ""` clears a task link. To revalidate an unchanged entry, pass only `--version N`. To retire a claim without losing history, set `--status superseded`. Entries marked `proposed` or `superseded` are left out of automatic context.
- Kinds: `vision`, `objective`, `requirement`, `constraint`, `question`, `technology`, `hypothesis`, `observation`, `experiment`, `dataset`, `finding`, `decision`, `alternative`, `failure`, `source`, `person`, `component`, `artifact`, `risk`, `unknown`, `summary`.
- Statuses: `proposed`, `open`, `planned`, `active`, `unverified`, `hypothesis`, `supported`, `observed`, `reproduced`, `disputed`, `refuted`, `superseded`, `closed`, `accepted`.
- Relations: `relates_to`, `depends_on`, `supports`, `contradicts`, `tests`, `produces`, `informs`, `supersedes`, `derived_from`, `affects`, `answers`.

#### Research review

`agentboard --actor user decision link "$d" "$k"` pairs a board decision with a technical `decision` in the same project. Each can have one partner. `decision unlink "$d"` removes only the pairing. Neither operation approves anything or changes a knowledge status. The connection survives renames; unlink before changing a linked entry's kind. `knowledge overview` shows `knowledge_id` on open board decisions. `decision list "$p"` also shows links on decided and superseded requests.

```sh
agentboard knowledge overview "$p" --since 7d
agentboard --json knowledge audit "$p"
agentboard knowledge proposals "$p" --run "$r"
agentboard knowledge proposals "$p" --advisory "$session"
```

- `overview` reports current open board decisions, technical decision entries, uncertainty, pending proposals, ranked investigations and the audit. `--since` adds a changes section for new and revised entries, new proposals still awaiting review and links added or removed. The boundary is inclusive. Use an RFC 3339 timestamp, UTC date or non-negative age like `30m`, `2h` or `7d`. The time filter does not hide older unresolved issues or move the GUI visit marker.
- `audit` identifies possible duplicates, explicit contradictions, missing evidence, unanswered questions, untested hypotheses, risks without a linked investigation, stale dependencies, pending proposals and isolated entries. Its suggestions never create tasks or start agents. In JSON, `counts` groups issues by kind. Check `issues_total`, `suggestions_total` and `duplicate_search_limited` before treating a short list as complete. Audit and overview show up to 100 issues per kind and 100 entries per other list.
- `experiments` in `overview` lists actual experiments, not `next_experiments` suggestions. `experiment_progress` in the audit counts planned, active, reported and review-needed records across all pages. Proposed, closed, refuted and superseded experiments do not count.
- Link `experiment → tests → hypothesis`. An unsettled hypothesis without a current test has `untested_hypothesis`; one with only planned or active tests has `awaiting_result`. A current `observed` or `reproduced` experiment reports an outcome directly. Alternatively link `experiment → produces → finding`, `observation` or `failure` with status `observed`, `reproduced`, `supported` or `accepted`. Stale outputs do not count. A reported outcome can be negative and does not settle the hypothesis or replace a missing citation.
- `proposals` lists extractions from reports and orchestrator batches, newest first. The JSON array includes the current node status, original `source_ref` and `evidence`, stated `basis`, item number, run and report or advisory session, and suggested `relations`. Filter by either `--run` or `--advisory`. Use `knowledge review` for the full review queue, including single proposals. `proposal keep` is a separate command for follow-up task ideas.
- Use `report show "$report" --raw` to compare a worker’s items with its original report. Review the reference itself, then change the entry with `knowledge update` and add justified edges with `knowledge link`. A suggested relation has no effect on the graph before you link it.

#### Local documents and portable Markdown

```sh
agentboard --actor user knowledge import "$p" notes.md --task "$t"
agentboard --actor user knowledge import "$p" study.pdf --title "Field study"
agentboard knowledge export "$p" --output knowledge.md
```

`import` reads a regular UTF-8 text or Markdown file, or extracts text locally from a `.pdf` using `pdftotext` (Poppler, `poppler-utils` on Debian/Ubuntu). Scanned pages need OCR first. There is no upload or model call. The text becomes searchable project data and may later be included in agent context. Use `--status proposed` if you want to review the content first; the import default is `unverified`.

Long documents become numbered `source` nodes, each up to 12,000 bytes. PDF parts retain page numbers. Each records the filename (not the host directory), SHA-256 of the extracted text and part number. Import writes all parts together or none; repeating an import creates new entries. The original file is not copied into the board.

`export` writes a Markdown view of **all current nodes**, grouped by kind with IDs, status, revision, authorship, source, task references and directed links. It prints to stdout unless `--output` names a new file; it never replaces an existing file. Imported text is displayed literally. This is a readable view, not a backup of revision history, sessions or original attachments. Treat it as private project data.

#### Agent context

`knowledge context "$p" --task "$t"` previews the knowledge supplement for a task without starting a session. `--role` previews a specific role: `engineering`, `research`, `hardware`, `ml`, `reviewer`, `architect` or `orchestrator`. `auto` (default) uses the task's profile or task type, or the orchestrator when no task is supplied. The byte budget applies to this supplement, not the whole conversation.

```sh
agentboard --actor user knowledge profile "$p" "$t" research --budget 32000
agentboard knowledge context "$p" --task "$t"
agentboard --actor user knowledge profile "$p" "$t" auto
agentboard knowledge snapshots "$p" "$session"
```

A profile sets the task's role and optionally its budget (1,024–256,000 bytes). `auto` without a budget removes the override. `snapshots` shows the recorded text for a run or advisory session ID, not a reconstruction from today's graph.

With `--json`, `create` and `update` return a node, `show` returns `{node, edges}`, and `list`, `search`, `review`, `history`, `edges`, `import` and `snapshots` return arrays. `context` returns `{text, role, origin, budget, coverage}`. `export` returns `{markdown}` or, with `--output`, `{path, nodes, edges}` where nodes and edges are counts.

`coverage` counts complete, excerpted and omitted candidates, not every entry in the project. Accepted decisions and constraints and active constraints have priority across roles. Check `required_total`, `required_complete`, `required_excerpt` and `required_omitted`. If `incomplete` is true, the packet itself warns that a required entry is missing or shortened. `missing` gives the IDs, titles and review flags of omitted candidates, required first. The diagnostics are outside the packet budget.

### Orchestrator, messages, Challenge

- `orchestrator open <project> [--task <t>]`: one orchestrator per project. If the session is live, the command attaches; `--task` first tells it which task to discuss. Otherwise it starts or continues the project's omp session with the current knowledge selection and board state (changes since the last open when resuming). Large boards use a compact index. `board_overview(full=true)` retrieves the full board. `orchestrator new <name>` creates a project with only a name and opens its orchestrator for a start interview. Closing an idle terminal ends the process; a working one keeps running. The omp session stays on disk.
- The orchestrator talks to the board only through typed operations of its own project (see `architecture.md`), as the fixed actor `orchestrator`. It creates ideas (status `backlog`) only; marking a task ready is yours. Whatever else it asks for waits for you: `run request` entries show up under `run requests`; `run approve q1 q2 q3` starts several together.
- `run messages <r>` lists the messages sent to a worker with `queued`, `delivered` or `delivery unknown`; `run status` and `task show` include them. A message reaches a busy worker after its current tool call (omp `steer`), an idle one at its next turn.
- `challenge <task-or-report-id> "<claim>"` creates a Challenge request and starts it (as `user`; another actor leaves the request waiting for you). The orchestrator can only request one (`challenge_request`); `challenges list --pending` shows them, `challenges approve <o>` starts one, `challenges reject <o>` declines. The session's answer is stored as a draft note on the task (`task show`), labelled as agent output and never as a verdict.

### Old chats, transcripts, closing (step 8)

- `run resume <run>` (owner only; `--preview` prints what it would do; `--model`, `--uncaged`, `--ro`, `--rw` as for `run start`): continues an **ended** omp run as a **new run of the same task** (`resumed_from` = the old run): the old session log is copied into the new run's `sessions/` and omp starts with `--continue`; the old workspace (worktree or folder) is reused as it is; the worker extension and the task brief are loaded, so `agentboard_report` works and reports arrive on the task; **nothing is sent when omp opens** (no autostart message), it waits for you. The old run is not changed. Refused with the reason when the run is live, is a Pi-era run, has no session log, its workspace or worktree metadata is gone, another live run uses that folder, or the task is not ready / in progress (then use `run start` for a fresh run). `run status` shows `resume: possible` or why not, and `resumed from` on a resumed run.
- `run chat <run>` (owner only; `--preview` prints what it would do): reopens the conversation of an **ended** omp run. omp starts again on the run's own session directory with `--continue` in a **new cage** (same pinned flags and settings, same login hand-over, no board tools, no database, no hardware, network as configured). **Nothing is sent when it opens**: no autostart message, the agent waits for you. The workspace of the old run (worktree or folder) is writable inside the chat only while it still exists on disk; otherwise the chat has no workspace and the preview says so. Git metadata follows `[cage] git_metadata` as for the run. The task, the run and its reports do not change and nothing the chat does is reported to the board; the board records only `chat.opened` / `chat.ended` events with times in the run's history (shown by `run status` and in the task's History) and one row of kind `chat`. A live chat is only attached to. Refused with the reason for a live run (use `run terminal`), a Pi-era run, or a run without a session log. `challenges chat <id>` does the same for an ended Challenge (evidence stays read-only).
- `run transcript <run> [--full]`, `challenges transcript <id>`, `orchestrator transcript <project|session>`: the omp session log printed in order (user, assistant, thinking, tool calls and results, model changes). Needs no model, no cage and no tmux. Tool output and tool arguments longer than 2000 characters are clipped with a visible marker (`[... clipped: 2000 of N characters shown; the full text is available with --full]`); what the user and the agent said is never clipped. A journal that is not omp-style JSONL (for example from a removed Pi run) prints `format not readable`.
- `orchestrator close <session>` (owner only): removes the tmux window an **ended** advisory session left behind. A live session is refused. Ended sessions normally leave nothing: the runner removes its tmux session when omp exits (immediately when no window is attached, otherwise when the last window goes away; a session that failed before any window attached keeps it three seconds), and `reconcile` removes dead panes of runners that were killed.
- `orchestrator message <project> "<text>" [--task <t>]` (owner only): queues a message for the **live** orchestrator. The host writes a small file into `<data>/orchestrators/<project>/input/messages/`; the advisor extension polls it and hands it to omp `steer`ed into the running turn while the agent is busy, or for the next turn (`nextTurn`) while it is idle, labelled "message from the OWNER, sent through the board, not typed in this terminal". Receipts (`message_delivered`, `message_acknowledged`) make the state `queued` → `delivered`; a message of an ended session without a receipt reads `delivery unknown`. `orchestrator open --task` on a live session sends exactly this ("Discuss with orchestrator" in the GUI).

### Review binding, Needs you, proposals (step 4)

- `review show <task>` is bound to a **selected final report** (default: the latest valid final of the latest run; `--final <report>` picks another) and shows the candidate (git branch, HEAD commit, digest of the dirty tree, or a file manifest for folders without git), whether the review is bound or `UNBOUND` (history from before candidates, user-written finals), the changed/new files with sizes, the artifacts of the run, the tests as reported (with `evidence file present / NOT found / not checked`), the reports of the run in order, open proposals and Challenge notes. A final of an earlier run never satisfies review of a later run.
- `review approve` prints what the review is bound to (stderr), then approves. If the selected final, the candidate digest or the issue list changed between your look and the approval it fails with `review is stale, look again`. Approving unbound history works and is marked `[UNBOUND: ...]` in the history.
- `needs-you [project]` lists, in this order: start requests and requested Challenges; a blocking worker question (with `working` / `idle` / `ended`); open decisions; tasks in review with a final; failed or unknown runs; messages with `delivery unknown`; last, one line per project `new from agents: N tasks, M decisions` for what agents created or changed and you have not opened (it never blocks anything). Proposals never appear.
- `proposal keep <report> <n>` makes at most one backlog task per (report, proposal number), linked to the source task and report; `dismiss` records the decision. Numbers count from 1. Both are owner actions: one command, no prompt; an agent actor is refused. Repeating them fails.

### GitHub (private copy by default)

- `github status [project]`: per repository, from local refs only (no network): `no GitHub copy`, `N commits only on this computer`, or `everything is on the remote`, plus the last GitHub problem and the command that fixes it. `project show` prints the same block.
- `github publish <repo-id> [--name <n>]` (owner only): creates a **private** GitHub repository named like the folder, adds `origin`, pushes the current branch. Refused when `origin` exists, when the name is taken on GitHub (the error suggests `--name <name>-2`), and when the commits to push contain a secret or a blob over 50 MB.
- `github push <repo-id>` (owner only): pushes every local branch that is ahead of or missing on `origin`, including the default branch. Plain pushes: never forced, never deleting, git hooks off, with a timeout. A diverged branch is skipped and reported.
- `doctor` reports whether `gh` is installed and logged in (`gh auth status`; no token is ever printed).
- `needs-you` adds `GitHub problem` (a failed push or publish, until a later one worked) and one low-priority `No GitHub copy` line per project.

### What changed since you looked

`changes [project]` prints the raw events (id, time, kind, task or run, message as logged) grouped by project, actor and category. Categories include tasks, decisions, knowledge, reports, runs, messages, requests and sessions. Without `--since` it shows what happened after the last time *you* looked at the project. Listing tasks, reading the board `overview` or running `changes` as `user` moves that marker. An agent asking does not move it. `--since` takes an RFC 3339 time, a UTC date or a non-negative age (`30m`, `2h`, `3d`) and moves nothing. No summary is written.

### Usage (step 6, read only)

- `agentboard usage [project] [--refresh]`: the provider's windows from `omp usage --json` (percent used, reset time, age of the answer; cached 60 s; `unknown (reason)` if omp is missing, fails, times out or prints something unrecognised) and token totals per project from the runs' session logs. A cost estimate appears only with `[prices."provider/model"]` in the config (`input`, `cache_read`, `output` per million tokens) and is labelled as an estimate. Runs without a readable log are counted as unknown, not as zero.
- `agentboard run show <run>` (same as `run status`) ends with the run's usage; `--json` has `usage` (tokens, per model, cost).


IDs: `p-` project, `k-` knowledge node, `t-` task, `r-` run, `d-` decision, `g-` repository, `q-` start request, `b-` report, `m-` message, `o-` orchestrator/Challenge session, `n-` note, `c-` candidate, each followed by 10 base32 characters. Titles are never used as identifiers.

### Compass check

```sh
agentboard compass check "$p"          # suspicious points, most important first, one suggested command each
agentboard --json compass check "$p"   # {project_id, flags:[{entry_id, about, kind, message, command, evidence}]}
```

Local and fast, no model and no writes. Kinds: `rejected_again`, `goal_empty`, `reference_gone`, `reference_changed`, `reference_done`, `past_date`, `goal_older`, `decision_old`, `next_stale`, `fixed_stale`. At most 10 flags. The brief (`compass brief`) ends with at most three of them. Dates are read as `2026-12-31`, `31.12.2026`, `31.12.26` and `31.12.` (two-digit month); a date counts only when it was still ahead when the text was written.
