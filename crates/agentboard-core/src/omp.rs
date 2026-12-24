//! omp (oh-my-pi) as a worker harness.
//!
//! omp is one self-contained executable. A run uses it from inside the bubblewrap cage:
//! the binary is mounted read-only, HOME is an empty tmpfs and omp's agent directory is a per-run
//! directory holding only the settings AgentBoard writes (no login, no history, no extensions). The
//! provider login is handed over as one short-lived access token in a read-only file, which a tiny
//! launcher reads into the environment of the omp process (never into any command line).
//!
//! Facts below marked "verified" were checked against omp 19.8.6 (see docs/security.md).

use crate::cage;
use crate::config::{home, Config};
use crate::error::{AbError, AbResult};
use crate::util::{now, output_with_timeout, write_atomic};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Where the omp program sits inside the cage.
pub const BIN_INSIDE: &str = "/opt/omp/omp";
/// Per-run omp agent directory (`PI_CODING_AGENT_DIR`): config.yml, its databases and caches.
pub const AGENT_DIR_INSIDE: &str = "/agentboard/omp-agent";
/// AgentBoard's omp extension.
pub const EXT_INSIDE: &str = "/agentboard/ext/agentboard-omp.ts";
/// AgentBoard's extension of the advisory roles (orchestrator, Challenge).
pub const ADVISOR_EXT_INSIDE: &str = "/agentboard/ext/agentboard-advisor.ts";
/// The one login token file (read-only).
pub const CRED_INSIDE: &str = "/agentboard/cred/token";
/// The omp release the functional tests were run against.
pub const TESTED_VERSION: &str = "19.8.6";
/// A handed-over login with less life left than this is refreshed first (a session may last hours).
pub const MIN_TOKEN_LIFE_SECS: i64 = 12 * 3600;
/// Origin omp's startup update check would ask; pointed at a closed local port in runs (belt and braces:
/// `startup.checkUpdate` is off as well).
pub const UPDATE_ORIGIN_DISABLED: &str = "http://127.0.0.1:1";

/// The extension source shipped inside the AgentBoard binary.
pub fn extension_source() -> &'static [u8] {
    include_bytes!("../../../pi-extension/agentboard-omp.ts")
}

/// What was approved: the exact program. The path is canonical (symlinks resolved).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct BinaryIdentity {
    pub path: String,
    pub sha256: String,
    /// First line of `omp --version`, for example `omp/19.8.6`.
    pub version: String,
}

impl BinaryIdentity {
    pub fn short(&self) -> String {
        format!("{} (sha256 {})", self.version, self.sha256.chars().take(12).collect::<String>())
    }
}

/// Everything about the agent of a run that the stored cage plan carries (so the runner and
/// `cage-inspect` never recompute it from a configuration that may have changed since).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentPlan {
    /// "omp"
    pub harness: String,
    pub binary: Option<BinaryIdentity>,
    /// Provider whose login token is handed to the run, and the variable omp reads it from.
    pub credential_provider: Option<String>,
    pub credential_env: Option<String>,
    pub thinking: Option<String>,
}

/// The `omp` flags AgentBoard relies on. omp silently treats a flag it does not know as an extension
/// flag, so each one is looked up in `omp --help` and a missing one refuses the start.
pub const REQUIRED_FLAGS: &[&str] = &[
    "--extension",
    "--no-extensions",
    "--no-context-files",
    "--no-rules",
    "--no-skills",
    "--no-spotlight",
    "--no-judge",
    "--no-title",
    "--append-system-prompt",
    "--session-dir",
    "--model",
    "--thinking",
    "--continue",
];

fn flag_in_help(help: &str, flag: &str) -> bool {
    help.match_indices(flag).any(|(i, _)| {
        let after = help[i + flag.len()..].chars().next();
        let before = help[..i].chars().next_back();
        !after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-') && !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// Required flags that `help` (the output of `omp --help`) does not list.
pub fn missing_flags(help: &str) -> Vec<String> {
    REQUIRED_FLAGS.iter().filter(|f| !flag_in_help(help, f)).map(|f| f.to_string()).collect()
}

/// The omp settings every run is pinned to (global layer of the per-run config.yml). Each key must be
/// recognised by the omp in use, which is checked with `omp config list --scope global --json`: an
/// unknown key is silently dropped by omp, and a run whose pin was dropped must not start.
///
/// Why each one (all verified against 19.8.6 with a scripted model provider, no real model call):
/// - startup.*: no setup wizard or changelog in the way, no update check (network)
/// - composer.predictions: omp otherwise sends one extra billed request after every turn (observed)
/// - recap.enabled, providers.cacheWarming, usage.refreshInterval: more unrequested provider traffic
/// - telemetry, marketplace, update.auto, memory/autolearn: nothing leaves or persists behind the board
/// - mcp.enableProjectConfig: no MCP servers from the repository (they would be started as processes)
/// - tools.approvalMode: no per-command approval prompts; the cage is the boundary
/// - dev.autoqaConsent: no automatic tool-issue reports
pub fn required_settings() -> Vec<(&'static str, Value)> {
    vec![
        ("startup.setupWizard", json!(false)),
        ("startup.quiet", json!(true)),
        ("startup.changelogMode", json!("hidden")),
        ("startup.checkUpdate", json!(false)),
        ("update.auto", json!(false)),
        ("marketplace.autoUpdate", json!("off")),
        ("composer.predictions", json!(false)),
        ("recap.enabled", json!(false)),
        ("providers.cacheWarming", json!("off")),
        ("usage.refreshInterval", json!("off")),
        ("telemetry.otlpExportEnabled", json!(false)),
        ("memory.backend", json!("off")),
        ("memories.enabled", json!(false)),
        ("autolearn.enabled", json!(false)),
        ("mcp.enableProjectConfig", json!(false)),
        ("tools.approvalMode", json!("yolo")),
        ("dev.autoqaConsent", json!("denied")),
    ]
}

/// The per-run `config.yml`: the settings above, nothing else.
pub fn render_config_yml() -> String {
    let mut groups: BTreeMap<&str, Vec<(&str, Value)>> = BTreeMap::new();
    for (k, v) in required_settings() {
        let (g, leaf) = k.split_once('.').expect("settings are two-level keys");
        groups.entry(g).or_default().push((leaf, v));
    }
    let mut s = String::from("# Written by AgentBoard for this run; omp may rewrite it. Required settings are verified at start.\n");
    for (g, leaves) in groups {
        s.push_str(&format!("{g}:\n"));
        for (leaf, v) in leaves {
            s.push_str(&format!("  {leaf}: {v}\n"));
        }
    }
    s
}

/// The `[omp] models_yml` custom provider file, checked to be a readable non-empty file.
pub fn verified_models_yml(cfg: &Config) -> AbResult<Option<PathBuf>> {
    let Some(p) = cfg.omp.models_yml.as_ref().filter(|p| !p.as_os_str().is_empty()) else { return Ok(None) };
    let meta = std::fs::metadata(p).map_err(|e| AbError::Environment(format!("[omp] models_yml {}: {e}", p.display())))?;
    if !meta.is_file() || meta.len() == 0 {
        return Err(AbError::Environment(format!("[omp] models_yml {} is not a non-empty file", p.display())));
    }
    Ok(Some(p.clone()))
}

/// Copy the configured custom provider config into a run's omp agent directory, where omp reads
/// `models.yml`. The file is copied verbatim; it holds no login, only the token command.
pub fn install_models_yml(cfg: &Config, agent_dir: &Path) -> AbResult<()> {
    if let Some(p) = verified_models_yml(cfg)? {
        let bytes = std::fs::read(&p).map_err(|e| AbError::Environment(format!("[omp] models_yml {}: {e}", p.display())))?;
        write_atomic(&agent_dir.join("models.yml"), &bytes)?;
    }
    Ok(())
}

/// Check the output of `omp config list --scope global --json` against `required_settings()`.
pub fn verify_settings(list_json: &str) -> Result<(), Vec<String>> {
    let v: Value = serde_json::from_str(list_json).map_err(|e| vec![format!("`omp config list` output is not JSON: {e}")])?;
    let bad: Vec<String> = required_settings()
        .into_iter()
        .filter(|(k, want)| v.get(k).and_then(|e| e.get("value")) != Some(want))
        .map(|(k, want)| format!("setting {k} (needed: {want}) is not recognised or not applied by this omp"))
        .collect();
    if bad.is_empty() { Ok(()) } else { Err(bad) }
}

// ------------------------------------------------------------------ binary

/// The omp executable: `[omp] binary`, else `~/.local/bin/omp`, else `omp` on PATH. Canonical path.
pub fn resolve_binary(cfg: &Config) -> AbResult<PathBuf> {
    let mut cands: Vec<PathBuf> = vec![];
    if let Some(b) = &cfg.omp.binary {
        cands.push(b.clone());
    } else {
        cands.push(home().join(".local/bin/omp"));
        if let Some(paths) = std::env::var_os("PATH") {
            cands.extend(std::env::split_paths(&paths).map(|d| d.join("omp")));
        }
    }
    for c in &cands {
        if let Ok(real) = std::fs::canonicalize(c) {
            use std::os::unix::fs::PermissionsExt;
            if std::fs::metadata(&real).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false) {
                return Ok(real);
            }
        }
    }
    Err(AbError::Environment(match &cfg.omp.binary {
        Some(b) => format!("omp not found or not executable at {} ([omp] binary)", b.display()),
        None => "omp not found (looked in ~/.local/bin and PATH); install it or set [omp] binary".into(),
    }))
}

/// SHA-256 of a file (the host's `sha256sum`; fails closed when it is missing).
pub fn sha256_file(path: &Path) -> AbResult<String> {
    let o = output_with_timeout(Command::new("sha256sum").arg("--").arg(path), Duration::from_secs(120))
        .map_err(|e| AbError::Environment(format!("cannot run sha256sum on {}: {e}", path.display())))?;
    let text = String::from_utf8_lossy(&o.stdout);
    let h = text.split_whitespace().next().unwrap_or("");
    if o.status.success() && h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(h.to_ascii_lowercase())
    } else {
        Err(AbError::Environment(format!("sha256sum failed for {}", path.display())))
    }
}

/// A bind for [`sandbox_output`].
pub struct Bind {
    pub host: String,
    pub inside: String,
    pub writable: bool,
}

/// Run `bin` with `args` in a throw-away minimal cage (no network, empty HOME, only /usr, the program
/// itself and the given binds). Used for `--version`, `--help` and `config list`, so the real
/// `~/.omp` of the user is never touched by checks.
pub fn sandbox_output(cfg: &Config, bin: &Path, binds: &[Bind], args: &[&str], limit: Duration) -> Result<Output, String> {
    let h = home();
    let mut c = Command::new(&cfg.cage.bwrap);
    c.args(["--unshare-all", "--die-with-parent", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
    for (l, t) in [("usr/bin", "/bin"), ("usr/lib", "/lib"), ("usr/lib64", "/lib64"), ("usr/sbin", "/sbin")] {
        c.args(["--symlink", l, t]);
    }
    c.args(["--ro-bind", "/usr", "/usr"]);
    for p in &cfg.cage.etc_paths {
        c.args(["--ro-bind-try", p, p]);
    }
    c.arg("--tmpfs").arg(&h);
    c.arg("--ro-bind").arg(bin).arg(BIN_INSIDE);
    for b in binds {
        c.arg(if b.writable { "--bind" } else { "--ro-bind" }).arg(&b.host).arg(&b.inside);
    }
    c.arg("--clearenv");
    for (k, v) in [("HOME", h.display().to_string()), ("PATH", "/usr/local/bin:/usr/bin:/bin".into()), ("LANG", "C.UTF-8".into()), ("PI_CODING_AGENT_DIR", AGENT_DIR_INSIDE.into())] {
        c.args(["--setenv", k, &v]);
    }
    c.arg(BIN_INSIDE).args(args);
    output_with_timeout(&mut c, limit).map_err(|e| format!("cannot run omp in the check cage: {e}"))
}

struct Checked {
    identity: BinaryIdentity,
    missing_flags: Vec<String>,
}

type CacheKey = (PathBuf, u64, i128);

fn cache() -> &'static Mutex<HashMap<CacheKey, Checked>> {
    static C: OnceLock<Mutex<HashMap<CacheKey, Checked>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn checked(cfg: &Config) -> AbResult<(BinaryIdentity, Vec<String>)> {
    use std::os::unix::fs::MetadataExt;
    let bin = resolve_binary(cfg)?;
    let meta = std::fs::metadata(&bin)?;
    let key: CacheKey = (bin.clone(), meta.len(), meta.mtime() as i128 * 1_000_000_000 + meta.mtime_nsec() as i128);
    if let Some(c) = cache().lock().unwrap().get(&key) {
        return Ok((c.identity.clone(), c.missing_flags.clone()));
    }
    let sha256 = sha256_file(&bin)?;
    let o = sandbox_output(cfg, &bin, &[], &["--version"], Duration::from_secs(30)).map_err(AbError::Environment)?;
    let version = String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").trim().to_string();
    if !o.status.success() || version.is_empty() {
        return Err(AbError::Environment(format!("`omp --version` failed in the check cage: {}", crate::util::clip(String::from_utf8_lossy(&o.stderr).trim(), 200))));
    }
    let h = sandbox_output(cfg, &bin, &[], &["--help"], Duration::from_secs(30)).map_err(AbError::Environment)?;
    let missing = missing_flags(&format!("{}{}", String::from_utf8_lossy(&h.stdout), String::from_utf8_lossy(&h.stderr)));
    let identity = BinaryIdentity { path: bin.display().to_string(), sha256, version };
    cache().lock().unwrap().insert(key, Checked { identity: identity.clone(), missing_flags: missing.clone() });
    Ok((identity, missing))
}

/// Identity (path, sha256, version) of the omp in use and the required flags it lacks. Cached per
/// file (path, size, modification time), so the preview stays cheap and stable.
pub fn identity(cfg: &Config) -> AbResult<(BinaryIdentity, Vec<String>)> {
    checked(cfg)
}

/// `omp config list --scope global --json` for a given agent directory, run in the check cage.
pub fn list_global_settings(cfg: &Config, bin: &Path, agent_dir: &Path) -> Result<String, String> {
    let binds = [Bind { host: agent_dir.display().to_string(), inside: AGENT_DIR_INSIDE.into(), writable: true }];
    let o = sandbox_output(cfg, bin, &binds, &["config", "list", "--scope", "global", "--json"], Duration::from_secs(60))?;
    if !o.status.success() {
        return Err(format!("`omp config list` failed: {}", crate::util::clip(String::from_utf8_lossy(&o.stderr).trim(), 200)));
    }
    Ok(String::from_utf8_lossy(&o.stdout).to_string())
}

/// What a start of omp with AgentBoard's extension showed, without any model call.
#[derive(Debug, Clone, Serialize)]
pub struct ExtensionProbe {
    /// `agentboard_report` is an active tool of the main agent.
    pub report_tool: bool,
    /// omp's sub-agent tool `task` is still active.
    pub task_tool: bool,
}

/// Start the real omp interactively in a throw-away cage (own tmux server, no network, no login, no
/// model) with AgentBoard's extension and wait for the extension's `session_start` signal. Proves that
/// this omp loads the extension, registers `agentboard_report` and keeps `task` enabled.
pub fn probe_extension(cfg: &Config, bin: &Path, ext_host: &Path) -> Result<ExtensionProbe, String> {
    let tmp = std::env::temp_dir().join(format!("agentboard-omp-probe-{}-{}", std::process::id(), now().replace([':', '.'], "")));
    let cleanup = |tmp: &Path| {
        let _ = std::fs::remove_dir_all(tmp);
    };
    for d in ["agent", "out", "work", "sessions"] {
        std::fs::create_dir_all(tmp.join(d)).map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
    }
    write_atomic(&tmp.join("agent/config.yml"), render_config_yml().as_bytes()).map_err(|e| e.to_string())?;
    let h = home();
    let mut args: Vec<String> = vec!["--unshare-all".into(), "--die-with-parent".into(), "--proc".into(), "/proc".into(), "--dev".into(), "/dev".into(), "--tmpfs".into(), "/tmp".into()];
    for (l, t) in [("usr/bin", "/bin"), ("usr/lib", "/lib"), ("usr/lib64", "/lib64"), ("usr/sbin", "/sbin")] {
        args.extend(["--symlink".into(), l.into(), t.into()]);
    }
    args.extend(["--ro-bind".into(), "/usr".into(), "/usr".into()]);
    for p in &cfg.cage.etc_paths {
        args.extend(["--ro-bind-try".into(), p.clone(), p.clone()]);
    }
    args.extend(["--tmpfs".into(), h.display().to_string()]);
    let work = tmp.join("work").display().to_string();
    for (host, inside, rw) in [
        (bin.display().to_string(), BIN_INSIDE.to_string(), false),
        (ext_host.display().to_string(), EXT_INSIDE.to_string(), false),
        (tmp.join("agent").display().to_string(), AGENT_DIR_INSIDE.to_string(), true),
        (tmp.join("out").display().to_string(), cage::OUT_DIR.to_string(), true),
        (tmp.join("sessions").display().to_string(), cage::SESSIONS_DIR.to_string(), true),
        (work.clone(), work.clone(), true),
    ] {
        args.extend([(if rw { "--bind" } else { "--ro-bind" }).to_string(), host, inside]);
    }
    args.extend(["--chdir".into(), work, "--clearenv".into()]);
    for (k, v) in [
        ("HOME", h.display().to_string()),
        ("PATH", "/usr/local/bin:/usr/bin:/bin".into()),
        ("TERM", "xterm-256color".into()),
        ("LANG", "C.UTF-8".into()),
        ("PI_CODING_AGENT_DIR", AGENT_DIR_INSIDE.into()),
        ("AGENTBOARD_OUT", cage::OUT_DIR.into()),
        ("AGENTBOARD_RUN_ID", "r-probe".into()),
        ("AGENTBOARD_TASK_ID", "t-probe".into()),
    ] {
        args.extend(["--setenv".into(), k.into(), v]);
    }
    args.push(BIN_INSIDE.into());
    for a in ["-e", EXT_INSIDE, "--no-extensions", "--no-context-files", "--no-rules", "--no-skills", "--no-spotlight", "--no-judge", "--no-title", "--session-dir", cage::SESSIONS_DIR] {
        args.push(a.into());
    }
    let socket = format!("agentboard-probe-{}", std::process::id());
    let mut cmd: Vec<String> = vec![cfg.cage.bwrap.display().to_string()];
    cmd.extend(args);
    let quoted: Vec<String> = cmd.iter().map(|a| format!("'{}'", a.replace('\'', "'\\''"))).collect();
    let started = Command::new(&cfg.tmux.binary).args(["-L", &socket, "new-session", "-d", "-x", "120", "-y", "30", "-s", "probe", &quoted.join(" ")]).output();
    let outcome = (|| {
        let o = started.map_err(|e| format!("cannot run tmux: {e}"))?;
        if !o.status.success() {
            return Err(format!("tmux refused to start the probe: {}", String::from_utf8_lossy(&o.stderr).trim()));
        }
        let events = tmp.join("out/events.jsonl");
        for _ in 0..150 {
            std::thread::sleep(Duration::from_millis(100));
            if let Ok(text) = std::fs::read_to_string(&events) {
                for line in text.lines() {
                    if let Ok(v) = serde_json::from_str::<Value>(line) {
                        if v.get("kind").and_then(Value::as_str) == Some("session_start") {
                            return Ok(ExtensionProbe { report_tool: v.get("report_tool") == Some(&json!(true)), task_tool: v.get("task_tool") == Some(&json!(true)) });
                        }
                    }
                }
            }
        }
        Err("omp did not report a session start within 15 s (extension not loaded?)".to_string())
    })();
    let _ = Command::new(&cfg.tmux.binary).args(["-L", &socket, "kill-server"]).output();
    std::thread::sleep(Duration::from_millis(100));
    let uid = unsafe { libc::getuid() };
    let _ = std::fs::remove_file(PathBuf::from(std::env::var("TMUX_TMPDIR").unwrap_or_else(|_| "/tmp".into())).join(format!("tmux-{uid}")).join(&socket));
    cleanup(&tmp);
    outcome
}

// ------------------------------------------------------------------ model and credential

fn plain_value(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && s.len() <= 200 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:/@+-".contains(&b))
}

/// omp's own default model (`modelRoles.default`), read through omp's CLI on the host. The cage has
/// an empty home and cannot see the owner's omp configuration, so the host resolves it and passes it
/// explicitly. No credential is read: only that one setting is printed. `None` if it is not set or
/// omp does not answer within a few seconds.
///
/// Only the GLOBAL layer counts (`config list --scope global`, run in a neutral directory): a plain
/// `config get` also reads `<cwd>/.omp/config.yml`, so the same board resolved a different model
/// depending on the directory AgentBoard happened to be started from (observed on the owner's board:
/// `doctor` from one directory and the GUI from another disagreed). A run never gets a model from a
/// project layer; the model is shown in the preview exactly as it is passed.
pub fn omp_default_model(cfg: &Config) -> Option<String> {
    let bin = resolve_binary(cfg).ok()?;
    let mut child = std::process::Command::new(bin)
        .args(["config", "list", "--scope", "global", "--json"])
        .current_dir(std::env::temp_dir())
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null())
        .spawn().ok()?;
    let t0 = std::time::Instant::now();
    loop {
        match child.try_wait().ok()? {
            Some(_) => break,
            None if t0.elapsed() > std::time::Duration::from_secs(8) => { let _ = child.kill(); let _ = child.wait(); return None; }
            None => std::thread::sleep(std::time::Duration::from_millis(25)),
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    let v: serde_json::Value = serde_json::from_str(out.trim()).ok()?;
    let m = v.get("modelRoles")?.get("value")?.get("default")?.as_str()?.trim().to_string();
    if plain_value(&m) { Some(m) } else { None }
}

/// The model for an omp run: the start's choice, else `[omp] model`, else omp's own default model.
pub fn effective_model(cfg: &Config, chosen: Option<&str>) -> AbResult<String> {
    let m = chosen.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
        .or_else(|| cfg.omp.model.clone().filter(|s| !s.trim().is_empty()))
        .or_else(|| omp_default_model(cfg));
    match m {
        None => Err(AbError::Invalid("no model for omp: omp has no default model set in its global configuration (`omp config list --scope global`, key modelRoles); set [omp] model in the configuration or choose one in the start dialog".into())),
        Some(m) if plain_value(&m) => Ok(m),
        Some(m) => Err(AbError::Invalid(format!("model '{m}' contains characters that are not allowed in a model name"))),
    }
}

pub fn effective_thinking(cfg: &Config) -> AbResult<Option<String>> {
    match cfg.omp.thinking.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(t) if ["off", "minimal", "low", "medium", "high", "xhigh", "max", "auto"].contains(&t) => Ok(Some(t.to_owned())),
        Some(t) => Err(AbError::Invalid(format!("[omp] thinking '{t}' is not one of off, minimal, low, medium, high, xhigh, max, auto"))),
    }
}

/// Environment variable omp reads the login of a provider from (verified for openai-codex).
fn known_env(provider: &str) -> Option<&'static str> {
    match provider {
        "openai-codex" => Some("OPENAI_CODEX_OAUTH_TOKEN"),
        _ => None,
    }
}

/// Which provider login goes to the run and through which variable. `Ok(None)`: no credential.
pub fn credential_plan(cfg: &Config, model: &str) -> AbResult<Option<(String, String)>> {
    let provider = cfg
        .omp
        .credential_provider
        .clone()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| model.split_once('/').map(|(p, _)| p.to_owned()))
        .ok_or_else(|| AbError::Invalid("the model has no provider prefix (provider/model): set [omp] credential_provider (or \"none\")".into()))?;
    if provider == "none" {
        return Ok(None);
    }
    if !provider.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.' || b == b'_') || provider.starts_with('-') {
        return Err(AbError::Invalid(format!("credential provider '{provider}' is not a plain provider id")));
    }
    let env = cfg
        .omp
        .credential_env
        .clone()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| known_env(&provider).map(str::to_owned))
        .ok_or_else(|| AbError::Invalid(format!("no known environment variable for the login of provider '{provider}': set [omp] credential_env")))?;
    let ok = env.bytes().enumerate().all(|(i, b)| b.is_ascii_uppercase() || b == b'_' || (i > 0 && b.is_ascii_digit()));
    if !ok || env.is_empty() {
        return Err(AbError::Invalid(format!("credential_env '{env}' is not a valid environment variable name")));
    }
    Ok(Some((provider, env)))
}

fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' => continue,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Expiry (`exp`, unix seconds) of a JWT-shaped token; None for anything else (API keys do not expire).
pub fn jwt_exp(token: &str) -> Option<i64> {
    let mut parts = token.split('.');
    let (_, payload, _, rest) = (parts.next()?, parts.next()?, parts.next()?, parts.next());
    if rest.is_some() {
        return None;
    }
    serde_json::from_slice::<Value>(&b64url_decode(payload)?).ok()?.get("exp")?.as_i64()
}

/// A login handed to one run.
pub struct Credential {
    pub token: String,
    pub expires_at: Option<i64>,
}

fn run_token(bin: &Path, provider: &str, force: bool, command: Option<&[String]>) -> AbResult<String> {
    let mut c = match command {
        Some([prog, rest @ ..]) => {
            let mut c = Command::new(prog);
            c.args(rest);
            c
        }
        Some([]) => return Err(AbError::Invalid("[omp] credential_command is empty".into())),
        None => {
            let mut c = Command::new(bin);
            c.arg("token").arg(provider);
            if force {
                c.arg("--force-refresh");
            }
            c
        }
    };
    let what = if command.is_some() { "[omp] credential_command".to_string() } else { format!("`omp token {provider}`") };
    let o = output_with_timeout(&mut c, Duration::from_secs(90)).map_err(|e| AbError::Environment(format!("{what} did not finish: {e}")))?;
    if !o.status.success() {
        // stderr is clipped and never contains the token (the token is only ever on stdout)
        return Err(AbError::Environment(format!("{what} failed ({}): {} -- log in with `omp login {provider}` first", o.status, crate::util::clip(String::from_utf8_lossy(&o.stderr).trim(), 160))));
    }
    let text = String::from_utf8_lossy(&o.stdout);
    let tok = text.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("").to_owned();
    if tok.len() < 8 || tok.len() > 16 * 1024 || !tok.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(AbError::Environment(format!("{what} printed no usable token (is there a login for {provider}?)")));
    }
    Ok(tok)
}

/// Ask the user's omp (on the host, with its own login store and key vault) for the provider's
/// current token. A JWT with less than 12 hours left is refreshed once first, so a long session does
/// not lose its login half way. Nothing is logged or printed.
pub fn fetch_credential(bin: &Path, provider: &str, command: Option<&[String]>) -> AbResult<Credential> {
    let mut tok = run_token(bin, provider, false, command)?;
    let mut exp = jwt_exp(&tok);
    if command.is_none() && exp.is_some_and(|e| e - chrono::Utc::now().timestamp() < MIN_TOKEN_LIFE_SECS) {
        tok = run_token(bin, provider, true, None)?;
        exp = jwt_exp(&tok);
    }
    Ok(Credential { token: tok, expires_at: exp })
}

/// Write the run's credential directory (0700) with the token (0600) and a note without the secret.
pub fn write_credential(run_dir: &Path, provider: &str, env: &str, cred: &Credential) -> AbResult<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = run_dir.join("credentials");
    std::fs::create_dir_all(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    let tok = dir.join("token");
    write_atomic(&tok, cred.token.as_bytes())?;
    std::fs::set_permissions(&tok, std::fs::Permissions::from_mode(0o600))?;
    let meta = json!({"provider": provider, "env": env, "expires_at": cred.expires_at, "written_at": now()});
    write_atomic(&dir.join("meta.json"), meta.to_string().as_bytes())?;
    Ok(())
}

/// Delete the token of a run (best effort, idempotent). Called when the run ends or fails to start.
pub fn remove_credential(run_dir: &Path) {
    let _ = std::fs::remove_file(run_dir.join("credentials/token"));
}

/// Human line about the handed-over login for the runner banner (no secret).
pub fn credential_note(run_dir: &Path) -> Option<String> {
    let v: Value = serde_json::from_slice(&std::fs::read(run_dir.join("credentials/meta.json")).ok()?).ok()?;
    let provider = v.get("provider")?.as_str()?;
    Some(match v.get("expires_at").and_then(Value::as_i64) {
        Some(e) => {
            let left = e - chrono::Utc::now().timestamp();
            if left < 3600 {
                format!("login {provider}: token valid for only about {} min; the session loses its login after that", left.max(0) / 60)
            } else {
                format!("login {provider}: token valid for about {}", if left >= 48 * 3600 { format!("{} days", left / 86400) } else { format!("{} h", left / 3600) })
            }
        }
        None => format!("login {provider}: token without expiry information"),
    })
}

// ------------------------------------------------------------------ launch

/// The first message that makes omp start working at once.
pub const AUTOSTART_MESSAGE: &str = "Start working on the task described in the AgentBoard brief that was appended to your system prompt. Report with agentboard_report, and send a final report when you stop.";

/// Reads the token into the environment of the omp process only; never on any command line.
/// `$1` token file, `$2` variable name, the rest is the command.
const LAUNCHER: &str = r#"T=; if [ -r "$1" ]; then IFS= read -r T < "$1"; fi; if [ -z "$T" ]; then echo "agentboard: the login token file is missing or empty" >&2; exit 70; fi; export "$2=$T"; unset T; shift 2; exec "$@""#;

/// How an omp worker is launched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    /// A new conversation; `autostart` sends the opening message.
    Fresh { autostart: bool },
    /// The conversation of an earlier run continues; nothing is sent.
    Resume,
}

/// argv and extra environment for omp. Caged: paths inside the cage. Uncaged: host paths and a
/// per-run agent directory (the login still arrives through the token file, never through ~/.omp).
///
/// A resumed run continues an earlier conversation (`--continue` on the session directory, which holds a
/// copy of the old session log) and nothing is sent to the agent, whatever `[omp] autostart` says: it waits for the owner.
pub fn command(run_dir: &Path, caged: bool, ext_host: &Path, bin_host: &Path, model: &str, plan: &AgentPlan, launch: Launch) -> (Vec<String>, Vec<(String, String)>) {
    let (bin, ext, sessions, brief, cred) = if caged {
        (BIN_INSIDE.to_string(), EXT_INSIDE.to_string(), cage::SESSIONS_DIR.to_string(), format!("{}/brief.md", cage::IN_DIR), CRED_INSIDE.to_string())
    } else {
        (
            bin_host.display().to_string(),
            ext_host.display().to_string(),
            run_dir.join("sessions").display().to_string(),
            run_dir.join("input/brief.md").display().to_string(),
            run_dir.join("credentials/token").display().to_string(),
        )
    };
    let mut args: Vec<String> = vec![bin];
    for a in [
        "-e", &ext, "--no-extensions", "--no-context-files", "--no-rules", "--no-skills", "--no-spotlight", "--no-judge", "--no-title", "--session-dir", &sessions, "--append-system-prompt", &brief, "--model", model,
    ] {
        args.push(a.to_string());
    }
    if let Some(t) = &plan.thinking {
        args.push("--thinking".into());
        args.push(t.clone());
    }
    match launch {
        Launch::Resume => args.push("--continue".into()),
        Launch::Fresh { autostart: true } => args.push(AUTOSTART_MESSAGE.into()),
        Launch::Fresh { autostart: false } => {}
    }
    let argv = match &plan.credential_env {
        Some(env) => {
            let mut v: Vec<String> = vec!["/bin/sh".into(), "-c".into(), LAUNCHER.into(), "agentboard-launch".into(), cred, env.clone()];
            v.extend(args);
            v
        }
        None => args,
    };
    let mut envs: Vec<(String, String)> = vec![];
    if !caged {
        envs.push(("PI_CODING_AGENT_DIR".into(), run_dir.join("omp-agent").display().to_string()));
        envs.push(("PI_BUILD_URL".into(), UPDATE_ORIGIN_DISABLED.into()));
        envs.push(("AGENTBOARD_OUT".into(), run_dir.join("output").display().to_string()));
        envs.push(("AGENTBOARD_CAGED".into(), "0".into()));
        envs.push(("AGENTBOARD_HARNESS".into(), "omp".into()));
    }
    (argv, envs)
}

/// argv of an advisory session (always caged): the same pinned flags as workers, the session directory
/// of the role, `--continue` when the orchestrator has a session to go on with, and the opening message
/// (`/agentboard/in/opening.md`) as the first message unless `opening` is false (a reopened chat: nothing is
/// sent, the agent waits for the owner). The login is read by the same launcher.
pub fn advisory_command(plan: &AgentPlan, model: &str, resume: bool, opening: bool) -> Vec<String> {
    let mut args: Vec<String> = vec![BIN_INSIDE.to_string()];
    let brief = format!("{}/brief.md", cage::IN_DIR);
    for a in [
        "-e", ADVISOR_EXT_INSIDE, "--no-extensions", "--no-context-files", "--no-rules", "--no-skills", "--no-spotlight", "--no-judge", "--no-title", "--session-dir", cage::SESSIONS_DIR, "--append-system-prompt", &brief, "--model", model,
    ] {
        args.push(a.to_string());
    }
    if let Some(t) = &plan.thinking {
        args.push("--thinking".into());
        args.push(t.clone());
    }
    if resume {
        args.push("--continue".into());
    }
    if opening {
        args.push(format!("@{}/opening.md", cage::IN_DIR));
    }
    match &plan.credential_env {
        Some(env) => {
            let mut v: Vec<String> = vec!["/bin/sh".into(), "-c".into(), LAUNCHER.into(), "agentboard-launch".into(), CRED_INSIDE.to_string(), env.clone()];
            v.extend(args);
            v
        }
        None => args,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jwt_expiry_is_read_without_the_signature() {
        // header.payload.signature with payload {"exp":1800000000}
        let payload = "eyJleHAiOjE4MDAwMDAwMDB9";
        assert_eq!(jwt_exp(&format!("aGVhZGVy.{payload}.c2ln")), Some(1_800_000_000));
        assert_eq!(jwt_exp("sk-not-a-jwt"), None);
        assert_eq!(jwt_exp("a.b"), None);
        assert_eq!(jwt_exp("a.!!!.c"), None);
    }

    #[test]
    fn flags_are_found_as_whole_words() {
        let help = "      --no-judge   Run judge\n  -e, --extension=<value>  Load\n      --no-extensions  x\n      --thinking-level=<v>\n";
        assert!(flag_in_help(help, "--no-judge"));
        assert!(flag_in_help(help, "--extension"));
        assert!(flag_in_help(help, "--no-extensions"));
        assert!(!flag_in_help(help, "--thinking"), "a longer flag name is not the flag");
        assert!(!flag_in_help(help, "--no-spotlight"));
        assert!(missing_flags(help).contains(&"--no-spotlight".to_string()));
    }

    #[test]
    fn config_yml_lists_every_pinned_setting_with_yaml_safe_values() {
        let y = render_config_yml();
        assert!(y.contains("composer:\n  predictions: false\n"), "{y}");
        assert!(y.contains("  cacheWarming: \"off\""), "strings are quoted because YAML reads a bare off as a boolean: {y}");
        for (k, _) in required_settings() {
            assert!(y.contains(&format!("  {}:", k.split_once('.').unwrap().1)), "{k}");
        }
    }

    #[test]
    fn settings_check_fails_for_a_dropped_or_changed_pin() {
        let mut m = serde_json::Map::new();
        for (k, v) in required_settings() {
            m.insert(k.to_string(), json!({"value": v}));
        }
        let all = Value::Object(m.clone()).to_string();
        assert!(verify_settings(&all).is_ok());
        m.remove("composer.predictions");
        let err = verify_settings(&Value::Object(m.clone()).to_string()).unwrap_err();
        assert!(err.iter().any(|e| e.contains("composer.predictions")), "{err:?}");
        m.insert("recap.enabled".into(), json!({"value": true}));
        assert!(verify_settings(&Value::Object(m).to_string()).unwrap_err().iter().any(|e| e.contains("recap.enabled")));
        assert!(verify_settings("not json").is_err());
    }

    #[test]
    fn models_yml_is_checked_and_copied_into_the_agent_dir() {
        let d = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        assert_eq!(verified_models_yml(&cfg).unwrap(), None);
        let src = d.path().join("providers.yml");
        std::fs::write(&src, "providers: {}\n").unwrap();
        cfg.omp.models_yml = Some(src);
        let agent = d.path().join("agent");
        std::fs::create_dir_all(&agent).unwrap();
        install_models_yml(&cfg, &agent).unwrap();
        assert_eq!(std::fs::read_to_string(agent.join("models.yml")).unwrap(), "providers: {}\n");
        let empty = d.path().join("empty.yml");
        std::fs::write(&empty, "").unwrap();
        cfg.omp.models_yml = Some(empty);
        assert!(verified_models_yml(&cfg).is_err());
        cfg.omp.models_yml = Some(d.path().join("missing.yml"));
        assert!(verified_models_yml(&cfg).is_err());
    }

    #[test]
    fn model_and_credential_rules() {
        let mut cfg = Config::default();
        // without a configured model the omp CLI is asked; a missing binary gives an error
        cfg.omp.binary = Some(std::path::PathBuf::from("/nonexistent/omp"));
        assert!(effective_model(&cfg, None).is_err(), "no model without config and without omp");
        assert!(effective_model(&cfg, Some("--help")).is_err());
        assert_eq!(effective_model(&cfg, Some("openai-codex/gpt-6-luna")).unwrap(), "openai-codex/gpt-6-luna");
        cfg.omp.model = Some("a/b".into());
        assert_eq!(effective_model(&cfg, None).unwrap(), "a/b");
        assert_eq!(credential_plan(&cfg, "openai-codex/gpt-6-luna").unwrap(), Some(("openai-codex".into(), "OPENAI_CODEX_OAUTH_TOKEN".into())));
        assert!(credential_plan(&cfg, "anthropic/x").is_err(), "unknown provider needs credential_env");
        cfg.omp.credential_env = Some("ANTHROPIC_OAUTH_TOKEN".into());
        assert_eq!(credential_plan(&cfg, "anthropic/x").unwrap().unwrap().1, "ANTHROPIC_OAUTH_TOKEN");
        cfg.omp.credential_env = Some("bad name".into());
        assert!(credential_plan(&cfg, "anthropic/x").is_err());
        cfg.omp.credential_provider = Some("none".into());
        assert_eq!(credential_plan(&cfg, "local/x").unwrap(), None);
    }

    #[test]
    fn a_resumed_launch_continues_the_session_and_never_sends_the_start_message() {
        let plan = AgentPlan { harness: "omp".into(), binary: None, credential_provider: None, credential_env: None, thinking: None };
        let argv = |l| command(Path::new("/run"), true, Path::new("/x/ext.ts"), Path::new("/x/omp"), "m", &plan, l).0;
        let fresh = argv(Launch::Fresh { autostart: true });
        assert!(fresh.iter().any(|a| a == AUTOSTART_MESSAGE) && !fresh.iter().any(|a| a == "--continue"), "{fresh:?}");
        assert!(!argv(Launch::Fresh { autostart: false }).iter().any(|a| a == AUTOSTART_MESSAGE));
        let resumed = argv(Launch::Resume);
        assert!(resumed.iter().any(|a| a == "--continue"), "{resumed:?}");
        assert!(!resumed.iter().any(|a| a == AUTOSTART_MESSAGE), "a resumed run waits for the owner: {resumed:?}");
        // the same pinned flags and the worker extension as every run
        for f in ["-e", "/agentboard/ext/agentboard-omp.ts", "--no-extensions", "--session-dir", "/agentboard/sessions", "--append-system-prompt", "/agentboard/in/brief.md"] {
            assert!(resumed.iter().any(|a| a == f), "{f}: {resumed:?}");
        }
    }

    #[test]
    fn the_login_is_never_on_the_command_line() {
        let plan = AgentPlan { harness: "omp".into(), binary: None, credential_provider: Some("openai-codex".into()), credential_env: Some("OPENAI_CODEX_OAUTH_TOKEN".into()), thinking: Some("high".into()) };
        let (argv, env) = command(Path::new("/run"), true, Path::new("/x/ext.ts"), Path::new("/x/omp"), "openai-codex/gpt-6-luna", &plan, Launch::Fresh { autostart: true });
        let line = argv.join(" ");
        assert!(line.contains("--no-spotlight") && line.contains("--no-judge") && line.contains("--no-title") && line.contains("--no-extensions"), "{line}");
        assert!(line.contains("-e /agentboard/ext/agentboard-omp.ts") && line.contains("--append-system-prompt /agentboard/in/brief.md"), "{line}");
        assert!(line.contains("--model openai-codex/gpt-6-luna") && line.contains("--thinking high"), "{line}");
        assert!(!line.contains("--api-key") && !line.contains("--tools"), "no key on argv, and the task tool stays enabled: {line}");
        assert_eq!(&argv[..2], ["/bin/sh", "-c"]);
        assert!(env.is_empty(), "caged: the environment comes from the cage");
        let plan = AgentPlan { credential_env: None, ..plan };
        let (argv, _) = command(Path::new("/run"), true, Path::new("/x/ext.ts"), Path::new("/x/omp"), "m", &plan, Launch::Fresh { autostart: false });
        assert_eq!(argv[0], BIN_INSIDE);
        assert!(!argv.iter().any(|a| a == AUTOSTART_MESSAGE));
    }

    #[test]
fn the_default_model_comes_from_omps_own_configuration() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let fake = d.path().join("omp");
    // answers like omp: only `config list --scope global` shows the global layer; a plain `config get` would
    // show a project layer of the current directory (here: another model)
    std::fs::write(&fake, "#!/bin/sh\ncase \"$*\" in\n\"config list --scope global --json\") echo '{\"modelRoles\":{\"value\":{\"default\":\"openai-codex/gpt-6.1-terra:medium\"}}}';;\n*) echo '{\"value\":{\"default\":\"project/other:low\"}}';;\nesac\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut cfg = Config::default();
    cfg.omp.binary = Some(fake);
    assert_eq!(effective_model(&cfg, None).unwrap(), "openai-codex/gpt-6.1-terra:medium");
    // an explicit choice or [omp] model wins over omp's default
    cfg.omp.model = Some("a/b".into());
    assert_eq!(effective_model(&cfg, None).unwrap(), "a/b");
    assert_eq!(effective_model(&cfg, Some("c/d")).unwrap(), "c/d");
}

#[test]
    fn an_uncaged_omp_command_uses_host_paths_and_explicit_agent_environment() {
        let run_dir = Path::new("/scratch/runs/r-test");
        let bin = Path::new("/opt/tools/omp");
        let ext = Path::new("/opt/agentboard/agentboard-omp.ts");
        let plan = AgentPlan {
            harness: "omp".into(),
            binary: None,
            credential_provider: Some("standin".into()),
            credential_env: Some("STANDIN_TOKEN".into()),
            thinking: Some("high".into()),
        };

        let (argv, env) = command(run_dir, false, ext, bin, "stand/model", &plan, Launch::Fresh { autostart: false });

        assert_eq!(&argv[..6], [
            "/bin/sh",
            "-c",
            LAUNCHER,
            "agentboard-launch",
            "/scratch/runs/r-test/credentials/token",
            "STANDIN_TOKEN",
        ]);
        for expected in [
            "/opt/tools/omp",
            "/opt/agentboard/agentboard-omp.ts",
            "/scratch/runs/r-test/sessions",
            "/scratch/runs/r-test/input/brief.md",
            "stand/model",
            "high",
        ] {
            assert!(argv.iter().any(|arg| arg == expected), "missing {expected}: {argv:?}");
        }
        assert!(!argv.iter().any(|arg| arg == "--api-key" || arg == "--offline"));
        assert_eq!(env, vec![
            ("PI_CODING_AGENT_DIR".into(), "/scratch/runs/r-test/omp-agent".into()),
            ("PI_BUILD_URL".into(), UPDATE_ORIGIN_DISABLED.into()),
            ("AGENTBOARD_OUT".into(), "/scratch/runs/r-test/output".into()),
            ("AGENTBOARD_CAGED".into(), "0".into()),
            ("AGENTBOARD_HARNESS".into(), "omp".into()),
        ]);
    }
}
