//! The board bridge of an orchestrator session.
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
//! This module never creates a `HumanConfirmation`; the core would refuse the privileged actions anyway.

use crate::board::{log_event, Board, MoveOpts, NewTask, ProjectUpdate, TaskUpdate};
use crate::error::{AbError, AbResult};
use crate::model::*;
use crate::runs::StartOpts;
use crate::{conflict, invalid};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Largest request line the bridge reads (a task text, a message).
const MAX_REQUEST_BYTES: usize = 32 * 1024 * 1024;

pub fn actor() -> Actor {
    Actor { kind: "orchestrator".into(), via: "bridge".into() }
}

/// Operations of the orchestrator (the extension registers one tool `board_<op>` for each).
pub const OPERATIONS: &[&str] = &[
    "overview", "task_show", "report_show", "run_show", "run_diff", "artifact_list", "artifact_read", "roots", "history",
    "project_update", "task_create", "task_update", "task_dep", "task_order", "task_move", "decision_open",
    "run_request", "run_request_cancel", "run_message", "challenge_request", "create_project_folder",
];

/// Names a model might try that exist on purpose only for the owner.
const OWNER_ONLY: &[&str] = &[
    "decide", "decision_decide", "decision_supersede", "supersede", "start", "run_start", "approve", "approve_done", "done", "task_done", "force", "task_force",
    "register", "add_repo", "add_repository", "add_folder", "register_path", "stop", "run_stop", "mark", "run_mark", "uncaged", "sql", "query", "db",
];

fn refused(msg: impl Into<String>) -> AbError {
    AbError::ApprovalRequired(msg.into())
}

fn parse<T: DeserializeOwned>(args: &Value) -> AbResult<T> {
    let v = if args.is_null() { json!({}) } else { args.clone() };
    serde_json::from_value(v).map_err(|e| {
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
struct TaskId {
    task_id: String,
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
    /// Create it as `ready` (needs a description or goal and acceptance criteria) instead of an idea.
    ready: Option<bool>,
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

fn run_op(b: &Board, project: &str, op: &str, args: &Value) -> AbResult<Value> {
    let who = actor();
    match op {
        "overview" => {
            let _: NoArgs = parse(args)?;
            Ok(json!({"text": b.render_project_state(project)?}))
        }
        "task_show" => {
            let a: TaskId = parse(args)?;
            let t = own_task(b, project, &a.task_id)?;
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
                status: Some(if a.ready == Some(true) { TaskStatus::Ready } else { TaskStatus::Backlog }),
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
            if !matches!(to, TaskStatus::Backlog | TaskStatus::Ready) {
                return Err(refused(format!("the orchestrator moves tasks between backlog and ready only; {to} is reached through runs and the owner")));
            }
            let o = b.move_task(&who, &a.task_id, to, &MoveOpts { reason: a.reason, force: false, expected_version: a.version }, None)?;
            Ok(serde_json::to_value(o)?)
        }
        "decision_open" => {
            let a: DecisionOpen = parse(args)?;
            if let Some(t) = &a.task_id {
                own_task(b, project, t)?;
            }
            // no outcome and no confirmation: it can only be opened, never decided
            Ok(serde_json::to_value(b.add_decision(&who, project, a.task_id.as_deref(), &a.title, a.body.as_deref().unwrap_or(""), None, None)?)?)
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
            Ok(json!({"request": req, "warnings": pv.warnings, "note": "waiting for the owner's confirmation in the board (Agents view or `agentboard run approve`)"}))
        }
        "run_request_cancel" => {
            let a: RequestId = parse(args)?;
            let r = b.get_start_request(&a.request_id)?;
            own_task(b, project, &r.task_id)?;
            if r.requested_by != who.label() {
                return Err(refused("only start requests made by the orchestrator can be withdrawn by it"));
            }
            b.close_start_request(&who, &a.request_id, "cancelled", None, "withdrawn by the orchestrator", None)?;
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
                format!("{other} is the owner's: the orchestrator cannot decide, start, approve, force, mark done or register paths")
            } else {
                format!("unknown operation {other}")
            };
            Err(refused(msg))
        }
    }
}

/// Execute one request. Never panics, never returns anything but a JSON answer.
pub fn handle(b: &Board, project: &str, req: &Value) -> Value {
    let op = req.get("op").and_then(Value::as_str).unwrap_or("");
    let args = req.get("args").cloned().unwrap_or(Value::Null);
    let res = if !OPERATIONS.contains(&op) {
        Err(run_op(b, project, op, &args).err().unwrap_or_else(|| refused(format!("unknown operation {op}"))))
    } else if req.as_object().is_some_and(|o| o.keys().any(|k| k != "op" && k != "args")) {
        Err(invalid!("a request has only op and args"))
    } else {
        run_op(b, project, op, &args)
    };
    match res {
        Ok(v) => json!({"ok": true, "result": v}),
        Err(e) => {
            if matches!(e, AbError::ApprovalRequired(_)) {
                // audit trail of attempts at what is the owner's
                let _ = crate::db::with_tx(&b.conn, |c| log_event(c, &actor().label(), Some(project), None, None, "orchestrator.refused", &crate::util::clip(&e.to_string(), 300), json!({"op": crate::util::clip(op, 60)})));
            }
            json!({"ok": false, "kind": e.kind(), "error": e.to_string()})
        }
    }
}

fn serve_connection(cfg: crate::config::Config, project: String, stream: UnixStream, stop: Arc<AtomicBool>) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let mut writer = match stream.try_clone() {
        Ok(w) => w,
        Err(_) => return,
    };
    let Ok(board) = Board::open(cfg) else { return };
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => return,
            Ok(_) if line.ends_with(b"\n") => {
                let answer = match serde_json::from_slice::<Value>(&line) {
                    Ok(req) => handle(&board, &project, &req),
                    Err(e) => json!({"ok": false, "kind": "invalid", "error": format!("not JSON: {e}")}),
                };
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
        if line.len() > MAX_REQUEST_BYTES {
            let _ = writer.write_all(b"{\"ok\":false,\"kind\":\"invalid\",\"error\":\"request too large\"}\n");
            return;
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

/// Serve the bridge of one project on `socket` until `stop` is set. The project is fixed here.
pub fn serve(cfg: crate::config::Config, project: String, socket: PathBuf, stop: Arc<AtomicBool>) -> AbResult<std::thread::JoinHandle<()>> {
    if socket.as_os_str().len() > 100 {
        return Err(AbError::Environment(format!("the bridge socket path is too long for a unix socket: {}", socket.display())));
    }
    if let Some(d) = socket.parent() {
        std::fs::create_dir_all(d)?;
    }
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).map_err(|e| AbError::Environment(format!("cannot create the bridge socket {}: {e}", socket.display())))?;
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
                    let (cfg, project, stop) = (cfg.clone(), project.clone(), Arc::clone(&stop));
                    conns.push(std::thread::spawn(move || serve_connection(cfg, project, stream, stop)));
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
