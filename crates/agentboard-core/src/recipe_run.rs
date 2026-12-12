//! Pinning and running recipes: the preview, the fresh fail-closed cage, the resource monitor and the
//! judgement of what came out.
//!
//! The host never executes anything of a candidate or of a recipe. The entry command runs in a bubblewrap
//! cage built for this attempt alone (`cage::recipe_plan`): no network, no hardware devices, no agent
//! program, no credentials, no board database, the candidate and the pinned recipe copy read-only,
//! a private scratch space and an output directory whose size is watched.

use crate::board::{log_event, require_user, Board};
use crate::cage;
use crate::candidate::{self, Candidate};
use crate::db::with_tx;
use crate::error::{AbError, AbResult};
use crate::evidence::{validate_results, AttemptDetail, Counts, NewAttempt, Outcome};
use crate::ids::{new_id, IdKind};
use crate::model::Actor;
use crate::recipe::{self, InputFile, Limits, LoadedRecipe};
use crate::util::{now, sanitize_display};
use crate::{conflict, invalid};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const LOG_TAIL: usize = 16 * 1024;

#[derive(Clone, Debug, Serialize)]
pub struct RecipeInfo {
    pub name: String,
    pub version: String,
    pub path: String,
    pub digest: String,
    pub entry: Vec<String>,
    pub files: usize,
    pub params: Vec<ParamInfo>,
    pub inputs: Vec<String>,
    pub cases: usize,
    pub limits: Limits,
    pub trusted: bool,
    pub approved_by: Option<String>,
    pub approved_at: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PinRow {
    pub name: String,
    pub version: String,
    pub digest: String,
    pub path: String,
    pub approved_at: String,
    pub approved_by: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ParamInfo {
    pub name: String,
    pub ptype: String,
    pub unit: String,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub default: serde_json::Value,
}

#[derive(Clone, Debug, Serialize)]
pub struct CandidateInfo {
    pub id: String,
    pub digest: String,
    pub kind: String,
    pub root: String,
    pub run_id: String,
    pub task_id: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub provisional: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct CagePreview {
    pub network: String,
    pub devices: String,
    pub credentials: String,
    pub database: String,
    pub agent: String,
    pub mounts: Vec<String>,
}

/// What a run would do, shown before it starts. Blockers keep it from starting.
#[derive(Clone, Debug, Serialize)]
pub struct RecipePreview {
    pub recipe: RecipeInfo,
    pub candidate: CandidateInfo,
    pub params: BTreeMap<String, serde_json::Value>,
    pub inputs: Vec<InputFile>,
    pub inputs_digest: String,
    pub inventory_digest: String,
    pub cases: usize,
    pub limits: Limits,
    pub cage: CagePreview,
    pub warnings: Vec<String>,
    pub blockers: Vec<String>,
}

struct Prepared {
    loaded: LoadedRecipe,
    cand: Candidate,
    root: PathBuf,
    params: BTreeMap<String, serde_json::Value>,
    inputs: Vec<InputFile>,
    inputs_digest: String,
    inventory: Vec<String>,
    preview: RecipePreview,
}

fn info_of(b: &Board, l: &LoadedRecipe) -> AbResult<RecipeInfo> {
    let pin: Option<(String, String)> = b.conn.query_row("SELECT approved_by, approved_at FROM recipe_pins WHERE digest=?", [&l.digest], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    Ok(RecipeInfo {
        name: l.def.name.clone(),
        version: l.def.version.clone(),
        path: l.dir.display().to_string(),
        digest: l.digest.clone(),
        entry: l.def.entry.clone(),
        files: l.files.len(),
        params: l.def.params.iter().map(|p| ParamInfo { name: p.name.clone(), ptype: p.ptype.clone(), unit: p.unit.clone(), min: p.min, max: p.max, default: serde_json::to_value(&p.default).unwrap_or_default() }).collect(),
        inputs: l.def.inputs.clone(),
        cases: l.def.inventory().len(),
        limits: l.def.limits.clone(),
        trusted: pin.is_some(),
        approved_by: pin.as_ref().map(|p| p.0.clone()),
        approved_at: pin.map(|p| p.1),
    })
}

impl Board {
    /// A recipe given as a directory, or as a name below `<data>/recipes/`.
    pub fn resolve_recipe_dir(&self, arg: &str) -> AbResult<PathBuf> {
        let p = Path::new(arg);
        if arg.contains('/') || p.exists() {
            return Ok(p.to_path_buf());
        }
        if arg.is_empty() || arg.starts_with('.') {
            return Err(invalid!("'{arg}' is not a recipe directory or a recipe name"));
        }
        Ok(self.cfg.data_dir().join("recipes").join(arg))
    }

    /// Read a recipe and say whether the owner pinned exactly these files.
    pub fn recipe_info(&self, arg: &str) -> AbResult<RecipeInfo> {
        let l = recipe::load(&self.resolve_recipe_dir(arg)?)?;
        info_of(self, &l)
    }

    /// Pin the recipe as it is now: the sha256 of its files. The owner's action, no prompt: the caller shows
    /// `RecipeInfo` (name, version, entry, digest) with it.
    pub fn approve_recipe(&self, actor: &Actor, arg: &str) -> AbResult<RecipeInfo> {
        require_user(actor, "approving a recipe")?;
        let l = recipe::load(&self.resolve_recipe_dir(arg)?)?;
        with_tx(&self.conn, |c| {
            c.execute(
                "INSERT OR IGNORE INTO recipe_pins (digest,name,version,path,entry,approved_at,approved_by) VALUES (?,?,?,?,?,?,?)",
                params![l.digest, l.def.name, l.def.version, l.dir.display().to_string(), serde_json::to_string(&l.def.entry)?, now(), actor.label()],
            )?;
            log_event(c, &actor.label(), None, None, None, "recipe.approved", &format!("{} {} {}", l.def.name, l.def.version, &l.digest[..16]), serde_json::json!({"recipe_digest": l.digest, "path": l.dir.display().to_string()}))?;
            Ok(())
        })?;
        info_of(self, &l)
    }

    pub fn list_recipe_pins(&self) -> AbResult<Vec<PinRow>> {
        let mut st = self.conn.prepare("SELECT name,version,digest,path,approved_at,approved_by FROM recipe_pins ORDER BY approved_at DESC, rowid DESC")?;
        let v = st.query_map([], |r| Ok(PinRow { name: r.get(0)?, version: r.get(1)?, digest: r.get(2)?, path: r.get(3)?, approved_at: r.get(4)?, approved_by: r.get(5)? }))?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// The candidate a recipe runs on: a run id (its work now), a candidate id, or a candidate digest (at least
    /// 12 hex characters). A stored candidate must still describe the work folder exactly.
    fn resolve_candidate(&self, spec: &str) -> AbResult<(Candidate, PathBuf)> {
        let cand = if spec.starts_with("r-") {
            let run = self.get_run(spec)?;
            self.capture_run_candidate(&run, "recipe")?
        } else if spec.starts_with("c-") {
            self.get_candidate(spec)?
        } else if spec.len() >= 12 && spec.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
            let like = format!("{spec}%");
            let id: Option<String> = self.conn.query_row("SELECT id FROM candidates WHERE digest LIKE ? ORDER BY captured_at DESC, rowid DESC LIMIT 1", [&like], |r| r.get(0)).optional()?;
            self.get_candidate(&id.ok_or_else(|| AbError::NotFound(format!("no stored candidate with digest {spec}")))?)?
        } else {
            return Err(invalid!("candidate must be a run id (r-...), a candidate id (c-...) or a candidate digest of at least 12 hex characters"));
        };
        let root = PathBuf::from(&cand.capture.root);
        let live = candidate::capture_dir(&root, &candidate::Limits::default())?;
        if live.digest != cand.capture.digest {
            return Err(conflict!("the work in {} changed since candidate {} was captured (digest {} then, {} now); name the run to capture its work as it is now", root.display(), cand.id, &cand.capture.digest[..12], &live.digest[..12]));
        }
        Ok((cand, root))
    }

    fn prepare_recipe(&self, recipe_arg: &str, candidate_spec: &str, given: &[(String, String)]) -> AbResult<Prepared> {
        let loaded = recipe::load(&self.resolve_recipe_dir(recipe_arg)?)?;
        let info = info_of(self, &loaded)?;
        let params = loaded.def.resolve_params(given)?;
        let (cand, root) = self.resolve_candidate(candidate_spec)?;
        let run = self.get_run(&cand.run_id)?;
        let (inputs, problems) = recipe::collect_inputs(&root, &loaded.def.inputs);
        let inputs_digest = recipe::inputs_digest(&inputs);
        let inventory = loaded.def.inventory();
        let mut blockers = vec![];
        let mut warnings = vec![];
        if !info.trusted {
            blockers.push(format!("recipe {} {} is untrusted: these files were never pinned (or changed since); review them, then `agentboard recipe approve {}`", info.name, info.version, info.path));
        }
        blockers.extend(problems);
        if run.status.is_active() {
            warnings.push("the run is still live: if its work changes while the recipe runs, the attempt is recorded as unknown".into());
        }
        if self.cfg.cage.bwrap.as_os_str().is_empty() || !self.cfg.cage.bwrap.exists() {
            blockers.push(format!("cannot run without the cage: {} does not exist", self.cfg.cage.bwrap.display()));
        }
        let cage_plan = cage::recipe_plan(&cage::RecipePlanInput { cfg: &self.cfg, candidate_root: &root, recipe_dir: Path::new("<staged recipe>"), in_dir: Path::new("<params>"), out_dir: Path::new("<output>"), scratch_dir: Path::new("<scratch>") });
        let preview = RecipePreview {
            recipe: info,
            candidate: CandidateInfo { id: cand.id.clone(), digest: cand.capture.digest.clone(), kind: cand.capture.kind.clone(), root: root.display().to_string(), run_id: cand.run_id.clone(), task_id: cand.task_id.clone(), branch: cand.capture.branch.clone(), head: cand.capture.head.clone(), provisional: run.status.is_active() },
            params: params.clone(),
            inputs: inputs.clone(),
            inputs_digest: inputs_digest.clone(),
            inventory_digest: recipe::inventory_digest(&inventory),
            cases: inventory.len(),
            limits: loaded.def.limits.clone(),
            cage: CagePreview {
                network: "none".into(),
                devices: "none".into(),
                credentials: "none (no login, no token, no key file, empty home)".into(),
                database: "not visible".into(),
                agent: "none".into(),
                mounts: cage_plan.mounts.iter().map(|m| format!("{} -> {} ({})", m.host, m.inside, if m.writable { "writable" } else { "read-only" })).collect(),
            },
            warnings,
            blockers,
        };
        Ok(Prepared { loaded, cand, root, params, inputs, inputs_digest, inventory, preview })
    }

    /// What a run of `recipe_arg` on `candidate_spec` would do. Starts nothing.
    pub fn recipe_preview(&self, recipe_arg: &str, candidate_spec: &str, given: &[(String, String)]) -> AbResult<RecipePreview> {
        Ok(self.prepare_recipe(recipe_arg, candidate_spec, given)?.preview)
    }

    /// Run the recipe offline in a fresh cage and store the attempt. The owner's action: no model, no prompt.
    /// A deliberate repeat is a new attempt with a new id.
    pub fn run_recipe(&self, actor: &Actor, recipe_arg: &str, candidate_spec: &str, given: &[(String, String)]) -> AbResult<AttemptDetail> {
        require_user(actor, "running a recipe")?;
        let p = self.prepare_recipe(recipe_arg, candidate_spec, given)?;
        if !p.preview.blockers.is_empty() {
            return Err(conflict!("cannot run: {}", p.preview.blockers.join("; ")));
        }
        let cand = p.cand.clone();
        let id = new_id(IdKind::Attempt);
        let dir = self.cfg.data_dir().join("recipe-runs").join(&id);
        let (recipe_dir, in_dir, out_dir, scratch) = (dir.join("recipe"), dir.join("in"), dir.join("out"), dir.join("scratch"));
        for d in [&recipe_dir, &in_dir, &out_dir, &scratch, &scratch.join("mpl")] {
            std::fs::create_dir_all(d)?;
        }
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        p.loaded.stage(&recipe_dir)?;
        std::fs::write(in_dir.join("params.json"), serde_json::to_string_pretty(&p.params)?)?;
        std::fs::write(scratch.join("matplotlibrc"), "backend: Agg\n")?;
        let plan = cage::recipe_plan(&cage::RecipePlanInput { cfg: &self.cfg, candidate_root: &p.root, recipe_dir: &recipe_dir, in_dir: &in_dir, out_dir: &out_dir, scratch_dir: &scratch });
        let environment = environment_info(&self.cfg.cage.bwrap);
        let dir_s = dir.display().to_string();
        let inv_digest = p.preview.inventory_digest.clone();
        self.insert_attempt(actor, &NewAttempt {
            id: &id, project_id: &cand.project_id, task_id: &cand.task_id, run_id: &cand.run_id, candidate_id: &cand.id, candidate_digest: &cand.capture.digest,
            recipe_name: &p.loaded.def.name, recipe_version: &p.loaded.def.version, recipe_digest: &p.loaded.digest, recipe_path: &p.preview.recipe.path,
            entry: &p.loaded.def.entry, parameters: &p.params, inputs: &p.inputs, inputs_digest: &p.inputs_digest, inventory: &p.inventory, inventory_digest: &inv_digest,
            limits: &p.loaded.def.limits, environment: &environment, dir: &dir_s, started_by: &actor.label(),
        })?;

        let probe = cage::recipe_preflight(&self.cfg, &plan);
        let outcome = if !probe.ok {
            let rows = validate_results(&p.loaded.def, &p.inventory, "", &out_dir).rows;
            Outcome { status: "unknown", reason: format!("the cage probe failed, nothing was run: {}", sanitize_display(&probe.output)), exit_code: None, anomalies: vec![], log: String::new(), rows }
        } else {
            self.execute_and_judge(&p, &plan, &out_dir)
        };
        let _ = std::fs::remove_dir_all(&scratch);
        self.finish_attempt(actor, &id, outcome)?;
        self.attempt_detail(&id)
    }

    fn execute_and_judge(&self, p: &Prepared, plan: &cage::CagePlan, out_dir: &Path) -> Outcome {
        let def = &p.loaded.def;
        let exec = match execute(&self.cfg.cage.bwrap, plan, &def.entry, &def.limits, out_dir) {
            Ok(e) => e,
            Err(e) => {
                let rows = validate_results(def, &p.inventory, "", out_dir).rows;
                return Outcome { status: "unknown", reason: format!("the recipe could not be started: {e}"), exit_code: None, anomalies: vec![], log: String::new(), rows };
            }
        };
        let mut unknown: Vec<String> = vec![];
        let mut incomplete: Vec<String> = vec![];
        // the candidate must be exactly what it was when the run started
        match candidate::capture_dir(&p.root, &candidate::Limits::default()) {
            Ok(after) if after.digest == p.cand.capture.digest => {}
            Ok(after) => unknown.push(format!("the candidate's work changed while the recipe ran (digest {} before, {} after)", &p.cand.capture.digest[..12], &after.digest[..12])),
            Err(e) => unknown.push(format!("the candidate could not be read again after the run: {e}")),
        }
        let text = read_results(out_dir, def.limits.max_output_bytes());
        let (text, missing_file) = match text {
            Ok(t) => (t, false),
            Err(e) => {
                incomplete.push(format!("results.jsonl: {e}"));
                (String::new(), true)
            }
        };
        let v = validate_results(def, &p.inventory, &text, out_dir);
        if let Some(why) = &exec.killed {
            incomplete.push(why.clone());
        }
        match (exec.status.code(), exec.status.signal()) {
            (Some(0), _) => {}
            (Some(c), _) => incomplete.push(format!("exit status {c}")),
            (None, Some(sig)) if exec.killed.is_none() => incomplete.push(match sig {
                24 => "killed by SIGXCPU: CPU time limit exceeded".to_string(),
                25 => "killed by SIGXFSZ: a file grew over the output size limit".to_string(),
                9 => "killed by SIGKILL (memory limit of the host or the cage)".to_string(),
                s => format!("killed by signal {s}"),
            }),
            _ => {}
        }
        let counts = Counts::of(&v.rows.iter().map(|r| r.row.clone()).collect::<Vec<_>>());
        if !missing_file && (counts.ok + counts.failed != counts.expected || !v.anomalies.is_empty()) {
            let mut bits = vec![];
            for (n, label) in [(counts.missing, "missing"), (counts.invalid, "invalid"), (counts.duplicate, "duplicate")] {
                if n > 0 {
                    bits.push(format!("{n} {label}"));
                }
            }
            if !v.anomalies.is_empty() {
                bits.push(format!("{} line(s) or id(s) the contract does not allow", v.anomalies.len()));
            }
            incomplete.push(format!("the case inventory is not satisfied: {}", bits.join(", ")));
        }
        let (status, reasons) = if !unknown.is_empty() {
            let mut r = unknown;
            r.extend(incomplete);
            ("unknown", r)
        } else if !incomplete.is_empty() {
            ("incomplete", incomplete)
        } else {
            ("complete", vec![])
        };
        let mut log = String::new();
        if !exec.stdout.is_empty() {
            log.push_str(&format!("stdout (tail):\n{}\n", sanitize_display(&exec.stdout)));
        }
        if !exec.stderr.is_empty() {
            log.push_str(&format!("stderr (tail):\n{}\n", sanitize_display(&exec.stderr)));
        }
        Outcome { status, reason: reasons.join("; "), exit_code: exec.status.code().map(|c| c as i64), anomalies: v.anomalies, log, rows: v.rows }
    }
}

fn environment_info(bwrap: &Path) -> serde_json::Value {
    let bw = Command::new(bwrap).arg("--version").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let mut u: libc::utsname = unsafe { std::mem::zeroed() };
    let kernel = if unsafe { libc::uname(&mut u) } == 0 {
        let f = |a: &[libc::c_char]| a.iter().take_while(|c| **c != 0).map(|c| *c as u8 as char).collect::<String>();
        format!("{} {} {}", f(&u.sysname), f(&u.release), f(&u.machine))
    } else {
        String::new()
    };
    serde_json::json!({
        "agentboard": env!("CARGO_PKG_VERSION"),
        "bwrap": bw,
        "kernel": kernel,
        "cage": {"network": false, "devices": "none", "agent": "none", "credentials": "none", "database": "not visible", "probe": "passed"},
    })
}

fn read_results(out: &Path, max: u64) -> Result<String, String> {
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(out.join("results.jsonl")).map_err(|e| format!("not readable ({e})"))?;
    let meta = f.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("is not a regular file".into());
    }
    if meta.len() > max {
        return Err(format!("is {} bytes, over the {max} byte output limit; not read", meta.len()));
    }
    let mut data = vec![];
    f.take(max + 1).read_to_end(&mut data).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&data).to_string())
}

// ------------------------------------------------------------------ execution

struct Exec {
    status: std::process::ExitStatus,
    /// Why the monitor killed the process group, if it did.
    killed: Option<String>,
    stdout: String,
    stderr: String,
}

/// One snapshot of the cage's process tree (descendants of the bubblewrap process).
struct Tree {
    /// Processes without bubblewrap's own helpers.
    processes: u64,
    rss_bytes: u64,
    cpu_seconds: f64,
}

fn tree_of(root: i64) -> Tree {
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(1) as u64;
    let tck = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
    struct P {
        ppid: i64,
        comm: String,
        ticks: u64,
        rss: u64,
    }
    let mut all: BTreeMap<i64, P> = BTreeMap::new();
    if let Ok(rd) = std::fs::read_dir("/proc") {
        for e in rd.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<i64>().ok()) else { continue };
            let Ok(s) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
            let (Some(open), Some(close)) = (s.find('('), s.rfind(')')) else { continue };
            let comm = s[open + 1..close].to_string();
            let f: Vec<&str> = s[close + 1..].split_whitespace().collect();
            let num = |i: usize| f.get(i).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
            all.insert(pid, P { ppid: f.get(1).and_then(|x| x.parse().ok()).unwrap_or(0), comm, ticks: num(11) + num(12) + num(13) + num(14), rss: num(21) });
        }
    }
    let mut members = vec![root];
    let mut i = 0;
    while i < members.len() {
        let cur = members[i];
        for (pid, p) in &all {
            if p.ppid == cur && !members.contains(pid) {
                members.push(*pid);
            }
        }
        i += 1;
    }
    let mut t = Tree { processes: 0, rss_bytes: 0, cpu_seconds: 0.0 };
    for pid in members {
        if let Some(p) = all.get(&pid) {
            if p.comm != "bwrap" {
                t.processes += 1;
            }
            t.rss_bytes += p.rss * page;
            t.cpu_seconds += p.ticks as f64 / tck;
        }
    }
    t
}

fn dir_size(dir: &Path, cap: u64) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
            if m.is_dir() {
                stack.push(e.path());
            } else {
                total += m.len();
                if total > cap {
                    return total;
                }
            }
        }
    }
    total
}

fn drain(mut r: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut tail: Vec<u8> = vec![];
        let mut buf = [0u8; 8192];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    tail.extend_from_slice(&buf[..n]);
                    if tail.len() > LOG_TAIL * 2 {
                        let cut = tail.len() - LOG_TAIL;
                        tail.drain(..cut);
                    }
                }
            }
        }
        if tail.len() > LOG_TAIL {
            let cut = tail.len() - LOG_TAIL;
            tail.drain(..cut);
        }
        tail
    })
}

fn execute(bwrap: &Path, plan: &cage::CagePlan, entry: &[String], limits: &Limits, out_dir: &Path) -> Result<Exec, String> {
    let mut cmd = Command::new(bwrap);
    cmd.args(cage::recipe_bwrap_args(plan)).args(entry).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let (cpu, fsize) = (limits.cpu_seconds, limits.max_output_bytes());
    unsafe {
        cmd.pre_exec(move || {
            // own session and process group: the monitor kills the whole group
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            let set = |res: libc::__rlimit_resource_t, soft: u64, hard: u64| libc::setrlimit(res, &libc::rlimit { rlim_cur: soft as libc::rlim_t, rlim_max: hard as libc::rlim_t });
            set(libc::RLIMIT_CPU, cpu, cpu + 1);
            set(libc::RLIMIT_FSIZE, fsize, fsize);
            set(libc::RLIMIT_CORE, 0, 0);
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| format!("cannot execute {}: {e}", bwrap.display()))?;
    let pid = child.id() as i64;
    let (t_out, t_err) = (drain(child.stdout.take().expect("piped")), drain(child.stderr.take().expect("piped")));
    let start = Instant::now();
    let wall = Duration::from_secs(limits.wall_seconds);
    let mut last_scan = Instant::now() - Duration::from_secs(1);
    let mut killed: Option<String> = None;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {}
            Err(e) => return Err(format!("waiting for the recipe: {e}")),
        }
        if killed.is_none() {
            let why = if start.elapsed() >= wall {
                Some(format!("wall-time limit of {} s exceeded; the process group was killed", limits.wall_seconds))
            } else if last_scan.elapsed() >= Duration::from_millis(100) {
                last_scan = Instant::now();
                let t = tree_of(pid);
                if t.processes > limits.processes {
                    Some(format!("process limit of {} exceeded ({} running); the process group was killed", limits.processes, t.processes))
                } else if t.rss_bytes > limits.memory_mb * 1024 * 1024 {
                    Some(format!("memory limit of {} MB exceeded ({} MB resident); the process group was killed", limits.memory_mb, t.rss_bytes / 1024 / 1024))
                } else if t.cpu_seconds > limits.cpu_seconds as f64 {
                    Some(format!("CPU time limit of {} s exceeded; the process group was killed", limits.cpu_seconds))
                } else if dir_size(out_dir, limits.max_output_bytes()) > limits.max_output_bytes() {
                    Some(format!("output limit of {} MB exceeded; the process group was killed", limits.max_output_mb))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(w) = why {
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
                killed = Some(w);
            }
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    // whatever is left of the group (the cage's PID namespace ends with its init) is gone with the group
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
    let stdout = String::from_utf8_lossy(&t_out.join().unwrap_or_default()).to_string();
    let stderr = String::from_utf8_lossy(&t_err.join().unwrap_or_default()).to_string();
    // a final size check: a recipe that wrote past the limit just before it exited is also over it
    if killed.is_none() && dir_size(out_dir, limits.max_output_bytes()) > limits.max_output_bytes() {
        killed = Some(format!("output limit of {} MB exceeded", limits.max_output_mb));
    }
    Ok(Exec { status, killed, stdout, stderr })
}
