//! Git integration via the installed `git` binary (no shell, argv only).
//!
//! Host-side git invocations on agent-written worktrees disable hooks and
//! fsmonitor, because a caged agent controls the worktree contents.

use crate::error::{AbError, AbResult};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SAFE_ARGS: &[&str] = &["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false"];

pub(crate) fn git(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.args(SAFE_ARGS).arg("-C").arg(dir);
    c.env("GIT_TERMINAL_PROMPT", "0").env("GIT_OPTIONAL_LOCKS", "0").env("LC_ALL", "C");
    c
}

fn run(mut c: Command) -> AbResult<Output> {
    c.output().map_err(|e| AbError::Environment(format!("cannot run git: {e}")))
}

fn ok_stdout(c: Command, what: &str) -> AbResult<String> {
    let out = run(c)?;
    if !out.status.success() {
        return Err(AbError::Environment(format!(
            "git {what} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// Names of the files at the top level of `commit` (no content is read).
pub fn root_files(repo: &Path, commit: &str) -> Vec<String> {
    let mut c = git(repo);
    c.args(["ls-tree", "--name-only", commit]);
    match run(c) {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).lines().map(str::to_owned).collect(),
        _ => vec![],
    }
}

/// Top-level directory of the repository containing `path`.
pub fn toplevel(path: &Path) -> AbResult<PathBuf> {
    let mut c = git(path);
    c.args(["rev-parse", "--show-toplevel"]);
    let out = run(c)?;
    if !out.status.success() {
        return Err(AbError::Invalid(format!("{} is not inside a git repository", path.display())));
    }
    Ok(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}

pub fn has_commits(repo: &Path) -> bool {
    let mut c = git(repo);
    c.args(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]);
    run(c).map(|o| o.status.success()).unwrap_or(false)
}

/// Resolve a ref (branch, tag, commit) to a full commit id.
pub fn resolve_commit(repo: &Path, rev: &str) -> AbResult<String> {
    if rev.starts_with('-') || rev.is_empty() {
        return Err(AbError::Invalid(format!("invalid git revision '{rev}'")));
    }
    let mut c = git(repo);
    c.args(["rev-parse", "--verify", "--quiet", "--end-of-options", &format!("{rev}^{{commit}}")]);
    let out = run(c)?;
    if !out.status.success() {
        return Err(AbError::Invalid(format!("git revision '{rev}' not found in {}", repo.display())));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn current_branch(repo: &Path) -> Option<String> {
    let mut c = git(repo);
    c.args(["symbolic-ref", "--quiet", "--short", "HEAD"]);
    run(c).ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

pub fn branch_exists(repo: &Path, branch: &str) -> bool {
    let mut c = git(repo);
    c.args(["show-ref", "--verify", "--quiet", &format!("refs/heads/{branch}")]);
    run(c).map(|o| o.status.success()).unwrap_or(false)
}

pub fn check_branch_name(repo: &Path, branch: &str) -> AbResult<()> {
    let mut c = git(repo);
    c.args(["check-ref-format", "--branch", branch]);
    let out = run(c)?;
    if !out.status.success() {
        return Err(AbError::Invalid(format!("invalid branch name '{branch}'")));
    }
    Ok(())
}

/// Uncommitted changes (tracked + untracked) of a checkout, porcelain lines.
pub fn status_porcelain(dir: &Path) -> AbResult<Vec<String>> {
    let mut c = git(dir);
    c.args(["status", "--porcelain=v1", "--untracked-files=all"]);
    Ok(ok_stdout(c, "status")?.lines().map(|s| s.to_string()).filter(|s| !s.is_empty()).collect())
}

/// One entry of `git status --porcelain=v1 -z --untracked-files=all`: the two-letter state and the path
/// (paths are exact, never quoted). For a rename or copy `path` is the new name.
pub fn status_entries(dir: &Path) -> AbResult<Vec<(String, String)>> {
    let mut c = git(dir);
    c.args(["status", "--porcelain=v1", "-z", "--untracked-files=all"]);
    let out = run(c)?;
    if !out.status.success() {
        return Err(AbError::Environment(format!("git status failed: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    let mut it = out.stdout.split(|b| *b == 0).filter(|s| !s.is_empty());
    let mut v = vec![];
    while let Some(e) = it.next() {
        if e.len() < 4 {
            continue;
        }
        let xy = String::from_utf8_lossy(&e[..2]).to_string();
        let path = String::from_utf8_lossy(&e[3..]).to_string();
        if xy.contains('R') || xy.contains('C') {
            it.next(); // the old name follows as its own field
        }
        v.push((xy, path));
    }
    Ok(v)
}

pub fn common_dir(dir: &Path) -> AbResult<PathBuf> {
    let mut c = git(dir);
    c.args(["rev-parse", "--path-format=absolute", "--git-common-dir"]);
    Ok(PathBuf::from(ok_stdout(c, "rev-parse --git-common-dir")?))
}

pub fn git_dir(dir: &Path) -> AbResult<PathBuf> {
    let mut c = git(dir);
    c.args(["rev-parse", "--path-format=absolute", "--git-dir"]);
    Ok(PathBuf::from(ok_stdout(c, "rev-parse --git-dir")?))
}

pub fn config_get(dir: &Path, key: &str) -> Option<String> {
    let mut c = git(dir);
    c.args(["config", "--get", key]);
    run(c).ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// Remote URLs that embed credentials (https://user:token@host/...).
pub fn remotes_with_credentials(dir: &Path) -> Vec<String> {
    let mut c = git(dir);
    c.args(["config", "--get-regexp", r"^remote\..*\.url$"]);
    let Ok(out) = run(c) else { return vec![] };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (name, url) = l.split_once(' ')?;
            let rest = url.split_once("://")?.1;
            let host_part = rest.split('/').next().unwrap_or("");
            if host_part.contains('@') && url.starts_with("http") {
                Some(name.trim_start_matches("remote.").trim_end_matches(".url").to_string())
            } else {
                None
            }
        })
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RepoState {
    pub path: String,
    pub has_commits: bool,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub uncommitted: Vec<String>,
}

pub fn repo_state(repo: &Path) -> AbResult<RepoState> {
    let has = has_commits(repo);
    Ok(RepoState {
        path: repo.display().to_string(),
        has_commits: has,
        head: if has { resolve_commit(repo, "HEAD").ok() } else { None },
        branch: current_branch(repo),
        uncommitted: status_porcelain(repo).unwrap_or_default(),
    })
}

/// Create a new worktree with a new branch at `base_commit`. Never reuses an
/// existing branch or path.
pub fn create_worktree(repo: &Path, branch: &str, path: &Path, base_commit: &str) -> AbResult<()> {
    check_branch_name(repo, branch)?;
    if branch_exists(repo, branch) {
        return Err(AbError::Conflict(format!("branch '{branch}' already exists; refusing to reuse it")));
    }
    if path.exists() {
        return Err(AbError::Conflict(format!("worktree path {} already exists; refusing to overwrite", path.display())));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut c = git(repo);
    c.args(["worktree", "add", "--no-track", "-b", branch]).arg(path).arg(base_commit);
    ok_stdout(c, "worktree add")?;
    Ok(())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ChangeSummary {
    /// Files changed relative to the base commit (committed + uncommitted + untracked).
    pub files: Vec<String>,
    pub commits_ahead: Vec<String>,
    pub uncommitted: Vec<String>,
    pub diffstat: String,
}

/// Paths relative to the base, including untracked files, without computing a diffstat or history.
pub fn changed_files(worktree: &Path, base_commit: &str) -> AbResult<Vec<String>> {
    let mut files = std::collections::BTreeSet::new();
    let mut c = git(worktree);
    c.args(["diff", "--name-only", base_commit, "--"]);
    for l in ok_stdout(c, "diff --name-only")?.lines() {
        files.insert(l.to_string());
    }
    let mut c = git(worktree);
    c.args(["ls-files", "--others", "--exclude-standard"]);
    for l in ok_stdout(c, "ls-files")?.lines() {
        files.insert(l.to_string());
    }
    Ok(files.into_iter().filter(|s| !s.is_empty()).collect())
}

pub fn changes(worktree: &Path, base_commit: &str) -> AbResult<ChangeSummary> {
    let files = changed_files(worktree, base_commit)?;
    let mut c = git(worktree);
    c.args(["log", "--oneline", "--no-decorate", &format!("{base_commit}..HEAD")]);
    let commits_ahead = ok_stdout(c, "log")?.lines().map(|s| s.to_string()).collect();
    let mut c = git(worktree);
    c.args(["diff", "--stat", base_commit, "--"]);
    let diffstat = ok_stdout(c, "diff --stat")?;
    Ok(ChangeSummary {
        files,
        commits_ahead,
        uncommitted: status_porcelain(worktree).unwrap_or_default(),
        diffstat,
    })
}

/// Full diff of the worktree (including uncommitted tracked changes) against the base.
/// Untracked files are listed separately by `changes`.
pub fn diff(worktree: &Path, base_commit: &str, max_bytes: usize) -> AbResult<(String, bool)> {
    let mut c = git(worktree);
    c.args(["diff", "--no-color", "--no-ext-diff", base_commit, "--"]);
    let out = run(c)?;
    if !out.status.success() {
        return Err(AbError::Environment(format!("git diff failed: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    let truncated = out.stdout.len() > max_bytes;
    let slice = &out.stdout[..out.stdout.len().min(max_bytes)];
    Ok((String::from_utf8_lossy(slice).to_string(), truncated))
}

/// Is `branch` already contained in `target`?
pub fn is_merged(repo: &Path, branch: &str, target: &str) -> Option<bool> {
    let mut c = git(repo);
    c.args(["merge-base", "--is-ancestor", branch, target]);
    let out = run(c).ok()?;
    match out.status.code() {
        Some(0) => Some(true),
        Some(1) => Some(false),
        _ => None,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MergeCheck {
    pub target: String,
    pub clean: Option<bool>,
    pub conflicting_files: Vec<String>,
    pub message: String,
}

/// Dry-run merge with `git merge-tree --write-tree` (git >= 2.38). Does not
/// touch any working tree or ref. Only checks committed state of `branch`.
pub fn merge_check(repo: &Path, target: &str, branch: &str) -> MergeCheck {
    let mut c = git(repo);
    c.args(["merge-tree", "--write-tree", "--name-only", "--no-messages", target, branch]);
    match run(c) {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            match out.status.code() {
                Some(0) => MergeCheck { target: target.into(), clean: Some(true), conflicting_files: vec![], message: "git merge-tree: no conflicts in committed changes".into() },
                Some(1) => MergeCheck {
                    target: target.into(),
                    clean: Some(false),
                    conflicting_files: text.lines().skip(1).filter(|l| !l.is_empty()).map(|s| s.to_string()).collect(),
                    message: "git merge-tree reports conflicts".into(),
                },
                _ => MergeCheck { target: target.into(), clean: None, conflicting_files: vec![], message: format!("merge check failed: {}", String::from_utf8_lossy(&out.stderr).trim()) },
            }
        }
        Err(e) => MergeCheck { target: target.into(), clean: None, conflicting_files: vec![], message: e.to_string() },
    }
}

pub fn git_available() -> Option<String> {
    Command::new("git").arg("--version").output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// `git init` plus an empty first commit in a folder that was just created (host side, no hooks).
pub fn init_with_empty_commit(dir: &Path) -> AbResult<()> {
    let mut c = git(dir);
    c.args(["init", "-q", "-b", "main"]);
    ok_stdout(c, "init")?;
    let mut c = git(dir);
    c.args(["-c", "user.name=AgentBoard", "-c", "user.email=agentboard@agentboard.invalid", "commit", "-q", "--allow-empty", "-m", "Initial commit (created by AgentBoard)"]);
    ok_stdout(c, "commit")?;
    Ok(())
}
