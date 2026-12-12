//! Human confirmation bound to a displayed action and its current board state.
use crate::{AbError, AbResult, Board};
use rand::Rng;
use rusqlite::{params, Connection};
use serde::Serialize;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};

/// The exact information presented to a human before an action. Clones have the
/// same nonce and cannot be consumed more than once, even by another process.
#[derive(Clone, Debug, Serialize)]
pub struct ConfirmationPreview {
    action: String,
    target: String,
    details: Value,
    state: Value,
    nonce: String,
}

/// Proof of an interaction; deliberately neither cloneable nor deserializable.
#[derive(Debug)]
pub struct HumanConfirmation(ConfirmationPreview);

impl ConfirmationPreview {
    /// Call only from the handler for the user's affirmative GUI action.
    pub fn confirm_gui(self) -> HumanConfirmation { HumanConfirmation(self) }

    /// What the human has to type on the terminal: the task id for completion,
    /// `UNCAGED` for a run without isolation, `y` for everything else.
    pub fn confirm_word(&self) -> String {
        match self.action.as_str() {
            "task.approve_done" => self.target.clone(),
            "run.start" if self.state.pointer("/start/caged").and_then(Value::as_bool) == Some(false) => "UNCAGED".into(),
            _ => "y".into(),
        }
    }

    /// The action in a few readable lines, for the GUI dialog and the terminal prompt.
    /// It is derived from the same data the confirmation is bound to.
    pub fn summary(&self) -> Vec<String> {
        let d = |k: &str| self.details.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        // The run id does not exist before the start; previews carry a placeholder.
        let st = |p: &str| self.state.pointer(p).and_then(Value::as_str).unwrap_or("").replace("r-0000000000", "<new run>");
        let list = |p: &str| -> Vec<String> {
            self.state.pointer(p).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
        };
        let clip = |s: String| crate::util::clip(s.trim(), 160);
        let mut out = Vec::new();
        let mut push = |label: &str, value: String| if !value.trim().is_empty() { out.push(format!("{label}: {}", clip(value))) };
        match self.action.as_str() {
            "decision.add" => {
                push("Record decision", d("title"));
                push("Outcome", d("outcome"));
                push("Project", self.target.clone());
                push("Task", d("task_id"));
            }
            "decision.decide" => {
                push("Decide", format!("{} ({})", st("/decision/title"), self.target));
                push("Outcome", d("outcome"));
            }
            "decision.supersede" => {
                push("Supersede decision", format!("{} ({})", st("/decision/title"), self.target));
                push("Note", d("note"));
            }
            "report.submit" => {
                push("Submit your own report for", format!("{} ({})", st("/task/title"), self.target));
                push("Type", self.details.pointer("/body/report_type").and_then(Value::as_str).unwrap_or("").into());
                push("Summary", self.details.pointer("/body/summary").and_then(Value::as_str).unwrap_or("").into());
            }
            "task.move" => {
                push("Move task", format!("{} ({})", st("/task/title"), self.target));
                push("From -> to", format!("{} -> {}{}", st("/task/status"), d("to"), if self.details.get("force").and_then(Value::as_bool) == Some(true) { " (forced, outside the standard flow)" } else { "" }));
                push("Reason", d("reason"));
                for i in list("/issues") { push("Open issue", i); }
            }
            "task.approve_done" => {
                push("Approve as DONE", format!("{} ({})", st("/board/core/task/title"), self.target));
                let issues = list("/board/core/issues");
                if issues.is_empty() { push("Evidence issues", "none".into()); }
                for i in issues { push("Open issue", i); }
                if self.details.get("acknowledge_open_issues").and_then(Value::as_bool) == Some(true) { push("You acknowledge", "the open issues above".into()); }
                push("Note", d("note"));
                push("Integration", st("/integration"));
            }
            "run.start" => {
                let caged = self.state.pointer("/start/caged").and_then(Value::as_bool) != Some(false);
                push("Start run for", format!("{} ({})", st("/start/task_title"), self.target));
                push("Isolation", if caged { "caged".into() } else { "UNCAGED: full access as your user".into() });
                let harness = st("/start/harness");
                let version = st("/start/binary/version");
                push("Agent", if version.is_empty() { harness.clone() } else { format!("{harness} {version}, sha256 {}", st("/start/binary/sha256").chars().take(16).collect::<String>()) });
                push("Program", st("/start/binary/path"));
                push("Model", st("/start/model"));
                if !st("/start/plan/agent/credential_provider").is_empty() {
                    push("Login", format!("{} token handed to the run (readable inside the cage)", st("/start/plan/agent/credential_provider")));
                }
                push("Devices", st("/start/plan/devices"));
                push("Base", format!("{} {}", st("/start/base_ref"), st("/start/base_commit").chars().take(10).collect::<String>()));
                push("Branch", st("/start/branch"));
                push("Working directory", st("/start/workdir"));
                push("Start request", self.details.get("request_id").and_then(Value::as_str).unwrap_or("").into());
                for w in list("/start/warnings") { push("Warning", w); }
            }
            "request.close" => {
                push("Reject start request", format!("{} for {} ({})", self.target, st("/task/title"), st("/task/id")));
                push("Note", d("note"));
            }
            "run.mark" => {
                push("Mark run", self.target.clone());
                push("From -> to", format!("{} -> {}", st("/status"), d("status")));
                push("Reason", d("reason"));
            }
            "run.stop" => push("Stop run", format!("{} (task {})", self.target, st("/task"))),
            "run.close_session" => push("Close the terminal session of run", format!("{} (task {})", self.target, st("/task"))),
            other => push("Action", format!("{other} on {}", self.target)),
        }
        out
    }

    /// Display the summary and read the answer from the controlling terminal.
    pub fn confirm_tty(self) -> AbResult<HumanConfirmation> {
        let mut tty = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty")
            .map_err(|_| AbError::ApprovalRequired("needs human confirmation on the controlling terminal".into()))?;
        let word = self.confirm_word();
        for line in self.summary() {
            writeln!(tty, "  {line}")?;
        }
        write!(tty, "Type {word} to confirm: ")?;
        tty.flush()?;
        let mut answer = String::new();
        BufReader::new(tty).read_line(&mut answer).map_err(|_| AbError::ApprovalRequired("needs human confirmation on the controlling terminal".into()))?;
        if answer.trim() != word {
            return Err(AbError::ApprovalRequired("human confirmation not given".into()));
        }
        Ok(HumanConfirmation(self))
    }
}

impl Board {
    /// Prepare a preview for the exact action and arguments to be executed.
    pub fn confirmation_preview(&self, action: &str, target: &str, details: Value) -> AbResult<ConfirmationPreview> {
        let state = self.confirmation_state(action, target, &details)?;
        let nonce = format!("{:032x}", rand::rng().random::<u128>());
        Ok(ConfirmationPreview { action: action.into(), target: target.into(), details, state, nonce })
    }

    /// The board state a confirmation is bound to. Only facts that change what the
    /// action means belong here: a live agent's heartbeat (activity, event offsets,
    /// running <-> waiting) must not invalidate what the user is looking at.
    fn confirmation_state(&self, action: &str, target: &str, details: &Value) -> AbResult<Value> {
        let run_brief = |r: &crate::model::Run| json!({"id": r.id, "active": r.status.is_active(),
            "status": if r.status.is_active() { "active".to_string() } else { r.status.to_string() }});
        let task_core = |id: &str| -> AbResult<Value> {
            let task = self.get_task(id)?;
            Ok(json!({"issues": self.evidence_issues(&task)?, "dependencies": self.open_dependencies(&task)?, "task": task}))
        };
        let task_evidence = |id: &str| -> AbResult<Value> {
            let reports: Vec<Value> = self.list_reports(id)?.iter()
                .map(|r| json!({"id": r.id, "run_id": r.run_id, "source": r.source, "valid": r.valid, "type": r.body.as_ref().map(|b| b.report_type.as_str())})).collect();
            let runs: Vec<Value> = self.list_runs_for_task(id)?.iter().map(run_brief).collect();
            Ok(json!({"core": task_core(id)?, "reports": reports, "runs": runs}))
        };
        match action {
            "decision.add" => Ok(json!({"project": self.get_project(target)?.id,
                "task": match details.get("task_id").and_then(Value::as_str) { Some(id) => Some(self.get_task(id)?.id), None => None }})),
            "decision.decide" | "decision.supersede" => Ok(json!({"decision": self.get_decision(target)?})),
            "report.submit" => Ok(json!({"task": self.get_task(target)?})),
            "task.move" => task_core(target),
            "task.approve_done" => {
                let task = self.get_task(target)?;
                Ok(json!({"board": task_evidence(target)?, "integration": crate::review::integration_note(self, &task)}))
            }
            "run.start" => {
                let opts: crate::runs::StartOpts = serde_json::from_value(details.get("opts").cloned().ok_or_else(|| AbError::Invalid("missing start options".into()))?)?;
                let request = match details.get("request_id").and_then(Value::as_str) {
                    Some(id) => Some(self.get_start_request(id)?), None => None,
                };
                let start = self.start_preview(target, &opts)?;
                let harness_config = if start.harness == crate::model::Harness::Omp { json!(self.cfg.omp) } else { json!(self.cfg.pi) };
                Ok(json!({"board": task_evidence(target)?, "start": start, "request": request,
                    "harness": harness_config, "cage_configuration": self.cfg.cage}))
            }
            "request.close" => { let request = self.get_start_request(target)?; Ok(json!({"task": self.get_task(&request.task_id)?, "request": request})) }
            // Marking rewrites a status, so it is bound to the exact status shown.
            "run.mark" => { let run = self.get_run(target)?; Ok(json!({"run": run.id, "task": run.task_id, "status": run.status.to_string()})) }
            "run.stop" | "run.close_session" => { let run = self.get_run(target)?; Ok(json!({"run": run_brief(&run), "task": run.task_id})) }
            _ => Err(AbError::Invalid(format!("unknown confirmation action {action}"))),
        }
    }

    /// Verify and consume while holding the same write transaction as mutation.
    pub(crate) fn consume_confirmation(&self, c: &Connection, confirmation: Option<HumanConfirmation>, action: &str, target: &str, details: Value) -> AbResult<()> {
        let preview = confirmation.ok_or_else(|| AbError::ApprovalRequired("needs human confirmation".into()))?.0;
        if preview.action != action || preview.target != target || preview.details != details ||
            preview.state != self.confirmation_state(action, target, &details)? {
            return Err(AbError::ApprovalRequired("confirmation is stale or does not match the displayed action; review again".into()));
        }
        // A preview only lives in the memory of the process that created it, so old nonces
        // cannot be replayed; keep them for a month for the audit trail, then drop them.
        c.execute("DELETE FROM consumed_confirmations WHERE consumed_at < ?", params![crate::util::days_ago(30)])?;
        let inserted = c.execute("INSERT OR IGNORE INTO consumed_confirmations (nonce, consumed_at) VALUES (?, ?)", params![preview.nonce, crate::util::now()])?;
        if inserted != 1 {
            return Err(AbError::ApprovalRequired("confirmation has already been used".into()));
        }
        Ok(())
    }
}
