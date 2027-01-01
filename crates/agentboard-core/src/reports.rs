//! Ingest of structured reports and lifecycle events from a run's output
//! directory. Everything in that directory is written by the (possibly caged)
//! agent and is therefore untrusted:
//!
//! - files are opened with O_NOFOLLOW and their real path is verified, so a
//!   symlink cannot make the host read other files;
//! - sizes are capped;
//! - content is validated against the report schema; invalid reports are stored
//!   as rejected with a visible reason instead of being dropped silently;
//! - nothing in a report is ever executed.

use crate::blocks::{validate_drafts, BlockDraft};
use crate::board::{log_event, Board};
use crate::db::with_tx;
use crate::error::{AbError, AbResult};
use crate::extraction::{check_targets, validate_items, KnowledgeItem};
use crate::ids::{check_id, new_id, IdKind};
use crate::model::*;
use crate::util::now;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub const MAX_REPORT_BYTES: u64 = 256 * 1024;
pub const MAX_EVENTS_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ITEMS: usize = 100;
const MAX_ITEM_CHARS: usize = 4000;
const MAX_SUMMARY_CHARS: usize = 8000;
const MAX_REPORTS_PER_RUN: usize = 500;
pub const MAX_PROPOSALS: usize = 20;
const MAX_PROPOSAL_TITLE_CHARS: usize = 200;
const MAX_PROPOSAL_FIELD_CHARS: usize = 4000;
pub const SCHEMA_V1: &str = "agentboard.report.v1";
pub const SCHEMA_V2: &str = "agentboard.report.v2";

pub fn validate_body(b: &ReportBody) -> AbResult<()> {
    if b.summary.trim().is_empty() {
        return Err(AbError::Invalid("summary must not be empty".into()));
    }
    if b.summary.chars().count() > MAX_SUMMARY_CHARS {
        return Err(AbError::Invalid(format!("summary longer than {MAX_SUMMARY_CHARS} characters")));
    }
    for (name, list) in [
        ("changes", &b.changes),
        ("open_items", &b.open_items),
        ("decisions_needed", &b.decisions_needed),
        ("risks", &b.risks),
    ] {
        if list.len() > MAX_ITEMS {
            return Err(AbError::Invalid(format!("{name}: more than {MAX_ITEMS} entries")));
        }
        if list.iter().any(|s| s.chars().count() > MAX_ITEM_CHARS) {
            return Err(AbError::Invalid(format!("{name}: entry longer than {MAX_ITEM_CHARS} characters")));
        }
    }
    if b.tests.len() > MAX_ITEMS {
        return Err(AbError::Invalid(format!("tests: more than {MAX_ITEMS} entries")));
    }
    for t in &b.tests {
        if t.command_or_description.trim().is_empty() || t.command_or_description.chars().count() > MAX_ITEM_CHARS {
            return Err(AbError::Invalid("tests: command_or_description empty or too long".into()));
        }
    }
    if !matches!(b.architecture_impact.as_str(), "none" | "proposed" | "unknown") {
        return Err(AbError::Invalid(format!("architecture_impact '{}' not one of none|proposed|unknown", b.architecture_impact)));
    }
    if !matches!(b.schema_version, 1 | 2) {
        return Err(AbError::Invalid(format!("schema_version {} is not supported (1 or 2)", b.schema_version)));
    }
    if b.schema_version < 2 && !b.proposals.is_empty() {
        return Err(AbError::Invalid("proposals need report schema v2 (agentboard.report.v2)".into()));
    }
    if b.proposals.len() > MAX_PROPOSALS {
        return Err(AbError::Invalid(format!("proposals: more than {MAX_PROPOSALS} entries")));
    }
    for (i, p) in b.proposals.iter().enumerate() {
        let n = i + 1;
        if p.title.trim().is_empty() || p.title.chars().count() > MAX_PROPOSAL_TITLE_CHARS {
            return Err(AbError::Invalid(format!("proposal {n}: title empty or longer than {MAX_PROPOSAL_TITLE_CHARS} characters")));
        }
        if p.observation.trim().is_empty() || p.proposed_experiment.trim().is_empty() {
            return Err(AbError::Invalid(format!("proposal {n}: observation and proposed_experiment are required")));
        }
        for (name, v) in [("observation", &p.observation), ("proposed_experiment", &p.proposed_experiment), ("expected_benefit", &p.expected_benefit), ("cost_or_downside", &p.cost_or_downside), ("evidence_ref", &p.evidence_ref), ("scope", &p.scope)] {
            if v.chars().count() > MAX_PROPOSAL_FIELD_CHARS {
                return Err(AbError::Invalid(format!("proposal {n}: {name} longer than {MAX_PROPOSAL_FIELD_CHARS} characters")));
            }
        }
    }
    Ok(())
}

/// Parse + validate an agent report file's JSON for a given run/task.
pub fn parse_agent_report(raw: &[u8], run: &Run) -> Result<ReportBody, String> {
    parse_with_knowledge(raw, run).map(|(body, ..)| body)
}

// Preserve duplicate-key errors on the wire, including inside items. Do not round-trip
// through Value, which would silently keep only the last occurrence of a field.
#[derive(Deserialize)]
struct AgentReport {
    schema: String,
    #[serde(default, deserialize_with = "present")]
    schema_version: Option<u32>,
    run_id: String,
    task_id: String,
    #[serde(default, deserialize_with = "present")]
    knowledge: Option<Vec<KnowledgeItem>>,
    #[serde(default, deserialize_with = "present")]
    blocks: Option<Vec<BlockDraft>>,
    #[serde(flatten)]
    body: ReportBody,
}

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

type Parsed = (ReportBody, Vec<KnowledgeItem>, Vec<BlockDraft>);

fn parse_with_knowledge(raw: &[u8], run: &Run) -> Result<Parsed, String> {
    if raw.len() as u64 > MAX_REPORT_BYTES {
        return Err(format!("file too large ({} bytes > {MAX_REPORT_BYTES})", raw.len()));
    }
    let AgentReport { schema, schema_version, run_id, task_id, knowledge, blocks, mut body } =
        serde_json::from_slice(raw).map_err(|e| format!("report schema mismatch: {e}"))?;
    let version = match schema.as_str() {
        SCHEMA_V1 => 1,
        SCHEMA_V2 => 2,
        _ => return Err(format!("unsupported schema {schema:?}")),
    };
    if let Some(declared) = schema_version {
        if declared != version {
            return Err(format!("schema_version {declared} does not match schema {schema}"));
        }
    }
    if run_id != run.id {
        return Err(format!("run_id does not match this run ({})", run.id));
    }
    if task_id != run.task_id {
        return Err(format!("task_id does not match this run's task ({})", run.task_id));
    }
    body.schema_version = version;
    validate_body(&body).map_err(|e| e.to_string())?;
    if version < 2 && knowledge.is_some() {
        return Err("knowledge needs report schema v2 (agentboard.report.v2)".into());
    }
    if version < 2 && blocks.is_some() {
        return Err("blocks need report schema v2 (agentboard.report.v2)".into());
    }
    let blocks = blocks.unwrap_or_default();
    validate_drafts(&blocks).map_err(|e| e.to_string())?;
    let items = knowledge.unwrap_or_default();
    validate_items(&items)?;
    Ok((body, items, blocks))
}

/// Open a file inside `expected_dir` without following symlinks, and verify
/// the opened file really lives there and is a regular file.
pub(crate) fn open_confined(path: &Path, expected_dir: &Path) -> Result<std::fs::File, String> {
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("cannot open (symlink or unreadable): {e}"))?;
    let meta = f.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    use std::os::fd::AsRawFd;
    let real = std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).map_err(|e| e.to_string())?;
    let dir = std::fs::canonicalize(expected_dir).map_err(|e| e.to_string())?;
    if real.parent() != Some(dir.as_path()) {
        return Err(format!("file resolves outside the run output directory ({})", real.display()));
    }
    Ok(f)
}

pub(crate) fn is_real_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).map(|m| m.file_type().is_dir()).unwrap_or(false)
}

#[derive(Debug, Default, serde::Serialize)]
pub struct IngestResult {
    pub new_reports: usize,
    pub rejected_reports: usize,
    pub new_events: usize,
    pub warnings: Vec<String>,
}

impl Board {
    pub fn run_out_dir(&self, run_id: &str) -> PathBuf {
        self.cfg.run_dir(run_id).join("output")
    }

    /// Ingest new reports and lifecycle events for a run. Idempotent.
    pub fn ingest_run_output(&self, run: &Run) -> AbResult<IngestResult> {
        let mut res = IngestResult::default();
        // Bind both the output path and all writes to the stored run and its own task.
        check_id(IdKind::Run, &run.id)?;
        let bound: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM runs r JOIN tasks t ON t.id=r.task_id AND t.project_id=r.project_id
             WHERE r.id=? AND r.task_id=? AND r.project_id=?)",
            params![run.id, run.task_id, run.project_id], |r| r.get(0),
        )?;
        if !bound {
            return Err(AbError::NotFound("run for this project and task".into()));
        }
        let out = self.run_out_dir(&run.id);
        if !is_real_dir(&out) {
            return Ok(res);
        }
        // ---- reports
        let rep_dir = out.join("reports");
        if std::fs::symlink_metadata(&rep_dir).is_ok() && !is_real_dir(&rep_dir) {
            res.warnings.push("reports/ is not a real directory; ignored".into());
        } else if is_real_dir(&rep_dir) {
            let known: std::collections::HashSet<String> = {
                let mut st = self.conn.prepare("SELECT source_file FROM reports WHERE run_id=? AND source_file IS NOT NULL")?;
                let v = st.query_map([&run.id], |r| r.get::<_, String>(0))?.collect::<Result<_, _>>()?;
                v
            };
            let mut names: Vec<String> = std::fs::read_dir(&rep_dir)?
                .filter_map(|e| e.ok())
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.ends_with(".json") && !n.starts_with('.'))
                .filter(|n| n.len() <= 128 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.'))
                .collect();
            names.sort();
            if names.len() > MAX_REPORTS_PER_RUN {
                res.warnings.push(format!("more than {MAX_REPORTS_PER_RUN} report files; extra files ignored"));
                names.truncate(MAX_REPORTS_PER_RUN);
            }
            for name in names {
                if known.contains(&name) {
                    continue;
                }
                let path = rep_dir.join(&name);
                let mut raw_text: Option<String> = None;
                let parsed = (|| {
                    let f = open_confined(&path, &rep_dir)?;
                    let len = f.metadata().map_err(|e| e.to_string())?.len();
                    if len > MAX_REPORT_BYTES {
                        return Err(format!("file too large ({len} bytes > {MAX_REPORT_BYTES})"));
                    }
                    let mut buf = Vec::new();
                    f.take(MAX_REPORT_BYTES + 1).read_to_end(&mut buf).map_err(|e| e.to_string())?;
                    // the file exactly as the agent wrote it, kept next to the parsed form so that
                    // fields this build does not know are never lost
                    let result = parse_with_knowledge(&buf, run);
                    raw_text = Some(String::from_utf8(buf).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()));
                    result
                })();
                let id = new_id(IdKind::Report);
                let inserted = with_tx(&self.conn, |c| {
                    // Validate references against the transaction snapshot. Database failures
                    // must be retryable, not recorded as bad agent input.
                    let parsed = match parsed {
                        Ok((body, items, blocks)) => match check_targets(c, &run.project_id, &items) {
                            Ok(()) => Ok((body, items, blocks)),
                            Err(e @ AbError::NotFound(_)) => Err(e.to_string()),
                            Err(e) => return Err(e),
                        },
                        Err(e) => Err(e),
                    };
                    let (valid, reason, rtype, body) = match &parsed {
                        Ok((b, ..)) => (true, None, Some(b.report_type.as_str()), Some(serde_json::to_string(b)?)),
                        Err(e) => (false, Some(e), None, None),
                    };
                    let n = c.execute(
                        "INSERT INTO reports (id,run_id,task_id,source,source_file,received_at,valid,rejection_reason,report_type,body,raw_body) VALUES (?,?,?,'agent',?,?,?,?,?,?,?) ON CONFLICT(run_id,source_file) DO NOTHING",
                        params![id, run.id, run.task_id, name, now(), valid, reason, rtype, body, raw_text],
                    )?;
                    if n == 1 {
                        let (kind, msg) = match &parsed {
                            Ok((b, ..)) => ("report.received", format!("{}: {}", b.report_type, crate::util::clip(&b.summary, 200))),
                            Err(e) => ("report.rejected", format!("{name}: {e}")),
                        };
                        log_event(c, "agent", Some(&run.project_id), Some(&run.task_id), Some(&run.id), kind, &msg, json!({"report_id": id, "file": name}))?;
                        c.execute("UPDATE runs SET last_event_at=? WHERE id=?", params![now(), run.id])?;
                        if let Ok((report, knowledge, blocks)) = &parsed {
                            // Same transaction as the unique report file: proposals only, keyed per run,
                            // so re-ingestion cannot duplicate them. The owner reviews every claim.
                            self.extract_report_in_tx(run, &id, report, knowledge)?;
                            self.blocks_from_report_in_tx(&Actor { kind: "worker".into(), via: run.id.clone() }, &run.project_id, &run.task_id, blocks)?;
                        }
                    }
                    Ok((n == 1).then_some(valid))
                })?;
                match inserted {
                    Some(true) => res.new_reports += 1,
                    Some(false) => res.rejected_reports += 1,
                    None => {}
                }
            }
        }
        // ---- lifecycle events (append-only JSONL, tracked by byte offset)
        let ev_path = out.join("events.jsonl");
        if std::fs::symlink_metadata(&ev_path).is_ok() {
            match open_confined(&ev_path, &out) {
                Err(e) => res.warnings.push(format!("events.jsonl ignored: {e}")),
                Ok(mut f) => {
                    let len = f.metadata()?.len();
                    let start = run.events_offset.max(0) as u64;
                    if len > MAX_EVENTS_BYTES {
                        res.warnings.push("events.jsonl exceeds size cap; activity signals may be stale".into());
                    }
                    if len < start {
                        res.warnings.push("events.jsonl shrank (rewritten by agent?); activity signals ignored".into());
                    } else if len > start {
                        let to_read = (len - start).min(MAX_EVENTS_BYTES);
                        f.seek(SeekFrom::Start(start))?;
                        let mut buf = vec![0u8; to_read as usize];
                        f.read_exact(&mut buf)?;
                        // Only consume complete lines.
                        let consumed = buf.iter().rposition(|b| *b == b'\n').map(|p| p + 1).unwrap_or(0);
                        let mut activity: Option<(String, String)> = None;
                        let mut events = vec![];
                        for line in buf[..consumed].split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
                            let Ok(v) = serde_json::from_slice::<Value>(line) else { continue };
                            let kind = v.get("kind").and_then(|k| k.as_str()).unwrap_or("").to_string();
                            if !kind.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') || kind.is_empty() || kind.len() > 40 {
                                continue;
                            }
                            if v.get("run_id").and_then(|r| r.as_str()) != Some(run.id.as_str()) {
                                continue;
                            }
                            let ts = now(); // host receive time; agent timestamps are informational
                            let a = match kind.as_str() {
                                "agent_start" | "ui_prompt_end" => Some("working"),
                                "agent_settled" => Some("idle"),
                                "ui_prompt_start" => Some("ui_prompt"),
                                "session_shutdown" => Some("shutdown"),
                                "session_start" => Some("idle"),
                                _ => None,
                            };
                            if let Some(a) = a {
                                activity = Some((a.to_string(), ts.clone()));
                            }
                            let mut data = v.clone();
                            if let Some(o) = data.as_object_mut() {
                                o.retain(|k, val| match k.as_str() {
                                    "ts" | "kind" | "reason" | "aborted" | "prompt_kind" | "report_type" | "file" => true,
                                    "subagents_running" => val.as_u64().is_some_and(|n| n < 1000),
                                    // omp handshake facts at session start: only plain booleans or short words are kept
                                    "message_id" => val.as_str().is_some_and(|m| crate::ids::check_id(IdKind::Message, m).is_ok()),
                                    "task_tool" | "report_tool" | "source" | "agent" => val.is_boolean() || val.as_str().is_some_and(|s| s.len() <= 40),
                                    _ => false,
                                });
                            }
                            events.push((kind, data));
                        }
                        let new_off = start as i64 + consumed as i64;
                        let n_ev = events.len();
                        with_tx(&self.conn, |c| {
                            for (kind, data) in &events {
                                log_event(c, "agent", Some(&run.project_id), Some(&run.task_id), Some(&run.id), &format!("{}.{kind}", run.harness), "", data.clone())?;
                                // receipts for messages from the orchestrator (only for this run's own messages)
                                if let Some(mid) = data.get("message_id").and_then(|m| m.as_str()) {
                                    let col = match kind.as_str() { "message_delivered" => Some("delivered_at"), "message_acknowledged" => Some("acknowledged_at"), _ => None };
                                    if let Some(col) = col {
                                        c.execute(&format!("UPDATE run_messages SET {col}=COALESCE({col}, ?1), delivered_at=COALESCE(delivered_at, ?1) WHERE id=?2 AND run_id=?3"), params![now(), mid, run.id])?;
                                    }
                                }
                            }
                            c.execute("UPDATE runs SET events_offset=? WHERE id=?", params![new_off, run.id])?;
                            if n_ev > 0 {
                                c.execute("UPDATE runs SET last_event_at=? WHERE id=?", params![now(), run.id])?;
                            }
                            if let Some((a, ts)) = &activity {
                                c.execute("UPDATE runs SET activity=?, activity_at=? WHERE id=?", params![a, ts, run.id])?;
                                // waiting_for_user only from the explicit signals (idle at prompt / UI prompt).
                                let new_status = match a.as_str() {
                                    "idle" | "ui_prompt" => Some("waiting_for_user"),
                                    "working" => Some("running"),
                                    _ => None,
                                };
                                if let Some(s) = new_status {
                                    c.execute(
                                        "UPDATE runs SET status=? WHERE id=? AND status IN ('running','waiting_for_user')",
                                        params![s, run.id],
                                    )?;
                                }
                            }
                            Ok(())
                        })?;
                        res.new_events = n_ev;
                    }
                }
            }
        }
        Ok(res)
    }
}
