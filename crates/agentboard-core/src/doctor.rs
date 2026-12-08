//! Environment diagnosis. Read-only: reports what is there and what is missing;
//! never changes system settings.

use crate::config::Config;
use crate::util::free_bytes;
use serde::Serialize;
use std::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub name: String,
    /// ok | warn | fail
    pub status: &'static str,
    pub detail: String,
}

fn c(name: &str, status: &'static str, detail: impl Into<String>) -> Check {
    Check { name: name.into(), status, detail: detail.into() }
}

fn out(prog: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(prog).args(args).output().ok()?;
    if o.status.success() {
        Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
    } else {
        None
    }
}

fn sysctl(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

pub fn run_checks(cfg: &Config) -> Vec<Check> {
    let mut v = vec![];
    v.push(c("host", "ok", format!("{} ({})", out("uname", &["-sr"]).unwrap_or_default(), std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown session type".into()))));
    match crate::git::git_available() {
        Some(g) => v.push(c("git", "ok", g)),
        None => v.push(c("git", "fail", "git not found in PATH")),
    }
    match crate::tmux::version(cfg) {
        Some(t) => v.push(c("tmux", "ok", format!("{t} (dedicated server socket '{}')", cfg.tmux.socket))),
        None => v.push(c("tmux", "fail", format!("{} not found; interactive runs need tmux", cfg.tmux.binary))),
    }
    match crate::cage::bwrap_smoke(cfg) {
        Ok(()) => v.push(c("bwrap", "ok", format!("{} can create the sandbox (user namespaces usable)", cfg.cage.bwrap.display()))),
        Err(e) => v.push(c("bwrap", if cfg.cage.required { "fail" } else { "warn" }, e)),
    }
    if let Some(r) = sysctl("/proc/sys/kernel/apparmor_restrict_unprivileged_userns") {
        v.push(c("apparmor userns restriction", "ok", format!("kernel.apparmor_restrict_unprivileged_userns={r} (informational; bwrap smoke test above is what counts)")));
    }
    match sysctl("/proc/sys/dev/tty/legacy_tiocsti") {
        Some(s) if s == "0" => v.push(c("TIOCSTI", "ok", "legacy_tiocsti=0: a process in the cage cannot inject keystrokes into the terminal")),
        Some(s) => v.push(c("TIOCSTI", "warn", format!("legacy_tiocsti={s}: a caged process could inject keystrokes into your terminal; consider `sysctl dev.tty.legacy_tiocsti=0` (not changed by AgentBoard)"))),
        None => v.push(c("TIOCSTI", "warn", "sysctl not readable; terminal injection protection unknown")),
    }
    match cfg.pi_release_dir() {
        Ok(d) => {
            let ver = d.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
            v.push(c("pi", "ok", format!("release {ver} at {}", d.display())));
        }
        Err(e) => v.push(c("pi", "fail", e.to_string())),
    }
    match cfg.pi_node_dir() {
        Ok(d) => v.push(c("node (for pi)", "ok", d.display().to_string())),
        Err(e) => v.push(c("node (for pi)", "fail", e.to_string())),
    }
    let models = cfg.pi.agent_dir.join("models.json");
    v.push(if models.exists() { c("pi provider config", "ok", format!("{} present (mounted read-only into the cage; contains credentials)", models.display())) } else { c("pi provider config", "warn", format!("{} missing; Pi may have no provider configured", models.display())) });
    let term = cfg.terminal.command.first().cloned().unwrap_or_default();
    let term_ok = Command::new(&term).arg("--version").output().map(|o| o.status.success()).unwrap_or(false);
    v.push(if term_ok { c("terminal", "ok", format!("{term}: {}", out(&term, &["--version"]).unwrap_or_default())) } else { c("terminal", "fail", format!("terminal emulator '{term}' not runnable")) });
    let display = std::env::var("DISPLAY").unwrap_or_default();
    v.push(if display.is_empty() { c("display", "warn", "DISPLAY not set; GUI and terminal opening unavailable in this shell") } else { c("display", "ok", format!("DISPLAY={display}")) });
    v.push(if out("bspc", &["query", "-N", "-n", "focused"]).is_some() { c("bspwm (bspc)", "ok", "bspc reachable; focusing existing windows is possible") } else { c("bspwm (bspc)", "warn", "bspc not reachable; terminals are always opened anew") });
    v.push(if out("xprop", &["-root", "_NET_SUPPORTED"]).is_some() { c("xprop", "ok", "available (used to identify windows)") } else { c("xprop", "warn", "xprop missing/unusable; cannot detect already open windows") });
    let data = cfg.data_dir();
    let free = free_bytes(&data).map(|b| b / 1024 / 1024);
    match free {
        Some(mb) if mb < cfg.paths.min_free_mb => v.push(c("disk", "warn", format!("{mb} MB free at {} (below min_free_mb={})", data.display(), cfg.paths.min_free_mb))),
        Some(mb) => v.push(c("disk", "ok", format!("{mb} MB free at {}", data.display()))),
        None => v.push(c("disk", "warn", "cannot determine free space")),
    }
    v.push(c("config", "ok", match &cfg.source {
        Some(p) if p.exists() => format!("{} (loaded)", p.display()),
        Some(p) => format!("{} (not present: defaults in use)", p.display()),
        None => "defaults".into(),
    }));
    v.push(c("database", "ok", cfg.db_path().display().to_string()));
    v
}
