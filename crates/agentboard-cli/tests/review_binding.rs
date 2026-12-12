//! CLI of step 4: Needs you, proposals (keep/dismiss need the human on the terminal), review bound to a
//! selected final. Stand-ins only: runs are rows written through the library, the "human" is a PTY.

mod common;
use common::{pty_command, Scratch};
use serde_json::{json, Value};

struct Fx {
    s: Scratch,
    project: String,
    task: String,
    run: String,
    proposal_report: String,
    final_report: String,
}

fn fixture(tag: &str) -> Fx {
    let s = Scratch::new(tag, "[cage]\nrequired = false\n");
    let project = s.create(&["project", "create", "p"])["id"].as_str().unwrap().to_owned();
    let task = s.create(&["task", "create", &project, "t", "--description", "d", "--acceptance", "a", "--ready"])["id"].as_str().unwrap().to_owned();
    let b = s.board();
    let run = "r-aaaaaaaaaa";
    let work = s.path().join("work");
    b.conn.execute(&format!("INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at) VALUES ('{run}','{task}','{project}','exited',1,'ab-x','{}','test','2026-01-01T00:00:00.000Z')", work.display()), []).unwrap();
    std::fs::write(work.join("result.txt"), "42").unwrap();
    let out = b.run_out_dir(run).join("reports");
    std::fs::create_dir_all(&out).unwrap();
    let base = json!({"schema": "agentboard.report.v2", "schema_version": 2, "run_id": run, "task_id": task, "summary": "s", "architecture_impact": "none"});
    let mut prog = base.clone();
    prog["report_type"] = json!("progress");
    prog["proposals"] = json!([{"title": "Try caching", "observation": "slow", "proposed_experiment": "cache it"}, {"title": "Try batching", "observation": "chatty", "proposed_experiment": "batch it"}]);
    std::fs::write(out.join("1.json"), prog.to_string()).unwrap();
    let mut fin = base.clone();
    fin["report_type"] = json!("final");
    fin["tests"] = json!([{"command_or_description": "check", "result": "passed", "evidence_reference": "/agentboard/artifacts/out.txt"}]);
    std::fs::write(out.join("2.json"), fin.to_string()).unwrap();
    let art = b.cfg.run_dir(run).join("artifacts");
    std::fs::create_dir_all(&art).unwrap();
    std::fs::write(art.join("out.txt"), "ok").unwrap();
    let run_row = b.get_run(run).unwrap();
    b.ingest_run_output(&run_row).unwrap();
    let reports = b.list_reports(&task).unwrap();
    let proposal_report = reports[0].id.clone();
    let final_report = reports[1].id.clone();
    b.conn.execute("UPDATE tasks SET status='review' WHERE id=?", [&task]).unwrap();
    Fx { s, project, task, run: run.into(), proposal_report, final_report }
}

#[test]
fn needs_you_is_the_same_list_as_the_library_and_survives_a_restart() {
    let f = fixture("ny");
    let v = f.s.json(&["needs-you"]);
    let items = v["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{v}");
    assert_eq!((items[0]["category"].as_str(), items[0]["priority"].as_u64()), (Some("review"), Some(4)));
    // proposals never show up
    assert!(!v.to_string().contains("Try caching"));
    // same items from the library, in the same order, with the same line
    let lib = agentboard_core::needsyou::needs_you(&f.s.board(), None).unwrap();
    assert_eq!(serde_json::to_value(&lib).unwrap(), v["items"]);
    let text = String::from_utf8(f.s.detached(&["--actor", "script", "needs-you", &f.project]).stdout).unwrap();
    assert!(text.contains(&lib[0].line()), "{text}");
    // a decision outranks the review
    f.s.create(&["decision", "add", &f.project, "Which way?"]);
    let v = f.s.json(&["needs-you", &f.project]);
    let order: Vec<&str> = v["items"].as_array().unwrap().iter().map(|i| i["category"].as_str().unwrap()).collect();
    assert_eq!(order, ["decision", "review"]);
}

#[test]
fn proposal_keep_and_dismiss_need_the_human_and_never_duplicate() {
    let f = fixture("pk");
    let list = f.s.json(&["proposal", "list", "--project", &f.project]);
    assert_eq!(list.as_array().unwrap().len(), 2);
    // a script cannot keep or dismiss
    for args in [vec!["proposal", "keep", &f.proposal_report, "1"], vec!["proposal", "dismiss", &f.proposal_report, "2"]] {
        let mut all = vec!["--json", "--actor", "user"];
        all.extend(args);
        let out = f.s.detached(&all);
        assert_eq!(out.status.code(), Some(5), "{}", String::from_utf8_lossy(&out.stderr));
    }
    assert_eq!(f.s.board().list_tasks(&f.project, None).unwrap().len(), 1);
    // the human keeps #1 on the terminal
    let args = ["--json", "--actor", "user", "proposal", "keep", &f.proposal_report, "1"];
    let (child, mut tty, prompt) = pty_command(&f.s, &args, "y");
    assert!(prompt.contains("Keep as idea") && prompt.contains("Try caching"), "{prompt}");
    Scratch::answer(&mut tty, "y");
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    // a second keep of the same proposal (another terminal, a double click) is refused
    let (child, mut tty, _) = pty_command(&f.s, &args, "y");
    Scratch::answer(&mut tty, "y");
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success());
    let tasks = f.s.board().list_tasks(&f.project, None).unwrap();
    assert_eq!(tasks.iter().filter(|t| t.title == "Try caching").count(), 1);
    // dismiss #2
    let args = ["--json", "--actor", "user", "proposal", "dismiss", &f.proposal_report, "2", "--note", "later"];
    let (child, mut tty, prompt) = pty_command(&f.s, &args, "y");
    assert!(prompt.contains("Dismiss proposal"), "{prompt}");
    Scratch::answer(&mut tty, "y");
    assert!(child.wait_with_output().unwrap().status.success());
    let all = f.s.json(&["proposal", "list", "--all", "--report", &f.proposal_report]);
    let states: Vec<Value> = all.as_array().unwrap().iter().map(|p| p["decision"]["decision"].clone()).collect();
    assert_eq!(states, [json!("kept"), json!("dismissed")]);
    assert!(f.s.json(&["proposal", "list", "--project", &f.project]).as_array().unwrap().is_empty());
}

#[test]
fn review_show_is_bound_and_approval_of_unbound_history_is_marked() {
    let f = fixture("rv");
    let v = f.s.json(&["review", "show", &f.task]);
    assert_eq!(v["binding"]["final_id"], json!(f.final_report));
    assert_eq!(v["binding"]["run_id"], json!(f.run));
    assert_eq!(v["binding"]["bound"], json!(false), "a run that ended before candidates existed is unbound");
    assert!(v["binding"]["candidate"]["entries"].to_string().contains("result.txt"));
    assert_eq!(v["tests"][0]["evidence_present"], json!(true));
    assert_eq!(v["artifacts"][0]["path"], json!("out.txt"));
    assert_eq!(v["run_reports"].as_array().unwrap().len(), 2);
    assert_eq!(v["proposals"].as_array().unwrap().len(), 2);
    let text = String::from_utf8(f.s.detached(&["--actor", "script", "review", "show", &f.task]).stdout).unwrap();
    assert!(text.contains("UNBOUND") && text.contains("selected final") && text.contains("result.txt") && text.contains("file present"), "{text}");
    // a final that is not this task's is refused
    let bad = f.s.detached(&["--json", "--actor", "script", "review", "show", &f.task, "--final", &f.proposal_report]);
    assert!(!bad.status.success());
    // approval from the terminal works for old history and says so
    let args = ["--json", "--actor", "user", "review", "approve", &f.task, "--final", &f.final_report];
    let (child, mut tty, prompt) = pty_command(&f.s, &args, &f.task);
    assert!(prompt.contains("UNBOUND") && prompt.contains(&f.final_report), "{prompt}");
    Scratch::answer(&mut tty, &f.task);
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let hist = f.s.json(&["task", "history", &f.task]);
    assert!(hist.to_string().contains("UNBOUND"));
    // the raw text of a report
    let raw = f.s.json(&["report", "show", &f.final_report, "--raw"]);
    assert!(raw["raw"].as_str().unwrap().contains("agentboard.report.v2"));
}
