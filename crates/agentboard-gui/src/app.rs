use crate::state::*;
use crate::theme;
use agentboard_core::board::{MoveOpts, NewTask, ProjectUpdate, TaskUpdate};
use agentboard_core::model::*;
use agentboard_core::review::{Overlap, ReviewInfo};
use agentboard_core::advisory::AdvisoryPreview;
use agentboard_core::chat::ChatSource;
use agentboard_core::transcript::Transcript;
use agentboard_core::runs::{StartOpts, StartPreview};
use agentboard_core::terminal::OpenOutcome;
use agentboard_core::{AbError, AbResult, Board, Config};
use eframe::egui;
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Projects,
    Board,
    Task,
    Agents,
    Settings,
}

pub struct Toast {
    pub text: String,
    pub error: bool,
    pub since: Instant,
}

#[derive(Default, Clone)]
pub struct TaskForm {
    pub title: String,
    pub task_type: usize,
    pub description: String,
    pub goal: String,
    pub inputs: String,
    pub constraints: String,
    pub acceptance: String,
    pub evidence: String,
    pub contract: String,
    pub repo: Option<String>,
    pub workdir: String,
    pub ready: bool,
}

/// Whose session log a transcript view shows.
#[derive(Clone, PartialEq, Eq)]
pub enum TranscriptTarget {
    Run(String),
    Advisory(String),
}

#[derive(Clone)]
pub enum Dialog {
    NewProject { name: String, desc: String, goal: String },
    RegisterRepo { project: String, path: String, label: String, base: String },
    RegisterFolder { project: String, path: String },
    NewTask { project: String, f: TaskForm },
    EditTask { task_id: String, version: i64, f: TaskForm },
    StartRun {
        task_id: String,
        preview: Result<StartPreview, String>,
        opts: StartOpts,
        base: String,
        model: String,
        uncaged: bool,
        open_terminal: bool,
        request: Option<String>,
        show_mounts: bool,
    },
    /// Resuming an ended run: a new run that continues its conversation and workspace. What the owner reads is
    /// the preview; the click only works while the board still produces exactly it.
    ResumeRun {
        run_id: String,
        preview: Result<StartPreview, String>,
        model: String,
        uncaged: bool,
        open_terminal: bool,
        show_mounts: bool,
    },
    /// `shown` is what the owner reads (the preview's lines: selected final, candidate, issues); the click only
    /// works while the board still produces exactly these lines (the review stamp is checked too).
    Approve { task_id: String, note: String, ack: bool, issues: Vec<String>, integration: Option<String>, final_id: Option<String>, shown: Vec<String>, stamp: agentboard_core::binding::ReviewStamp },
    Block { task_id: String, reason: String },
    /// Dropping a card: it leaves the board, keeps its status and can be restored from the "dropped" filter.
    DropTask { task_id: String, title: String, reason: String },
    Override { task_id: String, to: TaskStatus, reason: String },
    NewDecision { project: String, task: Option<String>, title: String, body: String },
    Decide { id: String, title: String, outcome: String },
    AddDep { task_id: String, choices: Vec<(String, String)>, chosen: usize },
    MarkRun { run_id: String, status: RunStatus, reason: String, force: bool },
    SubmitReport { task_id: String, rtype: usize, summary: String, tests: String, open_items: String },
    StopRun { run_id: String },
    CloseSession { run_id: String },
    RejectRequest { request_id: String },
    /// Starting (or continuing) the orchestrator of a project: what it is and what it may touch.
    /// `focus`: the task the owner wants to discuss (named in the opening message).
    Orchestrator { project: String, focus: Option<String>, preview: Result<AdvisoryPreview, String>, model: String },
    NewOrchestratedProject { name: String },
    /// Several start requests, one combined preview, one click. `shown` is what the owner reads.
    StartBatch { requests: Vec<String>, shown: Vec<String>, open_terminals: bool },
    /// A claim to challenge: of a report (when `report_id` is set) or of the task as a whole.
    NewChallenge { task_id: String, report_id: Option<String>, claim: String },
    ChallengePreview { id: String, preview: Result<AdvisoryPreview, String> },
    EditProject { id: String, version: i64, name: String, desc: String, goal: String, arch: String },
    Diff { run_id: String },
    /// Opening the conversation of an ended run (or Challenge) again: what the chat gets, before it starts.
    OpenChat { source: ChatSource, preview: Result<AdvisoryPreview, String>, model: String },
    /// Read-only view of an omp session log (no model, no cage). `full`: long tool output unclipped.
    Transcript { target: TranscriptTarget, title: String, full: bool, data: Transcript },
    Help,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum BoardFilter {
    #[default]
    All,
    Needs,
    Decisions,
    Live,
    Missing,
    Blocked,
    Changes,
    Dropped,
}

pub struct App {
    pub board: Board,
    pub cfg: Config,
    pub ctx: egui::Context,
    pub view: View,
    pub project_id: Option<String>,
    pub task_id: Option<String>,
    pub summaries: Vec<ProjectSummary>,
    pub pd: Option<ProjectData>,
    pub td: Option<TaskData>,
    pub overlaps: Vec<Overlap>,
    pub review: Option<ReviewInfo>,
    /// The final report the owner picked for the review of the open task (`None` = the default).
    pub review_final: Option<String>,
    /// Decoded PNG artifacts shown in the review (key `run/path`); a failure is kept as its reason.
    pub images: HashMap<String, Result<egui::TextureHandle, String>>,
    pub diffs: HashMap<String, Result<(String, bool), String>>,
    pub doctor: Option<Vec<agentboard_core::doctor::Check>>,
    pub toast: Option<Toast>,
    pub dialog: Option<Dialog>,
    pub jobs: Jobs,
    pub last_dv: i64,
    pub last_reconcile: Instant,
    pub last_overlap_job: Instant,
    pub sel_task: Option<String>,
    pub preview_task: Option<String>,
    pub reveal_selection: bool,
    pub navigation: crate::navigation::BoardNavigation,
    pub list_mode: bool,
    pub list_sort: crate::list::ListSort,
    pub palette: Option<crate::palette::CommandPalette>,
    pub show_done: bool,
    pub show_archived: bool,
    pub archived_ids: std::collections::HashSet<String>,
    pub load_error: Option<String>,
    pub acts: Vec<Action>,
    /// Lane shown in narrow (single-column) board mode.
    pub board_lane: TaskStatus,
    pub board_filter: BoardFilter,
    pub agent_metrics: AgentMetrics,
    /// Project sub-view: 0 = board/list, 1 = overview, knowledge::TAB, research::TAB, compass::TAB or blocks::TAB.
    pub proj_tab: u8,
    pub(crate) compass: crate::compass::CompassUi,
    pub(crate) blocks: crate::blocks::BlocksUi,
    pub(crate) knowledge: crate::knowledge::Workspace,
    pub(crate) research: crate::research::Dashboard,
    /// Page per lane in the current board filter.
    pub lane_page: std::collections::HashMap<&'static str, usize>,
    /// Start requests ticked in the Agents view for one combined preview.
    pub batch_sel: std::collections::BTreeSet<String>,
    /// The change feed of the open project shows events after this one (`None`: the owner never looked before).
    pub feed_after: Option<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Width {
    Narrow,
    Medium,
    Wide,
}

pub fn width_class(ctx: &egui::Context) -> Width {
    let w = ctx.screen_rect().width();
    if w < 700.0 { Width::Narrow } else if w < 1250.0 { Width::Medium } else { Width::Wide }
}

pub enum Action {
    Refresh,
    /// "Mark all seen": what agents created or changed in this project no longer shows as new.
    MarkAllSeen(String),
    OpenProject(String),
    OpenTask(String),
    Go(View),
    MoveTask { id: String, to: TaskStatus },
    RestoreTask(String),
    ReorderTask { id: String, mv: QueueMove },
    OpenTerminal(String),
    /// Open the orchestrator of a project: attach to the live session or show what starting it means.
    /// Project and, optionally, the task to discuss.
    OpenOrchestrator(String, Option<String>),
    OpenAdvisoryTerminal(String),
    /// Review the ticked start requests together.
    PrepareBatch,
    PrepareChallengeStart(String),
    RejectChallenge(String),
    StopRun(String),
    CloseSession(String),
    /// Continue the conversation of an ended run or Challenge (or attach to its live chat).
    OpenChat(ChatSource),
    ShowTranscript(TranscriptTarget),
    /// Remove the left-over tmux window of an ended advisory session.
    CloseAdvisory(String),
    PrepareStart { task_id: String, request: Option<String> },
    /// Preview of "Resume" for an ended run.
    PrepareResume(String),
    /// Open the default start preview.
    QuickStart(String),
    RejectRequest(String),
    PrepareApprove(String),
    RequestReview(String),
    RemoveDep { task: String, dep: String },
    ExportProject(String),
    BackupDb,
    RunDoctor,
    CopyAttach(String),
    ShowDiff(String),
    ReloadReview(String),
    /// Pick the final report the review is bound to (`None` = back to the default).
    SelectFinal(Option<String>),
    /// Keep a proposal as an idea / dismiss it: plain owner actions, one click.
    ProposalDecision { report_id: String, index: usize, keep: bool },
    Compass(crate::compass::CompassAct),
    Block(crate::blocks::BlockAct),
}

fn kind_of(e: &AbError) -> &'static str {
    e.kind()
}
fn report_body(rtype: usize, summary: &str, tests: &str, open_items: &str) -> AbResult<ReportBody> {
    let mut entries = vec![];
    for line in tests.lines().filter(|l| !l.trim().is_empty()) {
        let (description, result) = line.rsplit_once("::").ok_or_else(|| {
            AbError::Invalid(format!("test line '{line}': use 'description::passed|failed|not_run|unknown'"))
        })?;
        entries.push(TestEntry {
            command_or_description: description.trim().to_string(),
            result: TestResult::parse(result.trim())?,
            evidence_reference: None,
        });
    }
    Ok(ReportBody {
        report_type: ReportType::ALL[rtype],
        summary: summary.to_string(),
        changes: vec![],
        open_items: open_items.lines().filter(|l| !l.trim().is_empty()).map(str::to_string).collect(),
        decisions_needed: vec![],
        tests: entries,
        risks: vec![],
        architecture_impact: "unknown".into(),
        timestamp: None,
        schema_version: 1,
        proposals: vec![],
    })
}

/// Options of a resume as the dialog shows them (the old run's extra paths are never carried over).
pub fn resume_opts(model: &str, uncaged: bool) -> StartOpts {
    StartOpts { uncaged, model: if model.trim().is_empty() { None } else { Some(model.trim().to_string()) }, ..Default::default() }
}

pub fn start_opts(opts: &StartOpts, base: &str, model: &str, uncaged: bool, open_terminal: bool) -> StartOpts {
    let mut opts = opts.clone();
    opts.base_ref = if base.trim().is_empty() { None } else { Some(base.trim().to_string()) };
    opts.uncaged = uncaged;
    opts.model = if model.trim().is_empty() { None } else { Some(model.trim().to_string()) };
    opts.open_terminal = open_terminal;
    opts
}


impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, board: Board) -> App {
        App::with_ctx(cc.egui_ctx.clone(), board)
    }

    /// Build the app on any egui context (the window's, or a headless one in tests).
    pub fn with_ctx(ctx: egui::Context, board: Board) -> App {
        let cfg = board.cfg.clone();
        theme::apply(&ctx);
        let mut app = App {
            board,
            cfg,
            ctx,
            view: View::Projects,
            project_id: None,
            task_id: None,
            summaries: vec![],
            pd: None,
            td: None,
            overlaps: vec![],
            review: None,
            review_final: None,
            images: HashMap::new(),
            diffs: HashMap::new(),
            doctor: None,
            toast: None,
            dialog: None,
            jobs: Jobs::new(),
            last_dv: -1,
            last_reconcile: Instant::now() - Duration::from_secs(60),
            last_overlap_job: Instant::now() - Duration::from_secs(60),
            sel_task: None,
            preview_task: None,
            reveal_selection: false,
            navigation: Default::default(),
            list_mode: false,
            list_sort: Default::default(),
            palette: None,
            show_done: true,
            show_archived: false,
            archived_ids: Default::default(),
            load_error: None,
            acts: vec![],
            board_lane: TaskStatus::InProgress,
            board_filter: BoardFilter::All,
            agent_metrics: AgentMetrics::default(),
            proj_tab: 0,
            compass: Default::default(),
            blocks: Default::default(),
            knowledge: Default::default(),
            research: Default::default(),
            lane_page: Default::default(),
            batch_sel: Default::default(),
            feed_after: None,
        };
        // After a GUI restart: compare stored runs with reality before showing anything.
        app.reconcile_now();
        app.refresh();
        crate::state::spawn_watcher(app.cfg.clone(), app.ctx.clone());
        app
    }

    pub fn ok(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast { text: text.into(), error: false, since: Instant::now() });
    }

    pub fn fail(&mut self, e: &AbError) {
        self.toast = Some(Toast { text: format!("{e}\nNext step: {}", theme::hint_for(kind_of(e))), error: true, since: Instant::now() });
    }

    pub fn result<T>(&mut self, r: AbResult<T>) -> Option<T> {
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                self.fail(&e);
                None
            }
        }
    }

    fn reconcile_now(&mut self) {
        let t0 = Instant::now();
        let r = self.board.reconcile();
        if std::env::var_os("AGENTBOARD_GUI_STATS").is_some() {
            eprintln!("reconcile took {:?}", t0.elapsed());
        }
        match r {
            Ok(ch) => {
                if !ch.is_empty() {
                    self.ok(format!("Reconciled runs: {}", ch.join("; ")));
                }
            }
            Err(e) => self.fail(&e),
        }
        self.last_reconcile = Instant::now();
    }

    pub fn refresh(&mut self) {
        self.last_dv = self.board.data_version();
        self.knowledge.invalidate();
        self.research.invalidate();
        match load_summaries(&self.board) {
            Ok(s) => {
                self.summaries = s;
                self.load_error = match self.board.archived_projects() {
                    Ok(projects) => {
                        self.archived_ids = projects.into_iter().map(|p| p.id).collect();
                        None
                    }
                    Err(e) => Some(e.to_string()),
                };
            }
            Err(e) => self.load_error = Some(e.to_string()),
        }
        if let Some(pid) = self.project_id.clone() {
            match load_project(&self.board, &pid, self.feed_after) {
                Ok(pd) => self.pd = Some(pd),
                Err(e) => {
                    self.pd = None;
                    self.load_error = Some(e.to_string());
                }
            }
        }
        if let Some(tid) = self.task_id.clone() {
            match load_task(&self.board, &tid) {
                Ok(td) => self.td = Some(td),
                Err(e) => {
                    self.td = None;
                    self.load_error = Some(e.to_string());
                }
            }
        }
    }

    /// Called once per frame: cheap change detection, periodic reconcile, job results.
    pub fn tick(&mut self, ctx: &egui::Context) {
        if self.view != View::Board || self.proj_tab != crate::research::TAB {
            self.research.leave();
        }
        while let Ok(r) = self.jobs.rx.try_recv() {
            match r {
                JobResult::Overlaps(p, res) => {
                    self.jobs.overlaps_running = false;
                    if Some(&p) == self.project_id.as_ref() {
                        match res {
                            Ok(o) => self.overlaps = o,
                            Err(e) => self.load_error = Some(format!("overlap check: {e}")),
                        }
                    }
                }
                JobResult::Review(t, res) => {
                    self.jobs.review_running = false;
                    if Some(&t) == self.task_id.as_ref() {
                        match res {
                            Ok(r) => self.review = Some(r),
                            Err(e) => self.load_error = Some(format!("review info: {e}")),
                        }
                    }
                }
                JobResult::Diff(run, res) => {
                    self.diffs.insert(run, res.map_err(|e| e.to_string()));
                }
                JobResult::Metrics(rows) => self.agent_metrics.update(rows),
            }
        }
        let dv = self.board.data_version();
        if dv != self.last_dv {
            self.refresh();
        }
        if self.view == View::Board && self.project_id.is_some() && self.last_overlap_job.elapsed() > Duration::from_secs(20) {
            self.last_overlap_job = Instant::now();
            if let Some(p) = self.project_id.clone() {
                self.jobs.spawn_overlaps(&self.cfg, p, ctx.clone());
            }
        }
        if let Some(t) = &self.toast {
            if !t.error && t.since.elapsed() > Duration::from_secs(6) {
                self.toast = None;
            }
        }
        // No periodic repaint requests here: spawn_watcher() wakes the UI when needed.
        let _ = ctx;
    }

    pub fn open_project(&mut self, id: &str) {
        // the feed shows what happened since the owner last looked; opening the board is looking
        if self.project_id.as_deref() != Some(id) || self.view != View::Board {
            self.feed_after = self.board.last_looked(id).ok().flatten().map(|(_, e)| e);
            let _ = self.board.mark_looked(id);
        }
        self.project_id = Some(id.to_string());
        self.task_id = None;
        self.td = None;
        self.reset_navigation(id);
        self.overlaps.clear();
        self.view = View::Board;
        self.last_overlap_job = Instant::now() - Duration::from_secs(60);
        self.refresh();
    }

    pub fn open_task(&mut self, id: &str) {
        if let Ok(t) = self.board.get_task(id) {
            if self.project_id.as_deref() != Some(&t.project_id) {
                self.reset_navigation(&t.project_id);
                self.overlaps.clear();
                self.feed_after = self.board.last_looked(&t.project_id).ok().flatten().map(|(_, e)| e);
                self.project_id = Some(t.project_id.clone());
            }
        }
        if self.task_id.as_deref() != Some(id) {
            self.review_final = None;
        }
        self.task_id = Some(id.to_string());
        self.review = None;
        self.view = View::Task;
        self.refresh();
        // the chip "new" was in the data just loaded; opening the task clears it for the next load
        let _ = self.board.mark_task_seen(id);
        if let Some(td) = &self.td {
            for d in td.decisions.iter().filter(|d| d.unseen_from().is_some()) {
                let _ = self.board.mark_decision_seen(&d.id);
            }
        }
        self.jobs.spawn_review(&self.cfg, id.to_string(), self.review_final.clone(), self.ctx.clone());
    }

    pub fn actor(&self) -> Actor {
        Actor::user("gui")
    }

    /// What the approval dialog shows: the issues of the selected final plus candidate checks, the integration
    /// note, the lines about what the review is bound to, and the stamp the approval is checked against.
    pub fn approval_view(&self, task_id: &str, final_id: Option<&str>) -> AbResult<(Vec<String>, Option<String>, Vec<String>, agentboard_core::binding::ReviewStamp)> {
        let task = self.board.get_task(task_id)?;
        let bd = self.board.review_binding(&task, final_id)?;
        let mut lines = vec![format!("Final report: {} (run {})", bd.final_id.clone().unwrap_or_else(|| "none".into()), bd.run_id.clone().unwrap_or_else(|| "none".into()))];
        match &bd.unbound_reason {
            Some(why) => lines.push(format!("UNBOUND: not tied to a state of the work: {why}")),
            None => lines.push(format!("Work state (candidate): {}", bd.candidate_digest().unwrap_or("").chars().take(16).collect::<String>())),
        }
        let stamp = bd.stamp();
        Ok((bd.issues, agentboard_core::review::integration_note(&self.board, &task), lines, stamp))
    }

    /// The items of a combined start of the given start requests.
    pub fn batch_items(&self, requests: &[String]) -> AbResult<Vec<agentboard_core::runs::BatchItem>> {
        let mut items = vec![];
        for id in requests {
            let req = self.board.get_start_request(id)?;
            let opts: StartOpts = serde_json::from_value(req.options).map_err(|e| AbError::Invalid(format!("invalid start request options: {e}")))?;
            items.push(agentboard_core::runs::BatchItem { task_id: req.task_id, request_id: Some(id.clone()), opts });
        }
        Ok(items)
    }

    /// The combined preview (what the owner reads) of a combined start.
    pub fn batch_preview(&self, requests: &[String]) -> AbResult<agentboard_core::batchpreview::BatchPreview> {
        self.board.batch_preview(&self.batch_items(requests)?)
    }

    /// The start and completion dialogs show data the owner reads; the click only works while the board
    /// still matches what is on screen. Otherwise the dialog refreshes and the owner looks again.
    pub fn check_shown_state(&mut self, d: &Dialog) -> AbResult<()> {
        let changed = |what: &str| AbError::Conflict(format!("{what} changed since it was shown; check it again and press the button again"));
        match d {
            Dialog::StartRun { task_id, preview, opts, base, model, uncaged, open_terminal, .. } => {
                let opts = start_opts(opts, base, model, *uncaged, *open_terminal);
                let shown = preview.as_ref().map_err(|e| AbError::Invalid(e.clone()))?;
                let now = self.board.start_preview(task_id, &opts)?;
                if serde_json::to_value(shown)? != serde_json::to_value(&now)? {
                    return Err(changed("The start preview"));
                }
            }
            Dialog::ResumeRun { run_id, preview, model, uncaged, .. } => {
                let shown = preview.as_ref().map_err(|e| AbError::Invalid(e.clone()))?;
                let now = self.board.resume_preview(run_id, &resume_opts(model, *uncaged))?;
                if serde_json::to_value(shown)? != serde_json::to_value(&now)? {
                    return Err(changed("The resume preview"));
                }
            }
            Dialog::Approve { task_id, stamp, final_id, .. } => {
                let (_, _, _, now) = self.approval_view(task_id, final_id.as_deref())?;
                if now != *stamp {
                    return Err(AbError::Conflict("Review is stale, look again: the selected final report, the state of the work or the evidence issues changed".into()));
                }
            }
            Dialog::Orchestrator { project, focus, preview, model } => {
                let model_opt = if model.trim().is_empty() { None } else { Some(model.trim().to_string()) };
                let shown = preview.as_ref().map_err(|e| AbError::Invalid(e.clone()))?;
                let mut now = self.board.advisory_preview(AdvisoryKind::Orchestrator, project, None, None, model_opt.as_deref())?;
                now.focus_task = focus.clone();
                if serde_json::to_value(shown)? != serde_json::to_value(&now)? {
                    return Err(changed("What the orchestrator would get"));
                }
            }
            Dialog::ChallengePreview { id, preview } => {
                let a = self.board.get_advisory(id)?;
                let shown = preview.as_ref().map_err(|e| AbError::Invalid(e.clone()))?;
                let subject = agentboard_core::advisory::Subject { task_id: a.task_id.clone(), report_id: a.report_id.clone(), claim: a.claim.clone() };
                let now = self.board.advisory_preview(AdvisoryKind::Challenge, &a.project_id, Some(&subject), Some(id), None)?;
                if serde_json::to_value(shown)? != serde_json::to_value(&now)? {
                    return Err(changed("What the Challenge would get"));
                }
            }
            Dialog::StartBatch { requests, shown, .. } => {
                let p = self.batch_preview(requests)?;
                if &p.lines != shown {
                    return Err(changed("The combined preview"));
                }
                if p.any_uncaged {
                    return Err(AbError::Invalid("one of the runs is UNCAGED; start that one on its own".into()));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Stop, close and reject are single clicks: they run now.
    pub fn stage_action(&mut self, action: Dialog) {
        self.commit_dialog(action);
    }


    pub fn apply(&mut self, a: Action) {
        match a {
            Action::Refresh => {
                self.reconcile_now();
                self.refresh();
                if let Some(t) = self.task_id.clone() {
                    if self.view == View::Task {
                        self.jobs.spawn_review(&self.cfg, t, self.review_final.clone(), self.ctx.clone());
                    }
                }
                if let Some(p) = self.project_id.clone() {
                    self.last_overlap_job = Instant::now();
                    self.jobs.spawn_overlaps(&self.cfg, p, self.ctx.clone());
                }
            }
            Action::MarkAllSeen(project) => {
                let r = self.board.mark_all_seen(Some(&project));
                if let Some(n) = self.result(r) {
                    self.ok(format!("Marked {n} item(s) as seen."));
                    self.refresh();
                }
            }
            Action::OpenProject(id) => self.open_project(&id),
            Action::Compass(act) => self.apply_compass(act),
            Action::Block(act) => self.apply_block(act),
            Action::OpenTask(id) => self.open_task(&id),
            Action::Go(v) => {
                if v == View::Settings && self.doctor.is_none() {
                    self.doctor = Some(agentboard_core::doctor::run_checks(&self.cfg));
                }
                self.view = v;
                self.refresh();
            }
            Action::MoveTask { id, to } => {
                let r = self.board.move_task(&self.actor(), &id, to, &MoveOpts::default());
                if let Some(o) = self.result(r) {
                    let w = if o.warnings.is_empty() { String::new() } else { format!("\nGaps: {}", o.warnings.join("; ")) };
                    self.ok(format!("Moved to {}{w}", o.task.status.label()));
                    self.refresh();
                }
            }
            Action::RestoreTask(id) => {
                let r = self.board.restore_task(&self.actor(), &id, "");
                if let Some(t) = self.result(r) {
                    self.ok(format!("Restored as {}", t.status.label()));
                    self.refresh();
                }
            }
            Action::ReorderTask { id, mv } => {
                let r = self.board.reorder_task(&self.actor(), &id, mv);
                if self.result(r).is_some() {
                    self.refresh();
                }
            }
            Action::OpenTerminal(run) => {
                // a finished run has no tmux session any more: say what to use instead of failing
                if let Ok(r) = self.board.get_run(&run) {
                    if !r.status.is_active() && !agentboard_core::tmux::has_session(&self.cfg, &r.tmux_session) {
                        self.ok("Run ended; use Open chat or Transcript.");
                        return;
                    }
                }
                let r = self.board.open_run_terminal(&run);
                if let Some(o) = self.result(r) {
                    self.ok(match o {
                        OpenOutcome::Focused(d) => format!("Focused existing terminal ({d})"),
                        OpenOutcome::Opened(d) => format!("Opened terminal: {d}"),
                    });
                }
            }
            Action::OpenOrchestrator(project, focus) => {
                let _ = self.board.reconcile_advisory();
                match self.board.live_orchestrator(&project) {
                    Ok(Some(live)) if agentboard_core::tmux::has_session(&self.cfg, &live.tmux_session) => {
                        // the session is running: tell it about the task (a message it gets at its next turn, or at once
                        // when it is busy), then attach
                        let o = self.board.open_orchestrator(&self.actor(), &project, None, focus.as_deref());
                        match o {
                            Ok(o) => {
                                self.ok(match &o.message {
                                    Some(m) => format!("The orchestrator was already open: attaching, and it was told about this task (message {}, {}). It reads it with your next message, or at once if it is busy.", m.id, m.state),
                                    None => "The orchestrator of this project is already open: attaching to it.".to_string(),
                                });
                                self.refresh();
                                self.apply(Action::OpenAdvisoryTerminal(live.id));
                            }
                            Err(e) => self.fail(&e),
                        }
                    }
                    Ok(_) => {
                        let preview = self.board.advisory_preview(AdvisoryKind::Orchestrator, &project, None, None, None).map(|mut p| { p.focus_task = focus.clone(); p }).map_err(|e| e.to_string());
                        self.dialog = Some(Dialog::Orchestrator { project, focus, preview, model: String::new() });
                    }
                    Err(e) => self.fail(&e),
                }
            }
            Action::OpenChat(source) => {
                let _ = self.board.reconcile_advisory();
                match self.board.live_chat(&source) {
                    Ok(Some(live)) if agentboard_core::tmux::has_session(&self.cfg, &live.tmux_session) => {
                        self.ok("A chat of this is already open: attaching to it.");
                        self.apply(Action::OpenAdvisoryTerminal(live.id));
                    }
                    Ok(_) => {
                        let preview = self.board.chat_preview(&source, None).map_err(|e| e.to_string());
                        self.dialog = Some(Dialog::OpenChat { source, preview, model: String::new() });
                    }
                    Err(e) => self.fail(&e),
                }
            }
            Action::ShowTranscript(target) => {
                let (title, data) = match &target {
                    TranscriptTarget::Run(id) => (format!("Transcript of run {id}"), self.board.run_transcript(id, false)),
                    TranscriptTarget::Advisory(id) => (format!("Transcript of session {id}"), self.board.advisory_transcript(id, false)),
                };
                if let Some(data) = self.result(data) {
                    self.dialog = Some(Dialog::Transcript { target, title, full: false, data });
                }
            }
            Action::CloseAdvisory(id) => {
                let r = self.board.close_advisory(&self.actor(), &id);
                if let Some(removed) = self.result(r) {
                    self.ok(if removed { "Closed the left-over window of this session." } else { "That session had no window left." });
                    self.refresh();
                }
            }
            Action::OpenAdvisoryTerminal(id) => {
                let r = self.board.open_advisory_terminal(&id);
                if let Some(o) = self.result(r) {
                    self.ok(match o {
                        OpenOutcome::Focused(d) => format!("Focused existing terminal ({d})"),
                        OpenOutcome::Opened(d) => format!("Opened terminal: {d}"),
                    });
                }
            }
            Action::PrepareBatch => {
                let requests: Vec<String> = self.batch_sel.iter().cloned().collect();
                match self.batch_preview(&requests) {
                    Ok(p) => self.dialog = Some(Dialog::StartBatch { requests, shown: p.lines, open_terminals: true }),
                    Err(e) => self.fail(&e),
                }
            }
            Action::PrepareChallengeStart(id) => {
                let r = self.board.get_advisory(&id).and_then(|a| {
                    let subject = agentboard_core::advisory::Subject { task_id: a.task_id.clone(), report_id: a.report_id.clone(), claim: a.claim.clone() };
                    self.board.advisory_preview(AdvisoryKind::Challenge, &a.project_id, Some(&subject), Some(&id), None)
                });
                let preview = r.map_err(|e| e.to_string());
                self.dialog = Some(Dialog::ChallengePreview { id, preview });
            }
            Action::RejectChallenge(id) => {
                let r = self.board.reject_challenge(&self.actor(), &id, "rejected in GUI");
                if self.result(r).is_some() {
                    self.ok("Challenge request rejected.");
                    self.refresh();
                }
            }
            Action::StopRun(run) => self.stage_action(Dialog::StopRun { run_id: run }),
            Action::CloseSession(run) => self.stage_action(Dialog::CloseSession { run_id: run }),
            Action::PrepareStart { task_id, request } => {
                let mut opts = StartOpts::default();
                let mut base = String::new();
                let mut model = String::new();
                if let Some(rid) = &request {
                    let r = self.board.get_start_request(rid).and_then(|req| {
                        serde_json::from_value::<StartOpts>(req.options)
                            .map_err(|e| AbError::Invalid(format!("invalid start request options: {e}")))
                    });
                    let Some(o) = self.result(r) else { return };
                    base = o.base_ref.clone().unwrap_or_default();
                    model = o.model.clone().unwrap_or_default();
                    opts = o;
                } else {
                    opts.open_terminal = true;
                }
                let preview = self.board.start_preview(&task_id, &opts).map_err(|e| e.to_string());
                self.dialog = Some(Dialog::StartRun {
                    task_id,
                    preview,
                    opts: opts.clone(),
                    base,
                    model,
                    uncaged: opts.uncaged,
                    open_terminal: opts.open_terminal,
                    request,
                    show_mounts: false,
                });
            }
            Action::PrepareResume(run_id) => {
                let preview = self.board.resume_preview(&run_id, &resume_opts("", false)).map_err(|e| e.to_string());
                self.dialog = Some(Dialog::ResumeRun { run_id, preview, model: String::new(), uncaged: false, open_terminal: true, show_mounts: false });
            }
            Action::QuickStart(task_id) => self.apply(Action::PrepareStart { task_id, request: None }),
            Action::RejectRequest(id) => self.stage_action(Dialog::RejectRequest { request_id: id }),
            Action::PrepareApprove(task_id) => {
                let final_id = if self.task_id.as_deref() == Some(task_id.as_str()) { self.review_final.clone() } else { None };
                match self.approval_view(&task_id, final_id.as_deref()) {
                    Ok((issues, integration, shown, stamp)) => self.dialog = Some(Dialog::Approve { task_id, note: String::new(), ack: false, issues, integration, final_id, shown, stamp }),
                    Err(e) => self.fail(&e),
                }
            }
            Action::RequestReview(id) => {
                let r = self.board.move_task(&self.actor(), &id, TaskStatus::Review, &MoveOpts::default());
                match r {
                    Ok(o) => {
                        self.ok(format!("In review. Gaps shown on the task: {}", if o.warnings.is_empty() { "none recorded".into() } else { o.warnings.join("; ") }));
                        self.refresh();
                    }
                    Err(AbError::Conflict(m)) if m.contains("final report") => {
                        self.dialog = Some(Dialog::Override { task_id: id, to: TaskStatus::Review, reason: String::new() });
                    }
                    Err(e) => self.fail(&e),
                }
            }
            Action::RemoveDep { task, dep } => {
                let r = self.board.remove_dependency(&self.actor(), &task, &dep);
                if self.result(r).is_some() {
                    self.refresh();
                }
            }
            Action::ExportProject(id) => {
                let r = agentboard_core::export::write_export(&self.board, &id, None);
                if let Some((j, m)) = self.result(r) {
                    self.ok(format!("Exported:\n{}\n{}", j.display(), m.display()));
                }
            }
            Action::BackupDb => {
                let r = agentboard_core::export::backup_database(&self.board, None);
                if let Some(p) = self.result(r) {
                    self.ok(format!("Backup written to {}", p.display()));
                }
            }
            Action::RunDoctor => self.doctor = Some(agentboard_core::doctor::run_checks(&self.cfg)),
            Action::CopyAttach(run) => match self.board.attach_hint(&run) {
                Ok(argv) => {
                    self.ctx.copy_text(argv.join(" "));
                    self.ok("Attach command copied to the clipboard.");
                }
                Err(e) => self.fail(&e),
            },
            Action::ShowDiff(run) => {
                self.jobs.spawn_diff(&self.cfg, run.clone(), self.ctx.clone());
                self.diffs.remove(&run);
                self.dialog = Some(Dialog::Diff { run_id: run });
            }
            Action::ReloadReview(t) => {
                self.jobs.spawn_review(&self.cfg, t, self.review_final.clone(), self.ctx.clone());
            }
            Action::SelectFinal(f) => {
                self.review_final = f;
                if let Some(t) = self.task_id.clone() {
                    self.review = None;
                    // a job that is still running would deliver the old selection: let it finish first
                    self.jobs.review_running = false;
                    self.jobs.spawn_review(&self.cfg, t, self.review_final.clone(), self.ctx.clone());
                }
            }
            Action::ProposalDecision { report_id, index, keep } => {
                let actor = self.actor();
                if keep {
                    let r = self.board.keep_proposal(&actor, &report_id, index);
                    if let Some(t) = self.result(r) {
                        self.ok(format!("Kept as idea: backlog task {} ({}).", t.id, t.title));
                        self.refresh();
                    }
                } else {
                    let r = self.board.dismiss_proposal(&actor, &report_id, index, "");
                    if self.result(r).is_some() {
                        self.ok("Proposal dismissed.");
                        self.refresh();
                    }
                }
            }
        }
    }

    pub fn commit_dialog(&mut self, d: Dialog) -> bool {
        // Returns true when the dialog is finished (successfully); false keeps it open.
        let actor = self.actor();
        match d {
            Dialog::NewProject { name, desc, goal } => {
                let r = self.board.create_project(&actor, &name, &desc, &goal);
                if let Some(p) = self.result(r) {
                    self.open_project(&p.id);
                    return true;
                }
            }
            Dialog::EditProject { id, version, name, desc, goal, arch } => {
                let u = ProjectUpdate { name: Some(name), description: Some(desc), goal: Some(goal), architecture: Some(arch) };
                let r = self.board.update_project(&actor, &id, &u, Some(version));
                if self.result(r).is_some() {
                    self.refresh();
                    return true;
                }
            }
            Dialog::RegisterRepo { project, path, label, base } => {
                let r = self.board.add_repository(&actor, &project, path.trim(), &label, if base.trim().is_empty() { None } else { Some(base.trim()) });
                if let Some(rp) = self.result(r) {
                    self.ok(format!("Registered {} (not modified).", rp.path));
                    self.refresh();
                    return true;
                }
            }
            Dialog::RegisterFolder { project, path } => {
                let r = self.board.add_work_folder(&actor, &project, path.trim(), "");
                if self.result(r).is_some() {
                    self.refresh();
                    return true;
                }
            }
            Dialog::NewTask { project, f } => {
                let nt = NewTask {
                    project_id: project,
                    title: f.title.clone(),
                    task_type: Some(TaskType::ALL[f.task_type]),
                    description: f.description.clone(),
                    goal: f.goal.clone(),
                    inputs: f.inputs.clone(),
                    constraints: f.constraints.clone(),
                    acceptance_criteria: f.acceptance.clone(),
                    required_evidence: f.evidence.clone(),
                    interface_contract: f.contract.clone(),
                    status: Some(if f.ready { TaskStatus::Ready } else { TaskStatus::Backlog }),
                    repository_id: f.repo.clone(),
                    workdir: if f.workdir.trim().is_empty() { None } else { Some(f.workdir.trim().to_string()) },
                    dependencies: vec![],
                };
                let r = self.board.create_task(&actor, &nt);
                if let Some(t) = self.result(r) {
                    self.ok(format!("Created task {}", t.id));
                    self.refresh();
                    return true;
                }
            }
            Dialog::EditTask { task_id, version, f } => {
                let u = TaskUpdate {
                    title: Some(f.title.clone()),
                    task_type: Some(TaskType::ALL[f.task_type]),
                    description: Some(f.description.clone()),
                    goal: Some(f.goal.clone()),
                    inputs: Some(f.inputs.clone()),
                    constraints: Some(f.constraints.clone()),
                    acceptance_criteria: Some(f.acceptance.clone()),
                    required_evidence: Some(f.evidence.clone()),
                    interface_contract: Some(f.contract.clone()),
                    repository_id: Some(f.repo.clone()),
                    workdir: Some(if f.workdir.trim().is_empty() { None } else { Some(f.workdir.trim().to_string()) }),
                };
                let r = self.board.update_task(&actor, &task_id, &u, Some(version));
                if self.result(r).is_some() {
                    self.refresh();
                    return true;
                }
            }
            Dialog::StartRun { task_id, open_terminal, request, opts, .. } => {
                let r = self.board.start_run(&actor, &task_id, &opts, request.as_deref());
                if let Some(run) = self.result(r) {
                    self.ok(format!("Started run {}{}", run.id, if run.caged { " (caged)" } else { " (UNCAGED)" }));
                    self.refresh();
                    if open_terminal {
                        let rid = run.id.clone();
                        // the tmux session exists right after start_run returned; the runner fills it in
                        std::thread::sleep(Duration::from_millis(300));
                        self.apply(Action::OpenTerminal(rid));
                    }
                    return true;
                }
            }
            Dialog::ResumeRun { run_id, model, uncaged, open_terminal, .. } => {
                let r = self.board.resume_run(&actor, &run_id, &resume_opts(&model, uncaged));
                if let Some(run) = self.result(r) {
                    self.ok(format!("Resumed run {} as run {}{}: the old conversation continues; nothing was sent, the agent waits for you.", run_id, run.id, if run.caged { " (caged)" } else { " (UNCAGED)" }));
                    self.refresh();
                    if open_terminal {
                        let rid = run.id.clone();
                        std::thread::sleep(Duration::from_millis(300));
                        self.apply(Action::OpenTerminal(rid));
                    }
                    return true;
                }
            }
            Dialog::Orchestrator { project, focus, model, .. } => {
                let model_opt = if model.trim().is_empty() { None } else { Some(model.trim().to_string()) };
                let r = self.board.open_orchestrator(&actor, &project, model_opt.as_deref(), focus.as_deref());
                if let Some(o) = self.result(r) {
                    self.ok(if o.attached { "Attached to the open orchestrator session." } else { "Orchestrator started; its first message is the current board state." });
                    self.refresh();
                    std::thread::sleep(Duration::from_millis(300));
                    self.apply(Action::OpenAdvisoryTerminal(o.run.id));
                    return true;
                }
            }
            Dialog::NewOrchestratedProject { name } => {
                let r = self.board.create_project(&actor, &name, "", "");
                if let Some(p) = self.result(r) {
                    self.open_project(&p.id);
                    self.apply(Action::OpenOrchestrator(p.id, None));
                    return true;
                }
            }
            Dialog::StartBatch { requests, open_terminals, .. } => {
                let items: AbResult<Vec<agentboard_core::runs::BatchItem>> = requests.iter().map(|id| {
                    let req = self.board.get_start_request(id)?;
                    let opts: StartOpts = serde_json::from_value(req.options).map_err(|e| AbError::Invalid(format!("invalid start request options: {e}")))?;
                    Ok(agentboard_core::runs::BatchItem { task_id: req.task_id, request_id: Some(id.clone()), opts })
                }).collect();
                let Some(items) = self.result(items) else { return false };
                let r = self.board.start_runs_batch(&actor, &items);
                if let Some(outcomes) = self.result(r) {
                    let failed: Vec<String> = outcomes.iter().filter_map(|o| o.run.as_ref().err().map(|e| format!("{}: {e}", o.task_id))).collect();
                    let started: Vec<String> = outcomes.iter().filter_map(|o| o.run.as_ref().ok().map(|r| r.id.clone())).collect();
                    self.batch_sel.clear();
                    if failed.is_empty() {
                        self.ok(format!("Started {} runs together.", started.len()));
                    } else {
                        self.toast = Some(Toast { text: format!("{} started, {} could not be launched and are marked failed:\n{}", started.len(), failed.len(), failed.join("\n")), error: true, since: Instant::now() });
                    }
                    self.refresh();
                    if open_terminals {
                        std::thread::sleep(Duration::from_millis(300));
                        for id in started {
                            let r = self.board.open_run_terminal(&id);
                            let _ = r;
                        }
                    }
                    return true;
                }
            }
            Dialog::NewChallenge { task_id, report_id, claim } => {
                let subject = report_id.clone().unwrap_or(task_id);
                let r = self.board.create_challenge(&actor, None, &subject, &claim);
                if let Some(c) = self.result(r) {
                    self.refresh();
                    self.apply(Action::PrepareChallengeStart(c.id));
                    return true;
                }
            }
            Dialog::ChallengePreview { id, .. } => {
                let r = self.board.start_challenge(&actor, &id, None);
                if let Some(a) = self.result(r) {
                    self.ok("Challenge started: a fresh session that sees only the claim and its evidence.");
                    self.refresh();
                    std::thread::sleep(Duration::from_millis(300));
                    self.apply(Action::OpenAdvisoryTerminal(a.id));
                    return true;
                }
            }
            Dialog::Approve { task_id, note, ack, issues, final_id, stamp, .. } => {
                if !issues.is_empty() && !ack {
                    self.fail(&AbError::ApprovalRequired("tick the box to acknowledge the open issues, or cancel and resolve them".into()));
                    return false;
                }
                let r = self.board.approve_done_selected(&actor, &task_id, &note, ack, final_id.as_deref(), Some(&stamp));
                if let Some(o) = self.result(r) {
                    self.ok(format!("Task marked done by you. {}", o.warnings.join(" ")));
                    self.refresh();
                    return true;
                }
            }
            Dialog::Block { task_id, reason } => {
                let r = self.board.move_task(&actor, &task_id, TaskStatus::Blocked, &MoveOpts { reason: Some(reason), ..Default::default() });
                if self.result(r).is_some() {
                    self.refresh();
                    return true;
                }
            }
            Dialog::DropTask { task_id, reason, .. } => {
                let r = self.board.drop_task(&actor, &task_id, &reason, "");
                if self.result(r).is_some() {
                    self.ok("Dropped. Restore it from the \"dropped\" filter.");
                    self.refresh();
                    return true;
                }
            }
            Dialog::Override { task_id, to, reason } => {
                let r = self.board.move_task(&actor, &task_id, to, &MoveOpts { reason: Some(reason), force: true, expected_version: None });
                if let Some(o) = self.result(r) {
                    self.ok(format!("Override recorded in the history. {}", o.warnings.join("; ")));
                    self.refresh();
                    return true;
                }
            }
            Dialog::NewDecision { project, task, title, body } => {
                let r = self.board.add_decision(&actor, &project, task.as_deref(), &title, &body, None);
                if self.result(r).is_some() {
                    self.refresh();
                    return true;
                }
            }
            Dialog::Decide { id, outcome, .. } => {
                let r = self.board.decide(&actor, &id, &outcome);
                if self.result(r).is_some() {
                    self.refresh();
                    return true;
                }
            }
            Dialog::AddDep { task_id, choices, chosen } => {
                if let Some((dep, _)) = choices.get(chosen) {
                    let r = self.board.add_dependency(&actor, &task_id, dep);
                    if self.result(r).is_some() {
                        self.refresh();
                        return true;
                    }
                }
            }
            Dialog::MarkRun { run_id, status, reason, force } => {
                let r = self.board.mark_run(&actor, &run_id, status, &reason, force);
                if self.result(r).is_some() {
                    self.refresh();
                    return true;
                }
            }
            Dialog::SubmitReport { task_id, rtype, summary, tests, open_items } => {
                let r = report_body(rtype, &summary, &tests, &open_items);
                let Some(body) = self.result(r) else { return false };
                let r = self.board.submit_user_report(&actor, &task_id, &body);
                if self.result(r).is_some() {
                    self.refresh();
                    return true;
                }
            }
            Dialog::StopRun { run_id } => {
                let r = self.board.stop_run(&actor, &run_id);
                if let Some(message) = self.result(r) {
                    self.ok(message);
                    self.refresh();
                    return true;
                }
            }
            Dialog::CloseSession { run_id } => {
                let r = self.board.close_session(&actor, &run_id);
                if self.result(r).is_some() {
                    self.ok("Closed the tmux session of this run.");
                    return true;
                }
            }
            Dialog::RejectRequest { request_id } => {
                let r = self.board.close_start_request(&actor, &request_id, "rejected", None, "rejected in GUI");
                if self.result(r).is_some() {
                    self.ok("Start request rejected.");
                    self.refresh();
                    return true;
                }
            }
            Dialog::OpenChat { source, model, .. } => {
                let model_opt = if model.trim().is_empty() { None } else { Some(model.trim().to_string()) };
                let r = self.board.open_chat(&actor, &source, model_opt.as_deref());
                if let Some(o) = self.result(r) {
                    self.ok(if o.attached { "Attached to the open chat." } else { "Chat opened: the old session continues; nothing was sent to the agent, it waits for you." });
                    self.refresh();
                    std::thread::sleep(Duration::from_millis(300));
                    self.apply(Action::OpenAdvisoryTerminal(o.run.id));
                    return true;
                }
            }
            Dialog::Transcript { .. } | Dialog::Diff { .. } | Dialog::Help => return true,
        }
        false
    }
}
