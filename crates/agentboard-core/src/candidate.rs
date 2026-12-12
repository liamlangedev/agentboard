//! Candidates: what the work of a run looked like at one moment.
//!
//! A candidate is the git branch, the HEAD commit and a digest of the dirty tree (tracked changes,
//! untracked files that are not ignored, deletions, modes) of a run's checkout. Work folders without
//! git get a manifest of their files (hash, size, mode) with exclusions and limits. Only hashes and
//! metadata are stored, never file contents. Everything under the folder is written by an agent and
//! is untrusted: paths are checked, symlinks are never followed, and a symlink that points out of
//! the tree is recorded as rejected.
//!
//! A candidate captured while the run is still alive is `provisional`. Capturing when a run ends
//! (`reason` `run_end`, or `run_end_observed` when the end was noticed later) gives the sealed
//! candidate a review is bound to.

use crate::board::{log_event, Board};
use crate::db::with_tx;
use crate::error::{AbError, AbResult};
use crate::git;
use crate::ids::{new_id, IdKind};
use crate::model::Run;
use crate::sha256::{hex_of, Sha256};
use crate::util::now;
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_files: usize,
    /// Files larger than this are not read: size and modification time stand in for the hash.
    pub max_hash_bytes: u64,
    pub max_depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_files: 20_000, max_hash_bytes: 64 * 1024 * 1024, max_depth: 40 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub path: String,
    /// git: the two status letters (` M`, `??`, ` D`...); manifest: `file`.
    pub state: String,
    /// `file` | `symlink` | `dir` | `missing`
    pub kind: String,
    pub size: Option<u64>,
    /// Permission bits (octal in the digest).
    pub mode: Option<u32>,
    pub hash: Option<String>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Capture {
    /// `git` or `manifest`
    pub kind: String,
    pub root: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub digest: String,
    pub entries: Vec<Entry>,
    /// Paths that were not read because they are unsafe (symlink out of the tree, bad path).
    pub rejected: Vec<String>,
    /// Paths left out of a manifest on purpose (caches, session files, secrets-like names).
    pub excluded: Vec<String>,
    pub truncated: bool,
}

/// A stored capture.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Candidate {
    pub id: String,
    pub project_id: String,
    pub task_id: String,
    pub run_id: String,
    pub reason: String,
    pub provisional: bool,
    pub captured_at: String,
    #[serde(flatten)]
    pub capture: Capture,
}

const EXCLUDED_DIRS: &[&str] = &[".git", "__pycache__", ".cache", "node_modules", ".venv", ".pytest_cache", ".mypy_cache", ".pi", ".omp", "sessions"];

fn secret_like(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with(".env")
        || n.ends_with(".pem")
        || n.ends_with(".key")
        || n.ends_with(".session")
        || n.starts_with("id_rsa")
        || n.starts_with("id_ed25519")
        || n.contains("credential")
        || n.contains("secret")
        || n == ".netrc"
}

fn safe_rel(p: &str) -> bool {
    !p.is_empty() && Path::new(p).components().all(|c| matches!(c, Component::Normal(_)))
}

fn lexical_normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Describe one path below `root` without ever following a symlink. `Err(reason)` marks the path unsafe.
fn describe(root: &Path, rel: &str, state: &str, limits: &Limits) -> Result<Entry, String> {
    if !safe_rel(rel) {
        return Err(format!("{rel}: path is not a plain relative path"));
    }
    let full = root.join(rel);
    let meta = match std::fs::symlink_metadata(&full) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Entry { path: rel.into(), state: state.into(), kind: "missing".into(), size: None, mode: None, hash: None, note: Some("deleted".into()) });
        }
        Err(e) => return Err(format!("{rel}: {e}")),
    };
    let mode = Some(meta.mode() & 0o7777);
    let ft = meta.file_type();
    if ft.is_symlink() {
        let target = std::fs::read_link(&full).map_err(|e| format!("{rel}: {e}"))?;
        let base = full.parent().unwrap_or(root);
        let resolved = match std::fs::canonicalize(&full) {
            Ok(c) => c,
            Err(_) => lexical_normalize(&if target.is_absolute() { target.clone() } else { base.join(&target) }),
        };
        let canon_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let inside = resolved.starts_with(&canon_root) || resolved.starts_with(root);
        let text = target.to_string_lossy().to_string();
        if !inside {
            return Err(format!("{rel}: symlink to {text} points out of the work tree"));
        }
        return Ok(Entry { path: rel.into(), state: state.into(), kind: "symlink".into(), size: Some(text.len() as u64), mode, hash: Some(hex_of(text.as_bytes())), note: Some(format!("-> {text}")) });
    }
    if ft.is_dir() {
        return Ok(Entry { path: rel.into(), state: state.into(), kind: "dir".into(), size: None, mode, hash: None, note: Some("directory (nested repository?)".into()) });
    }
    if !ft.is_file() {
        return Err(format!("{rel}: not a regular file"));
    }
    let size = meta.len();
    if size > limits.max_hash_bytes {
        let mtime = format!("{}.{}", meta.mtime(), meta.mtime_nsec());
        return Ok(Entry { path: rel.into(), state: state.into(), kind: "file".into(), size: Some(size), mode, hash: None, note: Some(format!("not hashed: {size} bytes is over the {} byte limit (modification time {mtime} stands in)", limits.max_hash_bytes)) });
    }
    // open without following links and confirm where the descriptor really points
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&full).map_err(|e| format!("{rel}: {e}"))?;
    let m2 = f.metadata().map_err(|e| format!("{rel}: {e}"))?;
    if !m2.is_file() {
        return Err(format!("{rel}: not a regular file"));
    }
    {
        use std::os::fd::AsRawFd;
        let real = std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).map_err(|e| format!("{rel}: {e}"))?;
        let canon_root = std::fs::canonicalize(root).map_err(|e| format!("{rel}: {e}"))?;
        if !real.starts_with(&canon_root) {
            return Err(format!("{rel}: resolves outside the work tree ({})", real.display()));
        }
    }
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut r = f;
    loop {
        let n = r.read(&mut buf).map_err(|e| format!("{rel}: {e}"))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(Entry { path: rel.into(), state: state.into(), kind: "file".into(), size: Some(m2.len()), mode, hash: Some(h.finish_hex()), note: None })
}

fn digest_of(kind: &str, head: &Option<String>, entries: &[Entry], rejected: &[String], truncated: bool) -> String {
    let mut h = Sha256::new();
    h.update(format!("agentboard.candidate.v1\n{kind}\nhead={}\ntruncated={truncated}\n", head.clone().unwrap_or_default()).as_bytes());
    for e in entries {
        // oversize files carry their modification time in the note, so a change is still seen
        h.update(format!("{}\0{}\0{}\0{}\0{}\0{}\0{}\n", e.path, e.state, e.kind, e.mode.map(|m| format!("{m:o}")).unwrap_or_default(), e.size.map(|s| s.to_string()).unwrap_or_default(), e.hash.clone().unwrap_or_default(), if e.hash.is_none() && e.kind == "file" { e.note.clone().unwrap_or_default() } else { String::new() }).as_bytes());
    }
    for r in rejected {
        h.update(format!("rejected\0{r}\n").as_bytes());
    }
    h.finish_hex()
}

fn walk(root: &Path, dir: &Path, depth: usize, limits: &Limits, cap: &mut Capture) {
    if depth > limits.max_depth {
        cap.truncated = true;
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut names: Vec<(String, std::fs::FileType)> = rd.flatten().filter_map(|e| Some((e.file_name().into_string().ok()?, e.file_type().ok()?))).collect();
    names.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, ft) in names {
        let rel = dir.join(&name).strip_prefix(root).map(|p| p.to_string_lossy().to_string()).unwrap_or(name.clone());
        if ft.is_dir() {
            if EXCLUDED_DIRS.contains(&name.as_str()) {
                if cap.excluded.len() < 200 {
                    cap.excluded.push(format!("{rel}/"));
                }
                continue;
            }
            walk(root, &dir.join(&name), depth + 1, limits, cap);
            continue;
        }
        if secret_like(&name) {
            if cap.excluded.len() < 200 {
                cap.excluded.push(rel);
            }
            continue;
        }
        if cap.entries.len() >= limits.max_files {
            cap.truncated = true;
            return;
        }
        match describe(root, &rel, "file", limits) {
            Ok(e) => cap.entries.push(e),
            Err(why) => cap.rejected.push(why),
        }
    }
}

/// Capture the state of the folder `root` (a worktree, a checkout or a plain work folder).
pub fn capture_dir(root: &Path, limits: &Limits) -> AbResult<Capture> {
    let canon = std::fs::canonicalize(root).map_err(|e| AbError::NotFound(format!("work folder {}: {e}", root.display())))?;
    let is_git_root = git::toplevel(&canon).map(|t| std::fs::canonicalize(&t).ok().as_deref() == Some(canon.as_path())).unwrap_or(false) && git::has_commits(&canon);
    let mut cap = Capture { kind: if is_git_root { "git" } else { "manifest" }.into(), root: canon.display().to_string(), branch: None, head: None, digest: String::new(), entries: vec![], rejected: vec![], excluded: vec![], truncated: false };
    if is_git_root {
        cap.branch = git::current_branch(&canon);
        cap.head = git::resolve_commit(&canon, "HEAD").ok();
        let mut seen = BTreeMap::new();
        for (xy, path) in git::status_entries(&canon)? {
            seen.insert(path, xy);
        }
        for (path, xy) in seen {
            if cap.entries.len() >= limits.max_files {
                cap.truncated = true;
                break;
            }
            match describe(&canon, &path, &xy, limits) {
                Ok(e) => cap.entries.push(e),
                Err(why) => cap.rejected.push(why),
            }
        }
    } else {
        walk(&canon, &canon, 0, limits, &mut cap);
    }
    cap.entries.sort_by(|a, b| a.path.cmp(&b.path));
    cap.rejected.sort();
    cap.excluded.sort();
    cap.digest = digest_of(&cap.kind, &cap.head, &cap.entries, &cap.rejected, cap.truncated);
    Ok(cap)
}

fn row_candidate(r: &Row) -> rusqlite::Result<Candidate> {
    let js = |c: &str| -> rusqlite::Result<String> { r.get(c) };
    let parse = |c: &str| -> rusqlite::Result<serde_json::Value> { Ok(serde_json::from_str(&js(c)?).unwrap_or(serde_json::Value::Null)) };
    Ok(Candidate {
        id: r.get("id")?,
        project_id: r.get("project_id")?,
        task_id: r.get("task_id")?,
        run_id: r.get("run_id")?,
        reason: r.get("reason")?,
        provisional: r.get::<_, i64>("provisional")? != 0,
        captured_at: r.get("captured_at")?,
        capture: Capture {
            kind: r.get("kind")?,
            root: r.get("root")?,
            branch: r.get("branch")?,
            head: r.get("head")?,
            digest: r.get("digest")?,
            entries: serde_json::from_value(parse("manifest")?).unwrap_or_default(),
            rejected: serde_json::from_value(parse("rejected")?).unwrap_or_default(),
            excluded: serde_json::from_value(parse("excluded")?).unwrap_or_default(),
            truncated: r.get::<_, i64>("truncated")? != 0,
        },
    })
}

/// Where a run's work lives: its worktree, or the folder it worked in directly.
pub fn run_root(run: &Run) -> PathBuf {
    PathBuf::from(run.worktree_path.clone().unwrap_or_else(|| run.workdir.clone()))
}

impl Board {
    /// Capture the work of `run` now. Provisional while the run is alive. A capture identical to the
    /// latest stored one of the run (same digest, same provisional state) is not stored twice.
    pub fn capture_run_candidate(&self, run: &Run, reason: &str) -> AbResult<Candidate> {
        self.capture_run_candidate_with(run, reason, &Limits::default())
    }

    pub fn capture_run_candidate_with(&self, run: &Run, reason: &str, limits: &Limits) -> AbResult<Candidate> {
        let run = self.get_run(&run.id)?; // current status decides provisional
        let cap = capture_dir(&run_root(&run), limits)?;
        let provisional = run.status.is_active();
        let sealing = reason.starts_with("run_end");
        with_tx(&self.conn, |c| {
            let latest = c.query_row("SELECT * FROM candidates WHERE run_id=? ORDER BY captured_at DESC, rowid DESC LIMIT 1", [&run.id], row_candidate).optional()?;
            if let Some(l) = latest {
                // a seal is never skipped when only a non-sealing capture exists with the same digest
                if l.capture.digest == cap.digest && l.provisional == provisional && (!sealing || l.reason.starts_with("run_end")) {
                    return Ok(l);
                }
            }
            let id = new_id(IdKind::Candidate);
            let ts = now();
            c.execute(
                "INSERT INTO candidates (id,project_id,task_id,run_id,kind,reason,provisional,root,branch,head,digest,manifest,rejected,excluded,truncated,captured_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![id, run.project_id, run.task_id, run.id, cap.kind, reason, provisional as i64, cap.root, cap.branch, cap.head, cap.digest,
                    serde_json::to_string(&cap.entries)?, serde_json::to_string(&cap.rejected)?, serde_json::to_string(&cap.excluded)?, cap.truncated as i64, ts],
            )?;
            log_event(c, "board", Some(&run.project_id), Some(&run.task_id), Some(&run.id), "candidate.captured",
                &format!("{reason}{}: {} {}", if provisional { " (provisional)" } else { "" }, cap.kind, &cap.digest[..12]),
                serde_json::json!({"candidate_id": id, "digest": cap.digest, "kind": cap.kind, "head": cap.head, "branch": cap.branch, "reason": reason, "provisional": provisional, "files": cap.entries.len(), "rejected": cap.rejected.len()}))?;
            Ok(Candidate { id, project_id: run.project_id.clone(), task_id: run.task_id.clone(), run_id: run.id.clone(), reason: reason.into(), provisional, captured_at: ts, capture: cap })
        })
    }

    /// Seal the candidate of a run that has ended, once. A run that is still alive, or whose work
    /// folder is gone, is left alone (nothing is invented). Never fails the caller.
    pub fn seal_run_candidate(&self, run_id: &str, reason: &str) {
        let Ok(run) = self.get_run(run_id) else { return };
        if run.status.is_active() {
            return;
        }
        if self.sealed_candidate(run_id).ok().flatten().is_some() {
            return;
        }
        let _ = self.capture_run_candidate(&run, reason);
    }

    pub fn get_candidate(&self, id: &str) -> AbResult<Candidate> {
        crate::ids::check_id(IdKind::Candidate, id)?;
        self.conn.query_row("SELECT * FROM candidates WHERE id=?", [id], row_candidate).optional()?.ok_or_else(|| AbError::NotFound(format!("candidate {id}")))
    }

    pub fn list_candidates(&self, run_id: &str) -> AbResult<Vec<Candidate>> {
        let mut st = self.conn.prepare("SELECT * FROM candidates WHERE run_id=? ORDER BY captured_at, rowid")?;
        let v = st.query_map([run_id], row_candidate)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// The candidate captured when the run ended (earliest sealing capture), if any.
    pub fn sealed_candidate(&self, run_id: &str) -> AbResult<Option<Candidate>> {
        Ok(self.conn.query_row("SELECT * FROM candidates WHERE run_id=? AND provisional=0 AND reason LIKE 'run_end%' ORDER BY captured_at, rowid LIMIT 1", [run_id], row_candidate).optional()?)
    }
}
