//! Review support: per-run changes, integration state, overlap between tasks.
//! All information comes from git itself; nothing is inferred beyond what git
//! reports, and merge checks are explicitly "committed state only".

use crate::board::Board;
use crate::error::AbResult;
use crate::binding::ReviewBinding;
use crate::git::{self, ChangeSummary, MergeCheck};
use crate::model::*;
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize)]
pub struct RunChanges {
    pub run_id: String,
    pub run_status: RunStatus,
    pub caged: bool,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub worktree_exists: bool,
    pub base_ref: Option<String>,
    pub base_commit: Option<String>,
    pub changes: Option<ChangeSummary>,
    /// Target branch the integration state refers to.
    pub target: Option<String>,
    pub merged_into_target: Option<bool>,
    pub merge_check: Option<MergeCheck>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Overlap {
    pub task_a: String,
    pub run_a: String,
    pub task_b: String,
    pub run_b: String,
    pub files: Vec<String>,
    pub merge_check: Option<MergeCheck>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReviewInfo {
    pub task_id: String,
    pub status: TaskStatus,
    /// Issues of the selected final report plus the candidate checks (same list the approval is bound to).
    pub evidence_issues: Vec<String>,
    pub runs: Vec<RunChanges>,
    pub overlaps: Vec<Overlap>,
    pub integration: Option<String>,
    /// All reports of the task, oldest first.
    pub reports: Vec<Report>,
    /// Which run, final report and state of the work this review is about.
    pub binding: ReviewBinding,
    /// The reports of the selected run, in the order they arrived.
    pub run_reports: Vec<Report>,
    /// Tests of the selected final as reported, with the evidence-file marker.
    pub tests: Vec<TestCheck>,
    /// Files in the artifacts directory of the selected run.
    pub artifacts: Vec<ArtifactInfo>,
    /// Open proposals of the task's reports (raw material; they never block anything).
    pub proposals: Vec<crate::proposals::ProposalRow>,
    /// Challenge notes and other notes on the task.
    pub notes: Vec<TaskNote>,
    /// Recipe attempts on this task (independent recomputations), oldest first. `current` marks the ones
    /// that measured the candidate this review is bound to.
    pub attempts: Vec<AttemptRef>,
    /// Source claims attached to the task.
    pub sources: Vec<crate::sources::SourceClaim>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AttemptRef {
    #[serde(flatten)]
    pub brief: crate::evidence::AttemptBrief,
    /// The attempt measured exactly the candidate this review looks at (a changed candidate makes older
    /// attempts history, they stay listed).
    pub current: bool,
}

/// A test entry of the final report as written, plus whether the file it points at exists.
#[derive(Debug, Clone, Serialize)]
pub struct TestCheck {
    /// Position of the entry in the final report (links to recipe attempts use it).
    pub index: usize,
    pub command_or_description: String,
    pub result: TestResult,
    pub evidence_reference: Option<String>,
    /// `Some(true)`: the reference names a file in the run's artifacts and it exists. `Some(false)`: it
    /// names the artifacts directory and the file is not there. `None`: not checked.
    pub evidence_present: Option<bool>,
    /// The owner's link from this reported test to a recipe attempt (the independent result), if any.
    pub link: Option<crate::evidence::TestLink>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ArtifactInfo {
    pub run_id: String,
    /// Relative to the run's artifacts directory.
    pub path: String,
    pub bytes: u64,
    pub is_image: bool,
}

pub const MAX_ARTIFACTS_LISTED: usize = 1000;
/// Largest artifact the review reads for display (images are decoded by the caller below this size).
pub const MAX_ARTIFACT_VIEW_BYTES: u64 = 8 * 1024 * 1024;

fn artifact_walk(root: &std::path::Path, dir: &std::path::Path, run_id: &str, depth: usize, out: &mut Vec<ArtifactInfo>) {
    if depth > 8 || out.len() >= MAX_ARTIFACTS_LISTED {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let Ok(meta) = std::fs::symlink_metadata(e.path()) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            artifact_walk(root, &e.path(), run_id, depth + 1, out);
        } else if meta.is_file() && out.len() < MAX_ARTIFACTS_LISTED {
            let rel = e.path().strip_prefix(root).unwrap_or(&e.path()).display().to_string();
            let is_image = rel.to_ascii_lowercase().ends_with(".png");
            out.push(ArtifactInfo { run_id: run_id.into(), path: rel, bytes: meta.len(), is_image });
        }
    }
}

pub fn list_run_artifacts(board: &Board, run_id: &str) -> Vec<ArtifactInfo> {
    let root = board.cfg.run_dir(run_id).join("artifacts");
    let mut v = vec![];
    if crate::reports::is_real_dir(&root) {
        artifact_walk(&root, &root, run_id, 0, &mut v);
    }
    v
}

/// Read one artifact for display: a relative path without `..`, a regular file really below the run's
/// artifacts directory (no symlink is followed), at most `max_bytes`.
pub fn read_run_artifact(board: &Board, run_id: &str, rel: &str, max_bytes: u64) -> AbResult<Vec<u8>> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    crate::ids::check_id(crate::ids::IdKind::Run, run_id)?;
    let p = std::path::Path::new(rel);
    if rel.is_empty() || p.is_absolute() || p.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return Err(crate::error::AbError::Invalid("artifact path must be relative, without .. or .".into()));
    }
    let root = std::fs::canonicalize(board.cfg.run_dir(run_id).join("artifacts")).map_err(|e| crate::error::AbError::NotFound(format!("artifacts of {run_id}: {e}")))?;
    let bad = || crate::error::AbError::Invalid(format!("{rel} is not a regular file inside the artifacts of {run_id}"));
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(root.join(p)).map_err(|_| bad())?;
    let meta = f.metadata().map_err(|_| bad())?;
    if !meta.is_file() {
        return Err(bad());
    }
    let real = std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).map_err(|_| bad())?;
    if !real.starts_with(&root) {
        return Err(bad());
    }
    if meta.len() > max_bytes {
        return Err(crate::error::AbError::Invalid(format!("{rel} is {} bytes, over the {max_bytes} byte display limit", meta.len())));
    }
    let mut buf = vec![];
    f.take(max_bytes + 1).read_to_end(&mut buf)?;
    Ok(buf)
}

fn test_checks(board: &Board, final_report: Option<&Report>, artifacts: &[ArtifactInfo]) -> Vec<TestCheck> {
    let Some(b) = final_report.and_then(|r| r.body.as_ref()) else { return vec![] };
    let links = final_report.map(|r| board.test_links_for(&r.id).unwrap_or_default()).unwrap_or_default();
    b.tests
        .iter()
        .enumerate()
        .map(|(index, t)| {
            let evidence_present = t.evidence_reference.as_deref().and_then(|e| {
                let e = e.trim();
                let rel = e.strip_prefix("/agentboard/artifacts/").map(|r| (r, true)).or_else(|| e.strip_prefix("artifacts/").map(|r| (r, false))).unwrap_or((e, false));
                let exists = artifacts.iter().any(|a| a.path == rel.0);
                if exists {
                    Some(true)
                } else if rel.1 {
                    Some(false)
                } else {
                    None
                }
            });
            TestCheck { index, command_or_description: t.command_or_description.clone(), result: t.result, evidence_reference: t.evidence_reference.clone(), evidence_present, link: links.iter().find(|l| l.index == index).cloned() }
        })
        .collect()
}

fn repo_of(board: &Board, task: &Task) -> Option<(PathBuf, Repository)> {
    let r = board.get_repository(task.repository_id.as_deref()?).ok()?;
    Some((PathBuf::from(&r.path), r))
}

pub fn run_changes(board: &Board, run: &Run) -> RunChanges {
    let mut rc = RunChanges {
        run_id: run.id.clone(),
        run_status: run.status,
        caged: run.caged,
        branch: run.branch.clone(),
        worktree: run.worktree_path.clone(),
        worktree_exists: false,
        base_ref: run.base_ref.clone(),
        base_commit: run.base_commit.clone(),
        changes: None,
        target: None,
        merged_into_target: None,
        merge_check: None,
        note: String::new(),
    };
    let (Some(wt), Some(base)) = (&run.worktree_path, &run.base_commit) else {
        rc.note = "no worktree (task without repository)".into();
        return rc;
    };
    let wt = PathBuf::from(wt);
    rc.worktree_exists = wt.is_dir();
    if !rc.worktree_exists {
        rc.note = "worktree directory is missing (deleted or moved); branch may still exist".into();
    } else {
        match git::changes(&wt, base) {
            Ok(c) => rc.changes = Some(c),
            Err(e) => rc.note = format!("cannot read git state: {e}"),
        }
    }
    if let (Ok(task), Some(branch)) = (board.get_task(&run.task_id), &run.branch) {
        if let Some((repo, r)) = repo_of(board, &task) {
            let target = r.default_base.clone().or_else(|| run.base_ref.clone()).unwrap_or_else(|| "HEAD".into());
            if git::branch_exists(&repo, branch) {
                // A branch without commits of its own is trivially an ancestor of its
                // target; that is NOT "merged". Only claim a merge when commits exist.
                let ahead = rc.changes.as_ref().map(|c| c.commits_ahead.len());
                rc.merged_into_target = match ahead {
                    Some(0) => Some(false),
                    _ => git::is_merged(&repo, branch, &target),
                };
                rc.merge_check = Some(git::merge_check(&repo, &target, branch));
                rc.target = Some(target);
            } else {
                rc.note = format!("{} branch '{branch}' no longer exists", rc.note).trim().to_string();
            }
        }
    }
    rc
}

/// One-line statement for code tasks whether the work was integrated. `None` for non-code tasks.
pub fn integration_note(board: &Board, task: &Task) -> Option<String> {
    let runs = board.list_runs_for_task(&task.id).ok()?;
    let run = runs.iter().rev().find(|r| r.branch.is_some())?;
    let rc = run_changes(board, run);
    let (b, t) = (rc.branch.clone()?, rc.target.clone()?);
    let ahead = rc.changes.as_ref().map(|c| c.commits_ahead.len());
    let uncommitted = rc.changes.as_ref().map(|c| c.uncommitted.len()).unwrap_or(0);
    Some(match (ahead, rc.merged_into_target) {
        (Some(0), _) if uncommitted > 0 => format!("code integration: NOTHING integrated — branch {b} has no commits; {uncommitted} uncommitted change(s) exist only in the worktree"),
        (Some(0), _) => format!("code integration: branch {b} has no commits and no changes"),
        (_, Some(true)) if uncommitted > 0 => format!("code integration: committed work of {b} IS merged into {t} (verified with git), but {uncommitted} uncommitted change(s) in the worktree are NOT part of it"),
        (_, Some(true)) => format!("code integration: branch {b} IS merged into {t} (verified with git)"),
        (_, Some(false)) => format!("code integration: branch {b} is NOT merged into {t} yet; done does not imply a merge — merge manually with git"),
        (_, None) => format!("code integration: unknown (git could not determine whether {b} is merged into {t})"),
    })
}

/// Files touched by two or more unfinished code tasks (hint, not a guarantee).
pub fn overlaps(board: &Board, project_id: &str) -> AbResult<Vec<Overlap>> {
    let tasks = board.list_tasks(project_id, None)?;
    let mut entries: Vec<(Task, Run, BTreeSet<String>)> = vec![];
    for t in tasks.into_iter().filter(|t| t.status != TaskStatus::Done && t.repository_id.is_some()) {
        let runs = board.list_runs_for_task(&t.id)?;
        if let Some(run) = runs.into_iter().rev().find(|r| r.worktree_path.is_some() && r.base_commit.is_some()) {
            let wt = PathBuf::from(run.worktree_path.clone().unwrap());
            if wt.is_dir() {
                if let Ok(c) = git::changes(&wt, run.base_commit.as_deref().unwrap()) {
                    entries.push((t, run, c.files.into_iter().collect()));
                }
            }
        }
    }
    let mut out = vec![];
    for i in 0..entries.len() {
        for j in i + 1..entries.len() {
            let (ta, ra, fa) = &entries[i];
            let (tb, rb, fb) = &entries[j];
            if ta.repository_id != tb.repository_id {
                continue;
            }
            let files: Vec<String> = fa.intersection(fb).cloned().collect();
            if files.is_empty() {
                continue;
            }
            let mc = repo_of(board, ta).and_then(|(repo, _)| match (&ra.branch, &rb.branch) {
                (Some(a), Some(b)) => Some(git::merge_check(&repo, a, b)),
                _ => None,
            });
            let note = match mc.as_ref().and_then(|m| m.clean) {
                Some(false) => "both tasks changed the same file(s) AND git reports conflicts between the committed branches".to_string(),
                Some(true) => "both tasks changed the same file(s); committed branches merge without textual conflicts, but uncommitted work and semantic conflicts are NOT checked".to_string(),
                None => "both tasks changed the same file(s); integration state could not be determined — treat as possibly conflicting".to_string(),
            };
            out.push(Overlap { task_a: ta.id.clone(), run_a: ra.id.clone(), task_b: tb.id.clone(), run_b: rb.id.clone(), files, merge_check: mc, note });
        }
    }
    Ok(out)
}

pub fn review_info(board: &Board, task_id: &str) -> AbResult<ReviewInfo> {
    review_info_for(board, task_id, None)
}

/// The review of a task for a chosen final report (`None` = the default selection). Opening a review
/// stores a candidate of the selected run's work (provisional while that run lives).
pub fn review_info_for(board: &Board, task_id: &str, selected_final: Option<&str>) -> AbResult<ReviewInfo> {
    let task = board.get_task(task_id)?;
    let runs = board.list_runs_for_task(task_id)?;
    for r in &runs {
        let _ = board.ingest_run_output(r);
    }
    let runs = board.list_runs_for_task(task_id)?;
    let binding = board.review_binding(&task, selected_final)?;
    if let Some(rid) = &binding.run_id {
        if let Ok(run) = board.get_run(rid) {
            let _ = board.capture_run_candidate(&run, "review");
        }
    }
    let changes = runs.iter().map(|r| run_changes(board, r)).collect();
    let overlaps = overlaps(board, &task.project_id)?
        .into_iter()
        .filter(|o| o.task_a == task_id || o.task_b == task_id)
        .collect();
    let artifacts = binding.run_id.as_deref().map(|r| list_run_artifacts(board, r)).unwrap_or_default();
    let final_report = match &binding.final_id {
        Some(id) => Some(board.get_report(id)?),
        None => None,
    };
    let run_reports = match &binding.run_id {
        Some(r) => board.list_reports_for_run(r)?,
        None => vec![],
    };
    let candidate_digest = binding.candidate_digest().map(str::to_string);
    let attempts = board.attempt_briefs(task_id)?.into_iter().map(|brief| AttemptRef { current: candidate_digest.as_deref() == Some(brief.candidate_digest.as_str()), brief }).collect();
    Ok(ReviewInfo {
        task_id: task.id.clone(),
        status: task.status,
        evidence_issues: binding.issues.clone(),
        runs: changes,
        overlaps,
        integration: integration_note(board, &task),
        reports: board.list_reports(task_id)?,
        tests: test_checks(board, final_report.as_ref(), &artifacts),
        run_reports,
        artifacts,
        proposals: board.list_proposals(None, Some(task_id), None, true)?,
        notes: board.list_task_notes(task_id)?,
        attempts,
        sources: board.list_source_claims(task_id)?,
        binding,
    })
}

/// Full diff of a run's worktree against its base (capped).
pub fn run_diff(board: &Board, run_id: &str, max_bytes: usize) -> AbResult<(String, bool)> {
    let run = board.get_run(run_id)?;
    let (Some(wt), Some(base)) = (run.worktree_path, run.base_commit) else {
        return Err(crate::error::AbError::NotFound(format!("run {run_id} has no worktree")));
    };
    let wt = PathBuf::from(wt);
    if !wt.is_dir() {
        return Err(crate::error::AbError::NotFound(format!("worktree {} is missing", wt.display())));
    }
    git::diff(&wt, &base, max_bytes)
}
