//! A private GitHub copy of the work is the default, not a favour the owner has to ask for.
//!
//! Everything here runs `gh` and `git` as argv (no shell). Automatic actions only ever push
//! `ab/...` run branches and the main branch of repositories AgentBoard published itself (never force, never
//! delete, hooks off), only to a remote `gh` confirms is private, and never break the local action: a failure is recorded as event `github.failed` and shows once in
//! "needs you" until a later push worked. No network call happens inside a database transaction.
//! `AGENTBOARD_GITHUB=off` switches all of it off and wins over `[github]` in the configuration.

use crate::board::{log_event, require_user, Board};
use crate::config::Config;
use crate::db::with_tx;
use crate::error::{AbError, AbResult};
use crate::git;
use crate::model::{Actor, Repository, Run};
use crate::needsyou::NeedsItem;
use crate::util::output_with_timeout;
use crate::{conflict, envfail, invalid};
use rusqlite::params;
use serde::Serialize;
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_BLOB: u64 = 50 * 1024 * 1024;
/// Larger blobs are not read for secrets (they are binaries); the size rule still applies.
const MAX_SCAN_BLOB: u64 = 2 * 1024 * 1024;
const GH_TIMEOUT: Duration = Duration::from_secs(60);
const PUSH_TIMEOUT: Duration = Duration::from_secs(180);
const CACHE_TTL: Duration = Duration::from_secs(60);

#[derive(Clone, Debug)]
pub struct Github {
    enabled: bool,
    why_off: String,
    pub binary: String,
    pub visibility: String,
    pub auto_push: bool,
}

pub fn switched_off_by_env() -> bool {
    matches!(std::env::var("AGENTBOARD_GITHUB").map(|v| v.trim().to_ascii_lowercase()).as_deref(), Ok("off" | "0" | "false" | "no"))
}

impl Github {
    /// The environment switch wins over the configuration.
    pub fn from_config(cfg: &Config) -> Github {
        let g = &cfg.github;
        let (enabled, why_off) = if switched_off_by_env() {
            (false, "AGENTBOARD_GITHUB=off is set in the environment".to_string())
        } else if !g.enabled {
            (false, "[github] enabled = false in the configuration".to_string())
        } else {
            (true, String::new())
        };
        Github { enabled, why_off, binary: g.binary.clone(), visibility: g.visibility.clone(), auto_push: g.auto_push }
    }

    /// Test-only way past the switch: a value that uses the given (fake) binary.
    pub fn with_binary(binary: &str) -> Github {
        Github { enabled: true, why_off: String::new(), binary: binary.into(), visibility: "private".into(), auto_push: true }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    fn require_on(&self) -> AbResult<()> {
        if self.enabled {
            Ok(())
        } else {
            Err(conflict!("GitHub is switched off ({}); nothing was sent anywhere", self.why_off))
        }
    }

    /// The only place that starts the GitHub CLI.
    fn gh(&self, args: &[&str]) -> AbResult<Output> {
        self.require_on()?;
        let mut c = Command::new(&self.binary);
        c.args(args).env("GH_PROMPT_DISABLED", "1").env("GH_NO_UPDATE_NOTIFIER", "1").env("GIT_TERMINAL_PROMPT", "0");
        output_with_timeout(&mut c, GH_TIMEOUT).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => envfail!("the GitHub CLI '{}' was not found; install it (https://cli.github.com) and run `gh auth login`", self.binary),
            std::io::ErrorKind::TimedOut => envfail!("`gh {}` did not answer in time (offline?)", args.first().copied().unwrap_or("")),
            _ => envfail!("cannot run {}: {e}", self.binary),
        })
    }

    /// Logged in? Never returns any of the output (it could name accounts or token fragments).
    pub fn logged_in(&self) -> AbResult<()> {
        let o = self.gh(&["auth", "status"])?;
        if o.status.success() {
            Ok(())
        } else {
            Err(envfail!("gh is not logged in; run `gh auth login` once"))
        }
    }

    fn is_private(&self, url: &str, fresh: bool) -> AbResult<bool> {
        static CACHE: Mutex<Option<HashMap<String, (Instant, bool)>>> = Mutex::new(None);
        if !fresh {
            if let Some((t, v)) = CACHE.lock().unwrap().get_or_insert_with(HashMap::new).get(url) {
                if t.elapsed() < CACHE_TTL {
                    return Ok(*v);
                }
            }
        }
        let o = self.gh(&["repo", "view", url, "--json", "isPrivate", "--jq", ".isPrivate"])?;
        if !o.status.success() {
            return Err(envfail!("gh could not confirm the visibility of the remote (not logged in, offline, or not a GitHub repository)"));
        }
        let v = String::from_utf8_lossy(&o.stdout).trim() == "true";
        CACHE.lock().unwrap().get_or_insert_with(HashMap::new).insert(url.into(), (Instant::now(), v));
        Ok(v)
    }
}

// ------------------------------------------------------------------ git helpers

fn git_out(repo: &Path, args: &[&str]) -> AbResult<Output> {
    let mut c = git::git(repo);
    c.args(args);
    output_with_timeout(&mut c, Duration::from_secs(60)).map_err(|e| envfail!("git {} failed: {e}", args.first().copied().unwrap_or("")))
}

fn git_text(repo: &Path, args: &[&str]) -> Option<String> {
    git_out(repo, args).ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn origin_url(repo: &Path) -> Option<String> {
    git_text(repo, &["remote", "get-url", "origin"]).filter(|s| !s.is_empty())
}

/// Where a push really goes: `pushurl` and `pushInsteadOf` can differ from the address that is fetched.
/// None when there are several, because only one could be checked.
fn push_url(repo: &Path) -> Option<String> {
    git_text(repo, &["remote", "get-url", "--push", "--all", "origin"]).filter(|s| !s.is_empty() && s.lines().count() == 1)
}

/// The remote without credentials that may be embedded in it.
fn show_url(url: &str) -> String {
    match (url.find("://"), url.rfind('@')) {
        (Some(i), Some(at)) if at > i => format!("{}{}", &url[..i + 3], &url[at + 1..]),
        _ => url.to_string(),
    }
}

fn local_branches(repo: &Path) -> Vec<String> {
    git_text(repo, &["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"]).map(|s| s.lines().map(str::to_owned).collect()).unwrap_or_default()
}

fn count(repo: &Path, args: &[&str]) -> usize {
    git_text(repo, args).and_then(|s| s.parse().ok()).unwrap_or(0)
}

// ------------------------------------------------------------------ the secret check

#[derive(Clone, Debug, Serialize)]
pub struct Finding {
    pub commit: String,
    pub path: String,
    pub what: String,
}

fn find_token(data: &[u8], prefix: &str, min: usize, extra: &[u8]) -> bool {
    let p = prefix.as_bytes();
    let mut from = 0;
    while let Some(i) = data[from..].windows(p.len()).position(|w| w == p) {
        let start = from + i + p.len();
        let n = data[start..].iter().take_while(|b| b.is_ascii_alphanumeric() || extra.contains(b)).count();
        if n >= min {
            return true;
        }
        from = start;
    }
    false
}

fn contains(data: &[u8], needle: &str) -> bool {
    data.windows(needle.len()).any(|w| w == needle.as_bytes())
}

/// What a file looks like it contains, judged by name and content, never naming the content.
fn secret_kind(path: &str, data: Option<&[u8]>) -> Option<&'static str> {
    let base = path.rsplit('/').next().unwrap_or(path);
    let env_like = base == ".env" || (base.starts_with(".env.") && !["example", "sample", "template", "dist"].iter().any(|s| base.ends_with(s)));
    if env_like {
        return Some(".env file");
    }
    if matches!(base, "id_rsa" | "id_dsa" | "id_ecdsa" | "id_ed25519") || base.ends_with(".p12") || base.ends_with(".pfx") {
        return Some("private key file");
    }
    let d = data?;
    if contains(d, "-----BEGIN ") && contains(d, "PRIVATE KEY-----") {
        return Some("private key");
    }
    const T: &[(&str, usize, &[u8], &str)] = &[
        ("ghp_", 36, b"", "GitHub token"), ("gho_", 36, b"", "GitHub token"), ("ghu_", 36, b"", "GitHub token"), ("ghs_", 36, b"", "GitHub token"),
        ("github_pat_", 22, b"_", "GitHub token"), ("glpat-", 20, b"-_", "GitLab token"), ("AKIA", 16, b"", "AWS access key"),
        ("xoxb-", 10, b"-", "Slack token"), ("xoxp-", 10, b"-", "Slack token"), ("sk-ant-", 20, b"-_", "Anthropic API key"),
        ("sk_live_", 20, b"", "Stripe key"), ("AIza", 35, b"-_", "Google API key"), ("npm_", 36, b"", "npm token"),
    ];
    T.iter().find(|(p, min, extra, _)| find_token(d, p, *min, extra)).map(|t| t.3)
}

/// Run git with input on stdin (for `cat-file --batch`).
fn git_stdin(repo: &Path, args: &[&str], input: String) -> AbResult<Vec<u8>> {
    use std::io::Write;
    let mut c = git::git(repo);
    c.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = c.spawn().map_err(|e| envfail!("cannot run git: {e}"))?;
    let mut stdin = child.stdin.take().unwrap();
    let w = std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let out = child.wait_with_output().map_err(|e| envfail!("git {} failed: {e}", args[0]))?;
    let _ = w.join();
    if !out.status.success() {
        return Err(envfail!("git {} failed; nothing was checked", args[0]));
    }
    Ok(out.stdout)
}

/// Cheap local check of the commits `revs` selects (for example `["main", "--not", "--remotes=origin"]`):
/// files that are secrets by name or content, and blobs above 50 MB. Only new and changed files count.
pub fn scan_commits(repo: &Path, revs: &[&str]) -> AbResult<Vec<Finding>> {
    let mut args = vec!["-c", "core.quotepath=false", "log", "--raw", "-m", "--no-abbrev", "--no-renames", "--diff-filter=AM", "--format=%x01%H"];
    args.extend_from_slice(revs);
    args.push("--"); // a file named like the branch is not an ambiguity
    let o = git_out(repo, &args)?;
    if !o.status.success() {
        return Err(envfail!("git log failed: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    let mut commit = String::new();
    let mut blobs: BTreeMap<String, (String, String)> = BTreeMap::new(); // oid -> (commit, path)
    for line in String::from_utf8_lossy(&o.stdout).lines() {
        if let Some(c) = line.strip_prefix('\u{1}') {
            commit = c.to_string();
        } else if let Some((meta, path)) = line.strip_prefix(':').and_then(|l| l.split_once('\t')) {
            let f: Vec<&str> = meta.split(' ').collect();
            if f.len() >= 4 && f[1] != "160000" {
                blobs.entry(f[3].to_string()).or_insert((commit.clone(), path.to_string()));
            }
        }
    }
    let mut found = vec![];
    if blobs.is_empty() {
        return Ok(found);
    }
    let sizes = git_stdin(repo, &["cat-file", "--batch-check"], blobs.keys().map(|k| format!("{k}\n")).collect())?;
    let mut small = String::new();
    for l in String::from_utf8_lossy(&sizes).lines() {
        let f: Vec<&str> = l.split(' ').collect();
        if f.len() != 3 || f[1] != "blob" {
            return Err(envfail!("git could not read {l}; nothing was pushed"));
        }
        let size: u64 = f[2].parse().unwrap_or(0);
        let (commit, path) = &blobs[f[0]];
        if size > MAX_BLOB {
            found.push(Finding { commit: commit.clone(), path: path.clone(), what: format!("a file of {} MB (limit 50 MB)", size / 1024 / 1024) });
        } else if let Some(k) = secret_kind(path, None) {
            found.push(Finding { commit: commit.clone(), path: path.clone(), what: k.into() });
        } else if size <= MAX_SCAN_BLOB {
            small.push_str(&format!("{}\n", f[0]));
        }
    }
    let data = git_stdin(repo, &["cat-file", "--batch"], small)?;
    let mut i = 0;
    while i < data.len() {
        let Some(nl) = data[i..].iter().position(|b| *b == b'\n') else { break };
        let head = String::from_utf8_lossy(&data[i..i + nl]).to_string();
        let f: Vec<&str> = head.split(' ').collect();
        if f.len() != 3 {
            i += nl + 1;
            continue;
        }
        let size: usize = f[2].parse().unwrap_or(0);
        let start = i + nl + 1;
        let end = (start + size).min(data.len());
        let (commit, path) = &blobs[f[0]];
        if let Some(k) = secret_kind(path, Some(&data[start..end])) {
            found.push(Finding { commit: commit.clone(), path: path.clone(), what: k.into() });
        }
        i = end + 1;
    }
    found.sort_by(|a, b| (&a.commit, &a.path).cmp(&(&b.commit, &b.path)));
    Ok(found)
}

fn refuse_findings(found: &[Finding]) -> AbResult<()> {
    if found.is_empty() {
        return Ok(());
    }
    let list: Vec<String> = found.iter().take(5).map(|f| format!("{} in commit {} ({})", f.path, &f.commit[..f.commit.len().min(10)], f.what)).collect();
    Err(conflict!(
        "nothing was pushed: {}{}. Remove the file from the history (for example `git rebase -i` or `git filter-repo`), or keep it out of the repository with .gitignore, then push again. The content is not shown here.",
        list.join("; "),
        if found.len() > 5 { format!("; and {} more", found.len() - 5) } else { String::new() }
    ))
}

// ------------------------------------------------------------------ pushing

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// The owner's command: all local branches that are ahead of or missing on origin.
    Explicit,
    /// After a run: only the named branches, and only to a remote confirmed private.
    Auto,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PushOutcome {
    pub pushed: Vec<String>,
    pub skipped: Vec<String>,
}

fn branch_needs_push(repo: &Path, b: &str) -> Result<bool, String> {
    let remote = format!("refs/remotes/origin/{b}");
    let has = git_text(repo, &["rev-parse", "--verify", "--quiet", &remote]).is_some();
    let local = format!("refs/heads/{b}");
    if !has {
        return Ok(true);
    }
    let ahead = count(repo, &["rev-list", "--count", &format!("{remote}..{local}")]);
    let behind = count(repo, &["rev-list", "--count", &format!("{local}..{remote}")]);
    match (ahead, behind) {
        (0, _) => Ok(false),
        (_, 0) => Ok(true),
        _ => Err(format!("{b}: has diverged from origin; AgentBoard never forces, resolve it with git yourself")),
    }
}

fn push_one(repo: &Path, b: &str, upstream: bool) -> AbResult<()> {
    let spec = format!("refs/heads/{b}:refs/heads/{b}");
    let mut c = git::git(repo);
    c.args(["push", "--porcelain"]);
    if upstream {
        c.arg("--set-upstream");
    }
    c.args(["origin", &spec]);
    if std::env::var_os("GIT_SSH_COMMAND").is_none() {
        c.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    let o = output_with_timeout(&mut c, PUSH_TIMEOUT).map_err(|e| match e.kind() {
        std::io::ErrorKind::TimedOut => envfail!("pushing {b} did not finish in time (offline?)"),
        _ => envfail!("cannot run git push: {e}"),
    })?;
    if o.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&o.stderr);
    let why = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("unknown reason");
    Err(envfail!("git push of {b} failed: {}", crate::util::clip(why.trim(), 200)))
}

/// Push local branches that are ahead of or missing on origin: plain pushes, never forced, never deleting.
pub fn push_branches(gh: &Github, repo_path: &Path, mode: Mode, only: &[&str]) -> AbResult<PushOutcome> {
    gh.require_on()?;
    if mode == Mode::Auto && !gh.auto_push {
        return Err(conflict!("automatic pushing is off ([github] auto_push = false)"));
    }
    if origin_url(repo_path).is_none() {
        return Err(conflict!("this repository has no origin; publish it first with `agentboard github publish <repo-id>`"));
    }
    if mode == Mode::Auto && !gh.is_private(&push_url(repo_path).ok_or_else(|| conflict!("origin pushes to several addresses; only `agentboard github push <repo-id>` does that"))?, false)? {
        return Err(conflict!("the remote is not confirmed private; only `agentboard github push <repo-id>` pushes there"));
    }
    let mut out = PushOutcome::default();
    let mut todo = vec![];
    for b in local_branches(repo_path) {
        if mode == Mode::Auto && !only.contains(&b.as_str()) {
            continue;
        }
        match branch_needs_push(repo_path, &b) {
            Ok(true) => todo.push(b),
            Ok(false) => {}
            Err(why) => out.skipped.push(why),
        }
    }
    if todo.is_empty() {
        return Ok(out);
    }
    // full names: a tag of the same name would win otherwise
    let refs: Vec<String> = todo.iter().map(|b| format!("refs/heads/{b}")).collect();
    let mut revs: Vec<&str> = refs.iter().map(String::as_str).collect();
    revs.extend(["--not", "--remotes=origin"]);
    refuse_findings(&scan_commits(repo_path, &revs)?)?;
    gh.logged_in()?;
    for b in todo {
        push_one(repo_path, &b, false)?;
        out.pushed.push(b);
    }
    invalidate(repo_path);
    Ok(out)
}

// ------------------------------------------------------------------ publishing

fn repo_name(folder: &str) -> String {
    let n: String = folder.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' }).collect();
    n.trim_matches(|c| c == '-' || c == '.').to_string()
}

fn publish_inner(gh: &Github, repo: &Repository, name: Option<&str>) -> AbResult<String> {
    gh.require_on()?;
    match gh.visibility.as_str() {
        "private" => {}
        "public" => return Err(invalid!("[github] visibility = \"public\" is refused for automatic creation: a public repository shows your work to everyone and cannot be undone by deleting it later. AgentBoard only creates private repositories; make one public on github.com yourself once you have checked it.")),
        other => return Err(invalid!("[github] visibility = \"{other}\" is not known; the only automatic value is \"private\"")),
    }
    let path = Path::new(&repo.path);
    if origin_url(path).is_some() {
        return Err(conflict!("{} already has an origin; AgentBoard never replaces or reuses an existing remote. Use `agentboard github push {}` instead", repo.path, repo.id));
    }
    let branch = git_text(path, &["symbolic-ref", "--quiet", "HEAD"]).and_then(|r| r.strip_prefix("refs/heads/").map(str::to_owned)).ok_or_else(|| invalid!("{} is on a detached HEAD; check out the default branch first", repo.path))?;
    let folder = path.file_name().and_then(|s| s.to_str()).unwrap_or("repo");
    let name = name.map(str::to_owned).unwrap_or_else(|| repo_name(folder));
    if name.is_empty() || name.len() > 100 || name.starts_with('-') {
        return Err(invalid!("'{name}' is not a usable repository name"));
    }
    refuse_findings(&scan_commits(path, &[&format!("refs/heads/{branch}")])?)?;
    gh.logged_in()?;
    let o = gh.gh(&["repo", "create", &name, "--private", "--source", &repo.path, "--remote", "origin"])?;
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr).to_lowercase();
        return Err(if err.contains("already exists") || err.contains("name already") {
            conflict!("a GitHub repository named '{name}' already exists; AgentBoard never reuses or overwrites one. Choose another name: `agentboard github publish {} --name {name}-2`", repo.id)
        } else {
            envfail!("gh could not create the repository: {}", crate::util::clip(err.lines().find(|l| !l.trim().is_empty()).unwrap_or("unknown error").trim(), 200))
        });
    }
    let url = push_url(path).ok_or_else(|| envfail!("gh reported success but {} has no single origin; check `git remote -v`", repo.path))?;
    if !gh.is_private(&url, true)? {
        return Err(envfail!("the created repository is not private; AgentBoard did not push. Check {} on github.com", show_url(&url)));
    }
    push_one(path, &branch, true)?;
    invalidate(path);
    Ok(branch)
}

fn record(board: &Board, repo: &Repository, actor: &str, kind: &str, msg: &str, extra: serde_json::Value) {
    let mut data = json!({"repository_id": repo.id});
    if let (Some(d), Some(e)) = (data.as_object_mut(), extra.as_object()) {
        d.extend(e.clone());
    }
    let _ = with_tx(&board.conn, |c| log_event(c, actor, Some(&repo.project_id), None, None, kind, msg, data));
}

/// The owner's action: create a PRIVATE repository named like the folder, add `origin`, push the branch.
pub fn publish_repository(gh: &Github, board: &Board, actor: &Actor, repo_id: &str, name: Option<&str>) -> AbResult<()> {
    require_user(actor, "publishing a repository to GitHub")?;
    let repo = board.get_repository(repo_id)?;
    let branch = publish_inner(gh, &repo, name)?;
    let url = origin_url(Path::new(&repo.path)).map(|u| show_url(&u)).unwrap_or_default();
    record(board, &repo, &actor.label(), "github.published", &format!("published {} as a private repository", repo.path), json!({"url": url, "branch": branch}));
    Ok(())
}

// ------------------------------------------------------------------ automatic hooks

fn failed(board: &Board, repo: &Repository, e: &AbError) {
    let why = match e {
        AbError::Conflict(m) | AbError::Environment(m) | AbError::Invalid(m) | AbError::Other(m) => m.clone(),
        other => other.to_string(),
    };
    record(board, repo, "github", "github.failed", &crate::util::clip(&why, 400), json!({}));
}

/// Publish a folder AgentBoard just created (runs in a child process, see `spawn_publish_new_folder`).
pub fn auto_publish_new_folder(gh: &Github, board: &Board, repo_id: &str) -> AbResult<()> {
    let repo = board.get_repository(repo_id)?;
    if !gh.enabled() || !gh.auto_push {
        return Ok(());
    }
    match publish_inner(gh, &repo, None) {
        Ok(branch) => record(board, &repo, "github", "github.published", &format!("published {} as a private repository", repo.path), json!({"branch": branch})),
        Err(e) => failed(board, &repo, &e),
    }
    Ok(())
}

/// After `create_project_folder`: a detached `agentboard github auto <repo-id>` does the network work, so
/// neither the GUI thread nor the orchestrator's request waits for it.
pub fn spawn_publish_new_folder(board: &Board, repo: &Repository) {
    let gh = Github::from_config(&board.cfg);
    if !gh.enabled() || !gh.auto_push {
        return;
    }
    let spawned = crate::runs::locate_cli().and_then(|cli| {
        Command::new(cli).args(["github", "auto", &repo.id]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(|_| ()).map_err(|e| envfail!("{e}"))
    });
    if let Err(e) = spawned {
        failed(board, repo, &e);
    }
}

/// After a run that ended: push its `ab/...` branch when it has commits and the repository has a
/// private origin. Repositories without origin are left alone (existing repos are never published
/// automatically). Call with no transaction open; it may take a while (the runner is a separate process).
pub fn auto_after_run(gh: &Github, board: &Board, run: &Run) {
    if !gh.enabled() || !gh.auto_push {
        return;
    }
    let (Some(rid), Some(branch), Some(base)) = (&run.repository_id, &run.branch, &run.base_commit) else { return };
    auto_push_run_branch(gh, board, rid, branch, base);
}

/// The branch AgentBoard published itself. It keeps following; the default branch of any other repository
/// is only pushed by the owner's command.
fn published_branch(board: &Board, rid: &str) -> Option<String> {
    board.conn.query_row(
        "SELECT json_extract(data,'$.branch') FROM events WHERE kind='github.published' AND json_extract(data,'$.repository_id')=? ORDER BY id DESC LIMIT 1",
        [rid], |r| r.get::<_, Option<String>>(0)).ok().flatten()
}

pub fn auto_push_run_branch(gh: &Github, board: &Board, rid: &str, branch: &str, base: &str) {
    if !gh.enabled() || !gh.auto_push {
        return;
    }
    let Ok(repo) = board.get_repository(rid) else { return };
    let path = Path::new(&repo.path);
    if origin_url(path).is_none() || count(path, &["rev-list", "--count", &format!("{base}..refs/heads/{branch}")]) == 0 {
        return;
    }
    let own = published_branch(board, rid);
    let only: Vec<&str> = [branch].into_iter().filter(|b| b.starts_with("ab/")).chain(own.as_deref()).collect();
    match push_branches(gh, path, Mode::Auto, &only) {
        Ok(o) if !o.pushed.is_empty() => record(board, &repo, "github", "github.pushed", &format!("pushed {}", o.pushed.join(", ")), json!({"branches": o.pushed})),
        Ok(_) => {}
        Err(e) => failed(board, &repo, &e),
    }
}

/// The owner's command: push everything that is ahead of or missing on origin (any visibility).
pub fn push_repository(gh: &Github, board: &Board, actor: &Actor, repo_id: &str) -> AbResult<PushOutcome> {
    require_user(actor, "pushing to GitHub")?;
    let repo = board.get_repository(repo_id)?;
    let o = push_branches(gh, Path::new(&repo.path), Mode::Explicit, &[])?;
    if !o.pushed.is_empty() {
        record(board, &repo, &actor.label(), "github.pushed", &format!("pushed {}", o.pushed.join(", ")), json!({"branches": o.pushed}));
    }
    Ok(o)
}

// ------------------------------------------------------------------ what exists where (local refs only)

#[derive(Clone, Debug, Serialize)]
pub struct RepoStatus {
    pub repository_id: String,
    pub project_id: String,
    pub path: String,
    pub origin: Option<String>,
    /// Commits reachable from a local branch but from no origin ref (0 without origin: see `origin`).
    pub commits_only_here: usize,
    pub last_failure: Option<String>,
}

impl RepoStatus {
    pub fn line(&self) -> String {
        let what = match (&self.origin, self.commits_only_here) {
            (None, _) => "no GitHub copy".to_string(),
            (Some(_), 0) => "everything is on the remote".to_string(),
            (Some(_), n) => format!("{n} commits only on this computer"),
        };
        let fail = self.last_failure.as_ref().map(|f| format!(" (last GitHub problem: {f})")).unwrap_or_default();
        format!("{} {}: {what}{fail}", self.repository_id, self.path)
    }

    pub fn fix(&self) -> Option<String> {
        match (&self.origin, self.commits_only_here) {
            (None, _) => Some(format!("agentboard github publish {}", self.repository_id)),
            (Some(_), 0) => None,
            (Some(_), _) => Some(format!("agentboard github push {}", self.repository_id)),
        }
    }
}

type LocalCache = Mutex<Option<HashMap<String, (Instant, (Option<String>, usize))>>>;
static LOCAL: LocalCache = Mutex::new(None);

fn invalidate(repo: &Path) {
    if let Some(m) = LOCAL.lock().unwrap().as_mut() {
        m.remove(&repo.display().to_string());
    }
}

fn local_state(repo: &Path, cached: bool) -> (Option<String>, usize) {
    let key = repo.display().to_string();
    if cached {
        if let Some((t, v)) = LOCAL.lock().unwrap().get_or_insert_with(HashMap::new).get(&key) {
            if t.elapsed() < CACHE_TTL {
                return v.clone();
            }
        }
    }
    let origin = origin_url(repo).map(|u| show_url(&u));
    let n = if origin.is_some() { count(repo, &["rev-list", "--count", "--branches", "--not", "--remotes=origin"]) } else { 0 };
    LOCAL.lock().unwrap().get_or_insert_with(HashMap::new).insert(key, (Instant::now(), (origin.clone(), n)));
    (origin, n)
}

/// The newest GitHub event of a repository when it is a failure.
fn last_failure(board: &Board, repo_id: &str) -> Option<(String, String)> {
    let (kind, msg, ts): (String, String, String) = board
        .conn
        .query_row(
            "SELECT kind, message, ts FROM events WHERE kind IN ('github.failed','github.pushed','github.published') AND json_extract(data,'$.repository_id')=? ORDER BY id DESC LIMIT 1",
            params![repo_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok()?;
    (kind == "github.failed").then_some((msg, ts))
}

pub fn status(board: &Board, project_id: Option<&str>, cached: bool) -> AbResult<Vec<RepoStatus>> {
    let projects = match project_id {
        Some(p) => vec![board.get_project(p)?.id],
        None => board.list_projects()?.into_iter().map(|p| p.id).collect(),
    };
    let mut v = vec![];
    for p in projects {
        for r in board.list_repositories(&p)? {
            let (origin, n) = local_state(Path::new(&r.path), cached);
            v.push(RepoStatus { repository_id: r.id.clone(), project_id: p.clone(), path: r.path, origin, commits_only_here: n, last_failure: last_failure(board, &r.id).map(|f| f.0) });
        }
    }
    Ok(v)
}

/// "Needs you" items: a failed GitHub action (until a later push worked), and ONE low-priority line per
/// project for repositories that exist only on this computer. Nothing while GitHub is switched off.
pub fn needs_items(board: &Board, pid: &str) -> Vec<NeedsItem> {
    needs_items_with(&Github::from_config(&board.cfg), board, pid)
}

pub fn needs_items_with(gh: &Github, board: &Board, pid: &str) -> Vec<NeedsItem> {
    if !gh.enabled() {
        return vec![];
    }
    let Ok(st) = status(board, Some(pid), true) else { return vec![] };
    let mut items = vec![];
    let mut lonely: Vec<&RepoStatus> = vec![];
    for s in &st {
        if let Some((why, ts)) = last_failure(board, &s.repository_id) {
            let fix = s.fix().unwrap_or_else(|| format!("agentboard github status {pid}"));
            items.push(NeedsItem { priority: 5, category: "github_failed".into(), project_id: pid.into(), task_id: None, ref_id: s.repository_id.clone(), title: format!("GitHub did not work for {}", s.path), detail: format!("{why}. Try again with `{fix}`"), run_state: None, since: ts });
        } else if s.fix().is_some() {
            lonely.push(s);
        }
    }
    if !lonely.is_empty() {
        let detail = lonely.iter().map(|s| format!("{} - fix: `{}`", s.line(), s.fix().unwrap_or_default())).collect::<Vec<_>>().join("; ");
        let since = board.list_repositories(pid).ok().and_then(|r| r.into_iter().map(|r| r.created_at).min()).unwrap_or_default();
        items.push(NeedsItem { priority: 8, category: "github_copy".into(), project_id: pid.into(), task_id: None, ref_id: pid.into(), title: format!("{} of {} repositories have no complete GitHub copy", lonely.len(), st.len()), detail, run_state: None, since });
    }
    items
}

/// For `doctor`: gh present and logged in (never prints tokens).
pub fn doctor_check(cfg: &Config) -> (&'static str, String) {
    let gh = Github::from_config(cfg);
    if !gh.enabled() {
        return ("ok", format!("switched off ({}); nothing is sent to GitHub", gh.why_off));
    }
    match gh.gh(&["--version"]) {
        Err(e) => ("warn", format!("{e}; projects stay local until it is installed")),
        Ok(_) => match gh.logged_in() {
            Ok(()) => ("ok", format!("{} is installed and logged in; new projects get a private repository", gh.binary)),
            Err(e) => ("warn", e.to_string()),
        },
    }
}
