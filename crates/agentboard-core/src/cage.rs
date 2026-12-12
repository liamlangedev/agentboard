//! bubblewrap cage for agent runs (Pi or omp).
//!
//! The cage is built from explicit bind mounts only (no `--bind / /`). The plan
//! is computed once per run, stored with the run (shown in GUI/CLI as the
//! run's permissions), and turned into bwrap arguments by the runner.
//!
//! Before the agent starts, a preflight probe runs inside an identical cage and checks
//! that sensitive host paths are NOT visible and the workspace IS writable. Any
//! failure is fatal: the runner never falls back to an uncaged start.

use crate::config::{home, Config};
use crate::devices::{self, DeviceNode};
use crate::error::{AbError, AbResult};
use crate::model::Harness;
use crate::omp::{self, AgentPlan};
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
    /// Mount exposes credentials (e.g. Pi's models.json with API keys, omp's login token).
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
    /// Hardware nodes bound into the cage (`cage.devices = "all"`), as found when the start was
    /// previewed. Old runs have none.
    #[serde(default)]
    pub device_nodes: Vec<DeviceNode>,
    /// Which agent program this plan is for. Absent in plans of runs from before omp existed (Pi).
    #[serde(default)]
    pub agent: Option<AgentPlan>,
    /// Extra environment variables of the cage (advisory sessions: role, bridge socket). Old plans: none.
    #[serde(default)]
    pub env_extra: Vec<(String, String)>,
}

impl CagePlan {
    pub fn harness(&self) -> Harness {
        match self.agent.as_ref().map(|a| a.harness.as_str()) {
            Some("omp") => Harness::Omp,
            _ => Harness::Pi,
        }
    }
}

pub struct PlanInput<'a> {
    pub cfg: &'a Config,
    pub run_dir: &'a Path,
    pub workdir: &'a Path,
    pub git: Option<GitMounts>,
    /// The harness's own AgentBoard extension (host path).
    pub extension_host_path: &'a Path,
    pub extra_ro: &'a [PathBuf],
    pub extra_rw: &'a [PathBuf],
    pub harness: Harness,
    /// omp only: the approved program and the login to hand over.
    pub agent: Option<AgentPlan>,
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
    let omp_mode = inp.harness == Harness::Omp;
    if omp_mode {
        let bin = inp.agent.as_ref().and_then(|a| a.binary.as_ref()).ok_or_else(|| AbError::Environment("omp binary identity missing from the plan".into()))?;
        mounts.push(m(&bin.path, omp::BIN_INSIDE, false, &format!("omp program (read-only; {})", bin.short())));
    } else {
        let release = cfg.pi_release_dir()?;
        let node = cfg.pi_node_dir()?;
        mounts.push(m(&release, PI_RELEASE, false, "Pi program (managed release)"));
        mounts.push(m(&node, NODE_DIR, false, "Node.js runtime used by Pi"));
    }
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
    if omp_mode {
        mounts.push(m(inp.run_dir.join("omp-agent"), omp::AGENT_DIR_INSIDE, true, "omp's own config, databases and caches for this run (no login, no extensions)"));
        mounts.push(m(inp.run_dir.join("omp-logs"), home().join(".omp/logs").display().to_string(), true, "omp log files of this run"));
        if let Some(a) = &inp.agent {
            if let (Some(p), Some(_)) = (&a.credential_provider, &a.credential_env) {
                let mut mm = m(inp.run_dir.join("credentials/token"), omp::CRED_INSIDE, false, &format!("login of provider {p}: one access token for this run (read-only; deleted when the run ends)"));
                mm.optional = true;
                mm.credential = true;
                mounts.push(mm);
            }
        }
        mounts.push(m(inp.run_dir.join("sessions"), SESSIONS_DIR, true, "omp session log of this run"));
        mounts.push(m(inp.extension_host_path, omp::EXT_INSIDE, false, "AgentBoard omp extension"));
    } else {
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
    }
    for p in inp.extra_ro {
        mounts.push(m(p, p.display().to_string(), false, "extra path granted by user (read-only)"));
    }
    for p in inp.extra_rw {
        mounts.push(m(p, p.display().to_string(), true, "extra path granted by user (WRITABLE)"));
        warnings.push(format!("extra writable path granted: {}", p.display()));
    }
    let who = inp.harness.label();
    if cfg.cage.network {
        warnings.push(format!("network is enabled: anything readable inside the cage (including the {who} credentials) could be sent out"));
    }
    let device_nodes = match cfg.cage.devices.as_str() {
        "all" => devices::scan(Path::new("/dev")),
        "none" => vec![],
        other => return Err(AbError::Invalid(format!("unknown cage.devices '{other}' (all | none)"))),
    };
    let devices_text = if cfg.cage.devices == "all" {
        warnings.push("devices: the run can use every hardware device listed in the preview, including camera and microphone, and can flash, erase or power-cycle connected boards".into());
        devices::summary(&device_nodes)
    } else {
        "none: minimal /dev (null, zero, random, urandom, tty, own pts and shm); cage.devices = \"none\"".into()
    };
    let h = home();
    let mut hidden: Vec<String> = vec![
        cfg.db_path().display().to_string(),
        cfg.data_dir().join("runs").display().to_string() + "/.probe-other-run",
        h.join(".ssh").display().to_string(),
        h.join(".gnupg").display().to_string(),
        h.join(".pi/agent").display().to_string(),
        // omp's login store and settings; only its log directory of this run is mounted below ~/.omp
        h.join(".omp/agent").display().to_string(),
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
        devices: devices_text,
        processes: "may start processes inside the cage (own PID namespace); all are killed when the run ends".into(),
        env_passed: {
            let mut v: Vec<String> = vec!["PATH".into(), "HOME".into(), "TERM".into(), "LANG".into(), "COLORTERM".into()];
            if omp_mode {
                v.extend(["PI_CODING_AGENT_DIR".into(), "PI_BUILD_URL".into()]);
                if let Some(env) = inp.agent.as_ref().and_then(|a| a.credential_env.clone()) {
                    v.push(format!("{env} (login token, set by the launcher inside the cage)"));
                }
            } else {
                v.extend(["PI_CODING_AGENT_DIR".into(), "PI_SKIP_VERSION_CHECK".into(), "PI_TELEMETRY".into()]);
            }
            v.extend(["MPLBACKEND".into(), "MPLCONFIGDIR".into(), "MATPLOTLIBRC".into()]);
            v.extend(["AGENTBOARD_OUT".into(), "AGENTBOARD_RUN_ID".into(), "AGENTBOARD_TASK_ID".into(), "GIT_AUTHOR_*/GIT_COMMITTER_*".into()]);
            v
        },
        needs_user_approval: vec![
            "start of this run".into(),
            "merge / push (done manually by you)".into(),
            "marking the task done".into(),
            "uncaged start".into(),
        ],
        warnings,
        must_be_hidden: hidden,
        device_nodes,
        agent: inp.agent.clone(),
        env_extra: vec![],
    })
}

/// What an advisory session (orchestrator or Challenge) gets. No git, no devices, no database.
pub struct AdvisoryPlanInput<'a> {
    pub cfg: &'a Config,
    /// The session's own directory on the host (`input`, `output`, `sessions`, `omp-agent`, ...).
    pub dir: &'a Path,
    pub extension_host_path: &'a Path,
    pub agent: AgentPlan,
    /// "orchestrator" | "challenge"
    pub role: &'a str,
    /// The orchestrator's bridge socket directory is mounted read-only.
    pub bridge: bool,
    /// Read-only mounts: (host path, path inside, why, optional).
    pub ro: Vec<(String, String, String, bool)>,
}

pub const SCRATCH_DIR: &str = "/agentboard/scratch";
pub const BRIDGE_DIR: &str = "/agentboard/bridge";
pub const BRIDGE_SOCKET: &str = "/agentboard/bridge/b.sock";

/// Cage plan of an advisory session: its own scratch directory is the only writable place besides
/// omp's own state; everything else the board names is read-only.
pub fn advisory_plan(inp: &AdvisoryPlanInput) -> AbResult<CagePlan> {
    let cfg = inp.cfg;
    let bin = inp.agent.binary.as_ref().ok_or_else(|| AbError::Environment("omp binary identity missing from the plan".into()))?;
    let mut mounts = vec![m("/usr", "/usr", false, "system programs and libraries")];
    for p in &cfg.cage.etc_paths {
        let mut mm = m(p, p.clone(), false, "system configuration (DNS, TLS certificates, users)");
        mm.optional = true;
        mounts.push(mm);
    }
    mounts.push(m(&bin.path, omp::BIN_INSIDE, false, &format!("omp program (read-only; {})", bin.short())));
    mounts.push(m(inp.dir.join("scratch"), SCRATCH_DIR, true, "this session's own scratch directory (the only place it can write besides omp's own state)"));
    mounts.push(m(inp.dir.join("input"), IN_DIR, false, "system prompt, opening message and (Challenge) the evidence pack (read-only)"));
    mounts.push(m(inp.dir.join("output"), OUT_DIR, true, "lifecycle events and answers of this session"));
    mounts.push(m(inp.dir.join("omp-agent"), omp::AGENT_DIR_INSIDE, true, "omp's own config, databases and caches for this session (no login, no extensions)"));
    mounts.push(m(inp.dir.join("omp-logs"), home().join(".omp/logs").display().to_string(), true, "omp log files of this session"));
    mounts.push(m(inp.dir.join("sessions"), SESSIONS_DIR, true, "omp session log (the orchestrator continues it at the next open)"));
    mounts.push(m(inp.extension_host_path, omp::ADVISOR_EXT_INSIDE, false, "AgentBoard omp extension (advisory role)"));
    if let (Some(p), Some(_)) = (&inp.agent.credential_provider, &inp.agent.credential_env) {
        let mut mm = m(inp.dir.join("credentials/token"), omp::CRED_INSIDE, false, &format!("login of provider {p}: one access token for this session (read-only; deleted when it ends)"));
        mm.optional = true;
        mm.credential = true;
        mounts.push(mm);
    }
    if inp.bridge {
        mounts.push(m(inp.dir.join("bridge"), BRIDGE_DIR, false, "socket of the board bridge: typed operations on this project only, executed by AgentBoard"));
    }
    for (host, inside, why, optional) in &inp.ro {
        let mut mm = m(host, inside.clone(), false, why);
        mm.optional = *optional;
        mounts.push(mm);
    }
    let mut warnings = vec![];
    if cfg.cage.network {
        warnings.push("network is enabled: anything readable inside the cage (including the omp login token and the read-only project files) could be sent out".into());
    }
    let mut env_extra = vec![("AGENTBOARD_ROLE".to_string(), inp.role.to_string())];
    if inp.bridge {
        env_extra.push(("AGENTBOARD_BRIDGE".into(), BRIDGE_SOCKET.into()));
    }
    let hidden = hidden_paths(cfg, &mounts);
    Ok(CagePlan {
        caged: true,
        network: cfg.cage.network,
        workdir: SCRATCH_DIR.into(),
        mounts,
        git_metadata: "none (read-only files only)".into(),
        devices: "none: advisory sessions get no hardware".into(),
        processes: "may start processes inside the cage (own PID namespace); all are killed when the session ends".into(),
        env_passed: {
            let mut v: Vec<String> = vec!["PATH".into(), "HOME".into(), "TERM".into(), "LANG".into(), "COLORTERM".into(), "PI_CODING_AGENT_DIR".into(), "PI_BUILD_URL".into()];
            if let Some(env) = inp.agent.credential_env.clone() {
                v.push(format!("{env} (login token, set by the launcher inside the cage)"));
            }
            v.extend(["MPLBACKEND".into(), "MPLCONFIGDIR".into(), "MATPLOTLIBRC".into(), "AGENTBOARD_OUT".into(), "AGENTBOARD_ROLE".into()]);
            if inp.bridge {
                v.push("AGENTBOARD_BRIDGE".into());
            }
            v
        },
        needs_user_approval: vec!["every start request it makes".into(), "decisions".into(), "marking a task done".into(), "registering folders or repositories".into()],
        warnings,
        must_be_hidden: hidden,
        device_nodes: vec![],
        agent: Some(inp.agent.clone()),
        env_extra,
    })
}

pub const RECIPE_CANDIDATE: &str = "/agentboard/candidate";
pub const RECIPE_DIR: &str = "/agentboard/recipe";
pub const RECIPE_IN: &str = "/agentboard/in";
pub const RECIPE_OUT: &str = "/agentboard/out";
pub const RECIPE_SCRATCH: &str = "/agentboard/scratch";

/// What a recipe run gets (all host paths): the candidate's folder and the staged recipe read-only, its
/// parameters read-only, an output directory and a private scratch directory writable.
pub struct RecipePlanInput<'a> {
    pub cfg: &'a Config,
    pub candidate_root: &'a Path,
    pub recipe_dir: &'a Path,
    pub in_dir: &'a Path,
    pub out_dir: &'a Path,
    pub scratch_dir: &'a Path,
}

/// Cage plan of a recipe run. Fixed, whatever the configuration says for agent runs: no network, no
/// hardware devices, no agent program, no credentials of any kind, no git metadata and no board
/// database. Nothing but the listed mounts exists inside.
pub fn recipe_plan(inp: &RecipePlanInput) -> CagePlan {
    let mut mounts = vec![m("/usr", "/usr", false, "system programs and libraries")];
    for p in ["/etc/ld.so.cache", "/etc/alternatives", "/etc/localtime", "/etc/passwd", "/etc/group", "/etc/fonts"] {
        let mut mm = m(p, p, false, "system configuration (no DNS, no certificates)");
        mm.optional = true;
        mounts.push(mm);
    }
    mounts.push(m(inp.candidate_root, RECIPE_CANDIDATE, false, "the candidate's work folder (read-only)"));
    mounts.push(m(inp.recipe_dir, RECIPE_DIR, false, "the pinned recipe files (read-only copy)"));
    mounts.push(m(inp.in_dir, RECIPE_IN, false, "parameters of this attempt (read-only)"));
    mounts.push(m(inp.out_dir, RECIPE_OUT, true, "results.jsonl and artifacts of this attempt (size is limited)"));
    mounts.push(m(inp.scratch_dir, RECIPE_SCRATCH, true, "private scratch space, deleted after the attempt"));
    let hidden = hidden_paths(inp.cfg, &mounts);
    CagePlan {
        caged: true,
        network: false,
        workdir: RECIPE_DIR.into(),
        mounts,
        git_metadata: "none".into(),
        devices: "none: minimal /dev (null, zero, random, urandom, tty, own pts and shm)".into(),
        processes: "own PID namespace; all are killed when the attempt ends; the number is limited by the recipe".into(),
        env_passed: vec!["PATH".into(), "HOME".into(), "LANG".into(), "TZ".into(), "AB_CANDIDATE".into(), "AB_RECIPE".into(), "AB_PARAMS".into(), "AB_OUT".into(), "AB_SCRATCH".into(), "MPLBACKEND".into(), "MPLCONFIGDIR".into(), "MATPLOTLIBRC".into(), "PYTHONDONTWRITEBYTECODE".into(), "PYTHONHASHSEED".into()],
        needs_user_approval: vec![],
        warnings: vec![],
        must_be_hidden: hidden,
        device_nodes: vec![],
        agent: None,
        env_extra: vec![],
    }
}

/// bwrap argv of a recipe run: the plan's namespaces and mounts plus a small fixed environment.
pub fn recipe_bwrap_args(plan: &CagePlan) -> Vec<OsString> {
    let mut a = namespace_args(plan);
    a.push("--clearenv".into());
    let envs: [(&str, &str); 14] = [
        ("PATH", "/usr/local/bin:/usr/bin:/bin"),
        ("HOME", "/agentboard/scratch"),
        ("LANG", "C.UTF-8"),
        ("TZ", "UTC"),
        ("AB_CANDIDATE", RECIPE_CANDIDATE),
        ("AB_RECIPE", RECIPE_DIR),
        ("AB_PARAMS", "/agentboard/in/params.json"),
        ("AB_OUT", RECIPE_OUT),
        ("AB_SCRATCH", RECIPE_SCRATCH),
        ("MPLBACKEND", "Agg"),
        ("MPLCONFIGDIR", "/agentboard/scratch/mpl"),
        ("MATPLOTLIBRC", "/agentboard/scratch"),
        ("PYTHONDONTWRITEBYTECODE", "1"),
        ("PYTHONHASHSEED", "0"),
    ];
    for (k, v) in envs {
        a.push("--setenv".into());
        a.push(k.into());
        a.push(v.into());
    }
    a
}

/// Isolation probe of a recipe cage, run before the recipe in an identical cage. Fail-closed.
const RECIPE_PROBE: &str = r#"
fail=0
for n in $(tail -n +3 /proc/net/dev | cut -d: -f1 | tr -d ' '); do
  [ "$n" = lo ] || { echo "PROBE-FAIL network interface $n"; fail=1; }
done
for d in /agentboard/candidate /agentboard/recipe /agentboard/in /usr; do
  if ( : > "$d/.agentboard-probe" ) 2>/dev/null; then echo "PROBE-FAIL $d is writable"; rm -f "$d/.agentboard-probe"; fail=1; fi
done
for d in /agentboard/out /agentboard/scratch; do
  if ! ( : > "$d/.agentboard-probe" ) 2>/dev/null; then echo "PROBE-FAIL $d is not writable"; fail=1; else rm -f "$d/.agentboard-probe"; fi
done
for p in "$@"; do
  if [ -e "$p" ]; then echo "PROBE-FAIL visible: $p"; fail=1; fi
done
for n in $(ls -A /dev); do
  case " @OWN@ " in *" $n "*) continue ;; esac
  echo "PROBE-FAIL unexpected entry in /dev: $n"; fail=1
done
if [ -n "$(find /dev -type b 2>/dev/null | head -n 1)" ]; then echo "PROBE-FAIL a block device is visible"; fail=1; fi
for v in $(env | cut -d= -f1); do
  case "$v" in PATH|HOME|LANG|TZ|PWD|SHLVL|_|AB_CANDIDATE|AB_RECIPE|AB_PARAMS|AB_OUT|AB_SCRATCH|MPLBACKEND|MPLCONFIGDIR|MATPLOTLIBRC|PYTHONDONTWRITEBYTECODE|PYTHONHASHSEED|OLDPWD) ;; *) echo "PROBE-FAIL unexpected environment variable $v"; fail=1 ;; esac
done
[ "$fail" = 0 ] && echo PROBE-OK
exit $fail
"#;

/// Run the recipe isolation probe inside a cage built from `plan`.
pub fn recipe_preflight(cfg: &Config, plan: &CagePlan) -> ProbeResult {
    let mut c = Command::new(&cfg.cage.bwrap);
    c.args(recipe_bwrap_args(plan));
    c.arg("/bin/sh").arg("-c").arg(RECIPE_PROBE.replace("@OWN@", &devices::CAGE_OWN_DEV.join(" "))).arg("agentboard-probe");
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

/// Host paths that must not be visible inside a cage (checked by the preflight probe), minus the ones
/// the plan mounts on purpose.
fn hidden_paths(cfg: &Config, mounts: &[Mount]) -> Vec<String> {
    let h = home();
    let mut hidden: Vec<String> = vec![
        cfg.db_path().display().to_string(),
        cfg.data_dir().join("runs").display().to_string() + "/.probe-other-run",
        h.join(".ssh").display().to_string(),
        h.join(".gnupg").display().to_string(),
        h.join(".pi/agent").display().to_string(),
        h.join(".omp/agent").display().to_string(),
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
    hidden.retain(|hp| !mounts.iter().any(|mm| Path::new(&mm.inside).starts_with(hp) || Path::new(hp).starts_with(&mm.inside) && mm.inside != "/usr"));
    hidden
}

pub fn uncaged_plan(workdir: &Path, agent: Option<AgentPlan>) -> CagePlan {
    let who = match agent.as_ref().map(|a| a.harness.as_str()) {
        Some("omp") => "omp",
        _ => "Pi",
    };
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
        warnings: vec![format!("UNCAGED: {who} runs with all permissions of your user account (all files, devices, network)")],
        must_be_hidden: vec![],
        device_nodes: vec![],
        agent,
        env_extra: vec![],
    }
}

/// The namespace, filesystem and device part of a bwrap argv, up to and including `--chdir`.
fn namespace_args(plan: &CagePlan) -> Vec<OsString> {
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
    // Hardware nodes: the only mounts that allow device access (a plain bind is `nodev`). `-try`
    // because a node may be gone when the cage is built again later (cage-inspect, preflight).
    for d in &plan.device_nodes {
        a.push("--dev-bind-try".into());
        a.push(OsString::from(&d.path));
        a.push(OsString::from(&d.path));
    }
    a.push("--chdir".into());
    a.push(OsString::from(&plan.workdir));
    a
}

/// bwrap argv (without the command to run).
pub fn bwrap_args(cfg: &Config, plan: &CagePlan, run_id: &str, task_id: &str, git_identity: (&str, &str)) -> Vec<OsString> {
    let mut a = namespace_args(plan);
    let h = home();
    a.push("--clearenv".into());
    let term = std::env::var("TERM").unwrap_or_else(|_| "xterm-256color".into());
    let omp_mode = plan.harness() == Harness::Omp;
    let mut envs: Vec<(String, String)> = vec![
        ("PATH".into(), if omp_mode { "/usr/local/bin:/usr/bin:/bin".to_string() } else { format!("{NODE_DIR}/bin:/usr/local/bin:/usr/bin:/bin") }),
        ("HOME".into(), h.display().to_string()),
        ("TERM".into(), term),
        ("COLORTERM".into(), "truecolor".into()),
        ("LANG".into(), "C.UTF-8".into()),
    ];
    if omp_mode {
        envs.push(("PI_CODING_AGENT_DIR".into(), omp::AGENT_DIR_INSIDE.into()));
        envs.push(("PI_BUILD_URL".into(), omp::UPDATE_ORIGIN_DISABLED.into()));
        envs.push(("AGENTBOARD_HARNESS".into(), "omp".into()));
    } else {
        envs.push(("PI_CODING_AGENT_DIR".into(), PI_AGENT_DIR.into()));
        envs.push(("PI_SKIP_VERSION_CHECK".into(), "1".into()));
        envs.push(("PI_TELEMETRY".into(), "0".into()));
    }
    // Plots: system Matplotlib looks for /etc/matplotlibrc, which the cage does not have, and fails
    // on import. A run-local rc file (written into the read-only input dir), a headless backend and a
    // writable config dir let a plot be saved without any setup by the agent.
    envs.push(("MATPLOTLIBRC".into(), IN_DIR.into()));
    envs.push(("MPLBACKEND".into(), "Agg".into()));
    envs.push(("MPLCONFIGDIR".into(), "/tmp/matplotlib".into()));
    envs.extend([
        ("AGENTBOARD_OUT".into(), OUT_DIR.into()),
        ("AGENTBOARD_RUN_ID".into(), run_id.into()),
        ("AGENTBOARD_TASK_ID".into(), task_id.into()),
        ("AGENTBOARD_CAGED".into(), "1".into()),
        ("GIT_AUTHOR_NAME".into(), git_identity.0.into()),
        ("GIT_AUTHOR_EMAIL".into(), git_identity.1.into()),
        ("GIT_COMMITTER_NAME".into(), git_identity.0.into()),
        ("GIT_COMMITTER_EMAIL".into(), git_identity.1.into()),
    ]);
    let _ = cfg;
    envs.extend(plan.env_extra.iter().cloned());
    for (k, v) in envs {
        a.push("--setenv".into());
        a.push(k.into());
        a.push(v.into());
    }
    a
}

/// Isolation probe run inside the cage. `@OWN@` is replaced by the entries bubblewrap itself puts into
/// its /dev (see `devices::CAGE_OWN_DEV`).
const PROBE_SCRIPT: &str = r#"
fail=0
w="$1"; shift
if ! ( : > "$w/.agentboard-probe" ) 2>/dev/null; then echo "PROBE-FAIL workspace not writable: $w"; fail=1; else rm -f "$w/.agentboard-probe"; fi
if [ ! -r /agentboard/in/brief.md ]; then echo "PROBE-FAIL brief not readable"; fail=1; fi
if ( : > /usr/.agentboard-probe ) 2>/dev/null; then echo "PROBE-FAIL /usr is writable"; rm -f /usr/.agentboard-probe; fail=1; fi
for p in "$@"; do
  if [ -e "$p" ]; then echo "PROBE-FAIL visible: $p"; fail=1; fi
done
# /dev is deny-by-default: only the cage's own entries and the planned hardware nodes may exist.
for n in $(ls -A /dev); do
  case " @OWN@ " in *" $n "*) continue ;; esac
  case " $AB_DEV_ALLOW " in *" $n "*) continue ;; esac
  echo "PROBE-FAIL unexpected entry in /dev: $n"; fail=1
done
if [ -n "$(find /dev -type b 2>/dev/null | head -n 1)" ]; then echo "PROBE-FAIL a block device is visible"; fail=1; fi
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
    c.args(args).args(["--setenv", "AB_DEV_ALLOW", &devices::allowed_dev_names(&plan.device_nodes).join(" ")]);
    c.arg("/bin/sh").arg("-c").arg(PROBE_SCRIPT.replace("@OWN@", &devices::CAGE_OWN_DEV.join(" "))).arg("agentboard-probe").arg(&plan.workdir);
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
echo "== devices (/dev inside the cage; block devices: $(find /dev -type b 2>/dev/null | wc -l))"; ls /dev | tr '\n' ' '; echo
echo "== /dev/pts of the cage (its own, not the host's): $(ls /dev/pts 2>&1 | tr '\n' ' ')"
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
