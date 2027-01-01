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

> **Which version?** [Build from source](#build-from-source) for Knowledge, the project network, context previews and Research. The [v0.1.1 release](#release-binary) includes the task board and agent sessions, but not these research tools.

<br>

## ✨ Why AgentBoard

### Run work in parallel

- **Caged by default.** Check the workspace, network and devices before launch. A failed bubblewrap preflight stops the start.
- **Git worktrees.** Each fresh repository run gets a worktree and branch `ab/<run>/<task>`. Check overlapping edits before merging changes yourself.
- **Real terminals.** Watch an interactive `omp` session in tmux, type a correction or return later. Alacritty is the default terminal.
- **A project orchestrator.** Plan work in a resumable `omp` session. The orchestrator can add ideas, propose knowledge and request starts for you to approve.

### Review the results

- **Owner approval.** Inspect the diff, reported tests and missing evidence. Only you can mark a task **Done**.
- **Knowledge review.** Review individual proposals from worker reports or orchestrator sessions separately. **Needs review** also collects disputed claims and entries affected by revised evidence.
- **Activity history.** See who changed a task and trace a run to its report. AgentBoard checks process identity using the boot ID, PID and start time.
- **Project archive.** Hide finished projects from the default lists and restore them later. Nothing is deleted. Knowledge stays searchable by project ID.

### Carry evidence across tasks

- **Knowledge graph.** Trace decisions back to experiments and questions across a project. Choose from 21 kinds, 14 statuses and 11 directed relations.
- **Context preview.** See which entries a worker will receive. Seven role profiles set priorities, link depth and a byte budget.
- **Research dashboard.** See pending decisions, evidence gaps and suggested experiments alongside agent activity.
- **Import and export.** Turn local text, Markdown or PDF files into searchable sources. Export the graph as Markdown with IDs, statuses and links.

<br>

### Keep the goal in every session

The **Compass** is one page per project: the goal, what is settled, what was rejected and what comes next. Every connected agent reads it at the start and again after its context was compacted, so a rejected idea does not come back. Settling or rejecting a point needs your own words as a quote when an agent records it. A local check points out passed dates, missing files and old points without asking a model.

**Blocks** are for open-ended work. Instead of one finished solution you get a direction split into parts with several options each. You take what you like, and the page shows what the set still needs.

Connect a program once: `agentboard connect claude`, `agentboard connect omp` or `agentboard connect agents-md` ([details](docs/cli.md#connect-an-agent-program)).

## 🧬 Knowledge base

Open **Knowledge → Network** to explore the project on a full-width map. Related entries sit close together. Select a card to trace its evidence, use **Links** for the exact relationships or double-click to open the entry. Drag to pan, scroll to zoom and use **Fit** to return to the overview. Search for a title and press Enter to cycle through matches, or filter by area, kind, status and task.

<p align="center">
  <img src="docs/assets/screenshots/network.png" alt="Project-wide network of knowledge entries with links between research topics and evidence" width="100%">
</p>

### Inspect one entry

Search or filter by scope (*Direction*, *Research*, *Questions*, *Experiments*, *Needs review*), kind, status and task. The local graph shows the selected entry’s immediate neighbors. Read the source, follow incoming and outgoing links, edit the entry, promote a proposal, add a link or open its revision history.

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

<p align="center">
  <img src="docs/assets/evidence.svg" alt="The three-blade decision supersedes two blades. Equal-thrust tests found 4.1 dB(A) less noise at 7% higher current. A second test refuted the swept-tip hypothesis.">
</p>

Each hypothesis links to the question via `relates_to`. Each experiment `tests` its hypothesis. The finding `derived_from` the experiment either `supports` or `contradicts` that hypothesis. Here the accepted decision is `derived_from` the three-blade finding and `answers` the question.

A revision keeps the entry ID and preserves the previous text, status, source and author in **History**. If you revise a measurement, the decision derived from it can become **review required**. The flag propagates through chains of links, following `depends_on` and `derived_from` in reverse and skipping `relates_to`. Cycles stop at entries already visited.

Open **Needs review** for proposals, disputes and stale entries. Compare the source with the claim before changing its status. Save an unchanged revision to revalidate it. Updates require the revision you read, so a concurrent edit means you need to check the new version first.

<details>
<summary><b>📚 All kinds, statuses and relations</b></summary>

<br>

**Kinds**
`vision` `objective` `requirement` `constraint` `question` `technology` `hypothesis` `observation` `experiment` `dataset` `finding` `decision` `alternative` `failure` `source` `person` `component` `artifact` `risk` `unknown` `summary`

**Statuses**
`proposed` `open` `planned` `active` `unverified` `hypothesis` `supported` `observed` `reproduced` `disputed` `refuted` `superseded` `closed` `accepted`

**Relations**
`relates_to` `depends_on` `supports` `contradicts` `tests` `produces` `informs` `supersedes` `derived_from` `affects` `answers`

`proposed` and `superseded` entries are never selected automatically for agent context. Imported documents start as `unverified` unless you pass `--status proposed`.
</details>

<br>

## 🎯 Context engine

Open **Knowledge → Context preview** and choose a task or role. Check which profile applies and how much of its byte budget is used. See why each entry was selected, inspect its revision, status and source, then follow the relationships between claims. Switch to the raw text to read or copy the exact knowledge supplement.

<p align="center">
  <img src="docs/assets/screenshots/context-preview.png" alt="Structured preview of the research profile, byte budget and selected evidence for a soil probe experiment" width="100%">
</p>
<p align="center"><sub>The research profile selects evidence for a controlled soil probe experiment. You can inspect the selection before starting a worker.</sub></p>

Selection runs locally using SQLite FTS5, keyword overlap, terms shared across titles and bounded link traversal. The same inputs produce the same selection without embeddings or a model call.

<p align="center">
  <img src="docs/assets/selection.svg" alt="Task links, search results and role preferences feed a ranked selection. The byte budget limits the knowledge added to the brief.">
</p>

### Session permissions

**Worker**

- **Reads:** `brief.md` and project knowledge. The `agentboard_knowledge` tool uses a run-specific socket for search and entry lookup.
- **Submits:** reports with optional knowledge items. The host validates them and records proposals.

**Orchestrator**

- **Reads:** a project opening, plus search results, entry details, history, review, audits and context previews through the board bridge.
- **Submits:** single or batch proposals, task ideas and start requests. You control starts, edits to existing knowledge, links and approvals.

**Snapshots** preserve the generated worker brief or orchestrator opening and recorded knowledge responses by session. Use them to check what was supplied. They cannot show which passages influenced a model’s answer.

### Roles and budgets

The task type selects a profile by default. `knowledge profile` can override the role and set a budget from 1,024 to 256,000 bytes. This budget covers **only the knowledge supplement**. The task instructions and model token limits are separate.

**Task defaults** · Each profile favors the entry kinds listed below it.

- **`engineering`** · 16,000 B · depth 1 · `code` and `general` tasks<br>
  Component, requirement, constraint, artifact.
- **`research`** · 96,000 B · depth 3 · `research` tasks<br>
  Question, alternative, source, hypothesis, experiment, finding, failure, unknown.
- **`hardware`** · 40,000 B · depth 2 · `hardware` tasks<br>
  Component, technology, constraint, experiment, risk.
- **`ml`** · 64,000 B · depth 2 · `ml` tasks<br>
  Dataset, experiment, finding, hypothesis, artifact.

**Other profiles**

- **`reviewer`** · 64,000 B · depth 3 · owner override or preview<br>
  Source, risk, failure, finding, experiment, unknown.
- **`architect`** · 72,000 B · depth 3 · owner override or preview<br>
  Component, requirement, decision, risk, constraint.
- **`orchestrator`** · 48,000 B · depth 2 · orchestrator opening and project-wide preview<br>
  Summary, question, objective, decision, risk, unknown.

Accepted decisions and constraints, plus active constraints, take priority in every profile. **Context preview** shows which candidates fit in full, which were shortened and which did not fit. Open **Omitted** to inspect the originals. If required information is shortened or missing, the worker sees a warning too.

The `reviewer` and `orchestrator` profiles give extra weight to disputed and stale entries. Each body excerpt is limited to one fifth of the budget or 8,000 bytes, whichever is smaller. When traversal finds links, optional entries leave 10% of the budget for relations between selected entries.


<br>

## 🔬 Research workflow

Open **Research** for a founder’s view of the project. Start with the decision that needs your attention. Check what changed since your last visit, where evidence is missing, which experiment to try next and what agents are working on. A technical decision in Knowledge is distinct from a request for your approval.

- **Experiments** lists actual tests and separates plans, work in progress, reported outcomes and records needing review. **Suggestions** lists investigations the audit recommends. A plan linked with `tests` still needs an outcome. Record it with `produces`, including failures.
- **Decisions → Link technical decision** pairs a board request with a knowledge entry by ID. Renaming either record leaves the link intact. **Decide** affects only the board request; **Unlink** keeps both records.
- Expand **Evidence trail** on an open technical decision. Check outstanding dependencies and inspect answers, experiments, support and counterevidence under the entry they refer to. Click a title to read the source. Evidence for one prerequisite is not automatically evidence for the entire decision.

<p align="center">
  <img src="docs/assets/screenshots/research.png" alt="Founder dashboard with a priority decision, evidence gaps, suggested research and agent activity" width="100%">
</p>

In the sensor project, a bench trial suggests salinity affects the readings. Before adding a conductivity sensor, the team needs to know whether the effect holds across salt concentrations. Follow a suggestion to its evidence in **Knowledge**.

### From question to decision

<p align="center">
  <img src="docs/assets/research.svg" alt="Link an experiment to a task, preview and start the worker, then review the task and individual claims separately.">
</p>

A structured report produces individual proposals. A final research report without items yields one proposed finding from its summary. Review those claims and orchestrator proposals against their sources. Record a status and link the evidence, or refute or supersede a claim. Link your decision to the question it answers.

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

<p align="center">
  <img src="docs/assets/architecture.svg" alt="You control starts and approvals through the GUI or CLI. The local core connects SQLite to caged orchestrator and worker sessions.">
</p>

The GUI and CLI share `agentboard-core` for project access, task transitions and approvals. The GUI acts as `user@gui`. The CLI defaults to `user` when both input and output are terminals and to `script` otherwise. The orchestrator talks to the board through project-scoped operations.

Talk to the orchestrator to plan work. The core prepares each worker’s workspace, cage and brief. Watch the workers in tmux and talk to them directly. Two fresh repository runs might use `ab/r1/t1` and `ab/r2/t2` in separate worktrees. Workers send reports, proposals and lifecycle signals back to the host. Their project knowledge lookups are read-only.

### What the orchestrator receives

A new session gets a project overview. A resumed session gets changes since the previous opening. With more than 128 events in scope or over 48,000 bytes of board text, AgentBoard sends a compact index. A compact first opening includes up to 30 unfinished tasks. Both compact formats include up to 32 recent events. `board_overview` uses the same limits; `full=true` requests the full board.

`board_task_show` starts with live excerpts, the latest valid report preview and up to three recent knowledge links with their review status. Use `view=description` or `view=inputs` to read one complete field, or `view=full` for the whole card and its history of runs, reports and notes. These views do not change the stored card or worker brief.

The **48,000-byte orchestrator knowledge budget** is separate from the board text limit. Both new and resumed openings include a fresh knowledge selection.

### The life of a task

<p align="center">
  <img src="docs/assets/lifecycle.svg" alt="Backlog to Ready to In progress. A blocked task can return to Ready or In progress. Review can return work or end in owner-approved Done.">
</p>

You or the orchestrator can add an idea. You can move a ready task back to the backlog. After a final report, request review and check the diff statistics, merge state, overlaps, reported tests and open evidence issues. You can send the task back for more work instead of approving it.

### Where a worker writes

| Start | Workspace |
|---|---|
| Repository | A fresh Git worktree from the chosen committed base. Uncommitted changes in your checkout stay there. |
| Folder without a repository | The worker writes directly to the selected folder. |
| Neither | AgentBoard creates an empty private workspace. |
| Resume | A new run continues the conversation in the previous workspace. |

<br>

## 📸 Screenshots

**Start preview** · Check the workspace, network and devices before launch.

![Start dialog showing workspace and access permissions](docs/assets/screenshots/start-preview.png)

**Review** · Inspect the run, reported tests and evidence.

![Task in review with the evidence block](docs/assets/screenshots/task-review.png)

<details>
<summary><b>Approval, project overview and keyboard navigation</b></summary>

**Approve as done** lists unresolved issues before you decide.

![Completion dialog listing open issues](docs/assets/screenshots/approve-done.png)

Check project goals, decisions and recent activity in **Overview**.

![Project overview with decisions and recent activity](docs/assets/screenshots/overview.png)

Press **Ctrl+K** to find commands, projects, tasks and terminals.

![Command palette](docs/assets/screenshots/command-palette.png)

</details>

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
  <img src="docs/assets/cage.svg" alt="Worker access: private home and temporary files, read-only tools and brief, writable worktree and run outputs. Check network and devices before launch.">
</p>

Bubblewrap gives the worker a private home directory, an allowlisted environment and explicit mounts for tools, workspace and run files. The launch checks the `omp` executable and settings. A failed cage check blocks the start. The orchestrator reads registered project files through read-only mounts and uses the board bridge for permitted operations.

<details>
<summary><b>Inside a repository worker’s cage</b></summary>

- **Writable:** the task worktree, Git objects and its branch refs, `/agentboard/out` for reports and events, artifacts and session logs. The home directory and `/tmp` are private.
- **Read-only:** `/usr`, selected `/etc` files for DNS and TLS, the pinned `/opt/omp/omp` binary, the brief in `/agentboard/in`, and the Git common directory apart from writable mounts. Check the binary’s SHA-256 in the preview. The host mounts one provider access token and removes the token file at the end of the run.
- **Hidden by default:** your home contents (including SSH and GPG keys, `~/.config` and `~/.omp`), unrelated projects and runs, `board.sqlite3`, the X11 socket, `/run/user`, `/sys`, `/dev/input`, `/dev/dri` and the host’s `/dev/pts` and `/dev/shm`.
- **Isolation:** bubblewrap uses `--unshare-all`, `--clearenv` and `--die-with-parent`. Check the network and device exceptions below.
- **Review:** watch or stop the session in tmux, inspect branch commits and check the structured report against the evidence. AgentBoard never merges for you. It keeps a private GitHub copy of new project folders and of worker branches (`ab/...`) by default; it never force-pushes, pushes `main` on its own only in repositories it created itself, and you can switch it off with `AGENTBOARD_GITHUB=off`. See docs/operations.md.

</details>

> [!IMPORTANT]
> Network access is on by default. Worker device access defaults to `all` for supported hardware classes, including cameras and sound devices. Review the preview and [security guide](docs/security.md) before starting a run. A connected agent can send readable data to external services.

**Roles control ranking.** A worker can search and read entries in its project, including proposals and superseded entries. The host fixes the project and session for the lookup socket. Keep secrets out of project knowledge, workspaces and artifacts. Actor labels cannot protect against a hostile process running as your Unix user.

<br>

## 📦 Install

Use Linux x86_64 with Git, tmux 3.2+, bubblewrap and a terminal emulator. The default terminal is Alacritty. Agent runs require a self-contained `omp` binary and a configured model. The GUI uses X11 and OpenGL. Optional tools include `bspc` and `xprop` for terminal focus and `pdftotext` for PDF import.

On Ubuntu 24.04, install the GUI runtime libraries with `sudo apt install libgl1-mesa-dri libxkbcommon-x11-0`. The CLI does not require X11.

### Build from source

Choose this path for **all features shown here**, including Knowledge, Network, Context preview, Research and project archiving. Install stable Rust in addition to the runtime dependencies above. Build both programs from the same checkout.

```sh
git clone https://github.com/liamlangedev/agentboard.git
cd agentboard
cargo install --locked --path crates/agentboard-cli
cargo install --locked --path crates/agentboard-gui
agentboard doctor
```

The CLI includes the tmux runner. If you also installed release binaries, check that `command -v agentboard` and `command -v agentboard-gui` point to the Cargo installation (normally `~/.cargo/bin`).

### Release binary

[Release v0.1.1](https://github.com/liamlangedev/agentboard/releases/tag/v0.1.1) includes the GUI and CLI for board tasks, caged workers, orchestrator sessions and owner review. **It does not include Knowledge, Research, context previews or project archiving.** See the [changelog](CHANGELOG.md) for version details.

The installer needs `curl`, `tar` and `sha256sum`. It downloads the GitHub release archive, verifies its published SHA-256 checksum and installs both programs into `~/.local/bin` by default.

```sh
curl -fsSL https://raw.githubusercontent.com/liamlangedev/agentboard/main/scripts/install.sh |
  AGENTBOARD_VERSION=v0.1.1 bash
agentboard doctor
```

Omit `AGENTBOARD_VERSION=v0.1.1` for the latest published release. Set `AGENTBOARD_INSTALL_DIR` to change the destination.

### Before your first run

For either installation, `agentboard doctor` checks the local tools, cage, terminal, display and disk without starting a worker. Resolve failed checks before launch. Configure your model and provider in the [AgentBoard settings](docs/operations.md).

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

The registered checkout stays in place. Code work happens in the task worktree. Completion approval records your decision in AgentBoard. Merging stays an explicit git operation outside AgentBoard. Pushing is automatic only to private repositories: `ab/...` run branches, and the main branch where AgentBoard created the repository (see docs/operations.md, GitHub). Everything else is pushed by `agentboard github push`.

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

<p align="center">
  <img src="docs/assets/runner.svg" alt="The core starts a runner in tmux. The runner serves a read-only knowledge socket and launches interactive omp inside bubblewrap.">
</p>

- **[agentboard-core](crates/agentboard-core)** handles board rules, SQLite migrations, workspaces, cage checks, run supervision, report ingestion, review and approvals. It also handles knowledge revisions, context selection, structured proposals and read-only audits.
- **[agentboard-cli](crates/agentboard-cli)** provides interactive and JSON commands, local document import, Markdown export and the runner launched by tmux.
- **[agentboard-gui](crates/agentboard-gui)** provides native egui views for projects, tasks, terminals, evidence review, knowledge, context previews and research.
- **[omp extensions](pi-extension)** provide worker tools for reports, lifecycle signals and knowledge lookups, plus advisory tools for board operations and Challenge responses.

On the host, the core calls Git with argument arrays and hooks disabled. It manages `board.sqlite3` (including knowledge nodes, revisions, edges, snapshots and FTS5 search), a run directory with `input/brief.md`, `output/`, `artifacts/` and `sessions/`, and a separate orchestrator bridge for typed `board_*` operations.

SQLite uses WAL and immediate write transactions. Revision checks guard knowledge edits. A partial unique index limits each task to one potentially live run.

<br>

## 📚 Documentation

- **[Getting started](docs/getting-started.md)** · Installation, doctor and one complete task lifecycle.
- **[Architecture](docs/architecture.md)** · Components, data and status models, knowledge, context selection and design decisions.
- **[CLI reference](docs/cli.md)** · Every command including `knowledge`, JSON output, exit codes and actors.
- **[External agents](docs/cli.md#connect-an-agent-program)** · Give Claude Code, omp or another program the compass of each project automatically, or share selected cards over MCP. See [AGENTS.md](AGENTS.md) for how an agent should work.
- **[Security](docs/security.md)** · Cage design, visibility, knowledge access, threat model and limits.
- **[Operations](docs/operations.md)** · Data locations, configuration, backup, migrations, crash recovery and tmux.
- **[Acceptance](docs/acceptance.md)** · Test results, measurements and known gaps.
- **[Changelog](CHANGELOG.md)** · User-visible release history.

<br>

## 🧪 Status

- **Search and graphs.** The source tree supports full-text search, lexical ranking, link traversal and a project-wide network. It does not use neural semantic search.
- **Context.** Roles supply defaults and owners can set byte budgets. AgentBoard does not tune budgets autonomously.
- **Review.** Structured proposals and deterministic audits support owner review. Audits do not generate AI maintenance summaries or automatically change the graph.

See the [acceptance notes](docs/acceptance.md) for tested environments and known gaps.

<br>

<div align="center">

**[MIT licensed](LICENSE)** · [Install](#-install) · [First task](#-first-task-end-to-end) · [Documentation](#-documentation)

</div>
