use agentboard_core::board::{MoveOpts, NewTask, TaskUpdate};
use agentboard_core::model::*;
use agentboard_core::{AbError, Board, Config};
use std::path::Path;
use std::process::Command;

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
    let mv = |to, force| b.move_task(&user(), &t.id, to, &MoveOpts { reason: Some("because".into()), force, expected_version: None });
    // backlog -> in_progress is not standard
    assert!(matches!(mv(TaskStatus::InProgress, false), Err(AbError::Conflict(_))));
    mv(TaskStatus::Ready, false).unwrap();
    mv(TaskStatus::InProgress, false).unwrap();
    // done only through approval
    assert!(matches!(mv(TaskStatus::Done, false), Err(AbError::ApprovalRequired(_))));
    // review needs a final report
    assert!(matches!(mv(TaskStatus::Review, false), Err(AbError::Conflict(_))));
    // non-user cannot force, even with a reason
    let r = b.move_task(&hermes(), &t.id, TaskStatus::Review, &MoveOpts { reason: Some("x".into()), force: true, expected_version: None });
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
    };
    b.submit_user_report(&user(), &t.id, &body).unwrap();
    b.move_task(&user(), &t.id, TaskStatus::Review, &MoveOpts::default()).unwrap();
    // hermes cannot approve
    assert!(matches!(b.approve_done(&hermes(), &t.id, "", true), Err(AbError::ApprovalRequired(_))));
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
fn start_needs_approval_and_uncaged_needs_a_human() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = b.create_task(&user(), &NewTask { project_id: p.id.clone(), title: "t".into(), description: "d".into(), acceptance_criteria: "a".into(), status: Some(TaskStatus::Ready), ..Default::default() }).unwrap();
    let mut o = agentboard_core::runs::StartOpts::default();
    assert!(matches!(b.start_run(&hermes(), &t.id, &o), Err(AbError::ApprovalRequired(_))));
    o.confirmed = true; // a "confirmed" flag from a non-human actor is ignored
    assert!(matches!(b.start_run(&hermes(), &t.id, &o), Err(AbError::ApprovalRequired(_))));
    o.uncaged = true;
    assert!(matches!(b.start_run(&hermes(), &t.id, &o), Err(AbError::ApprovalRequired(_))));
    o.confirmed = false;
    assert!(matches!(b.start_run(&user(), &t.id, &o), Err(AbError::ApprovalRequired(_))));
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
    // hermes can never override, the user only with a reason
    assert!(matches!(b.move_task(&hermes(), &t.id, TaskStatus::Ready, &MoveOpts { reason: Some("x".into()), force: true, expected_version: None }), Err(AbError::ApprovalRequired(_))));
    assert!(b.move_task(&user(), &t.id, TaskStatus::Ready, &MoveOpts { reason: None, force: true, expected_version: None }).is_err());
    // defining it makes it ready for everyone (incl. Hermes)
    b.update_task(&hermes(), &t.id, &TaskUpdate { description: Some("build X".into()), acceptance_criteria: Some("X passes tests".into()), ..Default::default() }, None).unwrap();
    b.move_task(&hermes(), &t.id, TaskStatus::Ready, &MoveOpts::default()).unwrap();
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
    b.conn.execute_batch("DROP INDEX tasks_order; ALTER TABLE tasks DROP COLUMN position;").unwrap();
    b.conn.pragma_update(None, "user_version", 1).unwrap();
    drop(b);
    let b = board(d.path());
    let v = b.list_tasks(&p.id, None).unwrap();
    assert_eq!(v.iter().map(|t| t.title.as_str()).collect::<String>(), "AB");
    assert!(v[0].position < v[1].position);
}
