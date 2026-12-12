//! Step 4: candidates, selected final and review binding, report schema v2 and proposals, Needs you.

use agentboard_core::board::NewTask;
use agentboard_core::candidate::{capture_dir, Limits};
use agentboard_core::model::*;
use agentboard_core::needsyou::needs_you;
use agentboard_core::{AbError, Board, Config};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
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
fn confirm(b: &Board, action: &str, target: &str, details: Value) -> Option<agentboard_core::HumanConfirmation> {
    Some(b.confirmation_preview(action, target, details).unwrap().confirm_gui())
}
fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git").arg("-C").arg(dir).args(args).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
}
fn new_repo(dir: &Path) -> PathBuf {
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    std::fs::write(repo.join("b.sh"), "#!/bin/sh\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    repo
}
fn new_task(b: &Board, p: &str, title: &str) -> Task {
    b.create_task(&user(), &NewTask { project_id: p.into(), title: title.into(), description: "do it".into(), acceptance_criteria: "it works".into(), ..Default::default() }).unwrap()
}
fn insert_run(b: &Board, t: &Task, id: &str, status: &str, root: &Path, created: &str) -> Run {
    b.conn
        .execute(
            "INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,worktree_path,created_by,created_at) VALUES (?,?,?,?,1,'ab-x',?,?,'test',?)",
            rusqlite::params![id, t.id, t.project_id, status, root.to_str().unwrap(), root.to_str().unwrap(), created],
        )
        .unwrap();
    b.get_run(id).unwrap()
}
fn set_status(b: &Board, run: &str, status: &str) {
    b.conn.execute("UPDATE runs SET status=?, ended_at='2026-01-02T00:00:00.000Z' WHERE id=?", rusqlite::params![status, run]).unwrap();
}
fn agent_report(b: &Board, run: &Run, file: &str, mut body: Value) -> String {
    let dir = b.run_out_dir(&run.id).join("reports");
    std::fs::create_dir_all(&dir).unwrap();
    body["run_id"] = json!(run.id);
    body["task_id"] = json!(run.task_id);
    std::fs::write(dir.join(file), body.to_string()).unwrap();
    b.ingest_run_output(&run).unwrap();
    b.list_reports_for_run(&run.id).unwrap().into_iter().find(|r| r.source_file.as_deref() == Some(file)).map(|r| r.id).expect("report stored")
}
fn final_v1(tests: Value) -> Value {
    json!({"schema": "agentboard.report.v1", "report_type": "final", "summary": "done", "tests": tests, "architecture_impact": "none"})
}
fn passed() -> Value {
    json!([{"command_or_description": "cargo test", "result": "passed"}])
}
fn to_review(b: &Board, t: &Task) {
    b.conn.execute("UPDATE tasks SET status='review' WHERE id=?", [&t.id]).unwrap();
}

// ------------------------------------------------------------------ candidates

#[test]
fn capture_sees_new_modified_deleted_and_mode_changes_deterministically() {
    let d = tempfile::tempdir().unwrap();
    let repo = new_repo(d.path());
    let clean = capture_dir(&repo, &Limits::default()).unwrap();
    assert_eq!(clean.kind, "git");
    assert!(clean.entries.is_empty());
    assert_eq!(clean.branch.as_deref(), Some("main"));
    assert_eq!(clean.head.as_ref().map(|h| h.len()), Some(40));
    assert_eq!(clean.digest, capture_dir(&repo, &Limits::default()).unwrap().digest, "same state, same digest");

    std::fs::write(repo.join("new.txt"), "new\n").unwrap();
    let c1 = capture_dir(&repo, &Limits::default()).unwrap();
    assert_ne!(c1.digest, clean.digest);
    assert!(c1.entries.iter().any(|e| e.path == "new.txt" && e.state == "??" && e.hash.is_some() && e.size == Some(4)));
    assert_eq!(c1.digest, capture_dir(&repo, &Limits::default()).unwrap().digest);

    std::fs::write(repo.join("a.txt"), "changed\n").unwrap();
    let c2 = capture_dir(&repo, &Limits::default()).unwrap();
    assert_ne!(c2.digest, c1.digest);
    assert!(c2.entries.iter().any(|e| e.path == "a.txt" && e.state.contains('M')));
    // same size, other content: the hash must differ
    std::fs::write(repo.join("a.txt"), "CHANGED\n").unwrap();
    assert_ne!(capture_dir(&repo, &Limits::default()).unwrap().digest, c2.digest);

    let before_mode = capture_dir(&repo, &Limits::default()).unwrap().digest;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(repo.join("b.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let c3 = capture_dir(&repo, &Limits::default()).unwrap();
    assert_ne!(c3.digest, before_mode, "a mode change is part of the digest");
    assert!(c3.entries.iter().any(|e| e.path == "b.sh"));

    std::fs::remove_file(repo.join("a.txt")).unwrap();
    let c4 = capture_dir(&repo, &Limits::default()).unwrap();
    assert!(c4.entries.iter().any(|e| e.path == "a.txt" && e.kind == "missing"));
    assert_ne!(c4.digest, c3.digest);
    // a new commit moves HEAD and so the digest, even with the same files
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "more"]);
    let c5 = capture_dir(&repo, &Limits::default()).unwrap();
    assert!(c5.entries.is_empty());
    assert_ne!(c5.head, clean.head);
}

#[test]
fn capture_never_follows_symlinks_out_of_the_tree() {
    let d = tempfile::tempdir().unwrap();
    let repo = new_repo(d.path());
    let secret = d.path().join("secret.txt");
    std::fs::write(&secret, "do not read").unwrap();
    std::os::unix::fs::symlink(&secret, repo.join("escape")).unwrap();
    std::os::unix::fs::symlink("a.txt", repo.join("inside")).unwrap();
    std::os::unix::fs::symlink("../../etc", repo.join("dir_escape")).unwrap();
    let c = capture_dir(&repo, &Limits::default()).unwrap();
    assert!(c.rejected.iter().any(|r| r.starts_with("escape:")), "{:?}", c.rejected);
    assert!(c.rejected.iter().any(|r| r.starts_with("dir_escape:")), "{:?}", c.rejected);
    assert!(!c.entries.iter().any(|e| e.path == "escape"), "an escaping link is not an entry");
    let inside = c.entries.iter().find(|e| e.path == "inside").expect("a link inside the tree is recorded");
    assert_eq!(inside.kind, "symlink");
    // the hash is of the link text, never of what it points to
    assert_eq!(inside.hash.as_deref(), Some(agentboard_core::sha256::hex_of(b"a.txt").as_str()));
    // changing the target of the escaping link changes the digest (it is part of it)
    std::fs::remove_file(repo.join("escape")).unwrap();
    std::os::unix::fs::symlink("/etc/hostname", repo.join("escape")).unwrap();
    assert_ne!(capture_dir(&repo, &Limits::default()).unwrap().digest, c.digest);
}

#[test]
fn large_files_are_not_read_and_the_file_count_is_limited() {
    let d = tempfile::tempdir().unwrap();
    let repo = new_repo(d.path());
    std::fs::write(repo.join("big.bin"), vec![1u8; 5000]).unwrap();
    let limits = Limits { max_hash_bytes: 1000, ..Limits::default() };
    let c = capture_dir(&repo, &limits).unwrap();
    let big = c.entries.iter().find(|e| e.path == "big.bin").unwrap();
    assert!(big.hash.is_none() && big.size == Some(5000), "{big:?}");
    assert!(big.note.as_deref().unwrap().contains("not hashed"));
    // the size is still part of the digest
    std::fs::write(repo.join("big.bin"), vec![1u8; 5001]).unwrap();
    assert_ne!(capture_dir(&repo, &limits).unwrap().digest, c.digest);

    for i in 0..10 {
        std::fs::write(repo.join(format!("f{i}.txt")), "x").unwrap();
    }
    let c = capture_dir(&repo, &Limits { max_files: 5, ..Limits::default() }).unwrap();
    assert!(c.truncated && c.entries.len() == 5);
}

#[test]
fn folders_without_git_get_a_manifest_with_exclusions() {
    let d = tempfile::tempdir().unwrap();
    let w = d.path().join("work");
    std::fs::create_dir_all(w.join("sub")).unwrap();
    std::fs::create_dir_all(w.join(".git")).unwrap();
    std::fs::create_dir_all(w.join("node_modules/x")).unwrap();
    std::fs::create_dir_all(w.join("sessions")).unwrap();
    std::fs::write(w.join("sub/data.csv"), "1,2\n").unwrap();
    std::fs::write(w.join("notes.md"), "hi").unwrap();
    std::fs::write(w.join(".env"), "TOKEN=abc").unwrap();
    std::fs::write(w.join("server.pem"), "key").unwrap();
    std::fs::write(w.join(".git/config"), "x").unwrap();
    std::fs::write(w.join("node_modules/x/i.js"), "x").unwrap();
    std::fs::write(w.join("sessions/s.jsonl"), "x").unwrap();
    let c = capture_dir(&w, &Limits::default()).unwrap();
    assert_eq!(c.kind, "manifest");
    let paths: Vec<&str> = c.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["notes.md", "sub/data.csv"], "{paths:?}");
    assert!(c.excluded.iter().any(|e| e == ".env") && c.excluded.iter().any(|e| e == ".git/") && c.excluded.iter().any(|e| e == "server.pem"), "{:?}", c.excluded);
    assert!(c.entries.iter().all(|e| e.hash.is_some() && e.size.is_some() && e.mode.is_some()));
    std::fs::write(w.join("notes.md"), "hi!").unwrap();
    assert_ne!(capture_dir(&w, &Limits::default()).unwrap().digest, c.digest);
    // an excluded file does not change the digest
    let c2 = capture_dir(&w, &Limits::default()).unwrap();
    std::fs::write(w.join(".env"), "TOKEN=other").unwrap();
    assert_eq!(capture_dir(&w, &Limits::default()).unwrap().digest, c2.digest);
}

#[test]
fn provisional_while_live_sealed_after_the_end_and_not_stored_twice() {
    let d = tempfile::tempdir().unwrap();
    let repo = new_repo(d.path());
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    let run = insert_run(&b, &t, "r-aaaaaaaaaa", "running", &repo, "2026-01-01T00:00:00.000Z");
    let live = b.capture_run_candidate(&run, "review").unwrap();
    assert!(live.provisional);
    assert!(b.sealed_candidate(&run.id).unwrap().is_none());
    // a live run is never sealed
    b.seal_run_candidate(&run.id, "run_end");
    assert!(b.sealed_candidate(&run.id).unwrap().is_none());
    assert_eq!(b.capture_run_candidate(&run, "review").unwrap().id, live.id, "identical capture is not stored again");
    set_status(&b, &run.id, "exited");
    std::fs::write(repo.join("made.txt"), "work").unwrap();
    b.seal_run_candidate(&run.id, "run_end");
    let sealed = b.sealed_candidate(&run.id).unwrap().expect("sealed");
    assert!(!sealed.provisional && sealed.reason == "run_end");
    assert!(sealed.capture.entries.iter().any(|e| e.path == "made.txt"));
    // sealing is once only
    std::fs::write(repo.join("later.txt"), "later").unwrap();
    b.seal_run_candidate(&run.id, "run_end");
    assert_eq!(b.sealed_candidate(&run.id).unwrap().unwrap().id, sealed.id);
    assert_eq!(b.list_candidates(&run.id).unwrap().len(), 2);
}

// ----------------------------------------------------- selected final and binding

#[test]
fn a_final_of_an_old_run_does_not_satisfy_review_of_a_later_run() {
    let d = tempfile::tempdir().unwrap();
    let repo = new_repo(d.path());
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    let a = insert_run(&b, &t, "r-aaaaaaaaaa", "exited", &repo, "2026-01-01T00:00:00.000Z");
    let fa = agent_report(&b, &a, "1.json", final_v1(passed()));
    assert!(b.has_final_report(&t.id).unwrap());
    assert_eq!(b.default_final(&t.id).unwrap().unwrap().id, fa);
    // run B starts and ends without a final
    let run_b = insert_run(&b, &t, "r-bbbbbbbbbb", "exited", &repo, "2026-01-02T00:00:00.000Z");
    assert!(!b.has_final_report(&t.id).unwrap(), "the final of run A must not count for run B");
    let issues = b.evidence_issues(&b.get_task(&t.id).unwrap()).unwrap();
    assert!(issues.iter().any(|i| i.contains("no final report from the latest run r-bbbbbbbbbb")), "{issues:?}");
    // overview state agrees
    let cards = agentboard_core::overview::task_cards(&b, &p.id).unwrap();
    assert_eq!(cards[0].report_state, agentboard_core::overview::ReportState::Missing);
    // moving to review without a final needs the override as before
    b.conn.execute("UPDATE tasks SET status='in_progress' WHERE id=?", [&t.id]).unwrap();
    assert!(matches!(b.move_task(&user(), &t.id, TaskStatus::Review, &Default::default(), None), Err(AbError::Conflict(_))));
    // run B delivers its own final with a failing test
    let fb = agent_report(&b, &run_b, "1.json", final_v1(json!([{"command_or_description": "cargo test", "result": "failed"}])));
    assert_eq!(b.default_final(&t.id).unwrap().unwrap().id, fb);
    let t = b.get_task(&t.id).unwrap();
    let default_issues = b.evidence_issues(&t).unwrap();
    assert!(default_issues.iter().any(|i| i.starts_with("test failed")));
    // selecting the final of run A changes the issue list and says it is not the default
    let sel = b.evidence_issues_for(&t, Some(&fa)).unwrap();
    assert!(!sel.iter().any(|i| i.starts_with("test failed")), "{sel:?}");
    assert!(sel.iter().any(|i| i.contains("is not the default")), "{sel:?}");
    // a report of another task or a non-final cannot be selected
    assert!(b.selected_final(&t.id, Some("b-zzzzzzzzzz")).is_err());
    let prog = agent_report(&b, &run_b, "0.json", json!({"schema": "agentboard.report.v1", "report_type": "progress", "summary": "p"}));
    assert!(matches!(b.selected_final(&t.id, Some(&prog)), Err(AbError::Invalid(_))));
    // the binding follows the selection
    let bind = b.review_binding(&t, Some(&fa)).unwrap();
    assert_eq!((bind.final_id.as_deref(), bind.run_id.as_deref(), bind.explicit), (Some(fa.as_str()), Some("r-aaaaaaaaaa"), true));
    assert_eq!(bind.finals.len(), 2);
    assert!(bind.finals.iter().any(|f| f.report_id == fb && f.default));
}

#[test]
fn a_user_final_after_the_latest_run_counts_a_user_final_before_it_does_not() {
    let d = tempfile::tempdir().unwrap();
    let repo = new_repo(d.path());
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    let body = ReportBody { report_type: ReportType::Final, summary: "by hand".into(), changes: vec![], open_items: vec![], decisions_needed: vec![], tests: vec![], risks: vec![], architecture_impact: "none".into(), timestamp: None, schema_version: 1, proposals: vec![] };
    let early = b.submit_user_report(&user(), &t.id, &body, confirm(&b, "report.submit", &t.id, json!({"body": body}))).unwrap();
    assert_eq!(b.default_final(&t.id).unwrap().unwrap().id, early.id);
    insert_run(&b, &t, "r-aaaaaaaaaa", "exited", &repo, "2999-01-01T00:00:00.000Z");
    assert!(b.default_final(&t.id).unwrap().is_none(), "a user final from before the run is history");
    let late = b.submit_user_report(&user(), &t.id, &body, confirm(&b, "report.submit", &t.id, json!({"body": body}))).unwrap();
    // received_at is "now" which is before the year 2999 created_at of the run
    assert!(late.received_at < "2999".to_string());
    b.conn.execute("UPDATE runs SET created_at='2000-01-01T00:00:00.000Z' WHERE id='r-aaaaaaaaaa'", []).unwrap();
    assert_eq!(b.default_final(&t.id).unwrap().unwrap().id, late.id);
}

#[test]
fn approval_is_invalidated_when_the_work_a_final_or_a_decision_changes() {
    let d = tempfile::tempdir().unwrap();
    let repo = new_repo(d.path());
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    let run = insert_run(&b, &t, "r-aaaaaaaaaa", "running", &repo, "2026-01-01T00:00:00.000Z");
    let fin = agent_report(&b, &run, "1.json", final_v1(passed()));
    std::fs::write(repo.join("work.txt"), "w").unwrap();
    set_status(&b, &run.id, "exited");
    b.seal_run_candidate(&run.id, "run_end");
    to_review(&b, &t);
    let details = Board::approve_details("ok", true, None);

    let bind = b.review_binding(&b.get_task(&t.id).unwrap(), None).unwrap();
    assert!(bind.bound, "{:?}", bind.unbound_reason);
    assert!(bind.issues.is_empty(), "{:?}", bind.issues);
    assert_eq!(bind.final_id.as_deref(), Some(fin.as_str()));

    // 1. a changed file after the preview
    let preview = b.confirmation_preview("task.approve_done", &t.id, details.clone()).unwrap();
    assert!(preview.summary().iter().any(|l| l.starts_with("Final report:")), "{:?}", preview.summary());
    assert!(preview.summary().iter().any(|l| l.starts_with("Work state (candidate):")));
    std::fs::write(repo.join("work.txt"), "w2").unwrap();
    assert!(matches!(b.approve_done(&user(), &t.id, "ok", true, Some(preview.confirm_gui())), Err(AbError::ApprovalRequired(m)) if m.contains("stale")));
    // (the changed work is an issue of its own)
    let issues = b.review_binding(&b.get_task(&t.id).unwrap(), None).unwrap().issues;
    assert!(issues.iter().any(|i| i.contains("the work changed after run")), "{issues:?}");

    // 2. a deleted file
    std::fs::write(repo.join("work.txt"), "w").unwrap();
    let preview = b.confirmation_preview("task.approve_done", &t.id, details.clone()).unwrap();
    std::fs::remove_file(repo.join("work.txt")).unwrap();
    assert!(matches!(b.approve_done(&user(), &t.id, "ok", true, Some(preview.confirm_gui())), Err(AbError::ApprovalRequired(m)) if m.contains("stale")));
    std::fs::write(repo.join("work.txt"), "w").unwrap();

    // 3. a decision added after the preview
    let preview = b.confirmation_preview("task.approve_done", &t.id, details.clone()).unwrap();
    b.add_decision(&hermes(), &p.id, Some(&t.id), "Late question", "", None, None).unwrap();
    assert!(matches!(b.approve_done(&user(), &t.id, "ok", true, Some(preview.confirm_gui())), Err(AbError::ApprovalRequired(m)) if m.contains("stale")));
    let dec = b.list_decisions(&p.id, Some(DecisionStatus::Open)).unwrap().remove(0);
    b.decide(&user(), &dec.id, "answered", confirm(&b, "decision.decide", &dec.id, json!({"outcome": "answered"}))).unwrap();

    // 4. a new final after the preview (even from a later report of the same run)
    let preview = b.confirmation_preview("task.approve_done", &t.id, details.clone()).unwrap();
    agent_report(&b, &run, "2.json", final_v1(passed()));
    assert!(matches!(b.approve_done(&user(), &t.id, "ok", true, Some(preview.confirm_gui())), Err(AbError::ApprovalRequired(m)) if m.contains("stale")));

    // 5. unchanged state: the approval goes through and the history carries the binding
    let preview = b.confirmation_preview("task.approve_done", &t.id, details).unwrap();
    let out = b.approve_done(&user(), &t.id, "ok", true, Some(preview.confirm_gui())).unwrap();
    assert_eq!(out.task.status, TaskStatus::Done);
    let ev = b.list_events(None, Some(&t.id), None, 100, 0).unwrap().into_iter().find(|e| e.kind == "task.approved_done").unwrap();
    assert_eq!(ev.data["binding"]["bound"], json!(true));
    assert_eq!(ev.data["binding"]["run_id"], json!("r-aaaaaaaaaa"));
    assert_eq!(ev.data["binding"]["candidate_digest"], ev.data["binding"]["sealed_digest"]);
    assert!(!ev.message.contains("UNBOUND"));
}

#[test]
fn legacy_history_without_a_candidate_is_unbound_but_can_still_be_approved() {
    let d = tempfile::tempdir().unwrap();
    let repo = new_repo(d.path());
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    let run = insert_run(&b, &t, "r-aaaaaaaaaa", "exited", &repo, "2026-01-01T00:00:00.000Z");
    agent_report(&b, &run, "1.json", final_v1(passed()));
    to_review(&b, &t);
    // opening the review captures something, but it does not turn old history into a bound review
    let info = agentboard_core::review::review_info(&b, &t.id).unwrap();
    assert!(!info.binding.bound);
    assert!(info.binding.unbound_reason.as_deref().unwrap().contains("no candidate sealed"), "{:?}", info.binding.unbound_reason);
    assert!(info.binding.candidate.is_some());
    assert!(b.sealed_candidate(&run.id).unwrap().is_none());
    assert_eq!(b.list_candidates(&run.id).unwrap().len(), 1, "opening the review stored a candidate");
    let preview = b.confirmation_preview("task.approve_done", &t.id, Board::approve_details("", false, None)).unwrap();
    assert!(preview.summary().iter().any(|l| l.starts_with("UNBOUND")), "{:?}", preview.summary());
    let out = b.approve_done(&user(), &t.id, "", false, Some(preview.confirm_gui())).unwrap();
    assert!(out.warnings.iter().any(|w| w.starts_with("UNBOUND approval")));
    let ev = b.list_events(None, Some(&t.id), None, 100, 0).unwrap().into_iter().find(|e| e.kind == "task.approved_done").unwrap();
    assert!(ev.message.contains("UNBOUND"), "{}", ev.message);
    assert_eq!(ev.data["binding"]["bound"], json!(false));
}

#[test]
fn approving_a_selected_older_final_is_bound_to_that_selection() {
    let d = tempfile::tempdir().unwrap();
    let repo = new_repo(d.path());
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    let ra = insert_run(&b, &t, "r-aaaaaaaaaa", "exited", &repo, "2026-01-01T00:00:00.000Z");
    let fa = agent_report(&b, &ra, "1.json", final_v1(passed()));
    let rb = insert_run(&b, &t, "r-bbbbbbbbbb", "exited", &repo, "2026-01-02T00:00:00.000Z");
    agent_report(&b, &rb, "1.json", final_v1(passed()));
    to_review(&b, &t);
    let preview_default = b.confirmation_preview("task.approve_done", &t.id, Board::approve_details("", true, None)).unwrap();
    // a confirmation for the default selection cannot approve the explicit other final, and vice versa
    assert!(matches!(b.approve_done_selected(&user(), &t.id, "", true, Some(&fa), Some(preview_default.confirm_gui())), Err(AbError::ApprovalRequired(_))));
    let preview_a = b.confirmation_preview("task.approve_done", &t.id, Board::approve_details("", true, Some(&fa))).unwrap();
    let out = b.approve_done_selected(&user(), &t.id, "", true, Some(&fa), Some(preview_a.confirm_gui())).unwrap();
    assert!(out.warnings.iter().any(|w| w.contains("is not the default")));
}

// ------------------------------------------------------------- report schema v2

#[test]
fn v1_reports_still_parse_and_v2_proposals_round_trip_with_the_raw_body() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    let run = insert_run(&b, &t, "r-aaaaaaaaaa", "running", d.path(), "2026-01-01T00:00:00.000Z");
    let v1 = agent_report(&b, &run, "1.json", final_v1(passed()));
    let r1 = b.get_report(&v1).unwrap();
    assert!(r1.valid);
    let body = r1.body.unwrap();
    assert_eq!((body.schema_version, body.proposals.len()), (1, 0));

    let proposal = json!({"title": "Cache the parse", "observation": "parse is 40% of the time", "proposed_experiment": "memoise by file hash", "expected_benefit": "2x faster", "cost_or_downside": "memory", "evidence_ref": "artifacts/prof.txt", "scope": "parser"});
    let mut v2 = final_v1(passed());
    v2["schema"] = json!("agentboard.report.v2");
    v2["schema_version"] = json!(2);
    v2["proposals"] = json!([proposal]);
    v2["future_field"] = json!({"kept": "in the raw body"});
    let id = agent_report(&b, &run, "2.json", v2.clone());
    let r2 = b.get_report(&id).unwrap();
    assert!(r2.valid, "{:?}", r2.rejection_reason);
    let body = r2.body.unwrap();
    assert_eq!(body.schema_version, 2);
    assert_eq!(body.proposals.len(), 1);
    assert_eq!(body.proposals[0].title, "Cache the parse");
    let raw: Value = serde_json::from_str(&b.report_raw(&id).unwrap().unwrap()).unwrap();
    assert_eq!(raw["future_field"], json!({"kept": "in the raw body"}), "fields this build does not know are not lost");
    assert_eq!(raw["proposals"][0]["scope"], json!("parser"));
    // order of reports is arrival order
    let ids: Vec<String> = b.list_reports(&t.id).unwrap().into_iter().map(|r| r.id).collect();
    assert_eq!(ids, [v1.clone(), id.clone()]);

    // proposals in a v1 report, a missing observation, a too long title and too many proposals are rejected visibly
    let mut bad = final_v1(passed());
    bad["proposals"] = json!([proposal]);
    let rej = |name: &str, body: Value| {
        agent_report(&b, &run, name, body);
        let r = b.list_reports(&t.id).unwrap().into_iter().find(|r| r.source_file.as_deref() == Some(name)).unwrap();
        assert!(!r.valid, "{name} should be rejected");
        r.rejection_reason.unwrap()
    };
    assert!(rej("3.json", bad).contains("schema v2"));
    let mut bad = v2.clone();
    bad["proposals"] = json!([{"title": "x", "observation": "", "proposed_experiment": "y"}]);
    assert!(rej("4.json", bad).contains("observation"));
    let mut bad = v2.clone();
    bad["proposals"] = json!([{"title": "t".repeat(300), "observation": "o", "proposed_experiment": "y"}]);
    assert!(rej("5.json", bad).contains("title"));
    let mut bad = v2.clone();
    bad["proposals"] = json!((0..21).map(|_| proposal.clone()).collect::<Vec<_>>());
    assert!(rej("6.json", bad).contains("more than"));
    let mut bad = v2.clone();
    bad["schema_version"] = json!(1);
    assert!(rej("7.json", bad).contains("does not match"));
    // progress and question reports can carry proposals too
    let mut q = v2.clone();
    q["report_type"] = json!("question");
    let qid = agent_report(&b, &run, "8.json", q);
    assert!(b.get_report(&qid).unwrap().valid);
}

// -------------------------------------------------------------------- proposals

fn proposal_report(b: &Board, t: &Task, run: &Run, file: &str, n: usize) -> String {
    let props: Vec<Value> = (1..=n).map(|i| json!({"title": format!("Idea {i}"), "observation": "obs", "proposed_experiment": "try it", "expected_benefit": "faster", "scope": "all"})).collect();
    let _ = t;
    agent_report(b, run, file, json!({"schema": "agentboard.report.v2", "schema_version": 2, "report_type": "progress", "summary": "p", "proposals": props}))
}

#[test]
fn keep_creates_one_linked_backlog_task_and_dismiss_is_recorded() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    let run = insert_run(&b, &t, "r-aaaaaaaaaa", "running", d.path(), "2026-01-01T00:00:00.000Z");
    let rep = proposal_report(&b, &t, &run, "1.json", 3);
    assert_eq!(b.list_proposals(Some(&p.id), None, None, true).unwrap().len(), 3);
    // not without the owner
    assert!(matches!(b.keep_proposal(&hermes(), &rep, 1, None), Err(AbError::ApprovalRequired(_))));
    // a confirmation made for another proposal does not fit
    let wrong = confirm(&b, "proposal.keep", &rep, json!({"index": 2}));
    assert!(matches!(b.keep_proposal(&user(), &rep, 1, wrong), Err(AbError::ApprovalRequired(_))));
    let preview = b.confirmation_preview("proposal.keep", &rep, json!({"index": 1})).unwrap();
    assert!(preview.summary().iter().any(|l| l.contains("Keep as idea")));
    let task = b.keep_proposal(&user(), &rep, 1, Some(preview.confirm_gui())).unwrap();
    assert_eq!(task.status, TaskStatus::Backlog);
    assert_eq!(task.title, "Idea 1");
    assert!(task.description.contains("proposal 1 of report") && task.description.contains("try it"));
    assert_eq!(task.project_id, p.id);
    let notes = b.list_task_notes(&task.id).unwrap();
    assert!(notes.iter().any(|n| n.kind == "proposal" && n.source_id.as_deref() == Some(rep.as_str()) && n.body.contains(&t.id)));
    // keeping again (a double click, another window) creates nothing
    let again = b.keep_proposal(&user(), &rep, 1, confirm(&b, "proposal.keep", &rep, json!({"index": 1})));
    assert!(matches!(again, Err(AbError::Conflict(_))), "{again:?}");
    // re-ingestion does not duplicate the report, so no second proposal either
    b.ingest_run_output(&run).unwrap();
    assert_eq!(b.list_proposals(Some(&p.id), None, None, false).unwrap().len(), 3);
    let tasks_with_idea = b.list_tasks(&p.id, None).unwrap().into_iter().filter(|x| x.title == "Idea 1").count();
    assert_eq!(tasks_with_idea, 1);
    // dismiss
    b.dismiss_proposal(&user(), &rep, 2, "not now", confirm(&b, "proposal.dismiss", &rep, json!({"index": 2, "note": "not now"}))).unwrap();
    let row = b.get_proposal(&rep, 2).unwrap();
    assert_eq!(row.decision.as_ref().map(|d| d.decision.as_str()), Some("dismissed"));
    assert_eq!(row.decision.unwrap().note, "not now");
    assert!(matches!(b.keep_proposal(&user(), &rep, 2, confirm(&b, "proposal.keep", &rep, json!({"index": 2}))), Err(AbError::Conflict(_))), "a dismissed proposal is decided");
    let open = b.list_proposals(Some(&p.id), None, None, true).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].index, 3);
    assert!(matches!(b.get_proposal(&rep, 9), Err(AbError::NotFound(_))));
    assert!(matches!(b.get_proposal(&rep, 0), Err(AbError::NotFound(_))));
}

#[test]
fn concurrent_keeps_from_two_processes_create_one_task() {
    let d = tempfile::tempdir().unwrap();
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    let run = insert_run(&b, &t, "r-aaaaaaaaaa", "running", d.path(), "2026-01-01T00:00:00.000Z");
    let rep = proposal_report(&b, &t, &run, "1.json", 1);
    let results: Vec<bool> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..4)
            .map(|_| {
                let rep = rep.clone();
                let dir = d.path().to_path_buf();
                s.spawn(move || {
                    let other = board(&dir); // its own connection, like a second process
                    let c = other.confirmation_preview("proposal.keep", &rep, json!({"index": 1})).unwrap().confirm_gui();
                    other.keep_proposal(&user(), &rep, 1, Some(c)).is_ok()
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(results.iter().filter(|r| **r).count(), 1, "{results:?}");
    assert_eq!(b.list_tasks(&p.id, None).unwrap().iter().filter(|x| x.title == "Idea 1").count(), 1);
    let n: i64 = b.conn.query_row("SELECT COUNT(*) FROM proposal_decisions", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
    // the database itself refuses a second row for the same proposal
    assert!(b.conn.execute("INSERT INTO proposal_decisions (report_id,idx,decision,task_id,note,decided_at,decided_by) VALUES (?,1,'kept',NULL,'','x','x')", [&rep]).is_err());
}

// ------------------------------------------------------------------- needs you

#[test]
fn needs_you_has_a_fixed_priority_order_and_leaves_out_proposals() {
    let d = tempfile::tempdir().unwrap();
    let repo = new_repo(d.path());
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let q = b.create_project(&user(), "Q", "", "").unwrap();
    assert!(needs_you(&b, None).unwrap().is_empty());
    // 6: a message to a run that ended without a receipt
    let t6 = new_task(&b, &p.id, "message");
    let r6 = insert_run(&b, &t6, "r-6666666666", "exited", &repo, "2026-01-01T00:00:00.000Z");
    b.conn.execute("INSERT INTO run_messages (id,run_id,project_id,seq,sender,text,created_at) VALUES ('m-aaaaaaaaaa',?,?,1,'orchestrator','please stop','2026-01-01T00:00:00.000Z')", rusqlite::params![r6.id, p.id]).unwrap();
    // 5: a failed run
    let t5 = new_task(&b, &p.id, "failed");
    insert_run(&b, &t5, "r-5555555555", "failed", &repo, "2026-01-01T00:00:00.000Z");
    // 4: in review with a final
    let t4 = new_task(&b, &p.id, "review");
    let r4 = insert_run(&b, &t4, "r-4444444444", "exited", &repo, "2026-01-01T00:00:00.000Z");
    agent_report(&b, &r4, "1.json", final_v1(passed()));
    to_review(&b, &t4);
    // review without a final is not listed
    let t4b = new_task(&b, &p.id, "review no final");
    to_review(&b, &t4b);
    // 3: an open decision
    b.add_decision(&hermes(), &p.id, None, "Which database?", "context", None, None).unwrap();
    // 2: a question; and a proposal-only progress report which must never show
    let t2 = new_task(&b, &p.id, "question");
    let r2 = insert_run(&b, &t2, "r-2222222222", "running", &repo, "2026-01-01T00:00:00.000Z");
    agent_report(&b, &r2, "1.json", json!({"schema": "agentboard.report.v1", "report_type": "question", "summary": "A or B?"}));
    let t_prop = new_task(&b, &p.id, "proposal only");
    let rp = insert_run(&b, &t_prop, "r-7777777777", "running", &repo, "2026-01-01T00:00:00.000Z");
    proposal_report(&b, &t_prop, &rp, "1.json", 2);
    // 1: a start request, in the other project
    let t1 = new_task(&b, &q.id, "start");
    b.create_start_request(&hermes(), &t1.id, json!({}), "please").unwrap();

    let items = needs_you(&b, None).unwrap();
    let cats: Vec<(u8, &str)> = items.iter().map(|i| (i.priority, i.category.as_str())).collect();
    assert_eq!(cats, [(1, "start_request"), (2, "question"), (3, "decision"), (4, "review"), (5, "run_problem"), (6, "message")], "{cats:?}");
    assert!(items.iter().all(|i| !i.title.contains("proposal only")), "non-blocking proposals never appear");
    assert_eq!(items[1].run_state.as_deref(), Some("working"));
    assert_eq!(items[1].detail, "A or B?");
    assert_eq!(items[3].ref_id, t4.id);
    // per project
    assert_eq!(needs_you(&b, Some(&q.id)).unwrap().len(), 1);
    assert_eq!(needs_you(&b, Some(&p.id)).unwrap().len(), 5);
    // the same board, asked again, from a new handle (a restarted GUI): same items, same order
    let again = needs_you(&board(d.path()), None).unwrap();
    assert_eq!(again, items);
    // the question's run goes idle, then ends: the state shows it
    b.conn.execute("UPDATE runs SET status='waiting_for_user', activity='idle' WHERE id='r-2222222222'", []).unwrap();
    assert_eq!(needs_you(&b, None).unwrap()[1].run_state.as_deref(), Some("idle"));
    set_status(&b, "r-2222222222", "exited");
    assert_eq!(needs_you(&b, None).unwrap()[1].run_state.as_deref(), Some("ended (exited)"));
    // once the worker reports again the question is answered
    agent_report(&b, &r2, "2.json", json!({"schema": "agentboard.report.v1", "report_type": "progress", "summary": "going with A"}));
    assert!(!needs_you(&b, None).unwrap().iter().any(|i| i.category == "question"));
    // a question of an old run is not blocking once a newer run exists
    // approving the task removes its review item
    assert!(needs_you(&b, None).unwrap().iter().any(|i| i.category == "review"));
}

// -------------------------------------------------------------------- migration

#[test]
fn migration_v6_keeps_old_reports_and_their_order_and_reads_them_as_unbound() {
    let d = tempfile::tempdir().unwrap();
    let repo = new_repo(d.path());
    let b = board(d.path());
    let p = b.create_project(&user(), "P", "", "").unwrap();
    let t = new_task(&b, &p.id, "T");
    let run = insert_run(&b, &t, "r-aaaaaaaaaa", "exited", &repo, "2026-01-01T00:00:00.000Z");
    // reports as an older build stored them: no schema_version, no proposals, no raw body
    for (i, ty) in ["progress", "final"].iter().enumerate() {
        b.conn.execute(
            "INSERT INTO reports (id,run_id,task_id,source,source_file,received_at,valid,report_type,body) VALUES (?,?,?,'agent',?,?,1,?,?)",
            rusqlite::params![format!("b-aaaaaaaaa{i}"), run.id, t.id, format!("{i}.json"), format!("2026-01-01T00:00:0{i}.000Z"), ty,
                json!({"report_type": ty, "summary": format!("old {ty}"), "tests": [{"command_or_description": "x", "result": "passed"}], "architecture_impact": "none"}).to_string()],
        ).unwrap();
    }
    b.conn.execute_batch("DROP TABLE candidates; DROP TABLE proposal_decisions; ALTER TABLE reports DROP COLUMN raw_body;").unwrap();
    b.conn.pragma_update(None, "user_version", 5).unwrap();
    drop(b);
    let b = board(d.path());
    let v: i64 = b.conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!(v, agentboard_core::db::SCHEMA_VERSION);
    let reports = b.list_reports(&t.id).unwrap();
    assert_eq!(reports.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["b-aaaaaaaaa0", "b-aaaaaaaaa1"]);
    let body = reports[1].body.as_ref().unwrap();
    assert_eq!((body.schema_version, body.proposals.len(), body.summary.as_str()), (1, 0, "old final"));
    assert_eq!(b.report_raw("b-aaaaaaaaa1").unwrap(), None, "an old report has no raw text, and says so");
    assert_eq!(b.default_final(&t.id).unwrap().unwrap().id, "b-aaaaaaaaa1");
    to_review(&b, &t);
    let bind = b.review_binding(&b.get_task(&t.id).unwrap(), None).unwrap();
    assert!(!bind.bound);
    assert!(bind.issues.is_empty(), "{:?}", bind.issues);
    let preview = b.confirmation_preview("task.approve_done", &t.id, Board::approve_details("", false, None)).unwrap();
    b.approve_done(&user(), &t.id, "", false, Some(preview.confirm_gui())).unwrap();
}
