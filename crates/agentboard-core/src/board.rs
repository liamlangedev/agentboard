//! The board: projects, repositories, tasks, decisions, transitions and the
//! audit/event log. GUI, CLI and runner all go through this type, so the rules
//! live in exactly one place.

use crate::config::Config;
use crate::db::{self, with_tx};
use crate::error::{AbError, AbResult};
use crate::ids::{check_id, new_id, IdKind};
use crate::model::*;
use crate::util::now;
use crate::{conflict, git, invalid};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::json;
use std::path::{Path, PathBuf};

pub struct Board {
    pub conn: Connection,
    pub cfg: Config,
}

/// Who may register a path: the user, or the host having just created the folder itself (the one
/// registration the orchestrator can trigger, see `create_project_folder`).
enum RegistrationGate {
    User,
    HostCreatedFolder,
}

/// Privileged actions (decide, start, force, approve done, register a path) belong to the actor `user`.
/// The actor is an audit label supplied by the caller: it keeps the orchestrator and agents
/// honest, it is not protection against another process of the same OS user (see docs/security.md).
pub(crate) fn require_user(actor: &Actor, what: &str) -> AbResult<()> {
    if actor.is_user() {
        Ok(())
    } else {
        Err(AbError::ApprovalRequired(format!("{what} is the owner's action; {} may not do it", actor.label())))
    }
}

pub const MAX_TITLE: usize = 200;
pub const MAX_TEXT: usize = 20_000;

pub(crate) fn check_text(field: &str, s: &str, max: usize) -> AbResult<()> {
    if s.chars().count() > max {
        return Err(invalid!("{field} is too long (max {max} characters)"));
    }
    if s.chars().any(|c| c == '\0') {
        return Err(invalid!("{field} contains NUL characters"));
    }
    Ok(())
}

#[derive(Clone, Debug, Default)]
pub struct NewTask {
    pub project_id: String,
    pub title: String,
    pub task_type: Option<TaskType>,
    pub description: String,
    pub goal: String,
    pub inputs: String,
    pub constraints: String,
    pub acceptance_criteria: String,
    pub required_evidence: String,
    pub interface_contract: String,
    pub status: Option<TaskStatus>,
    pub repository_id: Option<String>,
    pub workdir: Option<String>,
    pub dependencies: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct TaskUpdate {
    pub title: Option<String>,
    pub task_type: Option<TaskType>,
    pub description: Option<String>,
    pub goal: Option<String>,
    pub inputs: Option<String>,
    pub constraints: Option<String>,
    pub acceptance_criteria: Option<String>,
    pub required_evidence: Option<String>,
    pub interface_contract: Option<String>,
    /// Some(None) clears the repository.
    pub repository_id: Option<Option<String>>,
    pub workdir: Option<Option<String>>,
}

#[derive(Clone, Debug, Default)]
pub struct ProjectUpdate {
    pub name: Option<String>,
    pub description: Option<String>,
    pub goal: Option<String>,
    pub architecture: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct MoveOpts {
    pub reason: Option<String>,
    /// Allow a non-standard transition. Owner only; needs a reason.
    pub force: bool,
    pub expected_version: Option<i64>,
}

/// Result of a transition, including warnings the UI must show.
#[derive(Clone, Debug, serde::Serialize)]
pub struct MoveOutcome {
    pub task: Task,
    pub from: TaskStatus,
    pub warnings: Vec<String>,
}

fn row_project(r: &Row) -> rusqlite::Result<Project> {
    Ok(Project {
        id: r.get("id")?,
        name: r.get("name")?,
        description: r.get("description")?,
        goal: r.get("goal")?,
        architecture: r.get("architecture")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
        version: r.get("version")?,
    })
}

fn row_repo(r: &Row) -> rusqlite::Result<Repository> {
    Ok(Repository {
        id: r.get("id")?,
        project_id: r.get("project_id")?,
        path: r.get("path")?,
        label: r.get("label")?,
        default_base: r.get("default_base")?,
        created_at: r.get("created_at")?,
    })
}

fn parse_enum<T>(s: String, f: fn(&str) -> AbResult<T>) -> rusqlite::Result<T> {
    f(&s).map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}

fn row_task(r: &Row) -> rusqlite::Result<Task> {
    Ok(Task {
        id: r.get("id")?,
        project_id: r.get("project_id")?,
        title: r.get("title")?,
        task_type: parse_enum(r.get("type")?, TaskType::parse)?,
        description: r.get("description")?,
        goal: r.get("goal")?,
        inputs: r.get("inputs")?,
        constraints: r.get("constraints")?,
        acceptance_criteria: r.get("acceptance_criteria")?,
        required_evidence: r.get("required_evidence")?,
        interface_contract: r.get("interface_contract")?,
        status: parse_enum(r.get("status")?, TaskStatus::parse)?,
        blocked_reason: r.get("blocked_reason")?,
        repository_id: r.get("repository_id")?,
        workdir: r.get("workdir")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
        status_changed_at: r.get("status_changed_at")?,
        version: r.get("version")?,
        dependencies: vec![],
        position: r.get("position")?,
        created_by: r.get("created_by")?,
        agent_touched_by: r.get("agent_touched_by")?,
        agent_touched_at: r.get("agent_touched_at")?,
        seen_by_owner_at: r.get("seen_by_owner_at")?,
        dropped: None,
    })
}

/// Blocked tasks sit in the "in progress" lane, so they share its queue.
fn queue_lane(s: TaskStatus) -> TaskStatus {
    if s == TaskStatus::Blocked { TaskStatus::InProgress } else { s }
}

fn row_decision(r: &Row) -> rusqlite::Result<Decision> {
    Ok(Decision {
        id: r.get("id")?,
        project_id: r.get("project_id")?,
        task_id: r.get("task_id")?,
        knowledge_id: r.get("knowledge_id")?,
        title: r.get("title")?,
        body: r.get("body")?,
        status: parse_enum(r.get("status")?, DecisionStatus::parse)?,
        outcome: r.get("outcome")?,
        created_by: r.get("created_by")?,
        created_at: r.get("created_at")?,
        decided_at: r.get("decided_at")?,
        decided_by: r.get("decided_by")?,
        agent_touched_by: r.get("agent_touched_by")?,
        agent_touched_at: r.get("agent_touched_at")?,
        seen_by_owner_at: r.get("seen_by_owner_at")?,
    })
}

pub(crate) fn row_run(r: &Row) -> rusqlite::Result<Run> {
    let perms: String = r.get("permissions")?;
    Ok(Run {
        id: r.get("id")?,
        task_id: r.get("task_id")?,
        project_id: r.get("project_id")?,
        status: parse_enum(r.get("status")?, RunStatus::parse)?,
        status_note: r.get("status_note")?,
        caged: r.get::<_, i64>("caged")? != 0,
        permissions: serde_json::from_str(&perms).unwrap_or(serde_json::Value::Null),
        tmux_session: r.get("tmux_session")?,
        workdir: r.get("workdir")?,
        repository_id: r.get("repository_id")?,
        worktree_path: r.get("worktree_path")?,
        branch: r.get("branch")?,
        base_ref: r.get("base_ref")?,
        base_commit: r.get("base_commit")?,
        model: r.get("model")?,
        created_by: r.get("created_by")?,
        created_at: r.get("created_at")?,
        started_at: r.get("started_at")?,
        ended_at: r.get("ended_at")?,
        exit_code: r.get("exit_code")?,
        runner_pid: r.get("runner_pid")?,
        runner_starttime: r.get("runner_starttime")?,
        pi_pid: r.get("pi_pid")?,
        pi_starttime: r.get("pi_starttime")?,
        boot_id: r.get("boot_id")?,
        harness: parse_enum(r.get("harness")?, Harness::parse)?,
        resumed_from: r.get("resumed_from")?,
        activity: r.get("activity")?,
        activity_at: r.get("activity_at")?,
        last_event_at: r.get("last_event_at")?,
        events_offset: r.get("events_offset")?,
    })
}

pub(crate) fn row_report(r: &Row) -> rusqlite::Result<Report> {
    let body: Option<String> = r.get("body")?;
    let valid = r.get::<_, i64>("valid")? != 0;
    Ok(Report {
        id: r.get("id")?,
        run_id: r.get("run_id")?,
        task_id: r.get("task_id")?,
        source: r.get("source")?,
        source_file: r.get("source_file")?,
        received_at: r.get("received_at")?,
        valid,
        rejection_reason: r.get("rejection_reason")?,
        body: if valid { body.and_then(|b| serde_json::from_str(&b).ok()) } else { None },
    })
}

fn row_event(r: &Row) -> rusqlite::Result<Event> {
    let data: String = r.get("data")?;
    Ok(Event {
        id: r.get("id")?,
        ts: r.get("ts")?,
        actor: r.get("actor")?,
        project_id: r.get("project_id")?,
        task_id: r.get("task_id")?,
        run_id: r.get("run_id")?,
        kind: r.get("kind")?,
        message: r.get("message")?,
        data: serde_json::from_str(&data).unwrap_or(serde_json::Value::Null),
    })
}

fn row_request(r: &Row) -> rusqlite::Result<StartRequest> {
    let opts: String = r.get("options")?;
    Ok(StartRequest {
        id: r.get("id")?,
        task_id: r.get("task_id")?,
        requested_by: r.get("requested_by")?,
        requested_at: r.get("requested_at")?,
        options: serde_json::from_str(&opts).unwrap_or(serde_json::Value::Null),
        status: r.get("status")?,
        decided_at: r.get("decided_at")?,
        decided_by: r.get("decided_by")?,
        run_id: r.get("run_id")?,
        note: r.get("note")?,
    })
}

/// Append an entry to the audit/event log. Called inside the same transaction
/// as the mutation it documents.
#[allow(clippy::too_many_arguments)]
pub fn log_event(
    conn: &Connection,
    actor: &str,
    project_id: Option<&str>,
    task_id: Option<&str>,
    run_id: Option<&str>,
    kind: &str,
    message: &str,
    data: serde_json::Value,
) -> AbResult<()> {
    let ts = now();
    conn.execute(
        "INSERT INTO events (ts, actor, project_id, task_id, run_id, kind, message, data) VALUES (?,?,?,?,?,?,?,?)",
        params![ts, actor, project_id, task_id, run_id, kind, message, data.to_string()],
    )?;
    // Whatever an agent (anything but the owner and the host's runner) creates or changes on a task or a
    // decision is marked, so the board shows it as new until the owner opens it.
    let actor_kind = actor.split('@').next().unwrap_or(actor);
    if !matches!(actor_kind, "user" | "runner") {
        if let (Some(t), true) = (task_id, kind.starts_with("task.")) {
            conn.execute("UPDATE tasks SET agent_touched_by=?, agent_touched_at=?, seen_by_owner_at=NULL WHERE id=?", params![actor_kind, ts, t])?;
        }
        if kind.starts_with("decision.") {
            if let Some(d) = data.get("decision_id").and_then(|v| v.as_str()) {
                conn.execute("UPDATE decisions SET agent_touched_by=?, agent_touched_at=?, seen_by_owner_at=NULL WHERE id=?", params![actor_kind, ts, d])?;
            }
        }
    }
    Ok(())
}

fn canonical_dir(path: &str) -> AbResult<PathBuf> {
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err(invalid!("path must be absolute: {path}"));
    }
    let c = std::fs::canonicalize(p).map_err(|e| invalid!("path {path}: {e}"))?;
    if !c.is_dir() {
        return Err(invalid!("{} is not a directory", c.display()));
    }
    Ok(c)
}

/// What a task still lacks before it may count as "ready" (well defined).
pub fn missing_for_ready(description: &str, goal: &str, acceptance: &str) -> Vec<&'static str> {
    let mut m = vec![];
    if description.trim().is_empty() && goal.trim().is_empty() {
        m.push("what should be done (description or goal)");
    }
    if acceptance.trim().is_empty() {
        m.push("how to know it is done (acceptance criteria)");
    }
    m
}

impl Board {
    pub fn open(cfg: Config) -> AbResult<Board> {
        let conn = db::open(&cfg.db_path())?;
        Ok(Board { conn, cfg })
    }

    pub fn open_default() -> AbResult<Board> {
        Board::open(Config::load()?)
    }

    /// Cheap change detector: changes whenever another connection commits.
    pub fn data_version(&self) -> i64 {
        self.conn.query_row("PRAGMA data_version", [], |r| r.get(0)).unwrap_or(0)
    }

    // ---------------------------------------------------------------- projects

    pub fn create_project(&self, actor: &Actor, name: &str, description: &str, goal: &str) -> AbResult<Project> {
        let name = name.trim();
        if name.is_empty() {
            return Err(invalid!("project name must not be empty"));
        }
        check_text("name", name, MAX_TITLE)?;
        check_text("description", description, MAX_TEXT)?;
        check_text("goal", goal, MAX_TEXT)?;
        let id = new_id(IdKind::Project);
        let ts = now();
        with_tx(&self.conn, |c| {
            c.execute(
                "INSERT INTO projects (id,name,description,goal,architecture,created_at,updated_at) VALUES (?,?,?,?,'',?,?)",
                params![id, name, description, goal, ts, ts],
            )?;
            // a new project starts by finding out what it is about; the owner switches to build
            c.execute("INSERT INTO project_modes(project_id,mode,updated_at) VALUES(?,'explore',?)", params![id, ts])?;
            log_event(c, &actor.label(), Some(&id), None, None, "project.created", name, json!({}))
        })?;
        self.get_project(&id)
    }

    pub fn list_projects(&self) -> AbResult<Vec<Project>> {
        self.projects_by_archive(false)
    }

    pub fn archived_projects(&self) -> AbResult<Vec<Project>> {
        self.projects_by_archive(true)
    }

    fn projects_by_archive(&self, archived: bool) -> AbResult<Vec<Project>> {
        let mut st = self.conn.prepare(
            "SELECT * FROM projects WHERE (id IN (SELECT project_id FROM archived_projects)) = ? ORDER BY name COLLATE NOCASE, id"
        )?;
        let v = st.query_map([archived], row_project)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// Archiving hides a project from default lists; direct references and its history still work.
    pub fn set_project_archived(&self, actor: &Actor, project: &str, archived: bool) -> AbResult<()> {
        require_user(actor, "archiving or restoring a project")?;
        with_tx(&self.conn, |c| {
            self.get_project(project)?;
            let changed = if archived {
                if !self.list_runs(Some(project), true)?.is_empty()
                    || self.list_advisory(Some(project), None)?.iter().any(|a| a.status.is_active()) {
                    return Err(conflict!("cannot archive a project with an active session"));
                }
                c.execute("INSERT OR IGNORE INTO archived_projects(project_id) VALUES (?)", [project])?
            } else {
                c.execute("DELETE FROM archived_projects WHERE project_id=?", [project])?
            };
            if changed > 0 {
                let kind = if archived { "project.archived" } else { "project.restored" };
                log_event(c, &actor.label(), Some(project), None, None, kind, "", json!({}))?;
            }
            Ok(())
        })
    }

    pub fn get_project(&self, id: &str) -> AbResult<Project> {
        check_id(IdKind::Project, id)?;
        self.conn
            .query_row("SELECT * FROM projects WHERE id=?", [id], row_project)
            .optional()?
            .ok_or_else(|| AbError::NotFound(format!("project {id}")))
    }

    pub fn update_project(&self, actor: &Actor, id: &str, u: &ProjectUpdate, expected_version: Option<i64>) -> AbResult<Project> {
        let p = self.get_project(id)?;
        if let Some(v) = expected_version {
            if v != p.version {
                return Err(conflict!("project {id} was modified concurrently (version {} != expected {v})", p.version));
            }
        }
        let name = u.name.clone().unwrap_or(p.name.clone());
        if name.trim().is_empty() {
            return Err(invalid!("project name must not be empty"));
        }
        check_text("name", &name, MAX_TITLE)?;
        let description = u.description.clone().unwrap_or(p.description.clone());
        let goal = u.goal.clone().unwrap_or(p.goal.clone());
        let arch = u.architecture.clone().unwrap_or(p.architecture.clone());
        for (f, s) in [("description", &description), ("goal", &goal), ("architecture", &arch)] {
            check_text(f, s, MAX_TEXT)?;
        }
        let mut changed = vec![];
        if name != p.name { changed.push("name") }
        if description != p.description { changed.push("description") }
        if goal != p.goal { changed.push("goal") }
        if arch != p.architecture { changed.push("architecture") }
        with_tx(&self.conn, |c| {
            let n = c.execute(
                "UPDATE projects SET name=?,description=?,goal=?,architecture=?,updated_at=?,version=version+1 WHERE id=? AND version=?",
                params![name.trim(), description, goal, arch, now(), id, p.version],
            )?;
            if n == 0 {
                return Err(conflict!("project {id} was modified concurrently"));
            }
            log_event(c, &actor.label(), Some(id), None, None, "project.updated", &changed.join(", "), json!({"fields": changed}))
        })?;
        self.get_project(id)
    }

    // ------------------------------------------------------------ repositories

    /// Register an existing git repository. The repository is only read; it is
    /// not moved, initialized or modified.
    ///
    /// Registering widens what agents can read (and, for runs, write), so only the user does it.
    pub fn add_repository(&self, actor: &Actor, project_id: &str, path: &str, label: &str, default_base: Option<&str>) -> AbResult<Repository> {
        self.add_repository_gated(actor, project_id, path, label, default_base, RegistrationGate::User)
    }

    fn add_repository_gated(&self, actor: &Actor, project_id: &str, path: &str, label: &str, default_base: Option<&str>, gate: RegistrationGate) -> AbResult<Repository> {
        if matches!(gate, RegistrationGate::User) {
            require_user(actor, "registering a repository")?;
        }
        self.get_project(project_id)?;
        let dir = canonical_dir(path)?;
        let top = git::toplevel(&dir)?;
        if !git::has_commits(&top) {
            return Err(invalid!(
                "repository {} has no commits yet. AgentBoard needs an initial commit as the base for worktrees; create one yourself (AgentBoard will not do it for you)",
                top.display()
            ));
        }
        if let Some(b) = default_base {
            git::resolve_commit(&top, b)?;
        }
        let id = new_id(IdKind::Repo);
        let top_s = top.display().to_string();
        let label = if label.trim().is_empty() {
            top.file_name().and_then(|s| s.to_str()).unwrap_or("repo").to_string()
        } else {
            label.trim().to_string()
        };
        with_tx(&self.conn, |c| {
            let exists: Option<String> = c
                .query_row("SELECT id FROM repositories WHERE project_id=? AND path=?", params![project_id, top_s], |r| r.get(0))
                .optional()?;
            if let Some(e) = exists {
                return Err(conflict!("repository {top_s} is already registered as {e}"));
            }
            c.execute(
                "INSERT INTO repositories (id,project_id,path,label,default_base,created_at) VALUES (?,?,?,?,?,?)",
                params![id, project_id, top_s, label, default_base, now()],
            )?;
            log_event(c, &actor.label(), Some(project_id), None, None, "repository.registered", &top_s, json!({"repository_id": id}))
        })?;
        self.get_repository(&id)
    }

    pub fn get_repository(&self, id: &str) -> AbResult<Repository> {
        check_id(IdKind::Repo, id)?;
        self.conn
            .query_row("SELECT * FROM repositories WHERE id=?", [id], row_repo)
            .optional()?
            .ok_or_else(|| AbError::NotFound(format!("repository {id}")))
    }

    pub fn list_repositories(&self, project_id: &str) -> AbResult<Vec<Repository>> {
        let mut st = self.conn.prepare("SELECT * FROM repositories WHERE project_id=? ORDER BY created_at")?;
        let v = st.query_map([project_id], row_repo)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// Create a NEW project folder below `[paths] projects_dir`, `git init` it with an empty first commit
    /// and register it as a repository of the project. The only registration that is not
    /// restricted to the user, because it cannot widen access: the folder did not exist a moment ago and lies in
    /// the directory the owner configured for new projects. Existing paths are refused.
    pub fn create_project_folder(&self, actor: &Actor, project_id: &str, name: &str, label: &str) -> AbResult<Repository> {
        self.get_project(project_id)?;
        let name = name.trim();
        let ok = !name.is_empty() && name.len() <= 60 && !name.starts_with('.') && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.');
        if !ok {
            return Err(invalid!("folder name '{name}': use 1-60 letters, digits, '-', '_' or '.', not starting with a dot"));
        }
        let root = self.cfg.projects_root();
        std::fs::create_dir_all(&root)?;
        let root = std::fs::canonicalize(&root)?;
        let target = root.join(name);
        // create_dir fails when the path exists (also as a symlink): no existing path is ever taken over
        std::fs::create_dir(&target).map_err(|e| if e.kind() == std::io::ErrorKind::AlreadyExists { conflict!("{} already exists; the host only creates new folders", target.display()) } else { e.into() })?;
        let real = std::fs::canonicalize(&target)?;
        if real.parent() != Some(root.as_path()) {
            return Err(invalid!("the new folder is not directly below {}", root.display()));
        }
        git::init_with_empty_commit(&real)?;
        let r = self.add_repository_gated(actor, project_id, &real.display().to_string(), label, None, RegistrationGate::HostCreatedFolder)?;
        with_tx(&self.conn, |c| log_event(c, &actor.label(), Some(project_id), None, None, "folder.created", &real.display().to_string(), json!({"repository_id": r.id})))?;
        crate::github::spawn_publish_new_folder(self, &r);
        Ok(r)
    }

    pub fn add_work_folder(&self, actor: &Actor, project_id: &str, path: &str, label: &str) -> AbResult<WorkFolder> {
        require_user(actor, "registering a folder")?;
        self.get_project(project_id)?;
        let dir = canonical_dir(path)?;
        let s = dir.display().to_string();
        with_tx(&self.conn, |c| {
            c.execute(
                "INSERT INTO work_folders (project_id,path,label,created_at) VALUES (?,?,?,?)",
                params![project_id, s, label, now()],
            )
            .map_err(|e| match e {
                rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => {
                    conflict!("folder {s} is already registered")
                }
                e => e.into(),
            })?;
            log_event(c, &actor.label(), Some(project_id), None, None, "folder.registered", &s, json!({}))
        })?;
        Ok(self.list_work_folders(project_id)?.into_iter().find(|f| f.path == s).unwrap())
    }

    pub fn list_work_folders(&self, project_id: &str) -> AbResult<Vec<WorkFolder>> {
        let mut st = self.conn.prepare("SELECT id,project_id,path,label FROM work_folders WHERE project_id=? ORDER BY id")?;
        let v = st
            .query_map([project_id], |r| {
                Ok(WorkFolder { id: r.get(0)?, project_id: r.get(1)?, path: r.get(2)?, label: r.get(3)? })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    // --------------------------------------------------------------- decisions

    #[allow(clippy::too_many_arguments)]
    pub fn add_decision(
        &self,
        actor: &Actor,
        project_id: &str,
        task_id: Option<&str>,
        title: &str,
        body: &str,
        outcome: Option<&str>,
    ) -> AbResult<Decision> {
        if outcome.is_some() {
            require_user(actor, "deciding")?;
        }
        self.get_project(project_id)?;
        if let Some(t) = task_id {
            let task = self.get_task(t)?;
            if task.project_id != project_id {
                return Err(invalid!("task {t} belongs to another project"));
            }
        }
        if title.trim().is_empty() {
            return Err(invalid!("decision title must not be empty"));
        }
        check_text("title", title, MAX_TITLE)?;
        check_text("body", body, MAX_TEXT)?;
        let id = new_id(IdKind::Decision);
        let ts = now();
        let (status, decided_at, decided_by) = match outcome {
            Some(_) => ("decided", Some(ts.clone()), Some(actor.label())),
            None => ("open", None, None),
        };
        with_tx(&self.conn, |c| {
            c.execute(
                "INSERT INTO decisions (id,project_id,task_id,title,body,status,outcome,created_by,created_at,decided_at,decided_by) VALUES (?,?,?,?,?,?,?,?,?,?,?)",
                params![id, project_id, task_id, title.trim(), body, status, outcome.unwrap_or(""), actor.label(), ts, decided_at, decided_by],
            )?;
            log_event(c, &actor.label(), Some(project_id), task_id, None, if outcome.is_some() { "decision.recorded" } else { "decision.opened" }, title, json!({"decision_id": id}))
        })?;
        self.get_decision(&id)
    }

    pub fn get_decision(&self, id: &str) -> AbResult<Decision> {
        check_id(IdKind::Decision, id)?;
        self.conn
            .query_row("SELECT d.*,l.knowledge_id FROM decisions d LEFT JOIN decision_knowledge l ON l.decision_id=d.id
                        WHERE d.id=?", [id], row_decision)
            .optional()?
            .ok_or_else(|| AbError::NotFound(format!("decision {id}")))
    }

    /// Record the outcome of an open decision. Decisions are the user's.
    pub fn decide(&self, actor: &Actor, id: &str, outcome: &str) -> AbResult<Decision> {
        require_user(actor, "deciding")?;
        let d = self.get_decision(id)?;
        if outcome.trim().is_empty() {
            return Err(invalid!("outcome must not be empty"));
        }
        check_text("outcome", outcome, MAX_TEXT)?;
        with_tx(&self.conn, |c| {
            c.execute(
                "UPDATE decisions SET status='decided', outcome=?, decided_at=?, decided_by=? WHERE id=?",
                params![outcome, now(), actor.label(), id],
            )?;
            log_event(c, &actor.label(), Some(&d.project_id), d.task_id.as_deref(), None, "decision.decided", &d.title, json!({"decision_id": id, "outcome": outcome, "previous_status": d.status.as_str()}))
        })?;
        self.get_decision(id)
    }

    pub fn supersede_decision(&self, actor: &Actor, id: &str, note: &str) -> AbResult<Decision> {
        require_user(actor, "superseding a decision")?;
        let d = self.get_decision(id)?;
        with_tx(&self.conn, |c| {
            c.execute("UPDATE decisions SET status='superseded' WHERE id=?", [id])?;
            log_event(c, &actor.label(), Some(&d.project_id), d.task_id.as_deref(), None, "decision.superseded", &d.title, json!({"decision_id": id, "note": note}))
        })?;
        self.get_decision(id)
    }

    /// Link a board decision to one technical knowledge decision in the same project. This records
    /// the association only; it does not decide either item or change an existing link.
    pub fn link_decision(&self, actor: &Actor, decision: &str, knowledge: &str) -> AbResult<()> {
        require_user(actor, "linking decisions")?;
        check_id(IdKind::Decision, decision)?;
        check_id(IdKind::Knowledge, knowledge)?;
        with_tx(&self.conn, |c| {
            let (project_id, task_id, title): (String, Option<String>, String) = c
                .query_row(
                    "SELECT project_id, task_id, title FROM decisions WHERE id=?",
                    [decision],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
                .ok_or_else(|| AbError::NotFound(format!("decision {decision}")))?;
            let (knowledge_project, kind): (String, String) = c
                .query_row(
                    "SELECT project_id, kind FROM knowledge_nodes WHERE id=?",
                    [knowledge],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or_else(|| AbError::NotFound(format!("knowledge node {knowledge}")))?;
            if knowledge_project != project_id {
                return Err(invalid!(
                    "decision {decision} and knowledge {knowledge} belong to different projects"
                ));
            }
            if kind != "decision" {
                return Err(invalid!("knowledge node {knowledge} is a {kind}, not a decision"));
            }
            let linked: Option<String> = c
                .query_row("SELECT knowledge_id FROM decision_knowledge WHERE decision_id=?", [decision], |r| r.get(0))
                .optional()?;
            if let Some(existing) = linked {
                if existing == knowledge {
                    return Err(conflict!("decision {decision} is already linked to knowledge {knowledge}"));
                }
                return Err(conflict!(
                    "decision {decision} is already linked to knowledge {existing}; unlink it first"
                ));
            }
            let target: Option<String> = c
                .query_row("SELECT decision_id FROM decision_knowledge WHERE knowledge_id=?", [knowledge], |r| r.get(0))
                .optional()?;
            if let Some(existing) = target {
                return Err(conflict!(
                    "knowledge {knowledge} is already linked to decision {existing}; unlink it first"
                ));
            }
            c.execute(
                "INSERT INTO decision_knowledge(decision_id, knowledge_id) VALUES (?,?)",
                [decision, knowledge],
            )?;
            log_event(
                c, &actor.label(), Some(&project_id), task_id.as_deref(), None,
                "decision.linked", &title,
                json!({"decision_id": decision, "knowledge_id": knowledge}),
            )
        })
    }

    /// Remove the explicit link of a board decision. The decision and knowledge node remain unchanged.
    pub fn unlink_decision(&self, actor: &Actor, decision: &str) -> AbResult<()> {
        require_user(actor, "unlinking decisions")?;
        check_id(IdKind::Decision, decision)?;
        with_tx(&self.conn, |c| {
            let (project_id, task_id, title): (String, Option<String>, String) = c
                .query_row(
                    "SELECT project_id, task_id, title FROM decisions WHERE id=?",
                    [decision],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
                .ok_or_else(|| AbError::NotFound(format!("decision {decision}")))?;
            let knowledge: String = c
                .query_row("SELECT knowledge_id FROM decision_knowledge WHERE decision_id=?", [decision], |r| r.get(0))
                .optional()?
                .ok_or_else(|| AbError::NotFound(format!("decision {decision} has no linked knowledge")))?;
            c.execute("DELETE FROM decision_knowledge WHERE decision_id=?", [decision])?;
            log_event(
                c, &actor.label(), Some(&project_id), task_id.as_deref(), None,
                "decision.unlinked", &title,
                json!({"decision_id": decision, "knowledge_id": knowledge}),
            )
        })
    }

    pub fn list_decisions(&self, project_id: &str, status: Option<DecisionStatus>) -> AbResult<Vec<Decision>> {
        let mut st = self.conn.prepare(
            "SELECT d.*,l.knowledge_id FROM decisions d LEFT JOIN decision_knowledge l ON l.decision_id=d.id
             WHERE d.project_id=?1 AND (?2 IS NULL OR d.status=?2) ORDER BY d.created_at",
        )?;
        let v = st
            .query_map(params![project_id, status.map(|s| s.as_str())], row_decision)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    // ------------------------------------------------------------------ tasks

    fn validate_task_fields(&self, project_id: &str, repo: Option<&str>, workdir: Option<&str>) -> AbResult<()> {
        if let Some(r) = repo {
            let repo = self.get_repository(r)?;
            if repo.project_id != project_id {
                return Err(invalid!("repository {r} belongs to another project"));
            }
        }
        if let Some(w) = workdir {
            canonical_dir(w)?;
        }
        Ok(())
    }

    pub fn create_task(&self, actor: &Actor, t: &NewTask) -> AbResult<Task> {
        self.get_project(&t.project_id)?;
        let title = t.title.trim();
        if title.is_empty() {
            return Err(invalid!("task title must not be empty"));
        }
        check_text("title", title, MAX_TITLE)?;
        for (f, s) in [
            ("description", &t.description),
            ("goal", &t.goal),
            ("inputs", &t.inputs),
            ("constraints", &t.constraints),
            ("acceptance_criteria", &t.acceptance_criteria),
            ("required_evidence", &t.required_evidence),
            ("interface_contract", &t.interface_contract),
        ] {
            check_text(f, s, MAX_TEXT)?;
        }
        let status = t.status.unwrap_or(TaskStatus::Backlog);
        if status == TaskStatus::Ready && actor.kind == "orchestrator" {
            return Err(AbError::ApprovalRequired("the orchestrator creates ideas (backlog); marking a task ready is the owner's action".into()));
        }
        if !matches!(status, TaskStatus::Backlog | TaskStatus::Ready) {
            return Err(invalid!("new tasks start in backlog (idea) or ready"));
        }
        if status == TaskStatus::Ready {
            let missing = missing_for_ready(&t.description, &t.goal, &t.acceptance_criteria);
            if !missing.is_empty() {
                return Err(invalid!("a task can only start as ready when it is well defined; still missing: {}. Create it as an idea instead, or fill these in.", missing.join("; ")));
            }
        }
        let workdir = match &t.workdir {
            Some(w) => Some(canonical_dir(w)?.display().to_string()),
            None => None,
        };
        self.validate_task_fields(&t.project_id, t.repository_id.as_deref(), workdir.as_deref())?;
        let task_type = t.task_type.unwrap_or(if t.repository_id.is_some() { TaskType::Code } else { TaskType::General });
        let id = new_id(IdKind::Task);
        let ts = now();
        with_tx(&self.conn, |c| {
            c.execute(
                "INSERT INTO tasks (id,project_id,title,type,description,goal,inputs,constraints,acceptance_criteria,required_evidence,interface_contract,status,repository_id,workdir,created_at,updated_at,status_changed_at,created_by,position)
                 VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,(SELECT COALESCE(MAX(position),0)+1 FROM tasks WHERE project_id=?))",
                params![id, t.project_id, title, task_type.as_str(), t.description, t.goal, t.inputs, t.constraints, t.acceptance_criteria, t.required_evidence, t.interface_contract, status.as_str(), t.repository_id, workdir, ts, ts, ts, actor.label(), t.project_id],
            )?;
            for dep in &t.dependencies {
                Self::insert_dep(c, &id, dep, &t.project_id)?;
            }
            log_event(c, &actor.label(), Some(&t.project_id), Some(&id), None, "task.created", title, json!({"type": task_type.as_str(), "status": status.as_str()}))
        })?;
        self.get_task(&id)
    }

    pub fn get_task(&self, id: &str) -> AbResult<Task> {
        check_id(IdKind::Task, id)?;
        let mut t = self
            .conn
            .query_row("SELECT * FROM tasks WHERE id=?", [id], row_task)
            .optional()?
            .ok_or_else(|| AbError::NotFound(format!("task {id}")))?;
        t.dependencies = self.deps_of(id)?;
        t.dropped = self.dropped_info(id)?;
        Ok(t)
    }

    fn deps_of(&self, id: &str) -> AbResult<Vec<String>> {
        let mut st = self.conn.prepare("SELECT depends_on FROM task_deps WHERE task_id=? ORDER BY depends_on")?;
        let v = st.query_map([id], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
        Ok(v)
    }

    /// Live tasks only; dropped ones are listed by `dropped_tasks`.
    pub fn list_tasks(&self, project_id: &str, status: Option<TaskStatus>) -> AbResult<Vec<Task>> {
        let mut st = self.conn.prepare(
            "SELECT * FROM tasks WHERE project_id=?1 AND (?2 IS NULL OR status=?2) AND id NOT IN (SELECT task_id FROM dropped_tasks) ORDER BY position, created_at",
        )?;
        let mut v = st
            .query_map(params![project_id, status.map(|s| s.as_str())], row_task)?
            .collect::<Result<Vec<_>, _>>()?;
        for t in &mut v {
            t.dependencies = self.deps_of(&t.id)?;
        }
        Ok(v)
    }

    pub fn update_task(&self, actor: &Actor, id: &str, u: &TaskUpdate, expected_version: Option<i64>) -> AbResult<Task> {
        let t = self.get_task(id)?;
        if let Some(v) = expected_version {
            if v != t.version {
                return Err(conflict!("task {id} was modified concurrently (version {} != expected {v}); reload and retry", t.version));
            }
        }
        let mut n = t.clone();
        let mut changed: Vec<&str> = vec![];
        macro_rules! set {
            ($field:ident, $name:literal) => {
                if let Some(v) = &u.$field {
                    check_text($name, v, if $name == "title" { MAX_TITLE } else { MAX_TEXT })?;
                    if *v != n.$field {
                        n.$field = v.clone();
                        changed.push($name);
                    }
                }
            };
        }
        set!(title, "title");
        set!(description, "description");
        set!(goal, "goal");
        set!(inputs, "inputs");
        set!(constraints, "constraints");
        set!(acceptance_criteria, "acceptance_criteria");
        set!(required_evidence, "required_evidence");
        set!(interface_contract, "interface_contract");
        if n.title.trim().is_empty() {
            return Err(invalid!("task title must not be empty"));
        }
        if let Some(tt) = u.task_type {
            if tt != n.task_type {
                n.task_type = tt;
                changed.push("type");
            }
        }
        if let Some(r) = &u.repository_id {
            if *r != n.repository_id {
                n.repository_id = r.clone();
                changed.push("repository_id");
            }
        }
        if let Some(w) = &u.workdir {
            let w = match w {
                Some(p) => Some(canonical_dir(p)?.display().to_string()),
                None => None,
            };
            if w != n.workdir {
                n.workdir = w;
                changed.push("workdir");
            }
        }
        self.validate_task_fields(&n.project_id, n.repository_id.as_deref(), n.workdir.as_deref())?;
        if changed.is_empty() {
            return Ok(t);
        }
        with_tx(&self.conn, |c| {
            let k = c.execute(
                "UPDATE tasks SET title=?,type=?,description=?,goal=?,inputs=?,constraints=?,acceptance_criteria=?,required_evidence=?,interface_contract=?,repository_id=?,workdir=?,updated_at=?,version=version+1 WHERE id=? AND version=?",
                params![n.title.trim(), n.task_type.as_str(), n.description, n.goal, n.inputs, n.constraints, n.acceptance_criteria, n.required_evidence, n.interface_contract, n.repository_id, n.workdir, now(), id, t.version],
            )?;
            if k == 0 {
                return Err(conflict!("task {id} was modified concurrently; reload and retry"));
            }
            log_event(c, &actor.label(), Some(&t.project_id), Some(id), None, "task.updated", &changed.join(", "), json!({"fields": changed}))
        })?;
        self.get_task(id)
    }

    fn insert_dep(c: &Connection, task: &str, dep: &str, project_id: &str) -> AbResult<()> {
        check_id(IdKind::Task, dep)?;
        if task == dep {
            return Err(invalid!("a task cannot depend on itself"));
        }
        let dep_project: Option<String> = c.query_row("SELECT project_id FROM tasks WHERE id=?", [dep], |r| r.get(0)).optional()?;
        match dep_project {
            None => return Err(AbError::NotFound(format!("dependency task {dep}"))),
            Some(p) if p != project_id => return Err(invalid!("dependency {dep} belongs to another project")),
            _ => {}
        }
        // Cycle check: does `dep` (transitively) depend on `task`?
        let cyc: i64 = c.query_row(
            "WITH RECURSIVE reach(id) AS (SELECT depends_on FROM task_deps WHERE task_id=?1
               UNION SELECT d.depends_on FROM task_deps d JOIN reach r ON d.task_id=r.id)
             SELECT COUNT(*) FROM reach WHERE id=?2",
            params![dep, task],
            |r| r.get(0),
        )?;
        if cyc > 0 {
            return Err(invalid!("adding {task} -> {dep} would create a dependency cycle"));
        }
        c.execute("INSERT OR IGNORE INTO task_deps (task_id,depends_on,created_at) VALUES (?,?,?)", params![task, dep, now()])?;
        Ok(())
    }

    pub fn add_dependency(&self, actor: &Actor, task: &str, dep: &str) -> AbResult<Task> {
        let t = self.get_task(task)?;
        with_tx(&self.conn, |c| {
            Self::insert_dep(c, task, dep, &t.project_id)?;
            c.execute("UPDATE tasks SET version=version+1, updated_at=? WHERE id=?", params![now(), task])?;
            log_event(c, &actor.label(), Some(&t.project_id), Some(task), None, "task.dependency_added", dep, json!({"depends_on": dep}))
        })?;
        self.get_task(task)
    }

    pub fn remove_dependency(&self, actor: &Actor, task: &str, dep: &str) -> AbResult<Task> {
        let t = self.get_task(task)?;
        check_id(IdKind::Task, dep)?;
        with_tx(&self.conn, |c| {
            let n = c.execute("DELETE FROM task_deps WHERE task_id=? AND depends_on=?", params![task, dep])?;
            if n == 0 {
                return Err(AbError::NotFound(format!("dependency {task} -> {dep}")));
            }
            c.execute("UPDATE tasks SET version=version+1, updated_at=? WHERE id=?", params![now(), task])?;
            log_event(c, &actor.label(), Some(&t.project_id), Some(task), None, "task.dependency_removed", dep, json!({"depends_on": dep}))
        })?;
        self.get_task(task)
    }

    /// Dependencies that are not done yet. A dropped dependency never blocks; see `dropped_dependencies`.
    pub fn open_dependencies(&self, task: &Task) -> AbResult<Vec<Task>> {
        let mut out = vec![];
        for d in &task.dependencies {
            let dt = self.get_task(d)?;
            if dt.status != TaskStatus::Done && dt.dropped.is_none() {
                out.push(dt);
            }
        }
        Ok(out)
    }

    /// Reorder a task inside its lane's queue. Lanes list tasks by `position`; front/back
    /// put it before/after everything in the project, up/down swap with the neighbour in the
    /// same lane. Already at the edge: nothing changes. Does not touch `version`, so it never
    /// conflicts with an open edit.
    pub fn reorder_task(&self, actor: &Actor, id: &str, mv: QueueMove) -> AbResult<Task> {
        let t = self.get_task(id)?;
        let lane: Vec<Task> = self.list_tasks(&t.project_id, None)?.into_iter().filter(|x| queue_lane(x.status) == queue_lane(t.status)).collect();
        let Some(i) = lane.iter().position(|x| x.id == t.id) else { return Ok(t) };
        let neighbour = match mv {
            QueueMove::Up if i > 0 => Some(&lane[i - 1]),
            QueueMove::Down if i + 1 < lane.len() => Some(&lane[i + 1]),
            _ => None,
        };
        let edge = match mv {
            QueueMove::Front => i == 0,
            QueueMove::Back => i + 1 == lane.len(),
            QueueMove::Up | QueueMove::Down => neighbour.is_none(),
        };
        if edge {
            return Ok(t);
        }
        with_tx(&self.conn, |c| {
            match mv {
                QueueMove::Front => {
                    c.execute("UPDATE tasks SET position=(SELECT COALESCE(MIN(position),0)-1 FROM tasks WHERE project_id=?) WHERE id=?", params![t.project_id, id])?;
                }
                QueueMove::Back => {
                    c.execute("UPDATE tasks SET position=(SELECT COALESCE(MAX(position),0)+1 FROM tasks WHERE project_id=?) WHERE id=?", params![t.project_id, id])?;
                }
                QueueMove::Up | QueueMove::Down => {
                    let n = neighbour.expect("checked above");
                    c.execute("UPDATE tasks SET position=? WHERE id=?", params![n.position, id])?;
                    c.execute("UPDATE tasks SET position=? WHERE id=?", params![t.position, n.id])?;
                }
            }
            log_event(c, &actor.label(), Some(&t.project_id), Some(id), None, "task.reordered", &format!("{mv:?}").to_lowercase(), json!({"move": format!("{mv:?}").to_lowercase()}))
        })?;
        self.get_task(id)
    }

    /// Generic status transition (all callers: GUI buttons, CLI `task move`,
    /// run start, review request). Enforces the transition table; `done` only via
    /// `approve_done`.
    pub fn move_task(&self, actor: &Actor, id: &str, to: TaskStatus, opts: &MoveOpts) -> AbResult<MoveOutcome> {
        let t = self.get_task(id)?;
        t.require_live()?;
        let from = t.status;
        if let Some(v) = opts.expected_version {
            if v != t.version {
                return Err(conflict!("task {id} was modified concurrently (version {} != expected {v}); reload and retry", t.version));
            }
        }
        if from == to {
            return Err(conflict!("task {id} is already {to}"));
        }
        if to == TaskStatus::Done {
            return Err(AbError::ApprovalRequired(
                "moving a task to done requires an explicit user approval: use `agentboard review approve <task>` or the Approve button in the review panel".into(),
            ));
        }
        let reason = opts.reason.clone().unwrap_or_default();
        if to == TaskStatus::Ready && actor.kind == "orchestrator" {
            return Err(AbError::ApprovalRequired("marking a task ready is the owner's action; the orchestrator creates and edits ideas".into()));
        }
        if opts.force && !actor.is_user() {
            return Err(AbError::ApprovalRequired(format!("overrides (--force) are the owner's decision; {} cannot force anything", actor.label())));
        }
        let mut warnings = vec![];
        if to == TaskStatus::Ready {
            let missing = missing_for_ready(&t.description, &t.goal, &t.acceptance_criteria);
            if !missing.is_empty() {
                if !opts.force {
                    return Err(conflict!(
                        "not ready yet - the task is still missing: {}. Edit the task (or discuss it with the orchestrator); the user can override with a reason.",
                        missing.join("; ")
                    ));
                }
                if reason.trim().is_empty() {
                    return Err(invalid!("marking an undefined task ready needs a documented reason"));
                }
                warnings.push(format!("marked ready although missing {} (user override: {reason})", missing.join("; ")));
            }
        }
        let standard = is_standard_transition(from, to);
        if !standard {
            if !opts.force {
                return Err(conflict!(
                    "transition {from} -> {to} is not a standard transition; it needs an explicit user override with a reason (--force --reason ...)"
                ));
            }
            if !actor.is_user() {
                return Err(AbError::ApprovalRequired(format!("non-standard transitions are the owner's decision; {} cannot force them", actor.label())));
            }
            if reason.trim().is_empty() {
                return Err(invalid!("a forced transition needs a documented reason"));
            }
            warnings.push(format!("non-standard transition {from} -> {to} forced by user: {reason}"));
        }
        if to == TaskStatus::Blocked && reason.trim().is_empty() {
            return Err(invalid!("blocking a task needs a reason (what is it waiting for?)"));
        }
        warnings.extend(self.dropped_dependency_warnings(&t)?);
        if to == TaskStatus::InProgress {
            let open = self.open_dependencies(&t)?;
            if !open.is_empty() {
                warnings.push(format!(
                    "dependencies not done: {}",
                    open.iter().map(|d| format!("{} ({})", d.id, d.status)).collect::<Vec<_>>().join(", ")
                ));
            }
        }
        if to == TaskStatus::Review {
            let ev = self.evidence_issues(&t)?;
            if !self.has_final_report(id)? {
                if !opts.force {
                    return Err(conflict!(
                        "review needs a structured final report (from the agent run or `report submit` by the user). None exists for {id}. The user can override with --force --reason."
                    ));
                }
                if reason.trim().is_empty() {
                    return Err(invalid!("reviewing without a final report needs a documented reason"));
                }
                warnings.push(format!("review requested WITHOUT a final report (user override: {reason})"));
            }
            warnings.extend(ev);
        }
        let blocked_reason = if to == TaskStatus::Blocked { reason.clone() } else { String::new() };
        let ts = now();
        with_tx(&self.conn, |c| {
            let n = c.execute(
                "UPDATE tasks SET status=?, blocked_reason=?, status_changed_at=?, updated_at=?, version=version+1 WHERE id=? AND version=? AND status=?",
                params![to.as_str(), blocked_reason, ts, ts, id, t.version, from.as_str()],
            )?;
            if n == 0 {
                return Err(conflict!("task {id} changed concurrently; reload and retry"));
            }
            if queue_lane(from) != queue_lane(to) {
                // entering a lane puts the task at the back of that lane's queue
                c.execute("UPDATE tasks SET position=(SELECT COALESCE(MAX(position),0)+1 FROM tasks WHERE project_id=?) WHERE id=?", params![t.project_id, id])?;
            }
            let kind = if to == TaskStatus::Review { "task.review_requested" } else { "task.moved" };
            log_event(
                c,
                &actor.label(),
                Some(&t.project_id),
                Some(id),
                None,
                kind,
                &format!("{from} -> {to}{}", if reason.is_empty() { String::new() } else { format!(": {reason}") }),
                json!({"from": from.as_str(), "to": to.as_str(), "reason": reason, "forced": !standard, "warnings": warnings}),
            )
        })?;
        Ok(MoveOutcome { task: self.get_task(id)?, from, warnings })
    }

    /// Explicit user approval: review -> done. Open evidence issues must be
    /// acknowledged explicitly; the acknowledgement is recorded in the history.
    pub fn approve_done(&self, actor: &Actor, id: &str, note: &str, acknowledge_open_issues: bool) -> AbResult<MoveOutcome> {
        self.approve_done_selected(actor, id, note, acknowledge_open_issues, None, None)
    }

    /// Approval for a selected final report (`None` = the default selection). When `expected` is given
    /// (what the owner looked at), it must still equal the live review: a changed candidate, a new final or
    /// changed issues give "review is stale, look again". The record of the approval carries the binding.
    #[allow(clippy::too_many_arguments)]
    pub fn approve_done_selected(&self, actor: &Actor, id: &str, note: &str, acknowledge_open_issues: bool, final_id: Option<&str>, expected: Option<&crate::binding::ReviewStamp>) -> AbResult<MoveOutcome> {
        if !actor.is_user() {
            return Err(AbError::ApprovalRequired(format!("only the user can approve completion; {} may request a review instead", actor.label())));
        }
        let t = self.get_task(id)?;
        if t.status != TaskStatus::Review {
            return Err(conflict!("task {id} is {}, not in review. Request a review first.", t.status));
        }
        if self.active_run_for_task(id)?.is_some() {
            return Err(conflict!("task {id} still has an active (or unknown) run; resolve it before approving"));
        }
        let binding = self.review_binding(&t, final_id)?;
        if let Some(e) = expected {
            if *e != binding.stamp() {
                return Err(conflict!("review is stale, look again: the selected final report, the state of the work or the evidence issues changed since you looked"));
            }
        }
        let issues = binding.issues.clone();
        if !issues.is_empty() && !acknowledge_open_issues {
            return Err(AbError::ApprovalRequired(format!(
                "open evidence issues must be acknowledged explicitly:\n  - {}",
                issues.join("\n  - ")
            )));
        }
        let integration = crate::review::integration_note(self, &t);
        let ts = now();
        let marker = match &binding.unbound_reason {
            Some(why) => format!(" [UNBOUND: {why}]"),
            None => String::new(),
        };
        with_tx(&self.conn, |c| {
            let n = c.execute(
                "UPDATE tasks SET status='done', blocked_reason='', status_changed_at=?, updated_at=?, version=version+1 WHERE id=? AND version=? AND status='review'",
                params![ts, ts, id, t.version],
            )?;
            if n == 0 {
                return Err(conflict!("task {id} changed concurrently; reload and retry"));
            }
            log_event(
                c,
                &actor.label(),
                Some(&t.project_id),
                Some(id),
                None,
                "task.approved_done",
                &format!("approved by user{}{marker}", if note.is_empty() { String::new() } else { format!(": {note}") }),
                json!({"note": note, "acknowledged_open_issues": issues, "integration": integration,
                    "binding": {"bound": binding.bound, "unbound_reason": binding.unbound_reason, "final_id": binding.final_id, "run_id": binding.run_id,
                        "candidate_digest": binding.candidate_digest(), "sealed_digest": binding.sealed.as_ref().map(|s| s.capture.digest.clone()),
                        "sealed_candidate_id": binding.sealed.as_ref().map(|s| s.id.clone()), "explicit": binding.explicit}}),
            )
        })?;
        let mut warnings: Vec<String> = issues.into_iter().map(|i| format!("acknowledged: {i}")).collect();
        if let Some(why) = &binding.unbound_reason {
            warnings.push(format!("UNBOUND approval: {why}"));
        }
        if let Some(i) = integration {
            warnings.push(i);
        }
        Ok(MoveOutcome { task: self.get_task(id)?, from: TaskStatus::Review, warnings })
    }

    /// Problems that stand between a task and a trustworthy completion, for the default selected
    /// final report (see `binding.rs`). Shown in GUI, CLI, overview and in the approval dialog.
    /// Agent claims are not proof, but missing claims are definitely a gap.
    pub fn evidence_issues(&self, t: &Task) -> AbResult<Vec<String>> {
        self.evidence_issues_for(t, None)
    }

    /// Is there a valid final report that counts for review of this task: the latest valid final of
    /// the latest run (or a final the owner submitted after it). A final of an earlier run does not.
    pub fn has_final_report(&self, task_id: &str) -> AbResult<bool> {
        Ok(self.default_final(task_id)?.is_some())
    }

    // ----------------------------------------------------------------- reports

    pub fn list_reports(&self, task_id: &str) -> AbResult<Vec<Report>> {
        let mut st = self.conn.prepare("SELECT * FROM reports WHERE task_id=? ORDER BY received_at, rowid")?;
        let v = st.query_map([task_id], row_report)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn list_reports_for_run(&self, run_id: &str) -> AbResult<Vec<Report>> {
        let mut st = self.conn.prepare("SELECT * FROM reports WHERE run_id=? ORDER BY received_at, rowid")?;
        let v = st.query_map([run_id], row_report)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn get_report(&self, id: &str) -> AbResult<Report> {
        check_id(IdKind::Report, id)?;
        self.conn
            .query_row("SELECT * FROM reports WHERE id=?", [id], row_report)
            .optional()?
            .ok_or_else(|| AbError::NotFound(format!("report {id}")))
    }

    /// Store a report written by the user (e.g. for tasks done without an agent).
    pub fn submit_user_report(&self, actor: &Actor, task_id: &str, body: &ReportBody) -> AbResult<Report> {
        require_user(actor, "writing a report as the owner")?;
        let t = self.get_task(task_id)?;
        crate::reports::validate_body(body)?;
        let id = new_id(IdKind::Report);
        let mut body = body.clone();
        body.timestamp.get_or_insert_with(now);
        with_tx(&self.conn, |c| {
            c.execute(
                "INSERT INTO reports (id,run_id,task_id,source,source_file,received_at,valid,rejection_reason,report_type,body) VALUES (?,NULL,?,'user',NULL,?,1,NULL,?,?)",
                params![id, task_id, now(), body.report_type.as_str(), serde_json::to_string(&body)?],
            )?;
            log_event(c, &actor.label(), Some(&t.project_id), Some(task_id), None, "report.submitted", &crate::util::clip(&body.summary, 200), json!({"report_id": id, "report_type": body.report_type.as_str(), "source": actor.kind}))
        })?;
        self.get_report(&id)
    }

    // -------------------------------------------------------------------- runs

    pub fn get_run(&self, id: &str) -> AbResult<Run> {
        check_id(IdKind::Run, id)?;
        self.conn
            .query_row("SELECT * FROM runs WHERE id=?", [id], row_run)
            .optional()?
            .ok_or_else(|| AbError::NotFound(format!("run {id}")))
    }

    pub fn list_runs_for_task(&self, task_id: &str) -> AbResult<Vec<Run>> {
        let mut st = self.conn.prepare("SELECT * FROM runs WHERE task_id=? ORDER BY created_at")?;
        let v = st.query_map([task_id], row_run)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn list_runs(&self, project_id: Option<&str>, active_only: bool) -> AbResult<Vec<Run>> {
        let sql = format!(
            "SELECT * FROM runs WHERE (?1 IS NULL OR project_id=?1) {} ORDER BY created_at DESC",
            if active_only { format!("AND status IN {}", RunStatus::ACTIVE_SQL) } else { String::new() }
        );
        let mut st = self.conn.prepare(&sql)?;
        let v = st.query_map(params![project_id], row_run)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn active_run_for_task(&self, task_id: &str) -> AbResult<Option<Run>> {
        let sql = format!("SELECT * FROM runs WHERE task_id=? AND status IN {}", RunStatus::ACTIVE_SQL);
        Ok(self.conn.query_row(&sql, [task_id], row_run).optional()?)
    }

    // ------------------------------------------------------------------ events

    pub fn list_events(&self, project_id: Option<&str>, task_id: Option<&str>, run_id: Option<&str>, limit: i64, offset: i64) -> AbResult<Vec<Event>> {
        let mut st = self.conn.prepare(
            "SELECT * FROM events WHERE (?1 IS NULL OR project_id=?1) AND (?2 IS NULL OR task_id=?2) AND (?3 IS NULL OR run_id=?3)
             ORDER BY id DESC LIMIT ?4 OFFSET ?5",
        )?;
        let v = st
            .query_map(params![project_id, task_id, run_id, limit, offset], row_event)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    // ---------------------------------------------------------- start requests

    pub fn create_start_request(&self, actor: &Actor, task_id: &str, options: serde_json::Value, note: &str) -> AbResult<StartRequest> {
        let t = self.get_task(task_id)?;
        t.require_live()?;
        let id = new_id(IdKind::Request);
        with_tx(&self.conn, |c| {
            let pending: i64 = c.query_row("SELECT COUNT(*) FROM start_requests WHERE task_id=? AND status='pending'", [task_id], |r| r.get(0))?;
            if pending > 0 {
                return Err(conflict!("task {task_id} already has a pending start request"));
            }
            c.execute(
                "INSERT INTO start_requests (id,task_id,requested_by,requested_at,options,status,note) VALUES (?,?,?,?,?,'pending',?)",
                params![id, task_id, actor.label(), now(), options.to_string(), note],
            )?;
            log_event(c, &actor.label(), Some(&t.project_id), Some(task_id), None, "run.start_requested", note, json!({"request_id": id, "options": options}))
        })?;
        self.get_start_request(&id)
    }

    pub fn get_start_request(&self, id: &str) -> AbResult<StartRequest> {
        check_id(IdKind::Request, id)?;
        self.conn
            .query_row("SELECT * FROM start_requests WHERE id=?", [id], row_request)
            .optional()?
            .ok_or_else(|| AbError::NotFound(format!("start request {id}")))
    }

    pub fn list_start_requests(&self, project_id: Option<&str>, pending_only: bool) -> AbResult<Vec<StartRequest>> {
        let mut st = self.conn.prepare(
            "SELECT s.* FROM start_requests s JOIN tasks t ON t.id=s.task_id
             WHERE (?1 IS NULL OR t.project_id=?1) AND (?2=0 OR s.status='pending') AND s.task_id NOT IN (SELECT task_id FROM dropped_tasks) ORDER BY s.requested_at",
        )?;
        let v = st
            .query_map(params![project_id, pending_only as i64], row_request)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn close_start_request(&self, actor: &Actor, id: &str, status: &str, run_id: Option<&str>, note: &str) -> AbResult<()> {
        if !matches!(status, "approved" | "rejected" | "cancelled") {
            return Err(invalid!("invalid request status {status}"));
        }
        if status != "cancelled" && !actor.is_user() {
            return Err(AbError::ApprovalRequired("only the user approves or rejects start requests".into()));
        }
        if status == "approved" {
            return Err(invalid!("start requests are approved only by starting the run atomically"));
        }
        if status == "cancelled" && run_id.is_some() {
            return Err(invalid!("cancelling a request cannot attach a run"));
        }
        let r = self.get_start_request(id)?;
        let t = self.get_task(&r.task_id)?;
        with_tx(&self.conn, |c| {
            let n = c.execute(
                "UPDATE start_requests SET status=?, decided_at=?, decided_by=?, run_id=?, note=CASE WHEN ?='' THEN note ELSE ? END WHERE id=? AND status='pending'",
                params![status, now(), actor.label(), run_id, note, note, id],
            )?;
            if n == 0 {
                return Err(conflict!("start request {id} is not pending"));
            }
            log_event(c, &actor.label(), Some(&t.project_id), Some(&r.task_id), run_id, &format!("run.request_{status}"), note, json!({"request_id": id}))
        })
    }
}
