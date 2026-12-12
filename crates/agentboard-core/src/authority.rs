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
    /// Extra lines shown to the human that are NOT bound to the confirmation (they describe git
    /// state that moves while agents work, for example same-file overlaps of a combined start).
    notes: Vec<String>,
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
            "run.start_batch" if self.state.get("items").and_then(Value::as_array).is_some_and(|a| a.iter().any(|i| i.pointer("/start/caged").and_then(Value::as_bool) == Some(false))) => "UNCAGED".into(),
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
                push("Final report", format!("{} (run {})", st("/review/final_id"), st("/review/run_id")));
                if self.state.pointer("/review/bound").and_then(Value::as_bool) == Some(true) {
                    push("Work state (candidate)", format!("{} {} {}{}", st("/review/kind"), st("/review/head").chars().take(10).collect::<String>(), st("/review/candidate_digest").chars().take(16).collect::<String>(),
                        if self.state.pointer("/review/provisional").and_then(Value::as_bool) == Some(true) { " (provisional: the run is still live)" } else { "" }));
                } else {
                    push("UNBOUND", format!("this approval is not tied to a state of the work: {}", st("/review/unbound_reason")));
                }
            }
            "proposal.keep" | "proposal.dismiss" => {
                let keep = self.action == "proposal.keep";
                push(if keep { "Keep as idea (one backlog task)" } else { "Dismiss proposal" }, format!("proposal {} of report {} (task {})", self.details.get("index").and_then(Value::as_u64).unwrap_or(0), self.target, st("/task")));
                push("Title", st("/proposal/title"));
                push("Observation", st("/proposal/observation"));
                push("Proposed experiment", st("/proposal/proposed_experiment"));
                push("Expected benefit", st("/proposal/expected_benefit"));
                push("Cost or downside", st("/proposal/cost_or_downside"));
                if !keep { push("Note", d("note")); }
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
            "project.register_repo" => {
                push("Register git repository", d("path"));
                push("Project", format!("{} ({})", st("/project/name"), self.target));
                push("Effect", "agents of this project can read it; runs work in worktrees of it".into());
            }
            "project.register_folder" => {
                push("Register folder", d("path"));
                push("Project", format!("{} ({})", st("/project/name"), self.target));
                push("Effect", "agents of this project can read it; a task that works there writes in it directly".into());
            }
            "orchestrator.open" | "challenge.start" => {
                let what = if self.action == "challenge.start" { "Start a Challenge session" } else { "Start the orchestrator session" };
                push(what, format!("project {} ({})", st("/project/name"), self.target));
                if self.action == "challenge.start" {
                    push("Claim", d("claim"));
                }
                let harness_version = st("/advisory/binary/version");
                push("Agent", format!("omp {harness_version}, sha256 {}", st("/advisory/binary/sha256").chars().take(16).collect::<String>()));
                push("Program", st("/advisory/binary/path"));
                push("Model", st("/advisory/model"));
                if !st("/advisory/plan/agent/credential_provider").is_empty() {
                    push("Login", format!("{} token handed to the session (readable inside the cage)", st("/advisory/plan/agent/credential_provider")));
                }
                push("Mounts", st("/advisory/access"));
                for w in list("/advisory/warnings") { push("Warning", w); }
            }
            "run.start_batch" => {
                let items = self.state.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
                push("Start runs", format!("{} runs with ONE confirmation", items.len()));
                for (n, it) in items.iter().enumerate() {
                    let g = |p: &str| it.pointer(p).and_then(Value::as_str).unwrap_or("").replace("r-0000000000", "<new run>");
                    let caged = it.pointer("/start/caged").and_then(Value::as_bool) != Some(false);
                    let version = g("/start/binary/version");
                    let agent = if version.is_empty() { g("/start/harness") } else { format!("{} {version}, sha256 {}", g("/start/harness"), g("/start/binary/sha256").chars().take(16).collect::<String>()) };
                    push(&format!("Run {}", n + 1), format!("{} ({}) | {} | model {} | {} | base {} {} | {}",
                        g("/start/task_title"), g("/start/task_id"), agent, g("/start/model"),
                        if caged { "caged" } else { "UNCAGED" }, g("/start/base_ref"), g("/start/base_commit").chars().take(10).collect::<String>(), g("/start/workdir")));
                }
                let mut seen = std::collections::BTreeSet::new();
                for it in &items {
                    for w in it.pointer("/start/warnings").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                        if seen.insert(w.to_string()) { push("Warning", w.to_string()); }
                    }
                }
                for n in &self.notes { push("Overlap", n.clone()); }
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
        let notes = if action == "run.start_batch" { self.batch_notes(&details) } else { vec![] };
        Ok(ConfirmationPreview { action: action.into(), target: target.into(), details, state, nonce, notes })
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
                let binding = self.review_binding(&task, details.get("final_id").and_then(Value::as_str))?;
                let mut board = task_evidence(target)?;
                // the issue list of the selected final (plus the candidate checks) replaces the default one
                board["core"]["issues"] = json!(binding.issues);
                let decisions: Vec<Value> = self.list_decisions(&task.project_id, None)?.into_iter().filter(|d| d.task_id.as_deref() == Some(target)).map(|d| json!(d)).collect();
                Ok(json!({"board": board, "integration": crate::review::integration_note(self, &task), "decisions": decisions,
                    "review": {"final_id": binding.final_id, "run_id": binding.run_id, "bound": binding.bound, "unbound_reason": binding.unbound_reason,
                        "candidate_digest": binding.candidate_digest(), "kind": binding.candidate.as_ref().map(|c| c.kind.clone()), "head": binding.candidate.as_ref().and_then(|c| c.head.clone()),
                        "provisional": binding.candidate_provisional, "sealed_digest": binding.sealed.as_ref().map(|s| s.capture.digest.clone())}}))
            }
            "proposal.keep" | "proposal.dismiss" => {
                let index = details.get("index").and_then(Value::as_u64).ok_or_else(|| AbError::Invalid("missing proposal index".into()))? as usize;
                let row = self.get_proposal(target, index)?;
                Ok(json!({"task": row.task_id, "proposal": row.proposal, "decision": row.decision.map(|d| json!({"decision": d.decision, "task_id": d.task_id}))}))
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
            "run.start_batch" => {
                let items: Vec<crate::runs::BatchItem> = serde_json::from_value(details.get("items").cloned().ok_or_else(|| AbError::Invalid("missing items".into()))?)?;
                let mut out = vec![];
                for it in &items {
                    let request = match &it.request_id { Some(id) => Some(self.get_start_request(id)?), None => None };
                    let start = self.start_preview(&it.task_id, &it.opts)?;
                    let harness_config = if start.harness == crate::model::Harness::Omp { json!(self.cfg.omp) } else { json!(self.cfg.pi) };
                    out.push(json!({"board": task_evidence(&it.task_id)?, "start": start, "request": request, "harness": harness_config}));
                }
                Ok(json!({"items": out, "cage_configuration": self.cfg.cage}))
            }
            "project.register_repo" | "project.register_folder" => Ok(json!({"project": self.get_project(target)?, "path": details.get("path")})),
            "orchestrator.open" | "challenge.start" => Ok(json!({"project": self.get_project(target)?, "advisory": self.advisory_preview_for_confirmation(action, target, details)?})),
            "request.close" => { let request = self.get_start_request(target)?; Ok(json!({"task": self.get_task(&request.task_id)?, "request": request})) }
            // Marking rewrites a status, so it is bound to the exact status shown.
            "run.mark" => { let run = self.get_run(target)?; Ok(json!({"run": run.id, "task": run.task_id, "status": run.status.to_string()})) }
            "run.stop" | "run.close_session" => { let run = self.get_run(target)?; Ok(json!({"run": run_brief(&run), "task": run.task_id})) }
            _ => Err(AbError::Invalid(format!("unknown confirmation action {action}"))),
        }
    }

    /// Lines about same-file overlap for a combined start: tasks that share a checkout or folder, and the
    /// existing same-file findings of their earlier runs. Informational only.
    fn batch_notes(&self, details: &Value) -> Vec<String> {
        let Ok(items) = serde_json::from_value::<Vec<crate::runs::BatchItem>>(details.get("items").cloned().unwrap_or(Value::Null)) else { return vec![] };
        let tasks: Vec<crate::model::Task> = items.iter().filter_map(|i| self.get_task(&i.task_id).ok()).collect();
        let mut notes = vec![];
        for (i, a) in tasks.iter().enumerate() {
            for b in &tasks[i + 1..] {
                match (&a.repository_id, &b.repository_id) {
                    (Some(x), Some(y)) if x == y => notes.push(format!("{} and {} both work in repository {x}, each in its own worktree: the board can compare their files only once they have changes, so they may touch the same files", a.id, b.id)),
                    (None, None) if a.workdir.is_some() && a.workdir == b.workdir => notes.push(format!("{} and {} both work DIRECTLY in the same folder {} (no worktree isolation): they will overwrite each other", a.id, b.id, a.workdir.clone().unwrap_or_default())),
                    _ => {}
                }
            }
        }
        let mut projects: Vec<String> = tasks.iter().map(|t| t.project_id.clone()).collect();
        projects.sort();
        projects.dedup();
        let ids: std::collections::HashSet<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
        for p in projects {
            for o in crate::review::overlaps(self, &p).unwrap_or_default() {
                if ids.contains(o.task_a.as_str()) || ids.contains(o.task_b.as_str()) {
                    notes.push(format!("{} and {} both changed: {} ({})", o.task_a, o.task_b, o.files.iter().take(4).cloned().collect::<Vec<_>>().join(", "), o.note));
                }
            }
        }
        notes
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
