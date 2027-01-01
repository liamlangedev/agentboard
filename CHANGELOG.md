# Changelog

All notable user-visible changes are documented here.

## Unreleased

- **Compass**: one page per project with the goal, settled, rejected, next and open points. It is the first project page. Agents record settled and rejected points only with your own words as a quote. Modes `explore` (collect, no finished concepts) and `build`. `compass check` points out old or contradicting points locally, without a model.
- **Blocks**: a direction split into parts with several options each. You take, rule out and combine; the page shows what the set still needs. CLI, MCP, orchestrator and worker reports can add blocks.
- **Dropped cards**: `task drop` takes a card off the board with a reason; agents are told not to propose it again. `task restore` brings it back.
- **Private GitHub copy by default**: new project folders get a private repository and run branches are pushed to private remotes after a local secret check. Needs `gh`. Switch off with `AGENTBOARD_GITHUB=off` or `[github] enabled = false`. Repositories you registered are never published automatically.
- `agentboard connect claude|omp|agents-md` gives every session of an agent program the project's compass: goal, settled and rejected points, also after context compaction. Workers and orchestrators get it at the top of their brief.
- `agentboard mcp` no longer needs `--project`: it uses the project of the folder it starts in. New tools `get_compass` and, with `--allow-proposals`, `record_compass`.
- Share one project or selected cards with an external MCP client over stdio. Access starts read-only; opt in to proposals. `task show --view` supports `brief`, `description`, `inputs` and `full` (default).
- The orchestrator can check progress and recent knowledge links before reading a full card, and open the description or inputs separately. Large board overviews start compact.
- Orchestrator replies favor short text in split terminals. Automatic charts and Mermaid rendering are off in that chat only.
- Tested with omp **19.8.6** (up from 19.4.11); the functional real-omp tests pass against the installed binary.
- Custom omp providers: `[omp] models_yml` copies a provider config into each run's omp agent directory; the login still arrives only as the token in the variable named by `credential_env`.
- Explore evidence chains and contradictions in **Knowledge → Network**. Search, filter, pan and zoom, then open an entry without losing your map.
- **Overview → Next actions** separates decisions, questions and blockers from ready work. If nothing is ready, it suggests well-defined, unblocked ideas. Opening a task does not start it.
- **Research** separates planned experiments, work in progress, reported outcomes and suggestions. Expand a decision’s **Evidence trail** to inspect prerequisites, sources and conflicts.
- Link a board decision to a technical decision without approving either. The upgrade keeps unambiguous open pairs on the same task with identical titles. Back up your board and update CLI and GUI together: older builds cannot open an upgraded database.
- **Context preview** lists omissions and opens the full entries. The actual packet prioritizes accepted decisions and constraints and active constraints, warning when any are shortened or missing.
- Narrow boards open on a populated lane. **Agents** hides ended sessions from archived projects unless you choose **Include archived**.

- Link project questions, evidence and decisions in **Knowledge**. Search and import documents, review revisions, export Markdown and archive projects without deleting them.
- Preview role-specific context and inspect what workers and orchestrators received. Workers can retrieve more knowledge through a read-only project socket.
- Review individual findings, hypotheses and negative results from reports and orchestrator discussions. Agent-suggested links require owner action.
- Open **Research** to inspect changes since your last visit, unresolved decisions and suggested experiments. Use `knowledge audit`, `knowledge overview` and `knowledge proposals` from the CLI.

## 0.1.1

First published binary release. Adds a CI first-task scenario from Git checkout through owner approval and verifies that the packaged GUI renders before publication. An agent edit marks a task or decision as new again even when it occurs in the same millisecond as the owner's last look.

## 0.1.0

Initial release candidate. The `v0.1.0` tag did not publish a binary release.

### Included

- Native Rust + egui board and CLI backed by one SQLite database.
- Per-task git worktrees and branches for code runs.
- bubblewrap isolation with fail-closed preflight checks.
- Interactive omp sessions in tmux with observable lifecycle signals.
- Explicit owner-controlled start and completion approval.
- Project orchestrators, resumable chats, challenge sessions and worker messages.
- Review views with diff state, reported tests, evidence gaps and overlap detection.
- Audit log, exports, backups, usage reporting and environment diagnostics.
- GitHub Actions CI for clippy, workspace tests, release builds and CLI smoke checks.
- Tagged Linux x86_64 release archives with SHA-256 checksums.
- Release installer for `~/.local/bin` or `AGENTBOARD_INSTALL_DIR`.

### Platform

The 0.1.0 binaries target Linux x86_64. The GUI is built for X11. Runtime integrations such as bubblewrap, tmux, a terminal emulator and omp remain host dependencies and are checked by `agentboard doctor`.
