//! Proposals: typed follow-up ideas that a worker puts into a report (report schema v2).
//!
//! A proposal is data. It becomes a backlog task only when the owner keeps it, and then at most once
//! per (report, proposal number): the primary key of `proposal_decisions` makes a second keep (a
//! double click, a re-ingested report, the GUI and the CLI at the same time) fail instead of creating
//! a second task. Dismissing records the owner's decision and nothing else. Both are privileged
//! actions with a human confirmation, like every change the owner decides.

use crate::authority::HumanConfirmation;
use crate::board::{log_event, Board};
use crate::db::with_tx;
use crate::error::{AbError, AbResult};
use crate::ids::{check_id, new_id, IdKind};
use crate::model::*;
use crate::util::now;
use crate::{conflict, invalid};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use serde_json::json;

#[derive(Clone, Debug, Serialize)]
pub struct ProposalDecision {
    pub decision: String,
    pub task_id: Option<String>,
    pub note: String,
    pub decided_at: String,
    pub decided_by: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProposalRow {
    pub report_id: String,
    /// 1-based position of the proposal in its report.
    pub index: usize,
    pub task_id: String,
    pub run_id: Option<String>,
    pub report_type: ReportType,
    pub proposal: Proposal,
    pub decision: Option<ProposalDecision>,
}

/// Text of the backlog task a kept proposal becomes: every field of the proposal as written.
fn task_description(p: &Proposal, report_id: &str, index: usize, source_task: &str) -> String {
    let mut s = format!("Idea from proposal {index} of report {report_id} (task {source_task}).\n\nObservation:\n{}\n\nProposed experiment:\n{}\n", p.observation.trim(), p.proposed_experiment.trim());
    for (label, v) in [("Expected benefit", &p.expected_benefit), ("Cost or downside", &p.cost_or_downside), ("Evidence", &p.evidence_ref), ("Scope", &p.scope)] {
        if !v.trim().is_empty() {
            s.push_str(&format!("\n{label}:\n{}\n", v.trim()));
        }
    }
    s
}

impl Board {
    /// The report file exactly as the agent wrote it (`None` for reports stored before schema v2 or written by the user).
    pub fn report_raw(&self, report_id: &str) -> AbResult<Option<String>> {
        check_id(IdKind::Report, report_id)?;
        Ok(self.conn.query_row("SELECT raw_body FROM reports WHERE id=?", [report_id], |r| r.get::<_, Option<String>>(0)).optional()?.flatten())
    }

    pub fn proposal_decision(&self, report_id: &str, index: usize) -> AbResult<Option<ProposalDecision>> {
        Ok(self
            .conn
            .query_row("SELECT decision, task_id, note, decided_at, decided_by FROM proposal_decisions WHERE report_id=? AND idx=?", params![report_id, index as i64], |r| {
                Ok(ProposalDecision { decision: r.get(0)?, task_id: r.get(1)?, note: r.get(2)?, decided_at: r.get(3)?, decided_by: r.get(4)? })
            })
            .optional()?)
    }

    /// One proposal of a valid report (`index` counts from 1).
    pub fn get_proposal(&self, report_id: &str, index: usize) -> AbResult<ProposalRow> {
        let rep = self.get_report(report_id)?;
        let body = rep.body.as_ref().ok_or_else(|| invalid!("report {report_id} is not a valid report"))?;
        let p = index.checked_sub(1).and_then(|i| body.proposals.get(i)).ok_or_else(|| AbError::NotFound(format!("proposal {index} in report {report_id} ({} proposal(s))", body.proposals.len())))?.clone();
        Ok(ProposalRow { report_id: rep.id.clone(), index, task_id: rep.task_id.clone(), run_id: rep.run_id.clone(), report_type: body.report_type, proposal: p, decision: self.proposal_decision(report_id, index)? })
    }

    /// Proposals of the valid reports of a project (or of one task, or one report), oldest report
    /// first. `only_open` leaves out those the owner already kept or dismissed.
    pub fn list_proposals(&self, project_id: Option<&str>, task_id: Option<&str>, report_id: Option<&str>, only_open: bool) -> AbResult<Vec<ProposalRow>> {
        let mut st = self.conn.prepare(
            "SELECT r.id FROM reports r JOIN tasks t ON t.id=r.task_id WHERE r.valid=1 AND r.body LIKE '%\"proposals\":[{%' AND (?1 IS NULL OR t.project_id=?1) AND (?2 IS NULL OR r.task_id=?2) AND (?3 IS NULL OR r.id=?3) ORDER BY r.received_at, r.rowid",
        )?;
        let ids = st.query_map(params![project_id, task_id, report_id], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        let mut out = vec![];
        for id in ids {
            let rep = self.get_report(&id)?;
            let Some(body) = &rep.body else { continue };
            for (i, p) in body.proposals.iter().enumerate() {
                let decision = self.proposal_decision(&id, i + 1)?;
                if only_open && decision.is_some() {
                    continue;
                }
                out.push(ProposalRow { report_id: id.clone(), index: i + 1, task_id: rep.task_id.clone(), run_id: rep.run_id.clone(), report_type: body.report_type, proposal: p.clone(), decision });
            }
        }
        Ok(out)
    }

    /// Keep a proposal as an idea: one backlog task, linked to the source task and report.
    pub fn keep_proposal(&self, actor: &Actor, report_id: &str, index: usize, confirmation: Option<HumanConfirmation>) -> AbResult<Task> {
        self.decide_proposal(actor, report_id, index, true, "", confirmation).map(|t| t.expect("keep creates a task"))
    }

    pub fn dismiss_proposal(&self, actor: &Actor, report_id: &str, index: usize, note: &str, confirmation: Option<HumanConfirmation>) -> AbResult<()> {
        self.decide_proposal(actor, report_id, index, false, note, confirmation).map(|_| ())
    }

    fn decide_proposal(&self, actor: &Actor, report_id: &str, index: usize, keep: bool, note: &str, confirmation: Option<HumanConfirmation>) -> AbResult<Option<Task>> {
        check_id(IdKind::Report, report_id)?;
        let row = self.get_proposal(report_id, index)?;
        let source = self.get_task(&row.task_id)?;
        let action = if keep { "proposal.keep" } else { "proposal.dismiss" };
        let details = if keep { json!({"index": index}) } else { json!({"index": index, "note": note}) };
        let new_task = new_id(IdKind::Task);
        let ts = now();
        with_tx(&self.conn, |c| {
            // the primary key is the last line of defence; the explicit check gives the clear message
            if let Some(d) = c.query_row("SELECT decision, task_id FROM proposal_decisions WHERE report_id=? AND idx=?", params![report_id, index as i64], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))).optional()? {
                return Err(conflict!("proposal {index} of report {report_id} was already {}{}", d.0, d.1.map(|t| format!(" (task {t})")).unwrap_or_default()));
            }
            self.consume_confirmation(c, confirmation, action, report_id, details)?;
            if keep {
                let title = crate::util::clip(row.proposal.title.trim(), 200);
                c.execute(
                    "INSERT INTO tasks (id,project_id,title,type,description,goal,inputs,constraints,acceptance_criteria,required_evidence,interface_contract,status,repository_id,workdir,created_at,updated_at,status_changed_at,position)
                     VALUES (?,?,?,?,?,'','','','','','','backlog',?,?,?,?,?,(SELECT COALESCE(MAX(position),0)+1 FROM tasks WHERE project_id=?))",
                    params![new_task, source.project_id, title, source.task_type.as_str(), task_description(&row.proposal, report_id, index, &source.id), source.repository_id, source.workdir, ts, ts, ts, source.project_id],
                )?;
                c.execute("INSERT INTO proposal_decisions (report_id,idx,decision,task_id,note,decided_at,decided_by) VALUES (?,?,'kept',?,'',?,?)", params![report_id, index as i64, new_task, ts, actor.label()])?;
                c.execute(
                    "INSERT INTO task_notes (id,project_id,task_id,kind,label,body,source_id,created_by,created_at) VALUES (?,?,?,?,?,?,?,?,?)",
                    params![new_id(IdKind::Note), source.project_id, new_task, "proposal", format!("Idea from proposal {index} of report {report_id}"), format!("Source task {}{}. Kept by the owner; the text is the worker's, unchanged.", source.id, row.run_id.as_ref().map(|r| format!(", run {r}")).unwrap_or_default()), report_id, actor.label(), ts],
                )?;
                log_event(c, &actor.label(), Some(&source.project_id), Some(&new_task), None, "task.created", &title, json!({"from_proposal": {"report_id": report_id, "index": index, "source_task": source.id}}))?;
                log_event(c, &actor.label(), Some(&source.project_id), Some(&source.id), row.run_id.as_deref(), "proposal.kept", &format!("proposal {index} of {report_id} kept as {new_task}"), json!({"report_id": report_id, "index": index, "task_id": new_task}))?;
            } else {
                c.execute("INSERT INTO proposal_decisions (report_id,idx,decision,task_id,note,decided_at,decided_by) VALUES (?,?,'dismissed',NULL,?,?,?)", params![report_id, index as i64, note, ts, actor.label()])?;
                log_event(c, &actor.label(), Some(&source.project_id), Some(&source.id), row.run_id.as_deref(), "proposal.dismissed", &format!("proposal {index} of {report_id} dismissed"), json!({"report_id": report_id, "index": index, "note": note}))?;
            }
            Ok(())
        })?;
        Ok(if keep { Some(self.get_task(&new_task)?) } else { None })
    }
}
