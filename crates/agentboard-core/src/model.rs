//! Domain types. Task status (the "business" state) and run status (the
//! technical process state) are deliberately separate types.

use crate::error::{AbError, AbResult};
use serde::{Deserialize, Serialize};

macro_rules! str_enum {
    ($name:ident { $($var:ident = $s:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($var),+ }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$var),+];
            pub fn as_str(self) -> &'static str { match self { $($name::$var => $s),+ } }
            pub fn parse(s: &str) -> AbResult<Self> {
                match s { $($s => Ok($name::$var),)+ _ => Err(AbError::Invalid(format!(
                    "unknown {} '{}' (allowed: {})", stringify!($name), s,
                    [$($s),+].join(", ")))) }
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(self.as_str()) }
        }
    };
}

str_enum!(TaskStatus {
    Backlog = "backlog",
    Ready = "ready",
    InProgress = "in_progress",
    Review = "review",
    Done = "done",
    Blocked = "blocked",
});

str_enum!(TaskType {
    Code = "code",
    Research = "research",
    Hardware = "hardware",
    Ml = "ml",
    General = "general",
});

str_enum!(RunStatus {
    Starting = "starting",
    Running = "running",
    WaitingForUser = "waiting_for_user",
    Exited = "exited",
    Failed = "failed",
    Interrupted = "interrupted",
    Unknown = "unknown",
});

// The agent program a run uses. Stored on the run. `Pi` exists only to read runs from before the
// cutover (Pi was removed as a worker); it can no longer be started.
str_enum!(Harness {
    Pi = "pi",
    Omp = "omp",
});

impl Harness {
    /// Name shown to people ("omp", "pi (removed)").
    pub fn label(self) -> &'static str {
        match self {
            Harness::Pi => "pi (removed)",
            Harness::Omp => "omp",
        }
    }
}

// Orchestrator (one per project, resumable), Challenge (one claim, read-only) or Chat (an ended worker
// run or Challenge opened again: omp continues its old session, nothing starts by itself).
str_enum!(AdvisoryKind {
    Orchestrator = "orchestrator",
    Challenge = "challenge",
    Chat = "chat",
});

// `requested` (a Challenge the orchestrator asked for, waiting for the owner) and `rejected` exist
// besides the process states of runs.
str_enum!(AdvisoryStatus {
    Requested = "requested",
    Rejected = "rejected",
    Starting = "starting",
    Running = "running",
    WaitingForUser = "waiting_for_user",
    Exited = "exited",
    Failed = "failed",
    Interrupted = "interrupted",
    Unknown = "unknown",
});

impl AdvisoryStatus {
    pub fn is_active(self) -> bool {
        matches!(self, AdvisoryStatus::Starting | AdvisoryStatus::Running | AdvisoryStatus::WaitingForUser | AdvisoryStatus::Unknown)
    }
    pub const ACTIVE_SQL: &'static str = "('starting','running','waiting_for_user','unknown')";
}

str_enum!(ReportType {
    Progress = "progress",
    Question = "question",
    Final = "final",
});

str_enum!(TestResult {
    Passed = "passed",
    Failed = "failed",
    NotRun = "not_run",
    Unknown = "unknown",
});

str_enum!(DecisionStatus {
    Open = "open",
    Decided = "decided",
    Superseded = "superseded",
});

impl TaskStatus {
    pub fn label(self) -> &'static str {
        match self {
            TaskStatus::Backlog => "Backlog",
            TaskStatus::Ready => "Ready",
            TaskStatus::InProgress => "In progress",
            TaskStatus::Review => "Review",
            TaskStatus::Done => "Done",
            TaskStatus::Blocked => "Blocked",
        }
    }
    /// Kanban columns (blocked is shown as a flag on a card, see `Task::column`).
    pub const COLUMNS: [TaskStatus; 5] = [
        TaskStatus::Backlog,
        TaskStatus::Ready,
        TaskStatus::InProgress,
        TaskStatus::Review,
        TaskStatus::Done,
    ];
}

impl RunStatus {
    /// A run in one of these states may still have a live process. A new run for
    /// the same task is refused until the user resolves it.
    pub fn is_active(self) -> bool {
        matches!(
            self,
            RunStatus::Starting | RunStatus::Running | RunStatus::WaitingForUser | RunStatus::Unknown
        )
    }
    pub const ACTIVE_SQL: &'static str = "('starting','running','waiting_for_user','unknown')";
}

/// Standard transitions allowed without a forced override.
/// Transitions into `review` and `done` have extra preconditions (see board.rs).
pub fn is_standard_transition(from: TaskStatus, to: TaskStatus) -> bool {
    use TaskStatus::*;
    matches!(
        (from, to),
        (Backlog, Ready)
            | (Ready, Backlog)
            | (Ready, InProgress)
            | (InProgress, Review)
            | (InProgress, Blocked)
            | (Blocked, Ready)
            | (Blocked, InProgress)
            | (Review, InProgress)
            | (Review, Done)
    )
}

/// Who performed an action. Recorded in the event log for every mutation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actor {
    /// "user", "orchestrator", "runner", "agent", or another declared tool name.
    pub kind: String,
    /// "cli", "gui", "runner".
    pub via: String,
}

impl Actor {
    pub fn user(via: &str) -> Actor {
        Actor { kind: "user".into(), via: via.into() }
    }
    pub fn runner() -> Actor {
        Actor { kind: "runner".into(), via: "runner".into() }
    }
    pub fn is_user(&self) -> bool {
        self.kind == "user"
    }
    pub fn label(&self) -> String {
        format!("{}@{}", self.kind, self.via)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub description: String,
    pub goal: String,
    pub architecture: String,
    pub created_at: String,
    pub updated_at: String,
    pub version: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Repository {
    pub id: String,
    pub project_id: String,
    pub path: String,
    pub label: String,
    pub default_base: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkFolder {
    pub id: i64,
    pub project_id: String,
    pub path: String,
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Decision {
    pub id: String,
    pub project_id: String,
    pub task_id: Option<String>,
    /// Optional technical decision; its review lifecycle is independent of this request.
    #[serde(default)]
    pub knowledge_id: Option<String>,
    pub title: String,
    pub body: String,
    pub status: DecisionStatus,
    pub outcome: String,
    pub created_by: String,
    pub created_at: String,
    pub decided_at: Option<String>,
    pub decided_by: Option<String>,
    /// Actor kind that created or changed it last when that was not the owner (see `unseen_from`).
    #[serde(default)]
    pub agent_touched_by: Option<String>,
    #[serde(default)]
    pub agent_touched_at: Option<String>,
    #[serde(default)]
    pub seen_by_owner_at: Option<String>,
}

impl Decision {
    /// `Some(actor kind)` while an agent's change has not been opened by the owner.
    pub fn unseen_from(&self) -> Option<String> {
        unseen_from(&self.agent_touched_by, &self.agent_touched_at, &self.seen_by_owner_at)
    }
}

/// An agent (not the owner, not the host's runner) changed this and the owner has not opened it since.
fn unseen_from(by: &Option<String>, touched: &Option<String>, seen: &Option<String>) -> Option<String> {
    let at = touched.as_deref()?;
    match seen {
        Some(s) if s.as_str() >= at => None,
        _ => by.clone().or_else(|| Some("agent".into())),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub project_id: String,
    pub title: String,
    #[serde(rename = "type")]
    pub task_type: TaskType,
    pub description: String,
    pub goal: String,
    pub inputs: String,
    pub constraints: String,
    pub acceptance_criteria: String,
    pub required_evidence: String,
    pub interface_contract: String,
    pub status: TaskStatus,
    pub blocked_reason: String,
    pub repository_id: Option<String>,
    /// Explicit working directory for tasks without a repository.
    pub workdir: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// Last reliable status change (recorded transition).
    pub status_changed_at: String,
    pub version: i64,
    pub dependencies: Vec<String>,
    /// Queue order within the project (lower = earlier). Lanes show their tasks in this order.
    #[serde(default)]
    pub position: i64,
    /// Actor label that created the task ("user@gui", "orchestrator@bridge", ...).
    #[serde(default)]
    pub created_by: String,
    /// Actor kind that created or changed the task last when that was not the owner (see `unseen_from`).
    #[serde(default)]
    pub agent_touched_by: Option<String>,
    #[serde(default)]
    pub agent_touched_at: Option<String>,
    #[serde(default)]
    pub seen_by_owner_at: Option<String>,
    /// Set while the task is dropped (see `dropped.rs`). The stored status is untouched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped: Option<DroppedInfo>,
}

/// Why and by whom a task was dropped.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DroppedInfo {
    pub reason: String,
    pub quote: String,
    pub dropped_by: String,
    pub dropped_at: String,
}

impl Task {
    /// `Some(actor kind)` while an agent's change has not been opened by the owner.
    pub fn unseen_from(&self) -> Option<String> {
        unseen_from(&self.agent_touched_by, &self.agent_touched_at, &self.seen_by_owner_at)
    }
}

/// Where to put a task in its lane's queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueMove {
    Front,
    Back,
    Up,
    Down,
}

impl QueueMove {
    pub fn parse(s: &str) -> AbResult<Self> {
        match s {
            "front" | "first" | "top" => Ok(QueueMove::Front),
            "back" | "last" | "bottom" => Ok(QueueMove::Back),
            "up" | "earlier" => Ok(QueueMove::Up),
            "down" | "later" => Ok(QueueMove::Down),
            _ => Err(AbError::Invalid(format!("unknown queue move '{s}' (front | back | up | down)"))),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub task_id: String,
    pub project_id: String,
    pub status: RunStatus,
    pub status_note: String,
    pub caged: bool,
    pub permissions: serde_json::Value,
    pub tmux_session: String,
    pub workdir: String,
    pub repository_id: Option<String>,
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
    pub base_ref: Option<String>,
    pub base_commit: Option<String>,
    pub model: Option<String>,
    pub created_by: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub exit_code: Option<i64>,
    pub runner_pid: Option<i64>,
    pub runner_starttime: Option<i64>,
    /// Process id and start time of the agent process the runner spawned (bwrap when caged).
    /// The column names predate the second harness: `pi_*` means "agent", for Pi and omp alike.
    pub pi_pid: Option<i64>,
    pub pi_starttime: Option<i64>,
    pub boot_id: Option<String>,
    /// Agent program of this run (`pi` for every run created before omp existed).
    pub harness: Harness,
    /// The earlier run of the same task whose conversation and workspace this run continues ("Resume").
    pub resumed_from: Option<String>,
    /// Last explicit signal from the agent extension: working | idle | ui_prompt | unknown.
    pub activity: String,
    pub activity_at: Option<String>,
    /// Timestamp of the last recorded event for this run (not an estimate).
    pub last_event_at: Option<String>,
    pub events_offset: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TestEntry {
    pub command_or_description: String,
    pub result: TestResult,
    #[serde(default)]
    pub evidence_reference: Option<String>,
}

/// A validated agent (or user-submitted) report. Untrusted statement, not proof.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReportBody {
    pub report_type: ReportType,
    pub summary: String,
    #[serde(default)]
    pub changes: Vec<String>,
    #[serde(default)]
    pub open_items: Vec<String>,
    #[serde(default)]
    pub decisions_needed: Vec<String>,
    #[serde(default)]
    pub tests: Vec<TestEntry>,
    #[serde(default)]
    pub risks: Vec<String>,
    #[serde(default = "default_arch")]
    pub architecture_impact: String,
    #[serde(default)]
    pub timestamp: Option<String>,
    /// Report schema version: 1 (`agentboard.report.v1`) or 2 (adds `proposals`).
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Follow-up ideas of the worker (schema v2). They stay with the report until the owner
    /// keeps one as an idea (a backlog task) or dismisses it.
    #[serde(default)]
    pub proposals: Vec<Proposal>,
}

fn default_schema_version() -> u32 {
    1
}

/// A typed follow-up proposal inside a report. Raw text of the worker, not a task.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Proposal {
    pub title: String,
    pub observation: String,
    pub proposed_experiment: String,
    #[serde(default)]
    pub expected_benefit: String,
    #[serde(default)]
    pub cost_or_downside: String,
    #[serde(default)]
    pub evidence_ref: String,
    #[serde(default)]
    pub scope: String,
}

fn default_arch() -> String {
    "unknown".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report {
    pub id: String,
    pub run_id: Option<String>,
    pub task_id: String,
    /// "agent" (from a run's output dir) or "user" (submitted via CLI/GUI).
    pub source: String,
    pub source_file: Option<String>,
    pub received_at: String,
    pub valid: bool,
    pub rejection_reason: Option<String>,
    pub body: Option<ReportBody>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub id: i64,
    pub ts: String,
    pub actor: String,
    pub project_id: Option<String>,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub kind: String,
    pub message: String,
    pub data: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StartRequest {
    pub id: String,
    pub task_id: String,
    pub requested_by: String,
    pub requested_at: String,
    pub options: serde_json::Value,
    pub status: String,
    pub decided_at: Option<String>,
    pub decided_by: Option<String>,
    pub run_id: Option<String>,
    pub note: String,
}

/// A message from the orchestrator to a running worker. Shown in the run history.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunMessage {
    pub id: String,
    pub run_id: String,
    pub project_id: String,
    pub seq: i64,
    pub sender: String,
    pub text: String,
    pub created_at: String,
    pub delivered_at: Option<String>,
    pub acknowledged_at: Option<String>,
    /// `queued` | `delivered` | `delivery unknown` (derived, see `Board::message_state`).
    pub state: String,
}

/// One process incarnation of an advisory agent: an orchestrator session of a project (the omp
/// session itself continues across incarnations) or one Challenge.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdvisoryRun {
    pub id: String,
    pub project_id: String,
    pub kind: AdvisoryKind,
    pub status: AdvisoryStatus,
    pub status_note: String,
    pub task_id: Option<String>,
    pub report_id: Option<String>,
    pub claim: String,
    pub requested_by: Option<String>,
    pub tmux_session: String,
    pub dir: String,
    pub model: Option<String>,
    pub permissions: serde_json::Value,
    pub created_by: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub exit_code: Option<i64>,
    pub runner_pid: Option<i64>,
    pub runner_starttime: Option<i64>,
    pub agent_pid: Option<i64>,
    pub agent_starttime: Option<i64>,
    pub boot_id: Option<String>,
    pub activity: String,
    pub activity_at: Option<String>,
    pub last_event_at: Option<String>,
    pub events_offset: i64,
    pub opens: i64,
    /// Chat of an ended worker run: that run.
    #[serde(default)]
    pub source_run_id: Option<String>,
    /// Chat of an ended Challenge: that Challenge.
    #[serde(default)]
    pub source_advisory_id: Option<String>,
    /// Chat: the workspace path it was given ("" when it had none) and how (`read-write` | `none`).
    #[serde(default)]
    pub workspace: String,
    #[serde(default)]
    pub workspace_mode: String,
}

/// A message from the owner (through the board) to a live advisory session.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AdvisoryMessage {
    pub id: String,
    pub advisory_id: String,
    pub project_id: String,
    pub task_id: Option<String>,
    pub seq: i64,
    pub sender: String,
    pub text: String,
    pub created_at: String,
    pub delivered_at: Option<String>,
    pub acknowledged_at: Option<String>,
    /// `steer` (the session was busy) or `nextTurn` (idle), as the extension reported it.
    pub delivery: Option<String>,
    /// `queued` | `delivered` | `delivery unknown` (derived).
    pub state: String,
}

/// A text kept on a task that is not a report: for now the answers of Challenge sessions.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskNote {
    pub id: String,
    pub project_id: String,
    pub task_id: String,
    pub kind: String,
    pub label: String,
    pub body: String,
    pub source_id: Option<String>,
    pub created_by: String,
    pub created_at: String,
}
