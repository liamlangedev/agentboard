//! Review support: per-run changes, integration state, overlap between tasks.
//! All information comes from git itself; nothing is inferred beyond what git
//! reports, and merge checks are explicitly "committed state only".

use crate::board::Board;
use crate::error::AbResult;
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
    pub evidence_issues: Vec<String>,
    pub runs: Vec<RunChanges>,
    pub overlaps: Vec<Overlap>,
    pub integration: Option<String>,
    pub reports: Vec<Report>,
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
    let task = board.get_task(task_id)?;
    let runs = board.list_runs_for_task(task_id)?;
    for r in &runs {
        let _ = board.ingest_run_output(r);
    }
    let runs = board.list_runs_for_task(task_id)?;
    let changes = runs.iter().map(|r| run_changes(board, r)).collect();
    let overlaps = overlaps(board, &task.project_id)?
        .into_iter()
        .filter(|o| o.task_a == task_id || o.task_b == task_id)
        .collect();
    Ok(ReviewInfo {
        task_id: task.id.clone(),
        status: task.status,
        evidence_issues: board.evidence_issues(&task)?,
        runs: changes,
        overlaps,
        integration: integration_note(board, &task),
        reports: board.list_reports(task_id)?,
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
