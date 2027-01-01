//! "Needs you": the one definition of what waits for the owner, used by the GUI and the CLI.
//!
//! Every item is derived from the database each time it is asked for (nothing lives in GUI state), so
//! closing and reopening the GUI shows the same items. It is a filtered view, not another lane of the
//! board. Non-blocking proposals never appear here.
//!
//! Priority (lower = more urgent), oldest first inside a priority:
//! 1. pending start requests, and Challenges the orchestrator asked for that wait for the owner
//! 2. a blocking worker question (shown with whether the run is still working, idle or ended)
//! 3. open decisions
//! 4. tasks in review with a final report
//! 5. failed or `unknown` runs
//! 6. messages to a worker whose delivery is unknown
//!    (also priority 5: a GitHub push or publish that failed, until a later one worked)
//! 7. what agents created or changed that you have not opened yet (one line per project, never blocks anything)
//! 8. repositories without a complete GitHub copy (`github_copy`, one line per project, lowest priority)

use crate::board::Board;
use crate::error::AbResult;
use crate::model::*;
use crate::util::{clip, one_line};
use rusqlite::params;
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct NeedsItem {
    pub priority: u8,
    /// `start_request` | `challenge_request` | `question` | `decision` | `review` | `run_problem` | `message` | `agent_new`
    pub category: String,
    pub project_id: String,
    pub task_id: Option<String>,
    /// The id the item is about (request, report, decision, task, run or message).
    pub ref_id: String,
    pub title: String,
    pub detail: String,
    /// For questions: `working` | `idle` | `ended (<status>)`; otherwise absent.
    pub run_state: Option<String>,
    /// When the item started waiting (RFC 3339), the sort key inside a priority.
    pub since: String,
}

impl NeedsItem {
    pub fn category_label(&self) -> &'static str {
        match self.category.as_str() {
            "start_request" => "Start request",
            "challenge_request" => "Challenge request",
            "question" => "Question",
            "decision" => "Decision",
            "review" => "Review",
            "run_problem" => "Run problem",
            "message" => "Message not confirmed",
            "agent_new" => "New from agents",
            "github_failed" => "GitHub problem",
            "github_copy" => "No GitHub copy",
            _ => "Needs you",
        }
    }

    /// The same single line in GUI and CLI.
    pub fn line(&self) -> String {
        let state = self.run_state.as_ref().map(|s| format!(" [run {s}]")).unwrap_or_default();
        let detail = if self.detail.trim().is_empty() { String::new() } else { format!(" - {}", clip(&one_line(&self.detail), 160)) };
        format!("{}: {}{state}{detail}", self.category_label(), one_line(&self.title))
    }
}

/// How a run of a question looks right now.
pub fn run_state(run: &Run) -> String {
    if run.status.is_active() {
        match (run.status, run.activity.as_str()) {
            (RunStatus::WaitingForUser, _) | (_, "idle") | (_, "ui_prompt") => "idle".into(),
            (RunStatus::Unknown, _) => "unknown".into(),
            _ => "working".into(),
        }
    } else {
        format!("ended ({})", run.status)
    }
}

fn is_final(r: &Report) -> bool {
    r.valid && r.body.as_ref().is_some_and(|b| b.report_type == ReportType::Final)
}

/// All items for one project, or for every project.
pub fn needs_you(board: &Board, project_id: Option<&str>) -> AbResult<Vec<NeedsItem>> {
    let projects: Vec<String> = match project_id {
        Some(p) => vec![board.get_project(p)?.id],
        None => board.list_projects()?.into_iter().map(|p| p.id).collect(),
    };
    let mut items = vec![];
    for pid in &projects {
        // 1. start requests and Challenges waiting for the owner
        for r in board.list_start_requests(Some(pid), true)? {
            let title = board.get_task(&r.task_id).map(|t| t.title).unwrap_or_default();
            items.push(NeedsItem { priority: 1, category: "start_request".into(), project_id: pid.clone(), task_id: Some(r.task_id.clone()), ref_id: r.id.clone(), title: format!("{} wants to start task {} {}", r.requested_by, r.task_id, title), detail: r.note.clone(), run_state: None, since: r.requested_at.clone() });
        }
        for a in board.list_advisory(Some(pid), Some(AdvisoryKind::Challenge))?.into_iter().filter(|a| a.status == AdvisoryStatus::Requested) {
            items.push(NeedsItem { priority: 1, category: "challenge_request".into(), project_id: pid.clone(), task_id: a.task_id.clone(), ref_id: a.id.clone(), title: format!("{} asks for a Challenge", a.requested_by.clone().unwrap_or_else(|| "orchestrator".into())), detail: a.claim.clone(), run_state: None, since: a.created_at.clone() });
        }
        // tasks: questions, review, run problems
        for t in board.list_tasks(pid, None)? {
            if t.status == TaskStatus::Done {
                continue;
            }
            let runs = board.list_runs_for_task(&t.id)?;
            let reports = board.list_reports(&t.id)?;
            if let Some(run) = runs.last() {
                // 2. the last valid report of the latest run is a question
                let last = reports.iter().rfind(|r| r.valid && r.run_id.as_deref() == Some(run.id.as_str()));
                if let Some((rep, b)) = last.and_then(|r| r.body.as_ref().map(|b| (r, b))) {
                    if b.report_type == ReportType::Question {
                        items.push(NeedsItem { priority: 2, category: "question".into(), project_id: pid.clone(), task_id: Some(t.id.clone()), ref_id: rep.id.clone(), title: format!("Question on task {} {}", t.id, t.title), detail: b.summary.clone(), run_state: Some(run_state(run)), since: rep.received_at.clone() });
                    }
                }
                // 5. failed or unknown latest run
                if matches!(run.status, RunStatus::Failed | RunStatus::Unknown) {
                    items.push(NeedsItem { priority: 5, category: "run_problem".into(), project_id: pid.clone(), task_id: Some(t.id.clone()), ref_id: run.id.clone(), title: format!("Run {} of task {} {} is {}", run.id, t.id, t.title, run.status), detail: run.status_note.clone(), run_state: None, since: run.ended_at.clone().unwrap_or_else(|| run.created_at.clone()) });
                }
            }
            // 4. in review with a final report that counts
            if t.status == TaskStatus::Review {
                if let Some(f) = board.default_final(&t.id)? {
                    debug_assert!(is_final(&f));
                    items.push(NeedsItem { priority: 4, category: "review".into(), project_id: pid.clone(), task_id: Some(t.id.clone()), ref_id: t.id.clone(), title: format!("Task {} {} is in review", t.id, t.title), detail: format!("final report {}", f.id), run_state: None, since: t.status_changed_at.clone() });
                }
            }
        }
        // 3. open decisions
        for d in board.list_decisions(pid, Some(DecisionStatus::Open))? {
            items.push(NeedsItem { priority: 3, category: "decision".into(), project_id: pid.clone(), task_id: d.task_id.clone(), ref_id: d.id.clone(), title: d.title.clone(), detail: d.body.clone(), run_state: None, since: d.created_at.clone() });
        }
        // 6. messages without a receipt for a run that is over
        let mut st = board.conn.prepare(
            "SELECT m.id, m.run_id, m.sender, m.text, m.created_at, r.task_id FROM run_messages m JOIN runs r ON r.id=m.run_id
             WHERE m.project_id=? AND m.delivered_at IS NULL AND r.status NOT IN ('starting','running','waiting_for_user','unknown') ORDER BY m.created_at, m.id",
        )?;
        let rows = st.query_map(params![pid], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?)))?.collect::<Result<Vec<_>, _>>()?;
        for (id, run, sender, text, created, task) in rows {
            items.push(NeedsItem { priority: 6, category: "message".into(), project_id: pid.clone(), task_id: Some(task), ref_id: id, title: format!("Message from {sender} to run {run}: delivery unknown"), detail: text, run_state: None, since: created });
        }
        // 7. unseen work of agents
        let unseen = board.unseen_agent_items(Some(pid))?;
        if !unseen.tasks.is_empty() || !unseen.decisions.is_empty() {
            let mut lines: Vec<String> = unseen.tasks.iter().map(|t| format!("{} {} (from {})", t.id, one_line(&t.title), t.unseen_from().unwrap_or_default())).collect();
            lines.extend(unseen.decisions.iter().map(|d| format!("{} {} (from {})", d.id, one_line(&d.title), d.unseen_from().unwrap_or_default())));
            let since = unseen.tasks.iter().filter_map(|t| t.agent_touched_at.clone()).chain(unseen.decisions.iter().filter_map(|d| d.agent_touched_at.clone())).min().unwrap_or_default();
            items.push(NeedsItem { priority: 7, category: "agent_new".into(), project_id: pid.clone(), task_id: None, ref_id: pid.clone(), title: format!("new from agents: {} tasks, {} decisions", unseen.tasks.len(), unseen.decisions.len()), detail: lines.join("; "), run_state: None, since });
        }
        items.extend(crate::github::needs_items(board, pid));
    }
    items.sort_by(|a, b| (a.priority, &a.since, &a.ref_id).cmp(&(b.priority, &b.since, &b.ref_id)));
    Ok(items)
}
