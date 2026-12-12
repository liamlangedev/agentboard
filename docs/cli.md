# CLI reference (`agentboard`)

Every command accepts `--json` (machine-readable output on stdout, errors as JSON on stderr) and `--actor <name>`.

## Actors and approvals

| actor | how | may |
|---|---|---|
| `user` | default in an interactive terminal (stdin+stdout are TTYs), or `--actor user` | audit label only; privileged actions need human confirmation |
| `script` | default when not interactive | read, create, standard transitions, request starts |
| `hermes` | `AGENTBOARD_ACTOR=hermes` (set by the skill) | same as `script` |

User-confirmed actions include registering repositories and folders (`project add-repo`, `add-folder`), starting or continuing an orchestrator session, starting a Challenge, combined starts, recording or superseding decisions, user-authored reports, forced transitions, starts, start-request approval or rejection, run controls and completion approval. The CLI prints a short summary of the action and asks on the controlling terminal (`/dev/tty`): type `y`, the task id to approve completion, or `UNCAGED` to start a run without isolation. Actor labels, environment variables, JSON output and `--yes` do not supply confirmation. A confirmation applies only to the displayed action and cannot be reused; if the underlying state changes, review and confirm again.

**Limit:** all actors run as the same Unix user. A process that can type into your terminal could impersonate you. The actor model and the TTY confirmations stop accidental or instructed misuse by an agent that follows its skill. They are not a security boundary against a hostile process running as you.

## Exit codes

| code | meaning |
|---|---|
| 0 | ok |
| 1 | other error |
| 2 | invalid input |
| 3 | not found |
| 4 | conflict / not allowed in the current state (includes version conflicts and an already active run) |
| 5 | approval required (e.g. Hermes asked for a start: a request was created) |
| 6 | environment problem (git, tmux, bwrap, Pi, omp, cage preflight) |
| 7 | database error |
| 8 | I/O error |

## Commands

```
project list | show <p> | create <name> [--description --goal]
        update <p> [--name --description --goal --architecture --version]
        add-repo <p> <path> [--label --base]       # read-only registration; needs your confirmation
        add-folder <p> <path> [--label]            # needs your confirmation
decision add <p> <title> [--body --task --outcome] | list <p> [--open]
         decide <d> <outcome> | supersede <d> [--note]
task create <p> <title> [--type --description --goal --inputs --constraints --acceptance
                         --evidence --contract --repo --workdir --depends-on ... --ready]
     list <p> [--status --limit --offset] | show <t> | history <t>
     update <t> [fields... --version] | move <t> <status> [--reason --force --version]
     dep add|remove <t> <depends-on>
overview <p> [--page --page-size]          # compact; what Hermes reads by default
report list <t> | show <b> | submit <t> --summary ... [--type --test "desc::result" ...]
run preview <t> [--harness pi|omp --base --model --uncaged --ro PATH --rw PATH]
    start <t> [same + --no-terminal] | request <t> [--note]
    requests [--project --all] | approve <q>... | reject <q>
        # several ids: ONE combined preview, ONE confirmation, one run each (all reserved in one transaction)
    list [--project --task --active] | status <r> | reports <r>
    terminal <r> [--print]                 # focus/open a terminal, or print the attach command
    stop <r> | mark <r> --status interrupted|unknown --reason ... [--force] | close <r>
    messages <r>                           # messages the orchestrator sent to this run, with their state
    peek <r> [--lines N]                   # terminal tail; detail level C, only on request
review show <t> | diff <r> [--max-bytes] | request <t> [--reason --force] | approve <t> [--note --ack-open-issues]
orchestrator open <p> [--model --no-terminal]   # attach to the live session, else start/continue it (confirmation)
             new <name> [--model --no-terminal] # bare project (name only) + its orchestrator
             list [--project]
challenge <t|b id> "<claim>" [--model --no-terminal]   # fresh read-only session for ONE claim (confirmation)
challenges list [--project --pending] | approve <o> [--model] | reject <o> [--note] | show <o>
cage-inspect <r> [--canary PATH ...]       # what the cage of a run can see/write
reconcile | doctor | export <p> [--dir] | backup [--dest] | config | log [--project --task --run --limit --offset]
```

`--harness pi|omp` chooses the agent program of one run; without it the configured default applies (`[run] harness`, `pi` until you change it). The choice is part of the preview and of the confirmation, which for omp also shows the exact program (`Agent: omp omp/19.4.11, sha256 …`, `Program: <path>`), the model, the login that is handed over and the devices. `run list` shows the agent of each run. For omp, `--model` overrides `[omp] model` (there is no default model). `doctor` checks omp separately: binary found, `--version` printed inside a bwrap test cage, required flags, pinned settings recognised, and that the real omp loads the AgentBoard extension (no model, no network, no login).

### Orchestrator, messages, Challenge

- `orchestrator open <project>`: one orchestrator per project. If its session is live, the command only attaches (no confirmation: nothing new starts). Otherwise you see what it gets (the exact omp program, model, the login that is handed over, what it may read, that it can write only its scratch directory) and confirm with `y`; it then continues the omp session of the project (`--continue`) or starts the first one, and its first message is the **current** board state. `orchestrator new <name>` creates a project with only a name and opens its orchestrator, which runs the start interview. Closing the terminal of an idle orchestrator ends it (about three seconds later); a working one keeps running; the omp session stays on disk.
- The orchestrator talks to the board only through typed operations of its own project (see `architecture.md`), as the fixed actor `orchestrator`. Whatever it asks for that needs you waits for you: `run request` entries show up under `run requests`; select several and `run approve q1 q2 q3` to confirm them once.
- `run messages <r>` lists the messages sent to a worker with `queued`, `delivered` or `delivery unknown`; `run status` and `task show` include them.
- `challenge <task-or-report-id> "<claim>"` creates a Challenge request and starts it after your confirmation. The orchestrator can only request one (`challenge_request`); `challenges list --pending` shows them, `challenges approve <o>` starts one after the same preview, `challenges reject <o>` declines. The session's answer is stored as a draft note on the task (`task show`), labelled as agent output and never as a verdict.

IDs: `p-` project, `t-` task, `r-` run, `d-` decision, `g-` repository, `q-` start request, `b-` report, `m-` message, `o-` orchestrator/Challenge session, `n-` note, each followed by 10 base32 characters. Titles are never used as identifiers.
