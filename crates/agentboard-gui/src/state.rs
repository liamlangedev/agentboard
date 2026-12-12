//! Snapshots of board data for drawing, and background jobs for slow git work.

use agentboard_core::model::*;
use agentboard_core::overview::{self, TaskCard};
use agentboard_core::review::{self, Overlap, ReviewInfo};
use agentboard_core::{AbResult, Board, Config};
use std::sync::mpsc::{channel, Receiver, Sender};

pub struct ProjectSummary {
    pub project: Project,
    pub n_tasks: usize,
    pub n_active_runs: usize,
    pub n_unknown_runs: usize,
    pub n_open_decisions: usize,
    pub n_review: usize,
    pub n_blocked: usize,
    pub n_pending_requests: usize,
}

pub struct ProjectData {
    pub project: Project,
    pub repos: Vec<Repository>,
    pub folders: Vec<WorkFolder>,
    pub decisions: Vec<Decision>,
    pub cards: Vec<TaskCard>,
    pub runs: Vec<Run>,
    pub requests: Vec<StartRequest>,
    pub events: Vec<Event>,
    /// What waits for the owner in this project (derived from the database on every load).
    pub needs_you: Vec<agentboard_core::needsyou::NeedsItem>,
    /// The change feed: events after the moment the owner last looked at this project (empty when never).
    pub changes: Vec<agentboard_core::visibility::Change>,
    /// Token totals (and the estimate, when prices are configured) of this project's runs, from their session logs.
    pub usage: agentboard_core::usage::ProjectUsage,
}

pub struct TaskData {
    pub task: Task,
    pub runs: Vec<Run>,
    pub reports: Vec<Report>,
    pub issues: Vec<String>,
    pub report_state: overview::ReportState,
    pub decisions: Vec<Decision>,
    pub events: Vec<Event>,
    pub integration: Option<String>,
    /// Messages sent to the runs of this task (all runs, oldest first) and notes such as Challenge answers.
    pub messages: Vec<RunMessage>,
    pub notes: Vec<TaskNote>,
}

pub fn load_summaries(b: &Board) -> AbResult<Vec<ProjectSummary>> {
    let mut v = vec![];
    for p in b.list_projects()? {
        let tasks = b.list_tasks(&p.id, None)?;
        let runs = b.list_runs(Some(&p.id), true)?;
        v.push(ProjectSummary {
            n_tasks: tasks.len(),
            n_review: tasks.iter().filter(|t| t.status == TaskStatus::Review).count(),
            n_blocked: tasks.iter().filter(|t| t.status == TaskStatus::Blocked).count(),
            n_active_runs: runs.len(),
            n_unknown_runs: runs.iter().filter(|r| r.status == RunStatus::Unknown).count(),
            n_open_decisions: b.list_decisions(&p.id, Some(DecisionStatus::Open))?.len(),
            n_pending_requests: b.list_start_requests(Some(&p.id), true)?.len(),
            project: p,
        });
    }
    Ok(v)
}

pub fn load_project(b: &Board, id: &str, feed_after: Option<i64>) -> AbResult<ProjectData> {
    let runs = b.list_runs(Some(id), false)?;
    let usage = agentboard_core::usage::project_usage(&b.cfg, &runs.iter().map(|r| r.id.clone()).collect::<Vec<_>>());
    Ok(ProjectData {
        usage,
        project: b.get_project(id)?,
        repos: b.list_repositories(id)?,
        folders: b.list_work_folders(id)?,
        decisions: b.list_decisions(id, None)?,
        cards: overview::task_cards(b, id)?,
        runs,
        requests: b.list_start_requests(Some(id), true)?,
        events: b.list_events(Some(id), None, None, 14, 0)?,
        needs_you: agentboard_core::needsyou::needs_you(b, Some(id))?,
        changes: match feed_after { Some(e) => b.changes_after(Some(id), e)?, None => vec![] },
    })
}

pub fn load_task(b: &Board, id: &str) -> AbResult<TaskData> {
    let task = b.get_task(id)?;
    let runs = b.list_runs_for_task(id)?;
    for r in &runs {
        let _ = b.ingest_run_output(r);
    }
    let runs = b.list_runs_for_task(id)?;
    let issues = if task.status == TaskStatus::Done { vec![] } else { b.evidence_issues(&task)? };
    let mut messages = vec![];
    for r in &runs {
        messages.extend(b.list_run_messages(&r.id)?);
    }
    Ok(TaskData {
        messages,
        notes: b.list_task_notes(id)?,
        report_state: overview::report_state(b, &task, &runs)?,
        reports: b.list_reports(id)?,
        decisions: b.list_decisions(&task.project_id, None)?.into_iter().filter(|d| d.task_id.as_deref() == Some(id)).collect(),
        events: b.list_events(None, Some(id), None, 60, 0)?,
        integration: review::integration_note(b, &task),
        issues,
        runs,
        task,
    })
}

pub enum JobResult {
    Overlaps(String, AbResult<Vec<Overlap>>),
    Review(String, AbResult<ReviewInfo>),
    Diff(String, AbResult<(String, bool)>),
}

/// Runs slow git work off the UI thread. Each job opens its own database connection.
pub struct Jobs {
    pub tx: Sender<JobResult>,
    pub rx: Receiver<JobResult>,
    pub overlaps_running: bool,
    pub review_running: bool,
}

impl Jobs {
    pub fn new() -> Jobs {
        let (tx, rx) = channel();
        Jobs { tx, rx, overlaps_running: false, review_running: false }
    }

    pub fn spawn_overlaps(&mut self, cfg: &Config, project: String, ctx: eframe::egui::Context) {
        if self.overlaps_running {
            return;
        }
        self.overlaps_running = true;
        let (tx, cfg) = (self.tx.clone(), cfg.clone());
        std::thread::spawn(move || {
            let r = Board::open(cfg).and_then(|b| review::overlaps(&b, &project));
            let _ = tx.send(JobResult::Overlaps(project, r));
            ctx.request_repaint();
        });
    }

    pub fn spawn_review(&mut self, cfg: &Config, task: String, selected_final: Option<String>, ctx: eframe::egui::Context) {
        if self.review_running {
            return;
        }
        self.review_running = true;
        let (tx, cfg) = (self.tx.clone(), cfg.clone());
        std::thread::spawn(move || {
            let r = Board::open(cfg).and_then(|b| review::review_info_for(&b, &task, selected_final.as_deref()));
            let _ = tx.send(JobResult::Review(task, r));
            ctx.request_repaint();
        });
    }

    pub fn spawn_diff(&mut self, cfg: &Config, run: String, ctx: eframe::egui::Context) {
        let (tx, cfg) = (self.tx.clone(), cfg.clone());
        std::thread::spawn(move || {
            let r = Board::open(cfg).and_then(|b| review::run_diff(&b, &run, 400_000));
            let _ = tx.send(JobResult::Diff(run, r));
            ctx.request_repaint();
        });
    }
}

/// Background watcher: the UI thread sleeps completely while nothing changes.
/// Once per second it checks SQLite's `data_version` (microseconds) and, when
/// runs are active, reconciles them every 5 s. It wakes the UI only when
/// something changed, plus a slow tick so relative times ("5m ago") stay fresh.
pub fn spawn_watcher(cfg: Config, ctx: eframe::egui::Context) {
    std::thread::Builder::new()
        .name("ab-watcher".into())
        .spawn(move || {
            let Ok(board) = Board::open(cfg) else { return };
            let mut last_dv = board.data_version();
            let mut last_reconcile = std::time::Instant::now();
            let mut last_tick = std::time::Instant::now();
            loop {
                std::thread::sleep(std::time::Duration::from_millis(1000));
                let mut wake = false;
                let dv = board.data_version();
                if dv != last_dv {
                    last_dv = dv;
                    wake = true;
                }
                if last_reconcile.elapsed() >= std::time::Duration::from_secs(5) {
                    last_reconcile = std::time::Instant::now();
                    if board.list_runs(None, true).map(|r| !r.is_empty()).unwrap_or(false) || board.list_advisory(None, None).map(|a| a.iter().any(|x| x.status.is_active())).unwrap_or(false) {
                        if let Ok(ch) = board.reconcile() {
                            if !ch.is_empty() {
                                wake = true;
                            }
                        }
                    }
                }
                if last_tick.elapsed() >= std::time::Duration::from_secs(30) {
                    last_tick = std::time::Instant::now();
                    wake = true;
                }
                if wake {
                    ctx.request_repaint();
                }
            }
        })
        .ok();
}
