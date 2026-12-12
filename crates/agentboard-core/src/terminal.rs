//! Opening a terminal window attached to a run's tmux session, and (best
//! effort) focusing an already open one under bspwm.
//!
//! Focusing is only reported as `Focused` when `bspc` confirms that the window
//! is focused afterwards; otherwise a new terminal is opened (re-attach).

use crate::config::Config;
use crate::error::{AbError, AbResult};
use crate::model::Run;
use crate::tmux;
use crate::util::one_line;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "result", content = "detail", rename_all = "snake_case")]
pub enum OpenOutcome {
    /// An existing terminal window of this run was focused (verified with bspc).
    Focused(String),
    /// A new terminal window was started and attached to the session.
    Opened(String),
}

pub fn window_instance(run_id: &str) -> String {
    format!("ab-{run_id}")
}

fn cmd_output(prog: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(prog).args(args).output().ok()?;
    if o.status.success() {
        Some(String::from_utf8_lossy(&o.stdout).to_string())
    } else {
        None
    }
}

/// Find a window whose WM_CLASS instance equals `instance` (bspwm node id).
pub fn find_window(instance: &str) -> Option<String> {
    let ids = cmd_output("bspc", &["query", "-N", "-n", ".window"])?;
    for id in ids.split_whitespace() {
        if let Some(xp) = cmd_output("xprop", &["-id", id, "WM_CLASS"]) {
            // WM_CLASS(STRING) = "instance", "Class" (odd indexes after splitting on quotes).
            // Match either position: emulators differ in how they map their class flag.
            let quoted: Vec<&str> = xp.split('"').collect();
            if (quoted.len() >= 2 && quoted[1] == instance) || (quoted.len() >= 4 && quoted[3] == instance) {
                return Some(id.to_string());
            }
        }
    }
    None
}

fn try_focus(instance: &str) -> Option<String> {
    let id = find_window(instance)?;
    let st = Command::new("bspc").args(["node", &id, "-f"]).stdout(Stdio::null()).stderr(Stdio::null()).status().ok()?;
    if !st.success() {
        return None;
    }
    let focused = cmd_output("bspc", &["query", "-N", "-n", "focused"])?;
    if focused.trim() == id {
        Some(id)
    } else {
        None
    }
}

pub fn open(cfg: &Config, run: &Run, title: &str) -> AbResult<OpenOutcome> {
    open_session(cfg, &run.id, &tmux::session_name(&run.id)?, title)
}

/// Open or focus a terminal for the tmux session `name`; `id` names the window (WM_CLASS instance `ab-<id>`).
pub fn open_session(cfg: &Config, id: &str, name: &str, title: &str) -> AbResult<OpenOutcome> {
    let name = name.to_string();
    if !tmux::has_session(cfg, &name) {
        return Err(AbError::NotFound(format!(
            "tmux session {name} does not exist anymore (it ended, tmux was restarted, or the machine rebooted). AgentBoard does not resume runs automatically; look at the run's reports and worktree instead."
        )));
    }
    let instance = window_instance(id);
    if cfg.terminal.focus_existing_with_bspc {
        if let Some(id) = try_focus(&instance) {
            return Ok(OpenOutcome::Focused(format!("window {id}")));
        }
    }
    let term = &cfg.terminal.command;
    if term.is_empty() {
        return Err(AbError::Invalid("terminal.command is empty in the configuration".into()));
    }
    let title = one_line(&format!("AgentBoard · {}", crate::util::clip(title, 60)));
    let expand = |s: &String| s.replace("{instance}", &instance).replace("{class}", "AgentBoardRun").replace("{title}", &title);
    let mut c = Command::new(expand(&term[0]));
    c.args(term[1..].iter().map(expand));
    c.args(tmux::attach_argv(cfg, &name));
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // New session: the terminal must survive the GUI/CLI process that spawned it.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let child = c.spawn().map_err(|e| AbError::Environment(format!("cannot start terminal '{}': {e}", term[0])))?;
    // Detach: reap in background so no zombie remains while the GUI lives.
    std::thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
    });
    Ok(OpenOutcome::Opened(format!("{} attached to {name}", term[0])))
}

/// Start a terminal window running `argv` (no shell). Used for Hermes planning sessions.
pub fn spawn_in_terminal(cfg: &Config, instance: &str, title: &str, argv: &[String], env: &[(String, String)]) -> AbResult<()> {
    let term = &cfg.terminal.command;
    if term.is_empty() {
        return Err(AbError::Invalid("terminal.command is empty in the configuration".into()));
    }
    let title = one_line(title);
    let expand = |s: &String| s.replace("{instance}", instance).replace("{class}", "AgentBoardHermes").replace("{title}", &title);
    let mut c = Command::new(expand(&term[0]));
    c.args(term[1..].iter().map(expand));
    c.args(argv);
    for (k, v) in env {
        c.env(k, v);
    }
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let child = c.spawn().map_err(|e| AbError::Environment(format!("cannot start terminal '{}': {e}", term[0])))?;
    std::thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
    });
    Ok(())
}
