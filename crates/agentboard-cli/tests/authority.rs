use agentboard_core::{Board, Config};
use serde_json::Value;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};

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
    let task = create(dir, &["task", "create", &project, "test task", "--description", "exercise confirmation", "--acceptance", "confirmation is required", "--ready"])["id"].as_str().unwrap().to_owned();
    let decision = create(dir, &["decision", "add", &project, "question"])["id"].as_str().unwrap().to_owned();
    let request = create(dir, &["run", "request", &task])["id"].as_str().unwrap().to_owned();
    (project, task, decision, request)
}

#[test]
fn no_controlling_terminal_cannot_authorize_actions() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (project, task, decision, request) = fixture(dir);
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(dir.join("data"));
    let board = Board::open(cfg).unwrap();
    board.conn.execute(&format!("INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at) VALUES ('r-aaaaaaaaaa','{task}','{project}','interrupted',1,'ab-test','/tmp','test','2026-01-01T00:00:00.000Z')"), []).unwrap();
    let actions: Vec<Vec<&str>> = vec![
        vec!["decision", "add", &project, "already decided", "--outcome", "yes"],
        vec!["project", "add-folder", &project, "/tmp"],
        vec!["project", "add-repo", &project, "/tmp"],
        vec!["decision", "decide", &decision, "yes"],
        vec!["decision", "supersede", &decision],
        vec!["report", "submit", &task, "--summary", "done"],
        vec!["task", "move", &task, "review", "--force", "--reason", "test"],
        vec!["review", "request", &task, "--force", "--reason", "test"],
        vec!["review", "approve", &task, "--ack-open-issues"],
        vec!["run", "start", &task],
        vec!["run", "start", &task, "--uncaged"],
        vec!["run", "start", &task, "--yes"],
        vec!["run", "approve", &request],
        vec!["run", "approve", &request, "--yes"],
        vec!["run", "reject", &request],
        vec!["run", "stop", "r-aaaaaaaaaa"],
        vec!["run", "mark", "r-aaaaaaaaaa", "--status", "unknown", "--reason", "test"],
        vec!["run", "close", "r-aaaaaaaaaa"],
    ];
    for action in actions {
        for env_actor in [false, true] {
            let mut args = vec!["--json"];
            if !env_actor { args.extend(["--actor", "user"]); }
            args.extend(action.iter().copied());
            let out = detached(dir, &args, env_actor);
            let err = String::from_utf8_lossy(&out.stderr);
            assert_eq!(out.status.code(), Some(5), "{args:?}: {err}");
            assert!(err.contains("human confirmation"), "{args:?}: {err}");
        }
    }
    assert_eq!(board.get_decision(&decision).unwrap().status.as_str(), "open");
    assert_eq!(board.list_decisions(&project, None).unwrap().len(), 1);
    assert!(board.list_reports(&task).unwrap().is_empty());
    assert_eq!(board.get_task(&task).unwrap().status.as_str(), "ready");
    assert_eq!(board.get_start_request(&request).unwrap().status, "pending");
    assert_eq!(board.get_run("r-aaaaaaaaaa").unwrap().status.as_str(), "interrupted");
}

fn pty_command(dir: &Path, args: &[&str], word: &str) -> (Child, File) {
    let (mut master, mut slave) = (-1, -1);
    assert_eq!(unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) }, 0);
    let mut master = unsafe { File::from_raw_fd(master) };
    let slave = unsafe { File::from_raw_fd(slave) };
    let fd = slave.as_raw_fd();
    let mut cmd = command(dir, args);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    unsafe { cmd.pre_exec(move || {
        if libc::setsid() == -1 || libc::ioctl(fd, libc::TIOCSCTTY as _, 0) == -1 { return Err(std::io::Error::last_os_error()); }
        Ok(())
    }); }
    let child = cmd.spawn().unwrap();
    drop(slave);
    let expected = format!("Type {word} to confirm: ");
    let mut output = Vec::new();
    while !output.ends_with(expected.as_bytes()) {
        let mut poll = libc::pollfd { fd: master.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        assert_eq!(unsafe { libc::poll(&mut poll, 1, 5000) }, 1, "confirmation prompt missing: {}", String::from_utf8_lossy(&output));
        let mut byte = [0];
        master.read_exact(&mut byte).unwrap();
        output.push(byte[0]);
    }
    // The prompt is a short summary, not a dump of the board state.
    assert!(output.len() < 800 && !output.contains(&b'{'), "prompt too long or raw JSON: {}", String::from_utf8_lossy(&output));
    (child, master)
}

#[test]
fn tty_confirmation_is_required_and_stale_preview_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (_, _, decision, _) = fixture(dir);
    let args = ["--json", "--actor", "user", "decision", "decide", &decision, "approved"];
    let (first, mut first_tty) = pty_command(dir, &args, "y");
    let (second, mut second_tty) = pty_command(dir, &args, "y");
    writeln!(first_tty, "y").unwrap();
    let first = first.wait_with_output().unwrap();
    assert!(first.status.success(), "{}", String::from_utf8_lossy(&first.stderr));
    writeln!(second_tty, "y").unwrap();
    let second = second.wait_with_output().unwrap();
    assert_eq!(second.status.code(), Some(5), "{}", String::from_utf8_lossy(&second.stderr));
    assert!(String::from_utf8_lossy(&second.stderr).contains("stale"));
}

#[test]
fn tty_confirmation_rejects_changed_task_version() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let (_, task, _, _) = fixture(dir);
    let args = ["--json", "--actor", "user", "task", "move", &task, "review", "--force", "--reason", "test"];
    let (child, mut tty) = pty_command(dir, &args, "y");
    create(dir, &["task", "update", &task, "--description", "changed after preview"]);
    writeln!(tty, "y").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(5), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8_lossy(&output.stderr).contains("stale"));
}

fn run_status(dir: &Path, run: &str) -> String {
    let out = detached(dir, &["--json", "--actor", "script", "run", "list"], false);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    v.as_array().and_then(|a| a.iter().find(|r| r["id"] == run)).and_then(|r| r["status"].as_str()).unwrap_or("missing").to_owned()
}

/// The whole path with a real tmux session and runner, but a stand-in for the agent
/// (a script that just waits), so no model is called. The "human" is the PTY side of the test.
#[test]
fn a_confirmed_start_launches_one_run_and_only_one_and_stop_needs_confirmation() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let socket = format!("ab-authtest-{}", std::process::id());
    let fake_pi = dir.join("release/node_modules/.bin/pi");
    std::fs::create_dir_all(fake_pi.parent().unwrap()).unwrap();
    std::fs::write(&fake_pi, "#!/bin/sh\nexec sleep 120\n").unwrap();
    std::fs::set_permissions(&fake_pi, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(dir.join("node/bin")).unwrap();
    std::fs::write(dir.join("node/bin/node"), "").unwrap();
    std::fs::create_dir_all(dir.join("work")).unwrap();
    std::fs::write(dir.join("absent.toml"), format!(
        "[paths]\ndata_dir = \"{d}/data\"\n[tmux]\nsocket = \"{socket}\"\n[cage]\nrequired = false\n[pi]\nagent_dir = \"{d}/agent\"\nrelease_dir = \"{d}/release\"\nnode_dir = \"{d}/node\"\nautostart = false\n", d = dir.display())).unwrap();

    let project = create(dir, &["project", "create", "e2e"])["id"].as_str().unwrap().to_owned();
    {
        let mut cfg = Config::default();
        cfg.paths.data_dir = Some(dir.join("data"));
        let b = Board::open(cfg).unwrap();
        let path = dir.join("work");
        let c = b.confirmation_preview("project.register_folder", &project, serde_json::json!({"path": path.to_str().unwrap(), "label": ""})).unwrap().confirm_gui();
        b.add_work_folder(&agentboard_core::model::Actor::user("test"), &project, path.to_str().unwrap(), "", Some(c)).unwrap();
    }
    let task = create(dir, &["task", "create", &project, "wait", "--description", "d", "--acceptance", "a", "--workdir", dir.join("work").to_str().unwrap(), "--ready"])["id"].as_str().unwrap().to_owned();
    let start = ["--json", "--actor", "user", "run", "start", &task, "--uncaged", "--no-terminal"];

    // Without a human nothing starts.
    let refused = detached(dir, &start, true);
    assert!(!refused.status.success());
    assert!(create_list(dir).is_empty(), "a start without a terminal must not create a run");

    // A human types the word: exactly one run is created and the (stand-in) agent runs.
    let (child, mut tty) = pty_command(dir, &start, "UNCAGED");
    writeln!(tty, "UNCAGED").unwrap();
    let out = child.wait_with_output().unwrap();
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

    // A second start of the same task is refused even with a valid human confirmation.
    let (second, mut tty2) = pty_command(dir, &start, "UNCAGED");
    writeln!(tty2, "UNCAGED").unwrap();
    let second = second.wait_with_output().unwrap();
    eprintln!("second start stderr: {}", String::from_utf8_lossy(&second.stderr));
    assert!(!second.status.success(), "a second active run for one task must be refused");
    assert_eq!(create_list(dir).len(), 1);

    // Stopping needs a human too.
    let stop = ["--json", "--actor", "user", "run", "stop", &run];
    assert!(!detached(dir, &stop, true).status.success());
    let (stopper, mut tty3) = pty_command(dir, &stop, "y");
    writeln!(tty3, "y").unwrap();
    assert!(stopper.wait_with_output().unwrap().status.success());
    let mut ended = false;
    for _ in 0..60 {
        if !matches!(run_status(dir, &run).as_str(), "running" | "waiting_for_user" | "starting") { ended = true; break; }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let _ = Command::new("tmux").args(["-L", &socket, "kill-server"]).output();
    assert!(ended, "run did not end after the confirmed stop (status {})", run_status(dir, &run));
}

fn create_list(dir: &Path) -> Vec<String> {
    let out = detached(dir, &["--json", "--actor", "script", "run", "list"], false);
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    v.as_array().map(|a| a.iter().filter_map(|r| r["id"].as_str().map(str::to_owned)).collect()).unwrap_or_default()
}
