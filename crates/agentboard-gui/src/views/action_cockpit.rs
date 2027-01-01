//! Deterministic action shortlist for the project overview.
//!
//! Everything here is derived from the cached `ProjectData`; it never starts work or changes
//! board state. Rows only carry a navigation target (existing task view, decision dialog or
//! Agents view).

use agentboard_core::board::missing_for_ready;
use agentboard_core::model::*;
use agentboard_core::needsyou::NeedsItem;
use agentboard_core::overview::TaskCard;
use agentboard_core::util::{clip, one_line};
use std::collections::{HashMap, HashSet};

pub(super) const NEED_LIMIT: usize = 5;
pub(super) const READY_LIMIT: usize = 4;
pub(super) const IDEA_LIMIT: usize = 3;

// Match the owner's inbox priorities. Blocked cards supplement it after explicit requests.
const DECISION: u8 = 3;
const REVIEW: u8 = 4;
const BLOCKED: u8 = 7;
const DEPENDENCY: u8 = 8;
const ATTENTION: u8 = 9;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Target {
    Task(String),
    Decision { id: String, title: String },
    Needs,
    Agents,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tone {
    Start,
    Question,
    Decision,
    Review,
    Dependency,
    Danger,
    Ready,
    Idea,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Row {
    pub label: &'static str,
    pub title: String,
    pub why: String,
    pub target: Target,
    pub tone: Tone,
}

#[derive(Debug, Default)]
pub(crate) struct Cockpit {
    pub(super) needs: Vec<Row>,
    pub(super) needs_total: usize,
    pub(super) open_decisions: usize,
    pub(super) ready: Vec<Row>,
    pub(super) ready_total: usize,
    pub(super) ready_more: usize,
    pub(super) backlog_total: usize,
    pub(super) ideas: Vec<Row>,
    pub(super) ideas_more: usize,
}

enum Pending<'a> {
    Inbox(&'a NeedsItem),
    Decision(&'a Decision),
    Card(&'a TaskCard),
}

fn queue_key(c: &TaskCard) -> (i64, &str, &str) {
    (c.task.position, c.task.created_at.as_str(), c.task.id.as_str())
}

fn waiting_reason(c: &TaskCard, by_id: &HashMap<&str, &TaskCard>) -> String {
    let ids = &c.blocked_dependencies;
    let first = &ids[0];
    let name = by_id.get(first.as_str()).map(|d| one_line(&d.task.title)).unwrap_or_else(|| first.clone());
    if ids.len() == 1 { format!("Waiting on unfinished dependency: {name}") }
    else { format!("Waiting on {name} and {} more", ids.len() - 1) }
}

fn decision_reason(task_id: Option<&str>, by_id: &HashMap<&str, &TaskCard>) -> String {
    match task_id {
        Some(id) => match by_id.get(id) {
            Some(c) => format!("Open decision for task \"{}\"", clip(&one_line(&c.task.title), 64)),
            None => format!("Open decision for task {id}"),
        },
        None => "Open project decision".to_string(),
    }
}

fn row(pending: Pending<'_>, by_id: &HashMap<&str, &TaskCard>) -> Row {
    match pending {
        Pending::Decision(d) => Row {
            label: "Decision", title: one_line(&d.title), tone: Tone::Decision,
            why: decision_reason(d.task_id.as_deref(), by_id),
            target: Target::Decision { id: d.id.clone(), title: d.title.clone() },
        },
        Pending::Inbox(item) => {
            let card = item.task_id.as_deref().and_then(|id| by_id.get(id).copied());
            let task = || item.task_id.clone().map(Target::Task).unwrap_or(Target::Agents);
            let (label, tone, target, fallback) = match item.category.as_str() {
                "start_request" => ("Start request", Tone::Start, Target::Needs, "Review the requested start"),
                "challenge_request" => ("Challenge", Tone::Start, Target::Agents, "Review the proposed challenge"),
                "question" => ("Question", Tone::Question, task(), "An agent needs an answer"),
                "review" => ("Review", Tone::Review, task(), "Check the final report and evidence"),
                "run_problem" => ("Run problem", Tone::Danger, task(), "Check the latest run"),
                "message" => ("Message", Tone::Question, task(), "Delivery to the agent is unconfirmed"),
                _ => ("Needs you", Tone::Question, task(), "Waiting for your input"),
            };
            let title = one_line(card.map_or(&item.title, |c| &c.task.title));
            let detail = if item.category == "review" {
                card.and_then(|c| c.issues.first()).map_or(fallback, String::as_str)
            } else if item.detail.trim().is_empty() { fallback } else { item.detail.as_str() };
            Row { label, title, why: one_line(detail), tone, target }
        }
        Pending::Card(c) => {
            let (label, tone, why) = if c.task.status == TaskStatus::Review {
                ("Review", Tone::Review, c.issues.first().map_or_else(|| "Check the work and evidence".into(), |s| one_line(s)))
            } else if c.task.status == TaskStatus::Blocked {
                ("Blocked", Tone::Danger, one_line(&c.task.blocked_reason))
            } else if !c.blocked_dependencies.is_empty() {
                ("Dependency", Tone::Dependency, waiting_reason(c, by_id))
            } else {
                ("Needs attention", Tone::Question, one_line(c.attention.as_deref().unwrap()))
            };
            Row { label, tone, why, title: one_line(&c.task.title), target: Target::Task(c.task.id.clone()) }
        }
    }
}

pub(super) fn build(cards: &[TaskCard], needs: &[NeedsItem], decisions: &[Decision]) -> Cockpit {
    let by_id: HashMap<_, _> = cards.iter().map(|c| (c.task.id.as_str(), c)).collect();
    let mut ranked = Vec::new();
    let mut seen_tasks = HashSet::new();
    for item in needs {
        // Decisions come from their canonical records below. Agent edits alone are informational.
        if matches!(item.category.as_str(), "agent_new" | "decision") { continue; }
        if let Some(id) = &item.task_id { seen_tasks.insert(id); }
        ranked.push((item.priority, &item.since, &item.ref_id, Pending::Inbox(item)));
    }
    let mut open_decisions = 0;
    for d in decisions.iter().filter(|d| d.status == DecisionStatus::Open) {
        open_decisions += 1;
        if let Some(id) = &d.task_id { seen_tasks.insert(id); }
        ranked.push((DECISION, &d.created_at, &d.id, Pending::Decision(d)));
    }
    for c in cards {
        let t = &c.task;
        if t.status == TaskStatus::Done || seen_tasks.contains(&t.id) { continue; }
        let tier = match t.status {
            TaskStatus::Review => REVIEW,
            TaskStatus::Blocked => BLOCKED,
            _ if !c.blocked_dependencies.is_empty() => DEPENDENCY,
            _ if c.attention.is_some() => ATTENTION,
            _ => continue,
        };
        seen_tasks.insert(&t.id);
        ranked.push((tier, &t.status_changed_at, &t.id, Pending::Card(c)));
    }
    ranked.sort_unstable_by_key(|&(priority, since, id, _)| (priority, since, id));
    let needs_total = ranked.len();
    let needs = ranked.into_iter().take(NEED_LIMIT).map(|(_, _, _, p)| row(p, &by_id)).collect();

    let available = |c: &TaskCard| !seen_tasks.contains(&c.task.id)
        && c.blocked_dependencies.is_empty() && c.open_decisions == 0
        && !c.run.as_ref().is_some_and(|r| r.status.is_active());
    let mut ready_cards: Vec<&TaskCard> = cards
        .iter()
        .filter(|c| c.task.status == TaskStatus::Ready && available(c))
        .collect();
    ready_cards.sort_by(|a, b| queue_key(a).cmp(&queue_key(b)));
    let ready_total = ready_cards.len();
    let ready_more = ready_total.saturating_sub(READY_LIMIT);
    let ready: Vec<Row> = ready_cards
        .into_iter()
        .take(READY_LIMIT)
        .map(|c| Row {
            label: "Ready",
            title: one_line(&c.task.title),
            why: "No unmet dependencies or pending owner actions".into(),
            target: Target::Task(c.task.id.clone()),
            tone: Tone::Ready,
        })
        .collect();

    let backlog_total = cards.iter().filter(|c| c.task.status == TaskStatus::Backlog).count();
    let mut ideas: Vec<Row> = Vec::new();
    let mut ideas_more = 0;
    if ready_total == 0 {
        let mut idea_cards: Vec<&TaskCard> = cards
            .iter()
            .filter(|c| {
                let t = &c.task;
                t.status == TaskStatus::Backlog && available(c)
                    && missing_for_ready(&t.description, &t.goal, &t.acceptance_criteria).is_empty()
            })
            .collect();
        idea_cards.sort_by(|a, b| queue_key(a).cmp(&queue_key(b)));
        ideas_more = idea_cards.len().saturating_sub(IDEA_LIMIT);
        ideas = idea_cards
            .into_iter()
            .take(IDEA_LIMIT)
            .map(|c| Row {
                label: "Idea",
                title: one_line(&c.task.title),
                why: "Backlog idea, defined and unblocked; not marked Ready yet".to_string(),
                target: Target::Task(c.task.id.clone()),
                tone: Tone::Idea,
            })
            .collect();
    }

    Cockpit { needs, needs_total, open_decisions, ready, ready_total, ready_more, backlog_total, ideas, ideas_more }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, title: &str, status: TaskStatus, position: i64) -> Task {
        Task {
            id: id.into(),
            project_id: "p1".into(),
            title: title.into(),
            task_type: TaskType::General,
            description: "do it".into(),
            goal: String::new(),
            inputs: String::new(),
            constraints: String::new(),
            acceptance_criteria: "it works".into(),
            required_evidence: String::new(),
            interface_contract: String::new(),
            status,
            blocked_reason: String::new(),
            repository_id: None,
            workdir: None,
            created_at: "2026-01-01T00:00:00.000Z".into(),
            updated_at: "2026-01-01T00:00:00.000Z".into(),
            status_changed_at: "2026-01-01T00:00:00.000Z".into(),
            version: 1,
            dependencies: vec![],
            position,
            created_by: "test".into(),
            agent_touched_by: None,
            agent_touched_at: None,
            seen_by_owner_at: None,
            dropped: None,
        }
    }

    fn card(t: Task) -> TaskCard {
        TaskCard {
            task: t,
            run: None,
            report_state: agentboard_core::overview::ReportState::None,
            open_decisions: 0,
            decision_titles: vec![],
            blocked_dependencies: vec![],
            issues: vec![],
            attention: None,
        }
    }

    fn decision(id: &str, title: &str, status: DecisionStatus, task_id: Option<&str>) -> Decision {
        Decision {
            id: id.into(),
            project_id: "p1".into(),
            task_id: task_id.map(str::to_string),
            knowledge_id: None,
            title: title.into(),
            body: String::new(),
            status,
            outcome: String::new(),
            created_by: "test".into(),
            created_at: "2026-01-01T00:00:00.000Z".into(),
            decided_at: None,
            decided_by: None,
            agent_touched_by: None,
            agent_touched_at: None,
            seen_by_owner_at: None,
        }
    }

    fn need(category: &str, task_id: Option<&str>, ref_id: &str, title: &str, since: &str) -> NeedsItem {
        NeedsItem {
            priority: match category { "question" => 2, "decision" => 3, "review" => 4, _ => 1 },
            category: category.into(),
            project_id: "p1".into(),
            task_id: task_id.map(str::to_string),
            ref_id: ref_id.into(),
            title: title.into(),
            detail: String::new(),
            run_state: None,
            since: since.into(),
        }
    }

    #[test]
    fn needs_are_prioritized_deduplicated_and_blockers_fill_unrepresented_tasks() {
        let mut blocked = card(task("t-block", "Blocked task", TaskStatus::Blocked, 3));
        blocked.task.blocked_reason = "waiting for part".into();
        let mut dep = card(task("t-dep", "Dep task", TaskStatus::Ready, 4));
        dep.blocked_dependencies = vec!["t-other".into()];
        let cards = vec![
            card(task("t-question", "Question task", TaskStatus::InProgress, 1)),
            card(task("t-review", "Review task", TaskStatus::Review, 2)),
            blocked,
            dep,
        ];
        let needs = vec![
            need("review", Some("t-review"), "t-review", "Task t-review Review task is in review", "2026-01-02T00:00:00.000Z"),
            need("question", Some("t-question"), "rep-1", "Question on task t-question", "2026-01-03T00:00:00.000Z"),
            need("decision", Some("t-block"), "d-1", "Which part?", "2026-01-04T00:00:00.000Z"),
        ];
        let decisions = vec![decision("d-1", "Which part?", DecisionStatus::Open, Some("t-block"))];

        let c = build(&cards, &needs, &decisions);
        let labels: Vec<_> = c.needs.iter().map(|r| r.label).collect();
        assert_eq!(labels, ["Question", "Decision", "Review", "Dependency"]);
        assert_eq!(c.needs[0].title, "Question task");
        assert_eq!(c.needs[1].title, "Which part?");
        assert_eq!(c.needs[2].title, "Review task");
        assert_eq!(c.needs[3].title, "Dep task");
        assert!(c.needs.iter().all(|r| r.title != "Blocked task"), "a task already needing the owner is not repeated as a blocker");
        assert_eq!(c.needs_total, 4);
        assert_eq!(c.open_decisions, 1);
    }

    #[test]
    fn equal_tier_ties_are_ordered_by_time_then_key_regardless_of_input_order() {
        let a = need("question", None, "rep-a", "First", "2026-01-02T00:00:00.000Z");
        let b = need("question", None, "rep-b", "Second", "2026-01-02T00:00:00.000Z");
        let c = need("question", None, "rep-c", "Oldest", "2026-01-01T00:00:00.000Z");
        let forward = build(&[], &[a.clone(), b.clone(), c.clone()], &[]);
        let reversed = build(&[], &[c, b, a], &[]);
        let titles: Vec<_> = forward.needs.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, ["Oldest", "First", "Second"]);
        let rev_titles: Vec<_> = reversed.needs.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, rev_titles);
    }

    #[test]
    fn shortlist_caps_and_counts_large_projects() {
        let decisions: Vec<_> = (0..9)
            .map(|i| decision(&format!("d-{i}"), &format!("Decision {i}"), DecisionStatus::Open, None))
            .collect();
        let c = build(&[], &[], &decisions);
        assert_eq!(c.needs.len(), NEED_LIMIT);
        assert_eq!(c.needs_total, 9);
        assert_eq!(c.open_decisions, 9);
        assert_eq!(c.needs[0].title, "Decision 0");
        assert_eq!(c.needs[NEED_LIMIT - 1].title, "Decision 4");
    }

    #[test]
    fn ready_requires_ready_status_and_no_unmet_dependencies_in_queue_order() {
        let cards = vec![
            card(task("t-b", "B ready", TaskStatus::Ready, 2)),
            card(task("t-a", "A ready", TaskStatus::Ready, 1)),
            {
                let mut c = card(task("t-decide", "Pending approval", TaskStatus::Ready, 0));
                c.open_decisions = 1;
                c
            },
            {
                let mut c = card(task("t-wait", "Waiting ready", TaskStatus::Ready, 0));
                c.blocked_dependencies = vec!["t-a".into()];
                c
            },
            card(task("t-idea", "Backlog idea", TaskStatus::Backlog, 0)),
        ];
        let c = build(&cards, &[], &[]);
        let ready_titles: Vec<_> = c.ready.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(ready_titles, ["A ready", "B ready"]);
        assert_eq!(c.ready_total, 2);
        assert_eq!(c.ready_more, 0);
        assert_eq!(c.backlog_total, 1);
        assert!(c.ideas.is_empty(), "ideas only appear as a fallback when no ready work exists");
        assert_eq!(c.needs.len(), 1);
        assert_eq!(c.needs[0].label, "Dependency");
        assert_eq!(c.needs[0].title, "Waiting ready");
        assert!(c.needs[0].why.contains("unfinished dependency"));
    }

    #[test]
    fn ready_cap_keeps_queue_order_and_reports_more() {
        let cards: Vec<_> = (0..6)
            .map(|i| card(task(&format!("t-{i}"), &format!("Ready {i}"), TaskStatus::Ready, 10 - i)))
            .collect();
        let c = build(&cards, &[], &[]);
        assert_eq!(c.ready_total, 6);
        assert_eq!(c.ready_more, 2);
        assert_eq!(c.ready.len(), READY_LIMIT);
        let titles: Vec<_> = c.ready.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(titles, ["Ready 5", "Ready 4", "Ready 3", "Ready 2"]);
    }

    #[test]
    fn actionable_ideas_are_fallback_only_for_defined_unblocked_backlog_tasks() {
        let mut blocked = card(task("t-blocked-idea", "Blocked idea", TaskStatus::Backlog, 3));
        blocked.blocked_dependencies = vec!["t-done".into()];
        let mut decided = card(task("t-decided-idea", "Decided idea", TaskStatus::Backlog, 2));
        decided.open_decisions = 1;
        let mut undefined = task("t-undefined", "Undefined idea", TaskStatus::Backlog, 0);
        undefined.acceptance_criteria.clear();
        let cards = vec![
            card(task("t-idea-b", "Defined B", TaskStatus::Backlog, 2)),
            card(task("t-idea-a", "Defined A", TaskStatus::Backlog, 1)),
            card(undefined),
            blocked,
            decided,
        ];
        let decisions = vec![decision("d-idea", "Decide this idea", DecisionStatus::Open, Some("t-decided-idea"))];
        let c = build(&cards, &[], &decisions);
        let idea_titles: Vec<_> = c.ideas.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(idea_titles, ["Defined A", "Defined B"]);
        assert_eq!(c.ready_total, 0);
        assert!(c.ideas.iter().all(|r| r.why.contains("not marked Ready")));
        assert_eq!(c.ideas_more, 0);
        assert_eq!(c.backlog_total, 5);
        assert!(c.needs.iter().any(|r| r.label == "Dependency" && r.title == "Blocked idea"));
        assert!(c.needs.iter().any(|r| r.label == "Decision" && r.title == "Decide this idea"));
        assert!(!c.needs.iter().any(|r| r.title == "Undefined idea"));

        let mut with_ready = cards;
        with_ready.push(card(task("t-ready", "Ready now", TaskStatus::Ready, 0)));
        let c = build(&with_ready, &[], &decisions);
        assert_eq!(c.ready_total, 1);
        assert!(c.ideas.is_empty(), "no backlog list next to ready work");
    }

    #[test]
    fn empty_project_has_no_rows() {
        let c = build(&[], &[], &[]);
        assert!(c.needs.is_empty() && c.ready.is_empty() && c.ideas.is_empty());
        assert_eq!((c.needs_total, c.ready_total, c.backlog_total, c.open_decisions), (0, 0, 0, 0));
    }
}
