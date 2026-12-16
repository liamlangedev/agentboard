# Changelog

All notable user-visible changes are documented here.

## Unreleased

- Explore evidence chains and contradictions in **Knowledge → Network**. Search, filter, pan and zoom, then open an entry without losing your map.
- See pending decisions, the next experiment and agent activity in **Research**. Switch between a structured **Context preview** and the exact packet.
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
