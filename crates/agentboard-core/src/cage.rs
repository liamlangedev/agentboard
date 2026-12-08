//! bubblewrap cage for Pi runs.
//!
//! The cage is built from explicit bind mounts only (no `--bind / /`). The plan
//! is computed once per run, stored with the run (shown in GUI/CLI as the
//! run's permissions), and turned into bwrap arguments by the runner.
//!
//! Before Pi starts, a preflight probe runs inside an identical cage and checks
//! that sensitive host paths are NOT visible and the workspace IS writable. Any
//! failure is fatal: the runner never falls back to an uncaged start.

use crate::config::{home, Config};
use crate::error::{AbError, AbResult};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const IN_DIR: &str = "/agentboard/in";
pub const OUT_DIR: &str = "/agentboard/out";
pub const ARTIFACTS_DIR: &str = "/agentboard/artifacts";
pub const PI_AGENT_DIR: &str = "/agentboard/pi-agent";
pub const SESSIONS_DIR: &str = "/agentboard/sessions";
pub const EXT_PATH: &str = "/agentboard/ext/agentboard.ts";
pub const PI_RELEASE: &str = "/opt/pi";
pub const NODE_DIR: &str = "/opt/node";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Mount {
    pub host: String,
    pub inside: String,
    pub writable: bool,
    /// Optional mount (skipped when the host path does not exist).
    pub optional: bool,
    pub why: String,
    /// Mount exposes credentials (e.g. Pi's models.json with API keys).
    #[serde(default)]
    pub credential: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GitMounts {
    pub common_dir: String,
    pub worktree_git_dir: String,
    pub run_ref_dir: String,
    pub run_log_dir: String,
}

/// Everything the GUI/CLI shows as "permissions" of a run.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CagePlan {
    pub caged: bool,
    pub network: bool,
    pub workdir: String,
    pub mounts: Vec<Mount>,
    pub git_metadata: String,
    pub devices: String,
    pub processes: String,
    pub env_passed: Vec<String>,
    pub needs_user_approval: Vec<String>,
    pub warnings: Vec<String>,
    /// Paths the preflight probe must find invisible inside the cage.
    pub must_be_hidden: Vec<String>,
}

pub struct PlanInput<'a> {
    pub cfg: &'a Config,
    pub run_dir: &'a Path,
    pub workdir: &'a Path,
    pub git: Option<GitMounts>,
    pub extension_host_path: &'a Path,
    pub extra_ro: &'a [PathBuf],
    pub extra_rw: &'a [PathBuf],
}

fn m(host: impl AsRef<Path>, inside: impl Into<String>, writable: bool, why: &str) -> Mount {
    Mount {
        host: host.as_ref().display().to_string(),
        inside: inside.into(),
        writable,
        optional: false,
        why: why.into(),
        credential: false,
    }
}

pub fn plan(inp: &PlanInput) -> AbResult<CagePlan> {
    let cfg = inp.cfg;
    let mut mounts = vec![];
    let mut warnings = vec![];
    mounts.push(m("/usr", "/usr", false, "system programs and libraries"));
    for p in &cfg.cage.etc_paths {
        let mut mm = m(p, p.clone(), false, "system configuration (DNS, TLS certificates, users)");
        mm.optional = true;
        mounts.push(mm);
    }
    let release = cfg.pi_release_dir()?;
    let node = cfg.pi_node_dir()?;
    mounts.push(m(&release, PI_RELEASE, false, "Pi program (managed release)"));
    mounts.push(m(&node, NODE_DIR, false, "Node.js runtime used by Pi"));
    mounts.push(m(inp.workdir, inp.workdir.display().to_string(), true, "task workspace"));
    if let Some(g) = &inp.git {
        match cfg.cage.git_metadata.as_str() {
            "hidden" => warnings.push("git metadata hidden: git commands inside the cage will fail".into()),
            "readonly" => {
                mounts.push(m(&g.common_dir, g.common_dir.clone(), false, "git metadata (read-only: history, all branches, config, hooks)"));
                mounts.push(m(&g.worktree_git_dir, g.worktree_git_dir.clone(), false, "this worktree's git metadata (read-only)"));
            }
            "commit" => {
                mounts.push(m(&g.common_dir, g.common_dir.clone(), false, "git metadata (read-only base: history, all branches, config, hooks)"));
                mounts.push(m(format!("{}/objects", g.common_dir), format!("{}/objects", g.common_dir), true, "git object store (writable so commits work)"));
                mounts.push(m(&g.run_ref_dir, g.run_ref_dir.clone(), true, "this run's branch ref only"));
                let mut l = m(&g.run_log_dir, g.run_log_dir.clone(), true, "reflog of this run's branch");
                l.optional = true;
                mounts.push(l);
                mounts.push(m(&g.worktree_git_dir, g.worktree_git_dir.clone(), true, "this worktree's index/HEAD"));
                warnings.push("git: the shared object store is writable (needed for commits); a malicious agent could add or damage objects of the repository".into());
            }
            other => return Err(AbError::Invalid(format!("unknown cage.git_metadata '{other}'"))),
        }
        warnings.push("git: full repository history and all branches are readable inside the cage".into());
        if let Some(common) = Path::new(&g.common_dir).parent() {
            let creds = crate::git::remotes_with_credentials(common);
            if !creds.is_empty() {
                warnings.push(format!("git remote URL(s) with embedded credentials are readable via .git/config: {}", creds.join(", ")));
            }
            if crate::git::config_get(common, "extensions.worktreeConfig").as_deref() == Some("true") && cfg.cage.git_metadata == "commit" {
                warnings.push("repository uses extensions.worktreeConfig: the agent can write per-worktree git config (e.g. core.hooksPath) that may affect git commands YOU run in this worktree later".into());
            }
        }
    }
    mounts.push(m(inp.run_dir.join("input"), IN_DIR, false, "task brief (read-only)"));
    mounts.push(m(inp.run_dir.join("output"), OUT_DIR, true, "reports and lifecycle events of this run only"));
    mounts.push(m(inp.run_dir.join("artifacts"), ARTIFACTS_DIR, true, "evidence files (test output, measurements) of this run"));
    mounts.push(m(inp.run_dir.join("pi-agent"), PI_AGENT_DIR, true, "curated per-run Pi config (no extensions, no packages)"));
    for f in &cfg.pi.credential_files {
        let host = cfg.pi.agent_dir.join(f);
        if host.exists() {
            let mut mm = m(&host, format!("{PI_AGENT_DIR}/{f}"), false, "Pi provider configuration / credentials (read-only)");
            mm.credential = true;
            mounts.push(mm);
        }
    }
    mounts.push(m(inp.run_dir.join("sessions"), SESSIONS_DIR, true, "Pi session log of this run"));
    mounts.push(m(inp.extension_host_path, EXT_PATH, false, "AgentBoard Pi extension"));
    for p in inp.extra_ro {
        mounts.push(m(p, p.display().to_string(), false, "extra path granted by user (read-only)"));
    }
    for p in inp.extra_rw {
        mounts.push(m(p, p.display().to_string(), true, "extra path granted by user (WRITABLE)"));
        warnings.push(format!("extra writable path granted: {}", p.display()));
    }
    if cfg.cage.network {
        warnings.push("network is enabled: anything readable inside the cage (including the Pi credentials) could be sent out".into());
    }
    let h = home();
    let mut hidden: Vec<String> = vec![
        cfg.db_path().display().to_string(),
        cfg.data_dir().join("runs").display().to_string() + "/.probe-other-run",
        h.join(".ssh").display().to_string(),
        h.join(".gnupg").display().to_string(),
        h.join(".pi/agent").display().to_string(),
        h.join(".hermes").display().to_string(),
        h.join(".config").display().to_string(),
        h.join("Schreibtisch").display().to_string(),
        h.join("Projekte").display().to_string(),
        h.join("Desktop").display().to_string(),
        "/tmp/.X11-unix".into(),
        "/run/user".into(),
    ];
    for p in &cfg.cage.must_be_hidden {
        hidden.push(p.display().to_string());
    }
    // Never require hiding something we mount on purpose.
    hidden.retain(|hp| !mounts.iter().any(|mm| Path::new(&mm.inside).starts_with(hp) || Path::new(hp).starts_with(&mm.inside) && mm.inside != "/usr"));
    Ok(CagePlan {
        caged: true,
        network: cfg.cage.network,
        workdir: inp.workdir.display().to_string(),
        mounts,
        git_metadata: if inp.git.is_some() { cfg.cage.git_metadata.clone() } else { "none (no repository)".into() },
        devices: "none: minimal /dev (null, zero, random, urandom, tty, pts). Hardware passthrough is not implemented in v1.".into(),
        processes: "may start processes inside the cage (own PID namespace); all are killed when the run ends".into(),
        env_passed: vec![
            "PATH".into(), "HOME".into(), "TERM".into(), "LANG".into(), "COLORTERM".into(),
            "PI_CODING_AGENT_DIR".into(), "PI_SKIP_VERSION_CHECK".into(), "PI_TELEMETRY".into(),
            "AGENTBOARD_OUT".into(), "AGENTBOARD_RUN_ID".into(), "AGENTBOARD_TASK_ID".into(),
            "GIT_AUTHOR_*/GIT_COMMITTER_*".into(),
        ],
        needs_user_approval: vec![
            "start of this run".into(),
            "merge / push (done manually by you)".into(),
            "marking the task done".into(),
            "uncaged start".into(),
        ],
        warnings,
        must_be_hidden: hidden,
    })
}

pub fn uncaged_plan(workdir: &Path) -> CagePlan {
    CagePlan {
        caged: false,
        network: true,
        workdir: workdir.display().to_string(),
        mounts: vec![],
        git_metadata: "full access (no cage)".into(),
        devices: "ALL devices your user can access".into(),
        processes: "may start any process as your user".into(),
        env_passed: vec!["your full environment".into()],
        needs_user_approval: vec!["merge / push (done manually by you)".into(), "marking the task done".into()],
        warnings: vec!["UNCAGED: Pi runs with all permissions of your user account (all files, devices, network)".into()],
        must_be_hidden: vec![],
    }
}

/// bwrap argv (without the command to run).
pub fn bwrap_args(cfg: &Config, plan: &CagePlan, run_id: &str, task_id: &str, git_identity: (&str, &str)) -> Vec<OsString> {
    let mut a: Vec<OsString> = vec![];
    let mut push = |s: &str| a.push(OsString::from(s));
    push("--unshare-all");
    if plan.network {
        push("--share-net");
    }
    push("--die-with-parent");
    push("--proc");
    push("/proc");
    push("--dev");
    push("/dev");
    push("--tmpfs");
    push("/tmp");
    for (l, t) in [("usr/bin", "/bin"), ("usr/lib", "/lib"), ("usr/lib64", "/lib64"), ("usr/sbin", "/sbin")] {
        push("--symlink");
        push(l);
        push(t);
    }
    let h = home();
    push("--tmpfs");
    a.push(h.clone().into_os_string());
    for mm in &plan.mounts {
        let flag = match (mm.writable, mm.optional) {
            (true, false) => "--bind",
            (true, true) => "--bind-try",
            (false, false) => "--ro-bind",
            (false, true) => "--ro-bind-try",
        };
        a.push(flag.into());
        a.push(OsString::from(&mm.host));
        a.push(OsString::from(&mm.inside));
    }
    a.push("--chdir".into());
    a.push(OsString::from(&plan.workdir));
    a.push("--clearenv".into());
    let term = std::env::var("TERM").unwrap_or_else(|_| "xterm-256color".into());
    let envs: Vec<(String, String)> = vec![
        ("PATH".into(), format!("{NODE_DIR}/bin:/usr/local/bin:/usr/bin:/bin")),
        ("HOME".into(), h.display().to_string()),
        ("TERM".into(), term),
        ("COLORTERM".into(), "truecolor".into()),
        ("LANG".into(), "C.UTF-8".into()),
        ("PI_CODING_AGENT_DIR".into(), PI_AGENT_DIR.into()),
        ("PI_SKIP_VERSION_CHECK".into(), "1".into()),
        ("PI_TELEMETRY".into(), "0".into()),
        ("AGENTBOARD_OUT".into(), OUT_DIR.into()),
        ("AGENTBOARD_RUN_ID".into(), run_id.into()),
        ("AGENTBOARD_TASK_ID".into(), task_id.into()),
        ("AGENTBOARD_CAGED".into(), "1".into()),
        ("GIT_AUTHOR_NAME".into(), git_identity.0.into()),
        ("GIT_AUTHOR_EMAIL".into(), git_identity.1.into()),
        ("GIT_COMMITTER_NAME".into(), git_identity.0.into()),
        ("GIT_COMMITTER_EMAIL".into(), git_identity.1.into()),
    ];
    let _ = cfg;
    for (k, v) in envs {
        a.push("--setenv".into());
        a.push(k.into());
        a.push(v.into());
    }
    a
}

const PROBE_SCRIPT: &str = r#"
fail=0
w="$1"; shift
if ! ( : > "$w/.agentboard-probe" ) 2>/dev/null; then echo "PROBE-FAIL workspace not writable: $w"; fail=1; else rm -f "$w/.agentboard-probe"; fi
if [ ! -r /agentboard/in/brief.md ]; then echo "PROBE-FAIL brief not readable"; fail=1; fi
if ( : > /usr/.agentboard-probe ) 2>/dev/null; then echo "PROBE-FAIL /usr is writable"; rm -f /usr/.agentboard-probe; fail=1; fi
for p in "$@"; do
  if [ -e "$p" ]; then echo "PROBE-FAIL visible: $p"; fail=1; fi
done
ls /dev | grep -E '^(sd|nvme|ttyUSB|ttyACM|video|snd|dri|input|bus)' >/dev/null 2>&1 && { echo "PROBE-FAIL hardware devices visible"; fail=1; }
[ "$fail" = 0 ] && echo PROBE-OK
exit $fail
"#;

#[derive(Debug, Clone, Serialize)]
pub struct ProbeResult {
    pub ok: bool,
    pub output: String,
}

/// Run the isolation probe inside a cage built from `args`. Fail-closed.
pub fn preflight(cfg: &Config, args: &[OsString], plan: &CagePlan) -> ProbeResult {
    let mut c = Command::new(&cfg.cage.bwrap);
    c.args(args).arg("/bin/sh").arg("-c").arg(PROBE_SCRIPT).arg("agentboard-probe").arg(&plan.workdir);
    for p in &plan.must_be_hidden {
        c.arg(p);
    }
    match c.output() {
        Err(e) => ProbeResult { ok: false, output: format!("cannot execute bwrap ({}): {e}", cfg.cage.bwrap.display()) },
        Ok(o) => {
            let mut text = String::from_utf8_lossy(&o.stdout).to_string();
            text.push_str(&String::from_utf8_lossy(&o.stderr));
            let ok = o.status.success() && text.lines().any(|l| l.trim() == "PROBE-OK") && !text.contains("PROBE-FAIL");
            ProbeResult { ok, output: text.trim().to_string() }
        }
    }
}

/// Quick capability check (doctor): can bwrap create user namespaces here?
pub fn bwrap_smoke(cfg: &Config) -> Result<(), String> {
    let o = Command::new(&cfg.cage.bwrap)
        .args(["--unshare-all", "--die-with-parent", "--ro-bind", "/usr", "/usr", "--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64", "/bin/true"])
        .output()
        .map_err(|e| format!("cannot execute {}: {e}", cfg.cage.bwrap.display()))?;
    if o.status.success() {
        Ok(())
    } else {
        Err(format!(
            "bwrap failed: {}. On Ubuntu 24.04 check `sysctl kernel.apparmor_restrict_unprivileged_userns` and whether /etc/apparmor.d/bwrap-userns-restrict is loaded. AgentBoard does not change these settings for you.",
            String::from_utf8_lossy(&o.stderr).trim()
        ))
    }
}

const INSPECT_SCRIPT: &str = r#"
W="$1"; COMMON="$2"; shift 2
echo "== identity / home"; echo "user: $(id -un)  home contents: [$(ls -A "$HOME" 2>&1 | tr '\n' ' ')]"
echo "== top-level directories"; ls -A / | tr '\n' ' '; echo
echo "== /agentboard"; for d in /agentboard/*; do printf '%s: ' "$d"; ls -A "$d" 2>&1 | head -8 | tr '\n' ' '; echo; done
echo "== workspace"; ls -A "$W" 2>&1 | head -12 | tr '\n' ' '; echo
( : > "$W/.inspect-write" ) 2>/dev/null && { echo "workspace writable: yes"; rm -f "$W/.inspect-write"; } || echo "workspace writable: NO"
if [ -n "$COMMON" ] && [ "$COMMON" != "-" ]; then
  echo "== git metadata visible in the cage"
  git -C "$W" rev-parse --git-dir --git-common-dir 2>&1
  echo "branches readable: $(git -C "$W" branch -a --format='%(refname:short)' 2>&1 | tr '\n' ' ')"
  echo "--- git config as seen by git (origin: file):"
  git -C "$W" config --list --show-origin 2>&1 | sed -E 's#(https?://)[^/@]*@#\1<credentials-hidden>@#' | head -25
  echo "--- hooks directory: [$(ls "$COMMON/hooks" 2>&1 | tr '\n' ' ')]"
  for t in config hooks/inspect-probe refs/heads/inspect-probe packed-refs HEAD objects/inspect-probe; do
    if ( : >> "$COMMON/$t" ) 2>/dev/null; then echo "WRITABLE  $COMMON/$t"; rm -f "$COMMON/$t" 2>/dev/null; else echo "read-only $COMMON/$t"; fi
  done
fi
echo "== paths that must be invisible"
for p in "$@"; do if [ -e "$p" ]; then echo "VISIBLE   $p"; else echo "hidden    $p"; fi; done
echo "== network"; (getent hosts example.com >/dev/null 2>&1 && echo "DNS resolves: network usable") || echo "DNS does not resolve (no network or no DNS)"
echo "== devices"; ls /dev | tr '\n' ' '; echo
echo "== environment (names only)"; env | cut -d= -f1 | sort | tr '\n' ' '; echo
"#;

/// Run the inspection script inside the cage described by `args`/`plan`.
pub fn inspect(cfg: &Config, args: &[OsString], plan: &CagePlan, git_common: Option<&str>, extra_hidden: &[String]) -> AbResult<String> {
    let mut c = Command::new(&cfg.cage.bwrap);
    c.args(args).arg("/bin/sh").arg("-c").arg(INSPECT_SCRIPT).arg("inspect").arg(&plan.workdir).arg(git_common.unwrap_or("-"));
    for p in plan.must_be_hidden.iter().chain(extra_hidden.iter()) {
        c.arg(p);
    }
    let o = c.output().map_err(|e| AbError::Environment(format!("cannot execute bwrap: {e}")))?;
    let mut text = String::from_utf8_lossy(&o.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&o.stderr));
    Ok(text)
}
