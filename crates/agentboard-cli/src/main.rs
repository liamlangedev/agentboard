//! `agentboard` — CLI over the same core library and database as the GUI.
//!
//! Exit codes: 0 ok · 1 other error · 2 invalid input · 3 not found · 4 conflict /
//! not allowed in current state · 5 approval required · 6 environment problem ·
//! 7 database error · 8 I/O error.

mod render;

use agentboard_core::board::{MoveOpts, NewTask, ProjectUpdate, TaskUpdate};
use agentboard_core::model::*;
use agentboard_core::runs::StartOpts;
use agentboard_core::{overview, review, AbError, AbResult, Board};
use clap::{Args, Parser, Subcommand};
use serde_json::{json, Value};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "agentboard", version, about = "Local Kanban board for Hermes + Pi / omp agents (CLI)")]
struct Cli {
    /// Machine-readable JSON output.
    #[arg(long, global = true)]
    json: bool,
    /// Audit label: user | hermes | agent | script. Default: `user` in an
    /// interactive terminal, `script` otherwise. Sensitive actions require
    /// human confirmation regardless of label. (Env: AGENTBOARD_ACTOR)
    #[arg(long, global = true, env = "AGENTBOARD_ACTOR")]
    actor: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Projects: list, show, create, update, register repos/folders.
    #[command(subcommand)]
    Project(ProjectCmd),
    /// Decisions of a project.
    #[command(subcommand)]
    Decision(DecisionCmd),
    /// Tasks (cards).
    #[command(subcommand)]
    Task(TaskCmd),
    /// Compact, paginated project overview (what Hermes reads by default).
    Overview {
        project: String,
        #[arg(long, default_value_t = 0)]
        page: usize,
        #[arg(long, default_value_t = 15)]
        page_size: usize,
    },
    /// Reports and evidence.
    #[command(subcommand)]
    Report(ReportCmd),
    /// Follow-up proposals from reports: list, keep as idea, dismiss (your decision).
    #[command(subcommand)]
    Proposal(ProposalCmd),
    /// What waits for you, most urgent first (one list, same as the GUI).
    NeedsYou { project: Option<String> },
    /// Agent runs (Pi or omp in tmux).
    #[command(subcommand)]
    Run(RunCmd),
    /// Review: diff/test information, request review, approve completion.
    #[command(subcommand)]
    Review(ReviewCmd),
    /// Open an interactive Hermes planning session in a terminal (new project, a project, or one task).
    Hermes {
        #[arg(long, conflicts_with = "task")]
        project: Option<String>,
        #[arg(long)]
        task: Option<String>,
        /// Only print the first message instead of opening a terminal.
        #[arg(long)]
        print_prompt: bool,
    },
    /// The orchestrator of a project: an omp session you open in a terminal, resumable per project.
    #[command(subcommand)]
    Orchestrator(OrchestratorCmd),
    /// Challenge one claim: a fresh read-only omp session that sees only the claim and its evidence.
    /// `agentboard challenge <task-or-report-id> "<claim>"`
    Challenge {
        /// A task id (t-...) or a report id (b-...).
        subject: String,
        claim: String,
        #[arg(long)]
        model: Option<String>,
        /// Do not open a terminal window.
        #[arg(long)]
        no_terminal: bool,
    },
    /// Challenge requests and sessions.
    #[command(subcommand)]
    Challenges(ChallengesCmd),
    /// Show what the cage of a run lets the agent see and write (read-only inspection).
    CageInspect {
        run: String,
        /// Additional host path that must NOT be visible (repeatable), e.g. a personal test file.
        #[arg(long = "canary")]
        canary: Vec<String>,
    },
    /// Compare stored runs with reality (tmux, process identity). Never restarts anything.
    Reconcile,
    /// Check the environment (git, tmux, bwrap, Pi, omp, terminal, ...). Read-only.
    Doctor,
    /// Export a project as JSON and Markdown.
    Export {
        project: String,
        #[arg(long)]
        dir: Option<PathBuf>,
    },
    /// Consistent backup copy of the database.
    Backup {
        #[arg(long)]
        dest: Option<PathBuf>,
    },
    /// Show the effective configuration and data locations.
    Config,
    /// Recent audit log entries.
    Log {
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        run: Option<String>,
        #[arg(long, default_value_t = 30)]
        limit: i64,
        #[arg(long, default_value_t = 0)]
        offset: i64,
    },
    /// Internal: runs inside the tmux session of a run.
    #[command(hide = true)]
    Runner { run_id: String },
    /// Internal: runs inside the tmux session of an orchestrator or Challenge session.
    #[command(hide = true)]
    AdvisoryRunner { id: String },
}

#[derive(Subcommand)]
enum OrchestratorCmd {
    /// Open the orchestrator of a project: attach to the live session, or start it (needs your
    /// confirmation) or continue it. Every open sends it the current board state.
    Open {
        project: String,
        #[arg(long)]
        model: Option<String>,
        /// Do not open a terminal window.
        #[arg(long)]
        no_terminal: bool,
    },
    /// Create a bare project (name only) and open its orchestrator, which runs the start interview.
    New {
        name: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        no_terminal: bool,
    },
    /// The orchestrator sessions of a project (or all).
    List {
        #[arg(long)]
        project: Option<String>,
    },
}

#[derive(Subcommand)]
enum ChallengesCmd {
    /// Challenges and their state.
    List {
        #[arg(long)]
        project: Option<String>,
        /// Only requests waiting for you.
        #[arg(long)]
        pending: bool,
    },
    /// Start a requested Challenge (needs your confirmation).
    Approve {
        id: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        no_terminal: bool,
    },
    Reject {
        id: String,
        #[arg(long, default_value = "")]
        note: String,
    },
    /// One Challenge with its answer notes.
    Show { id: String },
}

#[derive(Subcommand)]
enum ProjectCmd {
    List,
    Show { id: String },
    Create {
        name: String,
        #[arg(long, default_value = "")]
        description: String,
        #[arg(long, default_value = "")]
        goal: String,
    },
    Update {
        id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        goal: Option<String>,
        #[arg(long)]
        architecture: Option<String>,
        #[arg(long)]
        version: Option<i64>,
    },
    /// Register an existing git repository (read-only; never moved or modified).
    AddRepo {
        project: String,
        path: PathBuf,
        #[arg(long, default_value = "")]
        label: String,
        /// Default base branch/commit for worktrees.
        #[arg(long)]
        base: Option<String>,
    },
    /// Register an existing working folder (no git required).
    AddFolder {
        project: String,
        path: PathBuf,
        #[arg(long, default_value = "")]
        label: String,
    },
}

#[derive(Subcommand)]
enum DecisionCmd {
    /// Open a decision question (or record an already taken decision with --outcome).
    Add {
        project: String,
        title: String,
        #[arg(long, default_value = "")]
        body: String,
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        outcome: Option<String>,
    },
    List {
        project: String,
        #[arg(long)]
        open: bool,
    },
    /// Record the outcome of an open decision (user only).
    Decide { id: String, outcome: String },
    Supersede {
        id: String,
        #[arg(long, default_value = "")]
        note: String,
    },
}

#[derive(Args, Clone, Default)]
struct TaskFields {
    #[arg(long)]
    description: Option<String>,
    #[arg(long)]
    goal: Option<String>,
    #[arg(long)]
    inputs: Option<String>,
    #[arg(long)]
    constraints: Option<String>,
    #[arg(long = "acceptance")]
    acceptance_criteria: Option<String>,
    #[arg(long = "evidence")]
    required_evidence: Option<String>,
    #[arg(long = "contract")]
    interface_contract: Option<String>,
}

#[derive(Subcommand)]
enum TaskCmd {
    Create {
        project: String,
        title: String,
        /// code | research | hardware | ml | general
        #[arg(long = "type")]
        task_type: Option<String>,
        #[command(flatten)]
        f: TaskFields,
        #[arg(long)]
        repo: Option<String>,
        /// Existing folder to work in (tasks without repository).
        #[arg(long)]
        workdir: Option<PathBuf>,
        #[arg(long = "depends-on")]
        depends_on: Vec<String>,
        /// Start in `ready` instead of `backlog`.
        #[arg(long)]
        ready: bool,
    },
    List {
        project: String,
        #[arg(long)]
        status: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long, default_value_t = 0)]
        offset: usize,
    },
    /// Full detail of ONE task (reports summarized, no terminal logs).
    Show { id: String },
    Update {
        id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long = "type")]
        task_type: Option<String>,
        #[command(flatten)]
        f: TaskFields,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        workdir: Option<PathBuf>,
        /// Expected version (optimistic concurrency).
        #[arg(long)]
        version: Option<i64>,
    },
    /// Move a task. `done` is only possible via `review approve`.
    Move {
        id: String,
        status: String,
        #[arg(long)]
        reason: Option<String>,
        /// Non-standard transition (user only, needs --reason).
        #[arg(long)]
        force: bool,
        #[arg(long)]
        version: Option<i64>,
    },
    /// Change the queue order of a task inside its lane: front | back | up | down.
    /// Lanes list tasks in this order; the first ones are "next up". Tasks without
    /// dependency between them may run in parallel.
    Order {
        id: String,
        #[arg(value_parser = ["front", "back", "up", "down"])]
        to: String,
    },
    /// Add or remove a dependency.
    Dep {
        #[arg(value_parser = ["add", "remove"])]
        action: String,
        task: String,
        depends_on: String,
    },
    History {
        id: String,
        #[arg(long, default_value_t = 30)]
        limit: i64,
    },
}

#[derive(Subcommand)]
enum ProposalCmd {
    /// Proposals of reports (open ones unless --all). Numbers count from 1 inside a report.
    List {
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        report: Option<String>,
        /// Include proposals you already kept or dismissed.
        #[arg(long)]
        all: bool,
    },
    /// Keep a proposal as an idea: creates one backlog task (needs your confirmation).
    Keep { report: String, number: usize },
    /// Dismiss a proposal (needs your confirmation).
    Dismiss {
        report: String,
        number: usize,
        #[arg(long, default_value = "")]
        note: String,
    },
}

#[derive(Subcommand)]
enum ReportCmd {
    List { task: String },
    Show {
        id: String,
        /// Print the report file exactly as the agent wrote it.
        #[arg(long)]
        raw: bool,
    },
    /// Submit a report yourself (e.g. for work without an agent).
    Submit {
        task: String,
        #[arg(long = "type", default_value = "final")]
        report_type: String,
        #[arg(long)]
        summary: String,
        #[arg(long)]
        change: Vec<String>,
        #[arg(long = "open-item")]
        open_item: Vec<String>,
        #[arg(long = "decision-needed")]
        decision_needed: Vec<String>,
        #[arg(long)]
        risk: Vec<String>,
        /// "command or description::passed|failed|not_run|unknown" (repeatable)
        #[arg(long)]
        test: Vec<String>,
        #[arg(long, default_value = "unknown")]
        architecture_impact: String,
    },
}

#[derive(Subcommand)]
enum RunCmd {
    /// Show permissions, base, branch, warnings and blockers for a start (changes nothing).
    Preview {
        task: String,
        #[command(flatten)]
        o: StartArgs,
    },
    /// Start a run (needs your confirmation; Hermes creates a request instead).
    Start {
        task: String,
        #[command(flatten)]
        o: StartArgs,
        /// Rejected: human confirmation on the controlling terminal is required.
        #[arg(long)]
        yes: bool,
        /// Do not open a terminal window.
        #[arg(long)]
        no_terminal: bool,
    },
    /// Ask for a start; the user approves it in the GUI or with `run approve`.
    Request {
        task: String,
        #[command(flatten)]
        o: StartArgs,
        #[arg(long, default_value = "")]
        note: String,
    },
    Requests {
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        all: bool,
    },
    /// Start the run(s) of start request(s). Several requests are confirmed ONCE on one combined preview.
    Approve {
        #[arg(required = true)]
        request: Vec<String>,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        no_terminal: bool,
    },
    Reject {
        request: String,
        #[arg(long, default_value = "")]
        note: String,
    },
    List {
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        active: bool,
    },
    /// Status of one run (reconciles first).
    Status { id: String },
    /// Open (or focus) a terminal attached to the run; with --print only show the attach command.
    Terminal {
        id: String,
        #[arg(long)]
        print: bool,
    },
    /// Ask the runner to stop the agent (user only).
    Stop { id: String },
    /// Mark an unclear run as interrupted or unknown (user only).
    Mark {
        id: String,
        #[arg(long, value_parser = ["interrupted", "unknown"])]
        status: String,
        #[arg(long)]
        reason: String,
        #[arg(long)]
        force: bool,
    },
    /// Close the (finished) tmux session of a run.
    Close { id: String },
    /// Reports of one run.
    Reports { id: String },
    /// Messages the orchestrator sent to a run, with their delivery state.
    Messages { id: String },
    /// Last lines of the terminal (work details, level C; only on explicit request).
    Peek {
        id: String,
        #[arg(long, default_value_t = 60)]
        lines: u32,
    },
}

#[derive(Args, Clone, Default)]
struct StartArgs {
    /// Base branch or commit for the worktree.
    #[arg(long)]
    base: Option<String>,
    /// Start WITHOUT cage (requires explicit human confirmation).
    #[arg(long)]
    uncaged: bool,
    #[arg(long)]
    model: Option<String>,
    /// Agent program: pi or omp. Default: [run] harness of the configuration (pi until you change it).
    #[arg(long, value_parser = ["pi", "omp"])]
    harness: Option<String>,
    /// Extra read-only path inside the cage.
    #[arg(long = "ro")]
    extra_ro: Vec<PathBuf>,
    /// Extra WRITABLE path inside the cage.
    #[arg(long = "rw")]
    extra_rw: Vec<PathBuf>,
}

#[derive(Subcommand)]
enum ReviewCmd {
    /// Changes, merge state, overlaps, evidence gaps and reports of a task, bound to a final report.
    Show {
        task: String,
        /// Review this final report instead of the latest valid final of the latest run.
        #[arg(long = "final")]
        final_report: Option<String>,
    },
    /// Full diff of a run against its base commit (capped).
    Diff {
        run: String,
        #[arg(long, default_value_t = 200_000)]
        max_bytes: usize,
    },
    /// Move a task to review (needs a structured final report).
    Request {
        task: String,
        #[arg(long)]
        reason: Option<String>,
        #[arg(long)]
        force: bool,
    },
    /// Approve completion (interactive confirmation; no automatic merge).
    Approve {
        task: String,
        #[arg(long, default_value = "")]
        note: String,
        /// Acknowledge listed open evidence issues (recorded in the history).
        #[arg(long)]
        ack_open_issues: bool,
        /// Approve with this final report selected (default: latest valid final of the latest run).
        #[arg(long = "final")]
        final_report: Option<String>,
    },
}

// ------------------------------------------------------------------------ main

struct Ctx {
    board: Board,
    json: bool,
    actor: Actor,
}

fn is_tty() -> bool {
    unsafe { libc::isatty(0) == 1 && libc::isatty(1) == 1 }
}


fn emit(ctx: &Ctx, value: Value, text: impl FnOnce() -> String) {
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&value).unwrap_or_default());
    } else {
        print!("{}", text());
    }
}

fn opt_enum<T>(s: &Option<String>, f: fn(&str) -> AbResult<T>) -> AbResult<Option<T>> {
    s.as_deref().map(f).transpose()
}

fn start_opts(a: &StartArgs) -> StartOpts {
    StartOpts {
        harness: a.harness.as_deref().map(|h| Harness::parse(h).expect("restricted by the argument parser")),
        base_ref: a.base.clone(),
        uncaged: a.uncaged,
        extra_ro: a.extra_ro.clone(),
        extra_rw: a.extra_rw.clone(),
        model: a.model.clone(),
        open_terminal: false,
    }
}

fn abs(p: &std::path::Path) -> String {
    std::fs::canonicalize(p).map(|c| c.display().to_string()).unwrap_or_else(|_| p.display().to_string())
}

fn main() {
    let cli = Cli::parse();
    let json = cli.json;
    let code = match real_main(cli) {
        Ok(()) => 0,
        Err(e) => {
            if json {
                eprintln!("{}", json!({"error": {"kind": e.kind(), "message": e.to_string(), "exit_code": e.exit_code()}}));
            } else {
                eprintln!("error: {e}");
            }
            e.exit_code()
        }
    };
    std::process::exit(code);
}

fn real_main(cli: Cli) -> AbResult<()> {
    if let Cmd::Runner { run_id } = &cli.cmd {
        std::process::exit(agentboard_core::runner::run_runner(run_id));
    }
    if let Cmd::AdvisoryRunner { id } = &cli.cmd {
        std::process::exit(agentboard_core::advisory::run_advisory_runner(id));
    }
    let kind = match cli.actor.as_deref() {
        Some(a) if !a.is_empty() => {
            if !a.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_') || a.len() > 20 {
                return Err(AbError::Invalid("invalid --actor".into()));
            }
            a.to_string()
        }
        _ => if is_tty() { "user".into() } else { "script".into() },
    };
    let board = Board::open_default()?;
    let ctx = Ctx { board, json: cli.json, actor: Actor { kind, via: "cli".into() } };
    match cli.cmd {
        Cmd::Project(c) => project(&ctx, c),
        Cmd::Decision(c) => decision(&ctx, c),
        Cmd::Task(c) => task(&ctx, c),
        Cmd::Overview { project, page, page_size } => {
            let _ = ctx.board.reconcile();
            let o = overview::project_overview(&ctx.board, &project, page, page_size)?;
            emit(&ctx, serde_json::to_value(&o)?, || overview::render_overview(&o));
            Ok(())
        }
        Cmd::Report(c) => report(&ctx, c),
        Cmd::Proposal(c) => proposal(&ctx, c),
        Cmd::NeedsYou { project } => {
            let _ = ctx.board.reconcile();
            let items = agentboard_core::needsyou::needs_you(&ctx.board, project.as_deref())?;
            emit(&ctx, json!({"items": items}), || render::needs_you(&items));
            Ok(())
        }
        Cmd::Run(c) => run(&ctx, c),
        Cmd::Review(c) => review_cmd(&ctx, c),
        Cmd::Hermes { project, task, print_prompt } => {
            use agentboard_core::hermes::{build_prompt, launch, HermesMode};
            let mode = match (project, task) {
                (_, Some(t)) => HermesMode::Task(t),
                (Some(p), None) => HermesMode::Project(p),
                (None, None) => HermesMode::NewProject,
            };
            if print_prompt {
                let t = build_prompt(&ctx.board, &mode)?;
                emit(&ctx, json!({"prompt": t}), || t.clone());
            } else {
                let m = launch(&ctx.board, &mode)?;
                emit(&ctx, json!({"message": m}), || format!("{m}\n"));
            }
            Ok(())
        }
        Cmd::Orchestrator(c) => orchestrator(&ctx, c),
        Cmd::Challenge { subject, claim, model, no_terminal } => {
            let b = &ctx.board;
            let c = b.create_challenge(&ctx.actor, None, &subject, &claim)?;
            let a = start_challenge_interactive(&ctx, &c.id, model.as_deref(), true)?;
            advisory_started(&ctx, &a, !no_terminal)
        }
        Cmd::Challenges(c) => challenges(&ctx, c),
        Cmd::CageInspect { run, canary } => {
            let t = ctx.board.cage_inspect(&run, &canary)?;
            emit(&ctx, json!({"run": run, "inspection": t}), || t.clone() + "\n");
            Ok(())
        }
        Cmd::Reconcile => {
            let ch = ctx.board.reconcile()?;
            emit(&ctx, json!({"changes": ch}), || if ch.is_empty() { "no changes\n".into() } else { ch.join("\n") + "\n" });
            Ok(())
        }
        Cmd::Doctor => {
            let checks = agentboard_core::doctor::run_checks(&ctx.board.cfg);
            let fails = checks.iter().filter(|c| c.status == "fail").count();
            emit(&ctx, serde_json::to_value(&checks)?, || render::checks(&checks));
            if fails > 0 {
                return Err(AbError::Environment(format!("{fails} check(s) failed")));
            }
            Ok(())
        }
        Cmd::Export { project, dir } => {
            let (j, m) = agentboard_core::export::write_export(&ctx.board, &project, dir.as_deref())?;
            ctx.board_log(&project, "export.written", &format!("{} , {}", j.display(), m.display()))?;
            emit(&ctx, json!({"json": j, "markdown": m}), || format!("wrote {}\nwrote {}\n", j.display(), m.display()));
            Ok(())
        }
        Cmd::Backup { dest } => {
            let p = agentboard_core::export::backup_database(&ctx.board, dest.as_deref())?;
            emit(&ctx, json!({"backup": p}), || format!("backup written to {}\n", p.display()));
            Ok(())
        }
        Cmd::Config => {
            let cfg = &ctx.board.cfg;
            let v = json!({
                "config_file": cfg.source,
                "data_dir": cfg.data_dir(), "database": cfg.db_path(), "runs_dir": cfg.runs_dir(),
                "worktree_root": cfg.worktree_root(), "exports_dir": cfg.exports_dir(), "projects_dir": cfg.projects_root(),
                "effective_config_toml": cfg.to_toml(),
            });
            emit(&ctx, v, || format!("config file:   {}\ndata dir:      {}\ndatabase:      {}\nworktrees:     {}\nexports:       {}\nnew projects:  {}\n\n{}", cfg.source.as_ref().map(|p| p.display().to_string()).unwrap_or_default(), cfg.data_dir().display(), cfg.db_path().display(), cfg.worktree_root().display(), cfg.exports_dir().display(), cfg.projects_root().display(), cfg.to_toml()));
            Ok(())
        }
        Cmd::Log { project, task, run, limit, offset } => {
            let ev = ctx.board.list_events(project.as_deref(), task.as_deref(), run.as_deref(), limit.clamp(1, 500), offset)?;
            emit(&ctx, serde_json::to_value(&ev)?, || render::events(&ev));
            Ok(())
        }
        Cmd::Runner { .. } | Cmd::AdvisoryRunner { .. } => unreachable!(),
    }
}

impl Ctx {
    fn board_log(&self, project: &str, kind: &str, msg: &str) -> AbResult<()> {
        agentboard_core::board::log_event(&self.board.conn, &self.actor.label(), Some(project), None, None, kind, msg, json!({}))
    }
}

fn project(ctx: &Ctx, c: ProjectCmd) -> AbResult<()> {
    let b = &ctx.board;
    match c {
        ProjectCmd::List => {
            let ps = b.list_projects()?;
            emit(ctx, serde_json::to_value(&ps)?, || render::projects(b, &ps));
        }
        ProjectCmd::Show { id } => {
            let p = b.get_project(&id)?;
            let repos = b.list_repositories(&id)?;
            let folders = b.list_work_folders(&id)?;
            let decisions = b.list_decisions(&id, None)?;
            emit(ctx, json!({"project": p, "repositories": repos, "work_folders": folders, "decisions": decisions}), || render::project(&p, &repos, &folders, &decisions));
        }
        ProjectCmd::Create { name, description, goal } => {
            let p = b.create_project(&ctx.actor, &name, &description, &goal)?;
            emit(ctx, serde_json::to_value(&p)?, || format!("created project {} [{}]\n", p.name, p.id));
        }
        ProjectCmd::Update { id, name, description, goal, architecture, version } => {
            let p = b.update_project(&ctx.actor, &id, &ProjectUpdate { name, description, goal, architecture }, version)?;
            emit(ctx, serde_json::to_value(&p)?, || format!("updated project {} (version {})\n", p.id, p.version));
        }
        ProjectCmd::AddRepo { project, path, label, base } => {
            let path = abs(&path);
            let confirmation = b.confirmation_preview("project.register_repo", &project, json!({"path": path, "label": label, "default_base": base}))?.confirm_tty()?;
            let r = b.add_repository(&ctx.actor, &project, &path, &label, base.as_deref(), Some(confirmation))?;
            emit(ctx, serde_json::to_value(&r)?, || format!("registered repository {} [{}] (not modified)\n", r.path, r.id));
        }
        ProjectCmd::AddFolder { project, path, label } => {
            let path = abs(&path);
            let confirmation = b.confirmation_preview("project.register_folder", &project, json!({"path": path, "label": label}))?.confirm_tty()?;
            let f = b.add_work_folder(&ctx.actor, &project, &path, &label, Some(confirmation))?;
            emit(ctx, serde_json::to_value(&f)?, || format!("registered folder {}\n", f.path));
        }
    }
    Ok(())
}

fn decision(ctx: &Ctx, c: DecisionCmd) -> AbResult<()> {
    let b = &ctx.board;
    match c {
        DecisionCmd::Add { project, title, body, task, outcome } => {
            let confirmation = if outcome.is_some() {
                Some(b.confirmation_preview("decision.add", &project, json!({"task_id": task, "title": title, "body": body, "outcome": outcome}))?.confirm_tty()?)
            } else { None };
            let d = b.add_decision(&ctx.actor, &project, task.as_deref(), &title, &body, outcome.as_deref(), confirmation)?;
            emit(ctx, serde_json::to_value(&d)?, || format!("{} decision {} [{}]\n", d.status, d.title, d.id));
        }
        DecisionCmd::List { project, open } => {
            let v = b.list_decisions(&project, if open { Some(DecisionStatus::Open) } else { None })?;
            emit(ctx, serde_json::to_value(&v)?, || render::decisions(&v));
        }
        DecisionCmd::Decide { id, outcome } => {
            let confirmation = b.confirmation_preview("decision.decide", &id, json!({"outcome": outcome}))?.confirm_tty()?;
            let d = b.decide(&ctx.actor, &id, &outcome, Some(confirmation))?;
            emit(ctx, serde_json::to_value(&d)?, || format!("decided {} [{}]\n", d.title, d.id));
        }
        DecisionCmd::Supersede { id, note } => {
            let confirmation = b.confirmation_preview("decision.supersede", &id, json!({"note": note}))?.confirm_tty()?;
            let d = b.supersede_decision(&ctx.actor, &id, &note, Some(confirmation))?;
            emit(ctx, serde_json::to_value(&d)?, || format!("superseded {}\n", d.id));
        }
    }
    Ok(())
}

fn task(ctx: &Ctx, c: TaskCmd) -> AbResult<()> {
    let b = &ctx.board;
    match c {
        TaskCmd::Create { project, title, task_type, f, repo, workdir, depends_on, ready } => {
            let t = b.create_task(&ctx.actor, &NewTask {
                project_id: project,
                title,
                task_type: opt_enum(&task_type, TaskType::parse)?,
                description: f.description.unwrap_or_default(),
                goal: f.goal.unwrap_or_default(),
                inputs: f.inputs.unwrap_or_default(),
                constraints: f.constraints.unwrap_or_default(),
                acceptance_criteria: f.acceptance_criteria.unwrap_or_default(),
                required_evidence: f.required_evidence.unwrap_or_default(),
                interface_contract: f.interface_contract.unwrap_or_default(),
                status: Some(if ready { TaskStatus::Ready } else { TaskStatus::Backlog }),
                repository_id: repo,
                workdir: workdir.map(|p| abs(&p)),
                dependencies: depends_on,
            })?;
            emit(ctx, serde_json::to_value(&t)?, || format!("created task {} [{}] ({}, {})\n", t.title, t.id, t.task_type, t.status));
        }
        TaskCmd::List { project, status, limit, offset } => {
            let _ = b.reconcile();
            let st = opt_enum(&status, TaskStatus::parse)?;
            let all = b.list_tasks(&project, st)?;
            let total = all.len();
            let page: Vec<Task> = all.into_iter().skip(offset).take(limit.clamp(1, 200)).collect();
            emit(ctx, json!({"total": total, "offset": offset, "tasks": page}), || render::tasks(&page, total, offset));
        }
        TaskCmd::Show { id } => {
            let _ = b.reconcile();
            let t = b.get_task(&id)?;
            let runs = b.list_runs_for_task(&id)?;
            for r in &runs {
                let _ = b.ingest_run_output(r);
            }
            let runs = b.list_runs_for_task(&id)?;
            let reports = b.list_reports(&id)?;
            let issues = if t.status == TaskStatus::Done { vec![] } else { b.evidence_issues(&t)? };
            let rs = overview::report_state(b, &t, &runs)?;
            let integration = review::integration_note(b, &t);
            let decisions: Vec<Decision> = b.list_decisions(&t.project_id, None)?.into_iter().filter(|d| d.task_id.as_deref() == Some(&id)).collect();
            let notes = b.list_task_notes(&id)?;
            let mut messages = vec![];
            for r in &runs {
                messages.extend(b.list_run_messages(&r.id)?);
            }
            emit(ctx, json!({"task": t, "report_state": rs, "runs": runs, "reports": reports, "evidence_issues": issues, "integration": integration, "decisions": decisions, "notes": notes, "messages": messages}), || render::task_detail(&t, rs, &runs, &reports, &issues, integration.as_deref(), &decisions) + &render::messages(&messages) + &render::notes(&notes));
        }
        TaskCmd::Update { id, title, task_type, f, repo, workdir, version } => {
            let t = b.update_task(&ctx.actor, &id, &TaskUpdate {
                title,
                task_type: opt_enum(&task_type, TaskType::parse)?,
                description: f.description,
                goal: f.goal,
                inputs: f.inputs,
                constraints: f.constraints,
                acceptance_criteria: f.acceptance_criteria,
                required_evidence: f.required_evidence,
                interface_contract: f.interface_contract,
                repository_id: repo.map(|r| if r.is_empty() { None } else { Some(r) }),
                workdir: workdir.map(|p| if p.as_os_str().is_empty() { None } else { Some(abs(&p)) }),
            }, version)?;
            emit(ctx, serde_json::to_value(&t)?, || format!("updated task {} (version {})\n", t.id, t.version));
        }
        TaskCmd::Move { id, status, reason, force, version } => {
            let to = TaskStatus::parse(&status)?;
            let opts = MoveOpts { reason, force, expected_version: version };
            let confirmation = if force {
                Some(b.confirmation_preview("task.move", &id, json!({"to": to.as_str(), "reason": opts.reason, "force": opts.force, "expected_version": opts.expected_version}))?.confirm_tty()?)
            } else { None };
            let o = b.move_task(&ctx.actor, &id, to, &opts, confirmation)?;
            emit(ctx, serde_json::to_value(&o)?, || format!("task {} moved {} -> {}\n{}", o.task.id, o.from, o.task.status, o.warnings.iter().map(|w| format!("warning: {w}\n")).collect::<String>()));
        }
        TaskCmd::Order { id, to } => {
            let t = b.reorder_task(&ctx.actor, &id, QueueMove::parse(&to)?)?;
            emit(ctx, serde_json::to_value(&t)?, || format!("task {} queue order: {to} (position {})\n", t.id, t.position));
        }
        TaskCmd::Dep { action, task, depends_on } => {
            let t = if action == "add" { b.add_dependency(&ctx.actor, &task, &depends_on)? } else { b.remove_dependency(&ctx.actor, &task, &depends_on)? };
            emit(ctx, serde_json::to_value(&t)?, || format!("task {} depends on: {}\n", t.id, if t.dependencies.is_empty() { "-".into() } else { t.dependencies.join(", ") }));
        }
        TaskCmd::History { id, limit } => {
            let ev = b.list_events(None, Some(&id), None, limit.clamp(1, 500), 0)?;
            emit(ctx, serde_json::to_value(&ev)?, || render::events(&ev));
        }
    }
    Ok(())
}

fn report(ctx: &Ctx, c: ReportCmd) -> AbResult<()> {
    let b = &ctx.board;
    match c {
        ReportCmd::List { task } => {
            for r in b.list_runs_for_task(&task)? {
                let _ = b.ingest_run_output(&r);
            }
            let v = b.list_reports(&task)?;
            emit(ctx, serde_json::to_value(&v)?, || render::reports(&v, false));
        }
        ReportCmd::Show { id, raw: true } => {
            let r = b.get_report(&id)?;
            let raw = b.report_raw(&id)?;
            emit(ctx, json!({"id": r.id, "raw": raw}), || raw.clone().unwrap_or_else(|| "(no raw text: stored by a build before report schema v2, or written by the user)".into()) + "\n");
        }
        ReportCmd::Show { id, raw: false } => {
            let r = b.get_report(&id)?;
            emit(ctx, serde_json::to_value(&r)?, || render::reports(&[r.clone()], true));
        }
        ReportCmd::Submit { task, report_type, summary, change, open_item, decision_needed, risk, test, architecture_impact } => {
            let mut tests = vec![];
            for t in test {
                let (desc, res) = t.rsplit_once("::").ok_or_else(|| AbError::Invalid(format!("--test '{t}': expected 'description::result'")))?;
                tests.push(TestEntry { command_or_description: desc.to_string(), result: TestResult::parse(res)?, evidence_reference: None });
            }
            let body = ReportBody { report_type: ReportType::parse(&report_type)?, summary, changes: change, open_items: open_item, decisions_needed: decision_needed, tests, risks: risk, architecture_impact, timestamp: None, schema_version: 1, proposals: vec![] };
            let confirmation = b.confirmation_preview("report.submit", &task, json!({"body": body}))?.confirm_tty()?;
            let r = b.submit_user_report(&ctx.actor, &task, &body, Some(confirmation))?;
            emit(ctx, serde_json::to_value(&r)?, || format!("report {} stored for task {}\n", r.id, r.task_id));
        }
    }
    Ok(())
}


fn proposal(ctx: &Ctx, c: ProposalCmd) -> AbResult<()> {
    let b = &ctx.board;
    match c {
        ProposalCmd::List { project, task, report, all } => {
            let v = b.list_proposals(project.as_deref(), task.as_deref(), report.as_deref(), !all)?;
            emit(ctx, serde_json::to_value(&v)?, || render::proposals(&v));
        }
        ProposalCmd::Keep { report, number } => {
            let confirmation = b.confirmation_preview("proposal.keep", &report, json!({"index": number}))?.confirm_tty()?;
            let t = b.keep_proposal(&ctx.actor, &report, number, Some(confirmation))?;
            emit(ctx, serde_json::to_value(&t)?, || format!("proposal {number} of {report} kept as idea: task {} (backlog)\n", t.id));
        }
        ProposalCmd::Dismiss { report, number, note } => {
            let confirmation = b.confirmation_preview("proposal.dismiss", &report, json!({"index": number, "note": note}))?.confirm_tty()?;
            b.dismiss_proposal(&ctx.actor, &report, number, &note, Some(confirmation))?;
            emit(ctx, json!({"report": report, "number": number, "decision": "dismissed"}), || format!("proposal {number} of {report} dismissed\n"));
        }
    }
    Ok(())
}

fn run(ctx: &Ctx, c: RunCmd) -> AbResult<()> {
    let b = &ctx.board;
    match c {
        RunCmd::Preview { task, o } => {
            let p = b.start_preview(&task, &start_opts(&o))?;
            emit(ctx, serde_json::to_value(&p)?, || render::preview(&p));
        }
        RunCmd::Start { task, o, yes, no_terminal } => {
            if yes {
                return Err(AbError::ApprovalRequired("--yes cannot replace human confirmation".into()));
            }
            let opts = start_opts(&o);
            if !ctx.actor.is_user() && std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty").is_err() {
                let p = b.start_preview(&task, &opts)?;
                if !ctx.json {
                    print!("{}", render::preview(&p));
                }
                if !p.blockers.is_empty() {
                    return Err(AbError::Conflict(format!("cannot start: {}", p.blockers.join("; "))));
                }
                let req = b.create_start_request(&ctx.actor, &task, serde_json::to_value(&opts)?, "requested via CLI")?;
                emit(ctx, json!({"status": "approval_required", "request_id": req.id, "message": "start request created; the user must approve it in the GUI or with `agentboard run approve`"}), || format!("start request {} created; waiting for the user's approval (GUI or `agentboard run approve {}`)\n", req.id, req.id));
                return Err(AbError::ApprovalRequired(format!("start request {} is pending", req.id)));
            }
            let confirmation = b.confirmation_preview("run.start", &task, json!({"opts": opts, "request_id": null}))?.confirm_tty()?;
            let r = b.start_run(&ctx.actor, &task, &opts, Some(confirmation), None)?;
            started(ctx, &r, !no_terminal)?;
        }
        RunCmd::Request { task, o, note } => {
            let opts = start_opts(&o);
            let req = b.create_start_request(&ctx.actor, &task, serde_json::to_value(&opts)?, &note)?;
            emit(ctx, serde_json::to_value(&req)?, || format!("start request {} created for task {}\n", req.id, req.task_id));
        }
        RunCmd::Requests { project, all } => {
            let v = b.list_start_requests(project.as_deref(), !all)?;
            emit(ctx, serde_json::to_value(&v)?, || render::requests(&v));
        }
        RunCmd::Approve { request, yes, no_terminal } => {
            if yes {
                return Err(AbError::ApprovalRequired("--yes cannot replace human confirmation".into()));
            }
            if request.len() > 1 {
                return approve_many(ctx, &request, !no_terminal);
            }
            let request = request[0].clone();
            let req = b.get_start_request(&request)?;
            let opts: StartOpts = serde_json::from_value(req.options.clone()).map_err(|e| AbError::Invalid(format!("stored options: {e}")))?;
            let confirmation = b.confirmation_preview("run.start", &req.task_id, json!({"opts": opts, "request_id": request}))?.confirm_tty()?;
            let r = b.start_run(&ctx.actor, &req.task_id, &opts, Some(confirmation), Some(&request))?;
            started(ctx, &r, !no_terminal)?;
        }
        RunCmd::Reject { request, note } => {
            let confirmation = b.confirmation_preview("request.close", &request, json!({"status": "rejected", "run_id": null, "note": note}))?.confirm_tty()?;
            b.close_start_request(&ctx.actor, &request, "rejected", None, &note, Some(confirmation))?;
            emit(ctx, json!({"request": request, "status": "rejected"}), || format!("rejected {request}\n"));
        }
        RunCmd::List { project, task, active } => {
            let _ = b.reconcile();
            let v = match task {
                Some(t) => b.list_runs_for_task(&t)?,
                None => b.list_runs(project.as_deref(), active)?,
            };
            emit(ctx, serde_json::to_value(&v)?, || render::runs(&v));
        }
        RunCmd::Status { id } => {
            let _ = b.reconcile();
            let r = b.get_run(&id)?;
            let _ = b.ingest_run_output(&r);
            let r = b.get_run(&id)?;
            let reports = b.list_reports_for_run(&id)?;
            let has_final = reports.iter().any(|x| x.valid && x.body.as_ref().map(|y| y.report_type == ReportType::Final).unwrap_or(false));
            let session = agentboard_core::tmux::has_session(&b.cfg, &r.tmux_session);
            let messages = b.list_run_messages(&id)?;
            emit(ctx, json!({"run": r, "tmux_session_exists": session, "final_report": if has_final {"received"} else if r.status.is_active() {"pending"} else {"missing"}, "reports": reports.len(), "messages": messages}), || render::run_detail(&r, session, has_final, reports.len()) + &render::messages(&messages));
        }
        RunCmd::Terminal { id, print } => {
            if print {
                let argv = b.attach_hint(&id)?;
                emit(ctx, json!({"attach_command": argv}), || argv.join(" ") + "\n");
            } else {
                let o = b.open_run_terminal(&id)?;
                emit(ctx, serde_json::to_value(&o)?, || format!("{o:?}\n"));
            }
        }
        RunCmd::Stop { id } => {
            let confirmation = b.confirmation_preview("run.stop", &id, json!({}))?.confirm_tty()?;
            let m = b.stop_run(&ctx.actor, &id, Some(confirmation))?;
            emit(ctx, json!({"message": m}), || format!("{m}\n"));
        }
        RunCmd::Mark { id, status, reason, force } => {
            let status = RunStatus::parse(&status)?;
            let confirmation = b.confirmation_preview("run.mark", &id, json!({"status": status.as_str(), "reason": reason, "force": force}))?.confirm_tty()?;
            let r = b.mark_run(&ctx.actor, &id, status, &reason, force, Some(confirmation))?;
            emit(ctx, serde_json::to_value(&r)?, || format!("run {} marked {}\n", r.id, r.status));
        }
        RunCmd::Close { id } => {
            let confirmation = b.confirmation_preview("run.close_session", &id, json!({}))?.confirm_tty()?;
            b.close_session(&ctx.actor, &id, Some(confirmation))?;
            emit(ctx, json!({"closed": id}), || format!("closed tmux session of {id}\n"));
        }
        RunCmd::Reports { id } => {
            let r = b.get_run(&id)?;
            let _ = b.ingest_run_output(&r);
            let v = b.list_reports_for_run(&id)?;
            emit(ctx, serde_json::to_value(&v)?, || render::reports(&v, false));
        }
        RunCmd::Messages { id } => {
            let r = b.get_run(&id)?;
            let _ = b.ingest_run_output(&r);
            let v = b.list_run_messages(&id)?;
            emit(ctx, serde_json::to_value(&v)?, || render::messages(&v));
        }
        RunCmd::Peek { id, lines } => {
            let r = b.get_run(&id)?;
            let t = agentboard_core::tmux::capture(&b.cfg, &r.tmux_session, lines)?;
            emit(ctx, json!({"run": id, "lines": lines, "terminal": t}), || t + "\n");
        }
    }
    Ok(())
}

fn started(ctx: &Ctx, r: &Run, open_terminal: bool) -> AbResult<()> {
    let mut term = None;
    if open_terminal && std::env::var_os("DISPLAY").is_some() {
        // give the runner a moment to create the session window
        std::thread::sleep(std::time::Duration::from_millis(400));
        match ctx.board.open_run_terminal(&r.id) {
            Ok(o) => term = Some(format!("{o:?}")),
            Err(e) => term = Some(format!("terminal not opened: {e}")),
        }
    }
    emit(ctx, json!({"run": r, "terminal": term}), || format!("started run {} (tmux session {}){}\nattach later: agentboard run terminal {}\n", r.id, r.tmux_session, term.map(|t| format!("\n{t}")).unwrap_or_default(), r.id));
    Ok(())
}

fn review_cmd(ctx: &Ctx, c: ReviewCmd) -> AbResult<()> {
    let b = &ctx.board;
    match c {
        ReviewCmd::Show { task, final_report } => {
            let _ = b.reconcile();
            let info = review::review_info_for(b, &task, final_report.as_deref())?;
            emit(ctx, serde_json::to_value(&info)?, || render::review(&info));
        }
        ReviewCmd::Diff { run, max_bytes } => {
            let (d, truncated) = review::run_diff(b, &run, max_bytes.clamp(1000, 5_000_000))?;
            emit(ctx, json!({"run": run, "truncated": truncated, "diff": d}), || format!("{d}{}", if truncated { "\n[diff truncated]\n" } else { "" }));
        }
        ReviewCmd::Request { task, reason, force } => {
            let opts = MoveOpts { reason, force, expected_version: None };
            let confirmation = if force {
                Some(b.confirmation_preview("task.move", &task, json!({"to": TaskStatus::Review.as_str(), "reason": opts.reason, "force": opts.force, "expected_version": opts.expected_version}))?.confirm_tty()?)
            } else { None };
            let o = b.move_task(&ctx.actor, &task, TaskStatus::Review, &opts, confirmation)?;
            emit(ctx, serde_json::to_value(&o)?, || format!("task {} is now in review (not done; needs your approval)\n{}", o.task.id, o.warnings.iter().map(|w| format!("gap: {w}\n")).collect::<String>()));
        }
        ReviewCmd::Approve { task, note, ack_open_issues, final_report } => {
            let confirmation = b.confirmation_preview("task.approve_done", &task, Board::approve_details(&note, ack_open_issues, final_report.as_deref()))?.confirm_tty()?;
            let o = b.approve_done_selected(&ctx.actor, &task, &note, ack_open_issues, final_report.as_deref(), Some(confirmation))?;
            emit(ctx, serde_json::to_value(&o)?, || format!("task {} approved as done by you\n{}", o.task.id, o.warnings.iter().map(|w| format!("note: {w}\n")).collect::<String>()));
        }
    }
    Ok(())
}

/// Several start requests, one combined preview, one confirmation.
fn approve_many(ctx: &Ctx, requests: &[String], open_terminal: bool) -> AbResult<()> {
    use agentboard_core::runs::{batch_details, BatchItem};
    let b = &ctx.board;
    let mut items = vec![];
    for id in requests {
        let req = b.get_start_request(id)?;
        let opts: StartOpts = serde_json::from_value(req.options.clone()).map_err(|e| AbError::Invalid(format!("stored options of {id}: {e}")))?;
        items.push(BatchItem { task_id: req.task_id, request_id: Some(id.clone()), opts });
    }
    let confirmation = b.confirmation_preview("run.start_batch", "batch", batch_details(&items))?.confirm_tty()?;
    let outcomes = b.start_runs_batch(&ctx.actor, &items, Some(confirmation))?;
    let mut terminals = vec![];
    if open_terminal && std::env::var_os("DISPLAY").is_some() {
        std::thread::sleep(std::time::Duration::from_millis(400));
        for o in outcomes.iter().filter(|o| o.run.is_ok()) {
            terminals.push(match b.open_run_terminal(&o.run_id) { Ok(t) => format!("{t:?}"), Err(e) => format!("terminal not opened: {e}") });
        }
    }
    let value: Vec<Value> = outcomes.iter().map(|o| match &o.run {
        Ok(r) => json!({"task": o.task_id, "request": o.request_id, "run": r.id, "status": r.status}),
        Err(e) => json!({"task": o.task_id, "request": o.request_id, "run": o.run_id, "status": "failed", "error": e}),
    }).collect();
    emit(ctx, json!({"runs": value, "terminals": terminals}), || {
        let mut s = format!("{} runs confirmed together\n", outcomes.len());
        for o in &outcomes {
            match &o.run {
                Ok(r) => s.push_str(&format!("started run {} for task {} (attach: agentboard run terminal {})\n", r.id, o.task_id, r.id)),
                Err(e) => s.push_str(&format!("run {} for task {} could not be launched and is marked failed: {e}\n", o.run_id, o.task_id)),
            }
        }
        s
    });
    let failed = outcomes.iter().filter(|o| o.run.is_err()).count();
    if failed > 0 {
        return Err(AbError::Environment(format!("{failed} of {} confirmed runs could not be launched (marked failed; the others started)", outcomes.len())));
    }
    Ok(())
}

fn advisory_started(ctx: &Ctx, a: &AdvisoryRun, open_terminal: bool) -> AbResult<()> {
    let mut term = None;
    if open_terminal && std::env::var_os("DISPLAY").is_some() {
        std::thread::sleep(std::time::Duration::from_millis(400));
        term = Some(match ctx.board.open_advisory_terminal(&a.id) { Ok(o) => format!("{o:?}"), Err(e) => format!("terminal not opened: {e}") });
    }
    emit(ctx, json!({"session": a, "terminal": term}), || format!("{} session {} [{}] (tmux {})\n{}attach later: {}\n", a.kind, a.id, a.status, a.tmux_session, term.map(|t| format!("{t}\n")).unwrap_or_default(), ctx.board.advisory_attach_hint(&a.id).map(|v| v.join(" ")).unwrap_or_default()));
    Ok(())
}

fn orchestrator(ctx: &Ctx, c: OrchestratorCmd) -> AbResult<()> {
    let b = &ctx.board;
    match c {
        OrchestratorCmd::Open { project, model, no_terminal } => {
            let _ = b.reconcile_advisory();
            let confirmation = match b.live_orchestrator(&project)? {
                Some(live) if agentboard_core::tmux::has_session(&b.cfg, &live.tmux_session) => None,
                _ => Some(b.confirmation_preview("orchestrator.open", &project, json!({"model": model}))?.confirm_tty()?),
            };
            let o = b.open_orchestrator(&ctx.actor, &project, model.as_deref(), confirmation)?;
            if o.attached && !ctx.json {
                println!("the orchestrator of this project is already open: attaching to it");
            }
            advisory_started(ctx, &o.run, !no_terminal)
        }
        OrchestratorCmd::New { name, model, no_terminal } => {
            let p = b.create_project(&ctx.actor, &name, "", "")?;
            let confirmation = b.confirmation_preview("orchestrator.open", &p.id, json!({"model": model}))?.confirm_tty()?;
            let o = b.open_orchestrator(&ctx.actor, &p.id, model.as_deref(), Some(confirmation))?;
            advisory_started(ctx, &o.run, !no_terminal)
        }
        OrchestratorCmd::List { project } => {
            let v = b.list_advisory(project.as_deref(), Some(AdvisoryKind::Orchestrator))?;
            emit(ctx, serde_json::to_value(&v)?, || render::advisory(&v));
            Ok(())
        }
    }
}

/// Confirm and start a requested Challenge on the controlling terminal. A refusal rejects the request.
fn start_challenge_interactive(ctx: &Ctx, id: &str, model: Option<&str>, reject_if_not_confirmed: bool) -> AbResult<AdvisoryRun> {
    let b = &ctx.board;
    let a = b.get_advisory(id)?;
    let confirmation = b.confirmation_preview("challenge.start", &a.project_id, Board::challenge_start_details(&a, model)).and_then(|p| p.confirm_tty());
    let confirmation = match confirmation {
        Ok(c) => c,
        Err(e) => {
            if reject_if_not_confirmed {
                let _ = b.reject_challenge(&ctx.actor, id, "not confirmed when it was created");
            }
            return Err(e);
        }
    };
    b.start_challenge(&ctx.actor, id, model, Some(confirmation))
}

fn challenges(ctx: &Ctx, c: ChallengesCmd) -> AbResult<()> {
    let b = &ctx.board;
    match c {
        ChallengesCmd::List { project, pending } => {
            let _ = b.reconcile_advisory();
            let v: Vec<AdvisoryRun> = b.list_advisory(project.as_deref(), Some(AdvisoryKind::Challenge))?.into_iter().filter(|a| !pending || a.status == AdvisoryStatus::Requested).collect();
            emit(ctx, serde_json::to_value(&v)?, || render::advisory(&v));
        }
        ChallengesCmd::Approve { id, model, no_terminal } => {
            let a = start_challenge_interactive(ctx, &id, model.as_deref(), false)?;
            return advisory_started(ctx, &a, !no_terminal);
        }
        ChallengesCmd::Reject { id, note } => {
            b.reject_challenge(&ctx.actor, &id, &note)?;
            emit(ctx, json!({"challenge": id, "status": "rejected"}), || format!("rejected {id}\n"));
        }
        ChallengesCmd::Show { id } => {
            let a = b.get_advisory(&id)?;
            let notes = match &a.task_id { Some(t) => b.list_task_notes(t)?.into_iter().filter(|n| n.source_id.as_deref().is_some_and(|s| s.starts_with(&format!("{id}/")))).collect(), None => vec![] };
            emit(ctx, json!({"challenge": a, "notes": notes}), || render::advisory(std::slice::from_ref(&a)) + &render::notes(&notes));
        }
    }
    Ok(())
}
