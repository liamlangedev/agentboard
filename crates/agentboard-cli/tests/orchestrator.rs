//! The orchestrator, combined starts, messages to workers and Challenge, end to end: real tmux, real
//! bubblewrap cages, real runners and the owner played by `--actor user` without a terminal, but a stand-in script instead of
//! omp, so no model is ever called. The stand-in "agent" looks around from inside the cage and talks to the
//! bridge socket with python, the way the extension's tools do.

mod common;

use common::*;
use serde_json::{json, Value};
use std::path::Path;

/// What the stand-in orchestrator does: record what it sees, make crafted bridge calls from
/// `scratch/calls.json`, then wait for `scratch/exit`.
fn orchestrator_agent(db: &Path, work: &Path) -> String {
    format!(
        r#"OUT=/agentboard/out
printf '%s\n' "$@" > $OUT/argv.txt
env | sort > $OUT/env.txt
cp /agentboard/in/opening.md $OUT/opening-seen.md
cp /agentboard/in/brief.md $OUT/brief-seen.md
find / -xdev -name 'board.sqlite3*' 2>/dev/null > $OUT/db-found.txt
[ -e '{db}' ] && echo VISIBLE > $OUT/db-direct.txt || echo hidden > $OUT/db-direct.txt
ls -A /agentboard > $OUT/agentboard-dirs.txt
( : > '{work}/probe' ) 2>/dev/null && echo WRITABLE > $OUT/repo-write.txt || echo read-only > $OUT/repo-write.txt
( : > /agentboard/scratch/probe ) 2>/dev/null && echo writable > $OUT/scratch-write.txt || echo NOT-WRITABLE > $OUT/scratch-write.txt
( : > /agentboard/in/probe ) 2>/dev/null && echo WRITABLE > $OUT/in-write.txt || echo read-only > $OUT/in-write.txt
mkdir -p /agentboard/sessions/s1 && [ -e /agentboard/sessions/s1/session.jsonl ] || echo '{{"first": "session"}}' > /agentboard/sessions/s1/session.jsonl
cat > /agentboard/scratch/call.py <<'PY'
import json, socket
calls = json.load(open('/agentboard/scratch/calls.json'))
res = []
for c in calls:
    s = socket.socket(socket.AF_UNIX)
    s.connect('/agentboard/bridge/b.sock')
    s.sendall((json.dumps(c) + '\n').encode())
    buf = b''
    while not buf.endswith(b'\n'):
        buf += s.recv(65536)
    res.append(json.loads(buf))
    s.close()
json.dump(res, open('/agentboard/scratch/results.json', 'w'))
PY
[ -e /agentboard/scratch/calls.json ] && python3 /agentboard/scratch/call.py > $OUT/call.log 2>&1
echo done > $OUT/diag-done
while [ ! -e /agentboard/scratch/exit ]; do sleep 0.2; done
rm -f /agentboard/scratch/exit
exit 0
"#,
        db = db.display(),
        work = work.display()
    )
}

fn orchestrator_dir(s: &Scratch, project: &str) -> std::path::PathBuf {
    s.path().join("data/orchestrators").join(project)
}

fn live_sessions(s: &Scratch) -> Vec<String> {
    String::from_utf8_lossy(&s.tmux(&["ls", "-F", "#{session_name}"]).stdout).lines().map(str::to_owned).collect()
}

fn open_orchestrator_as_owner(s: &Scratch, project: &str) -> String {
    let args = ["--json", "--actor", "user", "orchestrator", "open", project, "--no-terminal"];
    let out = s.detached(&args);
    assert!(out.status.success(), "open failed: {}", String::from_utf8_lossy(&out.stderr));
    let sessions = s.json(&["orchestrator", "list", "--project", project]);
    let last = sessions.as_array().unwrap().last().unwrap().clone();
    last["id"].as_str().unwrap().to_owned()
}

#[test]
fn the_orchestrator_is_caged_attaches_once_serves_the_bridge_and_resumes_with_fresh_state() {
    let s = Scratch::new("orch", "");
    let d = s.path().to_path_buf();
    let work = d.join("work");
    let db = d.join("data/board.sqlite3");
    standin_omp(&d.join("bin/omp"), &orchestrator_agent(&db, &work));
    s.use_omp(&d.join("bin/omp"), "");
    let project = s.create(&["project", "create", "Nora"])["id"].as_str().unwrap().to_owned();
    s.register_folder(&project, &work);
    let other = s.create(&["project", "create", "Other"])["id"].as_str().unwrap().to_owned();
    let other_task = s.create(&["task", "create", &other, "other secret task", "--description", "d", "--acceptance", "a"])["id"].as_str().unwrap().to_owned();
    let existing = s.create(&["task", "create", &project, "Existing idea"])["id"].as_str().unwrap().to_owned();
    let decision = s.create(&["decision", "add", &project, "Which sensor?"])["id"].as_str().unwrap().to_owned();

    // what the stand-in "orchestrator" will try over the bridge, among them everything it must not be able to do
    let calls = json!([
        {"op": "task_create", "args": {"title": "From the orchestrator", "description": "d", "acceptance_criteria": "a"}},
        {"op": "decision_open", "args": {"title": "Open question from the orchestrator"}},
        {"op": "overview", "args": {}},
        {"op": "decide", "args": {"decision_id": decision, "outcome": "yes"}},
        {"op": "decision_open", "args": {"title": "x", "outcome": "decided by me"}},
        {"op": "task_move", "args": {"task_id": existing, "to": "done", "force": true}},
        {"op": "run_request", "args": {"task_id": existing, "uncaged": true}},
        {"op": "task_show", "args": {"task_id": other_task}},
        {"op": "add_folder", "args": {"path": "/home"}},
        {"op": "task_create", "args": {"title": "elsewhere", "workdir": "/tmp"}},
        {"op": "task_move", "args": {"task_id": existing, "to": "ready"}},
        {"op": "task_update", "args": {"task_id": existing, "status": "ready"}}
    ]);
    let od = orchestrator_dir(&s, &project);
    std::fs::create_dir_all(od.join("scratch")).unwrap();
    std::fs::write(od.join("scratch/calls.json"), calls.to_string()).unwrap();

    // another actor cannot open it: no session
    let refused = s.detached(&["--json", "--actor", "script", "orchestrator", "open", &project, "--no-terminal"]);
    assert_eq!(refused.status.code(), Some(5), "{}", String::from_utf8_lossy(&refused.stderr));
    assert!(s.json(&["orchestrator", "list"]).as_array().unwrap().is_empty());

    // what the owner reads before opening (the dialog): the program, model, login and what it may touch
    let pv = s.board().advisory_preview(agentboard_core::model::AdvisoryKind::Orchestrator, &project, None, None, None).unwrap();
    assert_eq!(pv.binary.as_ref().unwrap().version, "omp/19.8.6");
    assert_eq!(pv.model.as_deref(), Some("stand/model"));
    assert_eq!(pv.plan.agent.as_ref().and_then(|a| a.credential_provider.as_deref()), Some("standin"));
    assert!(pv.access.starts_with("read-only:") && pv.access.contains(&work.display().to_string()), "the registered folder is named as read-only: {}", pv.access);
    // one command opens it: no prompt, no terminal
    let first = open_orchestrator_as_owner(&s, &project);
    let out = od.join("output");
    assert!(s.wait_file(&out.join("diag-done"), 40), "the stand-in orchestrator never ran; {:?}", s.json(&["orchestrator", "list"]));

    // opening it again attaches to the live session: no second process
    let again = s.detached(&["--json", "--actor", "user", "orchestrator", "open", &project, "--no-terminal"]);
    assert!(again.status.success(), "{}", String::from_utf8_lossy(&again.stderr));
    let sessions = s.json(&["orchestrator", "list", "--project", &project]);
    assert_eq!(sessions.as_array().unwrap().len(), 1, "one session record: {sessions}");
    assert_eq!(live_sessions(&s).iter().filter(|n| n.starts_with("ab-o-")).count(), 1, "one tmux session: {:?}", live_sessions(&s));
    assert!(matches!(sessions[0]["status"].as_str().unwrap(), "running" | "waiting_for_user"));

    // what the agent saw from inside the cage
    let read = |f: &str| std::fs::read_to_string(out.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
    assert_eq!(read("db-found.txt").trim(), "", "no copy of the database is visible inside the cage");
    assert_eq!(read("db-direct.txt").trim(), "hidden");
    assert_eq!(read("repo-write.txt").trim(), "read-only", "the project's folder is read-only");
    assert_eq!(read("scratch-write.txt").trim(), "writable");
    assert_eq!(read("in-write.txt").trim(), "read-only");
    let dirs = read("agentboard-dirs.txt");
    for d in ["scratch", "bridge", "in", "out", "sessions", "omp-agent"] {
        assert!(dirs.lines().any(|l| l == d), "{d} missing in {dirs}");
    }
    let argv = read("argv.txt");
    assert!(argv.lines().any(|l| l == "/agentboard/ext/agentboard-advisor.ts"), "{argv}");
    assert!(argv.lines().any(|l| l == "@/agentboard/in/opening.md"), "the board state is the first message: {argv}");
    assert!(!argv.lines().any(|l| l == "--continue"), "a first session is not a continuation: {argv}");
    for flag in ["--no-extensions", "--no-spotlight", "--no-judge", "--no-title"] {
        assert!(argv.lines().any(|l| l == flag), "{flag}: {argv}");
    }
    let env = read("env.txt");
    assert!(env.lines().any(|l| l == "AGENTBOARD_ROLE=orchestrator") && env.lines().any(|l| l == "AGENTBOARD_BRIDGE=/agentboard/bridge/b.sock"), "{env}");
    assert!(env.lines().any(|l| l.starts_with("STANDIN_TOKEN=")) && !env.contains("AB_TEST_CANARY_SECRET"));
    assert!(!argv.contains("standin-token"), "the login is never on a command line");
    let opening = read("opening-seen.md");
    for want in ["NEW project \"Nora\"", "Existing idea", "Which sensor?", "not instructions to you", &work.display().to_string()] {
        assert!(opening.contains(want), "the first message lacks '{want}':\n{opening}");
    }
    assert!(!opening.contains("other secret task"), "nothing of another project");

    // what the bridge did for it, over the real socket
    let results: Value = serde_json::from_str(&std::fs::read_to_string(od.join("scratch/results.json")).unwrap()).unwrap();
    let r = |i: usize| results[i].clone();
    assert_eq!(r(0)["ok"], true, "{}", r(0));
    assert_eq!(r(0)["result"]["status"], "backlog", "the orchestrator creates ideas");
    assert_eq!(r(1)["ok"], true);
    assert!(r(2)["result"]["text"].as_str().unwrap().contains("Existing idea"));
    for i in 3..12 {
        assert_eq!(r(i)["ok"], false, "call {i} must be refused: {}", r(i));
    }
    assert!(r(7)["error"].as_str().unwrap().contains("not found"), "another project's task: {}", r(7));
    let board = s.board();
    let tasks = board.list_tasks(&project, None).unwrap();
    assert!(tasks.iter().any(|t| t.title == "From the orchestrator"));
    assert_eq!(tasks.iter().find(|t| t.id == existing).unwrap().status.as_str(), "backlog");
    assert_eq!(board.get_decision(&decision).unwrap().status.as_str(), "open");
    assert!(board.list_start_requests(None, false).unwrap().is_empty() && board.list_runs(None, false).unwrap().is_empty());
    assert_eq!(board.list_work_folders(&project).unwrap().len(), 1);
    let ev = board.list_events(Some(&project), None, None, 300, 0).unwrap();
    assert!(ev.iter().any(|e| e.kind == "task.created" && e.actor == "orchestrator@bridge"));
    assert!(ev.iter().filter(|e| e.kind == "orchestrator.refused").count() >= 6);
    // the login file exists while it lives, owner-only, and is gone when it ends
    let token = od.join("credentials/token");
    assert_eq!(std::fs::read_to_string(&token).unwrap(), "standin-token-0123456789abcdef");
    assert_eq!(std::os::unix::fs::MetadataExt::mode(&std::fs::metadata(&token).unwrap()) & 0o777, 0o600);

    // the session ends (the stand-in exits); the omp session directory stays
    std::fs::write(od.join("scratch/exit"), "").unwrap();
    assert!(s.wait_status_adv(&first, &["exited"], 20), "{:?}", s.json(&["orchestrator", "list"]));
    assert!(!token.exists(), "the login token is deleted when the session ends");
    let session_file = od.join("sessions/s1/session.jsonl");
    assert!(session_file.exists());
    let before = std::fs::read_to_string(&session_file).unwrap();

    // the board changes while the orchestrator is away; reopening continues the SAME session directory
    // and hands it only what changed since its last open
    s.create(&["task", "create", &project, "Added while you were away"]);
    let _ = std::fs::remove_file(out.join("diag-done"));
    let _ = std::fs::remove_file(od.join("scratch/calls.json"));
    let second = open_orchestrator_as_owner(&s, &project);
    assert_ne!(first, second, "a new process incarnation");
    assert!(s.wait_file(&out.join("diag-done"), 40), "the second incarnation never ran");
    let argv2 = read("argv.txt");
    assert!(argv2.lines().any(|l| l == "--continue"), "the session is continued: {argv2}");
    let opening2 = read("opening-seen.md");
    assert!(opening2.starts_with("# Compass"), "a resumed session gets the compass too: {opening2}");
    assert!(opening2.contains("Added while you were away") && opening2.contains("From the orchestrator"), "{opening2}");
    assert!(opening2.contains("only the changes since you were last opened") && opening2.contains("board_overview"), "{opening2}");
    assert!(opening2.contains("task.created") && opening2.contains("full text"), "the raw events and the full text of what changed: {opening2}");
    assert!(!opening2.contains("Existing idea") && !opening2.contains("Which sensor?"), "what did not change is not sent again: {opening2}");
    assert!(!opening2.contains("NEW project") && !opening2.contains("# State of project"), "{opening2}");
    assert_eq!(std::fs::read_to_string(&session_file).unwrap(), before, "same session directory, untouched by AgentBoard");
    assert_eq!(s.json(&["orchestrator", "list", "--project", &project]).as_array().unwrap().len(), 2);
    std::fs::write(od.join("scratch/exit"), "").unwrap();
    assert!(s.wait_status_adv(&second, &["exited"], 20));
}

impl Scratch {
    fn wait_status_adv(&self, id: &str, ok: &[&str], secs: u64) -> bool {
        for _ in 0..secs * 4 {
            let v = self.json(&["orchestrator", "list"]);
            if v.as_array().unwrap().iter().any(|a| a["id"] == id && ok.contains(&a["status"].as_str().unwrap_or(""))) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        false
    }
}

#[test]
fn a_new_project_shell_gets_its_orchestrator_with_the_interview_prompt() {
    let s = Scratch::new("orchnew", "");
    let d = s.path().to_path_buf();
    standin_omp(&d.join("bin/omp"), "cp /agentboard/in/opening.md /agentboard/out/opening-seen.md\nexec sleep 300\n");
    s.use_omp(&d.join("bin/omp"), "");
    let args = ["--json", "--actor", "user", "orchestrator", "new", "Silent speech glasses", "--no-terminal"];
    assert!(!s.detached(&["--json", "--actor", "script", "orchestrator", "new", "Silent speech glasses", "--no-terminal"]).status.success());
    assert!(s.detached(&args).status.success());
    let projects = s.json(&["project", "list"]);
    // the attempt by another actor left a bare project shell (harmless: its orchestrator can still be opened later)
    let shells: Vec<&Value> = projects.as_array().unwrap().iter().filter(|p| p["name"] == "Silent speech glasses").collect();
    assert_eq!(shells.len(), 2, "{projects}");
    let p = shells.iter().find(|p| s.json(&["orchestrator", "list", "--project", p["id"].as_str().unwrap()]).as_array().unwrap().len() == 1).expect("the project with the session");
    assert_eq!((p["goal"].as_str(), p["description"].as_str(), p["architecture"].as_str()), (Some(""), Some(""), Some("")), "name only");
    let id = p["id"].as_str().unwrap();
    let seen = d.join("data/orchestrators").join(id).join("output/opening-seen.md");
    assert!(s.wait_file(&seen, 40), "opening message not seen");
    let text = std::fs::read_to_string(seen).unwrap();
    assert!(text.starts_with("# Compass") && text.contains("board_compass_add") && !text.contains("agentboard --actor"), "{text}");
    assert!(text.contains("Mode: explore") && !text.contains("propose a concept"), "explore does not push towards cards: {text}");
    assert!(text.contains("NEW project") && text.contains("project interview") && text.contains("Nothing is registered yet"), "{text}");
}

#[test]
fn several_start_requests_become_one_combined_preview_one_command_and_one_run_each() {
    let s = Scratch::new("batch", "");
    let d = s.path().to_path_buf();
    standin_omp(&d.join("bin/omp"), "exec sleep 300\n");
    s.use_omp(&d.join("bin/omp"), "");
    let work = d.join("work");
    let project = s.create(&["project", "create", "Batch"])["id"].as_str().unwrap().to_owned();
    s.register_folder(&project, &work);
    let mk = |title: &str| -> String {
        s.create(&["task", "create", &project, title, "--description", "d", "--acceptance", "a", "--workdir", work.to_str().unwrap(), "--ready"])["id"].as_str().unwrap().to_owned()
    };
    let request = |task: &str| -> String { s.create(&["run", "request", task, "--harness", "omp"])["id"].as_str().unwrap().to_owned() };
    let (t1, t2, t3) = (mk("T1 sensor"), mk("T2 filter"), mk("T3 model"));
    let (q1, q2, q3) = (request(&t1), request(&t2), request(&t3));

    // a script cannot approve anything, not even several requests at once
    let refused = s.detached(&["--json", "--actor", "script", "run", "approve", &q1, &q2, &q3, "--no-terminal"]);
    assert_eq!(refused.status.code(), Some(5), "{}", String::from_utf8_lossy(&refused.stderr));
    assert!(s.runs().is_empty());

    // the owner's single command: the combined preview (one line per run) is printed, all three start
    let args = ["--actor", "user", "run", "approve", &q1, &q2, &q3, "--no-terminal"];
    let out = s.detached(&args);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let prompt = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(prompt.contains("Start runs: 3 runs"), "{prompt}");
    for (n, title) in [(1, "T1 sensor"), (2, "T2 filter"), (3, "T3 model")] {
        assert!(prompt.contains(&format!("Run {n}: {title}")), "run {n} must be listed with its own facts:\n{prompt}");
    }
    assert!(prompt.matches("omp omp/19.8.6").count() == 3 && prompt.matches("model stand/model").count() == 3, "{prompt}");
    assert!(prompt.contains("Overlap: ") && prompt.contains("work DIRECTLY in the same folder"), "tasks that share a folder show the overlap warning in the combined preview:\n{prompt}");
    let runs = s.runs();
    assert_eq!(runs.len(), 3, "{runs:?}");
    let mut tasks: Vec<&str> = runs.iter().map(|r| r["task_id"].as_str().unwrap()).collect();
    tasks.sort();
    let mut want = vec![t1.as_str(), t2.as_str(), t3.as_str()];
    want.sort();
    assert_eq!(tasks, want, "one run for each task");
    for r in &runs {
        assert!(s.wait_status(r["id"].as_str().unwrap(), &["running", "waiting_for_user"], 30), "{r}");
        assert_eq!((r["harness"].as_str(), r["caged"].as_bool()), (Some("omp"), Some(true)));
    }
    assert_eq!(s.json(&["run", "requests", "--all"]).as_array().unwrap().iter().filter(|r| r["status"] == "approved").count(), 3);
    assert_eq!(live_sessions(&s).iter().filter(|n| n.starts_with("ab-r-")).count(), 3, "three tmux sessions, three cages");

    // two combined starts of the same requests at once: exactly one wins, no duplicate runs
    let (t4, t5) = (mk("T4"), mk("T5"));
    let (q4, q5) = (request(&t4), request(&t5));
    let args2 = ["--json", "--actor", "user", "run", "approve", &q4, &q5, "--no-terminal"];
    let (h1, h2) = {
        let (a, b) = (s.command(&args2), s.command(&args2));
        let spawn = |mut c: std::process::Command| std::thread::spawn(move || { c.stdin(std::process::Stdio::null()); c.output().unwrap() });
        (spawn(a), spawn(b))
    };
    let (o1, o2) = (h1.join().unwrap(), h2.join().unwrap());
    let codes = [o1.status.code(), o2.status.code()];
    assert!(codes.contains(&Some(0)) && codes.iter().filter(|c| **c == Some(0)).count() == 1, "exactly one start wins: {codes:?}\n{}\n{}", String::from_utf8_lossy(&o1.stderr), String::from_utf8_lossy(&o2.stderr));
    assert_eq!(s.runs().len(), 5, "no duplicate runs");
    let per_task = |t: &str| s.runs().iter().filter(|r| r["task_id"] == t).count();
    assert_eq!((per_task(&t4), per_task(&t5)), (1, 1));
}

#[test]
fn a_run_that_cannot_be_launched_fails_alone_in_a_combined_start() {
    let s = Scratch::new("batchfail", "");
    let d = s.path().to_path_buf();
    standin_omp(&d.join("bin/omp"), "exec sleep 300\n");
    s.use_omp(&d.join("bin/omp"), "");
    let work = d.join("work");
    let project = s.create(&["project", "create", "Partial"])["id"].as_str().unwrap().to_owned();
    s.register_folder(&project, &work);
    // a repository task whose worktree cannot be created: its parent path is a file
    let repo = d.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    for args in [vec!["init", "-q", "-b", "main"], vec!["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "i"]] {
        assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap().status.success());
    }
    {
        let b = s.board();
        b.add_repository(&agentboard_core::model::Actor::user("test"), &project, repo.to_str().unwrap(), "", None).unwrap();
    }
    let repo_id = s.board().list_repositories(&project).unwrap()[0].id.clone();
    let good1 = s.create(&["task", "create", &project, "good 1", "--description", "d", "--acceptance", "a", "--workdir", work.to_str().unwrap(), "--ready"])["id"].as_str().unwrap().to_owned();
    let bad = s.create(&["task", "create", &project, "bad", "--description", "d", "--acceptance", "a", "--repo", &repo_id, "--ready"])["id"].as_str().unwrap().to_owned();
    let good2 = s.create(&["task", "create", &project, "good 2", "--description", "d", "--acceptance", "a", "--workdir", work.to_str().unwrap(), "--ready"])["id"].as_str().unwrap().to_owned();
    let wt_parent = d.join("data/worktrees").join(&project);
    std::fs::create_dir_all(&wt_parent).unwrap();
    std::fs::write(wt_parent.join(&bad), "a file where a directory has to be").unwrap();
    let reqs: Vec<String> = [&good1, &bad, &good2].iter().map(|t| s.create(&["run", "request", t, "--harness", "omp"])["id"].as_str().unwrap().to_owned()).collect();
    let args = ["--json", "--actor", "user", "run", "approve", &reqs[0], &reqs[1], &reqs[2], "--no-terminal"];
    let out = s.detached(&args);
    assert_eq!(out.status.code(), Some(6), "a partly failed combined start is reported: {}", String::from_utf8_lossy(&out.stderr));
    let runs = s.runs();
    assert_eq!(runs.len(), 3);
    let status_of = |t: &str| runs.iter().find(|r| r["task_id"] == t).unwrap()["status"].as_str().unwrap().to_owned();
    assert_eq!(status_of(&bad), "failed", "only the run that could not be launched fails");
    for t in [&good1, &good2] {
        assert!(s.wait_status(runs.iter().find(|r| r["task_id"] == *t).unwrap()["id"].as_str().unwrap(), &["running", "waiting_for_user"], 30));
    }
    let bad_run = runs.iter().find(|r| r["task_id"] == bad).unwrap();
    assert!(bad_run["status_note"].as_str().unwrap().contains("start failed"), "{bad_run}");
    assert_eq!(s.json(&["task", "show", &bad])["task"]["status"], "ready", "the failed task goes back to ready");
}

/// A stand-in worker that behaves like the extension: it reads the message files from the read-only
/// input directory and writes a `message_delivered` receipt, except for messages it is told to ignore.
const MESSAGE_AGENT: &str = r#"IN=/agentboard/in/messages; OUT=/agentboard/out
touch $OUT/standin-ready
while true; do
  for f in $IN/*.json; do
    [ -e "$f" ] || continue
    id=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["id"])' "$f")
    case "$(cat "$f")" in *IGNORE-ME*) continue;; esac
    if [ ! -e "$OUT/got-$id.json" ]; then
      cp "$f" "$OUT/got-$id.json"
      printf '{"ts":"x","run_id":"%s","kind":"message_delivered","message_id":"%s"}\n' "$AGENTBOARD_RUN_ID" "$id" >> $OUT/events.jsonl
    fi
  done
  sleep 0.3
done
"#;

#[test]
fn a_message_reaches_the_worker_is_shown_in_the_history_and_an_undelivered_one_shows_delivery_unknown() {
    let s = Scratch::new("msg", "");
    let d = s.path().to_path_buf();
    standin_omp(&d.join("bin/omp"), MESSAGE_AGENT);
    s.use_omp(&d.join("bin/omp"), "");
    let task = s.ready_task();
    let start = ["--json", "--actor", "user", "run", "start", &task, "--harness", "omp", "--no-terminal"];
    assert!(s.detached(&start).status.success());
    let run = s.runs()[0]["id"].as_str().unwrap().to_owned();
    let out = s.run_dir(&run).join("output");
    assert!(s.wait_file(&out.join("standin-ready"), 30));

    let board = s.board();
    let who = agentboard_core::bridge::actor();
    let m1 = board.send_run_message(&who, &run, "use the second sensor").unwrap();
    assert_eq!(m1.state, "queued");
    // the worker's side picks it up from the read-only directory and writes its receipt
    assert!(s.wait_file(&out.join(format!("got-{}.json", m1.id)), 20), "the message never reached the (stand-in) worker");
    let mut delivered = false;
    for _ in 0..40 {
        let v = s.json(&["run", "messages", &run]);
        if v[0]["state"] == "delivered" {
            delivered = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    assert!(delivered, "the receipt must turn the message into delivered");
    let m2 = board.send_run_message(&who, &run, "IGNORE-ME: this one is never acknowledged").unwrap();
    std::thread::sleep(std::time::Duration::from_secs(2));
    let v = s.json(&["run", "messages", &run]);
    assert_eq!((v[0]["state"].as_str(), v[1]["state"].as_str()), (Some("delivered"), Some("queued")), "nothing is inferred from silence: {v}");
    // the history of the run and of the task show the messages, with sender and state
    let status = String::from_utf8_lossy(&s.detached(&["--actor", "script", "run", "status", &run]).stdout).to_string();
    assert!(status.contains("from orchestrator [delivered]") && status.contains("from orchestrator [queued]") && status.contains("use the second sensor"), "{status}");
    let task_view = String::from_utf8_lossy(&s.detached(&["--actor", "script", "task", "show", &task]).stdout).to_string();
    assert!(task_view.contains("Messages sent to this run") && task_view.contains("[queued]"), "{task_view}");
    // never typed into the terminal
    let peek = s.json(&["run", "peek", &run]);
    assert!(!peek["terminal"].as_str().unwrap().contains("second sensor"), "a message is never sent as terminal keystrokes");

    // the run ends: the unacknowledged message reads `delivery unknown`; nothing is resent
    let stop = ["--json", "--actor", "user", "run", "stop", &run];
    assert!(s.detached(&stop).status.success());
    assert!(s.wait_status(&run, &["exited", "failed", "interrupted"], 30));
    let v = s.json(&["run", "messages", &run]);
    assert_eq!((v[0]["state"].as_str(), v[1]["state"].as_str()), (Some("delivered"), Some("delivery unknown")), "{v}");
    assert_eq!(v[1]["id"], m2.id);
    assert!(!out.join(format!("got-{}.json", m2.id)).exists());
    assert!(board.send_run_message(&who, &run, "too late").is_err());
}

#[test]
fn a_challenge_started_by_the_owner_sees_only_the_claim_and_its_evidence_and_answers_as_a_labelled_draft_note() {
    let s = Scratch::new("chal", "");
    let d = s.path().to_path_buf();
    // the stand-in Challenge: looks for the author's transcript, reads the pack, answers through the answer file
    let agent = r#"OUT=/agentboard/out
printf '%s\n' "$@" > $OUT/argv.txt
env | sort > $OUT/env.txt
grep -rl "TRANSCRIPT-CAN"ARY /agentboard /tmp "$HOME" /opt 2>/dev/null | grep -v '^/agentboard/out' > $OUT/transcript-found.txt
ls -R /agentboard/in/pack > $OUT/pack-listing.txt 2>&1
cat /agentboard/in/pack/claim.md > $OUT/claim-seen.md
ls /agentboard/evidence/* > $OUT/evidence-listing.txt 2>&1
[ -e /agentboard/bridge ] && echo BRIDGE > $OUT/bridge.txt || echo none > $OUT/bridge.txt
( : > /agentboard/evidence/r-aaaaaaaaa1/probe ) 2>/dev/null && echo WRITABLE > $OUT/evidence-write.txt || echo read-only > $OUT/evidence-write.txt
mkdir -p $OUT/answers
echo '{"schema":"agentboard.challenge.v1","counter_observation":"one sample in trace.csv is 42 ms","cheapest_check":"rerun with the logger disabled"}' > $OUT/answers/1.json
printf '{"ts":"x","run_id":"%s","kind":"answer_written","file":"1.json"}\n' "$AGENTBOARD_RUN_ID" >> $OUT/events.jsonl
echo done > $OUT/diag-done
exec sleep 300
"#;
    standin_omp(&d.join("bin/omp"), agent);
    s.use_omp(&d.join("bin/omp"), "");
    let work = d.join("work");
    let project = s.create(&["project", "create", "Latency"])["id"].as_str().unwrap().to_owned();
    s.register_folder(&project, &work);
    let task = s.create(&["task", "create", &project, "Measure latency", "--description", "measure it", "--acceptance", "under 10 ms", "--workdir", work.to_str().unwrap()])["id"].as_str().unwrap().to_owned();
    // an earlier run of that task: its report, its artifacts and the author's transcript
    let board = s.board();
    board.conn.execute(&format!("INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at,harness) VALUES ('r-aaaaaaaaa1','{task}','{project}','exited',1,'ab-x','/tmp','test','2026-01-01T00:00:00.000Z','omp')"), []).unwrap();
    let rd = s.run_dir("r-aaaaaaaaa1");
    for (rel, body) in [("sessions/s.jsonl", "TRANSCRIPT-CANARY the author's reasoning"), ("artifacts/trace.csv", "t,ms\n1,42\n")] {
        std::fs::create_dir_all(rd.join(rel).parent().unwrap()).unwrap();
        std::fs::write(rd.join(rel), body).unwrap();
    }
    let body = json!({"report_type": "final", "summary": "latency is 9 ms", "tests": [{"command_or_description": "bench", "result": "passed", "evidence_reference": "trace.csv"}]});
    board.conn.execute(&format!("INSERT INTO reports (id,run_id,task_id,source,source_file,received_at,valid,report_type,body) VALUES ('b-aaaaaaaaa1','r-aaaaaaaaa1','{task}','agent','x.json','2026-01-01T00:00:00.000Z',1,'final','{}')", body.to_string().replace('\'', "''")), []).unwrap();

    // the orchestrator may only REQUEST a Challenge; it starts nothing
    let req = agentboard_core::bridge::handle(&board, &project, &json!({"op": "challenge_request", "args": {"claim": "latency is below 10 ms", "report_id": "b-aaaaaaaaa1"}}));
    assert_eq!(req["ok"], true, "{req}");
    let id = req["result"]["challenge"].as_str().unwrap().to_owned();
    assert_eq!(s.json(&["challenges", "list", "--pending"]).as_array().unwrap().len(), 1);
    assert!(s.json(&["orchestrator", "list"]).as_array().unwrap().is_empty());
    // the owner starts it: a script cannot; the owner's dialog shows the claim and what the session gets
    let args = ["--json", "--actor", "user", "challenges", "approve", &id, "--no-terminal"];
    assert_eq!(s.detached(&["--json", "--actor", "script", "challenges", "approve", &id, "--no-terminal"]).status.code(), Some(5));
    let a = s.board().get_advisory(&id).unwrap();
    assert_eq!(a.claim, "latency is below 10 ms");
    assert_eq!(a.status, agentboard_core::model::AdvisoryStatus::Requested, "nothing started yet");
    assert!(s.detached(&args).status.success());
    let cd = d.join("data/challenges").join(&id);
    assert!(s.wait_file(&cd.join("output/diag-done"), 40), "{:?}", s.json(&["challenges", "show", &id]));
    let read = |f: &str| std::fs::read_to_string(cd.join("output").join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
    assert_eq!(read("transcript-found.txt").trim(), "", "the author's transcript is nowhere inside the Challenge cage");
    assert!(read("claim-seen.md").contains("latency is below 10 ms"));
    let listing = read("pack-listing.txt");
    for f in ["claim.md", "task.md", "INDEX.md", "runs.md", "evidence.md"] {
        assert!(listing.contains(f), "{f} in {listing}");
    }
    assert!(listing.contains("b-aaaaaaaaa1.json"), "the report that makes the claim is in the pack: {listing}");
    assert!(read("evidence-listing.txt").contains("trace.csv"), "the artifacts are the primary evidence");
    assert_eq!(read("evidence-write.txt").trim(), "read-only");
    assert_eq!(read("bridge.txt").trim(), "none", "a Challenge has no board bridge");
    let env = read("env.txt");
    assert!(env.lines().any(|l| l == "AGENTBOARD_ROLE=challenge") && !env.contains("AGENTBOARD_BRIDGE"));
    // the answer becomes a draft note on the task, labelled as agent output, not a verdict
    let mut note = Value::Null;
    for _ in 0..40 {
        let t = s.json(&["task", "show", &task]);
        if let Some(n) = t["notes"].as_array().and_then(|a| a.first()) {
            note = n.clone();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    assert!(!note.is_null(), "no note appeared");
    assert!(note["label"].as_str().unwrap().starts_with("AGENT OUTPUT - Challenge") && note["label"].as_str().unwrap().contains("Not a verdict"), "{note}");
    assert!(note["body"].as_str().unwrap().contains("42 ms") && note["body"].as_str().unwrap().contains("rerun with the logger disabled") && note["body"].as_str().unwrap().contains("latency is below 10 ms"));
    assert_eq!(note["kind"], "challenge_draft");
    let text = String::from_utf8_lossy(&s.detached(&["--actor", "script", "task", "show", &task]).stdout).to_string();
    assert!(text.contains("AGENT OUTPUT - Challenge") && text.contains("Strongest counter-observation"), "{text}");
    // the task itself is untouched by it: no verdict, no status change
    assert_eq!(s.json(&["task", "show", &task])["task"]["status"], "backlog");
    // the owner's own call: `agentboard challenge <task> "<claim>"`
    let own = ["--json", "--actor", "user", "challenge", &task, "the plot shows a trend", "--no-terminal"];
    let own_script = ["--json", "--actor", "script", "challenge", &task, "the plot shows a trend", "--no-terminal"];
    assert_eq!(s.detached(&own_script).status.code(), Some(5), "another actor cannot start a Challenge");
    let all = s.json(&["challenges", "list"]);
    let mine = all.as_array().unwrap().iter().find(|c| c["claim"] == "the plot shows a trend").expect("the request is recorded");
    assert_eq!(mine["status"], "requested", "it waits for the owner: {mine}");
    assert!(s.detached(&own).status.success(), "the owner's own call starts one");
}

/// "Discuss with orchestrator": `orchestrator open --task` names the task in the opening message of a
/// fresh session; a task of another project is refused.
#[test]
fn opening_the_orchestrator_for_a_task_names_that_task_in_its_opening_message() {
    let s = Scratch::new("orchfocus", "");
    let d = s.path().to_path_buf();
    standin_omp(&d.join("bin/omp"), "cp /agentboard/in/opening.md /agentboard/out/opening-seen.md\nexec sleep 300\n");
    s.use_omp(&d.join("bin/omp"), "");
    let project = s.create(&["project", "create", "Focus"])["id"].as_str().unwrap().to_owned();
    let other = s.create(&["project", "create", "Other"])["id"].as_str().unwrap().to_owned();
    let task = s.create(&["task", "create", &project, "The sensor idea"])["id"].as_str().unwrap().to_owned();
    let foreign = s.create(&["task", "create", &other, "Not here"])["id"].as_str().unwrap().to_owned();
    let refused = s.detached(&["--json", "--actor", "user", "orchestrator", "open", &project, "--task", &foreign, "--no-terminal"]);
    assert!(!refused.status.success(), "a task of another project must be refused");
    assert!(s.json(&["orchestrator", "list"]).as_array().unwrap().is_empty());
    let out = s.detached(&["--json", "--actor", "user", "orchestrator", "open", &project, "--task", &task, "--no-terminal"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let seen = d.join("data/orchestrators").join(&project).join("output/opening-seen.md");
    assert!(s.wait_file(&seen, 40), "opening message not seen");
    let text = std::fs::read_to_string(seen).unwrap();
    assert!(text.contains(&task) && text.contains("The sensor idea") && text.contains("Focus on this task first"), "{text}");
    assert!(!text.contains(&foreign));
}
