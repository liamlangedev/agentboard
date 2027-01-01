//! The board bridge of an orchestrator session and the read-only knowledge bridge of a worker.
//!
//! The cage of the orchestrator has no database and no `agentboard` binary. The runner process of the
//! session (outside the cage) serves a unix socket that is mounted into the cage; the AgentBoard
//! extension turns each operation below into one tool. Every request is executed here, on the host, as
//! the fixed actor `orchestrator@bridge`, on the ONE project the session belongs to: the project comes from
//! the session record, never from the request, and every id in a request must belong to it.
//!
//! What is deliberately missing: anything that needs the owner. There is no operation that decides,
//! supersedes, starts a run, approves, marks done, forces a transition, registers a path, starts uncaged,
//! widens a mount, or touches another project. Unknown operations and unknown arguments are refused
//! (not ignored), so a crafted request cannot smuggle `force`, `uncaged`, `outcome` or a project id in.
//! The core refuses the privileged actions for this actor as well. What the orchestrator creates are ideas
//! (status `backlog`): it cannot mark a task ready, and `task_update` cannot change a status.
//! Knowledge proposals are likewise unverified until the owner reviews them. Workers use a separate
//! socket with a two-operation allowlist; neither the role nor the session id comes from a request.

use crate::board::{log_event, Board, MoveOpts, NewTask, ProjectUpdate, TaskUpdate};
use crate::compass::{EntryDraft, Section};
use crate::error::{AbError, AbResult};
use crate::knowledge::{KnowledgeDraft, KnowledgeNode};
use crate::model::*;
use crate::runs::StartOpts;
use crate::{conflict, invalid};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Largest request line the bridge reads (a task text, a message).
const MAX_REQUEST_BYTES: usize = 32 * 1024 * 1024;
const MAX_KNOWLEDGE_BYTES: usize = 128 * 1024;
const PAGE_SIZE: usize = 12;
const TEXT_SPAN: usize = 8000;
const EDGE_SPAN: usize = 50;

pub fn actor() -> Actor {
    Actor { kind: "orchestrator".into(), via: "bridge".into() }
}

/// Operations of the orchestrator (the extension registers one tool `board_<op>` for each).
pub const OPERATIONS: &[&str] = &[
    "compass_show", "compass_add", "compass_move", "block_list", "block_add",
    "overview", "task_show", "report_show", "run_show", "run_diff", "artifact_list", "artifact_read", "roots", "history",
    "knowledge_search", "knowledge_get", "knowledge_history", "knowledge_propose", "knowledge_propose_batch", "knowledge_review", "knowledge_context",
    "knowledge_audit", "project_update", "task_create", "task_update", "task_dep", "task_order", "task_move", "task_drop", "decision_open",
    "run_request", "run_request_cancel", "run_message", "challenge_request", "create_project_folder",
];

/// Names a model might try that exist on purpose only for the owner.
const OWNER_ONLY: &[&str] = &[
    "decide", "decision_decide", "decision_supersede", "supersede", "start", "run_start", "approve", "approve_done", "done", "task_done", "force", "task_force",
    "register", "add_repo", "add_repository", "add_folder", "register_path", "stop", "run_stop", "mark", "run_mark", "uncaged", "sql", "query", "db",
    "knowledge_create", "knowledge_update", "knowledge_link", "knowledge_unlink", "knowledge_approve",
];

fn refused(msg: impl Into<String>) -> AbError {
    AbError::ApprovalRequired(msg.into())
}

fn parse<T: DeserializeOwned>(args: &str) -> AbResult<T> {
    serde_json::from_str(args).map_err(|e| {
        let m = e.to_string();
        // an argument that does not exist is an attempt at something this role cannot do
        if m.contains("unknown field") { refused(format!("arguments: {m}")) } else { invalid!("arguments: {m}") }
    })
}

// ------------------------------------------------------------------ scope helpers

fn own_task(b: &Board, project: &str, id: &str) -> AbResult<Task> {
    match b.get_task(id) {
        Ok(t) if t.project_id == project => Ok(t),
        Ok(_) | Err(AbError::NotFound(_)) => Err(AbError::NotFound(format!("task {id} in this project"))),
        Err(e) => Err(e),
    }
}

fn own_run(b: &Board, project: &str, id: &str) -> AbResult<Run> {
    match b.get_run(id) {
        Ok(r) if r.project_id == project => Ok(r),
        Ok(_) | Err(AbError::NotFound(_)) => Err(AbError::NotFound(format!("run {id} in this project"))),
        Err(e) => Err(e),
    }
}

fn own_report(b: &Board, project: &str, id: &str) -> AbResult<Report> {
    match b.get_report(id) {
        Ok(r) if b.get_task(&r.task_id).map(|t| t.project_id == project).unwrap_or(false) => Ok(r),
        Ok(_) | Err(AbError::NotFound(_)) => Err(AbError::NotFound(format!("report {id} in this project"))),
        Err(e) => Err(e),
    }
}

/// A work folder given to a task must be (inside) a folder the owner registered for this project.
fn registered_workdir(b: &Board, project: &str, path: &str) -> AbResult<String> {
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err(invalid!("workdir must be an absolute path"));
    }
    let real = std::fs::canonicalize(p).map_err(|e| invalid!("workdir {path}: {e}"))?;
    for f in b.list_work_folders(project)? {
        if let Ok(root) = std::fs::canonicalize(&f.path) {
            if real.starts_with(&root) {
                return Ok(real.display().to_string());
            }
        }
    }
    Err(refused(format!("workdir {path} is not inside a folder the owner registered for this project (registering folders is the owner's decision)")))
}

/// Read a regular file that really lies below `root`. The directory is written by an agent, which could
/// swap a path for a symlink between the check and the read: the file is opened without following a
/// final symlink and the path that was actually opened is verified afterwards.
fn read_confined(root: &Path, real: &Path) -> AbResult<Vec<u8>> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let not_ok = || refused("not a regular file inside this run's artifacts");
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(real).map_err(|_| not_ok())?;
    if !f.metadata().map(|m| m.is_file()).unwrap_or(false) {
        return Err(not_ok());
    }
    let opened = std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).map_err(|_| not_ok())?;
    if !opened.starts_with(root) {
        return Err(not_ok());
    }
    let mut buf = Vec::new();
    (&f).read_to_end(&mut buf)?;
    Ok(buf)
}

fn run_view(r: &Run) -> Value {
    json!({"id": r.id, "task_id": r.task_id, "status": r.status, "status_note": r.status_note, "harness": r.harness, "model": r.model, "caged": r.caged,
        "branch": r.branch, "base_ref": r.base_ref, "base_commit": r.base_commit, "worktree_path": r.worktree_path, "workdir": r.workdir,
        "created_at": r.created_at, "started_at": r.started_at, "ended_at": r.ended_at, "exit_code": r.exit_code,
        "activity": r.activity, "activity_at": r.activity_at, "last_event_at": r.last_event_at})
}

// ------------------------------------------------------------------ arguments

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Overview {
    #[serde(default)]
    full: bool,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskView {
    #[default]
    Brief,
    Description,
    Inputs,
    Full,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompassAdd {
    section: Section,
    text: String,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    quote: String,
    #[serde(default)]
    reference: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CompassMove {
    id: String,
    section: Section,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    quote: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskShow {
    task_id: String,
    #[serde(default)]
    view: TaskView,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportId {
    report_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunId {
    run_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArtifactRead {
    run_id: String,
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    task_id: Option<String>,
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KnowledgeSearch {
    query: Option<String>,
    kind: Option<String>,
    status: Option<String>,
    limit: Option<usize>,
    #[serde(default)]
    offset: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KnowledgeGet {
    id: String,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    edge_offset: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KnowledgeHistory {
    id: String,
    revision: Option<i64>,
    #[serde(default)]
    offset: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KnowledgeReview {
    #[serde(default)]
    offset: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KnowledgeProposal {
    kind: String,
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    source: String,
    task_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KnowledgeContext {
    task_id: Option<String>,
    role: Option<String>,
    #[serde(default)]
    offset: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectUpdateArgs {
    name: Option<String>,
    description: Option<String>,
    goal: Option<String>,
    architecture: Option<String>,
    version: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskCreate {
    title: String,
    #[serde(rename = "type")]
    task_type: Option<String>,
    description: Option<String>,
    goal: Option<String>,
    inputs: Option<String>,
    constraints: Option<String>,
    acceptance_criteria: Option<String>,
    required_evidence: Option<String>,
    interface_contract: Option<String>,
    repository_id: Option<String>,
    workdir: Option<String>,
    depends_on: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskUpdateArgs {
    task_id: String,
    title: Option<String>,
    #[serde(rename = "type")]
    task_type: Option<String>,
    description: Option<String>,
    goal: Option<String>,
    inputs: Option<String>,
    constraints: Option<String>,
    acceptance_criteria: Option<String>,
    required_evidence: Option<String>,
    interface_contract: Option<String>,
    /// "" clears
    repository_id: Option<String>,
    /// "" clears
    workdir: Option<String>,
    version: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskDep {
    task_id: String,
    depends_on: String,
    action: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskOrder {
    task_id: String,
    to: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskMove {
    task_id: String,
    to: String,
    reason: Option<String>,
    version: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskDrop {
    task_id: String,
    reason: String,
    /// The owner's own words; without them an agent cannot drop a card.
    quote: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionOpen {
    title: String,
    body: Option<String>,
    task_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunRequest {
    task_id: String,
    note: Option<String>,
    base: Option<String>,
    model: Option<String>,
    harness: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestId {
    request_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunMessageArgs {
    run_id: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChallengeRequest {
    claim: String,
    task_id: Option<String>,
    report_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewFolder {
    name: String,
    label: Option<String>,
}

// ------------------------------------------------------------------ operations

fn walk_files(root: &Path, dir: &Path, out: &mut Vec<Value>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let Ok(meta) = std::fs::symlink_metadata(e.path()) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            walk_files(root, &e.path(), out);
        } else if meta.is_file() {
            out.push(json!({"path": e.path().strip_prefix(root).unwrap_or(&e.path()).display().to_string(), "bytes": meta.len()}));
        }
    }
}

// Offsets are Unicode character counts. Advance both fields together, so even long citations
// and earlier revisions are recoverable without exposing unbounded text in a single tool call.
fn text_window(text: &mut String, offset: usize, span: usize) -> bool {
    if offset != 0 {
        let start = text.char_indices().nth(offset).map_or(text.len(), |(i, _)| i);
        text.drain(..start);
    }
    if let Some((end, _)) = text.char_indices().nth(span) {
        text.truncate(end);
        true
    } else {
        false
    }
}

fn node_window(node: &mut KnowledgeNode, offset: usize) -> Option<usize> {
    let more_body = text_window(&mut node.data.body, offset, TEXT_SPAN);
    let more_source = text_window(&mut node.data.source, offset, TEXT_SPAN);
    (more_body || more_source).then(|| offset + TEXT_SPAN)
}

fn previews(rows: &mut [KnowledgeNode], limit: usize) -> &[KnowledgeNode] {
    let count = rows.len().min(limit);
    for node in &mut rows[..count] {
        for s in [&mut node.data.body, &mut node.data.source] {
            if text_window(s, 0, 320) {
                s.push('…');
            }
        }
    }
    &rows[..count]
}

fn preview_page(rows: &mut [KnowledgeNode], offset: usize, limit: usize) -> Value {
    let next = (rows.len() > limit).then(|| offset + limit);
    json!({"nodes": previews(rows, limit), "next_offset": next})
}

fn page_offset(offset: usize) -> AbResult<i64> {
    i64::try_from(offset).map_err(|_| invalid!("knowledge page offset is too large"))
}

fn knowledge_review(b: &Board, project: &str, offset: usize) -> AbResult<Value> {
    // A contradiction is a lead, not a verdict: it can survive resolution of a dispute.
    const N: usize = PAGE_SIZE / 3;
    let start = page_offset(offset)?;
    let mut review = b.knowledge_review_page(project, N as i64 + 1, start)?;
    let mut open = b.knowledge_search(project, "", None, Some("open"), N + 1, offset)?;
    let mut unverified = b.knowledge_search(project, "", None, Some("unverified"), N + 1, offset)?;
    let conflicts = b.knowledge_contradictions_page(project, N as i64 + 1, start)?;
    let more = [review.len(), open.len(), unverified.len(), conflicts.len()].into_iter().any(|len| len > N);
    Ok(json!({
        "review": previews(&mut review, N),
        "open": previews(&mut open, N),
        "unverified": previews(&mut unverified, N),
        "contradictions": &conflicts[..conflicts.len().min(N)],
        "next_offset": more.then(|| offset + N),
    }))
}

// Read the live card, never a second summary that can drift from it. Keep excerpts
// separate from writable fields so they cannot be mistaken for replacement text.
fn task_brief(b: &Board, t: &Task) -> AbResult<Value> {
    use crate::util::clip;
    use rusqlite::OptionalExtension;

    let latest = b.conn.query_row(
        "SELECT * FROM reports WHERE task_id=? AND valid=1 ORDER BY received_at DESC, rowid DESC LIMIT 1",
        [&t.id], crate::board::row_report,
    ).optional()?;
    let progress = latest.and_then(|r| r.body.map(|body| json!({
        "id": r.id, "source": r.source, "received_at": r.received_at,
        "summary_preview": clip(&body.summary, 320),
        "first_open_item": body.open_items.first().map(|s| clip(s, 200)),
    })));
    let mut links = b.conn.prepare(
        "SELECT id, title, status, stale FROM knowledge_nodes WHERE project_id=? AND task_id=?
         ORDER BY updated_at DESC, seq DESC LIMIT 3",
    )?;
    let recent = links.query_map([&t.project_id, &t.id], |r| Ok(json!({
        "id": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?,
        "status": r.get::<_, String>(2)?, "stale": r.get::<_, bool>(3)?,
    })))?.collect::<Result<Vec<_>, _>>()?;
    Ok(json!({
        "view": "brief", "task": {"id": t.id, "version": t.version, "title": t.title,
            "status": t.status, "type": t.task_type, "dependencies": t.dependencies,
            "updated_at": t.updated_at, "blocked_reason_preview": clip(&t.blocked_reason, 200), "dropped": t.dropped},
        "preview": {"goal": clip(&t.goal, 320), "description": clip(&t.description, 480),
            "inputs": clip(&t.inputs, 160), "acceptance_criteria": clip(&t.acceptance_criteria, 360),
            "interface_contract": clip(&t.interface_contract, 240)},
        "latest_report": progress, "recent_knowledge": recent,
        "more": "Use view=description or inputs for exact text; full for all card fields. Never replace a field from a preview."
    }))
}

impl TaskView {
    /// A snapshot of the card itself. CLI and advisory full views add their own run details.
    pub fn card(self, b: &Board, t: &Task) -> AbResult<Value> {
        match self {
            Self::Brief => task_brief(b, t),
            Self::Description => Ok(json!({"id": t.id, "version": t.version, "description": t.description})),
            Self::Inputs => Ok(json!({"id": t.id, "version": t.version, "inputs": t.inputs})),
            Self::Full => Ok(json!({"task": t})),
        }
    }
}

/// Shared, bounded knowledge results for clients that cannot request arbitrary bridge operations.
pub fn knowledge_previews(rows: &mut [KnowledgeNode], offset: usize) -> Value {
    preview_page(rows, offset, PAGE_SIZE)
}

pub fn knowledge_detail(mut node: KnowledgeNode, offset: usize) -> Value {
    let next = node_window(&mut node, offset);
    json!({"node": node, "next_offset": next})
}

fn run_op(b: &Board, project: &str, op: &str, args: &str) -> AbResult<Value> {
    let who = actor();
    match op {
        "compass_show" => {
            let _: NoArgs = parse(args)?;
            Ok(json!({"goal": b.get_project(project)?.goal, "mode": b.project_mode(project)?, "entries": b.compass_entries(project)?}))
        }
        "compass_add" => {
            let a: CompassAdd = parse(args)?;
            Ok(serde_json::to_value(b.compass_add(&who, project, a.section, &EntryDraft { text: a.text, reason: a.reason, quote: a.quote, reference: a.reference })?)?)
        }
        "compass_move" => {
            let a: CompassMove = parse(args)?;
            if b.compass_get(&a.id)?.project_id != project {
                return Err(AbError::NotFound(format!("compass entry {} in this project", a.id)));
            }
            Ok(serde_json::to_value(b.compass_move(&who, &a.id, a.section, &a.reason, &a.quote)?)?)
        }
        "block_list" => {
            let _: NoArgs = parse(args)?;
            Ok(json!({"blocks": b.list_blocks(project)?, "kits": b.block_kits(project)?}))
        }
        "block_add" => Ok(serde_json::to_value(b.add_block(&who, project, parse(args)?)?)?),
        "overview" => {
            let a: Overview = parse(args)?;
            let text = if a.full { b.render_project_state(project)? } else { b.opening_state(project, None)?.0 };
            Ok(json!({"text": text}))
        }
        "task_show" => {
            let a: TaskShow = parse(args)?;
            let t = own_task(b, project, &a.task_id)?;
            if !matches!(a.view, TaskView::Full) {
                return a.view.card(b, &t);
            }
            let runs: Vec<Value> = b.list_runs_for_task(&t.id)?.iter().map(|r| {
                let mut v = run_view(r);
                v["messages"] = serde_json::to_value(b.list_run_messages(&r.id).unwrap_or_default()).unwrap_or(Value::Null);
                v
            }).collect();
            let decisions: Vec<Decision> = b.list_decisions(project, None)?.into_iter().filter(|d| d.task_id.as_deref() == Some(&t.id)).collect();
            Ok(json!({"task": t, "runs": runs, "reports": b.list_reports(&t.id)?, "evidence_issues": b.evidence_issues(&t)?,
                "integration": crate::review::integration_note(b, &t), "decisions": decisions, "notes": b.list_task_notes(&t.id)?}))
        }
        "report_show" => {
            let a: ReportId = parse(args)?;
            Ok(serde_json::to_value(own_report(b, project, &a.report_id)?)?)
        }
        "run_show" => {
            let a: RunId = parse(args)?;
            let r = own_run(b, project, &a.run_id)?;
            let _ = b.ingest_run_output(&r);
            let r = b.get_run(&r.id)?;
            let mut v = run_view(&r);
            v["messages"] = serde_json::to_value(b.list_run_messages(&r.id)?)?;
            v["reports"] = serde_json::to_value(b.list_reports_for_run(&r.id)?)?;
            Ok(v)
        }
        "run_diff" => {
            let a: RunId = parse(args)?;
            let r = own_run(b, project, &a.run_id)?;
            let changes = crate::review::run_changes(b, &r);
            let (diff, truncated) = crate::review::run_diff(b, &r.id, usize::MAX / 2)?;
            Ok(json!({"changes": changes, "diff": diff, "truncated": truncated}))
        }
        "artifact_list" => {
            let a: RunId = parse(args)?;
            let r = own_run(b, project, &a.run_id)?;
            let root = b.cfg.run_dir(&r.id).join("artifacts");
            let mut files = vec![];
            walk_files(&root, &root, &mut files);
            Ok(json!({"run_id": r.id, "files": files}))
        }
        "artifact_read" => {
            let a: ArtifactRead = parse(args)?;
            let r = own_run(b, project, &a.run_id)?;
            let root = std::fs::canonicalize(b.cfg.run_dir(&r.id).join("artifacts")).map_err(|e| AbError::NotFound(format!("artifacts of {}: {e}", r.id)))?;
            let rel = Path::new(&a.path);
            if rel.is_absolute() || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
                return Err(invalid!("path must be relative, without .. or ."));
            }
            let real = std::fs::canonicalize(root.join(rel)).map_err(|_| AbError::NotFound(format!("artifact {}", a.path)))?;
            let bytes = read_confined(&root, &real)?;
            match String::from_utf8(bytes) {
                Ok(text) => Ok(json!({"path": a.path, "text": text})),
                Err(e) => Err(invalid!("{} is a binary file ({} bytes); it is not shown as text", a.path, e.as_bytes().len())),
            }
        }
        "roots" => {
            let _: NoArgs = parse(args)?;
            Ok(json!({"repositories": b.list_repositories(project)?, "folders": b.list_work_folders(project)?,
            "worktrees": b.cfg.worktree_root().join(project).display().to_string(), "new_project_folders_go_to": b.cfg.projects_root().display().to_string()}))
        }
        "history" => {
            let a: History = parse(args)?;
            if let Some(t) = &a.task_id {
                own_task(b, project, t)?;
            }
            Ok(serde_json::to_value(b.list_events(Some(project), a.task_id.as_deref(), None, a.limit.unwrap_or(100).clamp(1, 1000), 0)?)?)
        }
        "knowledge_search" => {
            let a: KnowledgeSearch = parse(args)?;
            let limit = a.limit.unwrap_or(PAGE_SIZE).clamp(1, PAGE_SIZE);
            let mut rows = b.knowledge_search(project, a.query.as_deref().unwrap_or(""), a.kind.as_deref(), a.status.as_deref(), limit + 1, a.offset)?;
            Ok(preview_page(&mut rows, a.offset, limit))
        }
        "knowledge_get" => {
            let a: KnowledgeGet = parse(args)?;
            let mut node = b.knowledge_get(project, &a.id)?;
            let next = node_window(&mut node, a.offset);
            let edges = b.knowledge_edges_page(project, &a.id, EDGE_SPAN as i64 + 1, page_offset(a.edge_offset)?)?;
            let next_edge = (edges.len() > EDGE_SPAN).then(|| a.edge_offset + EDGE_SPAN);
            Ok(json!({"node": node, "edges": &edges[..edges.len().min(EDGE_SPAN)], "next_offset": next, "next_edge_offset": next_edge}))
        }
        "knowledge_history" => {
            let a: KnowledgeHistory = parse(args)?;
            if let Some(revision) = a.revision {
                let mut node = b.knowledge_revision(project, &a.id, revision)?;
                let next = node_window(&mut node, a.offset);
                Ok(json!({"node": node, "next_offset": next}))
            } else {
                let mut rows = b.knowledge_history_page(project, &a.id, PAGE_SIZE as i64 + 1, page_offset(a.offset)?)?;
                Ok(preview_page(&mut rows, a.offset, PAGE_SIZE))
            }
        }
        "knowledge_review" => {
            let a: KnowledgeReview = parse(args)?;
            knowledge_review(b, project, a.offset)
        }
        "knowledge_audit" => crate::maintenance::bridge_page(b, project, parse(args)?),
        "knowledge_context" => {
            let a: KnowledgeContext = parse(args)?;
            if let Some(id) = &a.task_id {
                own_task(b, project, id)?;
            }
            let mut text = b.knowledge_context(project, a.task_id.as_deref(), a.role.as_deref().unwrap_or("auto"))?;
            // Custom task profiles may be larger than one bridge response.
            if !text.is_char_boundary(a.offset) {
                return Err(invalid!("expected a byte offset from the previous context page"));
            }
            text.drain(..a.offset);
            let next = if text.len() > MAX_KNOWLEDGE_BYTES {
                let end = text.floor_char_boundary(MAX_KNOWLEDGE_BYTES - 128);
                text.truncate(end);
                let next = a.offset + end;
                text.push_str(&format!("\n[More context: repeat board_knowledge_context with offset {next}.]"));
                Some(next)
            } else {
                None
            };
            let mut result = json!({"next_offset": next});
            result["text"] = Value::String(text);
            Ok(result)
        }
        "knowledge_propose" => {
            let a: KnowledgeProposal = parse(args)?;
            if let Some(id) = &a.task_id {
                own_task(b, project, id)?;
            }
            let node = b.knowledge_create(&who, project, KnowledgeDraft {
                kind: a.kind, title: a.title, body: a.body, source: a.source, task_id: a.task_id, status: "proposed".into(),
            })?;
            Ok(json!({"id": node.id, "revision": node.revision, "status": node.data.status, "stale": node.stale, "author": node.author, "note": "Unverified proposal awaiting owner review."}))
        }
        "project_update" => {
            let a: ProjectUpdateArgs = parse(args)?;
            let p = b.update_project(&who, project, &ProjectUpdate { name: a.name, description: a.description, goal: a.goal, architecture: a.architecture }, a.version)?;
            Ok(serde_json::to_value(p)?)
        }
        "task_create" => {
            let a: TaskCreate = parse(args)?;
            let workdir = match a.workdir.as_deref().filter(|w| !w.is_empty()) {
                Some(w) => Some(registered_workdir(b, project, w)?),
                None => None,
            };
            let deps = a.depends_on.unwrap_or_default();
            for d in &deps {
                own_task(b, project, d)?;
            }
            let t = b.create_task(&who, &NewTask {
                project_id: project.into(),
                title: a.title,
                task_type: a.task_type.as_deref().map(TaskType::parse).transpose()?,
                description: a.description.unwrap_or_default(),
                goal: a.goal.unwrap_or_default(),
                inputs: a.inputs.unwrap_or_default(),
                constraints: a.constraints.unwrap_or_default(),
                acceptance_criteria: a.acceptance_criteria.unwrap_or_default(),
                required_evidence: a.required_evidence.unwrap_or_default(),
                interface_contract: a.interface_contract.unwrap_or_default(),
                status: Some(TaskStatus::Backlog),
                repository_id: a.repository_id.filter(|r| !r.is_empty()),
                workdir,
                dependencies: deps,
            })?;
            Ok(serde_json::to_value(t)?)
        }
        "task_update" => {
            let a: TaskUpdateArgs = parse(args)?;
            let t = own_task(b, project, &a.task_id)?;
            if t.status == TaskStatus::Done {
                return Err(conflict!("task {} is done; its text is closed (the owner can reopen it)", t.id));
            }
            let workdir = match a.workdir.as_deref() {
                None => None,
                Some("") => Some(None),
                Some(w) => Some(Some(registered_workdir(b, project, w)?)),
            };
            let u = TaskUpdate {
                title: a.title,
                task_type: a.task_type.as_deref().map(TaskType::parse).transpose()?,
                description: a.description,
                goal: a.goal,
                inputs: a.inputs,
                constraints: a.constraints,
                acceptance_criteria: a.acceptance_criteria,
                required_evidence: a.required_evidence,
                interface_contract: a.interface_contract,
                repository_id: a.repository_id.map(|r| if r.is_empty() { None } else { Some(r) }),
                workdir,
            };
            Ok(serde_json::to_value(b.update_task(&who, &t.id, &u, a.version)?)?)
        }
        "task_dep" => {
            let a: TaskDep = parse(args)?;
            own_task(b, project, &a.task_id)?;
            own_task(b, project, &a.depends_on)?;
            let t = match a.action.as_str() {
                "add" => b.add_dependency(&who, &a.task_id, &a.depends_on)?,
                "remove" => b.remove_dependency(&who, &a.task_id, &a.depends_on)?,
                other => return Err(invalid!("action must be add or remove, not {other}")),
            };
            Ok(serde_json::to_value(t)?)
        }
        "task_order" => {
            let a: TaskOrder = parse(args)?;
            own_task(b, project, &a.task_id)?;
            Ok(serde_json::to_value(b.reorder_task(&who, &a.task_id, QueueMove::parse(&a.to)?)?)?)
        }
        "task_move" => {
            let a: TaskMove = parse(args)?;
            own_task(b, project, &a.task_id)?;
            let to = TaskStatus::parse(&a.to)?;
            if to != TaskStatus::Backlog {
                return Err(refused(format!("the orchestrator can only move a task back to backlog (idea); {to} is reached through the owner and runs")));
            }
            let o = b.move_task(&who, &a.task_id, to, &MoveOpts { reason: a.reason, force: false, expected_version: a.version })?;
            Ok(serde_json::to_value(o)?)
        }
        "task_drop" => {
            let a: TaskDrop = parse(args)?;
            own_task(b, project, &a.task_id)?;
            Ok(serde_json::to_value(b.drop_task(&who, &a.task_id, &a.reason, &a.quote)?)?)
        }
        "decision_open" => {
            let a: DecisionOpen = parse(args)?;
            if let Some(t) = &a.task_id {
                own_task(b, project, t)?;
            }
            // no outcome: it can only be opened, never decided
            Ok(serde_json::to_value(b.add_decision(&who, project, a.task_id.as_deref(), &a.title, a.body.as_deref().unwrap_or(""), None)?)?)
        }
        "run_request" => {
            let a: RunRequest = parse(args)?;
            own_task(b, project, &a.task_id)?;
            let opts = StartOpts {
                base_ref: a.base.filter(|s| !s.is_empty()),
                uncaged: false,
                extra_ro: vec![],
                extra_rw: vec![],
                model: a.model.filter(|s| !s.is_empty()),
                open_terminal: false,
                harness: a.harness.as_deref().filter(|s| !s.is_empty()).map(Harness::parse).transpose()?,
            };
            let pv = b.start_preview(&a.task_id, &opts)?;
            if !pv.blockers.is_empty() {
                return Err(conflict!("the owner could not start this task now: {}", pv.blockers.join("; ")));
            }
            let req = b.create_start_request(&who, &a.task_id, serde_json::to_value(&opts)?, a.note.as_deref().unwrap_or(""))?;
            Ok(json!({"request": req, "warnings": pv.warnings, "note": "waiting for the owner, who starts it from the board (Agents view or `agentboard run approve`)"}))
        }
        "run_request_cancel" => {
            let a: RequestId = parse(args)?;
            let r = b.get_start_request(&a.request_id)?;
            own_task(b, project, &r.task_id)?;
            if r.requested_by != who.label() {
                return Err(refused("only start requests made by the orchestrator can be withdrawn by it"));
            }
            b.close_start_request(&who, &a.request_id, "cancelled", None, "withdrawn by the orchestrator")?;
            Ok(json!({"cancelled": a.request_id}))
        }
        "run_message" => {
            let a: RunMessageArgs = parse(args)?;
            own_run(b, project, &a.run_id)?;
            Ok(serde_json::to_value(b.send_run_message(&who, &a.run_id, &a.text)?)?)
        }
        "challenge_request" => {
            let a: ChallengeRequest = parse(args)?;
            let subject = a.report_id.or(a.task_id).ok_or_else(|| invalid!("give task_id or report_id"))?;
            let c = b.create_challenge(&who, Some(project), &subject, &a.claim)?;
            Ok(json!({"challenge": c.id, "status": c.status, "note": "waiting for the owner, who starts it from the board after reading the preview"}))
        }
        "create_project_folder" => {
            let a: NewFolder = parse(args)?;
            let r = b.create_project_folder(&who, project, &a.name, a.label.as_deref().unwrap_or(""))?;
            Ok(json!({"repository": r, "note": "created, initialised with an empty first commit and registered; it is readable for you after the next open, and workers get worktrees of it now"}))
        }
        other => {
            let msg = if OWNER_ONLY.contains(&other) {
                format!("{other} is the owner's: the orchestrator cannot decide, start, approve, force, mark done, register paths or curate knowledge")
            } else {
                format!("unknown operation {other}")
            };
            Err(refused(msg))
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Orchestrator,
    Worker,
}

/// Execute an orchestrator request directly, without a running advisory session.
pub fn handle(b: &Board, project: &str, req: &Value) -> Value {
    handle_request(b, project, req.to_string().as_bytes(), Role::Orchestrator, None)
}

// Keep arguments on the wire until the operation's strict schema parses them. Going
// through Value first would discard duplicate keys, including conflicting item fields.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request<'a> {
    op: String,
    #[serde(borrow, default)]
    args: Option<&'a serde_json::value::RawValue>,
}

fn handle_request(b: &Board, project: &str, line: &[u8], role: Role, session: Option<&str>) -> Value {
    let req = match serde_json::from_slice::<Request>(line) {
        Ok(req) if line.trim_ascii_start().starts_with(b"{") => req,
        Ok(_) => return json!({"ok":false,"kind":"invalid","error":"expected a request object"}),
        Err(e) => return json!({"ok":false,"kind":"invalid","error":crate::util::clip(&e.to_string(), 2048)}),
    };
    let op = req.op.as_str();
    let args = req.args.map_or("{}", |a| a.get());
    // Check *before* dispatch, including for newly added operations and forged socket requests.
    let res = if role == Role::Worker && !matches!(op, "knowledge_search" | "knowledge_get") {
        Err(refused("a worker may only search and read project knowledge"))
    } else if !args.starts_with('{') {
        Err(invalid!("arguments must be a JSON object"))
    } else if op == "knowledge_propose_batch" {
        // The provenance names the host-selected session, never one from the request.
        parse(args).and_then(|a| b.knowledge_propose_batch(&actor(), project, session, a)).map(|c| crate::extraction::batch_receipt(&c))
    } else {
        run_op(b, project, op, args)
    };
    let res = res.and_then(|result| {
        if op.starts_with("knowledge_") && !matches!(op, "knowledge_propose" | "knowledge_propose_batch") {
            // Match the exact rendering returned to the model, not an unrestricted copy of a node.
            let text = match result.get("text").and_then(Value::as_str) {
                Some(text) => Cow::Borrowed(text),
                None => Cow::Owned(serde_json::to_string_pretty(&result)?),
            };
            if text.len() > MAX_KNOWLEDGE_BYTES {
                return Err(invalid!("knowledge response exceeds {MAX_KNOWLEDGE_BYTES} bytes"));
            }
            if let Some(id) = session {
                b.record_context(project, id, op, &text)?;
            }
        }
        Ok(result)
    });
    match res {
        Ok(v) => {
            let mut reply = json!({"ok": true});
            reply["result"] = v;
            reply
        }
        Err(e) => {
            let message = e.to_string();
            if matches!(e, AbError::ApprovalRequired(_)) {
                let (actor, event) = match role {
                    Role::Worker => ("worker@bridge", "worker.refused"),
                    Role::Orchestrator => ("orchestrator@bridge", "orchestrator.refused"),
                };
                let _ = crate::db::with_tx(&b.conn, |c| log_event(c, actor, Some(project), None, None, event, &crate::util::clip(&message, 300), json!({"op": crate::util::clip(op, 60)})));
            }
            json!({"ok": false, "kind": e.kind(), "error": crate::util::clip(&message, 2048)})
        }
    }
}

fn serve_connection(cfg: crate::config::Config, project: String, stream: UnixStream, stop: Arc<AtomicBool>, session: String, role: Role) {
    use std::io::Read;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let mut writer = match stream.try_clone() {
        Ok(w) => w,
        Err(_) => return,
    };
    let Ok(board) = Board::open(cfg) else { return };
    let _ = writer.set_write_timeout(Some(Duration::from_secs(5)));
    let max_request = if role == Role::Worker { 8192 } else { MAX_REQUEST_BYTES };
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let mut bounded = reader.by_ref().take((max_request + 1 - line.len()) as u64);
        match bounded.read_until(b'\n', &mut line) {
            Ok(0) => return,
            Ok(_) if line.len() > max_request => {
                let _ = writer.write_all(b"{\"ok\":false,\"kind\":\"invalid\",\"error\":\"request too large\"}\n");
                return;
            }
            Ok(_) if line.ends_with(b"\n") => {
                let answer = handle_request(&board, &project, &line, role, Some(&session));
                line.clear();
                let mut out = answer.to_string();
                out.push('\n');
                if writer.write_all(out.as_bytes()).is_err() {
                    return;
                }
            }
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
    }
}

fn peer_is_me(stream: &UnixStream) -> bool {
    use std::os::fd::AsRawFd;
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe { libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, &mut cred as *mut _ as *mut libc::c_void, &mut len) };
    rc == 0 && cred.uid == unsafe { libc::getuid() }
}

/// Serve the advisory bridge with a host-selected project and session for every connection.
pub fn serve_for_session(cfg: crate::config::Config, project: String, socket: PathBuf, stop: Arc<AtomicBool>, session: String) -> AbResult<std::thread::JoinHandle<()>> {
    serve_bridge(cfg, project, socket, stop, session, Role::Orchestrator)
}

/// Workers never have access to the orchestrator's tools, even over the raw socket.
pub fn serve_worker(cfg: crate::config::Config, project: String, socket: PathBuf, stop: Arc<AtomicBool>, session: String) -> AbResult<std::thread::JoinHandle<()>> {
    serve_bridge(cfg, project, socket, stop, session, Role::Worker)
}

fn bind_socket(socket: &Path) -> std::io::Result<UnixListener> {
    use std::os::fd::AsRawFd;
    // The cage mounts this directory under a short path, but the host path can exceed sun_path.
    if socket.as_os_str().len() > 100 {
        if let (Some(parent), Some(name)) = (socket.parent(), socket.file_name()) {
            let dir = std::fs::File::open(parent)?;
            return UnixListener::bind(Path::new(&format!("/proc/self/fd/{}", dir.as_raw_fd())).join(name));
        }
    }
    UnixListener::bind(socket)
}

fn serve_bridge(cfg: crate::config::Config, project: String, socket: PathBuf, stop: Arc<AtomicBool>, session: String, role: Role) -> AbResult<std::thread::JoinHandle<()>> {
    if let Some(d) = socket.parent() {
        std::fs::create_dir_all(d)?;
    }
    let _ = std::fs::remove_file(&socket);
    let listener = bind_socket(&socket).map_err(|e| AbError::Environment(format!("cannot create the bridge socket {}: {e}", socket.display())))?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600));
    }
    listener.set_nonblocking(true)?;
    Ok(std::thread::spawn(move || {
        let mut conns = vec![];
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    if !peer_is_me(&stream) {
                        continue;
                    }
                    let (cfg, project, stop, session) = (cfg.clone(), project.clone(), Arc::clone(&stop), session.clone());
                    conns.push(std::thread::spawn(move || serve_connection(cfg, project, stream, stop, session, role)));
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
                Err(_) => std::thread::sleep(Duration::from_millis(200)),
            }
        }
        for c in conns {
            let _ = c.join();
        }
        let _ = std::fs::remove_file(&socket);
    }))
}
