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
    omp_checks(cfg, &mut v);
    device_check(cfg, &mut v);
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

/// omp is optional while Pi is the default; once omp is the default (or the binary exists) the checks count.
fn omp_checks(cfg: &Config, v: &mut Vec<Check>) {
    use crate::omp;
    let needed = cfg.run.harness == "omp";
    let bad = if needed { "fail" } else { "warn" };
    let (id, missing) = match omp::identity(cfg) {
        Ok(x) => x,
        Err(e) => {
            v.push(c("omp", bad, format!("{e} (needed only for runs with --harness omp)")));
            return;
        }
    };
    v.push(c("omp", "ok", format!("{} at {} (found, `--version` printed inside a bwrap test cage)", id.short(), id.path)));
    if !id.version.contains(omp::TESTED_VERSION) {
        v.push(c("omp version", "warn", format!("{} was not tested with this AgentBoard (tested: {}); repeat the functional tests before relying on it", id.version, omp::TESTED_VERSION)));
    }
    if !missing.is_empty() {
        v.push(c("omp flags", "fail", format!("this omp lacks flags AgentBoard needs: {}; runs with omp are refused", missing.join(", "))));
        return;
    }
    v.push(c("omp flags", "ok", format!("all {} required flags are listed by `omp --help`", omp::REQUIRED_FLAGS.len())));
    let tmp = std::env::temp_dir().join(format!("agentboard-doctor-agent-{}", std::process::id()));
    let settings = std::fs::create_dir_all(&tmp)
        .map_err(|e| e.to_string())
        .and_then(|_| crate::util::write_atomic(&tmp.join("config.yml"), omp::render_config_yml().as_bytes()).map_err(|e| e.to_string()))
        .and_then(|_| omp::list_global_settings(cfg, std::path::Path::new(&id.path), &tmp))
        .and_then(|text| omp::verify_settings(&text).map_err(|bad| bad.join("; ")));
    let _ = std::fs::remove_dir_all(&tmp);
    match settings {
        Ok(()) => v.push(c("omp settings", "ok", format!("all {} pinned settings are recognised and applied", omp::required_settings().len()))),
        Err(e) => v.push(c("omp settings", "fail", e)),
    }
    let ext = std::env::temp_dir().join(format!("agentboard-doctor-ext-{}.ts", std::process::id()));
    let probe = crate::util::write_atomic(&ext, omp::extension_source()).map_err(|e| e.to_string()).and_then(|_| omp::probe_extension(cfg, std::path::Path::new(&id.path), &ext));
    let _ = std::fs::remove_file(&ext);
    match probe {
        Ok(p) if p.report_tool && p.task_tool => v.push(c("omp extension", "ok", "omp started in a cage without network or login, loaded the AgentBoard extension, `agentboard_report` is registered and the sub-agent tool `task` is enabled")),
        Ok(p) => v.push(c("omp extension", "fail", format!("extension loaded but agentboard_report registered: {}, task tool enabled: {}", p.report_tool, p.task_tool))),
        Err(e) => v.push(c("omp extension", "fail", e)),
    }
    match &cfg.omp.model {
        None => v.push(c("omp model", "warn", "[omp] model is not set; choose a model in the start dialog or set it in the configuration")),
        Some(m) => {
            let login = match omp::credential_plan(cfg, m) {
                Ok(Some((p, e))) => format!("login of provider {p} is handed over per run via {e}"),
                Ok(None) => "no login handed over".to_string(),
                Err(e) => format!("login not resolvable: {e}"),
            };
            v.push(c("omp model", "ok", format!("{m}; {login}")));
        }
    }
}

fn device_check(cfg: &Config, v: &mut Vec<Check>) {
    if cfg.cage.devices != "all" {
        v.push(c("devices", "ok", format!("cage.devices = \"{}\": runs get no hardware devices", cfg.cage.devices)));
        return;
    }
    let nodes = crate::devices::scan(std::path::Path::new("/dev"));
    let unusable: Vec<&str> = nodes.iter().filter(|n| !n.accessible).map(|n| n.class.as_str()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let detail = format!("{} (nodes are passed whether or not your user may open them; group membership decides: serial ports need `dialout`, cameras `video`)", crate::devices::summary(&nodes));
    v.push(c("devices", if nodes.iter().any(|n| n.class == "serial" && !n.accessible) && !nodes.iter().any(|n| n.class == "serial" && n.accessible) { "warn" } else { "ok" }, if unusable.is_empty() { detail } else { format!("{detail}; not usable now: {}", unusable.join(", ")) }));
}
