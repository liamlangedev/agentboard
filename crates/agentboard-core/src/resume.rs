//! Resume: continue the conversation AND the workspace of an ended worker run.
//!
//! "Start" begins a new run and a new conversation. "Resume" creates a NEW run record that points at the
//! old one (`resumed_from`) and goes on exactly where it stopped:
//!
//! - the same task, so reports, events and the candidate capture keep flowing into it, and the one-live-run
//!   rule holds as for every start;
//! - the same workspace (worktree or folder) when it still exists on disk. The older rule "a worktree is
//!   never reused" protects a new run from clobbering another run's files; here the reuse is explicit,
//!   started by the owner, shown in the preview, and refused while another live run works in that folder;
//! - the same conversation: omp is started with `--continue` on the session directory of the new run, which
//!   holds a COPY of the old session log (the old run stays exactly as it ended, a second resume of the
//!   same run continues from the same point, the transcripts of both runs read whole);
//! - the worker extension and the task brief, so `agentboard_report` works for the new run;
//! - NO opening message: the agent waits for the owner.
//!
//! The model defaults to the old run's. The cage, the login hand-over and the mounts are computed afresh,
//! like for every start, and nothing the old run was granted (extra paths) is granted again.

use crate::advisory::has_session_files;
use crate::board::Board;
use crate::cage::{self, GitMounts, PlanInput};
use crate::db::with_tx;
use crate::error::AbResult;
use crate::ids::{new_id, IdKind};
use crate::model::*;
use crate::runs::{dotenv_files, require_start_actor, with_run_id, ResumeInfo, StartOpts, StartPreview};
use crate::{conflict, git, tmux};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Whether "Resume" can be offered for an ended run, and if not, why.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum ResumeAvailability {
    Open,
    /// The reason is shown on the disabled button; "New run" is offered instead.
    Disabled(String),
}

fn count_session_files(dir: &Path, depth: usize) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .map(|e| {
            let p = e.path();
            if p.is_dir() && depth < 4 {
                count_session_files(&p, depth + 1)
            } else if p.extension().is_some_and(|x| x == "jsonl") {
                1
            } else {
                0
            }
        })
        .sum()
}

impl Board {
    /// The run that CREATED the worktree of `run`: its git metadata (`worktrees/<id>`, branch `ab/<id>/...`)
    /// carries that run's id, also for every run that resumed it later.
    pub(crate) fn worktree_owner_id(&self, run: &Run) -> String {
        let mut id = run.id.clone();
        let mut cur = run.resumed_from.clone();
        for _ in 0..1000 {
            let Some(prev) = cur else { break };
            id = prev.clone();
            cur = self.get_run(&prev).ok().and_then(|r| r.resumed_from);
        }
        id
    }

    /// The git metadata directories of the worktree of `run` that its cage must mount.
    pub(crate) fn worktree_git_mounts(&self, run: &Run, common_dir: &str) -> GitMounts {
        let owner = self.worktree_owner_id(run);
        GitMounts {
            common_dir: common_dir.to_string(),
            worktree_git_dir: format!("{common_dir}/worktrees/{owner}"),
            run_ref_dir: format!("{common_dir}/refs/heads/ab/{owner}"),
            run_log_dir: format!("{common_dir}/logs/refs/heads/ab/{owner}"),
        }
    }

    /// Facts that make resuming `run` impossible, independent of options. Cheap: no omp, no cage probe.
    fn resume_blockers(&self, run: &Run) -> AbResult<Vec<String>> {
        let mut v = vec![];
        if run.harness != Harness::Omp {
            v.push(format!("run {} was a {} run; only omp sessions can be resumed (use Transcript to read it)", run.id, run.harness.label()));
            return Ok(v);
        }
        if run.status.is_active() {
            v.push(format!("run {} is still {}: use its Terminal", run.id, run.status));
            return Ok(v);
        }
        if !has_session_files(&self.cfg.run_dir(&run.id).join("sessions")) {
            v.push("there is no session log on disk to continue".into());
        }
        let wd = Path::new(&run.workdir);
        if !wd.is_dir() {
            v.push(format!("its workspace {} does not exist any more, so there is nothing to continue in (use Open chat to talk about the old conversation, or New run)", run.workdir));
        } else if run.repository_id.is_some() && run.worktree_path.is_some() {
            // cheap (no git process; this runs for every card on every redraw): the worktree's own `.git`
            // file names its metadata directory, which must still exist
            let gitdir = std::fs::read_to_string(wd.join(".git")).ok().and_then(|t| t.strip_prefix("gitdir:").map(|g| g.trim().to_string()));
            if !gitdir.as_deref().is_some_and(|g| Path::new(g).is_dir()) {
                v.push("the git metadata of its worktree is gone (the worktree was removed or pruned), so git cannot work in it: use New run".into());
            }
        }
        Ok(v)
    }

    /// Can "Resume" be offered for this run right now? Cheap.
    pub fn resume_availability(&self, run_id: &str) -> AbResult<ResumeAvailability> {
        let run = self.get_run(run_id)?;
        if let Some(why) = self.resume_blockers(&run)?.into_iter().next() {
            return Ok(ResumeAvailability::Disabled(why));
        }
        let task = self.get_task(&run.task_id)?;
        if !matches!(task.status, TaskStatus::Ready | TaskStatus::InProgress) {
            return Ok(ResumeAvailability::Disabled(format!("the task is {}; move it to ready first", task.status)));
        }
        if let Some(r) = self.active_run_for_task(&task.id)? {
            return Ok(ResumeAvailability::Disabled(format!("run {} is already {} for this task", r.id, r.status)));
        }
        Ok(ResumeAvailability::Open)
    }

    /// Everything the owner must see before a resume. Read-only. The result is a start preview whose
    /// `resumed_from` says what is continued; `branch`, `worktree_path` and `workdir` are the OLD run's.
    pub fn resume_preview(&self, run_id: &str, opts: &StartOpts) -> AbResult<StartPreview> {
        let old = self.get_run(run_id)?;
        let task = self.get_task(&old.task_id)?;
        let mut warnings = vec![];
        let mut blockers = self.resume_blockers(&old)?;
        if !matches!(task.status, TaskStatus::Ready | TaskStatus::InProgress) {
            blockers.push(format!("task is {}; move it to ready first", task.status));
        }
        if let Some(r) = self.active_run_for_task(&task.id)? {
            blockers.push(format!("run {} is already {} for this task (resolve it before starting another)", r.id, r.status));
        }
        for o in self.list_runs(Some(&old.project_id), true)? {
            if o.id != old.id && o.workdir == old.workdir {
                blockers.push(format!("run {} works in the same workspace right now; two agents in one folder would overwrite each other's work", o.id));
            }
        }
        let live_chats: Vec<String> = self
            .list_chats(&crate::chat::ChatSource::Run(old.id.clone()))?
            .into_iter()
            .filter(|c| c.status.is_active())
            .map(|c| c.id)
            .collect();
        if !live_chats.is_empty() {
            warnings.push(format!("a chat of this run is open ({}); its changes and this run's would mix in the workspace", live_chats.join(", ")));
        }
        let granted = old.permissions.get("mounts").and_then(|m| m.as_array()).map(|a| a.iter().filter(|m| m.get("why").and_then(|w| w.as_str()).is_some_and(|w| w.starts_with("extra path granted"))).count()).unwrap_or(0);
        if granted > 0 && opts.extra_ro.is_empty() && opts.extra_rw.is_empty() {
            warnings.push(format!("the old run had {granted} extra path(s) granted by you; they are not granted again (add them in this dialog if you want them)"));
        }
        if !old.caged && !opts.uncaged {
            warnings.push("the old run was started UNCAGED; this one is caged (choose uncaged in the options to repeat that)".into());
        }
        let model_choice = opts.model.clone().or_else(|| old.model.clone());
        let (binary, model_shown, agent) = self.omp_agent_part(model_choice.as_deref(), &mut blockers, &mut warnings);
        let caged = !opts.uncaged;
        if opts.uncaged && self.cfg.cage.required {
            warnings.push("cage is configured as REQUIRED; this run is started UNCAGED by explicit user choice and will be marked as such".into());
        }
        let (run_dir, _) = self.paths_for_run(&task, "r-0000000000");
        let workdir = PathBuf::from(&old.workdir);
        let gm: Option<GitMounts> = match (&old.repository_id, &old.worktree_path) {
            (Some(rid), Some(_)) => self.get_repository(rid).ok().and_then(|r| git::common_dir(Path::new(&r.path)).ok()).map(|common| self.worktree_git_mounts(&old, &common.display().to_string())),
            _ => None,
        };
        if let Some(g) = &gm {
            if !Path::new(&g.run_ref_dir).is_dir() {
                blockers.push(format!("the branch of the old worktree (refs/heads/ab/{}/...) is gone: use New run", self.worktree_owner_id(&old)));
            }
        }
        let ext = self.omp_extension_host_path();
        let plan = if caged && agent.as_ref().and_then(|a| a.binary.as_ref()).is_some() {
            match cage::plan(&PlanInput {
                cfg: &self.cfg,
                run_dir: &run_dir,
                workdir: &workdir,
                git: gm,
                extension_host_path: &ext,
                extra_ro: &opts.extra_ro,
                extra_rw: &opts.extra_rw,
                harness: Harness::Omp,
                agent: agent.clone(),
            }) {
                Ok(p) => p,
                Err(e) => {
                    blockers.push(format!("cage plan: {e}"));
                    cage::uncaged_plan(&workdir, agent.clone())
                }
            }
        } else {
            cage::uncaged_plan(&workdir, agent.clone())
        };
        warnings.extend(plan.warnings.iter().cloned());
        for d in dotenv_files(self, &task, &workdir, old.base_commit.as_deref()) {
            warnings.push(format!("the workspace contains {d}: omp loads project .env files into its environment (it could redirect provider endpoints); check it before you start"));
        }
        if caged {
            if let Err(e) = cage::bwrap_smoke(&self.cfg) {
                blockers.push(format!("cage unavailable: {e}"));
            }
        }
        let sessions = self.cfg.run_dir(&old.id).join("sessions");
        Ok(StartPreview {
            resumed_from: Some(ResumeInfo {
                run_id: old.id.clone(),
                session_dir: sessions.display().to_string(),
                session_files: count_session_files(&sessions, 0),
                workspace_exists: workdir.is_dir(),
                workspace: old.workdir.clone(),
            }),
            task_id: task.id.clone(),
            task_title: task.title.clone(),
            harness: Harness::Omp,
            binary,
            caged,
            repository: old.repository_id.clone(),
            base_ref: old.base_ref.clone(),
            base_commit: old.base_commit.clone(),
            branch: old.branch.clone(),
            worktree_path: old.worktree_path.clone(),
            workdir: old.workdir.clone(),
            plan,
            model: model_shown,
            warnings,
            blockers,
        })
    }

    /// Resume an ended run (owner only). Creates a new run of the same task; the old run is not changed.
    pub fn resume_run(&self, actor: &Actor, run_id: &str, opts: &StartOpts) -> AbResult<Run> {
        require_start_actor(actor)?;
        let preview = self.resume_preview(run_id, opts)?;
        if !preview.blockers.is_empty() {
            return Err(conflict!("cannot resume: {}", preview.blockers.join("; ")));
        }
        let old = self.get_run(run_id)?;
        let task = self.get_task(&old.task_id)?;
        let new_id = new_id(IdKind::Run);
        let tmux_name = tmux::session_name(&new_id)?;
        let preview = with_run_id(preview, &new_id);
        let was_ready = task.status == TaskStatus::Ready;
        with_tx(&self.conn, |c| self.reserve_run(c, actor, &task, &preview, None, &new_id, &tmux_name))?;
        self.launch_run(actor, &task, &new_id, &tmux_name, &preview, opts, was_ready)
    }
}

