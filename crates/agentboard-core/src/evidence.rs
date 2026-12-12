//! Evidence of recipe attempts: validation of `results.jsonl` against the recipe's contract, storage of
//! attempts, case rows and artifacts, the owner's links from reported tests to attempts, and the paired
//! comparison of two attempts.
//!
//! Rules that never bend: only a row that passes the contract counts as `ok` or `failed`; a missing,
//! duplicated, wrong or non-finite row is never counted as a success and never leaves the denominator;
//! a verifier failure is `unknown`, a violated contract is `incomplete`, neither is a pass or a fail.
//! The board prints counts and rows. It writes no summary sentence about the numbers.

use crate::board::{log_event, require_user, Board};
use crate::db::with_tx;
use crate::error::{AbError, AbResult};
use crate::ids::{check_id, IdKind};
use crate::model::Actor;
use crate::recipe::{self, InputFile, Limits, RecipeDef};
use crate::sha256::hex_of;
use crate::util::now;
use crate::{conflict, invalid};
use rusqlite::{params, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

pub const MAX_ARTIFACT_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_ARTIFACTS_PER_ROW: usize = 20;
pub const MAX_PNG_SIDE: u32 = 4096;
pub const MAX_NOTE: usize = 500;

// ---------------------------------------------------------------- data

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaseValue {
    pub value: f64,
    pub unit: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRef {
    /// Path inside the attempt's output directory, as the recipe named it.
    pub path: String,
    pub sha256: String,
    pub size: u64,
    /// `png` | `csv` | `json` | `text` | `svg` | `other`. Only `png` is ever drawn.
    pub format: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaseRow {
    pub case_id: String,
    /// `ok` | `failed` (as the recipe reported, row valid) | `missing` | `invalid` | `duplicate`
    pub status: String,
    pub values: BTreeMap<String, CaseValue>,
    pub artifacts: Vec<ArtifactRef>,
    pub note: String,
}

impl CaseRow {
    /// Order of the table: what needs the owner's eye first.
    pub fn rank(&self) -> u8 {
        match self.status.as_str() {
            "missing" => 0,
            "invalid" => 1,
            "duplicate" => 2,
            "failed" => 3,
            _ => 4,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Counts {
    pub expected: usize,
    pub ok: usize,
    pub failed: usize,
    pub missing: usize,
    pub invalid: usize,
    pub duplicate: usize,
}

impl Counts {
    pub fn of(rows: &[CaseRow]) -> Counts {
        let n = |s: &str| rows.iter().filter(|r| r.status == s).count();
        Counts { expected: rows.len(), ok: n("ok"), failed: n("failed"), missing: n("missing"), invalid: n("invalid"), duplicate: n("duplicate") }
    }
    /// "23 of 30 cases ok, 2 failed, 5 missing" (invalid and duplicate rows are added when there are any).
    pub fn line(&self) -> String {
        let mut s = format!("{} of {} cases ok, {} failed, {} missing", self.ok, self.expected, self.failed, self.missing);
        if self.invalid > 0 {
            s.push_str(&format!(", {} invalid", self.invalid));
        }
        if self.duplicate > 0 {
            s.push_str(&format!(", {} duplicate", self.duplicate));
        }
        s
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Attempt {
    pub id: String,
    pub project_id: String,
    pub task_id: String,
    pub run_id: String,
    pub candidate_id: String,
    pub candidate_digest: String,
    pub recipe_name: String,
    pub recipe_version: String,
    pub recipe_digest: String,
    pub recipe_path: String,
    pub entry: Vec<String>,
    pub parameters: BTreeMap<String, serde_json::Value>,
    pub inputs: Vec<InputFile>,
    pub inputs_digest: String,
    pub inventory: Vec<String>,
    pub inventory_digest: String,
    pub limits: Limits,
    pub environment: serde_json::Value,
    /// `running` | `complete` | `incomplete` | `unknown`. `complete` says the contract held (exit status,
    /// inventory, rows); the case statuses say what the recipe measured.
    pub status: String,
    pub reason: String,
    pub exit_code: Option<i64>,
    /// Lines of `results.jsonl` and ids the contract does not allow, and other oddities, as found.
    pub anomalies: Vec<String>,
    /// Tail of what the recipe printed (untrusted text).
    pub log: String,
    pub dir: String,
    pub started_by: String,
    pub started_at: String,
    pub ended_at: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct AttemptDetail {
    pub attempt: Attempt,
    /// Missing, invalid, duplicate and failed cases first, then the rest.
    pub cases: Vec<CaseRow>,
    pub counts: Counts,
}

/// One line per attempt for lists (the review panel, `recipe attempts`).
#[derive(Clone, Debug, Serialize)]
pub struct AttemptBrief {
    pub id: String,
    pub recipe_name: String,
    pub recipe_version: String,
    pub status: String,
    pub reason: String,
    pub candidate_digest: String,
    pub run_id: String,
    pub parameters: BTreeMap<String, serde_json::Value>,
    pub counts: Counts,
    pub started_at: String,
    pub started_by: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct TestLink {
    pub report_id: String,
    pub index: usize,
    pub attempt_id: String,
    /// `open` | `accepted` | `disputed`: the owner's word about whether this attempt covers the reported test.
    pub disposition: String,
    pub linked_by: String,
    pub linked_at: String,
}

// ---------------------------------------------------------------- validation

/// What the validator found, before anything is stored.
pub struct ArtifactDraft {
    pub art: ArtifactRef,
    pub source: PathBuf,
}

pub struct RowDraft {
    pub row: CaseRow,
    pub drafts: Vec<ArtifactDraft>,
}

pub struct Validated {
    pub rows: Vec<RowDraft>,
    pub anomalies: Vec<String>,
}

/// JSON allows no NaN/Infinity, but Python and others write them. Replace such bare tokens by a string so
/// the line still parses and the value is judged "not a finite number" instead of the whole row vanishing.
fn tame_non_finite(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_str = false;
    let mut it = line.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if in_str {
            out.push(c);
            if c == '\\' {
                if let Some((_, n)) = it.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            continue;
        }
        let rest = &line[i..];
        if let Some(t) = ["-Infinity", "Infinity", "NaN"].iter().find(|t| rest.starts_with(**t)) {
            out.push_str("\"non-finite\"");
            for _ in 1..t.len() {
                it.next();
            }
            continue;
        }
        out.push(c);
    }
    out
}

fn png_dims(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 24 || &data[..8] != b"\x89PNG\r\n\x1a\n" || &data[12..16] != b"IHDR" {
        return None;
    }
    Some((u32::from_be_bytes(data[16..20].try_into().ok()?), u32::from_be_bytes(data[20..24].try_into().ok()?)))
}

/// Read one artifact of the recipe's output directory: a relative plain path, a regular file really below
/// `out`, no symlink, bounded size. Returns its description.
fn check_artifact(out: &Path, rel: &str) -> Result<ArtifactDraft, String> {
    let p = Path::new(rel);
    if rel.is_empty() || rel.len() > 200 || p.is_absolute() || p.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(format!("artifact path '{}' must be relative, without . or ..", recipe_clip(rel)));
    }
    let root = std::fs::canonicalize(out).map_err(|e| format!("output directory: {e}"))?;
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(root.join(p)).map_err(|_| format!("artifact {rel} is not a regular file in the output directory"))?;
    let meta = f.metadata().map_err(|e| format!("artifact {rel}: {e}"))?;
    if !meta.is_file() {
        return Err(format!("artifact {rel} is not a regular file"));
    }
    {
        use std::os::fd::AsRawFd;
        let real = std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).map_err(|e| format!("artifact {rel}: {e}"))?;
        if !real.starts_with(&root) {
            return Err(format!("artifact {rel} resolves outside the output directory"));
        }
    }
    if meta.len() > MAX_ARTIFACT_BYTES {
        return Err(format!("artifact {rel} is {} bytes, over the {MAX_ARTIFACT_BYTES} byte limit", meta.len()));
    }
    let mut data = vec![];
    f.take(MAX_ARTIFACT_BYTES + 1).read_to_end(&mut data).map_err(|e| format!("artifact {rel}: {e}"))?;
    let lower = rel.to_ascii_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or("");
    let format = match ext {
        "png" => match png_dims(&data) {
            None => return Err(format!("artifact {rel} is named .png but is not a PNG file")),
            Some((w, h)) if w > MAX_PNG_SIDE || h > MAX_PNG_SIDE || w == 0 || h == 0 => return Err(format!("artifact {rel} is {w} x {h} pixels, over the {MAX_PNG_SIDE} x {MAX_PNG_SIDE} limit")),
            Some(_) => "png",
        },
        "csv" => "csv",
        "json" | "jsonl" => "json",
        "txt" | "log" => "text",
        "svg" => "svg",
        _ => "other",
    };
    Ok(ArtifactDraft { art: ArtifactRef { path: rel.to_string(), sha256: hex_of(&data), size: data.len() as u64, format: format.into() }, source: root.join(p) })
}

fn recipe_clip(s: &str) -> String {
    crate::util::clip(&crate::util::one_line(s), 80)
}

/// Judge one parsed row of the results file. `Err` makes the case `invalid`.
struct Judged {
    status: String,
    values: BTreeMap<String, CaseValue>,
    drafts: Vec<ArtifactDraft>,
    note: String,
}

fn judge_row(def: &RecipeDef, v: &serde_json::Value, out: &Path) -> Result<Judged, String> {
    let status = match v.get("status").and_then(|s| s.as_str()) {
        Some("ok") => "ok",
        Some("failed") => "failed",
        other => return Err(format!("status must be \"ok\" or \"failed\", got {}", other.map(|s| format!("\"{}\"", recipe_clip(s))).unwrap_or_else(|| "nothing".into()))),
    };
    let mut values = BTreeMap::new();
    match v.get("values") {
        None | Some(serde_json::Value::Null) => {}
        Some(serde_json::Value::Object(m)) => {
            for (name, item) in m {
                let Some(def_v) = def.values.iter().find(|d| &d.name == name) else {
                    return Err(format!("value '{}' is not in the output contract", recipe_clip(name)));
                };
                let num = item.get("value").and_then(|x| x.as_f64());
                let unit = item.get("unit").and_then(|x| x.as_str());
                let (Some(num), Some(unit)) = (num, unit) else {
                    return Err(format!("value '{name}' must be {{\"value\": <finite number>, \"unit\": <text>}} (not a finite number, or no unit)"));
                };
                if !num.is_finite() {
                    return Err(format!("value '{name}' is not finite"));
                }
                if unit != def_v.unit {
                    return Err(format!("value '{name}' has unit '{}', the contract says '{}'", recipe_clip(unit), def_v.unit));
                }
                values.insert(name.clone(), CaseValue { value: num, unit: unit.to_string() });
            }
        }
        Some(_) => return Err("values must be an object".into()),
    }
    if status == "ok" {
        for d in &def.values {
            if !values.contains_key(&d.name) {
                return Err(format!("an ok row must carry value '{}'", d.name));
            }
        }
    }
    let mut drafts = vec![];
    match v.get("artifacts") {
        None | Some(serde_json::Value::Null) => {}
        Some(serde_json::Value::Array(a)) => {
            if a.len() > MAX_ARTIFACTS_PER_ROW {
                return Err(format!("more than {MAX_ARTIFACTS_PER_ROW} artifacts in one row"));
            }
            for item in a {
                let Some(p) = item.as_str() else { return Err("artifacts must be a list of paths".into()) };
                drafts.push(check_artifact(out, p)?);
            }
        }
        Some(_) => return Err("artifacts must be a list of paths".into()),
    }
    let note = match v.get("note") {
        None | Some(serde_json::Value::Null) => String::new(),
        Some(serde_json::Value::String(s)) => crate::util::clip(&crate::util::one_line(s), MAX_NOTE),
        Some(_) => return Err("note must be text".into()),
    };
    Ok(Judged { status: status.to_string(), values, drafts, note })
}

/// Validate the text of `results.jsonl` against the recipe's contract and the expected inventory.
/// Every expected case gets exactly one row; nothing is guessed.
pub fn validate_results(def: &RecipeDef, inventory: &[String], text: &str, out: &Path) -> Validated {
    let mut anomalies = vec![];
    let mut seen: BTreeMap<String, Vec<(usize, serde_json::Value)>> = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let n = n + 1;
        if line.trim().is_empty() {
            continue;
        }
        let v: serde_json::Value = match serde_json::from_str(line).or_else(|_| serde_json::from_str(&tame_non_finite(line))) {
            Ok(v) => v,
            Err(e) => {
                anomalies.push(format!("line {n}: not valid JSON ({e})"));
                continue;
            }
        };
        let Some(id) = v.get("case_id").and_then(|x| x.as_str()) else {
            anomalies.push(format!("line {n}: no case_id"));
            continue;
        };
        if !recipe::case_id_ok(id) {
            anomalies.push(format!("line {n}: '{}' is not a valid case id", recipe_clip(id)));
            continue;
        }
        if !inventory.iter().any(|i| i == id) {
            anomalies.push(format!("line {n}: case id '{id}' is not in the expected inventory"));
            continue;
        }
        seen.entry(id.to_string()).or_default().push((n, v));
    }
    let mut rows = vec![];
    for id in inventory {
        let blank = |status: &str, note: String| RowDraft { row: CaseRow { case_id: id.clone(), status: status.into(), values: BTreeMap::new(), artifacts: vec![], note }, drafts: vec![] };
        match seen.get(id).map(|v| v.as_slice()) {
            None | Some([]) => rows.push(blank("missing", "no row for this case".into())),
            Some([(_, v)]) => match judge_row(def, v, out) {
                Ok(j) => rows.push(RowDraft { row: CaseRow { case_id: id.clone(), status: j.status, values: j.values, artifacts: j.drafts.iter().map(|d| d.art.clone()).collect(), note: j.note }, drafts: j.drafts }),
                Err(why) => rows.push(blank("invalid", why)),
            },
            Some(many) => rows.push(blank("duplicate", format!("{} rows for this case (lines {}); none of them counts", many.len(), many.iter().map(|(n, _)| n.to_string()).collect::<Vec<_>>().join(", ")))),
        }
    }
    Validated { rows, anomalies }
}

// ---------------------------------------------------------------- storage

fn row_attempt(r: &Row) -> rusqlite::Result<Attempt> {
    let js = |c: &str| -> rusqlite::Result<serde_json::Value> { Ok(serde_json::from_str(&r.get::<_, String>(c)?).unwrap_or(serde_json::Value::Null)) };
    let from = js;
    let mut a = Attempt {
        id: r.get("id")?,
        project_id: r.get("project_id")?,
        task_id: r.get("task_id")?,
        run_id: r.get("run_id")?,
        candidate_id: r.get("candidate_id")?,
        candidate_digest: r.get("candidate_digest")?,
        recipe_name: r.get("recipe_name")?,
        recipe_version: r.get("recipe_version")?,
        recipe_digest: r.get("recipe_digest")?,
        recipe_path: r.get("recipe_path")?,
        entry: serde_json::from_value(from("entry")?).unwrap_or_default(),
        parameters: serde_json::from_value(from("parameters")?).unwrap_or_default(),
        inputs: serde_json::from_value(from("inputs")?).unwrap_or_default(),
        inputs_digest: r.get("inputs_digest")?,
        inventory: serde_json::from_value(from("inventory")?).unwrap_or_default(),
        inventory_digest: r.get("inventory_digest")?,
        limits: serde_json::from_value(from("limits")?).unwrap_or_default(),
        environment: from("environment")?,
        status: r.get("status")?,
        reason: r.get("reason")?,
        exit_code: r.get("exit_code")?,
        anomalies: serde_json::from_value(from("anomalies")?).unwrap_or_default(),
        log: r.get("log")?,
        dir: r.get("dir")?,
        started_by: r.get("started_by")?,
        started_at: r.get("started_at")?,
        ended_at: r.get("ended_at")?,
    };
    // An attempt whose verifying process is gone without a recorded result is `unknown`, never pending forever.
    if a.status == "running" {
        let live = crate::procinfo::liveness(r.get::<_, Option<String>>("boot_id")?.as_deref(), r.get("pid")?, r.get("pid_starttime")?);
        if live == crate::procinfo::Liveness::Gone {
            a.status = "unknown".into();
            a.reason = "the process that ran this attempt ended without recording a result".into();
        }
    }
    Ok(a)
}

fn row_case(r: &Row) -> rusqlite::Result<CaseRow> {
    let js = |c: &str| -> rusqlite::Result<serde_json::Value> { Ok(serde_json::from_str(&r.get::<_, String>(c)?).unwrap_or(serde_json::Value::Null)) };
    Ok(CaseRow {
        case_id: r.get("case_id")?,
        status: r.get("status")?,
        values: serde_json::from_value(js("vals")?).unwrap_or_default(),
        artifacts: serde_json::from_value(js("artifacts")?).unwrap_or_default(),
        note: r.get("note")?,
    })
}

/// Everything known when an attempt starts. The row is written first (status `running`), so a crash leaves a
/// visible `unknown` attempt and not nothing.
pub struct NewAttempt<'a> {
    pub id: &'a str,
    pub project_id: &'a str,
    pub task_id: &'a str,
    pub run_id: &'a str,
    pub candidate_id: &'a str,
    pub candidate_digest: &'a str,
    pub recipe_name: &'a str,
    pub recipe_version: &'a str,
    pub recipe_digest: &'a str,
    pub recipe_path: &'a str,
    pub entry: &'a [String],
    pub parameters: &'a BTreeMap<String, serde_json::Value>,
    pub inputs: &'a [InputFile],
    pub inputs_digest: &'a str,
    pub inventory: &'a [String],
    pub inventory_digest: &'a str,
    pub limits: &'a Limits,
    pub environment: &'a serde_json::Value,
    pub dir: &'a str,
    pub started_by: &'a str,
}

/// The final word of an attempt.
pub struct Outcome {
    pub status: &'static str,
    pub reason: String,
    pub exit_code: Option<i64>,
    pub anomalies: Vec<String>,
    pub log: String,
    pub rows: Vec<RowDraft>,
}

impl Board {
    pub fn blob_path(&self, sha: &str) -> PathBuf {
        self.cfg.data_dir().join("evidence").join(&sha[..2]).join(sha)
    }

    pub(crate) fn insert_attempt(&self, actor: &Actor, n: &NewAttempt) -> AbResult<()> {
        let st = crate::procinfo::starttime(std::process::id() as i64);
        with_tx(&self.conn, |c| {
            c.execute(
                "INSERT INTO recipe_attempts (id,project_id,task_id,run_id,candidate_id,candidate_digest,recipe_name,recipe_version,recipe_digest,recipe_path,entry,parameters,inputs,inputs_digest,inventory,inventory_digest,limits,environment,status,dir,started_by,started_at,pid,pid_starttime,boot_id) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,'running',?,?,?,?,?,?)",
                params![n.id, n.project_id, n.task_id, n.run_id, n.candidate_id, n.candidate_digest, n.recipe_name, n.recipe_version, n.recipe_digest, n.recipe_path,
                    serde_json::to_string(n.entry)?, serde_json::to_string(n.parameters)?, serde_json::to_string(n.inputs)?, n.inputs_digest,
                    serde_json::to_string(n.inventory)?, n.inventory_digest, serde_json::to_string(n.limits)?, n.environment.to_string(), n.dir, n.started_by, now(),
                    std::process::id() as i64, st, crate::procinfo::boot_id()],
            )?;
            log_event(c, &actor.label(), Some(n.project_id), Some(n.task_id), Some(n.run_id), "recipe.attempt_started", &format!("{} {} on candidate {}", n.recipe_name, n.recipe_version, &n.candidate_digest[..12.min(n.candidate_digest.len())]), serde_json::json!({"attempt_id": n.id, "recipe_digest": n.recipe_digest, "candidate_digest": n.candidate_digest}))?;
            Ok(())
        })
    }

    /// Store the artifacts (content addressed), the case rows and the final status in one transaction.
    pub(crate) fn finish_attempt(&self, actor: &Actor, id: &str, o: Outcome) -> AbResult<()> {
        let a = self.get_attempt(id)?;
        // Artifacts first: a blob without a row is harmless, a row without its blob is not.
        let mut stored: Vec<(String, u64, String)> = vec![];
        let mut rows = o.rows;
        for rd in rows.iter_mut() {
            for d in &rd.drafts {
                let path = self.blob_path(&d.art.sha256);
                if !path.exists() {
                    let data = std::fs::read(&d.source)?;
                    if hex_of(&data) != d.art.sha256 {
                        return Err(AbError::Other(format!("artifact {} changed while it was being stored", d.art.path)));
                    }
                    crate::util::write_atomic(&path, &data)?;
                }
                stored.push((d.art.sha256.clone(), d.art.size, d.art.format.clone()));
            }
        }
        with_tx(&self.conn, |c| {
            for (sha, size, fmt) in &stored {
                c.execute("INSERT OR IGNORE INTO evidence_blobs (sha256,size,format,stored_at) VALUES (?,?,?,?)", params![sha, *size as i64, fmt, now()])?;
            }
            for (seq, rd) in rows.iter().enumerate() {
                c.execute(
                    "INSERT INTO recipe_cases (attempt_id,case_id,seq,status,vals,artifacts,note) VALUES (?,?,?,?,?,?,?)",
                    params![id, rd.row.case_id, seq as i64, rd.row.status, serde_json::to_string(&rd.row.values)?, serde_json::to_string(&rd.row.artifacts)?, rd.row.note],
                )?;
            }
            c.execute(
                "UPDATE recipe_attempts SET status=?, reason=?, exit_code=?, anomalies=?, log=?, ended_at=? WHERE id=?",
                params![o.status, o.reason, o.exit_code, serde_json::to_string(&o.anomalies)?, o.log, now(), id],
            )?;
            let counts = Counts::of(&rows.iter().map(|r| r.row.clone()).collect::<Vec<_>>());
            log_event(c, &actor.label(), Some(&a.project_id), Some(&a.task_id), Some(&a.run_id), "recipe.attempt_finished", &format!("{} {}: {}{}", id, o.status, counts.line(), if o.reason.is_empty() { String::new() } else { format!(" ({})", o.reason) }), serde_json::json!({"attempt_id": id, "status": o.status}))?;
            Ok(())
        })
    }

    pub fn get_attempt(&self, id: &str) -> AbResult<Attempt> {
        check_id(IdKind::Attempt, id)?;
        self.conn.query_row("SELECT * FROM recipe_attempts WHERE id=?", [id], row_attempt).optional()?.ok_or_else(|| AbError::NotFound(format!("recipe attempt {id}")))
    }

    pub fn list_attempts(&self, task_id: &str) -> AbResult<Vec<Attempt>> {
        let mut st = self.conn.prepare("SELECT * FROM recipe_attempts WHERE task_id=? ORDER BY started_at, rowid")?;
        let v = st.query_map([task_id], row_attempt)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// The case rows of an attempt in inventory order.
    pub fn attempt_cases(&self, id: &str) -> AbResult<Vec<CaseRow>> {
        let mut st = self.conn.prepare("SELECT * FROM recipe_cases WHERE attempt_id=? ORDER BY seq")?;
        let v = st.query_map([id], row_case)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn attempt_detail(&self, id: &str) -> AbResult<AttemptDetail> {
        let attempt = self.get_attempt(id)?;
        let mut cases = self.attempt_cases(id)?;
        let counts = if cases.is_empty() && !attempt.inventory.is_empty() {
            // an attempt that never reached validation: every expected case is missing
            Counts { expected: attempt.inventory.len(), missing: attempt.inventory.len(), ..Default::default() }
        } else {
            Counts::of(&cases)
        };
        cases.sort_by_key(|c| c.rank());
        Ok(AttemptDetail { attempt, cases, counts })
    }

    pub fn attempt_briefs(&self, task_id: &str) -> AbResult<Vec<AttemptBrief>> {
        let mut v = vec![];
        for a in self.list_attempts(task_id)? {
            let d = self.attempt_detail(&a.id)?;
            v.push(AttemptBrief { id: a.id, recipe_name: a.recipe_name, recipe_version: a.recipe_version, status: a.status, reason: a.reason, candidate_digest: a.candidate_digest, run_id: a.run_id, parameters: a.parameters, counts: d.counts, started_at: a.started_at, started_by: a.started_by });
        }
        Ok(v)
    }

    /// The bytes of a stored artifact, checked against its hash. `max` bounds the read.
    pub fn read_blob(&self, sha: &str, max: u64) -> AbResult<Vec<u8>> {
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) {
            return Err(invalid!("not a sha256: {sha}"));
        }
        let known: Option<i64> = self.conn.query_row("SELECT size FROM evidence_blobs WHERE sha256=?", [sha], |r| r.get(0)).optional()?;
        let Some(size) = known else { return Err(AbError::NotFound(format!("stored artifact {sha}"))) };
        if size as u64 > max {
            return Err(invalid!("stored artifact is {size} bytes, over the {max} byte display limit"));
        }
        let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(self.blob_path(sha)).map_err(|e| AbError::NotFound(format!("stored artifact file {}: {e}", &sha[..12])))?;
        let mut data = vec![];
        f.take(max + 1).read_to_end(&mut data)?;
        if hex_of(&data) != sha {
            return Err(AbError::Other(format!("stored artifact {} does not match its hash; the file was changed", &sha[..12])));
        }
        Ok(data)
    }

    // ------------------------------------------------------------ links

    /// Link a reported test (index in the selected final) to an attempt, or change the owner's disposition.
    pub fn link_test(&self, actor: &Actor, report_id: &str, index: usize, attempt_id: &str, disposition: &str) -> AbResult<TestLink> {
        require_user(actor, "linking a reported test to a recipe attempt")?;
        if !matches!(disposition, "open" | "accepted" | "disputed") {
            return Err(invalid!("disposition must be open, accepted or disputed"));
        }
        let rep = self.get_report(report_id)?;
        let tests = rep.body.as_ref().map(|b| b.tests.len()).unwrap_or(0);
        if index >= tests {
            return Err(invalid!("report {report_id} has {tests} test entries; there is no entry {index}"));
        }
        let a = self.get_attempt(attempt_id)?;
        if a.task_id != rep.task_id {
            return Err(conflict!("attempt {attempt_id} belongs to task {}, report {report_id} to task {}", a.task_id, rep.task_id));
        }
        with_tx(&self.conn, |c| {
            c.execute(
                "INSERT INTO test_links (report_id,idx,attempt_id,disposition,linked_by,linked_at) VALUES (?,?,?,?,?,?) ON CONFLICT(report_id,idx) DO UPDATE SET attempt_id=excluded.attempt_id, disposition=excluded.disposition, linked_by=excluded.linked_by, linked_at=excluded.linked_at",
                params![report_id, index as i64, attempt_id, disposition, actor.label(), now()],
            )?;
            log_event(c, &actor.label(), Some(&a.project_id), Some(&a.task_id), None, "recipe.test_linked", &format!("test {index} of {report_id} -> attempt {attempt_id} ({disposition})"), serde_json::json!({"report_id": report_id, "index": index, "attempt_id": attempt_id, "disposition": disposition}))?;
            Ok(())
        })?;
        Ok(self.test_link(report_id, index)?.expect("just written"))
    }

    pub fn unlink_test(&self, actor: &Actor, report_id: &str, index: usize) -> AbResult<()> {
        require_user(actor, "removing the link of a reported test")?;
        let rep = self.get_report(report_id)?;
        with_tx(&self.conn, |c| {
            let n = c.execute("DELETE FROM test_links WHERE report_id=? AND idx=?", params![report_id, index as i64])?;
            if n == 0 {
                return Err(AbError::NotFound(format!("link of test {index} of {report_id}")));
            }
            log_event(c, &actor.label(), None, Some(&rep.task_id), None, "recipe.test_unlinked", &format!("test {index} of {report_id}"), serde_json::json!({"report_id": report_id, "index": index}))?;
            Ok(())
        })
    }

    pub fn test_link(&self, report_id: &str, index: usize) -> AbResult<Option<TestLink>> {
        Ok(self
            .conn
            .query_row("SELECT report_id,idx,attempt_id,disposition,linked_by,linked_at FROM test_links WHERE report_id=? AND idx=?", params![report_id, index as i64], link_row)
            .optional()?)
    }

    pub fn test_links_for(&self, report_id: &str) -> AbResult<Vec<TestLink>> {
        let mut st = self.conn.prepare("SELECT report_id,idx,attempt_id,disposition,linked_by,linked_at FROM test_links WHERE report_id=? ORDER BY idx")?;
        let v = st.query_map([report_id], link_row)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }
}

fn link_row(r: &Row) -> rusqlite::Result<TestLink> {
    Ok(TestLink { report_id: r.get(0)?, index: r.get::<_, i64>(1)? as usize, attempt_id: r.get(2)?, disposition: r.get(3)?, linked_by: r.get(4)?, linked_at: r.get(5)? })
}

// ---------------------------------------------------------------- comparison

#[derive(Clone, Debug, Serialize)]
pub struct PairedRow {
    pub case_id: String,
    /// `new failure` | `unpaired` | `still failing` | `fixed` | `still clean`
    pub category: String,
    pub a_status: String,
    pub b_status: String,
    pub a_values: BTreeMap<String, CaseValue>,
    pub b_values: BTreeMap<String, CaseValue>,
    pub note: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Comparison {
    pub a: String,
    pub b: String,
    /// A paired table exists only when everything but the candidate matches.
    pub paired: bool,
    /// The fields that differ (`recipe version`, `inputs digest`, `parameters`, `case inventory`).
    pub differing: Vec<String>,
    /// Set when not paired: "exploratory, not paired: <fields> differ".
    pub label: Option<String>,
    pub rows: Vec<PairedRow>,
    pub table_a: Vec<CaseRow>,
    pub table_b: Vec<CaseRow>,
    pub counts_a: Counts,
    pub counts_b: Counts,
}

fn pair_category(a: &str, b: &str) -> (&'static str, &'static str) {
    let usable = |s: &str| matches!(s, "ok" | "failed");
    if !usable(a) || !usable(b) {
        return ("unpaired", "a side has no usable result for this case (missing, invalid or duplicate); it is neither an improvement nor a pass");
    }
    match (a, b) {
        ("ok", "failed") => ("new failure", ""),
        ("failed", "failed") => ("still failing", ""),
        ("failed", "ok") => ("fixed", ""),
        _ => ("still clean", ""),
    }
}

fn cat_rank(c: &str) -> u8 {
    match c {
        "new failure" => 0,
        "unpaired" => 1,
        "still failing" => 2,
        "fixed" => 3,
        _ => 4,
    }
}

impl Board {
    pub fn compare_attempts(&self, a: &str, b: &str) -> AbResult<Comparison> {
        let (da, db) = (self.attempt_detail(a)?, self.attempt_detail(b)?);
        let (x, y) = (&da.attempt, &db.attempt);
        let mut differing = vec![];
        if x.recipe_name != y.recipe_name || x.recipe_version != y.recipe_version || x.recipe_digest != y.recipe_digest {
            differing.push(if x.recipe_name != y.recipe_name { "recipe" } else if x.recipe_version != y.recipe_version { "recipe version" } else { "recipe files (same version, different digest)" }.to_string());
        }
        if x.inputs_digest != y.inputs_digest {
            differing.push("inputs digest".into());
        }
        if x.parameters != y.parameters {
            let keys: Vec<String> = x.parameters.keys().chain(y.parameters.keys()).filter(|k| x.parameters.get(*k) != y.parameters.get(*k)).cloned().collect::<std::collections::BTreeSet<_>>().into_iter().collect();
            differing.push(format!("parameters ({})", keys.join(", ")));
        }
        if x.inventory_digest != y.inventory_digest {
            differing.push("case inventory".into());
        }
        let paired = differing.is_empty();
        let mut rows = vec![];
        if paired {
            let by_id: BTreeMap<&str, &CaseRow> = db.cases.iter().map(|c| (c.case_id.as_str(), c)).collect();
            for ca in &da.cases {
                let Some(cb) = by_id.get(ca.case_id.as_str()) else { continue };
                let (cat, note) = pair_category(&ca.status, &cb.status);
                rows.push(PairedRow { case_id: ca.case_id.clone(), category: cat.into(), a_status: ca.status.clone(), b_status: cb.status.clone(), a_values: ca.values.clone(), b_values: cb.values.clone(), note: note.into() });
            }
            rows.sort_by(|p, q| cat_rank(&p.category).cmp(&cat_rank(&q.category)).then(p.case_id.cmp(&q.case_id)));
        }
        let label = (!paired).then(|| format!("exploratory, not paired: {} differ{}", differing.join("; "), if differing.len() == 1 { "s" } else { "" }));
        Ok(Comparison { a: a.into(), b: b.into(), paired, differing, label, rows, counts_a: da.counts, counts_b: db.counts, table_a: da.cases, table_b: db.cases })
    }
}

/// A plain-text table of a comparison (CLI).
pub fn render_comparison(c: &Comparison) -> String {
    let mut s = String::new();
    let vals = |m: &BTreeMap<String, CaseValue>| if m.is_empty() { "-".to_string() } else { m.iter().map(|(k, v)| format!("{k}={}{}", v.value, if v.unit.is_empty() { String::new() } else { format!(" {}", v.unit) })).collect::<Vec<_>>().join(" ") };
    if c.paired {
        s.push_str(&format!("paired comparison of {} (a) and {} (b): same recipe version, inputs digest, parameters and case inventory\n", c.a, c.b));
        s.push_str(&format!("a: {}\nb: {}\n", c.counts_a.line(), c.counts_b.line()));
        for r in &c.rows {
            s.push_str(&format!("{:<14} {:<12} a:{:<8} b:{:<8} a[{}]  b[{}]{}\n", r.category, r.case_id, r.a_status, r.b_status, vals(&r.a_values), vals(&r.b_values), if r.note.is_empty() { String::new() } else { format!("  ({})", r.note) }));
        }
    } else {
        s.push_str(&format!("{}\n", c.label.clone().unwrap_or_default()));
        for (name, counts, rows) in [(&c.a, &c.counts_a, &c.table_a), (&c.b, &c.counts_b, &c.table_b)] {
            s.push_str(&format!("-- {name} ({})\n", counts.line()));
            for r in rows {
                s.push_str(&format!("{:<12} {:<10} [{}]{}\n", r.case_id, r.status, vals(&r.values), if r.note.is_empty() { String::new() } else { format!("  ({})", r.note) }));
            }
        }
    }
    s
}

/// A plain-text view of one attempt (CLI): facts first, then the case table.
pub fn render_attempt(d: &AttemptDetail) -> String {
    let a = &d.attempt;
    let mut s = format!("attempt {}  {}{}\n", a.id, a.status, if a.reason.is_empty() { String::new() } else { format!(": {}", a.reason) });
    s.push_str(&format!("recipe {} {} ({})\ncandidate {} (run {})\nparameters {}\ninputs {} files, digest {}\ncases {} expected, inventory {}\n", a.recipe_name, a.recipe_version, &a.recipe_digest[..16], &a.candidate_digest[..16], a.run_id, serde_json::to_string(&a.parameters).unwrap_or_default(), a.inputs.len(), &a.inputs_digest[..16], a.inventory.len(), &a.inventory_digest[..16]));
    s.push_str(&format!("started {} by {}{}\n", a.started_at, a.started_by, a.ended_at.as_ref().map(|e| format!(", ended {e}")).unwrap_or_default()));
    s.push_str(&format!("{}\n", d.counts.line()));
    for an in &a.anomalies {
        s.push_str(&format!("anomaly: {an}\n"));
    }
    for r in &d.cases {
        let vals = if r.values.is_empty() { "-".to_string() } else { r.values.iter().map(|(k, v)| format!("{k}={}{}", v.value, if v.unit.is_empty() { String::new() } else { format!(" {}", v.unit) })).collect::<Vec<_>>().join(" ") };
        s.push_str(&format!("  {:<12} {:<10} {}{}{}\n", r.case_id, r.status, vals, if r.artifacts.is_empty() { String::new() } else { format!("  artifacts: {}", r.artifacts.iter().map(|x| format!("{} ({} {}…)", x.path, x.format, &x.sha256[..10])).collect::<Vec<_>>().join(", ")) }, if r.note.is_empty() { String::new() } else { format!("  ({})", r.note) }));
    }
    s
}
