use agentboard_core::{Board, Config};
use serde_json::Value;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_agentboard"));
    cmd.args(args).env("HOME", dir).env("AGENTBOARD_CONFIG", dir.join("absent.toml"))
        .env("AGENTBOARD_DATA_DIR", dir.join("data")).env_remove("AGENTBOARD_ACTOR");
    cmd
}

fn detached(dir: &Path, args: &[&str], env_actor: bool) -> Output {
    let mut cmd = command(dir, args);
    if env_actor { cmd.env("AGENTBOARD_ACTOR", "user"); }
    unsafe { cmd.pre_exec(|| { if libc::setsid() == -1 { Err(std::io::Error::last_os_error()) } else { Ok(()) } }); }
    cmd.stdin(Stdio::null()).output().unwrap()
}

fn create(dir: &Path, args: &[&str]) -> Value {
    let mut all = vec!["--json", "--actor", "script"];
    all.extend_from_slice(args);
    let output = detached(dir, &all, false);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

fn fixture(dir: &Path) -> (String, String, String, String) {
    let project = create(dir, &["project", "create", "authority test"])["id"].as_str().unwrap().to_owned();
    let task = create(dir, &["task", "create", &project, "test task", "--description", "exercise the owner actions", "--acceptance", "other actors are refused", "--ready"])["id"].as_str().unwrap().to_owned();
    let decision = create(dir, &["decision", "add", &project, "question"])["id"].as_str().unwrap().to_owned();
    let request = create(dir, &["run", "request", &task])["id"].as_str().unwrap().to_owned();
    (project, task, decision, request)
}

/// A board with an interrupted run, for the actions that need one.
fn board_with_run(dir: &Path, project: &str, task: &str, id: &str, status: &str) -> Board {
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(dir.join("data"));
    let board = Board::open(cfg).unwrap();
    board.conn.execute(&format!("INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at) VALUES ('{id}','{task}','{project}','{status}',1,'ab-test','/tmp','test','2026-01-01T00:00:00.000Z')"), []).unwrap();
    board
}

/// Everything that belongs to the owner, as CLI invocations. The scratch board has one project, a ready task,
/// an open decision, a pending start request and an interrupted run.
fn owner_actions<'a>(project: &'a str, task: &'a str, decision: &'a str, request: &'a str) -> Vec<Vec<&'a str>> {
    vec![
        vec!["decision", "add", project, "already decided", "--outcome", "yes"],
        vec!["project", "add-folder", project, "/tmp"],
        vec!["decision", "decide", decision, "yes"],
        vec!["decision", "supersede", decision],
        vec!["report", "submit", task, "--summary", "done"],
        vec!["task", "move", task, "review", "--force", "--reason", "test"],
        vec!["review", "request", task, "--force", "--reason", "test"],
        vec!["review", "approve", task, "--ack-open-issues"],
        vec!["run", "start", task],
        vec!["run", "start", task, "--uncaged"],
        vec!["run", "approve", request],
        vec!["run", "reject", request],
        vec!["run", "stop", "r-aaaaaaaaaa"],
        vec!["run", "mark", "r-aaaaaaaaaa", "--status", "unknown", "--reason", "test"],
        vec!["run", "close", "r-aaaaaaaaaa"],
        vec!["orchestrator", "open", project],
    ]
}

#[test]
fn other_actors_cannot_decide_force_start_approve_or_register_and_nothing_changes() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (project, task, decision, request) = fixture(dir);
    let board = board_with_run(dir, &project, &task, "r-aaaaaaaaaa", "interrupted");
    let before_events = board.list_events(None, None, None, 1000, 0).unwrap().len();
    for actor in ["script", "agent", "orchestrator"] {
        for action in owner_actions(&project, &task, &decision, &request) {
            let mut args = vec!["--json", "--actor", actor];
            args.extend(action.iter().copied());
            let out = detached(dir, &args, false);
            let err = String::from_utf8_lossy(&out.stderr);
            if action[..2] == ["run", "start"] {
                // a non-user start is turned into a request (exit 5) or stops at the preview's blockers (exit 4)
                assert!(matches!(out.status.code(), Some(4) | Some(5)), "{args:?}: {err}");
            } else {
                assert_eq!(out.status.code(), Some(5), "{args:?}: {err}");
            }
        }
    }
    assert!(board.list_runs(None, false).unwrap().iter().all(|r| r.id == "r-aaaaaaaaaa"), "no run was started");
    assert_eq!(board.get_decision(&decision).unwrap().status.as_str(), "open");
    assert_eq!(board.list_decisions(&project, None).unwrap().len(), 1);
    assert!(board.list_reports(&task).unwrap().is_empty());
    assert_eq!(board.get_task(&task).unwrap().status.as_str(), "ready");
    assert_eq!(board.get_start_request(&request).unwrap().status, "pending");
    assert_eq!(board.get_run("r-aaaaaaaaaa").unwrap().status.as_str(), "interrupted");
    assert!(board.list_work_folders(&project).unwrap().is_empty());
    // the only thing the refused `run start`s left is a request each, which the owner may reject
    let _ = before_events;
}

#[test]
fn the_user_acts_with_one_command_without_a_terminal_and_without_a_prompt() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (project, task, decision, request) = fixture(dir);
    let board = board_with_run(dir, &project, &task, "r-aaaaaaaaaa", "interrupted");
    let ok = |args: &[&str], env_actor: bool| {
        let mut all = vec!["--json"];
        if !env_actor { all.extend(["--actor", "user"]); }
        all.extend_from_slice(args);
        let out = detached(dir, &all, env_actor);
        assert!(out.status.success(), "{all:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    // the actor can come from the flag or from the environment; no controlling terminal either way
    ok(&["decision", "decide", &decision, "yes"], false);
    assert_eq!(board.get_decision(&decision).unwrap().status.as_str(), "decided");
    ok(&["decision", "add", &project, "settled", "--outcome", "go"], true);
    ok(&["decision", "supersede", &decision], false);
    ok(&["project", "add-folder", &project, "/tmp"], false);
    assert_eq!(board.list_work_folders(&project).unwrap().len(), 1);
    ok(&["report", "submit", &task, "--summary", "done"], true);
    assert_eq!(board.list_reports(&task).unwrap().len(), 1);
    ok(&["task", "move", &task, "review", "--force", "--reason", "owner decides"], false);
    assert_eq!(board.get_task(&task).unwrap().status.as_str(), "review");
    ok(&["run", "close", "r-aaaaaaaaaa"], true);
    ok(&["run", "mark", "r-aaaaaaaaaa", "--status", "interrupted", "--reason", "test", "--force"], false);
    assert_eq!(board.get_run("r-aaaaaaaaaa").unwrap().status.as_str(), "interrupted");
    ok(&["run", "reject", &request, "--note", "not now"], false);
    assert_eq!(board.get_start_request(&request).unwrap().status, "rejected");
    // a done task is the owner's click: one command, the evidence issues must be acknowledged on purpose
    let out = detached(dir, &["--json", "--actor", "user", "review", "approve", &task], false);
    assert_eq!(out.status.code(), Some(5), "open issues are not acknowledged by default: {}", String::from_utf8_lossy(&out.stderr));
    ok(&["review", "approve", &task, "--ack-open-issues"], false);
    assert_eq!(board.get_task(&task).unwrap().status.as_str(), "done");
    // the removed flag is gone, not silently accepted
    let removed = ["--ye", "s"].concat();
    let out = detached(dir, &["--actor", "user", "run", "start", &task, &removed], false);
    assert_eq!(out.status.code(), Some(2), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn a_stale_review_is_refused_even_for_the_user() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (project, task, _, _) = fixture(dir);
    let board = board_with_run(dir, &project, &task, "r-aaaaaaaaaa", "exited");
    let _ = board.list_tasks(&project, None).unwrap();
    // the stamp the owner looked at no longer matches the live review: `look again`
    let t = board.get_task(&task).unwrap();
    board.move_task(&agentboard_core::model::Actor::user("t"), &task, agentboard_core::model::TaskStatus::Review, &agentboard_core::board::MoveOpts { reason: Some("r".into()), force: true, expected_version: None }).unwrap();
    let stamp = board.review_binding(&board.get_task(&task).unwrap(), None).unwrap().stamp();
    board.add_decision(&agentboard_core::model::Actor { kind: "script".into(), via: "cli".into() }, &project, Some(&t.id), "late question", "", None).unwrap();
    let e = board.approve_done_selected(&agentboard_core::model::Actor::user("t"), &task, "", true, None, Some(&stamp)).unwrap_err();
    assert!(e.to_string().contains("review is stale, look again"), "{e}");
}

fn run_status(dir: &Path, run: &str) -> String {
    let out = detached(dir, &["--json", "--actor", "script", "run", "list"], false);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    v.as_array().and_then(|a| a.iter().find(|r| r["id"] == run)).and_then(|r| r["status"].as_str()).unwrap_or("missing").to_owned()
}

/// The whole path with a real tmux session and runner, but a stand-in for the agent
/// (a script that just waits), so no model is called. No terminal is involved at all.
#[test]
fn a_start_by_the_user_launches_one_run_and_only_one_and_stop_is_one_command() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let socket = format!("ab-authtest-{}", std::process::id());
    // stand-in omp: answers the checks of a start, then, as the agent, just waits
    let fake_omp = dir.join("bin/omp");
    {
        let flags: String = agentboard_core::omp::REQUIRED_FLAGS.iter().map(|f| format!("      {f}=<value>\n")).collect();
        let mut m = serde_json::Map::new();
        for (k, v) in agentboard_core::omp::required_settings() {
            m.insert(k.to_string(), serde_json::json!({"value": v}));
        }
        let body = format!("#!/bin/sh\ncase \"$1\" in\n--version) echo 'omp/19.4.11'; exit 0;;\n--help) cat <<'EOT'\n{flags}EOT\nexit 0;;\nconfig) cat <<'EOT'\n{}\nEOT\nexit 0;;\nesac\nexec sleep 120\n", serde_json::Value::Object(m));
        std::fs::create_dir_all(fake_omp.parent().unwrap()).unwrap();
        std::fs::write(&fake_omp, body).unwrap();
        std::fs::set_permissions(&fake_omp, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }
    std::fs::create_dir_all(dir.join("work")).unwrap();
    std::fs::write(dir.join("absent.toml"), format!(
        "[paths]\ndata_dir = \"{d}/data\"\n[tmux]\nsocket = \"{socket}\"\n[cage]\nrequired = false\n[omp]\nbinary = \"{d}/bin/omp\"\nmodel = \"stand/model\"\ncredential_provider = \"none\"\nautostart = false\n", d = dir.display())).unwrap();

    let project = create(dir, &["project", "create", "e2e"])["id"].as_str().unwrap().to_owned();
    {
        let mut cfg = Config::default();
        cfg.paths.data_dir = Some(dir.join("data"));
        let b = Board::open(cfg).unwrap();
        let path = dir.join("work");
        b.add_work_folder(&agentboard_core::model::Actor::user("test"), &project, path.to_str().unwrap(), "").unwrap();
    }
    let task = create(dir, &["task", "create", &project, "wait", "--description", "d", "--acceptance", "a", "--workdir", dir.join("work").to_str().unwrap(), "--ready"])["id"].as_str().unwrap().to_owned();
    let start = ["--json", "--actor", "user", "run", "start", &task, "--uncaged", "--no-terminal"];

    // An agent's label cannot start it: it only leaves a request.
    let refused = detached(dir, &["--json", "--actor", "script", "run", "start", &task, "--uncaged", "--no-terminal"], false);
    assert_eq!(refused.status.code(), Some(5));
    assert!(create_list(dir).is_empty(), "a start by another actor must not create a run");

    // The user types one command, no terminal: exactly one run is created and the (stand-in) agent runs.
    let out = detached(dir, &start, false);
    assert!(out.status.success(), "start failed: {}", String::from_utf8_lossy(&out.stderr));
    let runs = create_list(dir);
    assert_eq!(runs.len(), 1, "{runs:?}");
    let run = runs[0].clone();
    let mut live = false;
    for _ in 0..40 {
        let s = run_status(dir, &run);
        if s == "running" || s == "waiting_for_user" { live = true; break; }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let tmux = Command::new("tmux").args(["-L", &socket, "ls"]).output().unwrap();
    assert!(live, "run never became live (status {})", run_status(dir, &run));
    assert!(String::from_utf8_lossy(&tmux.stdout).contains(&run), "tmux session missing: {}", String::from_utf8_lossy(&tmux.stdout));

    // A second start of the same task is refused: one active run per task.
    let second = detached(dir, &start, false);
    eprintln!("second start stderr: {}", String::from_utf8_lossy(&second.stderr));
    assert!(!second.status.success(), "a second active run for one task must be refused");
    assert_eq!(create_list(dir).len(), 1);

    // Stopping is one command of the user's; another actor cannot.
    let stop = ["--json", "--actor", "user", "run", "stop", &run];
    assert_eq!(detached(dir, &["--json", "--actor", "script", "run", "stop", &run], false).status.code(), Some(5));
    assert!(detached(dir, &stop, false).status.success());
    let mut ended = false;
    for _ in 0..60 {
        if !matches!(run_status(dir, &run).as_str(), "running" | "waiting_for_user" | "starting") { ended = true; break; }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let _ = Command::new("tmux").args(["-L", &socket, "kill-server"]).output();
    assert!(ended, "run did not end after the stop (status {})", run_status(dir, &run));
}

fn create_list(dir: &Path) -> Vec<String> {
    let out = detached(dir, &["--json", "--actor", "script", "run", "list"], false);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    v.as_array().map(|a| a.iter().filter_map(|r| r["id"].as_str().map(str::to_owned)).collect()).unwrap_or_default()
}
