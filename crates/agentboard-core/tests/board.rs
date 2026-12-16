use agentboard_core::board::{MoveOpts, NewTask, TaskUpdate};
use agentboard_core::model::*;
use agentboard_core::{AbError, Board, Config};
use std::path::Path;
use std::process::Command;
use serde_json::json;

/// SQL that takes a current database back before migration v7 (drops what v7 adds).
const BEFORE_V7: &str = concat!(
    include_str!("fixtures/before_v11.sql"),
    "ALTER TABLE tasks DROP COLUMN created_by; ALTER TABLE tasks DROP COLUMN agent_touched_by; ALTER TABLE tasks DROP COLUMN agent_touched_at; ALTER TABLE tasks DROP COLUMN seen_by_owner_at; ALTER TABLE decisions DROP COLUMN agent_touched_by; ALTER TABLE decisions DROP COLUMN agent_touched_at; ALTER TABLE decisions DROP COLUMN seen_by_owner_at; DROP TABLE project_looks; DROP TABLE orchestrator_opens;"
);

fn board(dir: &Path) -> Board {
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(dir.join("data"));
    Board::open(cfg).unwrap()
}

fn user() -> Actor {
    Actor::user("test")
}
fn script_actor() -> Actor {
    Actor { kind: "script".into(), via: "cli".into() }
}

fn new_task(b: &Board, p: &str, title: &str) -> Task {
    b.create_task(&user(), &NewTask { project_id: p.into(), title: title.into(), description: "do it".into(), acceptance_criteria: "it works".into(), ..Default::default() }).unwrap()
}

fn insert_run(b: &Board, t: &Task, id: &str, status: &str) -> rusqlite::Result<usize> {
    b.conn.execute(
        "INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at) VALUES (?,?,?,?,1,'ab-x','/tmp','test','2026-01-01T00:00:00.000Z')",
        rusqlite::params![id, t.id, t.project_id, status],
    )
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git").arg("-C").arg(dir).args(args).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn standard_transitions_and_guards() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    let mv = |to: TaskStatus, force| {
        let opts = MoveOpts { reason: Some("because".into()), force, expected_version: None };
        b.move_task(&user(), &t.id, to, &opts)
    };
    // backlog -> in_progress is not standard
    assert!(matches!(mv(TaskStatus::InProgress, false), Err(AbError::Conflict(_))));
    mv(TaskStatus::Ready, false).unwrap();
    mv(TaskStatus::InProgress, false).unwrap();
    // done only through approval
    assert!(matches!(mv(TaskStatus::Done, false), Err(AbError::ApprovalRequired(_))));
    // review needs a final report
    assert!(matches!(mv(TaskStatus::Review, false), Err(AbError::Conflict(_))));
    // a declared non-user cannot force, even with a reason
    let r = b.move_task(&script_actor(), &t.id, TaskStatus::Review, &MoveOpts { reason: Some("x".into()), force: true, expected_version: None });
    assert!(matches!(r, Err(AbError::ApprovalRequired(_))));
    // user override works, needs reason, and is recorded
    assert!(b.move_task(&user(), &t.id, TaskStatus::Review, &MoveOpts { reason: None, force: true, expected_version: None }).is_err());
    let o = mv(TaskStatus::Review, true).unwrap();
    assert!(o.warnings.iter().any(|w| w.contains("WITHOUT a final report")));
    let ev = b.list_events(None, Some(&t.id), None, 50, 0).unwrap();
    assert!(ev.iter().any(|e| e.kind == "task.review_requested" && e.data["warnings"].to_string().contains("WITHOUT")));
    // blocking needs a reason
    mv(TaskStatus::InProgress, false).unwrap();
    assert!(b.move_task(&user(), &t.id, TaskStatus::Blocked, &MoveOpts::default()).is_err());
}

#[test]
fn done_requires_user_review_and_acknowledgement() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    for s in [TaskStatus::Ready, TaskStatus::InProgress] {
        b.move_task(&user(), &t.id, s, &MoveOpts::default()).unwrap();
    }
    let body = ReportBody {
        report_type: ReportType::Final,
        summary: "did it".into(),
        changes: vec![],
        open_items: vec![],
        decisions_needed: vec![],
        tests: vec![TestEntry { command_or_description: "integration".into(), result: TestResult::NotRun, evidence_reference: None }],
        risks: vec![],
        architecture_impact: "none".into(),
        timestamp: None,
        schema_version: 1,
        proposals: vec![],
    };
    assert!(matches!(b.submit_user_report(&script_actor(), &t.id, &body), Err(AbError::ApprovalRequired(_))));
    b.submit_user_report(&user(), &t.id, &body).unwrap();
    b.move_task(&user(), &t.id, TaskStatus::Review, &MoveOpts::default()).unwrap();
    // a declared actor cannot approve
    assert!(matches!(b.approve_done(&script_actor(), &t.id, "", true), Err(AbError::ApprovalRequired(_))));
    // user must acknowledge the not_run test
    let issues = b.evidence_issues(&b.get_task(&t.id).unwrap()).unwrap();
    assert!(issues.iter().any(|i| i.contains("not_run")), "{issues:?}");
    assert!(matches!(b.approve_done(&user(), &t.id, "", false), Err(AbError::ApprovalRequired(_))));
    let o = b.approve_done(&user(), &t.id, "ok", true).unwrap();
    assert_eq!(o.task.status, TaskStatus::Done);
    let ev = b.list_events(None, Some(&t.id), None, 50, 0).unwrap();
    assert!(ev.iter().any(|e| e.kind == "task.approved_done" && e.data["acknowledged_open_issues"].to_string().contains("not_run")));
}

#[test]
fn concurrent_updates_are_serialized() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    let cfg = b.cfg.clone();
    let mut handles = vec![];
    for i in 0..8 {
        let cfg = cfg.clone();
        let id = t.id.clone();
        handles.push(std::thread::spawn(move || {
            let b = Board::open(cfg).unwrap();
            b.update_task(&user(), &id, &TaskUpdate { description: Some(format!("writer {i}")), ..Default::default() }, Some(1))
        }));
    }
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1, "exactly one writer may win with version 1");
    assert!(results.iter().filter(|r| r.is_err()).all(|r| matches!(r, Err(AbError::Conflict(_)))));
    assert_eq!(b.get_task(&t.id).unwrap().version, 2);
}

#[test]
fn one_active_run_per_task() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    insert_run(&b, &t, "r-aaaaaaaaaa", "running").unwrap();
    assert!(insert_run(&b, &t, "r-bbbbbbbbbb", "starting").is_err(), "second active run must be rejected by the database");
    assert!(insert_run(&b, &t, "r-cccccccccc", "unknown").is_err(), "unknown counts as possibly alive");
    b.conn.execute("UPDATE runs SET status='exited' WHERE id='r-aaaaaaaaaa'", []).unwrap();
    insert_run(&b, &t, "r-bbbbbbbbbb", "starting").unwrap();
}

#[test]
fn dependency_cycles_and_foreign_projects_rejected() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let p2 = b.create_project(&user(), "Q", "", "").unwrap();
    let (a, c) = (new_task(&b, &p.id, "A"), new_task(&b, &p.id, "C"));
    b.add_dependency(&user(), &a.id, &c.id).unwrap();
    assert!(b.add_dependency(&user(), &c.id, &a.id).is_err());
    assert!(b.add_dependency(&user(), &a.id, &a.id).is_err());
    let other = new_task(&b, &p2.id, "X");
    assert!(b.add_dependency(&user(), &a.id, &other.id).is_err());
}

#[test]
fn report_ingest_treats_files_as_untrusted() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    insert_run(&b, &t, "r-aaaaaaaaaa", "running").unwrap();
    let run = b.get_run("r-aaaaaaaaaa").unwrap();
    let rep = b.run_out_dir(&run.id).join("reports");
    std::fs::create_dir_all(&rep).unwrap();
    let good = serde_json::json!({"schema":"agentboard.report.v1","run_id":run.id,"task_id":t.id,"report_type":"final","summary":"ok","tests":[{"command_or_description":"x","result":"not_run"}],"architecture_impact":"none"});
    std::fs::write(rep.join("1-good.json"), good.to_string()).unwrap();
    std::fs::write(rep.join("2-garbage.json"), "{not json").unwrap();
    let mut wrong = good.clone();
    wrong["run_id"] = "r-zzzzzzzzzz".into();
    std::fs::write(rep.join("3-otherrun.json"), wrong.to_string()).unwrap();
    std::fs::write(rep.join("4-huge.json"), vec![b' '; 300_000]).unwrap();
    // symlink to a file outside the output dir must not be read
    let secret = d.path().join("secret.json");
    std::fs::write(&secret, good.to_string()).unwrap();
    std::os::unix::fs::symlink(&secret, rep.join("5-link.json")).unwrap();
    // temp files are ignored
    std::fs::write(rep.join(".6-tmp.json"), good.to_string()).unwrap();
    let r = b.ingest_run_output(&run).unwrap();
    assert_eq!((r.new_reports, r.rejected_reports), (1, 4), "{r:?}");
    let reports = b.list_reports(&t.id).unwrap();
    assert_eq!(reports.iter().filter(|x| x.valid).count(), 1);
    assert!(reports.iter().filter(|x| !x.valid).all(|x| x.rejection_reason.is_some()));
    // idempotent
    let r2 = b.ingest_run_output(&run).unwrap();
    assert_eq!((r2.new_reports, r2.rejected_reports), (0, 0));
    // a report claiming to be for an agent run never becomes "done"
    assert_eq!(b.get_task(&t.id).unwrap().status, TaskStatus::Backlog);
}

#[test]
fn lifecycle_events_drive_waiting_status_only_from_signals() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    insert_run(&b, &t, "r-aaaaaaaaaa", "running").unwrap();
    let run = b.get_run("r-aaaaaaaaaa").unwrap();
    let out = b.run_out_dir(&run.id);
    std::fs::create_dir_all(&out).unwrap();
    // silence alone changes nothing
    b.ingest_run_output(&run).unwrap();
    assert_eq!(b.get_run(&run.id).unwrap().status, RunStatus::Running);
    let line = |k: &str| format!("{{\"kind\":\"{k}\",\"run_id\":\"{}\"}}\n", run.id);
    std::fs::write(out.join("events.jsonl"), line("agent_settled") + "{\"kind\":\"agent_start\",\"run_id\":\"r-other00000\"}\n").unwrap();
    b.ingest_run_output(&b.get_run(&run.id).unwrap()).unwrap();
    assert_eq!(b.get_run(&run.id).unwrap().status, RunStatus::WaitingForUser);
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().append(true).open(out.join("events.jsonl")).unwrap();
    f.write_all(line("agent_start").as_bytes()).unwrap();
    b.ingest_run_output(&b.get_run(&run.id).unwrap()).unwrap();
    assert_eq!(b.get_run(&run.id).unwrap().status, RunStatus::Running);
}

#[test]
fn registering_a_repo_never_modifies_it_and_needs_a_commit() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let repo = d.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    // no commits: refuse with an understandable error, do not "fix" it
    let e = b.add_repository(&user(), &p.id, repo.to_str().unwrap(), "", None).unwrap_err();
    assert!(e.to_string().contains("no commits"), "{e}");
    assert!(!repo.join(".git/refs/heads/main").exists());
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    std::fs::write(repo.join("dirty.txt"), "uncommitted").unwrap();
    let snapshot = |p: &Path| Command::new("git").arg("-C").arg(p).args(["status", "--porcelain"]).output().unwrap().stdout;
    let before = snapshot(&repo);
    // registering is the owner's: an agent's label is refused and nothing is registered
    assert!(matches!(b.add_repository(&script_actor(), &p.id, repo.to_str().unwrap(), "", Some("main")), Err(AbError::ApprovalRequired(_))));
    assert!(matches!(b.add_work_folder(&script_actor(), &p.id, repo.to_str().unwrap(), ""), Err(AbError::ApprovalRequired(_))));
    assert!(b.list_repositories(&p.id).unwrap().is_empty());
    let r = b.add_repository(&user(), &p.id, repo.to_str().unwrap(), "", Some("main")).unwrap();
    assert_eq!(snapshot(&repo), before);
    let task = b.create_task(&user(), &NewTask { project_id: p.id.clone(), title: "c".into(), repository_id: Some(r.id), description: "d".into(), acceptance_criteria: "a".into(), status: Some(TaskStatus::Ready), ..Default::default() }).unwrap();
    let pv = b.start_preview(&task.id, &Default::default()).unwrap();
    assert!(pv.warnings.iter().any(|w| w.contains("uncommitted") && w.contains("NOT part")), "{:?}", pv.warnings);
    // worktree creation refuses an existing branch
    let head = agentboard_core::git::resolve_commit(&repo, "main").unwrap();
    git(&repo, &["branch", "taken"]);
    let e = agentboard_core::git::create_worktree(&repo, "taken", &d.path().join("wt"), &head).unwrap_err();
    assert!(matches!(e, AbError::Conflict(_)));
}

#[test]
fn only_the_user_starts_runs_and_nothing_is_created_by_a_refused_start() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = b.create_task(&user(), &NewTask { project_id: p.id.clone(), title: "t".into(), description: "d".into(), acceptance_criteria: "a".into(), status: Some(TaskStatus::Ready), ..Default::default() }).unwrap();
    let mut o = agentboard_core::runs::StartOpts::default();
    assert!(matches!(b.start_run(&script_actor(), &t.id, &o, None), Err(AbError::ApprovalRequired(_))));
    o.uncaged = true;
    assert!(matches!(b.start_run(&script_actor(), &t.id, &o, None), Err(AbError::ApprovalRequired(_))));
    let orchestrator = agentboard_core::bridge::actor();
    assert!(matches!(b.start_run(&orchestrator, &t.id, &o, None), Err(AbError::ApprovalRequired(_))));
    assert!(matches!(b.start_runs_batch(&script_actor(), &[agentboard_core::runs::BatchItem { task_id: t.id.clone(), request_id: None, opts: Default::default() }]), Err(AbError::ApprovalRequired(_))));
    assert_eq!(b.list_runs(None, false).unwrap().len(), 0, "nothing may be created by refused starts");
}

#[test]
fn export_is_complete_and_contains_no_credentials() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "Export me", "d", "goal").unwrap();
    let t = new_task(&b, &p.id, "Task one");
    b.add_decision(&user(), &p.id, Some(&t.id), "Pick X", "why", Some("X")).unwrap();
    let j = agentboard_core::export::export_json(&b, &p.id).unwrap();
    assert_eq!(j["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(j["decisions"].as_array().unwrap().len(), 1);
    assert!(j["tasks"][0]["history"].as_array().unwrap().len() >= 1);
    let md = agentboard_core::export::export_markdown(&b, &p.id).unwrap();
    assert!(md.contains("Task one") && md.contains("Pick X"));
    let text = j.to_string().to_lowercase();
    assert!(!text.contains("apikey") && !text.contains("api_key"));
    let (jp, mp) = agentboard_core::export::write_export(&b, &p.id, Some(&d.path().join("exp"))).unwrap();
    assert!(jp.exists() && mp.exists());
    let bak = agentboard_core::export::backup_database(&b, Some(&d.path().join("bak.sqlite3"))).unwrap();
    assert!(bak.metadata().unwrap().len() > 0);
}

#[test]
fn ready_means_well_defined() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    // cannot even be created as ready without definition
    let r = b.create_task(&user(), &NewTask { project_id: p.id.clone(), title: "vague".into(), status: Some(TaskStatus::Ready), ..Default::default() });
    assert!(matches!(r, Err(AbError::Invalid(_))));
    // an idea is fine, but not ready
    let t = b.create_task(&user(), &NewTask { project_id: p.id.clone(), title: "idea".into(), ..Default::default() }).unwrap();
    let e = b.move_task(&user(), &t.id, TaskStatus::Ready, &MoveOpts::default()).unwrap_err();
    assert!(e.to_string().contains("acceptance criteria"), "{e}");
    // an override is the owner's and needs a reason
    assert!(matches!(b.move_task(&script_actor(), &t.id, TaskStatus::Ready, &MoveOpts { reason: Some("x".into()), force: true, expected_version: None }), Err(AbError::ApprovalRequired(_))));
    assert!(b.move_task(&user(), &t.id, TaskStatus::Ready, &MoveOpts { reason: None, force: true, expected_version: None }).is_err());
    // defining it makes it ready for everyone (incl. scripts)
    b.update_task(&script_actor(), &t.id, &TaskUpdate { description: Some("build X".into()), acceptance_criteria: Some("X passes tests".into()), ..Default::default() }, None).unwrap();
    b.move_task(&script_actor(), &t.id, TaskStatus::Ready, &MoveOpts::default()).unwrap();
}

#[test]
fn queue_order_within_a_lane() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let a = new_task(&b, &p.id, "A");
    let c = new_task(&b, &p.id, "B");
    let e = new_task(&b, &p.id, "C");
    let order = |b: &Board| b.list_tasks(&p.id, None).unwrap().into_iter().map(|t| t.title).collect::<Vec<_>>().join("");
    assert_eq!(order(&b), "ABC", "new tasks queue at the back");
    b.reorder_task(&user(), &e.id, QueueMove::Front).unwrap();
    assert_eq!(order(&b), "CAB");
    b.reorder_task(&user(), &e.id, QueueMove::Down).unwrap();
    assert_eq!(order(&b), "ACB");
    b.reorder_task(&user(), &a.id, QueueMove::Back).unwrap();
    assert_eq!(order(&b), "CBA");
    // at the edge: nothing happens, no error, no event
    let before = b.list_events(None, Some(&e.id), None, 50, 0).unwrap().len();
    b.reorder_task(&user(), &e.id, QueueMove::Up).unwrap();
    assert_eq!(b.list_events(None, Some(&e.id), None, 50, 0).unwrap().len(), before);
    // up/down only swap inside the same lane; entering a lane means the back of its queue
    b.move_task(&user(), &c.id, TaskStatus::Ready, &MoveOpts::default()).unwrap();
    b.move_task(&user(), &a.id, TaskStatus::Ready, &MoveOpts::default()).unwrap();
    let ready: Vec<_> = b.list_tasks(&p.id, Some(TaskStatus::Ready)).unwrap().into_iter().map(|t| t.title).collect();
    assert_eq!(ready, ["B", "A"]);
    b.reorder_task(&user(), &a.id, QueueMove::Up).unwrap();
    let ready: Vec<_> = b.list_tasks(&p.id, Some(TaskStatus::Ready)).unwrap().into_iter().map(|t| t.title).collect();
    assert_eq!(ready, ["A", "B"]);
    assert_eq!(b.get_task(&e.id).unwrap().title, "C"); // the idea in the other lane is untouched
}

#[test]
fn migration_gives_existing_tasks_their_creation_order() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    new_task(&b, &p.id, "A");
    new_task(&b, &p.id, "B");
    // simulate a pre-queue (v1) database, then reopen so the migration runs
    b.conn.execute_batch("DROP TABLE advisory_messages; DROP TABLE candidates; DROP TABLE proposal_decisions; ALTER TABLE reports DROP COLUMN raw_body; DROP INDEX tasks_order; ALTER TABLE tasks DROP COLUMN position; ALTER TABLE runs DROP COLUMN harness; DROP TABLE run_messages; DROP TABLE advisory_runs; DROP TABLE task_notes;").unwrap();
    b.conn.execute_batch(BEFORE_V7).unwrap();
    b.conn.pragma_update(None, "user_version", 1).unwrap();
    drop(b);
    let b = board(d.path());
    let v = b.list_tasks(&p.id, None).unwrap();
    assert_eq!(v.iter().map(|t| t.title.as_str()).collect::<String>(), "AB");
    assert!(v[0].position < v[1].position);
}

#[test]
fn migration_v4_adds_the_harness_and_old_runs_read_as_pi() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    insert_run(&b, &t, "r-aaaaaaaaa1", "exited").unwrap();
    // a v3 database: the schema before runs had a harness
    b.conn.execute_batch("DROP TABLE advisory_messages; DROP TABLE candidates; DROP TABLE proposal_decisions; ALTER TABLE reports DROP COLUMN raw_body; ALTER TABLE runs DROP COLUMN harness; DROP TABLE run_messages; DROP TABLE advisory_runs; DROP TABLE task_notes;").unwrap();
    b.conn.execute_batch(BEFORE_V7).unwrap();
    b.conn.pragma_update(None, "user_version", 3).unwrap();
    drop(b);
    let b = board(d.path());
    let version: i64 = b.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(version, agentboard_core::db::SCHEMA_VERSION, "the migration must bring a v3 database to the current version");
    let run = b.get_run("r-aaaaaaaaa1").unwrap();
    assert_eq!(run.harness, Harness::Pi, "runs from before omp existed stay readable as Pi runs (shown as \"pi (removed)\")");
    assert_eq!(run.status, RunStatus::Exited);
    // new rows can carry the other value, and an unknown one is refused when read
    b.conn.execute("UPDATE runs SET harness='omp' WHERE id='r-aaaaaaaaa1'", []).unwrap();
    assert_eq!(b.get_run("r-aaaaaaaaa1").unwrap().harness, Harness::Omp);
    // opening again changes nothing
    drop(b);
    assert_eq!(board(d.path()).get_run("r-aaaaaaaaa1").unwrap().harness, Harness::Omp);
}

#[test]
fn migration_v5_adds_messages_sessions_and_notes_and_leaves_old_data_alone() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    insert_run(&b, &t, "r-aaaaaaaaa1", "exited").unwrap();
    // a v4 database: before messages, advisory sessions and notes existed
    b.conn.execute_batch("DROP TABLE advisory_messages; DROP TABLE candidates; DROP TABLE proposal_decisions; ALTER TABLE reports DROP COLUMN raw_body; DROP TABLE run_messages; DROP TABLE advisory_runs; DROP TABLE task_notes;").unwrap();
    b.conn.execute_batch(BEFORE_V7).unwrap();
    b.conn.pragma_update(None, "user_version", 4).unwrap();
    drop(b);
    let b = board(d.path());
    let version: i64 = b.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(version, agentboard_core::db::SCHEMA_VERSION);
    assert_eq!(b.get_task(&t.id).unwrap().title, "T");
    assert_eq!(b.get_run("r-aaaaaaaaa1").unwrap().status, RunStatus::Exited);
    assert!(b.list_run_messages("r-aaaaaaaaa1").unwrap().is_empty());
    assert!(b.list_advisory(None, None).unwrap().is_empty());
    assert!(b.list_task_notes(&t.id).unwrap().is_empty());
}

fn write_standin_omp(path: &std::path::Path) {
    use agentboard_core::omp;
    let flags: String = omp::REQUIRED_FLAGS.iter().map(|f| format!("      {f}=<value>\n")).collect();
    let mut m = serde_json::Map::new();
    for (k, v) in omp::required_settings() {
        m.insert(k.to_string(), json!({"value": v}));
    }
    let body = format!(
        "#!/bin/sh\ncase \"$1\" in\n--version) echo 'omp/19.4.11'; exit 0;;\n--help) cat <<'EOT'\n{flags}EOT\nexit 0;;\nconfig) cat <<'EOT'\n{}\nEOT\nexit 0;;\nesac\nexit 1\n",
        serde_json::Value::Object(m)
    );
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

#[test]
fn simultaneous_starts_claim_one_start_request() {
    let d = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(d.path().join("data"));
    // a stand-in that answers like omp for the checks of a start; there is no tmux, so the start fails closed
    let omp_path = d.path().join("bin/omp");
    write_standin_omp(&omp_path);
    cfg.omp.binary = Some(omp_path);
    cfg.omp.model = Some("stand/model".into());
    cfg.omp.credential_provider = Some("none".into());
    cfg.tmux.binary = d.path().join("no-tmux").display().to_string();
    let b = Board::open(cfg.clone()).unwrap();
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = b.create_task(&user(), &NewTask { project_id: p.id, title: "T".into(), description: "d".into(), acceptance_criteria: "a".into(), status: Some(TaskStatus::Ready), ..Default::default() }).unwrap();
    let request = b.create_start_request(&script_actor(), &t.id, json!({}), "please start").unwrap();
    let opts = agentboard_core::runs::StartOpts { uncaged: true, ..Default::default() };
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let threads: Vec<_> = (0..2).map(|_| {
        let cfg = cfg.clone();
        let task_id = t.id.clone();
        let request_id = request.id.clone();
        let opts = opts.clone();
        let barrier = barrier.clone();
        std::thread::spawn(move || {
            let b = Board::open(cfg).unwrap();
            barrier.wait();
            b.start_run(&user(), &task_id, &opts, Some(&request_id))
        })
    }).collect();
    for thread in threads { let _ = thread.join().unwrap(); }
    let runs = b.list_runs_for_task(&t.id).unwrap();
    assert_eq!(runs.len(), 1, "two simultaneous starts of one request produce one run");
    let request = b.get_start_request(&request.id).unwrap();
    assert_eq!(request.status, "approved");
    assert_eq!(request.run_id.as_deref(), Some(runs[0].id.as_str()));
    assert_eq!(runs[0].status, RunStatus::Failed);
}

#[test]
fn users_act_without_any_confirmation_and_other_actors_cannot_decide_force_start_or_approve() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let orchestrator = agentboard_core::bridge::actor();
    let p = b.create_project(&user(), "P", "", "").unwrap();
    // deciding: the user just does it; nobody else can, not even by recording a decision with an outcome
    let q = b.add_decision(&orchestrator, &p.id, None, "Which?", "", None).unwrap();
    for who in [script_actor(), orchestrator.clone(), Actor { kind: "agent".into(), via: "x".into() }] {
        assert!(matches!(b.decide(&who, &q.id, "A"), Err(AbError::ApprovalRequired(_))), "{}", who.label());
        assert!(matches!(b.supersede_decision(&who, &q.id, ""), Err(AbError::ApprovalRequired(_))));
        assert!(matches!(b.add_decision(&who, &p.id, None, "Done deal", "", Some("A")), Err(AbError::ApprovalRequired(_))));
    }
    assert_eq!(b.get_decision(&q.id).unwrap().status, DecisionStatus::Open);
    assert_eq!(b.decide(&user(), &q.id, "A").unwrap().status, DecisionStatus::Decided);
    // forcing, completing and the start-request verdict are the owner's
    let t = new_task(&b, &p.id, "T");
    assert!(matches!(b.move_task(&script_actor(), &t.id, TaskStatus::Done, &MoveOpts::default()), Err(AbError::ApprovalRequired(_))));
    assert!(matches!(b.move_task(&orchestrator, &t.id, TaskStatus::InProgress, &MoveOpts { reason: Some("r".into()), force: true, expected_version: None }), Err(AbError::ApprovalRequired(_))));
    assert!(matches!(b.approve_done(&orchestrator, &t.id, "", true), Err(AbError::ApprovalRequired(_))));
    let req = b.create_start_request(&script_actor(), &t.id, json!({}), "").unwrap();
    assert!(matches!(b.close_start_request(&script_actor(), &req.id, "rejected", None, ""), Err(AbError::ApprovalRequired(_))));
    b.close_start_request(&script_actor(), &req.id, "cancelled", None, "withdrawn").unwrap();
    // the orchestrator cannot even create or move a task into ready
    let ready = NewTask { project_id: p.id.clone(), title: "r".into(), description: "d".into(), acceptance_criteria: "a".into(), status: Some(TaskStatus::Ready), ..Default::default() };
    assert!(matches!(b.create_task(&orchestrator, &ready), Err(AbError::ApprovalRequired(_))));
    let idea = b.create_task(&orchestrator, &NewTask { status: None, ..ready.clone() }).unwrap();
    assert_eq!(idea.status, TaskStatus::Backlog);
    assert!(matches!(b.move_task(&orchestrator, &idea.id, TaskStatus::Ready, &MoveOpts::default()), Err(AbError::ApprovalRequired(_))));
    b.move_task(&user(), &idea.id, TaskStatus::Ready, &MoveOpts::default()).unwrap();
    // stop, mark and close are the owner's too
    insert_run(&b, &t, "r-aaaaaaaaa1", "running").unwrap();
    assert!(matches!(b.stop_run(&script_actor(), "r-aaaaaaaaa1"), Err(AbError::ApprovalRequired(_))));
    assert!(matches!(b.mark_run(&script_actor(), "r-aaaaaaaaa1", RunStatus::Interrupted, "x", true), Err(AbError::ApprovalRequired(_))));
    assert!(matches!(b.close_session(&script_actor(), "r-aaaaaaaaa1"), Err(AbError::ApprovalRequired(_))));
}

#[test]
fn migration_v7_drops_the_nonce_table_adds_the_seen_markers_and_keeps_all_data() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let orchestrator = agentboard_core::bridge::actor();
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let mine = new_task(&b, &p.id, "mine");
    let theirs = b.create_task(&orchestrator, &NewTask { project_id: p.id.clone(), title: "theirs".into(), ..Default::default() }).unwrap();
    let dec = b.add_decision(&orchestrator, &p.id, None, "Q", "", None).unwrap();
    insert_run(&b, &mine, "r-aaaaaaaaa1", "exited").unwrap();
    b.conn.execute_batch("DROP TABLE advisory_messages; DROP TABLE IF EXISTS test_links; DROP TABLE IF EXISTS recipe_cases; DROP TABLE IF EXISTS recipe_attempts; DROP TABLE IF EXISTS recipe_pins; DROP TABLE IF EXISTS evidence_blobs; DROP TABLE IF EXISTS source_claims;").unwrap();
    // a v6 database: the nonce table still exists, none of the v7 columns do
    b.conn.execute_batch(BEFORE_V7).unwrap();
    b.conn.execute_batch("CREATE TABLE consumed_confirmations (nonce TEXT PRIMARY KEY, consumed_at TEXT NOT NULL); INSERT INTO consumed_confirmations VALUES ('n', 'x');").unwrap();
    b.conn.pragma_update(None, "user_version", 6).unwrap();
    drop(b);
    let b = board(d.path());
    let version: i64 = b.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(version, agentboard_core::db::SCHEMA_VERSION);
    let tables: i64 = b.conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name='consumed_confirmations'", [], |r| r.get(0)).unwrap();
    assert_eq!(tables, 0, "the nonce table is gone");
    // all data is still there; old rows read as seen (nothing floods the owner after an update)
    assert_eq!(b.get_task(&mine.id).unwrap().title, "mine");
    assert_eq!(b.get_task(&theirs.id).unwrap().title, "theirs");
    assert_eq!(b.get_decision(&dec.id).unwrap().title, "Q");
    assert_eq!(b.get_run("r-aaaaaaaaa1").unwrap().status, RunStatus::Exited);
    assert!(b.get_task(&theirs.id).unwrap().unseen_from().is_none());
    // who created a task is recovered from the event log
    assert_eq!(b.get_task(&theirs.id).unwrap().created_by, "orchestrator@bridge");
    assert_eq!(b.get_task(&mine.id).unwrap().created_by, "user@test");
    let owned: i64 = b.conn.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name IN ('project_looks','orchestrator_opens')", [], |r| r.get(0)).unwrap();
    assert_eq!(owned, 2);
}

#[test]
fn agent_changes_are_marked_until_the_owner_opens_them_and_show_in_needs_you() {
    use agentboard_core::needsyou::needs_you;
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let orchestrator = agentboard_core::bridge::actor();
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let mine = new_task(&b, &p.id, "mine");
    assert!(mine.unseen_from().is_none(), "what the owner makes is never marked");
    let theirs = b.create_task(&orchestrator, &NewTask { project_id: p.id.clone(), title: "theirs".into(), ..Default::default() }).unwrap();
    assert_eq!(theirs.created_by, "orchestrator@bridge");
    assert_eq!(theirs.unseen_from().as_deref(), Some("orchestrator"));
    let dec = b.add_decision(&orchestrator, &p.id, None, "Which one?", "", None).unwrap();
    assert_eq!(dec.unseen_from().as_deref(), Some("orchestrator"));
    // a change by an agent to the owner's own task marks it too; the runner's bookkeeping does not
    b.update_task(&orchestrator, &mine.id, &TaskUpdate { goal: Some("g".into()), ..Default::default() }, None).unwrap();
    assert_eq!(b.get_task(&mine.id).unwrap().unseen_from().as_deref(), Some("orchestrator"));
    // Needs you: one lowest-priority group, never a blocking item
    let items = needs_you(&b, Some(&p.id)).unwrap();
    let group = items.iter().find(|i| i.category == "agent_new").expect("group item");
    assert_eq!(group.title, "new from agents: 2 tasks, 1 decisions");
    assert_eq!(items.last().unwrap().category, "agent_new", "lowest priority: after everything else");
    assert_eq!(items.iter().map(|i| i.priority).max(), Some(7));
    // opening a task clears its marker; the rest stays
    b.mark_task_seen(&theirs.id).unwrap();
    assert!(b.get_task(&theirs.id).unwrap().unseen_from().is_none());
    assert_eq!(needs_you(&b, Some(&p.id)).unwrap().iter().find(|i| i.category == "agent_new").unwrap().title, "new from agents: 1 tasks, 1 decisions");
    // a later change by an agent marks it again
    // Even an equal or later seen timestamp must not hide a subsequent agent change.
    b.conn.execute("UPDATE tasks SET seen_by_owner_at='9999-01-01T00:00:00.000Z' WHERE id=?", [&theirs.id]).unwrap();
    b.update_task(&orchestrator, &theirs.id, &TaskUpdate { goal: Some("again".into()), ..Default::default() }, None).unwrap();
    assert!(b.get_task(&theirs.id).unwrap().unseen_from().is_some());
    b.mark_decision_seen(&dec.id).unwrap();
    b.conn.execute("UPDATE decisions SET seen_by_owner_at='9999-01-01T00:00:00.000Z' WHERE id=?", [&dec.id]).unwrap();
    b.conn.execute("UPDATE decisions SET agent_touched_at=seen_by_owner_at WHERE id=?", [&dec.id]).unwrap();
    agentboard_core::board::log_event(&b.conn, "orchestrator@bridge", Some(&p.id), None, None, "decision.updated", "updated", serde_json::json!({"decision_id": dec.id})).unwrap();
    assert!(b.get_decision(&dec.id).unwrap().unseen_from().is_some());
    // "mark all seen" clears everything, and the group disappears
    assert_eq!(b.mark_all_seen(Some(&p.id)).unwrap(), 3);
    assert!(needs_you(&b, Some(&p.id)).unwrap().iter().all(|i| i.category != "agent_new"));
    assert!(b.unseen_agent_items(None).unwrap().tasks.is_empty());
}

#[test]
fn the_change_feed_lists_raw_events_since_the_last_look_by_project_actor_and_kind() {
    use agentboard_core::visibility::{parse_since, render_changes};
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let orchestrator = agentboard_core::bridge::actor();
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let other = b.create_project(&user(), "Other", "", "").unwrap();
    let t = new_task(&b, &p.id, "before the look");
    assert!(b.last_looked(&p.id).unwrap().is_none());
    b.mark_looked(&p.id).unwrap();
    assert!(b.changes_since_last_look(&p.id).unwrap().is_empty(), "nothing after the look yet");
    // a scripted sequence of events after the look
    let idea = b.create_task(&orchestrator, &NewTask { project_id: p.id.clone(), title: "an idea".into(), ..Default::default() }).unwrap();
    b.update_task(&orchestrator, &idea.id, &TaskUpdate { goal: Some("g".into()), ..Default::default() }, None).unwrap();
    b.add_decision(&orchestrator, &p.id, None, "Which one?", "", None).unwrap();
    b.move_task(&user(), &t.id, TaskStatus::Ready, &MoveOpts::default()).unwrap();
    insert_run(&b, &t, "r-aaaaaaaaa1", "running").unwrap();
    {
        use agentboard_core::board::log_event;
        log_event(&b.conn, "runner", Some(&p.id), Some(&t.id), Some("r-aaaaaaaaa1"), "run.created", "caged omp run", json!({})).unwrap();
        log_event(&b.conn, "agent", Some(&p.id), Some(&t.id), Some("r-aaaaaaaaa1"), "report.received", "final: done", json!({"report_id": "b-x"})).unwrap();
        log_event(&b.conn, "runner", Some(&p.id), Some(&t.id), Some("r-aaaaaaaaa1"), "run.ended", "exited", json!({})).unwrap();
        log_event(&b.conn, "orchestrator@bridge", Some(&p.id), Some(&t.id), Some("r-aaaaaaaaa1"), "run.message_queued", "use the second sensor", json!({})).unwrap();
        log_event(&b.conn, "runner", Some(&p.id), None, None, "cage.probe_ok", "noise", json!({})).unwrap();
        log_event(&b.conn, "user@gui", Some(&other.id), None, None, "project.updated", "elsewhere", json!({})).unwrap();
    }
    let feed = b.changes_since_last_look(&p.id).unwrap();
    let kinds: Vec<(String, String, String)> = feed.iter().map(|c| (c.actor.clone(), c.category.clone(), c.kind.clone())).collect();
    let k = |a: &str, c: &str, k: &str| (a.to_string(), c.to_string(), k.to_string());
    assert_eq!(kinds, vec![
        k("orchestrator@bridge", "tasks", "task.created"),
        k("orchestrator@bridge", "tasks", "task.updated"),
        k("orchestrator@bridge", "decisions", "decision.opened"),
        k("user@test", "tasks", "task.moved"),
        k("runner", "runs", "run.created"),
        k("agent", "reports", "report.received"),
        k("runner", "runs", "run.ended"),
        k("orchestrator@bridge", "messages", "run.message_queued"),
    ], "the other project and bookkeeping noise are not in the feed; everything before the look is not either");
    let text = render_changes(&b, &feed);
    assert!(text.contains(&format!("== project {} P", p.id)) && !text.contains("Other"), "{text}");
    let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s} missing in\n{text}"));
    assert!(at("-- agent") < at("-- orchestrator@bridge") && at("-- orchestrator@bridge") < at("-- runner"), "grouped by actor: {text}");
    assert!(text.contains("use the second sensor") && text.contains("final: done"), "the raw messages are there, not a summary: {text}");
    // --since takes a time, a date or an age
    assert_eq!(b.changes_since(Some(&p.id), &parse_since("1h").unwrap()).unwrap().len(), b.changes_after(Some(&p.id), 0).unwrap().len());
    assert!(b.changes_since(Some(&p.id), &parse_since("2999-01-01").unwrap()).unwrap().is_empty());
    assert!(parse_since("yesterday").is_err());
    // looking again moves the marker
    b.mark_looked(&p.id).unwrap();
    assert!(b.changes_since_last_look(&p.id).unwrap().is_empty());
}

#[test]
fn migration_v9_keeps_advisory_sessions_and_allows_chats() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    // a v8 database: advisory_runs without the chat columns and kind, no advisory_messages
    b.conn.execute_batch(
        "DROP TABLE advisory_messages;
         CREATE TABLE advisory_old (id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), kind TEXT NOT NULL CHECK (kind IN ('orchestrator','challenge')), status TEXT NOT NULL, status_note TEXT NOT NULL DEFAULT '', task_id TEXT, report_id TEXT, claim TEXT NOT NULL DEFAULT '', requested_by TEXT, tmux_session TEXT NOT NULL, dir TEXT NOT NULL, model TEXT, permissions TEXT NOT NULL DEFAULT '{}', created_by TEXT NOT NULL, created_at TEXT NOT NULL, started_at TEXT, ended_at TEXT, exit_code INTEGER, runner_pid INTEGER, runner_starttime INTEGER, agent_pid INTEGER, agent_starttime INTEGER, boot_id TEXT, activity TEXT NOT NULL DEFAULT 'unknown', activity_at TEXT, last_event_at TEXT, events_offset INTEGER NOT NULL DEFAULT 0, opens INTEGER NOT NULL DEFAULT 1);
         DROP TABLE advisory_runs; ALTER TABLE advisory_old RENAME TO advisory_runs;
         CREATE UNIQUE INDEX advisory_one_live_orchestrator ON advisory_runs(project_id) WHERE kind = 'orchestrator' AND status IN ('starting','running','waiting_for_user','unknown');",
    ).unwrap();
    b.conn.execute_batch(include_str!("fixtures/before_v11.sql")).unwrap();
    for (id, kind, status) in [("o-aaaaaaaaa1", "orchestrator", "exited"), ("o-aaaaaaaaa2", "challenge", "failed"), ("o-aaaaaaaaa3", "orchestrator", "running")] {
        b.conn.execute("INSERT INTO advisory_runs (id,project_id,kind,status,tmux_session,dir,created_by,created_at,opens) VALUES (?,?,?,?,'ab-x','/tmp/x','test','2026-01-01T00:00:00.000Z',3)", [id, &p.id, kind, status]).unwrap();
    }
    b.conn.pragma_update(None, "user_version", 8).unwrap();
    drop(b);
    let b = board(d.path());
    let all = b.list_advisory(None, None).unwrap();
    assert_eq!(all.iter().map(|a| (a.id.as_str(), a.kind.as_str(), a.status.as_str(), a.opens)).collect::<Vec<_>>(), vec![("o-aaaaaaaaa1", "orchestrator", "exited", 3), ("o-aaaaaaaaa2", "challenge", "failed", 3), ("o-aaaaaaaaa3", "orchestrator", "running", 3)]);
    assert!(all.iter().all(|a| a.source_run_id.is_none() && a.workspace.is_empty()));
    // the one-live-orchestrator rule survived the rebuild
    assert!(b.conn.execute("INSERT INTO advisory_runs (id,project_id,kind,status,tmux_session,dir,created_by,created_at) VALUES ('o-aaaaaaaaa4',?,'orchestrator','starting','ab-y','/tmp/y','test','2026-01-01T00:00:00.000Z')", [&p.id]).is_err());
    // a chat of a run can be recorded, and only one may be live per source
    let t = new_task(&b, &p.id, "T");
    insert_run(&b, &t, "r-aaaaaaaaa1", "exited").unwrap();
    let chat = |id: &str| b.conn.execute("INSERT INTO advisory_runs (id,project_id,kind,status,tmux_session,dir,created_by,created_at,source_run_id) VALUES (?,?,'chat','starting','ab-c','/tmp/c','test','2026-01-01T00:00:00.000Z','r-aaaaaaaaa1')", [id, &p.id]);
    chat("o-bbbbbbbbb1").unwrap();
    assert!(chat("o-bbbbbbbbb2").is_err(), "one live chat per source");
    b.conn.execute("UPDATE advisory_runs SET status='exited' WHERE id='o-bbbbbbbbb1'", []).unwrap();
    chat("o-bbbbbbbbb2").unwrap();
}
