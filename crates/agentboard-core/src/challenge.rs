//! Challenge: a fresh, read-only omp session for ONE disputed claim and its primary evidence.
//!
//! The board assembles a pack (the claim, the task, the reports that make the claim, the diffs of the
//! runs behind it, read-only access to their artifacts and worktrees). It never contains the author's
//! transcript: no omp session log, no terminal capture, no event log. The session answers through the
//! `challenge_answer` tool; the text is stored as a draft note on the task, labelled as agent output and
//! never as a verdict. A Challenge is started on demand: by the owner (CLI, GUI) or as a request of the
//! orchestrator that the owner confirms. Starting needs a human confirmation, like every session that
//! gets the owner's login.

use crate::advisory::Subject;
use crate::authority::HumanConfirmation;
use crate::board::{log_event, Board};
use crate::db::with_tx;
use crate::error::{AbError, AbResult};
use crate::ids::{check_id, new_id, IdKind};
use crate::model::*;
use crate::procinfo;
use crate::tmux;
use crate::util::{now, write_atomic};
use crate::{conflict, invalid};
use rusqlite::{params, OptionalExtension, Row};
use serde_json::{json, Value};
use std::path::PathBuf;

pub const MAX_CLAIM_CHARS: usize = 20_000;

fn row_note(r: &Row) -> rusqlite::Result<TaskNote> {
    Ok(TaskNote {
        id: r.get("id")?,
        project_id: r.get("project_id")?,
        task_id: r.get("task_id")?,
        kind: r.get("kind")?,
        label: r.get("label")?,
        body: r.get("body")?,
        source_id: r.get("source_id")?,
        created_by: r.get("created_by")?,
        created_at: r.get("created_at")?,
    })
}

impl Board {
    pub fn add_task_note(&self, actor: &Actor, task_id: &str, kind: &str, label: &str, body: &str, source_id: Option<&str>) -> AbResult<TaskNote> {
        let t = self.get_task(task_id)?;
        let id = new_id(IdKind::Note);
        with_tx(&self.conn, |c| {
            c.execute(
                "INSERT INTO task_notes (id,project_id,task_id,kind,label,body,source_id,created_by,created_at) VALUES (?,?,?,?,?,?,?,?,?)",
                params![id, t.project_id, task_id, kind, label, body, source_id, actor.label(), now()],
            )?;
            log_event(c, &actor.label(), Some(&t.project_id), Some(task_id), None, "task.note_added", label, json!({"note_id": id, "kind": kind}))
        })?;
        Ok(self.conn.query_row("SELECT * FROM task_notes WHERE id=?", [id], row_note)?)
    }

    pub fn list_task_notes(&self, task_id: &str) -> AbResult<Vec<TaskNote>> {
        let mut st = self.conn.prepare("SELECT * FROM task_notes WHERE task_id=? ORDER BY created_at, id")?;
        let v = st.query_map([task_id], row_note)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// Record a Challenge (status `requested`): the owner's own call, or a request of the orchestrator.
    /// `subject` is a task id (`t-...`) or a report id (`b-...`).
    pub fn create_challenge(&self, actor: &Actor, project_scope: Option<&str>, subject: &str, claim: &str) -> AbResult<AdvisoryRun> {
        if claim.trim().is_empty() {
            return Err(invalid!("a Challenge needs the claim to be challenged"));
        }
        if claim.chars().count() > MAX_CLAIM_CHARS || claim.contains('\0') {
            return Err(invalid!("the claim is too long or contains NUL characters"));
        }
        let (task, report_id) = if subject.starts_with("b-") {
            let r = self.get_report(subject)?;
            (self.get_task(&r.task_id)?, Some(r.id))
        } else {
            (self.get_task(subject)?, None)
        };
        if let Some(p) = project_scope {
            if task.project_id != p {
                return Err(AbError::NotFound(format!("{subject} in this project")));
            }
        }
        let id = new_id(IdKind::Advisory);
        let tmux_name = tmux::advisory_session_name(&id)?;
        let dir = self.challenge_dir(&id);
        with_tx(&self.conn, |c| {
            c.execute(
                "INSERT INTO advisory_runs (id,project_id,kind,status,status_note,task_id,report_id,claim,requested_by,tmux_session,dir,created_by,created_at)
                 VALUES (?,?,'challenge','requested','waiting for the owner',?,?,?,?,?,?,?,?)",
                params![id, task.project_id, task.id, report_id, claim, actor.label(), tmux_name, dir.display().to_string(), actor.label(), now()],
            )?;
            log_event(c, &actor.label(), Some(&task.project_id), Some(&task.id), None, "challenge.requested", &crate::util::clip(claim, 200), json!({"advisory_id": id, "report_id": report_id}))
        })?;
        self.get_advisory(&id)
    }

    /// The owner declined (or did not confirm) a requested Challenge. Nothing was started.
    pub fn reject_challenge(&self, actor: &Actor, id: &str, note: &str) -> AbResult<()> {
        let a = self.get_advisory(id)?;
        if a.kind != AdvisoryKind::Challenge {
            return Err(invalid!("{id} is not a Challenge"));
        }
        with_tx(&self.conn, |c| {
            let n = c.execute("UPDATE advisory_runs SET status='rejected', status_note=?, ended_at=? WHERE id=? AND status='requested'", params![note, now(), id])?;
            if n == 0 {
                return Err(conflict!("Challenge {id} is not waiting for a decision"));
            }
            log_event(c, &actor.label(), Some(&a.project_id), a.task_id.as_deref(), None, "challenge.rejected", note, json!({"advisory_id": id}))
        })
    }

    /// Start a requested Challenge. `confirmation`: action `challenge.start`, target the project, details
    /// `{"challenge_id", "claim", "model"}` (see [`Board::challenge_start_details`]).
    pub fn start_challenge(&self, actor: &Actor, id: &str, model: Option<&str>, confirmation: Option<HumanConfirmation>) -> AbResult<AdvisoryRun> {
        if confirmation.is_none() {
            return Err(AbError::ApprovalRequired("needs human confirmation".into()));
        }
        let a = self.get_advisory(id)?;
        if a.kind != AdvisoryKind::Challenge || a.status != AdvisoryStatus::Requested {
            return Err(conflict!("{id} is not a Challenge waiting to be started"));
        }
        let subject = Subject { task_id: a.task_id.clone(), report_id: a.report_id.clone(), claim: a.claim.clone() };
        let preview = self.advisory_preview(AdvisoryKind::Challenge, &a.project_id, Some(&subject), Some(id), model)?;
        if !preview.blockers.is_empty() {
            return Err(conflict!("cannot start the Challenge: {}", preview.blockers.join("; ")));
        }
        with_tx(&self.conn, |c| {
            self.consume_confirmation(c, confirmation, "challenge.start", &a.project_id, Self::challenge_start_details(&a, model))?;
            let n = c.execute(
                "UPDATE advisory_runs SET status='starting', status_note='preparing', model=?, permissions=?, boot_id=?, created_by=? WHERE id=? AND status='requested'",
                params![preview.model, serde_json::to_string(&preview.plan)?, procinfo::boot_id(), actor.label(), id],
            )?;
            if n == 0 {
                return Err(conflict!("Challenge {id} is not waiting to be started"));
            }
            log_event(c, &actor.label(), Some(&a.project_id), a.task_id.as_deref(), None, "challenge.started", &crate::util::clip(&a.claim, 200), json!({"advisory_id": id, "binary": preview.binary, "model": preview.model}))
        })?;
        let adv = self.get_advisory(id)?;
        self.launch_advisory(actor, &adv, &preview)?;
        self.get_advisory(id)
    }

    /// The `details` of a `challenge.start` confirmation.
    pub fn challenge_start_details(a: &AdvisoryRun, model: Option<&str>) -> Value {
        json!({"challenge_id": a.id, "claim": a.claim, "model": model})
    }

    /// Write the evidence pack and the opening message into the session's input directory.
    pub fn build_challenge_pack(&self, adv: &AdvisoryRun) -> AbResult<()> {
        let input = PathBuf::from(&adv.dir).join("input");
        let pack = input.join("pack");
        let _ = std::fs::remove_dir_all(&pack);
        std::fs::create_dir_all(pack.join("reports"))?;
        let subject = Subject { task_id: adv.task_id.clone(), report_id: adv.report_id.clone(), claim: adv.claim.clone() };
        let task = self.get_task(adv.task_id.as_deref().ok_or_else(|| invalid!("a Challenge needs a task"))?)?;
        let runs = self.challenge_runs(&subject)?;
        write_atomic(&pack.join("claim.md"), format!("# Claim to challenge\n\n{}\n", adv.claim.trim()).as_bytes())?;
        let mut t = format!("# Task {} [{}] {}\n\n", task.id, task.status, task.title);
        for (n, v) in [
            ("Description", &task.description), ("Goal", &task.goal), ("Inputs", &task.inputs), ("Constraints", &task.constraints),
            ("Acceptance criteria", &task.acceptance_criteria), ("Evidence expected", &task.required_evidence), ("Interface contract", &task.interface_contract),
        ] {
            if !v.trim().is_empty() {
                t.push_str(&format!("## {n}\n{}\n\n", v.trim()));
            }
        }
        write_atomic(&pack.join("task.md"), t.as_bytes())?;
        // the reports that make the claim (what the author says, not how it got there)
        let reports: Vec<Report> = match &adv.report_id {
            Some(rid) => {
                let r = self.get_report(rid)?;
                let run = r.run_id.clone();
                self.list_reports(&task.id)?.into_iter().filter(|x| x.id == r.id || (run.is_some() && x.run_id == run)).collect()
            }
            None => self.list_reports(&task.id)?,
        };
        let mut index = String::from("# Files of this pack\n\n- claim.md: the claim\n- task.md: the task as the owner wrote it\n");
        for r in &reports {
            write_atomic(&pack.join(format!("reports/{}.json", r.id)), serde_json::to_string_pretty(r)?.as_bytes())?;
            index.push_str(&format!("- reports/{}.json: {} report ({})\n", r.id, r.source, r.body.as_ref().map(|b| b.report_type.to_string()).unwrap_or_else(|| "rejected".into())));
        }
        let mut runs_md = String::from("# Runs behind the claim\n\n");
        let mut evidence_md = String::from("# Evidence the reports point to\n\n");
        for r in &runs {
            runs_md.push_str(&format!("- run {} ({}, branch {}, base {} {}, worktree {}); its artifacts are mounted at /agentboard/evidence/{}\n", r.id, r.status, r.branch.clone().unwrap_or_else(|| "-".into()), r.base_ref.clone().unwrap_or_default(), r.base_commit.clone().unwrap_or_default(), r.worktree_path.clone().unwrap_or_else(|| "none".into()), r.id));
            if let (Some(wt), Some(base)) = (&r.worktree_path, &r.base_commit) {
                let wt = PathBuf::from(wt);
                if wt.is_dir() {
                    if let Ok((d, _)) = crate::git::diff(&wt, base, usize::MAX / 2) {
                        write_atomic(&pack.join(format!("diff-{}.patch", r.id)), d.as_bytes())?;
                        index.push_str(&format!("- diff-{}.patch: complete diff of run {} against its base (tracked files)\n", r.id, r.id));
                    }
                    if let Ok(c) = crate::git::changes(&wt, base) {
                        write_atomic(&pack.join(format!("changes-{}.txt", r.id)), format!("{}\n\nuncommitted:\n{}\n", c.files.join("\n"), c.uncommitted.join("\n")).as_bytes())?;
                        index.push_str(&format!("- changes-{}.txt: files changed by run {}\n", r.id, r.id));
                    }
                }
            }
            let art = self.cfg.run_dir(&r.id).join("artifacts");
            if let Ok(rd) = std::fs::read_dir(&art) {
                let mut names: Vec<String> = rd.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
                names.sort();
                evidence_md.push_str(&format!("Artifacts of run {} (/agentboard/evidence/{}): {}\n", r.id, r.id, if names.is_empty() { "none".into() } else { names.join(", ") }));
            }
        }
        for r in &reports {
            if let Some(b) = &r.body {
                for t in &b.tests {
                    if let Some(e) = &t.evidence_reference {
                        evidence_md.push_str(&format!("- report {} test \"{}\" [{}] points to: {e}\n", r.id, t.command_or_description, t.result));
                    }
                }
            }
        }
        write_atomic(&pack.join("runs.md"), runs_md.as_bytes())?;
        write_atomic(&pack.join("evidence.md"), evidence_md.as_bytes())?;
        index.push_str("- runs.md, evidence.md: runs and referenced evidence\n");
        write_atomic(&pack.join("INDEX.md"), index.as_bytes())?;
        let opening = format!("Challenge this claim. Read /agentboard/in/pack/INDEX.md and /agentboard/in/pack/claim.md first.\n\n> {}\n\nFind the strongest counter-observation the evidence allows and the cheapest check that would falsify the claim, then call challenge_answer.\n", adv.claim.trim().replace('\n', "\n> "));
        write_atomic(&input.join("opening.md"), opening.as_bytes())?;
        Ok(())
    }

    /// Answers written by a Challenge session become draft notes on the task.
    pub(crate) fn ingest_challenge_answers(&self, adv: &AdvisoryRun) -> AbResult<()> {
        let dir = PathBuf::from(&adv.dir).join("output/answers");
        if !crate::reports::is_real_dir(&dir) {
            return Ok(());
        }
        let Some(task_id) = adv.task_id.as_deref() else { return Ok(()) };
        let mut names: Vec<String> = std::fs::read_dir(&dir)?.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.ends_with(".json") && !n.starts_with('.') && n.len() <= 100 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))).collect();
        names.sort();
        for name in names {
            let source = format!("{}/{name}", adv.id);
            let known: Option<String> = self.conn.query_row("SELECT id FROM task_notes WHERE source_id=?", [&source], |r| r.get(0)).optional()?;
            if known.is_some() {
                continue;
            }
            use std::io::Read;
            let Ok(f) = crate::reports::open_confined(&dir.join(&name), &dir) else { continue };
            let mut buf = Vec::new();
            if f.take(crate::reports::MAX_REPORT_BYTES + 1).read_to_end(&mut buf).is_err() || buf.len() as u64 > crate::reports::MAX_REPORT_BYTES {
                continue;
            }
            let Ok(v) = serde_json::from_slice::<Value>(&buf) else { continue };
            let get = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
            let (counter, check, more) = (get("counter_observation"), get("cheapest_check"), get("notes"));
            if counter.is_empty() && check.is_empty() {
                continue;
            }
            let mut body = format!("Claim that was challenged:\n{}\n\nStrongest counter-observation:\n{counter}\n\nCheapest check that would falsify it:\n{check}\n", adv.claim.trim());
            if !more.is_empty() {
                body.push_str(&format!("\nFurther notes:\n{more}\n"));
            }
            let label = format!("AGENT OUTPUT - Challenge {} (a fresh omp session that saw only the claim and its evidence). Not a verdict; the owner decides.", adv.id);
            self.add_task_note(&Actor { kind: "challenge".into(), via: "runner".into() }, task_id, "challenge_draft", &label, &body, Some(&source))?;
        }
        Ok(())
    }

    /// Pending Challenge requests (waiting for the owner).
    pub fn pending_challenges(&self, project_id: Option<&str>) -> AbResult<Vec<AdvisoryRun>> {
        Ok(self.list_advisory(project_id, Some(AdvisoryKind::Challenge))?.into_iter().filter(|a| a.status == AdvisoryStatus::Requested).collect())
    }

    pub fn check_challenge_id(id: &str) -> AbResult<()> {
        check_id(IdKind::Advisory, id)
    }
}
