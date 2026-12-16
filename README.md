<div align="center">

<img src="docs/assets/banner.svg" alt="AgentBoard — Run agents on a local board. Trace decisions back to the evidence." width="100%">

<br>

[![CI](https://github.com/liamlangedev/agentboard/actions/workflows/ci.yml/badge.svg)](https://github.com/liamlangedev/agentboard/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/liamlangedev/agentboard?style=for-the-badge&label=release)](https://github.com/liamlangedev/agentboard/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-stable-dea584?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![egui](https://img.shields.io/badge/GUI-egui%200.31-fabd2f?style=for-the-badge)](https://github.com/emilk/egui)
[![SQLite](https://img.shields.io/badge/SQLite-WAL%20·%20FTS5-83a598?style=for-the-badge&logo=sqlite&logoColor=white)](https://www.sqlite.org/)
[![bubblewrap](https://img.shields.io/badge/cage-bubblewrap-b8bb26?style=for-the-badge&logo=linux&logoColor=white)](https://github.com/containers/bubblewrap)
[![tmux](https://img.shields.io/badge/terminals-tmux-8ec07c?style=for-the-badge&logo=tmux&logoColor=white)](https://github.com/tmux/tmux)
[![License: MIT](https://img.shields.io/badge/license-MIT-d3869b?style=for-the-badge)](LICENSE)

![Linux](https://img.shields.io/badge/Linux-X11-282828?style=flat-square&logo=linux&logoColor=fabd2f)
![local-first](https://img.shields.io/badge/local--first-SQLite-282828?style=flat-square)
![human in the loop](https://img.shields.io/badge/human--in--the--loop-you%20approve-282828?style=flat-square)
![knowledge graph](https://img.shields.io/badge/knowledge-graph%20·%20role%20context-282828?style=flat-square)

**[Why](#-why-agentboard)** · **[Knowledge](#-knowledge-base)** · **[Context engine](#-context-engine)** · **[Research workflow](#-research-workflow)** · **[How it works](#-how-it-works)** · **[Screenshots](#-screenshots)** · **[The cage](#-the-cage)** · **[Install](#-install)** · **[First task](#-first-task-end-to-end)** · **[Docs](#-documentation)**

<br>

### Your agents do the work. You decide what starts, what counts as evidence and what is done.

</div>

<br>

<p align="center">
  <img src="docs/assets/screenshots/board-wide.png" alt="Skyline weather station tasks arranged in five lanes from Backlog to Done" width="100%">
</p>

AgentBoard is a native Linux app for running coding and research agents. Use the **board** to give a worker a task, follow its terminal and review its work. Keep the question, measurements and decision together in **Knowledge**. Open **Research** to see which hypotheses still need a test and which claims have conflicting evidence.

The desktop app and CLI share a local SQLite database. Workspaces, artifacts and session logs live on disk. You can explore a project, audit its evidence and preview an agent’s context without starting a model. Running an agent uses your configured `omp` provider.

<br>

## ✨ Why AgentBoard

<table>
<tr>
<td width="33%" valign="top">

### 🔒 Caged by default
Check the workspace, network and device access before starting a worker. A failed bubblewrap preflight stops the launch.

</td>
<td width="33%" valign="top">

### 🌿 Git worktrees
A fresh repository run gets a separate worktree and branch `ab/<run>/<task>`. Review overlapping edits before merging changes yourself.

</td>
<td width="33%" valign="top">

### 🖥️ Real terminals
Watch an interactive `omp` session in tmux, type a correction or return to the terminal later. Alacritty is the default terminal.

</td>
</tr>
<tr>
<td width="33%" valign="top">

### ✅ You approve
Inspect the diff, reported tests and missing evidence. Only you can mark a task **Done**. You review knowledge proposals separately.

</td>
<td width="33%" valign="top">

### 🧭 An orchestrator per project
Plan work in a resumable `omp` session. The orchestrator can add ideas, propose knowledge and request starts for you to approve.

</td>
<td width="33%" valign="top">

### 🗄️ Activity history
See who changed a task and follow a run back to its report. AgentBoard checks process identity using the boot ID, PID and start time.

</td>
</tr>
<tr>
<td width="33%" valign="top">

### 🧬 Knowledge graph
Connect a question to the experiments, findings and decisions that follow. Choose from 21 kinds, 14 statuses and 11 directed relations.

</td>
<td width="33%" valign="top">

### 🎯 Context engine
Preview which entries a worker will receive. Seven role profiles set priorities, link depth and a byte budget for each selection.

</td>
<td width="33%" valign="top">

### 🔬 Research workflow
Follow a question across tasks. The Research dashboard brings open decisions, evidence gaps and suggested experiments together.

</td>
</tr>
<tr>
<td width="33%" valign="top">

### 🧾 Review of agent proposals
Review individual items from a worker report or orchestrator session. **Needs review** also collects disputed claims and entries affected by revised evidence.

</td>
<td width="33%" valign="top">

### 📄 Document import & export
Import local text, Markdown or PDF as searchable sources. Export the current graph as readable Markdown with IDs, statuses and links.

</td>
<td width="33%" valign="top">

### 🗃️ Project archive
Archive finished projects to hide them from the default lists, and restore them whenever you like. Nothing is deleted, and the knowledge stays searchable by project ID.

</td>
</tr>
</table>

<br>

## 🧬 Knowledge base

Open the **Knowledge** tab of any project. On the left, filter the entries by scope (*Direction*, *Research*, *Questions*, *Experiments*, *Needs review*), kind, status and task, or search them. On the right, read the selected entry with its source and all incoming and outgoing links. Click a link to follow it. From there you can edit an entry, promote a proposal, add a link or open its revision history.

<p align="center">
  <img src="docs/assets/screenshots/knowledge-graph.png" alt="Seven connections to a disputed hypothesis in the Soil Moisture Sensor project" width="100%">
</p>
<p align="center"><sub>In the synthetic Soil Moisture Sensor project, one finding supports the temperature hypothesis and two contradict it. The alternative explanation still awaits review.</sub></p>

<details>
<summary><b>🖼️ Project direction in the Quiet Drone Propeller demo</b></summary>
<br>
<p align="center">
  <img src="docs/assets/screenshots/knowledge-explorer.png" alt="Knowledge tab with vision and objective pinned at the top, followed by findings, decisions, failures and a proposed finding" width="100%">
</p>

The vision and objective appear above a pending finding, a superseded decision and a failed experiment with printed serrations. Keeping the negative result gives the next researcher a reason to try a different material.
</details>

### What a research graph looks like

Each entry has a **kind** and a **status**. A directed link says how one entry bears on another. In this simplified propeller example, follow the accepted decision back to the measurement that motivated it.

```mermaid
flowchart TB
    D1["Decision · accepted<br/>Use three blades"]
    D0["Decision · superseded<br/>Keep two blades"]
    F1["Finding · reproduced<br/>−4.1 dB(A), +7% current"]
    F2["Finding · reproduced<br/>No change within ±0.3 dB"]
    E1["Experiment<br/>Equal-thrust comparison"]
    E2["Experiment<br/>Swept tips at 7,000 rpm"]
    H1["Hypothesis · supported<br/>Three blades are quieter"]
    H2["Hypothesis · refuted<br/>Swept tips reduce noise"]
    Q["Research question<br/>What cuts hover noise?"]

    D1 -->|supersedes| D0
    D1 -->|derived_from| F1
    F1 -->|derived_from| E1
    F1 -->|supports| H1
    F2 -->|derived_from| E2
    F2 -->|contradicts| H2
    E1 -->|tests| H1
    E2 -->|tests| H2
    H1 -->|relates_to| Q
    H2 -->|relates_to| Q
    D1 -->|answers| Q

    classDef q fill:#32302f,stroke:#83a598,color:#ebdbb2
    classDef h fill:#32302f,stroke:#fabd2f,color:#ebdbb2
    classDef e fill:#32302f,stroke:#8ec07c,color:#ebdbb2
    classDef f fill:#32302f,stroke:#b8bb26,color:#ebdbb2
    classDef bad fill:#282828,stroke:#fb4934,color:#a89984
    classDef d fill:#fabd2f,stroke:#d79921,color:#1d2021,font-weight:bold
    classDef old fill:#282828,stroke:#504945,color:#7c6f64
    class Q q
    class H1 h
    class H2 bad
    class E1,E2 e
    class F1,F2 f
    class D1 d
    class D0 old
```

A revision keeps the entry ID and preserves the previous text, status, source and author in **History**. If you revise a measurement, the decision derived from it can become **review required**. The flag propagates through chains of links, following `depends_on` and `derived_from` in reverse and skipping `relates_to`. Cycles stop at entries already visited.

Open **Needs review** for proposals, disputes and stale entries. Compare the source with the claim before changing its status. Save an unchanged revision to revalidate it. Updates require the revision you read, so a concurrent edit means you need to check the new version first.

<details>
<summary><b>📚 All kinds, statuses and relations</b></summary>

<br>

| | |
|---|---|
| **Kinds** | `vision` `objective` `requirement` `constraint` `question` `technology` `hypothesis` `observation` `experiment` `dataset` `finding` `decision` `alternative` `failure` `source` `person` `component` `artifact` `risk` `unknown` `summary` |
| **Statuses** | `proposed` `open` `planned` `active` `unverified` `hypothesis` `supported` `observed` `reproduced` `disputed` `refuted` `superseded` `closed` `accepted` |
| **Relations** | `relates_to` `depends_on` `supports` `contradicts` `tests` `produces` `informs` `supersedes` `derived_from` `affects` `answers` |

`proposed` and `superseded` entries are never selected automatically for agent context. Imported documents start as `unverified` unless you pass `--status proposed`.
</details>

<br>

## 🎯 Context engine

Open **Knowledge → Context preview** and choose a task or role. The preview shows the knowledge supplement that the current selection rules would add to a brief. Look for the revision, status and source beside each claim.

<p align="center">
  <img src="docs/assets/screenshots/context-preview.png" alt="Native context preview for a research task comparing salinity and temperature effects" width="100%">
</p>
<p align="center"><sub>The research profile selects evidence for a controlled soil probe experiment. You can inspect the selection before starting a worker.</sub></p>

Selection runs locally using SQLite FTS5, keyword overlap, terms shared across titles and bounded link traversal. The same inputs produce the same selection without embeddings or a model call.

```mermaid
flowchart TB
    task["Worker task"] --> links["Task links<br/>and dependencies"]
    task --> fts["FTS5 search<br/>up to 16 keywords"]
    task --> prof["Role profile<br/>task type or override"]
    links --> traverse["Follow links both ways<br/>prioritize contradictions"]
    fts --> traverse
    fts --> lex["Related terms<br/>from matching titles"]
    prof -->|depth 1–3| traverse
    prof --> base["Project goals, constraints<br/>and preferred entry kinds"]
    traverse --> budget["Rank and fit the byte budget"]
    lex --> budget
    base --> budget
    budget --> brief["Worker brief + selected knowledge"]
    brief --> snap[("Session snapshot")]
    brief --> worker["Worker · read-only lookup"]

    classDef c fill:#282828,stroke:#504945,color:#ebdbb2
    classDef g fill:#32302f,stroke:#b8bb26,color:#ebdbb2
    classDef y fill:#fabd2f,stroke:#d79921,color:#1d2021,font-weight:bold
    classDef b fill:#32302f,stroke:#83a598,color:#ebdbb2
    class links,fts,lex,base,traverse c
    class task,prof,snap b
    class brief,worker g
    class budget y
```

| Session | What it can read | What it can submit |
|---|---|---|
| **Worker** | `brief.md` plus project search and entry lookup through `agentboard_knowledge` on a run-specific socket | Reports with optional knowledge items. The host validates and records proposals. |
| **Orchestrator** | A project opening plus search, entry details, history, review, audit and context previews over the board bridge | Single or batch proposals, task ideas and start requests. You control starts, edits to existing knowledge, links and approvals. |

**Snapshots** preserve the generated worker brief or orchestrator opening and recorded knowledge responses by session. Use them to check what was supplied. They cannot show which passages influenced a model’s answer.

### Roles and budgets

The task type selects a profile by default. `knowledge profile` can override the role and set a budget from 1,024 to 256,000 bytes. This budget covers **only the knowledge supplement**. The task instructions and model token limits are separate.

| Role | Used by default for | Budget | Graph depth | Preferred kinds |
|---|---|---:|:---:|---|
| `engineering` | `code` and `general` tasks | 16,000 B | 1 | component, requirement, constraint, artifact |
| `research` | `research` tasks | 96,000 B | 3 | question, alternative, source, hypothesis, experiment, finding, failure, unknown |
| `hardware` | `hardware` tasks | 40,000 B | 2 | component, technology, constraint, experiment, risk |
| `ml` | `ml` tasks | 64,000 B | 2 | dataset, experiment, finding, hypothesis, artifact |
| `reviewer` | owner override / preview | 64,000 B | 3 | source, risk, failure, finding, experiment, unknown |
| `architect` | owner override / preview | 72,000 B | 3 | component, requirement, decision, risk, constraint |
| `orchestrator` | orchestrator opening, project-wide preview | 48,000 B | 2 | summary, question, objective, decision, risk, unknown |

The `reviewer` and `orchestrator` profiles give extra weight to disputed and stale entries. Each body excerpt is limited to one fifth of the budget or 8,000 bytes, whichever is smaller. When traversal finds links, the selector reserves 10% of the budget for relations between selected entries.


<br>

## 🔬 Research workflow

Open **Research** to see what changed since your last visit. In the sensor project, a bench trial suggests salinity affects the readings. Before adding a conductivity sensor, the team needs to know whether the effect holds across salt concentrations.

<p align="center">
  <img src="docs/assets/screenshots/research.png" alt="Research dashboard with open decisions, uncertainty and suggested investigations in the synthetic sensor project" width="100%">
</p>
<p align="center"><sub>Follow a suggestion to its evidence in Knowledge. A technical decision and an owner’s approval are separate records.</sub></p>

### From question to decision

```mermaid
flowchart TD
    q["Open a question and state a hypothesis"] --> t["Link an experiment to a research task"]
    t --> run["Preview and start the worker"]
    run --> rep["Worker report"]
    rep -->|final report and task review| task["Inspect the work and decide on completion"]
    rep -->|structured items| prop["Individual proposals"]
    rep -->|final research report without items| summary["One proposed finding from the summary"]
    batch["Orchestrator proposals"] --> review
    prop --> review{"Review each claim against its source"}
    summary --> review
    review --> promote["Record its status and link the evidence"]
    review --> retire["Refute or supersede a claim"]
    promote --> decision["Record a decision that answers the question"]
    classDef c fill:#282828,stroke:#504945,color:#ebdbb2
    classDef a fill:#32302f,stroke:#b8bb26,color:#ebdbb2
    classDef p fill:#282828,stroke:#fe8019,color:#ebdbb2,stroke-dasharray: 5 3
    classDef y fill:#fabd2f,stroke:#d79921,color:#1d2021,font-weight:bold
    class q,t,retire,task,promote c
    class run,rep a
    class prop,summary,batch p
    class review,decision y
```

**Task approval and evidence review are separate decisions.** You can approve a carefully executed experiment even when it refutes the hypothesis. Keep the negative result and connect it to the hypothesis with `contradicts`.

### Structured proposals

A worker can include up to 24 items in the `knowledge` array of a v2 report. The orchestrator can submit the same kinds through `board_knowledge_propose_batch`. Each item can be a `finding`, `observation`, `hypothesis`, `failure`, `question`, `unknown`, `risk` or `source`. Invalid items cause the host to reject the report or batch.

<details>
<summary><b>Example with an observation and a possible explanation</b></summary>

This fragment belongs inside a worker report. The observation points to the second item in the same list.

```json
{
  "knowledge": [
    {
      "kind": "observation",
      "title": "Saline soil reads 5% wetter at equal moisture",
      "basis": "observed",
      "source": "Bench series B",
      "evidence": "readings.csv, rows 4–9",
      "relations": [{"relation": "supports", "target": "#2"}]
    },
    {
      "kind": "hypothesis",
      "title": "Conductivity shifts the probe reading",
      "basis": "inferred"
    }
  ]
}
```

</details>

- **Basis** describes how the agent reached a claim. `observed` and `cited` require a source or evidence reference. `inferred` and `speculated` identify interpretations.
- **Status** starts at `proposed` even for an observation with a source. The owner chooses the status after review.
- **Provenance** connects proposals to the task, run and report or to the orchestrator session. Reprocessing the same item in that run or session avoids duplicate proposals.
- **Suggested links** can point to another item by number or to an existing entry in the same project. The owner decides whether to create the actual graph links.

### Read-only audit

`knowledge audit` runs deterministic checks on the current project. It reports affected entries, severity and reasons, then ranks suggested next steps. The audit makes no changes and starts no runs.

| Check | What to look for |
|---|---|
| Conflicting evidence | Explicit contradictions, disputed entries and dependencies on superseded work |
| Research gaps | Missing evidence, untested hypotheses, unanswered questions and unaddressed risks |
| Review queue | Pending proposals and stale entries |
| Graph structure | Isolated entries and likely duplicates from a bounded text comparison |

A clean audit cannot establish that a claim is true. Read the source and check the experiment before relying on it.

### Knowledge from the CLI

Use an existing project and research task. Replace the example IDs with yours. The first block uses `jq` to keep the IDs returned by `knowledge create`.

```sh
p=p-xxxxxxxxxx
t=t-xxxxxxxxxx
create_entry() {
    agentboard --actor user --json knowledge create "$p" "$@" | jq -r .id
}
question=$(create_entry question "Why do probe readings drift?" --status open)
hypothesis=$(create_entry hypothesis "Salinity explains the drift" --status hypothesis --source "Field log")
experiment=$(create_entry experiment "Compare salt levels at 20 °C" --status planned --task "$t")
agentboard --actor user knowledge link "$p" "$hypothesis" relates_to "$question"
agentboard --actor user knowledge link "$p" "$experiment" tests "$hypothesis"
agentboard knowledge context "$p" --task "$t"
agentboard knowledge context "$p" --role reviewer
```

After a run, compare the recorded context with the proposals and check what changed over the past week.

```sh
r=r-xxxxxxxxxx
agentboard knowledge snapshots "$p" "$r"
agentboard knowledge proposals "$p" --run "$r"
agentboard knowledge review "$p"
agentboard knowledge audit "$p"
agentboard knowledge overview "$p" --since 7d
```

<details>
<summary><b>Review a proposal, tune the task profile and archive a project</b></summary>

Choose a proposed finding from the review queue. The example assumes you inspected revision 1 and confirmed that the observation contradicts the hypothesis.

```sh
finding=k-xxxxxxxxxx
agentboard knowledge show "$p" "$finding"
agentboard knowledge history "$p" "$finding"
agentboard --actor user knowledge update "$p" "$finding" --version 1 --status observed
agentboard --actor user knowledge link "$p" "$finding" contradicts "$hypothesis"
agentboard knowledge search "$p" "salinity" --kind finding

agentboard --actor user knowledge profile "$p" "$t" research --budget 32000
agentboard knowledge context "$p" --task "$t"
agentboard --actor user knowledge profile "$p" "$t" auto

agentboard --actor user project archive "$p"
agentboard project archived
agentboard --actor user project restore "$p"
```

</details>

### Import and export

Import UTF-8 text, Markdown or a PDF with a text layer. PDF extraction uses local `pdftotext` from `poppler-utils`. Scanned pages need OCR before import. Each searchable `source` entry records the filename, extracted text digest, part number and PDF page where applicable.

```sh
agentboard --actor user knowledge import "$p" datasheet.pdf --title "Probe datasheet"
agentboard --actor user knowledge import "$p" notes.md --status proposed --task "$t"
agentboard knowledge export "$p" --output knowledge.md
```

The export writes the current entries and links to a new Markdown file. For revision history, session snapshots and artifacts, follow the [backup instructions](docs/operations.md). See the [CLI reference](docs/cli.md#project-knowledge) for filters and JSON output.

<br>

## 🧠 How it works

```mermaid
flowchart LR
    you(("🧑 You"))

    subgraph AB["AgentBoard · local host"]
        direction TB
        gui["🖼️ agentboard-gui<br/><sub>egui, native</sub>"]
        cli["⌨️ agentboard CLI<br/><sub>text + --json</sub>"]
        core["⚙️ agentboard-core<br/><sub>the only rules implementation</sub>"]
        kg[("SQLite · WAL<br/><sub>tasks · runs · knowledge · snapshots</sub>")]
        gui --> core
        cli --> core
        core <--> kg
    end

    orch["🧭 Orchestrator<br/><sub>omp · caged · reads the project</sub>"]

    subgraph W["caged runs · tmux -L agentboard"]
        direction TB
        w1["🔒 omp worker<br/><sub>worktree A · branch ab/r1/t1</sub>"]
        w2["🔒 omp worker<br/><sub>worktree B · branch ab/r2/t2</sub>"]
    end

    you <-->|talk| orch
    you -->|"decide · start · review · approve"| gui
    orch -->|"board bridge<br/>ideas · requests · proposals"| core
    core -->|"workspace · cage · brief"| W
    W -->|"reports · proposals · lifecycle signals"| core
    W -.->|"read-only knowledge lookups"| core
    you <-.->|"watch and talk<br/>in a real terminal"| W

    classDef human fill:#fabd2f,stroke:#d79921,color:#1d2021,font-weight:bold
    classDef box fill:#282828,stroke:#504945,color:#ebdbb2
    classDef agent fill:#32302f,stroke:#b8bb26,color:#ebdbb2
    classDef advisor fill:#32302f,stroke:#fabd2f,color:#ebdbb2
    classDef know fill:#32302f,stroke:#d3869b,color:#ebdbb2
    class you human
    class gui,cli,core box
    class kg know
    class w1,w2 agent
    class orch advisor
    style AB fill:#1d2021,stroke:#504945,color:#ebdbb2
    style W fill:#1d2021,stroke:#b8bb26,color:#b8bb26
```

The GUI and CLI share `agentboard-core` for project access, task transitions and approvals. The GUI acts as `user@gui`. The CLI defaults to `user` when both input and output are terminals and to `script` otherwise. The orchestrator talks to the board through project-scoped operations.

### What the orchestrator receives

A new session gets a project overview. A resumed session gets changes since the previous opening. With more than 128 events in scope or over 48,000 bytes of board text, AgentBoard sends a compact index. A compact first opening includes up to 30 unfinished tasks. Both compact formats include up to 32 recent events. The orchestrator can retrieve details through `board_overview`, `board_task_show` and `board_history`.

The **48,000-byte orchestrator knowledge budget** is separate from the board text limit. Both new and resumed openings include a fresh knowledge selection.

### The life of a task

```mermaid
stateDiagram-v2
    direction LR
    [*] --> backlog: idea (you or the orchestrator)
    backlog --> ready: you mark it ready
    ready --> backlog
    ready --> in_progress: you start a caged run
    in_progress --> review: request review after a final report
    in_progress --> blocked
    blocked --> ready
    blocked --> in_progress
    review --> in_progress: back to work
    review --> done: ✅ owner approval
    done --> [*]

    note right of review
        diff stats, merge state, overlaps,
        tests as reported, open evidence issues
    end note
```

### Where a worker writes

| Start | Workspace |
|---|---|
| Repository | A fresh Git worktree from the chosen committed base. Uncommitted changes in your checkout stay there. |
| Folder without a repository | The worker writes directly to the selected folder. |
| Neither | AgentBoard creates an empty private workspace. |
| Resume | A new run continues the conversation in the previous workspace. |

<br>

## 📸 Screenshots

<table>
<tr>
<td width="50%" valign="top">
<img src="docs/assets/screenshots/task-review.png" alt="Task in review with the evidence block">
<p align="center">In <b>Review</b>, check the run, reported tests and evidence.</p>
</td>
<td width="50%" valign="top">
<img src="docs/assets/screenshots/start-preview.png" alt="Start dialog showing the workspace, network and hardware permissions">
<p align="center">Check the workspace, network and devices in <b>Start preview</b>.</p>
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="docs/assets/screenshots/knowledge-explorer.png" alt="Project direction in the propeller demo">
<p align="center">Follow links from the project vision in <b>Knowledge</b>.</p>
</td>
<td width="50%" valign="top">
<img src="docs/assets/screenshots/approve-done.png" alt="Approve completion dialog listing open issues">
<p align="center"><b>Approve as done</b> lists unresolved issues before you decide.</p>
</td>
</tr>
<tr>
<td width="50%" valign="top">
<img src="docs/assets/screenshots/overview.png" alt="Project overview with decisions and recent activity">
<p align="center">Check project goals and recent activity in <b>Overview</b>.</p>
</td>
<td width="50%" valign="top">
<img src="docs/assets/screenshots/command-palette.png" alt="Command palette">
<p align="center">Press <b>Ctrl+K</b> to find commands, projects, tasks and terminals.</p>
</td>
</tr>
</table>

<details>
<summary><b>🪟 Compact layouts for tiling window managers</b></summary>
<br>
<p align="center">
<img src="docs/assets/screenshots/board-half.png" alt="Board in a half-width tile" width="48%">
&nbsp;
<img src="docs/assets/screenshots/projects.png" alt="Projects view" width="48%">
</p>
<p align="center">
<img src="docs/assets/screenshots/list.png" alt="Sortable list view of tasks" width="70%">
</p>

The screenshots use a dark Gruvbox palette.
</details>

<br>

## 🔒 The cage

<p align="center">
  <img src="docs/assets/cage.svg" alt="What a caged run can and cannot see" width="100%">
</p>

Bubblewrap gives the worker a private home directory, an allowlisted environment and explicit mounts for tools, workspace and run files. The launch checks the `omp` executable and settings. A failed cage check blocks the start. The orchestrator reads registered project files through read-only mounts and uses the board bridge for permitted operations.

> [!IMPORTANT]
> Network access is on by default. Worker device access defaults to `all` for supported hardware classes, including cameras and sound devices. Review the preview and [security guide](docs/security.md) before starting a run. A connected agent can send readable data to external services.

**Roles control ranking.** A worker can search and read entries in its project, including proposals and superseded entries. The host fixes the project and session for the lookup socket. Keep secrets out of project knowledge, workspaces and artifacts. Actor labels cannot protect against a hostile process running as your Unix user.

<br>

## 📦 Install

Use Linux x86_64 with Git, tmux 3.2+, bubblewrap and a terminal emulator. The default terminal is Alacritty. Agent runs require a self-contained `omp` binary and a configured model. The GUI uses X11 and OpenGL. Optional tools include `bspc` and `xprop` for terminal focus and `pdftotext` for PDF import.

This README covers the source tree. Check the [changelog](CHANGELOG.md) for features included in a particular release.

### Release binary

The tagged release ships both `agentboard` and `agentboard-gui`. The installer downloads the GitHub release archive, verifies its published SHA-256 checksum and installs both binaries into `~/.local/bin` by default.

On Ubuntu 24.04, install the GUI runtime libraries with `sudo apt install libgl1-mesa-dri libxkbcommon-x11-0`. The CLI does not require X11.

```sh
curl -fsSL https://raw.githubusercontent.com/liamlangedev/agentboard/main/scripts/install.sh | bash
agentboard doctor
```

Set `AGENTBOARD_INSTALL_DIR` if you want another destination. Set `AGENTBOARD_VERSION=v0.1.1` to install a specific release.

### Build from source

Requires stable Rust in addition to the runtime dependencies above.

```sh
git clone https://github.com/liamlangedev/agentboard.git
cd agentboard
cargo install --locked --path crates/agentboard-cli   # -> agentboard  (CLI + tmux runner)
cargo install --locked --path crates/agentboard-gui   # -> agentboard-gui
agentboard doctor                            # read-only environment check
```

Run `agentboard doctor` to check the local tools, cage, terminal, display and disk. Resolve failed checks before starting a worker. Configure your model and provider in the [AgentBoard settings](docs/operations.md).

For the complete fresh-install path, see **[Getting started](docs/getting-started.md)**.

<br>

## 🚀 First task, end to end

Run these commands one at a time in an interactive terminal. Use a repository with a committed `main` branch and replace each example ID with the one printed by the preceding step. Read the preview and review before issuing the corresponding owner commands. CLI approval takes effect immediately.

```sh
# 1. Create the project and register your existing checkout.
agentboard project create "My tool" --goal "What it should achieve"
agentboard project add-repo p-xxxxxxxxxx ~/projects/my-tool --base main

# 2. Create one concrete, ready task.
agentboard task create p-xxxxxxxxxx "Add CSV export" --type code --repo g-xxxxxxxxxx \
    --goal "Export the table as CSV" --acceptance "targeted tests pass" --evidence "test output" --ready

# 3. Inspect the exact program, model, cage, network and device access first.
agentboard run preview t-xxxxxxxxxx

# 4. Start it. AgentBoard creates its branch/worktree and opens the real terminal.
agentboard run start t-xxxxxxxxxx

# 5. Follow work that needs your attention.
agentboard needs-you
agentboard changes p-xxxxxxxxxx

# 6. After the worker exits with a final report, request and inspect the review.
agentboard review request t-xxxxxxxxxx
agentboard review show t-xxxxxxxxxx

# 7. You decide whether the task is done.
agentboard review approve t-xxxxxxxxxx
```

The registered checkout stays in place. Code work happens in the task worktree. Completion approval records your decision in AgentBoard. Merge and push remain explicit git operations outside AgentBoard.

Or run **`agentboard-gui`**. GUI and CLI use the same core library and the same database, so you can create a task in one and continue in the other.

### Release and CI

[GitHub Actions](https://github.com/liamlangedev/agentboard/actions/workflows/ci.yml) runs the [first-task scenario](crates/agentboard-cli/tests/first_task.rs) in a temporary Git repository. A local stand-in worker runs inside bubblewrap and tmux, changes a file and submits evidence. The scenario checks owner approval and verifies that the original checkout stays unchanged.

CI also runs Clippy, the remaining workspace tests, a release build, and CLI and GUI smoke checks against the archive. Version tags repeat the workspace and package checks before publishing the Linux x86_64 archive and its SHA-256 checksum.

The current release history is in **[CHANGELOG.md](CHANGELOG.md)**.

<details>
<summary><b>🧭 Orchestrator, chats, resume and Challenges</b></summary>

<br>

Open the project orchestrator to discuss plans in a terminal. You can also inspect a finished run, return to its conversation or ask a fresh session to examine a disputed claim.

```sh
agentboard orchestrator new "My tool"       # bare project (name only) + its orchestrator, which interviews you
agentboard orchestrator open p-xxxxxxxxxx   # attach to the live session, or start/continue it
agentboard run approve q-aaaaaaaaaa q-bbbbbbbbbb q-cccccccccc   # approve several requested starts
agentboard changes p-xxxxxxxxxx             # what agents did since you last looked
agentboard run transcript r-xxxxxxxxxx      # read the conversation of an ended run (no model)
agentboard run chat r-xxxxxxxxxx            # reopen the old conversation
agentboard run resume r-xxxxxxxxxx          # new run with the same conversation and workspace
agentboard challenge t-xxxxxxxxxx "the claim you dispute"       # fresh read-only session for one claim
agentboard usage                            # provider windows + tokens per project (read only)
```

Every command accepts `--json` and has stable exit codes. See **[docs/cli.md](docs/cli.md)**.
</details>

<details>
<summary><b>⌨️ Keyboard</b></summary>

<br>

| Key | Action |
|---|---|
| <kbd>Ctrl</kbd>+<kbd>K</kbd> | Find commands, projects, tasks and terminals |
| <kbd>1</kbd> <kbd>2</kbd> <kbd>3</kbd> <kbd>4</kbd> | Projects / Board / Agents / Settings |
| <kbd>/</kbd> | Search tasks across all pages |
| <kbd>F</kbd> / <kbd>L</kbd> | Toggle *Needs you* / live agents |
| <kbd>↑</kbd><kbd>↓</kbd><kbd>←</kbd><kbd>→</kbd> + <kbd>Enter</kbd> | Select / open a task |
| <kbd>PgUp</kbd> / <kbd>PgDn</kbd> | Previous / next nine tasks |
| <kbd>Space</kbd> / <kbd>T</kbd> | Preview / focus the terminal |
| <kbd>N</kbd> · <kbd>R</kbd> | New project or task · refresh |
| <kbd>Esc</kbd> | Close search, preview, filter or dialog / back |

</details>

<br>

## 🏗️ Under the hood

```mermaid
flowchart TB
    core["agentboard-core"]
    subgraph host["host"]
        direction LR
        db[("SQLite · WAL<br/>board.sqlite3")]
        kg[("knowledge · FTS5<br/><sub>nodes · revisions · edges · snapshots</sub>")]
        git["git<br/><sub>argv only, hooks off on host calls</sub>"]
        tmux["tmux -L agentboard"]
    end
    core --> db
    db --- kg
    core --> git
    core --> tmux
    tmux --> runner["agentboard runner (per run)"]
    runner --> bwrap["bwrap … omp<br/><sub>interactive TUI</sub>"]
    bwrap --> ext["agentboard-omp.ts<br/><sub>report tool · knowledge lookup · lifecycle signals</sub>"]
    runner --> sock["knowledge socket<br/><sub>per run · search + get only</sub>"]
    ext -.-> sock
    core --> rundir["run dir<br/><sub>input/ (brief.md) output/ artifacts/ sessions/</sub>"]
    core --> bridge["board bridge<br/><sub>orchestrator · typed board_* ops</sub>"]

    classDef c fill:#282828,stroke:#504945,color:#ebdbb2
    classDef g fill:#32302f,stroke:#b8bb26,color:#ebdbb2
    classDef k fill:#32302f,stroke:#d3869b,color:#ebdbb2
    class core,db,git,tmux,runner,rundir,bridge c
    class bwrap,ext g
    class kg,sock k
    style host fill:#1d2021,stroke:#504945,color:#a89984
```

| Component | Role |
|---|---|
| [agentboard-core](crates/agentboard-core) | Board rules, SQLite migrations, workspaces, cage checks, run supervision, report ingestion, review and approvals. The same library handles knowledge revisions, context selection, structured proposals and read-only audits. |
| [agentboard-cli](crates/agentboard-cli) | Interactive and JSON commands, local document import, Markdown export and the runner launched by tmux. |
| [agentboard-gui](crates/agentboard-gui) | Native egui views for projects, tasks, terminals, evidence review, knowledge, context previews and research. |
| [omp extensions](pi-extension) | Worker tools for reports and knowledge lookups, advisory tools for board operations and Challenge responses. |

SQLite uses WAL and immediate write transactions. Revision checks guard knowledge edits. A partial unique index limits each task to one potentially live run.

<br>

## 📚 Documentation

| | |
|---|---|
| 🚀 **[Getting started](docs/getting-started.md)** | install, doctor and one complete task lifecycle |
| 🏛️ **[Architecture](docs/architecture.md)** | components, data model, status model, knowledge and context selection, design decisions |
| ⌨️ **[CLI reference](docs/cli.md)** | every command incl. `knowledge`, JSON output, exit codes, actors |
| 🔒 **[Security](docs/security.md)** | cage design, what is visible inside, knowledge access, threat model and its limits |
| 🛠️ **[Operations](docs/operations.md)** | data locations, config, backup, migrations, crash recovery, tmux |
| 🧪 **[Acceptance](docs/acceptance.md)** | acceptance tests with results, measurements, known gaps |
| 📝 **[Changelog](CHANGELOG.md)** | user-visible release history |

<br>

## 🧪 Status

| Available in this source tree | Outside the current implementation |
|---|---|
| Full-text search, lexical ranking and traversal of linked entries | Neural semantic search and a global graph layout |
| Role defaults and owner-selected byte budgets | Autonomous budget tuning |
| Structured proposals, deterministic audits and owner review | AI-generated maintenance summaries and automatic graph changes based on audit suggestions |

See the [acceptance notes](docs/acceptance.md) for tested environments and known gaps.

<br>

<div align="center">

**[MIT licensed](LICENSE)** · [Install](#-install) · [First task](#-first-task-end-to-end) · [Documentation](#-documentation)

</div>
