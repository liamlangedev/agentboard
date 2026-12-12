//! Shared helpers of the end-to-end tests: a scratch board with its own data dir and tmux socket, the
//! real `agentboard` binary, and a PTY standing in for the human who types the confirmation.
#![allow(dead_code)]

use serde_json::Value;
use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

pub struct Scratch {
    pub dir: tempfile::TempDir,
    pub socket: String,
}

impl Scratch {
    pub fn new(tag: &str, config_toml: &str) -> Scratch {
        let dir = tempfile::tempdir().unwrap();
        let socket = format!("ab-{tag}-{}", std::process::id());
        let d = dir.path();
        std::fs::create_dir_all(d.join("work")).unwrap();
        std::fs::write(
            d.join("config.toml"),
            format!("[paths]\ndata_dir = \"{dd}/data\"\n[tmux]\nsocket = \"{socket}\"\n{config_toml}", dd = d.display()),
        )
        .unwrap();
        Scratch { dir, socket }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_agentboard"));
        cmd.args(args)
            .env("HOME", self.path())
            .env("AGENTBOARD_CONFIG", self.path().join("config.toml"))
            .env("AGENTBOARD_DATA_DIR", self.path().join("data"))
            .env_remove("AGENTBOARD_ACTOR")
            // a secret of the test process that must never reach a cage
            .env("AB_TEST_CANARY_SECRET", "canary-value-that-must-stay-outside");
        cmd
    }

    /// Run without a controlling terminal (a script, a planner, an agent).
    pub fn detached(&self, args: &[&str]) -> Output {
        let mut cmd = self.command(args);
        unsafe {
            cmd.pre_exec(|| if libc::setsid() == -1 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
        }
        cmd.stdin(Stdio::null()).output().unwrap()
    }

    pub fn create(&self, args: &[&str]) -> Value {
        let mut all = vec!["--json", "--actor", "script"];
        all.extend_from_slice(args);
        let output = self.detached(&all);
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// A ready task without repository that works in `work/`.
    pub fn ready_task(&self) -> String {
        let work = self.path().join("work");
        let project = self.create(&["project", "create", "e2e"])["id"].as_str().unwrap().to_owned();
        self.create(&["project", "add-folder", &project, work.to_str().unwrap()]);
        self.create(&["task", "create", &project, "wait", "--description", "d", "--acceptance", "a", "--workdir", work.to_str().unwrap(), "--ready"])["id"].as_str().unwrap().to_owned()
    }

    pub fn runs(&self) -> Vec<Value> {
        let out = self.detached(&["--json", "--actor", "script", "run", "list"]);
        serde_json::from_slice::<Value>(&out.stdout).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default()
    }

    pub fn run_status(&self, run: &str) -> String {
        self.runs().iter().find(|r| r["id"] == run).and_then(|r| r["status"].as_str()).unwrap_or("missing").to_owned()
    }

    pub fn wait_status(&self, run: &str, ok: &[&str], secs: u64) -> bool {
        for _ in 0..secs * 4 {
            if ok.contains(&self.run_status(run).as_str()) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        false
    }

    pub fn run_dir(&self, run: &str) -> PathBuf {
        self.path().join("data/runs").join(run)
    }

    pub fn wait_file(&self, p: &Path, secs: u64) -> bool {
        for _ in 0..secs * 4 {
            if p.exists() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        false
    }

    pub fn tmux(&self, args: &[&str]) -> Output {
        Command::new("tmux").args(["-L", &self.socket]).args(args).output().unwrap()
    }
}

/// File of a tmux server socket (`tmux -L name`) in tmux's default location.
pub fn socket_path(name: &str) -> PathBuf {
    let uid = unsafe { libc::getuid() };
    PathBuf::from(std::env::var("TMUX_TMPDIR").unwrap_or_else(|_| "/tmp".into())).join(format!("tmux-{uid}")).join(name)
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // the test's tmux server and the socket file it leaves behind
        let _ = Command::new("tmux").args(["-L", &self.socket, "kill-server"]).output();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let _ = std::fs::remove_file(socket_path(&self.socket));
        let _ = std::fs::remove_file(socket_path(&format!("{}-turn", self.socket)));
    }
}

/// Start `args` on a fresh PTY as its controlling terminal and wait for the confirmation prompt
/// `Type <word> to confirm: `. Returns the child, the PTY master (to type the answer) and everything
/// the human would have seen before the prompt.
pub fn pty_command(s: &Scratch, args: &[&str], word: &str) -> (Child, File, String) {
    let (mut master, mut slave) = (-1, -1);
    assert_eq!(unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) }, 0);
    let mut master = unsafe { File::from_raw_fd(master) };
    let slave = unsafe { File::from_raw_fd(slave) };
    let fd = slave.as_raw_fd();
    let mut cmd = s.command(args);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    unsafe {
        cmd.pre_exec(move || {
            if libc::setsid() == -1 || libc::ioctl(fd, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn().unwrap();
    drop(slave);
    let expected = format!("Type {word} to confirm: ");
    let mut output = Vec::new();
    while !output.ends_with(expected.as_bytes()) {
        let mut poll = libc::pollfd { fd: master.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        assert_eq!(unsafe { libc::poll(&mut poll, 1, 30_000) }, 1, "confirmation prompt missing: {}", String::from_utf8_lossy(&output));
        let mut byte = [0];
        master.read_exact(&mut byte).unwrap();
        output.push(byte[0]);
    }
    let text = String::from_utf8_lossy(&output).to_string();
    assert!(!text.contains('{'), "the prompt must be a short summary, not raw JSON: {text}");
    (child, master, text)
}

pub fn make_executable(p: &Path, body: &str) {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

pub fn sha256(p: &Path) -> String {
    agentboard_core::omp::sha256_file(p).unwrap()
}
