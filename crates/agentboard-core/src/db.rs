//! SQLite storage: connection setup and schema migrations.
//!
//! Migrations are append-only and tracked with `PRAGMA user_version`. A newer
//! schema than this binary knows is refused instead of being modified. Old data
//! is never deleted by a migration.

use crate::error::{AbError, AbResult};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;
use std::time::Duration;

const MIGRATIONS: &[&str] = &[
    // v1: initial schema
    r#"
    CREATE TABLE projects (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        description TEXT NOT NULL DEFAULT '',
        goal TEXT NOT NULL DEFAULT '',
        architecture TEXT NOT NULL DEFAULT '',
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        version INTEGER NOT NULL DEFAULT 1
    );
    CREATE TABLE repositories (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects(id),
        path TEXT NOT NULL,
        label TEXT NOT NULL DEFAULT '',
        default_base TEXT,
        created_at TEXT NOT NULL,
        UNIQUE(project_id, path)
    );
    CREATE TABLE work_folders (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        project_id TEXT NOT NULL REFERENCES projects(id),
        path TEXT NOT NULL,
        label TEXT NOT NULL DEFAULT '',
        created_at TEXT NOT NULL,
        UNIQUE(project_id, path)
    );
    CREATE TABLE decisions (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects(id),
        task_id TEXT REFERENCES tasks(id),
        title TEXT NOT NULL,
        body TEXT NOT NULL DEFAULT '',
        status TEXT NOT NULL CHECK (status IN ('open','decided','superseded')),
        outcome TEXT NOT NULL DEFAULT '',
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        decided_at TEXT,
        decided_by TEXT
    );
    CREATE TABLE tasks (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects(id),
        title TEXT NOT NULL,
        type TEXT NOT NULL CHECK (type IN ('code','research','hardware','ml','general')),
        description TEXT NOT NULL DEFAULT '',
        goal TEXT NOT NULL DEFAULT '',
        inputs TEXT NOT NULL DEFAULT '',
        constraints TEXT NOT NULL DEFAULT '',
        acceptance_criteria TEXT NOT NULL DEFAULT '',
        required_evidence TEXT NOT NULL DEFAULT '',
        interface_contract TEXT NOT NULL DEFAULT '',
        status TEXT NOT NULL CHECK (status IN ('backlog','ready','in_progress','review','done','blocked')),
        blocked_reason TEXT NOT NULL DEFAULT '',
        repository_id TEXT REFERENCES repositories(id),
        workdir TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        status_changed_at TEXT NOT NULL,
        version INTEGER NOT NULL DEFAULT 1
    );
    CREATE INDEX tasks_project ON tasks(project_id, status);
    CREATE TABLE task_deps (
        task_id TEXT NOT NULL REFERENCES tasks(id),
        depends_on TEXT NOT NULL REFERENCES tasks(id),
        created_at TEXT NOT NULL,
        PRIMARY KEY (task_id, depends_on),
        CHECK (task_id <> depends_on)
    );
    CREATE TABLE runs (
        id TEXT PRIMARY KEY,
        task_id TEXT NOT NULL REFERENCES tasks(id),
        project_id TEXT NOT NULL REFERENCES projects(id),
        status TEXT NOT NULL CHECK (status IN ('starting','running','waiting_for_user','exited','failed','interrupted','unknown')),
        status_note TEXT NOT NULL DEFAULT '',
        caged INTEGER NOT NULL,
        permissions TEXT NOT NULL DEFAULT '{}',
        tmux_session TEXT NOT NULL,
        workdir TEXT NOT NULL,
        repository_id TEXT,
        worktree_path TEXT,
        branch TEXT,
        base_ref TEXT,
        base_commit TEXT,
        model TEXT,
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        started_at TEXT,
        ended_at TEXT,
        exit_code INTEGER,
        runner_pid INTEGER,
        runner_starttime INTEGER,
        pi_pid INTEGER,
        pi_starttime INTEGER,
        boot_id TEXT,
        activity TEXT NOT NULL DEFAULT 'unknown',
        activity_at TEXT,
        last_event_at TEXT,
        events_offset INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX runs_task ON runs(task_id);
    -- At most one possibly-live run per task: no silent double assignment.
    CREATE UNIQUE INDEX runs_one_active_per_task ON runs(task_id)
        WHERE status IN ('starting','running','waiting_for_user','unknown');
    CREATE TABLE reports (
        id TEXT PRIMARY KEY,
        run_id TEXT REFERENCES runs(id),
        task_id TEXT NOT NULL REFERENCES tasks(id),
        source TEXT NOT NULL CHECK (source IN ('agent','user')),
        source_file TEXT,
        received_at TEXT NOT NULL,
        valid INTEGER NOT NULL,
        rejection_reason TEXT,
        report_type TEXT,
        body TEXT,
        UNIQUE(run_id, source_file)
    );
    CREATE INDEX reports_task ON reports(task_id);
    CREATE TABLE start_requests (
        id TEXT PRIMARY KEY,
        task_id TEXT NOT NULL REFERENCES tasks(id),
        requested_by TEXT NOT NULL,
        requested_at TEXT NOT NULL,
        options TEXT NOT NULL DEFAULT '{}',
        status TEXT NOT NULL CHECK (status IN ('pending','approved','rejected','cancelled')),
        decided_at TEXT,
        decided_by TEXT,
        run_id TEXT,
        note TEXT NOT NULL DEFAULT ''
    );
    CREATE TABLE events (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        ts TEXT NOT NULL,
        actor TEXT NOT NULL,
        project_id TEXT,
        task_id TEXT,
        run_id TEXT,
        kind TEXT NOT NULL,
        message TEXT NOT NULL DEFAULT '',
        data TEXT NOT NULL DEFAULT '{}'
    );
    CREATE INDEX events_task ON events(task_id, id);
    CREATE INDEX events_project ON events(project_id, id);
    CREATE INDEX events_run ON events(run_id, id);
    "#,
    // v2: queue order of tasks (lower = earlier). Existing tasks keep their creation order.
    r#"
    ALTER TABLE tasks ADD COLUMN position INTEGER NOT NULL DEFAULT 0;
    UPDATE tasks SET position = (
        SELECT COUNT(*) FROM tasks t2
        WHERE t2.project_id = tasks.project_id
          AND (t2.created_at < tasks.created_at OR (t2.created_at = tasks.created_at AND t2.rowid <= tasks.rowid))
    );
    CREATE INDEX tasks_order ON tasks(project_id, position);
    "#,
    // v3: consumed preview nonces (dropped again in v7).
    r#"
    CREATE TABLE consumed_confirmations (nonce TEXT PRIMARY KEY, consumed_at TEXT NOT NULL);
    "#,
    // v4: the agent program of a run (pi | omp). Existing runs were all Pi runs; Pi was removed at the
    // cutover, those runs keep reading as 'pi' (shown as "pi (removed)").
    r#"
    ALTER TABLE runs ADD COLUMN harness TEXT NOT NULL DEFAULT 'pi';
    "#,
    // v5: messages to running workers, advisory sessions (orchestrator per project, Challenge) and
    // notes on tasks (Challenge answers). Additive: nothing existing is touched.
    r#"
    CREATE TABLE run_messages (
        id TEXT PRIMARY KEY,
        run_id TEXT NOT NULL REFERENCES runs(id),
        project_id TEXT NOT NULL REFERENCES projects(id),
        seq INTEGER NOT NULL,
        sender TEXT NOT NULL,
        text TEXT NOT NULL,
        created_at TEXT NOT NULL,
        -- the AgentBoard extension of the worker handed it to the agent (steered into its running turn, or for its next turn when idle)
        delivered_at TEXT,
        -- a turn of the worker started after the hand-over (the message was part of its context)
        acknowledged_at TEXT,
        UNIQUE(run_id, seq)
    );
    CREATE INDEX run_messages_run ON run_messages(run_id, seq);
    CREATE TABLE advisory_runs (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects(id),
        kind TEXT NOT NULL CHECK (kind IN ('orchestrator','challenge')),
        status TEXT NOT NULL CHECK (status IN ('requested','rejected','starting','running','waiting_for_user','exited','failed','interrupted','unknown')),
        status_note TEXT NOT NULL DEFAULT '',
        task_id TEXT REFERENCES tasks(id),
        report_id TEXT,
        claim TEXT NOT NULL DEFAULT '',
        requested_by TEXT,
        tmux_session TEXT NOT NULL,
        dir TEXT NOT NULL,
        model TEXT,
        permissions TEXT NOT NULL DEFAULT '{}',
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        started_at TEXT,
        ended_at TEXT,
        exit_code INTEGER,
        runner_pid INTEGER,
        runner_starttime INTEGER,
        agent_pid INTEGER,
        agent_starttime INTEGER,
        boot_id TEXT,
        activity TEXT NOT NULL DEFAULT 'unknown',
        activity_at TEXT,
        last_event_at TEXT,
        events_offset INTEGER NOT NULL DEFAULT 0,
        opens INTEGER NOT NULL DEFAULT 1
    );
    CREATE INDEX advisory_project ON advisory_runs(project_id, kind);
    -- one live orchestrator per project: a second open attaches to it
    CREATE UNIQUE INDEX advisory_one_live_orchestrator ON advisory_runs(project_id)
        WHERE kind = 'orchestrator' AND status IN ('starting','running','waiting_for_user','unknown');
    CREATE TABLE task_notes (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects(id),
        task_id TEXT NOT NULL REFERENCES tasks(id),
        kind TEXT NOT NULL,
        label TEXT NOT NULL,
        body TEXT NOT NULL,
        source_id TEXT,
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL
    );
    CREATE INDEX task_notes_task ON task_notes(task_id, created_at);
    "#,
    // v6: review binding. Candidates (what the work looked like when a run ended or a review was
    // opened), the raw text of agent reports (report schema v2 carries fields an older reader does
    // not know) and the owner's decisions about proposals. Additive: old reports keep their order,
    // history without a candidate reads as "unbound".
    r#"
    ALTER TABLE reports ADD COLUMN raw_body TEXT;
    CREATE TABLE candidates (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects(id),
        task_id TEXT NOT NULL REFERENCES tasks(id),
        run_id TEXT NOT NULL REFERENCES runs(id),
        kind TEXT NOT NULL CHECK (kind IN ('git','manifest')),
        reason TEXT NOT NULL,
        provisional INTEGER NOT NULL,
        root TEXT NOT NULL,
        branch TEXT,
        head TEXT,
        digest TEXT NOT NULL,
        manifest TEXT NOT NULL DEFAULT '[]',
        rejected TEXT NOT NULL DEFAULT '[]',
        excluded TEXT NOT NULL DEFAULT '[]',
        truncated INTEGER NOT NULL DEFAULT 0,
        captured_at TEXT NOT NULL
    );
    CREATE INDEX candidates_run ON candidates(run_id, captured_at);
    CREATE INDEX candidates_task ON candidates(task_id, captured_at);
    CREATE TABLE proposal_decisions (
        report_id TEXT NOT NULL REFERENCES reports(id),
        idx INTEGER NOT NULL,
        decision TEXT NOT NULL CHECK (decision IN ('kept','dismissed')),
        task_id TEXT REFERENCES tasks(id),
        note TEXT NOT NULL DEFAULT '',
        decided_at TEXT NOT NULL,
        decided_by TEXT NOT NULL,
        -- one decision per (report, proposal): a proposal becomes at most one backlog task
        PRIMARY KEY (report_id, idx)
    );
    CREATE UNIQUE INDEX proposal_decisions_task ON proposal_decisions(task_id) WHERE task_id IS NOT NULL;
    "#,
    // v7: the confirmation layer is gone (its nonce table is dropped). Visibility of what agents change:
    // who created a task, who touched a task or decision last when that was not the owner, and when the
    // owner last opened it; per project the moment the owner last looked at the board (the change feed) and
    // the moment the orchestrator session was last opened (what a resumed session is told). Additive:
    // existing rows keep all data and read as already seen.
    r#"
    DROP TABLE IF EXISTS consumed_confirmations;
    ALTER TABLE tasks ADD COLUMN created_by TEXT NOT NULL DEFAULT 'user';
    ALTER TABLE tasks ADD COLUMN agent_touched_by TEXT;
    ALTER TABLE tasks ADD COLUMN agent_touched_at TEXT;
    ALTER TABLE tasks ADD COLUMN seen_by_owner_at TEXT;
    UPDATE tasks SET created_by = COALESCE((SELECT e.actor FROM events e WHERE e.kind = 'task.created' AND e.task_id = tasks.id ORDER BY e.id LIMIT 1), 'user');
    ALTER TABLE decisions ADD COLUMN agent_touched_by TEXT;
    ALTER TABLE decisions ADD COLUMN agent_touched_at TEXT;
    ALTER TABLE decisions ADD COLUMN seen_by_owner_at TEXT;
    CREATE TABLE project_looks (
        project_id TEXT PRIMARY KEY REFERENCES projects(id),
        looked_at TEXT NOT NULL,
        event_id INTEGER NOT NULL
    );
    CREATE TABLE orchestrator_opens (
        project_id TEXT PRIMARY KEY REFERENCES projects(id),
        opened_at TEXT NOT NULL,
        event_id INTEGER NOT NULL
    );
    "#,
    // v8: offline recipes and their evidence. Pins (the owner approved exactly these recipe files),
    // attempts (one deliberate run of a recipe on one candidate), one row per expected case, stored
    // artifacts (content addressed, files live below the data dir), the owner's links from a reported
    // test to an attempt, and source claims. Additive: nothing existing is touched.
    r#"
    CREATE TABLE recipe_pins (
        digest TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        version TEXT NOT NULL,
        path TEXT NOT NULL,
        entry TEXT NOT NULL,
        approved_at TEXT NOT NULL,
        approved_by TEXT NOT NULL
    );
    CREATE TABLE recipe_attempts (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects(id),
        task_id TEXT NOT NULL REFERENCES tasks(id),
        run_id TEXT NOT NULL REFERENCES runs(id),
        candidate_id TEXT NOT NULL REFERENCES candidates(id),
        candidate_digest TEXT NOT NULL,
        recipe_name TEXT NOT NULL,
        recipe_version TEXT NOT NULL,
        recipe_digest TEXT NOT NULL,
        recipe_path TEXT NOT NULL,
        entry TEXT NOT NULL,
        parameters TEXT NOT NULL,
        inputs TEXT NOT NULL,
        inputs_digest TEXT NOT NULL,
        inventory TEXT NOT NULL,
        inventory_digest TEXT NOT NULL,
        limits TEXT NOT NULL,
        environment TEXT NOT NULL,
        status TEXT NOT NULL CHECK (status IN ('running','complete','incomplete','unknown')),
        reason TEXT NOT NULL DEFAULT '',
        exit_code INTEGER,
        anomalies TEXT NOT NULL DEFAULT '[]',
        log TEXT NOT NULL DEFAULT '',
        dir TEXT NOT NULL,
        started_by TEXT NOT NULL,
        started_at TEXT NOT NULL,
        ended_at TEXT,
        pid INTEGER,
        pid_starttime INTEGER,
        boot_id TEXT
    );
    CREATE INDEX recipe_attempts_task ON recipe_attempts(task_id, started_at);
    CREATE TABLE recipe_cases (
        attempt_id TEXT NOT NULL REFERENCES recipe_attempts(id),
        case_id TEXT NOT NULL,
        seq INTEGER NOT NULL,
        status TEXT NOT NULL CHECK (status IN ('ok','failed','missing','invalid','duplicate')),
        vals TEXT NOT NULL DEFAULT '{}',
        artifacts TEXT NOT NULL DEFAULT '[]',
        note TEXT NOT NULL DEFAULT '',
        PRIMARY KEY (attempt_id, case_id)
    );
    CREATE TABLE evidence_blobs (
        sha256 TEXT PRIMARY KEY,
        size INTEGER NOT NULL,
        format TEXT NOT NULL,
        stored_at TEXT NOT NULL
    );
    CREATE TABLE test_links (
        report_id TEXT NOT NULL REFERENCES reports(id),
        idx INTEGER NOT NULL,
        attempt_id TEXT NOT NULL REFERENCES recipe_attempts(id),
        disposition TEXT NOT NULL DEFAULT 'open' CHECK (disposition IN ('open','accepted','disputed')),
        linked_by TEXT NOT NULL,
        linked_at TEXT NOT NULL,
        PRIMARY KEY (report_id, idx)
    );
    CREATE TABLE source_claims (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects(id),
        task_id TEXT NOT NULL REFERENCES tasks(id),
        claim TEXT NOT NULL,
        source_type TEXT NOT NULL,
        locator TEXT NOT NULL DEFAULT '',
        revision TEXT NOT NULL DEFAULT '',
        location TEXT NOT NULL DEFAULT '',
        passage TEXT NOT NULL DEFAULT '',
        conditions TEXT NOT NULL DEFAULT '',
        conflicting TEXT NOT NULL DEFAULT '',
        state TEXT NOT NULL DEFAULT 'not_checked' CHECK (state IN ('not_checked','reachable','supported','contradicted')),
        state_by TEXT,
        state_at TEXT,
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL
    );
    CREATE INDEX source_claims_task ON source_claims(task_id, created_at);
    "#,
    // v9: reopened chats. An ended worker run or Challenge can be opened again as a "chat" (omp continues
    // the old session in a new cage, nothing starts by itself). A chat is a row of `advisory_runs` with the
    // kind `chat`; it points to its source (`source_run_id` or `source_advisory_id`) and records the
    // workspace it got. SQLite cannot widen a CHECK, so the table is rebuilt with the same columns, every
    // existing row copied, and its indexes recreated; nothing is dropped from the data.
    r#"
    CREATE TABLE advisory_runs_v9 (
        id TEXT PRIMARY KEY,
        project_id TEXT NOT NULL REFERENCES projects(id),
        kind TEXT NOT NULL CHECK (kind IN ('orchestrator','challenge','chat')),
        status TEXT NOT NULL CHECK (status IN ('requested','rejected','starting','running','waiting_for_user','exited','failed','interrupted','unknown')),
        status_note TEXT NOT NULL DEFAULT '',
        task_id TEXT REFERENCES tasks(id),
        report_id TEXT,
        claim TEXT NOT NULL DEFAULT '',
        requested_by TEXT,
        tmux_session TEXT NOT NULL,
        dir TEXT NOT NULL,
        model TEXT,
        permissions TEXT NOT NULL DEFAULT '{}',
        created_by TEXT NOT NULL,
        created_at TEXT NOT NULL,
        started_at TEXT,
        ended_at TEXT,
        exit_code INTEGER,
        runner_pid INTEGER,
        runner_starttime INTEGER,
        agent_pid INTEGER,
        agent_starttime INTEGER,
        boot_id TEXT,
        activity TEXT NOT NULL DEFAULT 'unknown',
        activity_at TEXT,
        last_event_at TEXT,
        events_offset INTEGER NOT NULL DEFAULT 0,
        opens INTEGER NOT NULL DEFAULT 1,
        source_run_id TEXT REFERENCES runs(id),
        source_advisory_id TEXT,
        workspace TEXT NOT NULL DEFAULT '',
        workspace_mode TEXT NOT NULL DEFAULT ''
    );
    INSERT INTO advisory_runs_v9 (id,project_id,kind,status,status_note,task_id,report_id,claim,requested_by,tmux_session,dir,model,permissions,created_by,created_at,started_at,ended_at,exit_code,runner_pid,runner_starttime,agent_pid,agent_starttime,boot_id,activity,activity_at,last_event_at,events_offset,opens)
        SELECT id,project_id,kind,status,status_note,task_id,report_id,claim,requested_by,tmux_session,dir,model,permissions,created_by,created_at,started_at,ended_at,exit_code,runner_pid,runner_starttime,agent_pid,agent_starttime,boot_id,activity,activity_at,last_event_at,events_offset,opens FROM advisory_runs;
    DROP TABLE advisory_runs;
    ALTER TABLE advisory_runs_v9 RENAME TO advisory_runs;
    CREATE INDEX advisory_project ON advisory_runs(project_id, kind);
    CREATE UNIQUE INDEX advisory_one_live_orchestrator ON advisory_runs(project_id)
        WHERE kind = 'orchestrator' AND status IN ('starting','running','waiting_for_user','unknown');
    -- one live chat per source: a second open attaches to it
    CREATE UNIQUE INDEX advisory_one_live_chat ON advisory_runs(COALESCE(source_run_id, source_advisory_id))
        WHERE kind = 'chat' AND status IN ('starting','running','waiting_for_user','unknown');
    CREATE INDEX advisory_chat_source ON advisory_runs(source_run_id) WHERE source_run_id IS NOT NULL;
    -- messages from the owner (through the board) to a LIVE advisory session, with the receipts of its extension
    CREATE TABLE advisory_messages (
        id TEXT PRIMARY KEY,
        advisory_id TEXT NOT NULL,
        project_id TEXT NOT NULL REFERENCES projects(id),
        task_id TEXT REFERENCES tasks(id),
        seq INTEGER NOT NULL,
        sender TEXT NOT NULL,
        text TEXT NOT NULL,
        created_at TEXT NOT NULL,
        delivered_at TEXT,
        acknowledged_at TEXT,
        delivery TEXT,
        UNIQUE(advisory_id, seq)
    );
    "#,
    // v10: retire offline recipe data. Dependent tables must be dropped first with foreign keys enabled.
    r#"
    DROP TABLE IF EXISTS test_links;
    DROP TABLE IF EXISTS recipe_cases;
    DROP TABLE IF EXISTS recipe_attempts;
    DROP TABLE IF EXISTS recipe_pins;
    DROP TABLE IF EXISTS evidence_blobs;
    DROP TABLE IF EXISTS source_claims;
    "#,
    // v11: a run can resume an earlier run of the same task (same conversation and workspace).
    r#"
    ALTER TABLE runs ADD COLUMN resumed_from TEXT;
    "#,
    // v12: project knowledge, revision history, directed links and full-text index.
    include_str!("knowledge.sql"),
    // v13: role-based context, session snapshots and project archive.
    include_str!("context.sql"),
    // v14: provenance and idempotency keys of knowledge proposals extracted from agent output.
    include_str!("extraction.sql"),
    // v15: separate the original references from generated provenance and later owner edits.
    "ALTER TABLE knowledge_extractions ADD COLUMN evidence TEXT NOT NULL DEFAULT '';
     ALTER TABLE knowledge_extractions ADD COLUMN source_ref TEXT NOT NULL DEFAULT '';",
    // v16: persistent one-to-one links between board decisions and technical knowledge decisions.
    // Existing rows are paired only when project, task and title match exactly, both items are open, and
    // the match is unique on both sides; ambiguous legacy duplicates stay unlinked.
    r#"
    CREATE TABLE decision_knowledge (
        decision_id TEXT PRIMARY KEY REFERENCES decisions(id),
        knowledge_id TEXT NOT NULL UNIQUE REFERENCES knowledge_nodes(id)
    );
    WITH requests AS (
        SELECT project_id, task_id, title, min(id) AS id FROM decisions
        WHERE task_id IS NOT NULL AND status='open'
        GROUP BY project_id, task_id, title HAVING count(*)=1
    ), technical AS (
        SELECT project_id, task_id, title, min(id) AS id FROM knowledge_nodes
        WHERE task_id IS NOT NULL AND kind='decision' AND status='open'
        GROUP BY project_id, task_id, title HAVING count(*)=1
    )
    INSERT INTO decision_knowledge(decision_id, knowledge_id)
    SELECT d.id, k.id FROM requests d JOIN technical k USING(project_id, task_id, title)
    JOIN tasks t ON t.id=d.task_id AND t.project_id=d.project_id;
    "#,
    // v17: the compass (goal, settled, rejected, next), the project mode and dropped tasks.
    include_str!("compass.sql"),
];

pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

/// External readers must not create, migrate or reconcile the owner's board.
pub fn open_read_only(path: &Path) -> AbResult<Connection> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(Duration::from_secs(10))?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version != SCHEMA_VERSION {
        return Err(AbError::Environment(format!("expected board schema {SCHEMA_VERSION}, found {version}; open it with a matching AgentBoard first")));
    }
    Ok(conn)
}

pub fn open(path: &Path) -> AbResult<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    // Owner-only permissions for the database and its WAL files.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    conn.busy_timeout(Duration::from_secs(10))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    migrate(&conn)?;
    Ok(conn)
}

fn migrate(conn: &Connection) -> AbResult<()> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if current > SCHEMA_VERSION {
        return Err(AbError::Environment(format!(
            "database schema version {current} is newer than this AgentBoard build supports ({SCHEMA_VERSION}); refusing to modify it"
        )));
    }
    for (i, sql) in MIGRATIONS.iter().enumerate() {
        let v = i as i64 + 1;
        if v <= current {
            continue;
        }
        conn.execute_batch("BEGIN IMMEDIATE")?;
        // Re-check inside the write lock: another process may have migrated meanwhile.
        let now_v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if now_v >= v {
            conn.execute_batch("COMMIT")?;
            continue;
        }
        let res = conn.execute_batch(sql).and_then(|_| conn.pragma_update(None, "user_version", v));
        match res {
            Ok(_) => conn.execute_batch("COMMIT")?,
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                return Err(e.into());
            }
        }
    }
    Ok(())
}

/// Run `f` inside a `BEGIN IMMEDIATE` transaction (takes the write lock up front,
/// so concurrent writers serialize instead of failing mid-transaction).
pub fn with_tx<T>(conn: &Connection, f: impl FnOnce(&Connection) -> AbResult<T>) -> AbResult<T> {
    conn.execute_batch("BEGIN IMMEDIATE")?;
    match f(conn) {
        Ok(v) => {
            conn.execute_batch("COMMIT")?;
            Ok(v)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_preserves_existing_extractions_without_inventing_evidence() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for sql in &MIGRATIONS[..14] {
            conn.execute_batch(sql).unwrap();
        }
        conn.execute_batch(r#"
            PRAGMA user_version=14;
            INSERT INTO projects(id,name,created_at,updated_at) VALUES('p','project','now','now');
            INSERT INTO knowledge_nodes(id,project_id,revision,kind,title,body,status,source,author,updated_at)
                VALUES('k','p',1,'question','Open question','','proposed','Field notes','orchestrator@bridge','now');
            INSERT INTO advisory_runs(id,project_id,kind,status,tmux_session,dir,created_by,created_at)
                VALUES('o','p','orchestrator','exited','session','dir','user','now');
            INSERT INTO knowledge_extractions(node_id,project_id,origin,origin_id,item_key,item_index,advisory_id,created_at)
                VALUES('k','p','advisory','o','key',1,'o','now');
        "#).unwrap();
        migrate(&conn).unwrap();
        let row: (String, String, String) = conn.query_row(
            "SELECT e.evidence, n.source, e.advisory_id FROM knowledge_extractions e JOIN knowledge_nodes n ON n.id=e.node_id",
            [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).unwrap();
        assert_eq!(row, (String::new(), "Field notes".into(), "o".into()));
    }

    #[test]
    fn migration_v16_pairs_only_unambiguous_open_decisions_with_legacy_duplicates_left_unlinked() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for sql in &MIGRATIONS[..15] {
            conn.execute_batch(sql).unwrap();
        }
        conn.execute_batch(r#"
            PRAGMA user_version=15;
            INSERT INTO projects(id,name,created_at,updated_at) VALUES('p','project','now','now'),('q','other','now','now');
            INSERT INTO tasks(id,project_id,title,type,status,created_at,updated_at,status_changed_at)
                VALUES('t','p','task','general','backlog','now','now','now'),('u','p','other task','general','backlog','now','now','now');
            INSERT INTO decisions(id,project_id,task_id,title,status,created_by,created_at)
                VALUES
                ('d-pair','p','t','Unique open','open','user','now'),
                ('d-dup','p','t','Duplicate','open','user','now'),
                ('d-dup2','p','u','Duplicate','open','user','now'),
                ('d-closed','p','t','Closed','decided','user','now'),
                ('d-notask','p',NULL,'No task','open','user','now'),
                ('d-other','q','t','Other project','open','user','now');
            INSERT INTO knowledge_nodes(id,project_id,task_id,revision,kind,title,body,status,source,author,updated_at)
                VALUES
                ('k-pair','p','t',1,'decision','Unique open','','open','notes','user','now'),
                ('k-dup','p','t',1,'decision','Duplicate','','open','notes','user','now'),
                ('k-dup2','p','t',1,'decision','Duplicate','','open','notes','user','now'),
                ('k-closed','p','t',1,'decision','Closed','','open','notes','user','now'),
                ('k-accepted','p','t',1,'decision','Unique open','','accepted','notes','user','now'),
                ('k-wrong-kind','p','t',1,'finding','Unique open','','open','notes','user','now'),
                ('k-notask','p',NULL,1,'decision','No task','','open','notes','user','now'),
                ('k-other','p','t',1,'decision','Other project','','open','notes','user','now');
        "#).unwrap();
        migrate(&conn).unwrap();
        let links: Vec<(String, String)> = conn
            .prepare("SELECT decision_id, knowledge_id FROM decision_knowledge ORDER BY decision_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(links, vec![("d-pair".into(), "k-pair".into())]);
        assert_eq!(conn.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }

    #[test]
    fn migration_v16_does_not_pair_when_either_side_has_open_duplicate_titles() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for sql in &MIGRATIONS[..15] {
            conn.execute_batch(sql).unwrap();
        }
        conn.execute_batch(r#"
            PRAGMA user_version=15;
            INSERT INTO projects(id,name,created_at,updated_at) VALUES('p','project','now','now');
            INSERT INTO tasks(id,project_id,title,type,status,created_at,updated_at,status_changed_at)
                VALUES('t','p','task','general','backlog','now','now','now');
            INSERT INTO decisions(id,project_id,task_id,title,status,created_by,created_at)
                VALUES
                ('d-board-1','p','t','Board duplicate','open','user','now'),
                ('d-board-2','p','t','Board duplicate','open','user','now'),
                ('d-knowledge-1','p','t','Knowledge duplicate','open','user','now'),
                ('d-closed','p','t','Closed namesake','open','user','now');
            INSERT INTO knowledge_nodes(id,project_id,task_id,revision,kind,title,body,status,source,author,updated_at)
                VALUES
                ('k-board','p','t',1,'decision','Board duplicate','','open','notes','user','now'),
                ('k-knowledge-1','p','t',1,'decision','Knowledge duplicate','','open','notes','user','now'),
                ('k-knowledge-2','p','t',1,'decision','Knowledge duplicate','','open','notes','user','now'),
                ('k-closed','p','t',1,'decision','Closed namesake','','accepted','notes','user','now');
        "#).unwrap();
        migrate(&conn).unwrap();
        let links: i64 = conn.query_row("SELECT count(*) FROM decision_knowledge", [], |r| r.get(0)).unwrap();
        assert_eq!(links, 0);
    }

    #[test]
    fn migration_v10_removes_populated_recipe_tables_and_preserves_chat_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("board.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for (i, sql) in MIGRATIONS[..9].iter().enumerate() {
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", i as i64 + 1).unwrap();
        }
        conn.execute_batch(r#"
            INSERT INTO projects(id,name,created_at,updated_at) VALUES('p','project','now','now');
            INSERT INTO tasks(id,project_id,title,type,status,created_at,updated_at,status_changed_at) VALUES('t','p','task','general','backlog','now','now','now');
            INSERT INTO runs(id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at) VALUES('r','t','p','exited',1,'session','work','user','now');
            INSERT INTO reports(id,run_id,task_id,source,received_at,valid) VALUES('b','r','t','user','now',1);
            INSERT INTO candidates(id,project_id,task_id,run_id,kind,reason,provisional,root,digest,captured_at) VALUES('c','p','t','r','manifest','review',0,'work','digest','now');
            INSERT INTO recipe_pins VALUES('digest','name','1','path','entry','now','user');
            INSERT INTO recipe_attempts(id,project_id,task_id,run_id,candidate_id,candidate_digest,recipe_name,recipe_version,recipe_digest,recipe_path,entry,parameters,inputs,inputs_digest,inventory,inventory_digest,limits,environment,status,dir,started_by,started_at) VALUES('a','p','t','r','c','digest','name','1','digest','path','entry','{}','[]','digest','[]','digest','{}','{}','complete','dir','user','now');
            INSERT INTO recipe_cases(attempt_id,case_id,seq,status) VALUES('a','case',0,'ok');
            INSERT INTO evidence_blobs VALUES('blob',5,'text','now');
            INSERT INTO test_links(report_id,idx,attempt_id,linked_by,linked_at) VALUES('b',0,'a','user','now');
            INSERT INTO source_claims(id,project_id,task_id,claim,source_type,created_by,created_at) VALUES('s','p','t','claim','book','user','now');
            INSERT INTO advisory_runs(id,project_id,kind,status,tmux_session,dir,created_by,created_at,source_run_id,workspace,workspace_mode) VALUES('o','p','chat','exited','session','dir','user','now','r','work','read-only');
            INSERT INTO advisory_messages(id,advisory_id,project_id,task_id,seq,sender,text,created_at) VALUES('m','o','p','t',1,'user','preserve','now');
        "#).unwrap();
        drop(conn);
        let conn = open(&path).unwrap();
        assert_eq!(conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), SCHEMA_VERSION);
        for table in ["recipe_pins", "recipe_attempts", "recipe_cases", "evidence_blobs", "test_links", "source_claims"] {
            let count: i64 = conn.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1", [table], |r| r.get(0)).unwrap();
            assert_eq!(count, 0, "{table}");
        }
        assert_eq!(conn.query_row("SELECT text FROM advisory_messages WHERE id='m'", [], |r| r.get::<_, String>(0)).unwrap(), "preserve");
        assert_eq!(conn.query_row("SELECT workspace FROM advisory_runs WHERE id='o'", [], |r| r.get::<_, String>(0)).unwrap(), "work");
        assert_eq!(conn.query_row("SELECT title FROM tasks WHERE id='t'", [], |r| r.get::<_, String>(0)).unwrap(), "task");
        assert_eq!(conn.query_row("SELECT count(*) FROM candidates WHERE id='c'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(conn.query_row("SELECT count(*) FROM reports WHERE id='b'", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        // v11: runs can say which run they resumed; existing runs resumed nothing
        assert_eq!(conn.query_row("SELECT resumed_from FROM runs WHERE id='r'", [], |r| r.get::<_, Option<String>>(0)).unwrap(), None);
        assert_eq!(conn.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
    }
}
