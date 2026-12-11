//! Derived views shared by GUI, CLI and Hermes: task cards and the compact,
//! paginated project overview. The overview never contains terminal logs or
//! full reports; details are fetched per task on request.

use crate::board::Board;
use crate::error::AbResult;
use crate::model::*;
use crate::util::{clip, one_line};
use serde::Serialize;

/// Report situation of a task, derived from stored reports and runs.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReportState {
    /// No run and no report yet.
    None,
    /// Run active, no final report yet (progress/question reports may exist).
    Pending,
    /// A valid final report exists (an agent statement, not proof).
    FinalReceived,
    /// A run ended without delivering a final report.
    Missing,
    /// Reports were rejected as invalid and no valid final exists.
    Rejected,
}

impl ReportState {
    pub fn label(self) -> &'static str {
        match self {
            ReportState::None => "no report yet",
            ReportState::Pending => "report pending",
            ReportState::FinalReceived => "final report received",
            ReportState::Missing => "FINAL REPORT MISSING",
            ReportState::Rejected => "report rejected",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskCard {
    pub task: Task,
    /// Most relevant run: the active one, else the newest.
    pub run: Option<Run>,
    pub report_state: ReportState,
    pub open_decisions: usize,
    /// Titles of the open decisions of this task (shown on the card).
    #[serde(default)]
    pub decision_titles: Vec<String>,
    pub blocked_dependencies: Vec<String>,
    /// Unfinished evidence items (tests not run/failed, missing report...). Only
    /// computed for tasks in review or with reports to keep the board cheap.
    pub issues: Vec<String>,
    /// Open question/decision from the latest report, or the run error.
    pub attention: Option<String>,
}

pub fn report_state(board: &Board, task: &Task, runs: &[Run]) -> AbResult<ReportState> {
    let reports = board.list_reports(&task.id)?;
    let has_final = reports.iter().any(|r| r.valid && r.body.as_ref().map(|b| b.report_type == ReportType::Final).unwrap_or(false));
    if has_final {
        return Ok(ReportState::FinalReceived);
    }
    if runs.iter().any(|r| r.status.is_active()) {
        return Ok(ReportState::Pending);
    }
    if runs.iter().any(|r| !r.status.is_active()) {
        return Ok(if reports.iter().any(|r| !r.valid) { ReportState::Rejected } else { ReportState::Missing });
    }
    Ok(ReportState::None)
}

pub fn task_cards(board: &Board, project_id: &str) -> AbResult<Vec<TaskCard>> {
    let tasks = board.list_tasks(project_id, None)?;
    let open_decisions = board.list_decisions(project_id, Some(DecisionStatus::Open))?;
    let mut cards = vec![];
    for t in tasks {
        let runs = board.list_runs_for_task(&t.id)?;
        let run = runs.iter().find(|r| r.status.is_active()).or(runs.last()).cloned();
        let rs = report_state(board, &t, &runs)?;
        let blocked_dependencies = board.open_dependencies(&t)?.into_iter().map(|d| d.id).collect();
        let issues = if matches!(t.status, TaskStatus::Review | TaskStatus::Done) || rs != ReportState::None {
            if t.status == TaskStatus::Done { vec![] } else { board.evidence_issues(&t)? }
        } else {
            vec![]
        };
        let reports = board.list_reports(&t.id)?;
        let latest = reports.iter().rev().find(|r| r.valid);
        let mut attention = None;
        if let Some(b) = latest.and_then(|r| r.body.as_ref()) {
            if b.report_type == ReportType::Question || !b.decisions_needed.is_empty() {
                attention = Some(b.decisions_needed.first().cloned().unwrap_or_else(|| clip(&b.summary, 120)));
            }
        }
        if attention.is_none() {
            if let Some(r) = &run {
                if matches!(r.status, RunStatus::Failed | RunStatus::Interrupted | RunStatus::Unknown) {
                    attention = Some(format!("run {}: {}", r.status, if r.status_note.is_empty() { "no details recorded" } else { &r.status_note }));
                }
            }
        }
        let decision_titles: Vec<String> = open_decisions.iter().filter(|d| d.task_id.as_deref() == Some(&t.id)).map(|d| d.title.clone()).collect();
        let od = decision_titles.len();
        cards.push(TaskCard { task: t, run, report_state: rs, open_decisions: od, decision_titles, blocked_dependencies, issues, attention });
    }
    Ok(cards)
}

#[derive(Debug, Clone, Serialize)]
pub struct Overview {
    pub project_id: String,
    pub name: String,
    pub goal: String,
    pub counts: std::collections::BTreeMap<String, usize>,
    pub active_runs: usize,
    pub unknown_runs: usize,
    pub decisions_needed: Vec<String>,
    pub risks: Vec<String>,
    pub pending_start_requests: Vec<String>,
    pub overlaps: Vec<String>,
    pub tasks: Vec<TaskLine>,
    pub page: usize,
    pub page_size: usize,
    pub total_tasks: usize,
    pub truncated_lists: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskLine {
    pub id: String,
    pub title: String,
    pub status: TaskStatus,
    pub run: Option<String>,
    pub report: ReportState,
    pub note: String,
}

const LIST_CAP: usize = 8;

pub fn project_overview(board: &Board, project_id: &str, page: usize, page_size: usize) -> AbResult<Overview> {
    let project = board.get_project(project_id)?;
    let cards = task_cards(board, project_id)?;
    let mut counts = std::collections::BTreeMap::new();
    for s in TaskStatus::ALL {
        counts.insert(s.as_str().to_string(), 0usize);
    }
    for c in &cards {
        *counts.get_mut(c.task.status.as_str()).unwrap() += 1;
    }
    let mut decisions: Vec<String> = board
        .list_decisions(project_id, Some(DecisionStatus::Open))?
        .into_iter()
        .map(|d| format!("{} [{}]{}", one_line(&d.title), d.id, d.task_id.map(|t| format!(" (task {t})")).unwrap_or_default()))
        .collect();
    let mut risks = vec![];
    for c in &cards {
        if c.task.status == TaskStatus::Done {
            continue;
        }
        if let Some(r) = &c.run {
            if r.status == RunStatus::Unknown {
                risks.push(format!("{}: run {} state UNKNOWN ({})", c.task.id, r.id, one_line(&r.status_note)));
            }
            if !r.caged && r.status.is_active() {
                risks.push(format!("{}: run {} is UNCAGED", c.task.id, r.id));
            }
        }
        if c.report_state == ReportState::Missing {
            risks.push(format!("{}: run ended without final report", c.task.id));
        }
        if let Some(b) = board.list_reports(&c.task.id)?.iter().rev().find(|r| r.valid && r.body.as_ref().map(|b| b.report_type == ReportType::Final).unwrap_or(false)).and_then(|r| r.body.clone()) {
            for t in b.tests.iter().filter(|t| t.result != TestResult::Passed) {
                risks.push(format!("{}: test {}: {}", c.task.id, t.result, clip(&one_line(&t.command_or_description), 100)));
            }
            for r in b.risks.iter().take(2) {
                risks.push(format!("{}: {}", c.task.id, clip(&one_line(r), 140)));
            }
            for d in &b.decisions_needed {
                decisions.push(format!("{} (reported by agent, task {})", clip(&one_line(d), 140), c.task.id));
            }
        }
    }
    let ov = crate::review::overlaps(board, project_id)?;
    let overlaps: Vec<String> = ov.iter().map(|o| format!("{} and {} both change: {} ({})", o.task_a, o.task_b, o.files.iter().take(4).cloned().collect::<Vec<_>>().join(", "), clip(&o.note, 90))).collect();
    let pending: Vec<String> = board
        .list_start_requests(Some(project_id), true)?
        .into_iter()
        .map(|r| format!("{} wants to start task {} (request {})", r.requested_by, r.task_id, r.id))
        .collect();
    let mut truncated = vec![];
    let mut cap = |name: &str, v: &mut Vec<String>| {
        if v.len() > LIST_CAP {
            truncated.push(format!("{name}: {} more not shown", v.len() - LIST_CAP));
            v.truncate(LIST_CAP);
        }
    };
    let mut overlaps = overlaps;
    let mut pending = pending;
    cap("decisions", &mut decisions);
    cap("risks", &mut risks);
    cap("overlaps", &mut overlaps);
    cap("pending_start_requests", &mut pending);
    let total = cards.len();
    // open work first (not done), most relevant statuses first
    let rank = |s: TaskStatus| match s {
        TaskStatus::Blocked => 0,
        TaskStatus::Review => 1,
        TaskStatus::InProgress => 2,
        TaskStatus::Ready => 3,
        TaskStatus::Backlog => 4,
        TaskStatus::Done => 5,
    };
    let mut lines: Vec<TaskLine> = cards
        .iter()
        .map(|c| TaskLine {
            id: c.task.id.clone(),
            title: clip(&one_line(&c.task.title), 70),
            status: c.task.status,
            run: c.run.as_ref().map(|r| format!("{} {}{}", r.id, r.status, if r.caged { "" } else { " UNCAGED" })),
            report: c.report_state,
            note: c.attention.clone().map(|a| clip(&one_line(&a), 100)).unwrap_or_default(),
        })
        .collect();
    lines.sort_by_key(|l| rank(l.status));
    let page_size = page_size.clamp(1, 50);
    let start = page.saturating_mul(page_size);
    let tasks = lines.into_iter().skip(start).take(page_size).collect();
    let active_runs = board.list_runs(Some(project_id), true)?.iter().filter(|r| r.status != RunStatus::Unknown).count();
    let unknown_runs = board.list_runs(Some(project_id), true)?.iter().filter(|r| r.status == RunStatus::Unknown).count();
    Ok(Overview {
        project_id: project.id,
        name: project.name,
        goal: clip(&one_line(&project.goal), 400),
        counts,
        active_runs,
        unknown_runs,
        decisions_needed: decisions,
        risks,
        pending_start_requests: pending,
        overlaps,
        tasks,
        page,
        page_size,
        total_tasks: total,
        truncated_lists: truncated,
    })
}

pub fn render_overview(o: &Overview) -> String {
    let mut s = String::new();
    s.push_str(&format!("Project: {} [{}]\n", o.name, o.project_id));
    s.push_str(&format!("Goal: {}\n", if o.goal.is_empty() { "(not set)" } else { &o.goal }));
    let c = |k: &str| o.counts.get(k).copied().unwrap_or(0);
    s.push_str(&format!(
        "Tasks: backlog {} · ready {} · in progress {} · ready for review {} · blocked {} · done {}\n",
        c("backlog"), c("ready"), c("in_progress"), c("review"), c("blocked"), c("done")
    ));
    s.push_str(&format!("Runs active: {}{}\n", o.active_runs, if o.unknown_runs > 0 { format!(" (+{} with UNKNOWN state)", o.unknown_runs) } else { String::new() }));
    let list = |s: &mut String, title: &str, v: &[String]| {
        if !v.is_empty() {
            s.push_str(&format!("\n{title}:\n"));
            for x in v {
                s.push_str(&format!("- {x}\n"));
            }
        }
    };
    list(&mut s, "Decisions needed", &o.decisions_needed);
    list(&mut s, "Risks / gaps", &o.risks);
    list(&mut s, "Pending start requests (user must approve)", &o.pending_start_requests);
    list(&mut s, "Possible overlaps (hint, no guarantee)", &o.overlaps);
    if !o.truncated_lists.is_empty() {
        s.push_str(&format!("({})\n", o.truncated_lists.join("; ")));
    }
    s.push_str(&format!("\nTasks (page {}, {} of {} shown):\n", o.page, o.tasks.len(), o.total_tasks));
    for t in &o.tasks {
        s.push_str(&format!(
            "- {} [{}] {} | run: {} | {}{}\n",
            t.id, t.status, t.title,
            t.run.clone().unwrap_or_else(|| "-".into()),
            t.report.label(),
            if t.note.is_empty() { String::new() } else { format!(" | ! {}", t.note) }
        ));
    }
    if (o.page + 1) * o.page_size < o.total_tasks {
        s.push_str(&format!("(next page: --page {})\n", o.page + 1));
    }
    s.push_str("\nDetails only on demand: `agentboard task show <task-id>` · reports: `agentboard report list <task-id>`\n");
    s
}
