use crate::state::*;
use crate::theme;
use agentboard_core::board::{MoveOpts, NewTask, ProjectUpdate, TaskUpdate};
use agentboard_core::model::*;
use agentboard_core::review::{Overlap, ReviewInfo};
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
        base: String,
        model: String,
        uncaged: bool,
        uncaged_text: String,
        open_terminal: bool,
        request: Option<String>,
        show_mounts: bool,
    },
    Approve { task_id: String, note: String, ack: bool, issues: Vec<String>, integration: Option<String> },
    Block { task_id: String, reason: String },
    Override { task_id: String, to: TaskStatus, reason: String },
    NewDecision { project: String, task: Option<String>, title: String, body: String },
    Decide { id: String, title: String, outcome: String },
    AddDep { task_id: String, choices: Vec<(String, String)>, chosen: usize },
    MarkRun { run_id: String, status: RunStatus, reason: String, force: bool },
    SubmitReport { task_id: String, rtype: usize, summary: String, tests: String, open_items: String },
    EditProject { id: String, version: i64, name: String, desc: String, goal: String, arch: String },
    Diff { run_id: String },
    Help,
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
    pub diffs: HashMap<String, Result<(String, bool), String>>,
    pub doctor: Option<Vec<agentboard_core::doctor::Check>>,
    pub toast: Option<Toast>,
    pub dialog: Option<Dialog>,
    pub jobs: Jobs,
    pub last_dv: i64,
    pub last_reconcile: Instant,
    pub last_overlap_job: Instant,
    pub sel_task: Option<String>,
    pub show_done: bool,
    pub load_error: Option<String>,
    pub acts: Vec<Action>,
    /// Lane shown in narrow (single-column) board mode.
    pub board_lane: TaskStatus,
    /// Attention items expanded in short (quarter-tile) windows.
    pub attention_open: bool,
    /// Project sub-view: 0 = board, 1 = overview.
    pub proj_tab: u8,
    /// Page per lane in the half-width layout (blocks of 4 cards).
    pub lane_page: std::collections::HashMap<&'static str, usize>,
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
    Hermes(agentboard_core::hermes::HermesMode),
    SetStandingStart(bool),
    Refresh,
    OpenProject(String),
    OpenTask(String),
    Go(View),
    MoveTask { id: String, to: TaskStatus },
    ReorderTask { id: String, mv: QueueMove },
    OpenTerminal(String),
    StopRun(String),
    CloseSession(String),
    PrepareStart { task_id: String, request: Option<String> },
    /// Start Pi right away with the defaults (caged, default branch and model, terminal opens).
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
}

fn kind_of(e: &AbError) -> &'static str {
    e.kind()
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, board: Board) -> App {
        let cfg = board.cfg.clone();
        theme::apply(&cc.egui_ctx);
        let mut app = App {
            board,
            cfg,
            ctx: cc.egui_ctx.clone(),
            view: View::Projects,
            project_id: None,
            task_id: None,
            summaries: vec![],
            pd: None,
            td: None,
            overlaps: vec![],
            review: None,
            diffs: HashMap::new(),
            doctor: None,
            toast: None,
            dialog: None,
            jobs: Jobs::new(),
            last_dv: -1,
            last_reconcile: Instant::now() - Duration::from_secs(60),
            last_overlap_job: Instant::now() - Duration::from_secs(60),
            sel_task: None,
            show_done: true,
            load_error: None,
            acts: vec![],
            board_lane: TaskStatus::InProgress,
            attention_open: false,
            proj_tab: 0,
            lane_page: Default::default(),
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
        match load_summaries(&self.board) {
            Ok(s) => {
                self.summaries = s;
                self.load_error = None;
            }
            Err(e) => self.load_error = Some(e.to_string()),
        }
        if let Some(pid) = self.project_id.clone() {
            match load_project(&self.board, &pid) {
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

    pub fn any_active_runs(&self) -> bool {
        self.summaries.iter().any(|s| s.n_active_runs > 0)
    }

    /// Called once per frame: cheap change detection, periodic reconcile, job results.
    pub fn tick(&mut self, ctx: &egui::Context) {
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
        self.project_id = Some(id.to_string());
        self.task_id = None;
        self.td = None;
        self.overlaps.clear();
        self.sel_task = None;
        self.view = View::Board;
        self.last_overlap_job = Instant::now() - Duration::from_secs(60);
        self.refresh();
    }

    pub fn open_task(&mut self, id: &str) {
        if let Ok(t) = self.board.get_task(id) {
            if self.project_id.as_deref() != Some(&t.project_id) {
                self.project_id = Some(t.project_id.clone());
            }
        }
        self.task_id = Some(id.to_string());
        self.review = None;
        self.view = View::Task;
        self.refresh();
        self.jobs.spawn_review(&self.cfg, id.to_string(), self.ctx.clone());
    }

    pub fn actor(&self) -> Actor {
        Actor::user("gui")
    }

    pub fn apply(&mut self, a: Action) {
        match a {
            Action::Hermes(mode) => {
                let r = agentboard_core::hermes::launch(&self.board, &mode);
                if let Some(m) = self.result(r) {
                    self.ok(m);
                }
            }
            Action::SetStandingStart(on) => {
                let mut cfg = self.board.cfg.clone();
                let r = cfg.set_allow_noninteractive_start(on);
                if self.result(r).is_some() {
                    self.board.cfg = cfg.clone();
                    self.cfg = cfg;
                    self.ok(if on { "Agents may now start CAGED Pi runs without asking you." } else { "Agents need your approval for every Pi start again." });
                }
            }
            Action::Refresh => {
                self.reconcile_now();
                self.refresh();
                if let Some(t) = self.task_id.clone() {
                    if self.view == View::Task {
                        self.jobs.spawn_review(&self.cfg, t, self.ctx.clone());
                    }
                }
                if let Some(p) = self.project_id.clone() {
                    self.last_overlap_job = Instant::now();
                    self.jobs.spawn_overlaps(&self.cfg, p, self.ctx.clone());
                }
            }
            Action::OpenProject(id) => self.open_project(&id),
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
            Action::ReorderTask { id, mv } => {
                let r = self.board.reorder_task(&self.actor(), &id, mv);
                if self.result(r).is_some() {
                    self.refresh();
                }
            }
            Action::OpenTerminal(run) => {
                let r = self.board.open_run_terminal(&run);
                if let Some(o) = self.result(r) {
                    self.ok(match o {
                        OpenOutcome::Focused(d) => format!("Focused existing terminal ({d})"),
                        OpenOutcome::Opened(d) => format!("Opened terminal: {d}"),
                    });
                }
            }
            Action::StopRun(run) => {
                let r = self.board.stop_run(&self.actor(), &run);
                if let Some(m) = self.result(r) {
                    self.ok(m);
                    self.refresh();
                }
            }
            Action::CloseSession(run) => {
                let r = self.board.close_session(&self.actor(), &run);
                if self.result(r).is_some() {
                    self.ok("Closed the tmux session of this run.");
                }
            }
            Action::PrepareStart { task_id, request } => {
                let mut opts = StartOpts::default();
                let mut base = String::new();
                let mut model = String::new();
                if let Some(rid) = &request {
                    if let Ok(req) = self.board.get_start_request(rid) {
                        if let Ok(o) = serde_json::from_value::<StartOpts>(req.options.clone()) {
                            base = o.base_ref.clone().unwrap_or_default();
                            model = o.model.clone().unwrap_or_default();
                            opts = o;
                        }
                    }
                }
                let preview = self.board.start_preview(&task_id, &opts).map_err(|e| e.to_string());
                self.dialog = Some(Dialog::StartRun {
                    task_id,
                    preview,
                    base,
                    model,
                    uncaged: opts.uncaged,
                    uncaged_text: String::new(),
                    open_terminal: true,
                    request,
                    show_mounts: false,
                });
            }
            Action::QuickStart(task_id) => {
                let opts = StartOpts::default();
                let preview = self.board.start_preview(&task_id, &opts).map_err(|e| e.to_string());
                let d = Dialog::StartRun { task_id, preview, base: String::new(), model: String::new(), uncaged: false, uncaged_text: String::new(), open_terminal: true, request: None, show_mounts: false };
                self.commit_dialog(d);
            }
            Action::RejectRequest(id) => {
                let r = self.board.close_start_request(&self.actor(), &id, "rejected", None, "rejected in GUI");
                if self.result(r).is_some() {
                    self.ok("Start request rejected.");
                    self.refresh();
                }
            }
            Action::PrepareApprove(task_id) => {
                match self.board.get_task(&task_id).and_then(|t| Ok((self.board.evidence_issues(&t)?, agentboard_core::review::integration_note(&self.board, &t)))) {
                    Ok((issues, integration)) => self.dialog = Some(Dialog::Approve { task_id, note: String::new(), ack: false, issues, integration }),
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
                self.jobs.spawn_review(&self.cfg, t, self.ctx.clone());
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
            Dialog::StartRun { task_id, base, model, uncaged, open_terminal, request, .. } => {
                let opts = StartOpts {
                    base_ref: if base.trim().is_empty() { None } else { Some(base.trim().to_string()) },
                    uncaged,
                    confirmed: true,
                    extra_ro: vec![],
                    extra_rw: vec![],
                    model: if model.trim().is_empty() { None } else { Some(model.trim().to_string()) },
                    open_terminal,
                };
                let r = self.board.start_run(&actor, &task_id, &opts);
                if let Some(run) = self.result(r) {
                    if let Some(rid) = request {
                        let _ = self.board.close_start_request(&actor, &rid, "approved", Some(&run.id), "approved in GUI");
                    }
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
            Dialog::Approve { task_id, note, ack, issues, .. } => {
                if !issues.is_empty() && !ack {
                    self.fail(&AbError::ApprovalRequired("tick the box to acknowledge the open issues, or cancel and resolve them".into()));
                    return false;
                }
                let r = self.board.approve_done(&actor, &task_id, &note, ack);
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
                let mut tl = vec![];
                for line in tests.lines().filter(|l| !l.trim().is_empty()) {
                    match line.rsplit_once("::") {
                        Some((d, r)) => match TestResult::parse(r.trim()) {
                            Ok(res) => tl.push(TestEntry { command_or_description: d.trim().to_string(), result: res, evidence_reference: None }),
                            Err(e) => {
                                self.fail(&e);
                                return false;
                            }
                        },
                        None => {
                            self.fail(&AbError::Invalid(format!("test line '{line}': use 'description::passed|failed|not_run|unknown'")));
                            return false;
                        }
                    }
                }
                let body = ReportBody {
                    report_type: ReportType::ALL[rtype],
                    summary,
                    changes: vec![],
                    open_items: open_items.lines().filter(|l| !l.trim().is_empty()).map(|s| s.to_string()).collect(),
                    decisions_needed: vec![],
                    tests: tl,
                    risks: vec![],
                    architecture_impact: "unknown".into(),
                    timestamp: None,
                };
                let r = self.board.submit_user_report(&actor, &task_id, &body);
                if self.result(r).is_some() {
                    self.refresh();
                    return true;
                }
            }
            Dialog::Diff { .. } | Dialog::Help => return true,
        }
        false
    }
}
