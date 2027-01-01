//! `agentboard` — CLI over the same core library and database as the GUI.
//!
//! Exit codes: 0 ok · 1 other error · 2 invalid input · 3 not found · 4 conflict /
//! not allowed in current state · 5 approval required · 6 environment problem ·
//! 7 database error · 8 I/O error.

mod blocks;
mod compass;
mod connect;
mod hook;
mod knowledge;
mod mcp;
mod render;

use agentboard_core::board::{MoveOpts, NewTask, ProjectUpdate, TaskUpdate};
use agentboard_core::model::*;
use agentboard_core::runs::StartOpts;
use agentboard_core::{overview, review, AbError, AbResult, Board};
use clap::{Args, Parser, Subcommand};
use serde_json::{json, Value};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "agentboard", version, about = "Local Kanban board for omp coding agents (CLI)")]
struct Cli {
    /// Machine-readable JSON output.
    #[arg(long, global = true)]
    json: bool,
    /// Who is acting: user | orchestrator | agent | script. Default: `user` in an
    /// interactive terminal, `script` otherwise. Only `user` decides, starts, forces, registers paths and
    /// approves completion; there is no prompt for it (the label is not protection against another
    /// process of your own login, see docs/security.md). (Env: AGENTBOARD_ACTOR)
    #[arg(long, global = true, env = "AGENTBOARD_ACTOR")]
    actor: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Serve one project over MCP stdio, read-only unless --allow-proposals is set. Without --project it
    /// is the project of the folder the server starts in.
    Mcp(mcp::Options),
    /// Give every session of an agent program the compass brief (your command). Shows the change; --yes makes it.
    Connect(connect::Options),
    /// Called by agent programs, see `connect`. Prints the brief of the current folder's project or nothing.
    #[command(subcommand)]
    Hook(hook::HookCmd),
    /// Projects: list, show, create, update, register repos/folders.
    #[command(subcommand)]
    Project(ProjectCmd),
    /// The compass: goal, settled, rejected and next points of a project, on one page for every agent.
    #[command(subcommand)]
    Compass(compass::CompassCmd),
    /// Blocks: a direction split into parts with several options each, to pick and combine.
    #[command(subcommand)]
    Block(blocks::BlockCmd),
    /// Project knowledge: evidence, proposals, links and agent context.
    #[command(subcommand)]
    Knowledge(knowledge::KnowledgeCmd),
    /// Decisions of a project.
    #[command(subcommand)]
    Decision(DecisionCmd),
    /// Tasks (cards).
    #[command(subcommand)]
    Task(TaskCmd),
    /// Compact, paginated project overview (what the orchestrator reads).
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
    /// What changed since you last looked (raw events by project, actor and kind). Without --since it uses
    /// the time you last opened the project (`overview`, `task list`) and then moves that time forward.
    Changes {
        project: Option<String>,
        /// An RFC 3339 time, a date (UTC) or an age like 30m, 2h, 3d.
        #[arg(long)]
        since: Option<String>,
    },
    /// Mark what agents created or changed as seen (all projects, or one).
    Seen { project: Option<String> },
    /// Agent runs (omp in tmux).
    #[command(subcommand)]
    Run(RunCmd),
    /// Review: diff/test information, request review, approve completion.
    #[command(subcommand)]
    Review(ReviewCmd),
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
    /// Check the environment (git, tmux, bwrap, omp, terminal, ...). Read-only.
    Doctor,
    /// The private GitHub copy of your projects (switch off: AGENTBOARD_GITHUB=off).
    #[command(subcommand)]
    Github(GithubCmd),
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
    /// Capacity display, read only: the provider's 5-hour and 7-day windows (`omp usage`, cached about a
    /// minute, `unknown` with the reason when it fails), and token totals per project from the runs'
    /// session logs, with a cost estimate only when `[prices.<model>]` is configured. Never limits anything.
    Usage {
        /// Only this project's totals.
        project: Option<String>,
        /// Call `omp usage` again even if a cached answer is fresh.
        #[arg(long)]
        refresh: bool,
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
    /// Open the orchestrator of a project: attach to the live session, or start it or continue it. A first
    /// open sends it the current board state, a resumed session only what changed since its last open.
    Open {
        project: String,
        /// Name this task in the opening message so the orchestrator starts with it (only when a new
        /// session starts or an old one continues; an already open session is only attached to).
        #[arg(long)]
        task: Option<String>,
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
    /// Remove the left-over tmux window of an ENDED advisory session (orchestrator, Challenge or chat; user
    /// only). A live session is closed by closing its window while it is idle.
    Close { session: String },
    /// Send a message to the LIVE orchestrator of a project (user only): handed to omp steered into the
    /// running turn, or for its next turn when it is idle, labelled as from the owner via the board.
    Message {
        project: String,
        text: String,
        /// The task this is about.
        #[arg(long)]
        task: Option<String>,
    },
    /// The omp session log of the project's orchestrator (or of one session id), readable.
    Transcript {
        /// A project id (its orchestrator session) or an advisory session id (o-...).
        id: String,
        #[arg(long)]
        full: bool,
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
    /// Start a requested Challenge.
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
    /// Open the conversation of an ENDED Challenge again (user only), read-only on the evidence as before.
    Chat {
        id: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        preview: bool,
        #[arg(long)]
        no_terminal: bool,
    },
    /// The omp session log of a Challenge, readable.
    Transcript {
        id: String,
        #[arg(long)]
        full: bool,
    },
}

#[derive(Subcommand)]
enum GithubCmd {
    /// Where each repository exists (local refs only, no network).
    Status { project: Option<String> },
    /// Create a PRIVATE GitHub repository named like the folder, add origin, push the current branch (user only).
    Publish {
        repo_id: String,
        /// Another repository name, when the folder name is taken on GitHub.
        #[arg(long)]
        name: Option<String>,
    },
    /// Push every local branch that is ahead of or missing on origin: plain pushes, never forced (user only).
    Push { repo_id: String },
    /// Used by AgentBoard itself after it created a project folder.
    #[command(hide = true)]
    Auto { repo_id: String },
}

#[derive(Subcommand)]
enum ProjectCmd {
    /// List projects, excluding archived ones.
    List,
    /// List projects hidden from the default list.
    Archived,
    /// Hide from the default list without deleting data or changing access (user only).
    Archive { id: String },
    /// Return an archived project to the default list (user only).
    Restore { id: String },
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
    /// Register an existing git repository (read-only; never moved or modified). Your command, not the orchestrator's.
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
    /// Link a board decision to a technical knowledge decision (user only).
    Link { decision: String, knowledge: String },
    /// Remove the link of a board decision (user only).
    Unlink { decision: String },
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
        /// Show the dropped cards (with their reason) instead of the live ones.
        #[arg(long)]
        dropped: bool,
    },
    /// Drop a card that will not be pursued. It leaves the lists and the agents' board text, keeps its
    /// status and can be restored. Agents need the owner's own words as --quote.
    Drop {
        id: String,
        #[arg(long)]
        reason: String,
        #[arg(long, default_value = "")]
        quote: String,
    },
    /// Bring a dropped card back in the status it had.
    Restore {
        id: String,
        #[arg(long, default_value = "")]
        quote: String,
    },
    /// Read one card. Full preserves the original output, including report and run details.
    Show {
        id: String,
        #[arg(long, default_value = "full", value_parser = ["brief", "description", "inputs", "full"])]
        view: String,
    },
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
    /// Keep a proposal as an idea: creates one backlog task (an owner action; agents are refused).
    Keep { report: String, number: usize },
    /// Dismiss a proposal (an owner action).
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
    /// Start a run (your action; other actors create a request instead).
    Start {
        task: String,
        #[command(flatten)]
        o: StartArgs,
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
    /// Start the run(s) of start request(s). Several requests start together (see `run preview` for each).
    Approve {
        #[arg(required = true)]
        request: Vec<String>,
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
    /// Status of one run (reconciles first), with its token totals from the session log.
    #[command(visible_alias = "show")]
    Status { id: String },
    /// Open (or focus) a terminal attached to the run; with --print only show the attach command.
    Terminal {
        id: String,
        #[arg(long)]
        print: bool,
    },
    /// Resume an ENDED run (user only): a NEW run of the same task that continues the old conversation (omp's
    /// session log is copied and continued) in the same workspace (it must still exist, and no other live run
    /// may use it). The worker extension and the task brief are loaded, so reports keep arriving on the task;
    /// nothing is sent to the agent when it opens, it waits for you. The old run is not changed.
    /// `--preview` prints what would happen and stops. Use `run start` for a fresh conversation.
    Resume {
        id: String,
        #[arg(long)]
        model: Option<String>,
        /// Resume WITHOUT cage (full access as your user; shown in the preview and flagged forever).
        #[arg(long)]
        uncaged: bool,
        /// Extra read-only path inside the cage (the old run's extra paths are not granted again).
        #[arg(long = "ro")]
        extra_ro: Vec<PathBuf>,
        /// Extra WRITABLE path inside the cage.
        #[arg(long = "rw")]
        extra_rw: Vec<PathBuf>,
        #[arg(long)]
        preview: bool,
        #[arg(long)]
        no_terminal: bool,
    },
    /// Open the conversation of an ENDED run again (user only): omp continues the old session in a new cage
    /// on the run's workspace (writable only while it still exists). Nothing is sent to the agent when it
    /// opens, the task and the run are not changed. A live chat is only attached to. Use `run terminal` for a live run.
    Chat {
        id: String,
        #[arg(long)]
        model: Option<String>,
        /// Print what it would do (the preview) and stop.
        #[arg(long)]
        preview: bool,
        #[arg(long)]
        no_terminal: bool,
    },
    /// The omp session log of a run, readable: user, assistant and tool messages in order. Needs no model and
    /// no cage. Long tool output is clipped with a visible marker; --full shows everything.
    Transcript {
        id: String,
        #[arg(long)]
        full: bool,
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
    /// Start WITHOUT cage (full access as your user; shown in the preview and flagged forever).
    #[arg(long)]
    uncaged: bool,
    #[arg(long)]
    model: Option<String>,
    /// Agent program. Only omp exists (Pi was removed); `--harness pi` is refused with a message.
    #[arg(long)]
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
    /// Approve completion (no automatic merge).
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


fn emit(ctx: &Ctx, value: impl serde::Serialize, text: impl FnOnce() -> String) {
    if ctx.json {
        println!("{}", serde_json::to_string_pretty(&value).unwrap_or_default());
    } else {
        print!("{}", text());
    }
}

fn opt_enum<T>(s: &Option<String>, f: fn(&str) -> AbResult<T>) -> AbResult<Option<T>> {
    s.as_deref().map(f).transpose()
}

fn start_opts(a: &StartArgs) -> AbResult<StartOpts> {
    let harness = match a.harness.as_deref() {
        None => None,
        Some("omp") => Some(Harness::Omp),
        Some("pi") => return Err(AbError::Invalid(agentboard_core::runs::removed_harness_message(Harness::Pi))),
        Some(other) => return Err(AbError::Invalid(format!("unknown agent program '{other}' (the only one is omp)"))),
    };
    Ok(StartOpts {
        harness,
        base_ref: a.base.clone(),
        uncaged: a.uncaged,
        extra_ro: a.extra_ro.clone(),
        extra_rw: a.extra_rw.clone(),
        model: a.model.clone(),
        open_terminal: false,
    })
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
    if let Cmd::Hook(c) = cli.cmd {
        hook::run(c);
        return Ok(());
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
    if let Cmd::Mcp(options) = cli.cmd {
        return mcp::run(options);
    }
    if let Cmd::Connect(options) = cli.cmd {
        return connect::run(options, &Actor { kind, via: "cli".into() }, cli.json);
    }
    let board = Board::open_default()?;
    let ctx = Ctx { board, json: cli.json, actor: Actor { kind, via: "cli".into() } };
    match cli.cmd {
        Cmd::Project(c) => project(&ctx, c),
        Cmd::Compass(c) => compass::run(&ctx, c),
        Cmd::Block(c) => blocks::run(&ctx, c),
        Cmd::Knowledge(c) => knowledge::run(&ctx, c),
        Cmd::Decision(c) => decision(&ctx, c),
        Cmd::Task(c) => task(&ctx, c),
        Cmd::Overview { project, page, page_size } => {
            let _ = ctx.board.reconcile();
            let o = overview::project_overview(&ctx.board, &project, page, page_size)?;
            emit(&ctx, serde_json::to_value(&o)?, || overview::render_overview(&o));
            if ctx.actor.is_user() {
                ctx.board.mark_looked(&project)?;
            }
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
        Cmd::Changes { project, since } => {
            let b = &ctx.board;
            let (changes, moved) = match (&project, &since) {
                (_, Some(s)) => (b.changes_since(project.as_deref(), &agentboard_core::visibility::parse_since(s)?)?, false),
                (Some(p), None) => (b.changes_since_last_look(p)?, true),
                (None, None) => {
                    // every project, each since its own last look
                    let mut all = vec![];
                    for p in b.list_projects()? {
                        all.extend(b.changes_since_last_look(&p.id)?);
                    }
                    (all, true)
                }
            };
            emit(&ctx, json!({"changes": changes}), || agentboard_core::visibility::render_changes(b, &changes));
            // looking at the feed is looking: only the owner moves the marker, and only for "since you last looked"
            if moved && ctx.actor.is_user() {
                match &project {
                    Some(p) => b.mark_looked(p)?,
                    None => for p in b.list_projects()? { b.mark_looked(&p.id)?; },
                }
            }
            Ok(())
        }
        Cmd::Seen { project } => {
            ensure_user(&ctx, "marking as seen")?;
            let n = ctx.board.mark_all_seen(project.as_deref())?;
            emit(&ctx, json!({"marked": n}), || format!("marked {n} item(s) as seen\n"));
            Ok(())
        }
        Cmd::Run(c) => run(&ctx, c),
        Cmd::Review(c) => review_cmd(&ctx, c),
        Cmd::Orchestrator(c) => orchestrator(&ctx, c),
        Cmd::Challenge { subject, claim, model, no_terminal } => {
            let b = &ctx.board;
            let c = b.create_challenge(&ctx.actor, None, &subject, &claim)?;
            let a = start_challenge_now(&ctx, &c.id, model.as_deref())?;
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
        Cmd::Github(c) => github(&ctx, c),
        Cmd::Doctor => {
            let mut checks = agentboard_core::doctor::run_checks(&ctx.board.cfg);
            for name in ["evidence", "recipe-runs", "recipes"] {
                let path = ctx.board.cfg.data_dir().join(name);
                if path.is_dir() {
                    let size = directory_size(&path).map(|n| format!("{n} bytes")).unwrap_or_else(|e| format!("size unavailable: {e}"));
                    checks.push(agentboard_core::doctor::Check {
                        name: "leftover recipe data:".into(),
                        status: "warn",
                        detail: format!("{}, {size}; safe to delete by hand", path.display()),
                    });
                }
            }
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
        Cmd::Usage { project, refresh } => {
            let prov = agentboard_core::usage::provider_usage(&ctx.board.cfg, refresh);
            let projects = match &project {
                Some(p) => vec![ctx.board.get_project(p)?],
                None => ctx.board.list_projects()?,
            };
            let mut per = vec![];
            for p in &projects {
                let ids: Vec<String> = ctx.board.list_runs(Some(&p.id), false)?.into_iter().map(|r| r.id).collect();
                per.push((p.clone(), agentboard_core::usage::project_usage(&ctx.board.cfg, &ids)));
            }
            let v = json!({"provider_windows": prov, "projects": per.iter().map(|(p, u)| json!({"project": p.id, "name": p.name, "usage": u})).collect::<Vec<_>>()});
            emit(&ctx, v, || render::usage(&prov, &per));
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
        Cmd::Runner { .. } | Cmd::AdvisoryRunner { .. } | Cmd::Mcp(_) | Cmd::Connect(_) | Cmd::Hook(_) => unreachable!(),
    }
}

fn ensure_user(ctx: &Ctx, what: &str) -> AbResult<()> {
    if ctx.actor.is_user() {
        Ok(())
    } else {
        Err(AbError::ApprovalRequired(format!("{what} is the owner's action; {} may not do it", ctx.actor.label())))
    }
}

impl Ctx {
    fn board_log(&self, project: &str, kind: &str, msg: &str) -> AbResult<()> {
        agentboard_core::board::log_event(&self.board.conn, &self.actor.label(), Some(project), None, None, kind, msg, json!({}))
    }
}

fn github(ctx: &Ctx, c: GithubCmd) -> AbResult<()> {
    use agentboard_core::github as g;
    let b = &ctx.board;
    let gh = g::Github::from_config(&b.cfg);
    match c {
        GithubCmd::Status { project } => {
            let st = g::status(b, project.as_deref(), false)?;
            emit(ctx, json!({"enabled": gh.enabled(), "repositories": st}), || {
                let mut s = if gh.enabled() { String::new() } else { "GitHub is switched off (AGENTBOARD_GITHUB=off or [github] enabled = false)\n".to_string() };
                for r in &st {
                    s.push_str(&format!("{}{}\n", r.line(), r.fix().map(|f| format!("  -> {f}")).unwrap_or_default()));
                }
                s
            });
        }
        GithubCmd::Publish { repo_id, name } => {
            g::publish_repository(&gh, b, &ctx.actor, &repo_id, name.as_deref())?;
            emit(ctx, json!({"repository": repo_id, "published": true}), || format!("{repo_id}: private GitHub repository created and pushed\n"));
        }
        GithubCmd::Push { repo_id } => {
            let o = g::push_repository(&gh, b, &ctx.actor, &repo_id)?;
            emit(ctx, &o, || format!("pushed: {}\n{}", if o.pushed.is_empty() { "nothing (already up to date)".into() } else { o.pushed.join(", ") }, o.skipped.iter().map(|s| format!("skipped {s}\n")).collect::<String>()));
        }
        GithubCmd::Auto { repo_id } => g::auto_publish_new_folder(&gh, b, &repo_id)?,
    }
    Ok(())
}

fn project(ctx: &Ctx, c: ProjectCmd) -> AbResult<()> {
    let b = &ctx.board;
    match c {
        ProjectCmd::List => {
            let ps = b.list_projects()?;
            emit(ctx, serde_json::to_value(&ps)?, || render::projects(b, &ps));
        }
        ProjectCmd::Archived => {
            let ps = b.archived_projects()?;
            emit(ctx, &ps, || if ps.is_empty() { "no archived projects\n".into() } else { render::projects(b, &ps) });
        }
        ProjectCmd::Archive { id } => {
            b.set_project_archived(&ctx.actor, &id, true)?;
            emit(ctx, json!({"id": id, "archived": true}), || format!("archived project {id}\n"));
        }
        ProjectCmd::Restore { id } => {
            b.set_project_archived(&ctx.actor, &id, false)?;
            emit(ctx, json!({"id": id, "archived": false}), || format!("restored project {id}\n"));
        }
        ProjectCmd::Show { id } => {
            let p = b.get_project(&id)?;
            let repos = b.list_repositories(&id)?;
            let folders = b.list_work_folders(&id)?;
            let decisions = b.list_decisions(&id, None)?;
            let gh = agentboard_core::github::status(b, Some(&id), false).unwrap_or_default();
            let gh_on = agentboard_core::github::Github::from_config(&b.cfg).enabled();
            emit(ctx, json!({"project": p, "repositories": repos, "work_folders": folders, "decisions": decisions, "github": gh}), || {
                let mut s = render::project(&p, &repos, &folders, &decisions);
                if gh_on && !gh.is_empty() {
                    s.push_str("\nGitHub:\n");
                    for r in &gh {
                        s.push_str(&format!("  {}{}\n", r.line(), r.fix().map(|f| format!("  -> {f}")).unwrap_or_default()));
                    }
                }
                s
            });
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
            let r = b.add_repository(&ctx.actor, &project, &path, &label, base.as_deref())?;
            emit(ctx, serde_json::to_value(&r)?, || format!("registered repository {} [{}] (not modified)\n", r.path, r.id));
        }
        ProjectCmd::AddFolder { project, path, label } => {
            let path = abs(&path);
            let f = b.add_work_folder(&ctx.actor, &project, &path, &label)?;
            emit(ctx, serde_json::to_value(&f)?, || format!("registered folder {}\n", f.path));
        }
    }
    Ok(())
}

fn decision(ctx: &Ctx, c: DecisionCmd) -> AbResult<()> {
    let b = &ctx.board;
    match c {
        DecisionCmd::Add { project, title, body, task, outcome } => {
            let d = b.add_decision(&ctx.actor, &project, task.as_deref(), &title, &body, outcome.as_deref())?;
            emit(ctx, serde_json::to_value(&d)?, || format!("{} decision {} [{}]\n", d.status, d.title, d.id));
        }
        DecisionCmd::List { project, open } => {
            let v = b.list_decisions(&project, if open { Some(DecisionStatus::Open) } else { None })?;
            emit(ctx, serde_json::to_value(&v)?, || render::decisions(&v));
        }
        DecisionCmd::Decide { id, outcome } => {
            let d = b.decide(&ctx.actor, &id, &outcome)?;
            if ctx.actor.is_user() {
                let _ = b.mark_decision_seen(&id);
            }
            emit(ctx, serde_json::to_value(&d)?, || format!("decided {} [{}]\n", d.title, d.id));
        }
        DecisionCmd::Supersede { id, note } => {
            let d = b.supersede_decision(&ctx.actor, &id, &note)?;
            emit(ctx, serde_json::to_value(&d)?, || format!("superseded {}\n", d.id));
        }
        DecisionCmd::Link { decision, knowledge } => {
            b.link_decision(&ctx.actor, &decision, &knowledge)?;
            emit(
                ctx,
                json!({"decision_id": decision, "knowledge_id": knowledge, "linked": true}),
                || format!("linked decision {decision} to knowledge {knowledge}\n"),
            );
        }
        DecisionCmd::Unlink { decision } => {
            b.unlink_decision(&ctx.actor, &decision)?;
            emit(
                ctx,
                json!({"decision_id": decision, "unlinked": true}),
                || format!("unlinked decision {decision}\n"),
            );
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
        TaskCmd::Drop { id, reason, quote } => {
            let t = b.drop_task(&ctx.actor, &id, &reason, &quote)?;
            emit(ctx, serde_json::to_value(&t)?, || format!("dropped task {} [{}]; restore with `agentboard task restore {}`\n", t.title.replace('\n', " "), t.id, t.id));
        }
        TaskCmd::Restore { id, quote } => {
            let t = b.restore_task(&ctx.actor, &id, &quote)?;
            emit(ctx, serde_json::to_value(&t)?, || format!("restored task {} [{}] as {}\n", t.title.replace('\n', " "), t.id, t.status));
        }
        TaskCmd::List { project, status, limit, offset, dropped } => {
            let _ = b.reconcile();
            let st = opt_enum(&status, TaskStatus::parse)?;
            let all = if dropped { b.dropped_tasks(&project)?.into_iter().filter(|t| st.is_none_or(|s| s == t.status)).collect() } else { b.list_tasks(&project, st)? };
            // the chips are in this output; listing it is the owner looking at the board
            let was_looked = ctx.actor.is_user();
            let total = all.len();
            let page: Vec<Task> = all.into_iter().skip(offset).take(limit.clamp(1, 200)).collect();
            emit(ctx, json!({"total": total, "offset": offset, "tasks": page}), || render::tasks(&page, total, offset));
            if was_looked {
                b.mark_looked(&project)?;
            }
        }
        TaskCmd::Show { id, view } if view != "full" => {
            let t = b.get_task(&id)?;
            let selected: agentboard_core::bridge::TaskView = serde_json::from_value(json!(view))?;
            let card = selected.card(b, &t)?;
            if ctx.json || view == "brief" {
                println!("{}", serde_json::to_string_pretty(&card)?);
            } else {
                let text = if view == "description" { &t.description } else { &t.inputs };
                println!("{}", agentboard_core::util::sanitize_display(text));
            }
        }
        TaskCmd::Show { id, .. } => {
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
            // the chip was in that output; opening the task as the owner clears it
            if ctx.actor.is_user() {
                b.mark_task_seen(&id)?;
            }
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
            let o = b.move_task(&ctx.actor, &id, to, &opts)?;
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
            let r = b.submit_user_report(&ctx.actor, &task, &body)?;
            emit(ctx, serde_json::to_value(&r)?, || format!("report {} stored for task {}\n", r.id, r.task_id));
        }
    }
    Ok(())
}



fn directory_size(path: &std::path::Path) -> std::io::Result<u64> {
    let mut size = 0;
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let metadata = entry.file_type()?;
        if metadata.is_dir() {
            size += directory_size(&entry.path())?;
        } else if metadata.is_file() {
            size += entry.metadata()?.len();
        }
    }
    Ok(size)
}

fn proposal(ctx: &Ctx, c: ProposalCmd) -> AbResult<()> {
    let b = &ctx.board;
    match c {
        ProposalCmd::List { project, task, report, all } => {
            let v = b.list_proposals(project.as_deref(), task.as_deref(), report.as_deref(), !all)?;
            emit(ctx, serde_json::to_value(&v)?, || render::proposals(&v));
        }
        ProposalCmd::Keep { report, number } => {
            let t = b.keep_proposal(&ctx.actor, &report, number)?;
            emit(ctx, serde_json::to_value(&t)?, || format!("proposal {number} of {report} kept as idea: task {} (backlog)\n", t.id));
        }
        ProposalCmd::Dismiss { report, number, note } => {
            b.dismiss_proposal(&ctx.actor, &report, number, &note)?;
            emit(ctx, json!({"report": report, "number": number, "decision": "dismissed"}), || format!("proposal {number} of {report} dismissed\n"));
        }
    }
    Ok(())
}

fn run(ctx: &Ctx, c: RunCmd) -> AbResult<()> {
    let b = &ctx.board;
    match c {
        RunCmd::Preview { task, o } => {
            let p = b.start_preview(&task, &start_opts(&o)?)?;
            emit(ctx, serde_json::to_value(&p)?, || render::preview(&p));
        }
        RunCmd::Start { task, o, no_terminal } => {
            let opts = start_opts(&o)?;
            if !ctx.actor.is_user() {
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
            let r = b.start_run(&ctx.actor, &task, &opts, None)?;
            started(ctx, &r, !no_terminal)?;
        }
        RunCmd::Resume { id, model, uncaged, extra_ro, extra_rw, preview, no_terminal } => {
            let opts = StartOpts { uncaged, extra_ro, extra_rw, model, ..Default::default() };
            if preview {
                let p = b.resume_preview(&id, &opts)?;
                emit(ctx, serde_json::to_value(&p)?, || render::preview(&p));
                return Ok(());
            }
            let r = b.resume_run(&ctx.actor, &id, &opts)?;
            started(ctx, &r, !no_terminal)?;
        }
        RunCmd::Request { task, o, note } => {
            let opts = start_opts(&o)?;
            let req = b.create_start_request(&ctx.actor, &task, serde_json::to_value(&opts)?, &note)?;
            emit(ctx, serde_json::to_value(&req)?, || format!("start request {} created for task {}\n", req.id, req.task_id));
        }
        RunCmd::Requests { project, all } => {
            let v = b.list_start_requests(project.as_deref(), !all)?;
            emit(ctx, serde_json::to_value(&v)?, || render::requests(&v));
        }
        RunCmd::Approve { request, no_terminal } => {
            if request.len() > 1 {
                return approve_many(ctx, &request, !no_terminal);
            }
            let request = request[0].clone();
            let req = b.get_start_request(&request)?;
            let opts: StartOpts = serde_json::from_value(req.options.clone()).map_err(|e| AbError::Invalid(format!("stored options: {e}")))?;
            let r = b.start_run(&ctx.actor, &req.task_id, &opts, Some(&request))?;
            started(ctx, &r, !no_terminal)?;
        }
        RunCmd::Reject { request, note } => {
            b.close_start_request(&ctx.actor, &request, "rejected", None, &note)?;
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
            let usage = agentboard_core::usage::run_usage(&b.cfg, &id);
            let chats = b.list_chats(&agentboard_core::chat::ChatSource::Run(id.clone()))?;
            let chat = b.chat_availability(&agentboard_core::chat::ChatSource::Run(id.clone()))?;
            let resume = b.resume_availability(&id)?;
            emit(ctx, json!({"run": r, "tmux_session_exists": session, "final_report": if has_final {"received"} else if r.status.is_active() {"pending"} else {"missing"}, "reports": reports.len(), "messages": messages, "usage": usage, "chats": chats, "chat": chat, "resume": resume}), || render::run_detail(&r, session, has_final, reports.len()) + &agentboard_core::usage::run_usage_text(&usage) + "\n" + &render::messages(&messages) + &render::chats(&chats) + &render::resume_line(&resume));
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
        RunCmd::Chat { id, model, preview, no_terminal } => chat_cmd(ctx, agentboard_core::chat::ChatSource::Run(id), model, preview, no_terminal)?,
        RunCmd::Transcript { id, full } => {
            let t = b.run_transcript(&id, full)?;
            emit(ctx, serde_json::to_value(&t)?, || agentboard_core::transcript::render_text(&t));
        }
        RunCmd::Stop { id } => {
            let m = b.stop_run(&ctx.actor, &id)?;
            emit(ctx, json!({"message": m}), || format!("{m}\n"));
        }
        RunCmd::Mark { id, status, reason, force } => {
            let status = RunStatus::parse(&status)?;
            let r = b.mark_run(&ctx.actor, &id, status, &reason, force)?;
            emit(ctx, serde_json::to_value(&r)?, || format!("run {} marked {}\n", r.id, r.status));
        }
        RunCmd::Close { id } => {
            b.close_session(&ctx.actor, &id)?;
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
            let o = b.move_task(&ctx.actor, &task, TaskStatus::Review, &opts)?;
            emit(ctx, serde_json::to_value(&o)?, || format!("task {} is now in review (not done; needs your approval)\n{}", o.task.id, o.warnings.iter().map(|w| format!("gap: {w}\n")).collect::<String>()));
        }
        ReviewCmd::Approve { task, note, ack_open_issues, final_report } => {
            let t = b.get_task(&task)?;
            let binding = b.review_binding(&t, final_report.as_deref())?;
            let stamp = binding.stamp();
            eprint!("{}", render::binding_lines(&binding));
            let o = b.approve_done_selected(&ctx.actor, &task, &note, ack_open_issues, final_report.as_deref(), Some(&stamp))?;
            emit(ctx, serde_json::to_value(&o)?, || format!("task {} approved as done by you\n{}", o.task.id, o.warnings.iter().map(|w| format!("note: {w}\n")).collect::<String>()));
        }
    }
    Ok(())
}

/// Several start requests, started together. The combined preview is printed first (stderr).
fn approve_many(ctx: &Ctx, requests: &[String], open_terminal: bool) -> AbResult<()> {
    use agentboard_core::runs::BatchItem;
    let b = &ctx.board;
    let mut items = vec![];
    for id in requests {
        let req = b.get_start_request(id)?;
        let opts: StartOpts = serde_json::from_value(req.options.clone()).map_err(|e| AbError::Invalid(format!("stored options of {id}: {e}")))?;
        items.push(BatchItem { task_id: req.task_id, request_id: Some(id.clone()), opts });
    }
    if !ctx.json {
        for l in b.batch_preview(&items)?.lines {
            eprintln!("  {l}");
        }
    }
    let outcomes = b.start_runs_batch(&ctx.actor, &items)?;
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
        let mut s = format!("{} runs started together\n", outcomes.len());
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
        return Err(AbError::Environment(format!("{failed} of {} runs could not be launched (marked failed; the others started)", outcomes.len())));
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
        OrchestratorCmd::Open { project, task, model, no_terminal } => {
            let _ = b.reconcile_advisory();
            let o = b.open_orchestrator(&ctx.actor, &project, model.as_deref(), task.as_deref())?;
            if o.attached && !ctx.json {
                println!("the orchestrator of this project is already open: attaching to it");
                if let Some(m) = &o.message {
                    println!("it was told about the task in message {} (it reads it with your next message when idle, at once when busy)", m.id);
                }
            }
            advisory_started(ctx, &o.run, !no_terminal)
        }
        OrchestratorCmd::New { name, model, no_terminal } => {
            let p = b.create_project(&ctx.actor, &name, "", "")?;
            let o = b.open_orchestrator(&ctx.actor, &p.id, model.as_deref(), None)?;
            advisory_started(ctx, &o.run, !no_terminal)
        }
        OrchestratorCmd::Close { session } => {
            let removed = b.close_advisory(&ctx.actor, &session)?;
            emit(ctx, json!({"closed": session, "removed": removed}), || if removed { format!("removed the tmux window of {session}\n") } else { format!("{session} had no tmux window left\n") });
            Ok(())
        }
        OrchestratorCmd::Message { project, text, task } => {
            let m = b.send_orchestrator_message(&ctx.actor, &project, &text, task.as_deref())?;
            emit(ctx, serde_json::to_value(&m)?, || format!("message {} queued for the live orchestrator ({}); the board shows queued, delivered or delivery unknown\n", m.id, m.state));
            Ok(())
        }
        OrchestratorCmd::Transcript { id, full } => {
            let sid = if id.starts_with("o-") { id } else { b.list_advisory(Some(&id), Some(AdvisoryKind::Orchestrator))?.last().map(|a| a.id.clone()).ok_or_else(|| AbError::NotFound(format!("orchestrator session of project {id}")))? };
            let t = b.advisory_transcript(&sid, full)?;
            emit(ctx, serde_json::to_value(&t)?, || agentboard_core::transcript::render_text(&t));
            Ok(())
        }
        OrchestratorCmd::List { project } => {
            let v = b.list_advisory(project.as_deref(), Some(AdvisoryKind::Orchestrator))?;
            emit(ctx, serde_json::to_value(&v)?, || render::advisory(&v));
            Ok(())
        }
    }
}

fn chat_cmd(ctx: &Ctx, source: agentboard_core::chat::ChatSource, model: Option<String>, preview: bool, no_terminal: bool) -> AbResult<()> {
    let b = &ctx.board;
    if preview {
        let p = b.chat_preview(&source, model.as_deref())?;
        emit(ctx, serde_json::to_value(&p)?, || render::chat_preview(&p));
        return Ok(());
    }
    let o = b.open_chat(&ctx.actor, &source, model.as_deref())?;
    if o.attached && !ctx.json {
        println!("a chat of {} is already open: attaching to it", source.id());
    }
    advisory_started(ctx, &o.run, !no_terminal)
}

/// Start a requested Challenge.
fn start_challenge_now(ctx: &Ctx, id: &str, model: Option<&str>) -> AbResult<AdvisoryRun> {
    ctx.board.start_challenge(&ctx.actor, id, model)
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
            let a = start_challenge_now(ctx, &id, model.as_deref())?;
            return advisory_started(ctx, &a, !no_terminal);
        }
        ChallengesCmd::Reject { id, note } => {
            b.reject_challenge(&ctx.actor, &id, &note)?;
            emit(ctx, json!({"challenge": id, "status": "rejected"}), || format!("rejected {id}\n"));
        }
        ChallengesCmd::Chat { id, model, preview, no_terminal } => chat_cmd(ctx, agentboard_core::chat::ChatSource::Challenge(id), model, preview, no_terminal)?,
        ChallengesCmd::Transcript { id, full } => {
            let t = b.advisory_transcript(&id, full)?;
            emit(ctx, serde_json::to_value(&t)?, || agentboard_core::transcript::render_text(&t));
        }
        ChallengesCmd::Show { id } => {
            let a = b.get_advisory(&id)?;
            let notes = match &a.task_id { Some(t) => b.list_task_notes(t)?.into_iter().filter(|n| n.source_id.as_deref().is_some_and(|s| s.starts_with(&format!("{id}/")))).collect(), None => vec![] };
            emit(ctx, json!({"challenge": a, "notes": notes}), || render::advisory(std::slice::from_ref(&a)) + &render::notes(&notes));
        }
    }
    Ok(())
}
