//! "Resume" with the REAL omp (scripted by its mock provider, no model call, fake login, no network): omp
//! really continues the old session of an ended run in the same workspace, nothing is sent when it opens,
//! the resumed session's model request holds the earlier conversation, and `agentboard_report` works for the
//! new run.

mod common;

use agentboard_core::cage::CagePlan;
use agentboard_core::model::RunStatus;
use common::real::*;
use serde_json::Value;

fn script() -> String {
    scripted_provider(
        r#"log({ n: ctx.messages.length, earlier_prompt: all.includes("Carry on."), earlier_answer: all.includes("first answer"),
            new_prompt: all.includes("what did we decide"), resumed_note: JSON.stringify(ctx.systemPrompt ?? "").includes("RESUMED run"),
            brief: JSON.stringify(ctx.systemPrompt ?? "").includes("AgentBoard task brief"), step });
      if (lastText.includes("REPORT NOW") && step < 1) return { content: [{ type: "toolCall", name: "agentboard_report", arguments: { i: "reporting", report_type: "progress", summary: "report from the resumed session" } }] };
      if (lastText.includes("Carry on")) return { content: ["first answer"] };
      return { content: ["answer after the resume"] };"#,
    )
}

#[test]
fn a_resumed_real_omp_session_holds_the_old_conversation_waits_for_the_owner_and_reports_to_the_task() {
    let Some(bin) = real_omp() else {
        eprintln!("SKIPPED: omp is not installed");
        return;
    };
    // autostart is ON: a resumed run must not send the start message anyway
    let s = scratch_autostart("resumereal", &bin, true);
    let (b, a, events, kill_turn, socket) = start_scripted_worker(&s, &script());
    type_until_turn(&socket, &events, "Carry on.");
    assert!(wait_until(30, || session_text(&s.run_dir(&a).join("sessions")).contains("first answer")), "the answer never reached the session log");
    // the owner quits omp: the window goes away, the run has ended
    let _ = std::process::Command::new("tmux").args(["-L", &socket, "kill-session", "-t", "turn"]).output();
    drop(kill_turn);
    std::thread::sleep(std::time::Duration::from_secs(1));
    b.conn.execute("UPDATE runs SET status='exited', ended_at='2026-01-01T01:00:00.000Z' WHERE id=?", [&a]).unwrap();
    let a_session = session_text(&s.run_dir(&a).join("sessions"));

    // production "Resume": the real omp starts in a new cage, on the old worktree/folder, and settles at its prompt
    let o = s.detached(&["--json", "--actor", "user", "run", "resume", &a, "--no-terminal"]);
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let r = s.runs().into_iter().find(|r| r["id"] != a.as_str()).expect("a new run");
    let n = r["id"].as_str().unwrap().to_owned();
    assert_eq!(r["resumed_from"], a.as_str());
    let n_dir = s.run_dir(&n);
    assert!(wait_until(150, || count(&events_of(&n_dir), "session_start") >= 1), "the real omp never reported a session start: {}", s.run_status(&n));
    let ev = events_of(&n_dir);
    assert!(ev.contains("\"report_tool\":true"), "the worker extension is loaded in the resumed run: {ev}");
    std::thread::sleep(std::time::Duration::from_secs(6));
    assert_eq!(count(&events_of(&n_dir), "agent_start"), 0, "nothing is sent and nothing starts by itself: {}", events_of(&n_dir));
    assert!(wait_until(10, || s.json(&["run", "status", &n])["run"]["activity"] == "idle"), "{}", s.json(&["run", "status", &n]));
    assert_eq!(session_text(&s.run_dir(&a).join("sessions")), a_session, "the old run's session log is untouched");
    assert!(session_text(&n_dir.join("sessions")).contains("first answer"), "the new run holds a copy of the old conversation");
    let st = s.json(&["run", "status", &n]);
    assert!(st["resume"]["state"] == "disabled", "a live run is not resumable: {st}");
    // the owner closes this window: the idle run ends (no model was ever called)
    assert!(s.detached(&["--json", "--actor", "user", "run", "stop", &n]).status.success());
    assert!(s.wait_status(&n, &["exited", "interrupted", "failed"], 30));

    // the same cage and command line with the scripted provider: the model request of the resumed session
    let n_row = b.get_run(&n).unwrap();
    let plan: CagePlan = serde_json::from_value(n_row.permissions.clone()).unwrap();
    let (mut argv, _) = b.agent_command(&n_row, &plan).unwrap();
    argv.drain(..6); // the login launcher
    assert!(argv.iter().any(|x| x == "--continue") && !argv.iter().any(|x| x.starts_with("Start working")), "{argv:?}");
    b.conn.execute("UPDATE runs SET status='running' WHERE id=?", [&n]).unwrap();
    let socket2 = format!("{}-turn", s.socket);
    let _kill = Kill(socket2.clone());
    let n_events = n_dir.join("output/events.jsonl");
    let before = count(&events_of(&n_dir), "session_start");
    launch_scripted(&s, &b, &n, &script(), &socket2, argv);
    assert!(wait_until(150, || count(&events_of(&n_dir), "session_start") > before), "the scripted resumed omp did not start");
    type_until_turn(&socket2, &n_events, "what did we decide");
    let probe = n_dir.join("artifacts/probe.jsonl");
    assert!(wait_until(30, || std::fs::read_to_string(&probe).map(|t| !t.is_empty()).unwrap_or(false)), "the scripted model was never asked");
    let first: Value = serde_json::from_str(std::fs::read_to_string(&probe).unwrap().lines().next().unwrap()).unwrap();
    assert_eq!((first["earlier_prompt"] == true, first["earlier_answer"] == true, first["new_prompt"] == true), (true, true, true), "the request holds the old conversation and the new question: {first}");
    assert_eq!((first["resumed_note"] == true, first["brief"] == true), (true, true), "the system prompt carries the task brief and the resumed note: {first}");
    // the report tool works in the resumed session and the report lands on the task as the new run's
    type_until_turn(&socket2, &n_events, "REPORT NOW");
    assert!(wait_until(30, || { b.ingest_run_output(&b.get_run(&n).unwrap()).unwrap(); b.list_reports_for_run(&n).unwrap().len() == 1 }), "{}", events_of(&n_dir));
    let rep = &b.list_reports_for_run(&n).unwrap()[0];
    assert!(rep.valid && rep.task_id == n_row.task_id && rep.run_id.as_deref() == Some(n.as_str()), "{rep:?}");
    assert!(b.list_reports_for_run(&a).unwrap().is_empty());
    assert_eq!(b.get_run(&a).unwrap().status, RunStatus::Exited, "the old run keeps its state");
}
