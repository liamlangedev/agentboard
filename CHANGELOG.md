# Changelog

All notable user-visible changes are documented here.

## 0.1.0

First public release of AgentBoard.
The `v0.1.0` tag is the first published release; this entry describes the scope of that release.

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
