use agentboard_core::board::{MoveOpts, NewTask, TaskUpdate};
use agentboard_core::model::*;
use agentboard_core::{AbError, Board, Config};
use std::path::Path;
use std::process::Command;
use serde_json::json;

fn confirm(b: &Board, action: &str, target: &str, details: serde_json::Value) -> Option<agentboard_core::HumanConfirmation> {
    Some(b.confirmation_preview(action, target, details).unwrap().confirm_gui())
}

fn board(dir: &Path) -> Board {
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(dir.join("data"));
    Board::open(cfg).unwrap()
}

fn user() -> Actor {
    Actor::user("test")
}
fn hermes() -> Actor {
    Actor { kind: "hermes".into(), via: "cli".into() }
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
        let confirmation = if force { confirm(&b, "task.move", &t.id, json!({"to": to.as_str(), "reason": opts.reason, "force": force, "expected_version": opts.expected_version})) } else { None };
        b.move_task(&user(), &t.id, to, &opts, confirmation)
    };
    // backlog -> in_progress is not standard
    assert!(matches!(mv(TaskStatus::InProgress, false), Err(AbError::Conflict(_))));
    mv(TaskStatus::Ready, false).unwrap();
    mv(TaskStatus::InProgress, false).unwrap();
    // done only through approval
    assert!(matches!(mv(TaskStatus::Done, false), Err(AbError::ApprovalRequired(_))));
    // review needs a final report
    assert!(matches!(mv(TaskStatus::Review, false), Err(AbError::Conflict(_))));
    // a declared non-user has no confirmation, even with a reason
    let r = b.move_task(&hermes(), &t.id, TaskStatus::Review, &MoveOpts { reason: Some("x".into()), force: true, expected_version: None }, None);
    assert!(matches!(r, Err(AbError::ApprovalRequired(_))));
    // user override works, needs reason, and is recorded
    assert!(b.move_task(&user(), &t.id, TaskStatus::Review, &MoveOpts { reason: None, force: true, expected_version: None }, None).is_err());
    let o = mv(TaskStatus::Review, true).unwrap();
    assert!(o.warnings.iter().any(|w| w.contains("WITHOUT a final report")));
    let ev = b.list_events(None, Some(&t.id), None, 50, 0).unwrap();
    assert!(ev.iter().any(|e| e.kind == "task.review_requested" && e.data["warnings"].to_string().contains("WITHOUT")));
    // blocking needs a reason
    mv(TaskStatus::InProgress, false).unwrap();
    assert!(b.move_task(&user(), &t.id, TaskStatus::Blocked, &MoveOpts::default(), None).is_err());
}

#[test]
fn done_requires_user_review_and_acknowledgement() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    for s in [TaskStatus::Ready, TaskStatus::InProgress] {
        b.move_task(&user(), &t.id, s, &MoveOpts::default(), None).unwrap();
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
    let confirmation = confirm(&b, "report.submit", &t.id, json!({"body": body}));
    b.submit_user_report(&user(), &t.id, &body, confirmation).unwrap();
    b.move_task(&user(), &t.id, TaskStatus::Review, &MoveOpts::default(), None).unwrap();
    // a declared actor cannot approve without confirmation
    assert!(matches!(b.approve_done(&hermes(), &t.id, "", true, None), Err(AbError::ApprovalRequired(_))));
    // user must acknowledge the not_run test
    let issues = b.evidence_issues(&b.get_task(&t.id).unwrap()).unwrap();
    assert!(issues.iter().any(|i| i.contains("not_run")), "{issues:?}");
    assert!(matches!(b.approve_done(&user(), &t.id, "", false, None), Err(AbError::ApprovalRequired(_))));
    let confirmation = confirm(&b, "task.approve_done", &t.id, json!({"note": "ok", "acknowledge_open_issues": true}));
    let o = b.approve_done(&user(), &t.id, "ok", true, confirmation).unwrap();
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
    let e = b.add_repository(&user(), &p.id, repo.to_str().unwrap(), "", None, None).unwrap_err();
    assert!(e.to_string().contains("no commits"), "{e}");
    assert!(!repo.join(".git/refs/heads/main").exists());
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    std::fs::write(repo.join("dirty.txt"), "uncommitted").unwrap();
    let snapshot = |p: &Path| Command::new("git").arg("-C").arg(p).args(["status", "--porcelain"]).output().unwrap().stdout;
    let before = snapshot(&repo);
    // registering needs a human: an agent's label, a missing confirmation and a confirmation for other arguments all fail
    let args = json!({"path": repo.to_str().unwrap(), "label": "", "default_base": "main"});
    assert!(matches!(b.add_repository(&hermes(), &p.id, repo.to_str().unwrap(), "", Some("main"), None), Err(AbError::ApprovalRequired(_))));
    let other = confirm(&b, "project.register_repo", &p.id, json!({"path": "/somewhere/else", "label": "", "default_base": "main"}));
    assert!(matches!(b.add_repository(&user(), &p.id, repo.to_str().unwrap(), "", Some("main"), other), Err(AbError::ApprovalRequired(_))));
    assert!(b.list_repositories(&p.id).unwrap().is_empty());
    let r = b.add_repository(&user(), &p.id, repo.to_str().unwrap(), "", Some("main"), confirm(&b, "project.register_repo", &p.id, args)).unwrap();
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
fn start_needs_approval_and_uncaged_needs_a_human() {
    let d = tempfile::tempdir().unwrap();
    let mut b = board(d.path());
    b.cfg.permissions.allow_noninteractive_start = true;
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = b.create_task(&user(), &NewTask { project_id: p.id.clone(), title: "t".into(), description: "d".into(), acceptance_criteria: "a".into(), status: Some(TaskStatus::Ready), ..Default::default() }).unwrap();
    let mut o = agentboard_core::runs::StartOpts::default();
    assert!(matches!(b.start_run(&hermes(), &t.id, &o, None, None), Err(AbError::ApprovalRequired(_))));
    o.uncaged = true;
    assert!(matches!(b.start_run(&hermes(), &t.id, &o, None, None), Err(AbError::ApprovalRequired(_))));
    assert!(matches!(b.start_run(&user(), &t.id, &o, None, None), Err(AbError::ApprovalRequired(_))));
    assert_eq!(b.list_runs(None, false).unwrap().len(), 0, "nothing may be created by refused starts");
}

#[test]
fn export_is_complete_and_contains_no_credentials() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "Export me", "d", "goal").unwrap();
    let t = new_task(&b, &p.id, "Task one");
    let confirmation = confirm(&b, "decision.add", &p.id, json!({"task_id": &t.id, "title": "Pick X", "body": "why", "outcome": "X"}));
    b.add_decision(&user(), &p.id, Some(&t.id), "Pick X", "why", Some("X"), confirmation).unwrap();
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
    let e = b.move_task(&user(), &t.id, TaskStatus::Ready, &MoveOpts::default(), None).unwrap_err();
    assert!(e.to_string().contains("acceptance criteria"), "{e}");
    // an override needs confirmation and a reason
    assert!(matches!(b.move_task(&hermes(), &t.id, TaskStatus::Ready, &MoveOpts { reason: Some("x".into()), force: true, expected_version: None }, None), Err(AbError::ApprovalRequired(_))));
    assert!(b.move_task(&user(), &t.id, TaskStatus::Ready, &MoveOpts { reason: None, force: true, expected_version: None }, None).is_err());
    // defining it makes it ready for everyone (incl. Hermes)
    b.update_task(&hermes(), &t.id, &TaskUpdate { description: Some("build X".into()), acceptance_criteria: Some("X passes tests".into()), ..Default::default() }, None).unwrap();
    b.move_task(&hermes(), &t.id, TaskStatus::Ready, &MoveOpts::default(), None).unwrap();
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
    b.move_task(&user(), &c.id, TaskStatus::Ready, &MoveOpts::default(), None).unwrap();
    b.move_task(&user(), &a.id, TaskStatus::Ready, &MoveOpts::default(), None).unwrap();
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
    b.conn.execute_batch("DROP TABLE candidates; DROP TABLE proposal_decisions; ALTER TABLE reports DROP COLUMN raw_body; DROP TABLE consumed_confirmations; DROP INDEX tasks_order; ALTER TABLE tasks DROP COLUMN position; ALTER TABLE runs DROP COLUMN harness; DROP TABLE run_messages; DROP TABLE advisory_runs; DROP TABLE task_notes;").unwrap();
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
    b.conn.execute_batch("DROP TABLE candidates; DROP TABLE proposal_decisions; ALTER TABLE reports DROP COLUMN raw_body; ALTER TABLE runs DROP COLUMN harness; DROP TABLE run_messages; DROP TABLE advisory_runs; DROP TABLE task_notes;").unwrap();
    b.conn.pragma_update(None, "user_version", 3).unwrap();
    drop(b);
    let b = board(d.path());
    let version: i64 = b.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(version, agentboard_core::db::SCHEMA_VERSION, "the migration must bring a v3 database to the current version");
    let run = b.get_run("r-aaaaaaaaa1").unwrap();
    assert_eq!(run.harness, Harness::Pi, "runs from before omp existed are Pi runs");
    assert_eq!(run.status, RunStatus::Exited);
    // new rows can carry the other value, and an unknown one is refused when read
    b.conn.execute("UPDATE runs SET harness='omp' WHERE id='r-aaaaaaaaa1'", []).unwrap();
    assert_eq!(b.get_run("r-aaaaaaaaa1").unwrap().harness, Harness::Omp);
    // opening again changes nothing
    drop(b);
    assert_eq!(board(d.path()).get_run("r-aaaaaaaaa1").unwrap().harness, Harness::Omp);
}

#[test]
fn confirmation_binds_arguments_state_and_is_single_use_across_connections() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let other = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    let details = json!({"task_id": null, "title": "Pick", "body": "Context", "outcome": "A"});
    let preview = b.confirmation_preview("decision.add", &p.id, details).unwrap();
    assert!(matches!(b.add_decision(&user(), &p.id, None, "Pick", "Context", Some("B"), Some(preview.clone().confirm_gui())), Err(AbError::ApprovalRequired(_))));
    b.add_decision(&user(), &p.id, None, "Pick", "Context", Some("A"), Some(preview.clone().confirm_gui())).unwrap();
    assert!(matches!(other.add_decision(&user(), &p.id, None, "Pick", "Context", Some("A"), Some(preview.confirm_gui())), Err(AbError::ApprovalRequired(_))));

    let decision = b.add_decision(&hermes(), &p.id, Some(&t.id), "Question", "Context", None, None).unwrap();
    let preview = b.confirmation_preview("decision.decide", &decision.id, json!({"outcome": "yes"})).unwrap();
    let supersede = confirm(&other, "decision.supersede", &decision.id, json!({"note": "new context"}));
    other.supersede_decision(&user(), &decision.id, "new context", supersede).unwrap();
    assert!(matches!(b.decide(&user(), &decision.id, "yes", Some(preview.confirm_gui())), Err(AbError::ApprovalRequired(_))));
    assert_eq!(b.get_decision(&decision.id).unwrap().status, DecisionStatus::Superseded);
}

#[test]
fn changed_evidence_invalidates_completion_preview() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    for status in [TaskStatus::Ready, TaskStatus::InProgress] {
        b.move_task(&user(), &t.id, status, &MoveOpts::default(), None).unwrap();
    }
    let opts = MoveOpts { force: true, reason: Some("review without report".into()), expected_version: None };
    let approval = confirm(&b, "task.move", &t.id, json!({"to": "review", "reason": opts.reason, "force": true, "expected_version": null}));
    b.move_task(&user(), &t.id, TaskStatus::Review, &opts, approval).unwrap();
    let preview = b.confirmation_preview("task.approve_done", &t.id, json!({"note": "", "acknowledge_open_issues": true})).unwrap();
    b.add_decision(&hermes(), &p.id, Some(&t.id), "Late question", "", None, None).unwrap();
    assert!(matches!(b.approve_done(&user(), &t.id, "", true, Some(preview.confirm_gui())), Err(AbError::ApprovalRequired(_))));
    assert_eq!(b.get_task(&t.id).unwrap().status, TaskStatus::Review);
}

#[test]
fn start_confirmation_rejects_changed_options_and_task_revision() {
    let d = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(d.path().join("data"));
    cfg.pi.release_dir = Some(d.path().join("release"));
    let b = Board::open(cfg).unwrap();
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = b.create_task(&user(), &NewTask { project_id: p.id, title: "T".into(), description: "d".into(), acceptance_criteria: "a".into(), status: Some(TaskStatus::Ready), ..Default::default() }).unwrap();
    let opts = agentboard_core::runs::StartOpts { uncaged: true, model: Some("first".into()), ..Default::default() };
    let preview = b.confirmation_preview("run.start", &t.id, json!({"opts": opts, "request_id": null})).unwrap();
    let changed = agentboard_core::runs::StartOpts { model: Some("other".into()), ..opts.clone() };
    assert!(matches!(b.start_run(&user(), &t.id, &changed, Some(preview.clone().confirm_gui()), None), Err(AbError::ApprovalRequired(_))));
    b.update_task(&hermes(), &t.id, &TaskUpdate { goal: Some("new goal".into()), ..Default::default() }, None).unwrap();
    assert!(matches!(b.start_run(&user(), &t.id, &opts, Some(preview.confirm_gui()), None), Err(AbError::ApprovalRequired(_))));
    assert!(b.list_runs_for_task(&t.id).unwrap().is_empty());
}

#[test]
fn simultaneous_approvals_claim_one_start_request() {
    let d = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(d.path().join("data"));
    cfg.pi.agent_dir = d.path().join("no-agent");
    cfg.pi.release_dir = Some(d.path().join("no-release"));
    cfg.tmux.binary = d.path().join("no-tmux").display().to_string();
    let b = Board::open(cfg.clone()).unwrap();
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = b.create_task(&user(), &NewTask { project_id: p.id, title: "T".into(), description: "d".into(), acceptance_criteria: "a".into(), status: Some(TaskStatus::Ready), ..Default::default() }).unwrap();
    let request = b.create_start_request(&hermes(), &t.id, json!({}), "please start").unwrap();
    let opts = agentboard_core::runs::StartOpts { uncaged: true, ..Default::default() };
    let details = json!({"opts": opts, "request_id": request.id});
    let first = b.confirmation_preview("run.start", &t.id, details.clone()).unwrap().confirm_gui();
    let second = b.confirmation_preview("run.start", &t.id, details).unwrap().confirm_gui();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let threads: Vec<_> = [first, second].into_iter().map(|approval| {
        let cfg = cfg.clone();
        let task_id = t.id.clone();
        let request_id = request.id.clone();
        let opts = opts.clone();
        let barrier = barrier.clone();
        std::thread::spawn(move || {
            let b = Board::open(cfg).unwrap();
            barrier.wait();
            b.start_run(&user(), &task_id, &opts, Some(approval), Some(&request_id))
        })
    }).collect();
    for thread in threads { let _ = thread.join().unwrap(); }
    let runs = b.list_runs_for_task(&t.id).unwrap();
    assert_eq!(runs.len(), 1);
    let request = b.get_start_request(&request.id).unwrap();
    assert_eq!(request.status, "approved");
    assert_eq!(request.run_id.as_deref(), Some(runs[0].id.as_str()));
    assert_eq!(runs[0].status, RunStatus::Failed);
}

#[test]
fn live_run_activity_does_not_invalidate_stop_or_decision_confirmations() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    insert_run(&b, &t, "r-aaaaaaaaa1", "running").unwrap();
    let stop = b.confirmation_preview("run.stop", "r-aaaaaaaaa1", json!({})).unwrap();
    let add = b.confirmation_preview("decision.add", &p.id, json!({"task_id": t.id, "title": "Pick", "body": "", "outcome": "A"})).unwrap();
    // What a working agent does to its run row every few seconds.
    b.conn.execute("UPDATE runs SET status='waiting_for_user', activity='idle', activity_at='2026-01-01T00:00:05.000Z', last_event_at='2026-01-01T00:00:05.000Z', events_offset=512 WHERE id='r-aaaaaaaaa1'", []).unwrap();
    b.add_decision(&user(), &p.id, Some(&t.id), "Pick", "", Some("A"), Some(add.confirm_gui())).unwrap();
    let r = b.stop_run(&user(), "r-aaaaaaaaa1", Some(stop.confirm_gui()));
    assert!(!matches!(r, Err(AbError::ApprovalRequired(_))), "stop was rejected as stale: {r:?}");
    // A run that has ended meanwhile does invalidate a pending "mark" confirmation.
    insert_run(&b, &new_task(&b, &p.id, "U"), "r-aaaaaaaaa2", "unknown").unwrap();
    let mark = b.confirmation_preview("run.mark", "r-aaaaaaaaa2", json!({"status": "interrupted", "reason": "gone", "force": true})).unwrap();
    b.conn.execute("UPDATE runs SET status='exited' WHERE id='r-aaaaaaaaa2'", []).unwrap();
    assert!(matches!(b.mark_run(&user(), "r-aaaaaaaaa2", RunStatus::Interrupted, "gone", true, Some(mark.confirm_gui())), Err(AbError::ApprovalRequired(_))));
}

#[test]
fn migration_v5_adds_messages_sessions_and_notes_and_leaves_old_data_alone() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    insert_run(&b, &t, "r-aaaaaaaaa1", "exited").unwrap();
    // a v4 database: before messages, advisory sessions and notes existed
    b.conn.execute_batch("DROP TABLE candidates; DROP TABLE proposal_decisions; ALTER TABLE reports DROP COLUMN raw_body; DROP TABLE run_messages; DROP TABLE advisory_runs; DROP TABLE task_notes;").unwrap();
    b.conn.pragma_update(None, "user_version", 4).unwrap();
    drop(b);
    let b = board(d.path());
    let version: i64 = b.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(version, 6);
    assert_eq!(b.get_task(&t.id).unwrap().title, "T");
    assert_eq!(b.get_run("r-aaaaaaaaa1").unwrap().status, RunStatus::Exited);
    assert!(b.list_run_messages("r-aaaaaaaaa1").unwrap().is_empty());
    assert!(b.list_advisory(None, None).unwrap().is_empty());
    assert!(b.list_task_notes(&t.id).unwrap().is_empty());
}
