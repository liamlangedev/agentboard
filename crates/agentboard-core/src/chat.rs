//! Reopened chats: going back into the conversation of an ended worker run or Challenge.
//!
//! The session logs of runs stay on disk (`<data>/runs/<run>/sessions`, `<data>/challenges/<id>/sessions`).
//! "Open chat" starts omp again on exactly that session directory (`--continue`) in a NEW cage, with the
//! same pinned flags, settings and login hand-over as every session, and **no opening message**: the agent
//! waits for the owner and does nothing by itself. A chat is a row of `advisory_runs` with the kind `chat`
//! (so its runner, reconcile, terminal and close paths are the ones of the other advisory sessions); it
//! points at its source run or Challenge and says what workspace it got. It never changes the task, never
//! creates a run, and nothing it does is reported to the board: the only record is "chat reopened" and
//! "chat ended" with times in the history of the run.
//!
//! Workspace: the run's worktree or folder is writable inside the chat only while it still exists on disk;
//! otherwise the chat has no workspace (its scratch directory is the only writable place) and the preview
//! says so. Hardware, the board database and the bridge are never part of a chat.

use crate::advisory::{has_session_files, AdvisoryPreview, OpenOutcome};
use crate::board::{log_event, require_user, Board};
use crate::cage::{self, GitMounts};
use crate::db::with_tx;
use crate::error::{AbError, AbResult};
use crate::ids::{new_id, IdKind};
use crate::model::*;
use crate::procinfo;
use crate::util::now;
use crate::{conflict, git, invalid, tmux};
use rusqlite::params;
use serde::Serialize;
use serde_json::json;
use std::path::{Path, PathBuf};

/// What a chat continues.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatSource {
    Run(String),
    Challenge(String),
}

impl ChatSource {
    pub fn id(&self) -> &str {
        match self {
            ChatSource::Run(i) | ChatSource::Challenge(i) => i,
        }
    }
}

/// Whether "Open chat" can be offered for a source, and if not, why.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum ChatAvailability {
    /// Can be opened (a new chat session starts).
    Open,
    /// A chat of this source is live: opening only attaches a terminal to it.
    Live(String),
    /// Cannot be opened; the reason is shown on the disabled button.
    Disabled(String),
}

/// Copy a directory tree of plain files (the evidence pack of a Challenge), never following links.
fn copy_tree(from: &Path, to: &Path, depth: usize) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)?.flatten() {
        let ft = e.file_type()?;
        let t = to.join(e.file_name());
        if ft.is_dir() && depth < 6 {
            copy_tree(&e.path(), &t, depth + 1)?;
        } else if ft.is_file() {
            std::fs::copy(e.path(), &t)?;
        }
    }
    Ok(())
}

impl Board {
    pub fn chat_dir(&self, id: &str) -> PathBuf {
        self.cfg.data_dir().join("chats").join(id)
    }

    /// Session directory of the source (where omp's old session log lives).
    pub fn chat_source_sessions(&self, source: &ChatSource) -> PathBuf {
        match source {
            ChatSource::Run(r) => self.cfg.run_dir(r).join("sessions"),
            ChatSource::Challenge(c) => self.challenge_dir(c).join("sessions"),
        }
    }

    /// Chats of an ended run or Challenge, oldest first.
    pub fn list_chats(&self, source: &ChatSource) -> AbResult<Vec<AdvisoryRun>> {
        let col = match source {
            ChatSource::Run(_) => "source_run_id",
            ChatSource::Challenge(_) => "source_advisory_id",
        };
        let sql = format!("SELECT * FROM advisory_runs WHERE kind='chat' AND {col}=? ORDER BY created_at, id");
        let mut st = self.conn.prepare(&sql)?;
        let v = st.query_map([source.id()], crate::advisory::row_advisory)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// The live chat of a source, if any.
    pub fn live_chat(&self, source: &ChatSource) -> AbResult<Option<AdvisoryRun>> {
        Ok(self.list_chats(source)?.into_iter().find(|c| c.status.is_active()))
    }

    /// Can a chat be opened for this source right now? Cheap: no omp, no cage probe.
    pub fn chat_availability(&self, source: &ChatSource) -> AbResult<ChatAvailability> {
        if let Some(c) = self.live_chat(source)? {
            return Ok(ChatAvailability::Live(c.id));
        }
        Ok(match self.chat_source_blocker(source)? {
            Some(why) => ChatAvailability::Disabled(why),
            None => ChatAvailability::Open,
        })
    }

    /// Why the source cannot be continued, if it cannot.
    fn chat_source_blocker(&self, source: &ChatSource) -> AbResult<Option<String>> {
        match source {
            ChatSource::Run(id) => {
                let run = self.get_run(id)?;
                if run.harness != Harness::Omp {
                    return Ok(Some(format!("run {id} was a {} run; only omp sessions can be continued (use Transcript to read it)", run.harness.label())));
                }
                if run.status.is_active() {
                    return Ok(Some(format!("run {id} is still {}: use its Terminal", run.status)));
                }
            }
            ChatSource::Challenge(id) => {
                let a = self.get_advisory(id)?;
                if a.kind != AdvisoryKind::Challenge {
                    return Ok(Some(format!("{id} is not a Challenge")));
                }
                if matches!(a.status, AdvisoryStatus::Requested | AdvisoryStatus::Rejected) {
                    return Ok(Some(format!("Challenge {id} was never started, so there is no chat")));
                }
                if a.status.is_active() {
                    return Ok(Some(format!("Challenge {id} is still {}: use its Terminal", a.status)));
                }
            }
        }
        if !has_session_files(&self.chat_source_sessions(source)) {
            return Ok(Some("there is no session log on disk to continue".into()));
        }
        Ok(None)
    }

    /// What opening the chat would do. Read-only; the owner reads it before the chat starts.
    pub fn chat_preview(&self, source: &ChatSource, model: Option<&str>) -> AbResult<AdvisoryPreview> {
        let mut blockers = vec![];
        let mut warnings = vec![];
        if let Some(why) = self.chat_source_blocker(source)? {
            blockers.push(why);
        }
        let (project_id, source_model) = match source {
            ChatSource::Run(r) => {
                let run = self.get_run(r)?;
                (run.project_id, run.model)
            }
            ChatSource::Challenge(c) => {
                let a = self.get_advisory(c)?;
                (a.project_id, a.model)
            }
        };
        let project = self.get_project(&project_id)?;
        let model = model.map(str::to_string).or(source_model);
        let (binary, model_out, agent) = self.agent_for_advisory(model.as_deref(), &mut blockers, &mut warnings);
        let sessions = self.chat_source_sessions(source);
        let dir = self.chat_dir("o-0000000000");
        let mut ro: Vec<(String, String, String, bool)> = vec![];
        let mut workspace: Option<PathBuf> = None;
        let mut git_mounts: Option<GitMounts> = None;
        let workspace_text;
        match source {
            ChatSource::Run(r) => {
                let run = self.get_run(r)?;
                let wd = PathBuf::from(&run.workdir);
                if wd.is_dir() {
                    workspace = Some(wd.clone());
                    workspace_text = format!("the run's workspace {} (writable)", wd.display());
                    if let (Some(rid), true) = (&run.repository_id, run.worktree_path.is_some()) {
                        match self.get_repository(rid).ok().and_then(|repo| git::common_dir(Path::new(&repo.path)).ok()) {
                            Some(common) => {
                                let c = common.display().to_string();
                                let gm = GitMounts {
                                    common_dir: c.clone(),
                                    worktree_git_dir: format!("{c}/worktrees/{r}"),
                                    run_ref_dir: format!("{c}/refs/heads/ab/{r}"),
                                    run_log_dir: format!("{c}/logs/refs/heads/ab/{r}"),
                                };
                                if Path::new(&gm.worktree_git_dir).is_dir() && Path::new(&gm.run_ref_dir).is_dir() {
                                    git_mounts = Some(gm);
                                } else {
                                    warnings.push("the git metadata of this worktree is gone: git commands inside the chat will not work".into());
                                }
                            }
                            None => warnings.push("the repository of this run cannot be found any more: git commands inside the chat will not work".into()),
                        }
                    }
                    let others: Vec<String> = self.list_runs(Some(&run.project_id), true)?.into_iter().filter(|o| o.id != run.id && o.workdir == run.workdir).map(|o| o.id).collect();
                    if !others.is_empty() {
                        warnings.push(format!("another run works in the same folder right now ({}): changes from this chat and that run mix", others.join(", ")));
                    }
                } else {
                    workspace_text = format!("none: the workspace {} does not exist any more, so the chat has only its scratch directory", wd.display());
                    warnings.push(workspace_text.clone());
                }
                let granted = run.permissions.get("mounts").and_then(|m| m.as_array()).map(|a| a.iter().filter(|m| m.get("why").and_then(|w| w.as_str()).is_some_and(|w| w.starts_with("extra path granted"))).count()).unwrap_or(0);
                if granted > 0 {
                    warnings.push(format!("the old run had {granted} extra path(s) granted by you; they are not granted again"));
                }
            }
            ChatSource::Challenge(c) => {
                let a = self.get_advisory(c)?;
                let runs = self.challenge_runs(&crate::advisory::Subject { task_id: a.task_id.clone(), report_id: a.report_id.clone(), claim: a.claim.clone() })?;
                ro = self.challenge_mounts(&runs);
                workspace_text = "none: a Challenge chat sees the evidence read-only, like the Challenge did".into();
            }
        }
        let plan = match agent {
            Some(agent) => cage::advisory_plan(&cage::AdvisoryPlanInput {
                cfg: &self.cfg,
                dir: &dir,
                extension_host_path: &self.advisory_extension_host_path(),
                agent,
                role: "chat",
                bridge: false,
                ro: ro.clone(),
                sessions_host: Some(&sessions),
                workspace: workspace.as_deref(),
                git: git_mounts,
            })
            .unwrap_or_else(|e| {
                blockers.push(format!("cage plan: {e}"));
                cage::uncaged_plan(Path::new("/"), None)
            }),
            None => cage::uncaged_plan(Path::new("/"), None),
        };
        warnings.extend(plan.warnings.iter().cloned());
        if let Err(e) = cage::bwrap_smoke(&self.cfg) {
            blockers.push(format!("cage unavailable: {e}"));
        }
        let ro_list: Vec<String> = ro.iter().map(|r| r.1.clone()).collect();
        let access = format!(
            "continues the old session; nothing is sent to the agent when it opens, it waits for you. Read-write: {}; its own scratch directory. Read-only: {}; network {}; no database, no hardware, no board tools",
            match &workspace {
                Some(w) => w.display().to_string(),
                None => "no workspace".into(),
            },
            if ro_list.is_empty() { "nothing else".to_string() } else { ro_list.join(", ") },
            if self.cfg.cage.network { "on" } else { "off" },
        );
        Ok(AdvisoryPreview {
            kind: AdvisoryKind::Chat,
            project_id: project.id,
            project_name: project.name,
            binary,
            model: model_out,
            plan,
            access,
            resume: true,
            focus_task: None,
            workspace: workspace_text,
            warnings,
            blockers,
        })
    }

    /// Open the chat of an ended run or Challenge: attach to a live chat of it, or start a new one. Starting
    /// is the owner's action (it hands the login to a session and spends quota).
    pub fn open_chat(&self, actor: &Actor, source: &ChatSource, model: Option<&str>) -> AbResult<OpenOutcome> {
        self.reconcile_advisory()?;
        if let Some(live) = self.live_chat(source)? {
            if tmux::has_session(&self.cfg, &live.tmux_session) {
                return Ok(OpenOutcome { run: live, attached: true, message: None });
            }
        }
        require_user(actor, "opening a chat")?;
        let mut preview = self.chat_preview(source, model)?;
        if !preview.blockers.is_empty() {
            return Err(conflict!("cannot open the chat: {}", preview.blockers.join("; ")));
        }
        let (project_id, task_id, run_id, adv_id) = match source {
            ChatSource::Run(r) => {
                let run = self.get_run(r)?;
                (run.project_id, Some(run.task_id), Some(r.clone()), None)
            }
            ChatSource::Challenge(c) => {
                let a = self.get_advisory(c)?;
                (a.project_id, a.task_id, None, Some(c.clone()))
            }
        };
        let id = new_id(IdKind::Advisory);
        let tmux_name = tmux::advisory_session_name(&id)?;
        let dir = self.chat_dir(&id);
        // the preview was computed with a placeholder id for the chat's own directory
        preview.plan = serde_json::from_str(&serde_json::to_string(&preview.plan)?.replace("o-0000000000", &id))?;
        let ts = now();
        let opens = self.list_chats(source)?.len() as i64 + 1;
        let workspace = preview.plan.mounts.iter().find(|m| m.why.starts_with("workspace of the old run")).map(|m| m.host.clone());
        let inserted = with_tx(&self.conn, |c| {
            let n = c.execute(
                "INSERT INTO advisory_runs (id,project_id,kind,status,status_note,task_id,tmux_session,dir,model,permissions,created_by,created_at,boot_id,opens,source_run_id,source_advisory_id,workspace,workspace_mode)
                 VALUES (?,?,'chat','starting','preparing',?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    id, project_id, task_id, tmux_name, dir.display().to_string(), preview.model, serde_json::to_string(&preview.plan)?, actor.label(), ts, procinfo::boot_id(), opens,
                    run_id, adv_id, workspace.clone().unwrap_or_default(), if workspace.is_some() { "read-write" } else { "none" }
                ],
            );
            match n {
                Err(rusqlite::Error::SqliteFailure(f, _)) if f.code == rusqlite::ErrorCode::ConstraintViolation => Err(conflict!("a chat of {} is already open", source.id())),
                Err(e) => Err(e.into()),
                Ok(_) => log_event(
                    c, &actor.label(), Some(&project_id), task_id.as_deref(), run_id.as_deref(), "chat.opened",
                    &format!("chat reopened ({}); {}", if opens > 1 { format!("number {opens}") } else { "first time".into() }, preview.workspace),
                    json!({"advisory_id": id, "source": source.id(), "workspace": workspace, "model": preview.model, "binary": preview.binary}),
                ),
            }
        });
        if let Err(e) = inserted {
            if let Some(live) = self.live_chat(source)? {
                return Ok(OpenOutcome { run: live, attached: true, message: None });
            }
            return Err(e);
        }
        let adv = self.get_advisory(&id)?;
        self.launch_advisory(actor, &adv, &preview)?;
        Ok(OpenOutcome { run: self.get_advisory(&id)?, attached: false, message: None })
    }

    /// Files of a chat's own directory: the brief (the old run's, plus one note) and, for a Challenge, a copy
    /// of its evidence pack. Called while the session is prepared.
    pub(crate) fn prepare_chat_dir(&self, adv: &AdvisoryRun) -> AbResult<()> {
        let dir = PathBuf::from(&adv.dir);
        let (source_input, what) = match (&adv.source_run_id, &adv.source_advisory_id) {
            (Some(r), _) => (self.cfg.run_dir(r).join("input"), format!("the work on run {r}")),
            (None, Some(c)) => (self.challenge_dir(c).join("input"), format!("Challenge {c}")),
            _ => return Err(invalid!("chat {} has no source", adv.id)),
        };
        let brief = std::fs::read_to_string(source_input.join("brief.md")).unwrap_or_default();
        let note = format!(
            "\n\n# This session was reopened\n\nThe owner opened this conversation again after {what} had ended. Your earlier conversation continues. The tools of that session (reports, board operations) are not available now and nothing you write is sent to the board; the owner reads this terminal. Do not start working on your own: wait for the owner's first message.\n"
        );
        crate::util::write_atomic(&dir.join("input/brief.md"), format!("{brief}{note}").as_bytes())?;
        let pack = source_input.join("pack");
        if pack.is_dir() {
            let _ = std::fs::remove_dir_all(dir.join("input/pack"));
            copy_tree(&pack, &dir.join("input/pack"), 0)?;
        }
        Ok(())
    }

    /// Opening the chat of a run that has no omp (Pi era) or no session: said as a plain error.
    pub fn require_chat_available(&self, source: &ChatSource) -> AbResult<()> {
        match self.chat_availability(source)? {
            ChatAvailability::Disabled(why) => Err(conflict!("{why}")),
            _ => Ok(()),
        }
    }

    /// The chat session that is the id `id`, checked to be a chat.
    pub fn get_chat(&self, id: &str) -> AbResult<AdvisoryRun> {
        let a = self.get_advisory(id)?;
        if a.kind != AdvisoryKind::Chat {
            return Err(AbError::NotFound(format!("chat {id}")));
        }
        Ok(a)
    }

    /// Transcript source directory of a run or advisory session (its omp session log).
    pub fn sessions_dir_of_advisory(&self, a: &AdvisoryRun) -> PathBuf {
        match a.kind {
            AdvisoryKind::Chat => match (&a.source_run_id, &a.source_advisory_id) {
                (Some(r), _) => self.cfg.run_dir(r).join("sessions"),
                (None, Some(c)) => self.challenge_dir(c).join("sessions"),
                _ => PathBuf::from(&a.dir).join("sessions"),
            },
            _ => PathBuf::from(&a.dir).join("sessions"),
        }
    }
}

impl Board {
    /// The transcript of the omp session log of a worker run (read-only; works for ended and live runs).
    pub fn run_transcript(&self, run_id: &str, full: bool) -> AbResult<crate::transcript::Transcript> {
        let run = self.get_run(run_id)?;
        Ok(crate::transcript::read_transcript(&self.cfg.run_dir(&run.id).join("sessions"), full))
    }

    /// The transcript of an advisory session (orchestrator: the project's one omp session; Challenge; chat:
    /// the old session it continues).
    pub fn advisory_transcript(&self, id: &str, full: bool) -> AbResult<crate::transcript::Transcript> {
        let a = self.get_advisory(id)?;
        Ok(crate::transcript::read_transcript(&self.sessions_dir_of_advisory(&a), full))
    }
}
