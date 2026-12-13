//! Reopened chats, transcripts and the close paths of advisory sessions, end to end: real tmux, real
//! bubblewrap cages, real runners, the owner as `--actor user`, a stand-in script instead of omp (no model).

mod common;

use common::*;
use serde_json::Value;
use std::path::{Path, PathBuf};

const SESSION_LINES: &str = concat!(
    "{\"type\":\"session\",\"version\":3,\"id\":\"s1\",\"timestamp\":\"2026-01-01T00:00:00.000Z\",\"cwd\":\"/x\"}\n",
    "{\"type\":\"message\",\"timestamp\":\"2026-01-01T00:00:01.000Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"the idea was to use the second sensor\"}]}}\n",
    "{\"type\":\"message\",\"timestamp\":\"2026-01-01T00:00:02.000Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"agreed, second sensor it is\"}]}}\n",
);

/// The stand-in agent of a chat: records how it was started, probes the workspace, waits for `exit`.
fn chat_agent(work: &Path) -> String {
    format!(
        r#"OUT=/agentboard/out
printf '%s\n' "$@" > $OUT/argv.txt
pwd > $OUT/cwd.txt
( : > '{work}/chat-probe' ) 2>/dev/null && echo WRITABLE > $OUT/ws-write.txt || echo read-only > $OUT/ws-write.txt
ls /agentboard/sessions > $OUT/sessions.txt
cp /agentboard/in/brief.md $OUT/brief-seen.md
echo started > $OUT/ready
while [ ! -e /agentboard/scratch/exit ]; do sleep 0.2; done
rm -f /agentboard/scratch/exit
exit "$(cat /agentboard/scratch/code 2>/dev/null || echo 0)"
"#,
        work = work.display()
    )
}

struct World {
    s: Scratch,
    project: String,
    task: String,
    work: PathBuf,
}

/// A board with one task and one ENDED omp run (a row, with a session log on disk), as after a worker finished.
fn world(tag: &str, agent: impl Fn(&Path) -> String) -> World {
    let s = Scratch::new(tag, "");
    let d = s.path().to_path_buf();
    let work = d.join("work");
    standin_omp(&d.join("bin/omp"), &agent(&work));
    s.use_omp(&d.join("bin/omp"), "");
    let task = s.ready_task();
    let b = s.board();
    let project = b.get_task(&task).unwrap().project_id;
    World { s, project, task, work }
}

fn add_run(w: &World, id: &str, status: &str, harness: &str, sessions: Option<&str>) {
    let b = w.s.board();
    b.conn
        .execute(
            "INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,worktree_path,model,created_by,created_at,ended_at,harness) VALUES (?,?,?,?,1,?,?,NULL,'stand/model','user','2026-01-01T00:00:00.000Z','2026-01-01T01:00:00.000Z',?)",
            [id, w.task.as_str(), w.project.as_str(), status, format!("ab-{id}").as_str(), w.work.to_str().unwrap(), harness],
        )
        .unwrap();
    if let Some(text) = sessions {
        let dir = w.s.run_dir(id).join("sessions");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("2026-01-01T00-00-00Z_s1.jsonl"), text).unwrap();
    }
}

fn user(w: &World, args: &[&str]) -> std::process::Output {
    let mut a = vec!["--json", "--actor", "user"];
    a.extend_from_slice(args);
    w.s.detached(&a)
}

fn session_ids(s: &Scratch) -> Vec<String> {
    String::from_utf8_lossy(&s.tmux(&["ls", "-F", "#{session_name}"]).stdout).lines().map(str::to_owned).collect()
}

fn wait(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    for _ in 0..secs * 4 {
        if f() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    false
}

fn chat_of(w: &World, run: &str) -> Value {
    w.s.board().list_chats(&agentboard_core::chat::ChatSource::Run(run.into())).unwrap().last().map(|c| serde_json::to_value(c).unwrap()).unwrap_or(Value::Null)
}

#[test]
fn an_ended_run_opens_as_a_chat_continuing_its_session_in_a_new_cage_and_leaves_no_window_behind() {
    let w = world("chat", chat_agent);
    add_run(&w, "r-aaaaaaaaa1", "exited", "omp", Some(SESSION_LINES));
    let before_task = w.s.board().get_task(&w.task).unwrap();

    // the preview says what the chat gets
    let o = user(&w, &["run", "chat", "r-aaaaaaaaa1", "--preview"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let pv: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(pv["workspace"].as_str().unwrap().contains("(writable)") && pv["blockers"].as_array().unwrap().is_empty(), "{pv}");
    assert!(pv["access"].as_str().unwrap().contains("nothing is sent to the agent when it opens"));
    // nobody but the owner opens it
    for who in ["agent", "orchestrator", "script"] {
        let o = w.s.detached(&["--json", "--actor", who, "run", "chat", "r-aaaaaaaaa1", "--no-terminal"]);
        assert_eq!(o.status.code(), Some(5), "{who}: {}", String::from_utf8_lossy(&o.stderr));
    }
    assert!(chat_of(&w, "r-aaaaaaaaa1").is_null());

    let o = user(&w, &["run", "chat", "r-aaaaaaaaa1", "--no-terminal"]);
    assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let started: Value = serde_json::from_slice(&o.stdout).unwrap();
    let chat = started["session"]["id"].as_str().unwrap().to_owned();
    let cdir = w.s.path().join("data/chats").join(&chat);
    assert!(w.s.wait_file(&cdir.join("output/ready"), 30), "the stand-in never started: {}", chat_of(&w, "r-aaaaaaaaa1"));

    // how omp was started: continue the old session in the old session directory, no first message
    let argv = std::fs::read_to_string(cdir.join("output/argv.txt")).unwrap();
    let args: Vec<&str> = argv.lines().collect();
    assert!(args.contains(&"--continue") && args.windows(2).any(|p| p == ["--session-dir", "/agentboard/sessions"]), "{argv}");
    assert!(!argv.contains("opening.md") && !argv.contains("Start working"), "nothing may be sent to the agent: {argv}");
    assert!(args.windows(2).any(|p| p == ["--model", "stand/model"]), "the run's model: {argv}");
    // the old session log is what it sees, the workspace is writable, the brief carries the note
    assert!(std::fs::read_to_string(cdir.join("output/sessions.txt")).unwrap().contains("2026-01-01T00-00-00Z_s1.jsonl"));
    assert_eq!(std::fs::read_to_string(cdir.join("output/ws-write.txt")).unwrap().trim(), "WRITABLE");
    assert_eq!(std::fs::read_to_string(cdir.join("output/cwd.txt")).unwrap().trim(), w.work.display().to_string());
    assert!(std::fs::read_to_string(cdir.join("output/brief-seen.md")).unwrap().contains("This session was reopened"));
    assert!(w.work.join("chat-probe").exists());

    // recorded as a chat of the old run, not as a new attempt: no new run, no task change
    let b = w.s.board();
    assert_eq!(b.list_runs(None, false).unwrap().len(), 1);
    let after = b.get_task(&w.task).unwrap();
    assert_eq!((after.status, after.version), (before_task.status, before_task.version));
    let c = chat_of(&w, "r-aaaaaaaaa1");
    assert_eq!((c["kind"].as_str(), c["source_run_id"].as_str(), c["workspace_mode"].as_str()), (Some("chat"), Some("r-aaaaaaaaa1"), Some("read-write")));
    let ev = b.list_events(None, None, Some("r-aaaaaaaaa1"), 50, 0).unwrap();
    assert!(ev.iter().any(|e| e.kind == "chat.opened" && e.message.contains("chat reopened")), "{ev:?}");
    // the live chat: opening again only attaches (no second chat), and the run status lists it
    let again = user(&w, &["run", "chat", "r-aaaaaaaaa1", "--no-terminal"]);
    let again: Value = serde_json::from_slice(&again.stdout).unwrap();
    assert_eq!(again["session"]["id"], chat.as_str());
    assert_eq!(b.list_chats(&agentboard_core::chat::ChatSource::Run("r-aaaaaaaaa1".into())).unwrap().len(), 1);
    let st = w.s.json(&["run", "status", "r-aaaaaaaaa1"]);
    assert_eq!(st["chats"].as_array().unwrap().len(), 1);
    assert_eq!(st["chat"]["state"], "live");
    assert!(session_ids(&w.s).contains(&format!("ab-{chat}")));

    // the chat ends (the agent exits): no tmux session of it remains
    std::fs::write(cdir.join("scratch/exit"), "").unwrap();
    assert!(wait(30, || !session_ids(&w.s).contains(&format!("ab-{chat}"))), "the window of the ended chat stayed behind: {:?}", session_ids(&w.s));
    let c = chat_of(&w, "r-aaaaaaaaa1");
    assert_eq!(c["status"], "exited", "{c}");
    assert!(!cdir.join("credentials/token").exists());
    let ev = b.list_events(None, None, Some("r-aaaaaaaaa1"), 50, 0).unwrap();
    assert!(ev.iter().any(|e| e.kind == "chat.ended"), "{ev:?}");
    // the old session itself is untouched
    assert_eq!(std::fs::read_to_string(w.s.run_dir("r-aaaaaaaaa1").join("sessions/2026-01-01T00-00-00Z_s1.jsonl")).unwrap(), SESSION_LINES);
    // and a second chat is possible later: it is number 2
    let o = user(&w, &["run", "chat", "r-aaaaaaaaa1", "--no-terminal"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(chat_of(&w, "r-aaaaaaaaa1")["opens"], 2);
    let c2 = chat_of(&w, "r-aaaaaaaaa1")["id"].as_str().unwrap().to_owned();
    std::fs::write(w.s.path().join("data/chats").join(&c2).join("scratch/exit"), "").unwrap();
    assert!(wait(30, || session_ids(&w.s).is_empty()));
}

#[test]
fn a_chat_without_a_workspace_says_so_and_refusals_have_reasons() {
    let w = world("chatno", chat_agent);
    add_run(&w, "r-aaaaaaaaa1", "exited", "omp", Some(SESSION_LINES));
    // the workspace is gone
    let gone = w.s.path().join("gone-work");
    w.s.board().conn.execute("UPDATE runs SET workdir=? WHERE id='r-aaaaaaaaa1'", [gone.to_str().unwrap()]).unwrap();
    let pv: Value = serde_json::from_slice(&user(&w, &["run", "chat", "r-aaaaaaaaa1", "--preview"]).stdout).unwrap();
    assert!(pv["workspace"].as_str().unwrap().starts_with("none: the workspace") && pv["workspace"].as_str().unwrap().contains("does not exist any more"), "{pv}");
    let o = user(&w, &["run", "chat", "r-aaaaaaaaa1", "--no-terminal"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let c = chat_of(&w, "r-aaaaaaaaa1");
    assert_eq!((c["workspace_mode"].as_str(), c["workspace"].as_str()), (Some("none"), Some("")));
    let cdir = w.s.path().join("data/chats").join(c["id"].as_str().unwrap());
    assert!(w.s.wait_file(&cdir.join("output/ready"), 30));
    assert!(!gone.exists(), "a missing workspace is never created");
    std::fs::write(cdir.join("scratch/exit"), "").unwrap();
    assert!(wait(30, || session_ids(&w.s).is_empty()));

    // a live run: its Terminal stays, no chat
    add_run(&w, "r-aaaaaaaaa2", "running", "omp", Some(SESSION_LINES));
    let st = w.s.json(&["run", "status", "r-aaaaaaaaa2"]);
    assert_eq!(st["chat"]["state"], "disabled");
    assert!(st["chat"]["detail"].as_str().unwrap().contains("Terminal"));
    let o = user(&w, &["run", "chat", "r-aaaaaaaaa2", "--no-terminal"]);
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("use its Terminal"), "{}", String::from_utf8_lossy(&o.stderr));
    // a Pi-era run: no chat (with the reason), but its journal is still readable when it is JSONL
    w.s.board().conn.execute("UPDATE runs SET status='exited' WHERE id='r-aaaaaaaaa2'", []).unwrap();
    add_run(&w, "r-aaaaaaaaa3", "exited", "pi", Some(SESSION_LINES));
    let st = w.s.json(&["run", "status", "r-aaaaaaaaa3"]);
    assert!(st["chat"]["detail"].as_str().unwrap().contains("only omp sessions can be continued"), "{st}");
    let t = w.s.json(&["run", "transcript", "r-aaaaaaaaa3"]);
    assert!(t["unreadable"].is_null() && t["items"].as_array().unwrap().len() >= 2, "{t}");
    // a run without any session log
    add_run(&w, "r-aaaaaaaaa4", "exited", "omp", None);
    let o = user(&w, &["run", "chat", "r-aaaaaaaaa4", "--no-terminal"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("no session log"), "{}", String::from_utf8_lossy(&o.stderr));
    // a Pi journal that is not readable
    add_run(&w, "r-aaaaaaaaa5", "exited", "pi", Some("not json at all\n"));
    let o = w.s.detached(&["--actor", "script", "run", "transcript", "r-aaaaaaaaa5"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("format not readable"), "{}", String::from_utf8_lossy(&o.stdout));
}

#[test]
fn the_transcript_command_prints_the_session_and_full_unclips_long_tool_output() {
    let w = world("chattr", chat_agent);
    let big = "z".repeat(4000);
    let log = format!(
        "{SESSION_LINES}{}\n",
        serde_json::json!({"type":"message","timestamp":"2026-01-01T00:00:03.000Z","message":{"role":"toolResult","toolName":"bash","content":[{"type":"text","text":big}]}})
    );
    add_run(&w, "r-aaaaaaaaa1", "exited", "omp", Some(&log));
    let plain = w.s.detached(&["--actor", "script", "run", "transcript", "r-aaaaaaaaa1"]);
    let text = String::from_utf8_lossy(&plain.stdout).to_string();
    assert!(plain.status.success() && text.contains("the idea was to use the second sensor") && text.contains("agreed, second sensor it is"), "{text}");
    assert!(text.contains("clipped: 2000 of 4000 characters shown") && !text.contains(&"z".repeat(2100)), "{}", &text[..text.len().min(600)]);
    let full = w.s.detached(&["--actor", "script", "run", "transcript", "r-aaaaaaaaa1", "--full"]);
    assert!(String::from_utf8_lossy(&full.stdout).contains(&big));
    // no model, no cage, no tmux: reading it started nothing
    assert!(session_ids(&w.s).is_empty());
}

fn orch_agent(_: &Path) -> String {
    // the stand-in orchestrator: exits when told to, with the code in scratch/code
    r#"echo $$ > /agentboard/out/pid
echo started > /agentboard/out/ready
while [ ! -e /agentboard/scratch/exit ]; do sleep 0.2; done
rm -f /agentboard/scratch/exit
c=$(cat /agentboard/scratch/code 2>/dev/null || echo 0)
if [ "$c" = kill ]; then kill -9 $$; fi
exit "$c"
"#
    .to_string()
}

#[test]
fn an_orchestrator_session_that_ends_by_exit_crash_or_kill_leaves_no_tmux_session_and_close_removes_leftovers() {
    let w = world("orchend", orch_agent);
    let od = w.s.path().join("data/orchestrators").join(&w.project);
    for (how, code, status) in [("clean exit", "0", "exited"), ("crash", "3", "failed"), ("kill", "kill", "failed")] {
        let o = user(&w, &["orchestrator", "open", &w.project, "--no-terminal"]);
        assert!(o.status.success(), "{how}: {}", String::from_utf8_lossy(&o.stderr));
        let id = serde_json::from_slice::<Value>(&o.stdout).unwrap()["session"]["id"].as_str().unwrap().to_owned();
        assert!(w.s.wait_file(&od.join("output/ready"), 30), "{how}");
        std::fs::write(od.join("scratch/code"), code).unwrap();
        std::fs::write(od.join("scratch/exit"), "").unwrap();
        assert!(wait(30, || w.s.board().get_advisory(&id).unwrap().status.as_str() == status), "{how}: {:?}", w.s.board().get_advisory(&id).unwrap().status);
        assert!(wait(30, || !session_ids(&w.s).contains(&format!("ab-{id}"))), "{how}: window left behind: {:?}", session_ids(&w.s));
        let _ = std::fs::remove_file(od.join("output/ready"));
    }
    // a runner that was killed itself leaves a dead pane: reconcile removes it
    let b = w.s.board();
    let ended = b.list_advisory(Some(&w.project), None).unwrap().last().unwrap().clone();
    let name = format!("ab-{}", ended.id);
    assert!(w.s.tmux(&["new-session", "-d", "-s", &name, "sh", "-c", "sleep 1; exit 1"]).status.success());
    w.s.tmux(&["set-option", "-g", "remain-on-exit", "on"]);
    assert!(wait(5, || session_ids(&w.s).contains(&name)));
    assert!(wait(10, || w.s.tmux(&["list-panes", "-t", &format!("={name}"), "-F", "#{pane_dead}"]).stdout == b"1\n"), "the pane never died");
    let r = w.s.detached(&["--actor", "script", "reconcile"]);
    assert!(r.status.success());
    assert!(wait(10, || !session_ids(&w.s).contains(&name)), "a dead pane of an ended session must be removed: {:?}", session_ids(&w.s));
    // a leftover with a LIVE pane is only removed by Close (somebody may be reading it)
    assert!(w.s.tmux(&["new-session", "-d", "-s", &name, "sleep", "600"]).status.success());
    w.s.detached(&["--actor", "script", "reconcile"]);
    assert!(session_ids(&w.s).contains(&name));
    let o = w.s.detached(&["--json", "--actor", "script", "orchestrator", "close", &ended.id]);
    assert_eq!(o.status.code(), Some(5), "{}", String::from_utf8_lossy(&o.stderr));
    let o = user(&w, &["orchestrator", "close", &ended.id]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(serde_json::from_slice::<Value>(&o.stdout).unwrap()["removed"], true);
    assert!(!session_ids(&w.s).contains(&name));
    // a live session is not closed from outside
    let o = user(&w, &["orchestrator", "open", &w.project, "--no-terminal"]);
    let live = serde_json::from_slice::<Value>(&o.stdout).unwrap()["session"]["id"].as_str().unwrap().to_owned();
    let o = user(&w, &["orchestrator", "close", &live]);
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("closed by closing its window"), "{}", String::from_utf8_lossy(&o.stderr));
    std::fs::write(od.join("scratch/exit"), "").unwrap();
    assert!(wait(30, || session_ids(&w.s).is_empty()));
}

#[test]
fn telling_a_live_orchestrator_about_a_task_queues_a_labelled_message_file_with_a_receipt_state() {
    let w = world("orchmsg", orch_agent);
    let od = w.s.path().join("data/orchestrators").join(&w.project);
    // no live session: opening starts one (with the task in its opening message), no message is needed
    let o = user(&w, &["orchestrator", "open", &w.project, "--task", &w.task, "--no-terminal"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(w.s.wait_file(&od.join("output/ready"), 30));
    assert!(w.s.board().list_orchestrator_messages(&w.project).unwrap().is_empty());
    // the session is live now: the same command tells it instead of only attaching
    let o = user(&w, &["orchestrator", "open", &w.project, "--task", &w.task, "--no-terminal"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let msgs = w.s.board().list_orchestrator_messages(&w.project).unwrap();
    assert_eq!(msgs.len(), 1, "{msgs:?}");
    assert_eq!((msgs[0].sender.as_str(), msgs[0].state.as_str(), msgs[0].task_id.as_deref()), ("user", "queued", Some(w.task.as_str())));
    assert!(msgs[0].text.contains(&w.task) && msgs[0].text.contains("wants to discuss it with you now"));
    let files: Vec<_> = std::fs::read_dir(od.join("input/messages")).unwrap().flatten().collect();
    assert_eq!(files.len(), 1);
    let body: Value = serde_json::from_str(&std::fs::read_to_string(files[0].path()).unwrap()).unwrap();
    assert_eq!((body["schema"].as_str(), body["sender"].as_str(), body["advisory_id"].as_str()), (Some("agentboard.message.v1"), Some("user"), Some(msgs[0].advisory_id.as_str())));
    // other actors cannot tell it anything
    for who in ["agent", "orchestrator", "script"] {
        let o = w.s.detached(&["--json", "--actor", who, "orchestrator", "message", &w.project, "hello"]);
        assert_eq!(o.status.code(), Some(5), "{who}: {}", String::from_utf8_lossy(&o.stderr));
    }
    let o = user(&w, &["orchestrator", "message", &w.project, "Please also look at the budget"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(w.s.board().list_orchestrator_messages(&w.project).unwrap().len(), 2);
    // a message that was never delivered reads "delivery unknown" once the session ended; never "delivered" from silence
    std::fs::write(od.join("scratch/exit"), "").unwrap();
    assert!(wait(30, || session_ids(&w.s).is_empty()));
    assert!(w.s.board().list_orchestrator_messages(&w.project).unwrap().iter().all(|m| m.state == "delivery unknown"));
    let o = user(&w, &["orchestrator", "message", &w.project, "too late"]);
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("no live orchestrator"), "{}", String::from_utf8_lossy(&o.stderr));
}
