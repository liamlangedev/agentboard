# CLI reference (`agentboard`)

Every command accepts `--json` (machine-readable output on stdout, errors as JSON on stderr) and `--actor <name>`.

## Actors and approvals

| actor | how | may |
|---|---|---|
| `user` | default in an interactive terminal (stdin+stdout are TTYs), or `--actor user` | audit label only; privileged actions need human confirmation |
| `script` | default when not interactive | read, create, standard transitions, request starts |
| `hermes` | `AGENTBOARD_ACTOR=hermes` (set by the skill) | same as `script` |

User-confirmed actions include recording or superseding decisions, user-authored reports, forced transitions, starts, start-request approval or rejection, run controls and completion approval. The CLI prints a short summary of the action and asks on the controlling terminal (`/dev/tty`): type `y`, the task id to approve completion, or `UNCAGED` to start a run without isolation. Actor labels, environment variables, JSON output and `--yes` do not supply confirmation. A confirmation applies only to the displayed action and cannot be reused; if the underlying state changes, review and confirm again.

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
        add-repo <p> <path> [--label --base]       # read-only registration
        add-folder <p> <path> [--label]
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
    requests [--project --all] | approve <q> | reject <q>
    list [--project --task --active] | status <r> | reports <r>
    terminal <r> [--print]                 # focus/open a terminal, or print the attach command
    stop <r> | mark <r> --status interrupted|unknown --reason ... [--force] | close <r>
    peek <r> [--lines N]                   # terminal tail; detail level C, only on request
review show <t> | diff <r> [--max-bytes] | request <t> [--reason --force] | approve <t> [--note --ack-open-issues]
cage-inspect <r> [--canary PATH ...]       # what the cage of a run can see/write
reconcile | doctor | export <p> [--dir] | backup [--dest] | config | log [--project --task --run --limit --offset]
```

`--harness pi|omp` chooses the agent program of one run; without it the configured default applies (`[run] harness`, `pi` until you change it). The choice is part of the preview and of the confirmation, which for omp also shows the exact program (`Agent: omp omp/19.4.11, sha256 …`, `Program: <path>`), the model, the login that is handed over and the devices. `run list` shows the agent of each run. For omp, `--model` overrides `[omp] model` (there is no default model). `doctor` checks omp separately: binary found, `--version` printed inside a bwrap test cage, required flags, pinned settings recognised, and that the real omp loads the AgentBoard extension (no model, no network, no login).

IDs: `p-` project, `t-` task, `r-` run, `d-` decision, `g-` repository, `q-` start request, `b-` report, each followed by 10 base32 characters. Titles are never used as identifiers.
