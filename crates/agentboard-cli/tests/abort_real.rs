//! The real omp (scripted by its mock provider, no model call) when the owner presses Escape.
//!
//! omp fires no `session_stop` for a turn that Escape aborted, so the extension settles on omp's final
//! `agent_end` (the one without `willContinue`). The board must go working -> idle within seconds, for an
//! Escape during a tool call and during an `ask` prompt, and a following normal turn must work again.

mod common;

use common::real::*;
use serde_json::Value;
use std::path::Path;

/// Scripts: "SLOW" = three slow shell steps in one turn; "QUESTION" = an `ask` prompt to the owner;
/// anything else is answered at once.
fn script() -> String {
    scripted_provider(
        r#"log({ step, last: lastText.slice(0, 60) });
      if (lastText.includes("QUESTION")) {
        if (step < 1) return { content: [{ type: "toolCall", name: "ask", arguments: { i: "asking", questions: [{ id: "q1", question: "Which?", options: [{ label: "A" }, { label: "B" }] }] } }] };
        return { content: ["after the question"] };
      }
      if (lastText.includes("SLOW") && step < 3) return { content: [{ type: "toolCall", name: "bash", arguments: { i: "working", command: "echo step > /agentboard/artifacts/at-step; sleep 8" } }] };
      return { content: ["plain answer"] };"#,
    )
}

fn settles(events: &Path) -> Vec<Value> {
    std::fs::read_to_string(events).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).filter(|v| v["kind"] == "agent_settled").collect()
}

/// Press Escape until omp reports one more settle (the first key can be eaten by a dialog or a redraw).
fn escape_until_settled(socket: &str, events: &Path, before: usize) {
    for _ in 0..5 {
        press(socket, "Escape");
        if wait_until(4, || settles(events).len() > before) {
            return;
        }
    }
    panic!("no agent_settled after Escape: {}", std::fs::read_to_string(events).unwrap_or_default());
}

#[test]
fn escape_during_a_tool_call_and_during_a_question_settles_the_board_to_idle_and_the_next_turn_works() {
    let Some(bin) = real_omp() else {
        eprintln!("SKIPPED: omp is not installed");
        return;
    };
    let s = scratch("escreal", &bin);
    let (b, run, events, _kill, socket) = start_scripted_worker(&s, &script());
    let activity = |b: &agentboard_core::Board| {
        b.ingest_run_output(&b.get_run(&run).unwrap()).unwrap();
        b.get_run(&run).unwrap().activity
    };
    assert_eq!(activity(&b), "idle");

    // 1. Escape in the middle of a running tool call
    type_until_turn(&socket, &events, "SLOW go");
    assert!(wait_until(30, || s.run_dir(&run).join("artifacts/at-step").exists()), "the tool call never started");
    assert_eq!(activity(&b), "working");
    let n = settles(&events).len();
    escape_until_settled(&socket, &events, n);
    let last = settles(&events).pop().unwrap();
    assert_eq!((last["aborted"] == true, last["source"] == "agent_end"), (true, true), "{last}");
    assert!(last.get("subagents_running").is_none(), "{last}");
    assert_eq!(activity(&b), "idle", "the board must not keep saying `working` after Escape");
    assert_eq!(b.get_run(&run).unwrap().status.as_str(), "waiting_for_user");

    // 2. a normal turn afterwards: working, then idle through omp's own settle hook
    type_until_turn(&socket, &events, "hello");
    assert!(wait_until(20, || settles(&events).len() > n && settles(&events).last().is_some_and(|v| v["source"] == "session_stop")), "{}", std::fs::read_to_string(&events).unwrap());
    assert_eq!(activity(&b), "idle");
    let sequence: Vec<String> = std::fs::read_to_string(&events).unwrap().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()).map(|v| v["kind"].as_str().unwrap_or("").to_owned()).collect();
    assert_eq!(sequence, ["session_start", "session_start", "agent_start", "agent_settled", "agent_start", "agent_settled"], "one start and one settle per turn, no double settle from session_stop and agent_end");

    // 3. Escape while omp waits for the owner's answer to an `ask` prompt
    let m = settles(&events).len();
    type_until_turn(&socket, &events, "QUESTION please");
    assert!(wait_until(20, || count(&std::fs::read_to_string(&events).unwrap(), "ui_prompt_start") == 1), "{}", std::fs::read_to_string(&events).unwrap());
    assert_eq!(activity(&b), "ui_prompt");
    escape_until_settled(&socket, &events, m);
    assert_eq!(activity(&b), "idle");
    let t = std::fs::read_to_string(&events).unwrap();
    assert_eq!(count(&t, "ui_prompt_end"), 1, "the question is closed again: {t}");

    // 4. and the owner can go on: the next normal turn ends idle once more
    let k = settles(&events).len();
    type_until_turn(&socket, &events, "carry on");
    assert!(wait_until(20, || settles(&events).len() > k), "{t}");
    assert_eq!(activity(&b), "idle");
}

/// A sub-agent (omp's `task` tool) works in the background: omp's `agent_end` with `willContinue` says
/// nothing about idleness (the board keeps `working`); after Escape omp ends the wait, and the board goes
/// idle with the fact that a sub-agent still runs.
#[test]
fn a_pending_sub_agent_keeps_the_board_working_until_escape_and_the_settle_says_it_still_runs() {
    let Some(bin) = real_omp() else {
        eprintln!("SKIPPED: omp is not installed");
        return;
    };
    let s = scratch("escsub", &bin);
    let fake = scripted_provider(
        r#"if (lastText.includes("DELEGATE") && step < 1) return { content: [{ type: "toolCall", name: "task", arguments: { i: "delegating", context: "ctx", tasks: [{ id: "A", description: "sub", task: "SLOW sub work" }] } }] };
      if (lastText.includes("SLOW") && step < 3) return { content: [{ type: "toolCall", name: "bash", arguments: { i: "working", command: "sleep 8" } }] };
      return { content: ["answer"] };"#,
    );
    let (b, run, events, _kill, socket) = start_scripted_worker(&s, &fake);
    type_until_turn(&socket, &events, "DELEGATE now");
    // the main agent has answered, the sub-agent still runs: no settle (omp's agent_end carries willContinue)
    assert!(wait_until(30, || session_text(&s.run_dir(&run).join("sessions")).contains("\"answer\"")), "the main agent never answered");
    std::thread::sleep(std::time::Duration::from_secs(2));
    assert_eq!(settles(&events).len(), 0, "{}", std::fs::read_to_string(&events).unwrap());
    b.ingest_run_output(&b.get_run(&run).unwrap()).unwrap();
    assert_eq!(b.get_run(&run).unwrap().activity, "working", "a pending sub-agent is not idle");
    escape_until_settled(&socket, &events, 0);
    let last = settles(&events).pop().unwrap();
    assert_eq!(last["source"], "agent_end", "{last}");
    assert_eq!(last["subagents_running"], 1, "{last}");
    b.ingest_run_output(&b.get_run(&run).unwrap()).unwrap();
    assert_eq!(b.get_run(&run).unwrap().activity, "idle");
    let ev = b.list_events(None, None, Some(&run), 100, 0).unwrap();
    assert!(ev.iter().any(|e| e.kind == "omp.agent_settled" && e.data["subagents_running"] == 1), "the fact is kept in the history: {ev:?}");
}
