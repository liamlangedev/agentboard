# Changelog

All notable user-visible changes are documented here.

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
