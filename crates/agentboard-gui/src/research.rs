//! Owner's research briefing. Visiting Research is independent of opening the board.
//! Cache the previous watermark for the whole visit, including live refreshes.
use crate::app::{Action, App, Dialog};
use crate::state::ProjectData;
use crate::theme::*;
use agentboard_core::ids::{check_id, IdKind};
use agentboard_core::maintenance::{BoardDecision, IssueKind, KnowledgeChanges, NodeRef, ResearchOverview, Severity, Suggestion};
use agentboard_core::model::{Run, RunStatus};
use agentboard_core::util::{ago, one_line, write_atomic};
use agentboard_core::{AbError, AbResult, Board};
use eframe::egui::{self, Color32, RichText, ScrollArea, Ui};
use std::collections::HashMap;
use std::ops::Range;

pub(crate) const TAB: u8 = 4;
const PAGE: usize = 10;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Focus {
    #[default]
    Briefing,
    Decisions,
    Experiments,
    Uncertain,
    Proposals,
    Actions,
    Issues,
    Agents,
    New,
    Updated,
    NewProposals,
}

// A visual pairing only. Even duplicate titles on one task keep every action and ID.
#[derive(Debug, PartialEq, Eq)]
enum DecisionCard {
    Board(usize, Option<usize>),
    Technical(usize),
}

fn decision_cards(board: &[BoardDecision], technical: &[NodeRef]) -> Vec<DecisionCard> {
    let mut available: HashMap<_, Vec<usize>> = HashMap::new();
    for (i, d) in board.iter().enumerate().rev() {
        if let Some(task) = &d.task_id { available.entry((task, &d.title)).or_default().push(i); }
    }
    let mut cards: Vec<_> = (0..board.len()).map(|i| DecisionCard::Board(i, None)).collect();
    for (i, d) in technical.iter().enumerate() {
        let paired = d.task_id.as_ref().and_then(|task| available.get_mut(&(task, &d.title))).and_then(Vec::pop);
        if let Some(b) = paired { cards[b] = DecisionCard::Board(b, Some(i)); }
        else { cards.push(DecisionCard::Technical(i)); }
    }
    cards
}

struct Snapshot {
    overview: ResearchOverview,
    decisions: Vec<DecisionCard>,
    // Indices into ProjectData, invalidated together on refresh. One current/latest run per task.
    agents: Vec<usize>,
    active: usize,
    unknown: usize,
}

fn run_time(run: &Run) -> &str {
    run.ended_at.as_deref().or(run.last_event_at.as_deref()).or(run.started_at.as_deref()).unwrap_or(&run.created_at)
}

impl Snapshot {
    fn new(overview: ResearchOverview, pd: &ProjectData) -> Self {
        let decisions = decision_cards(&overview.board_decisions, &overview.open_decisions);
        let mut agents = Vec::new();
        let (mut active, mut unknown) = (0, 0);
        for (i, card) in pd.cards.iter().enumerate() {
            if let Some(run) = &card.run {
                agents.push(i);
                if run.status == RunStatus::Unknown { unknown += 1; }
                else if run.status.is_active() { active += 1; }
            }
        }
        agents.sort_unstable_by_key(|&i| {
            let run = pd.cards[i].run.as_ref().unwrap();
            (!run.status.is_active(), std::cmp::Reverse(run_time(run)), i)
        });
        Self { overview, decisions, agents, active, unknown }
    }

    fn changes(&self) -> &KnowledgeChanges {
        self.overview.changes.as_ref().expect("event snapshots always include changes")
    }

    fn count(&self, focus: Focus) -> usize {
        let o = &self.overview;
        match focus {
            Focus::Briefing => 0,
            Focus::Decisions => self.decisions.len(),
            Focus::Experiments => o.next_experiments.len(),
            Focus::Uncertain => o.uncertain.len(),
            Focus::Proposals => o.pending_proposals.len(),
            Focus::Actions => o.audit.suggestions.len(),
            Focus::Issues => o.audit.issues.len(),
            Focus::Agents => self.agents.len(),
            Focus::New => self.changes().new_nodes.len(),
            Focus::Updated => self.changes().updated_nodes.len(),
            Focus::NewProposals => self.changes().new_proposals.len(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Dashboard {
    project: String,
    previous: Option<i64>,
    saved: Option<i64>,
    snapshot: Option<AbResult<Snapshot>>,
    warning: Option<String>,
    focus: Focus,
    page: usize,
}

impl Dashboard {
    pub(crate) fn leave(&mut self) {
        if !self.project.is_empty() { *self = Self::default(); }
    }

    pub(crate) fn invalidate(&mut self) {
        self.snapshot = None;
    }

    fn load(&mut self, b: &Board, pd: &ProjectData) -> AbResult<Snapshot> {
        let project = &self.project;
        check_id(IdKind::Project, project)?;
        let path = b.cfg.data_dir().join("gui").join(format!("{project}.research"));
        let capture = std::env::var_os("AGENTBOARD_GUI_SHOT").is_some();
        if self.previous.is_none() {
            let after = if capture { 0 } else {
                match std::fs::read_to_string(&path) {
                    Ok(s) => s.trim().parse::<i64>().ok().filter(|n| *n >= 0)
                        .ok_or_else(|| AbError::Invalid(format!("Invalid Research visit marker: {}", path.display())))?,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
                    Err(e) => return Err(e.into()),
                }
            };
            self.previous = Some(after);
            self.saved = Some(after);
        }
        let (o, cursor) = b.research_since_event(project, self.previous.unwrap_or_default())?;
        if !capture && self.saved != Some(cursor) {
            match write_atomic(&path, cursor.to_string().as_bytes()) {
                Ok(()) => { self.saved = Some(cursor); self.warning = None; }
                Err(e) => self.warning = Some(format!("Could not save this Research visit: {e}")),
            }
        }
        Ok(Snapshot::new(o, pd))
    }
}

enum Jump {
    Entry(String),
    Task(String),
    Decision(String, String),
    Knowledge,
}

impl App {
    pub(crate) fn view_research(&mut self, ui: &mut Ui, pd: &ProjectData) {
        let project = &pd.project.id;
        let dash = &mut self.research;
        if dash.project != *project {
            *dash = Dashboard { project: project.clone(), ..Dashboard::default() };
        }
        let entering = dash.previous.is_none();
        if dash.snapshot.is_none() { dash.snapshot = Some(dash.load(&self.board, pd)); }
        let snapshot = match dash.snapshot.as_ref().unwrap() {
            Ok(s) => s,
            Err(e) => {
                ui.colored_label(RED(), format!("Cannot load research: {e}"));
                if ghost(ui, "Retry").clicked() { dash.invalidate(); }
                return;
            }
        };
        if let Some(warning) = &dash.warning { ui.colored_label(AMBER(), warning); }
        let mut jump = None;
        ui.push_id(("research", project), |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            if ui.available_height() >= 620.0 && ui.available_width() >= 740.0 {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 9.0);
                ui.spacing_mut().interact_size.y = 23.0;
                ui.add_space(6.0);
                ui.label(RichText::new("Research briefing").size(21.0).strong().color(CREAM()));
            }
            let before = (dash.focus, dash.page);
            navigation(ui, snapshot, dash.previous == Some(0), &mut dash.focus);
            if dash.focus != before.0 { dash.page = 0; }
            let range = pager(ui, &mut dash.page, snapshot.count(dash.focus));
            let mut area = ScrollArea::vertical().id_salt("briefing").auto_shrink([false, false]).drag_to_scroll(false);
            if entering || before != (dash.focus, dash.page) { area = area.vertical_scroll_offset(0.0); }
            area.show(ui, |ui| {
                if dash.focus == Focus::Briefing { briefing(ui, snapshot, pd, &mut jump); }
                else { details(ui, snapshot, pd, dash.focus, range, &mut jump); }
            });
        });
        match jump {
            Some(Jump::Entry(id)) => {
                self.knowledge.open_entry(project, id);
                self.proj_tab = crate::knowledge::TAB;
            }
            Some(Jump::Task(id)) => self.acts.push(Action::OpenTask(id)),
            Some(Jump::Decision(id, title)) => self.dialog = Some(Dialog::Decide { id, title, outcome: String::new() }),
            Some(Jump::Knowledge) => self.proj_tab = crate::knowledge::TAB,
            None => {}
        }
    }
}

fn navigation(ui: &mut Ui, s: &Snapshot, first: bool, focus: &mut Focus) {
    let c = s.changes();
    banner(ui, AQUA(), |ui| {
        ui.label(RichText::new(if first { "First visit" } else { "Since last visit" }).color(AQUA()).strong());
        let proposals = if c.proposals_total == 1 { "proposal" } else { "proposals" };
        ui.label(format!("{} new  /  {} updated  /  {} new {proposals}", c.new_total, c.updated_total, c.proposals_total))
            .on_hover_text("New proposals are included in the entry counts. Updates count revised entries, not individual edits.");
        if c.links_added + c.links_removed > 0 { ui.label(dim(format!("Links +{} / -{}", c.links_added, c.links_removed))); }
        if link_btn(ui, "View changes").clicked() {
            *focus = if c.new_total == 0 && c.updated_total > 0 { Focus::Updated } else { Focus::New };
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        ui.spacing_mut().item_spacing.x = 12.0;
        for (f, name) in [(Focus::Briefing, "Briefing"), (Focus::Decisions, "Decisions"), (Focus::Agents, "Agents")] {
            if tab(ui, name, *focus == f).clicked() { *focus = f; }
        }
        for (f, name) in [
            (Focus::Experiments, "Experiments"), (Focus::Uncertain, "Uncertain"), (Focus::Proposals, "Proposals"),
            (Focus::Actions, "All actions"), (Focus::Issues, "Audit issues"),
        ] {
            if tab(ui, &format!("{name}  {}", s.count(f)), *focus == f).clicked() { *focus = f; }
        }
    });
    if matches!(focus, Focus::New | Focus::Updated | Focus::NewProposals) {
        ui.horizontal_wrapped(|ui| {
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
            for (f, name) in [(Focus::New, "New entries"), (Focus::Updated, "Updated entries"), (Focus::NewProposals, "New proposals")] {
                if tab(ui, &format!("{name}  {}", s.count(f)), *focus == f).clicked() { *focus = f; }
            }
        });
    }
    ui.add_space(3.0);
}

// Keep controls above the scroll area so the next page never requires scrolling through
// ten long entries. Clamp on refresh if another client shortened a list.
fn pager(ui: &mut Ui, page: &mut usize, total: usize) -> Range<usize> {
    let last = total.saturating_sub(1) / PAGE;
    *page = (*page).min(last);
    if last > 0 {
        ui.horizontal_wrapped(|ui| {
            let start = *page * PAGE;
            let button = |ui: &mut Ui, label: &str, enabled| ui.add_enabled(enabled, egui::Button::new(label)).clicked();
            if button(ui, "First", *page > 0) { *page = 0; }
            if button(ui, "Previous", *page > 0) { *page -= 1; }
            ui.label(format!("{}–{} of {total}", start + 1, (start + PAGE).min(total)));
            if button(ui, "Next", *page < last) { *page += 1; }
            if button(ui, "Last", *page < last) { *page = last; }
        });
    }
    let start = *page * PAGE;
    start..(start + PAGE).min(total)
}

fn section(ui: &mut Ui, title: &str, detail: &str, tint: Color32) {
    ui.add_space(3.0);
    ui.horizontal_wrapped(|ui| {
        dot(ui, tint);
        ui.label(RichText::new(title).size(15.0).color(CREAM()).family(bold_family()));
        if !detail.is_empty() { ui.label(RichText::new(detail).color(tint).strong()); }
    });
}

fn card(ui: &mut Ui, tint: Color32, add: impl FnOnce(&mut Ui)) {
    let pad = if ui.ctx().screen_rect().height() >= 700.0 { 12 } else { 6 };
    let frame = card_frame().fill(mix(PANEL(), tint, 0.05)).corner_radius(5.0)
        .inner_margin(egui::Margin { left: 14, right: 10, top: pad, bottom: pad }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
    accent_bar(ui, frame.response.rect, tint);
}

fn title_link(ui: &mut Ui, title: &str, hint: &str) -> bool {
    let label = egui::Label::new(RichText::new(one_line(title)).color(AQUA())).wrap().selectable(false).sense(egui::Sense::click());
    ui.add(label).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(hint).clicked()
}

fn task_link(ui: &mut Ui, id: Option<&str>, jump: &mut Option<Jump>) {
    if let Some(id) = id {
        if link_btn(ui, "Open task").on_hover_text(id).clicked() { *jump = Some(Jump::Task(id.into())); }
    }
}

fn references(ui: &mut Ui, o: &ResearchOverview, ids: &[String], jump: &mut Option<Jump>) {
    for id in ids {
        if title_link(ui, &o.node_titles[id], &format!("Open in Knowledge · {id}")) { *jump = Some(Jump::Entry(id.clone())); }
    }
}

fn status(ui: &mut Ui, row: &NodeRef) {
    chip(ui, &row.status, crate::knowledge::status_color(&row.status));
    if row.stale { chip(ui, "stale", AMBER()); }
}

fn entry(ui: &mut Ui, row: &NodeRef, jump: &mut Option<Jump>) {
    card(ui, crate::knowledge::status_color(&row.status), |ui| {
        ui.horizontal_wrapped(|ui| {
            chip(ui, if row.kind == "decision" { "technical decision" } else { &row.kind }, BLUE());
            status(ui, row);
            ui.label(dim(ago(&row.updated_at))).on_hover_text(&row.updated_at);
            task_link(ui, row.task_id.as_deref(), jump);
        });
        if title_link(ui, &row.title, &format!("Open in Knowledge · {}", row.id)) { *jump = Some(Jump::Entry(row.id.clone())); }
    });
}

fn decisions(ui: &mut Ui, s: &Snapshot, range: Range<usize>, jump: &mut Option<Jump>) {
    let o = &s.overview;
    let counts = format!("{} board  /  {} technical", o.board_decisions_total, o.open_decisions_total);
    section(ui, "Needs your decision", &counts, AMBER());
    if o.board_decisions.is_empty() { ui.label(dim("No board decisions waiting for you.")); }
    for group in &s.decisions[range] {
        match *group {
            DecisionCard::Technical(i) => entry(ui, &o.open_decisions[i], jump),
            DecisionCard::Board(b, technical) => card(ui, AMBER(), |ui| {
                let d = &o.board_decisions[b];
                copyable(ui, RichText::new(one_line(&d.title)).size(18.0).color(CREAM()).strong());
                ui.horizontal_wrapped(|ui| {
                    chip(ui, "board decision", AMBER());
                    if primary(ui, "Decide").on_hover_text("Record a board outcome only").clicked() {
                        *jump = Some(Jump::Decision(d.id.clone(), d.title.clone()));
                    }
                    task_link(ui, d.task_id.as_deref(), jump);
                });
                if let Some(t) = technical {
                    let row = &o.open_decisions[t];
                    ui.horizontal_wrapped(|ui| {
                        chip(ui, "technical decision", BLUE());
                        status(ui, row);
                        if link_btn(ui, "Open in Knowledge").on_hover_text("Same task and title; reviewed separately").clicked() {
                            *jump = Some(Jump::Entry(row.id.clone()));
                        }
                    });
                }
            }),
        }
    }
}

fn recommendation(ui: &mut Ui, o: &ResearchOverview, jump: &mut Option<Jump>) {
    section(ui, "Recommended next experiment", "", GREEN());
    let Some(s) = o.next_experiments.first() else {
        ui.label(dim("No experiment suggested by the current evidence."));
        return;
    };
    card(ui, GREEN(), |ui| {
        let instruction = match s.action {
            "answer_question" => "Identify a measurement that would answer the question. Link the result to the question.",
            "test_hypothesis" => "Compare against a baseline. Decide in advance what result would refute the hypothesis.",
            _ => &s.text,
        };
        copyable(ui, RichText::new(one_line(instruction)).color(CREAM()));
        if let Some(why) = s.experiment_reason { ui.label(RichText::new(format!("Why: {why}")).color(GREEN())); }
        references(ui, o, &s.node_ids[..s.node_ids.len().min(2)], jump);
    });
}

fn uncertainty(ui: &mut Ui, o: &ResearchOverview, row: Option<&NodeRef>, jump: &mut Option<Jump>) {
    section(ui, "What's uncertain", &o.uncertain_total.to_string(), ORANGE());
    let count = |k| o.audit.counts.get(&k).copied().unwrap_or_default();
    ui.label(dim(format!("Evidence gaps: {}  /  Unanswered questions: {}  /  Contradictions: {}",
        count(IssueKind::MissingEvidence), count(IssueKind::UnansweredQuestion), count(IssueKind::Contradiction))));
    if let Some(row) = row { entry(ui, row, jump); }
}

fn activity(ui: &mut Ui, s: &Snapshot, pd: &ProjectData, range: Range<usize>, jump: &mut Option<Jump>) {
    section(ui, "Agent activity", &format!("{} active", s.active), BLUE());
    if s.unknown > 0 { ui.colored_label(AMBER(), format!("{} runs with unknown state", s.unknown)); }
    if !pd.requests.is_empty() { ui.label(dim(format!("{} start requests awaiting review", pd.requests.len()))); }
    if s.agents.is_empty() { ui.label(dim("No worker runs in this project.")); }
    else { ui.label(dim("Current or last run per task · active first")); }
    for &index in &s.agents[range] {
        let task = &pd.cards[index];
        let run = task.run.as_ref().unwrap();
        card(ui, run_color(run.status), |ui| {
            ui.horizontal_wrapped(|ui| {
                chip(ui, run_label(run.status), run_color(run.status));
                ui.label(dim(task.report_state.label()));
                ui.label(dim(ago(run_time(run)))).on_hover_text(run_time(run));
            });
            if title_link(ui, &task.task.title, "Open task and run history") { *jump = Some(Jump::Task(task.task.id.clone())); }
        });
    }
}

fn briefing(ui: &mut Ui, s: &Snapshot, pd: &ProjectData, jump: &mut Option<Jump>) {
    let o = &s.overview;
    let c = s.changes();
    // Avoid showing the same title as a decision, a recommendation, an uncertainty and
    // a change. Only the short briefing previews omit repeats; detail lists stay complete.
    let technical = match s.decisions.first() {
        Some(DecisionCard::Board(_, Some(i)) | DecisionCard::Technical(i)) => Some(&o.open_decisions[*i].id),
        _ => None,
    };
    let recommended = o.next_experiments.first().map(|r| r.node_ids.as_slice()).unwrap_or_default();
    let featured = |row: &NodeRef| technical == Some(&row.id) || recommended.iter().take(2).any(|id| id == &row.id);
    let uncertain = o.uncertain.iter().find(|row| !featured(row));
    let unfeatured = |row: &&NodeRef| !featured(row) && Some(&row.id) != uncertain.map(|n| &n.id)
        && Some(&row.id) != o.pending_proposals.first().map(|n| &n.id);
    let changes = |ui: &mut Ui, jump: &mut Option<Jump>| {
        section(ui, "What changed", "", AQUA());
        if o.audit.node_count == 0 {
            ui.label(dim("No project knowledge yet. Start with a question or hypothesis."));
            if ghost(ui, "Browse knowledge").clicked() { *jump = Some(Jump::Knowledge); }
        } else if c.new_total + c.updated_total == 0 {
            ui.label(dim("No new or revised entries since the previous Research visit."));
        }
        let mut shown = false;
        for (label, rows) in [("Updated", &c.updated_nodes), ("New", &c.new_nodes)] {
            if let Some(row) = rows.iter().find(unfeatured) {
                shown = true;
                ui.label(dim(format!("{label} · {}", row.kind)));
                if title_link(ui, &row.title, "Open in Knowledge") { *jump = Some(Jump::Entry(row.id.clone())); }
            }
        }
        if !shown && c.new_total + c.updated_total > 0 {
            ui.label(dim("All new and revised entries are featured in this briefing."));
        }
        section(ui, "Pending proposals", &o.audit.proposals.count.to_string(), PURPLE());
        if let Some(row) = o.pending_proposals.first() {
            if let Some(ts) = &o.audit.proposals.oldest_at { ui.label(dim(format!("Oldest submitted {}", ago(ts)))); }
            entry(ui, row, jump);
        } else { ui.label(dim("Nothing awaiting review.")); }
    };
    let first = 0..s.decisions.len().min(1);
    let recent = 0..s.agents.len().min(2);
    if ui.available_width() >= 700.0 && ui.available_height() >= 610.0 {
        decisions(ui, s, first, jump);
        recommendation(ui, o, jump);
        ui.add_space(4.0);
        ui.columns(2, |cols| {
            changes(&mut cols[0], jump);
            uncertainty(&mut cols[1], o, uncertain, jump);
            activity(&mut cols[1], s, pd, recent, jump);
        });
    } else if ui.available_width() >= 700.0 {
        ui.columns(2, |cols| {
            decisions(&mut cols[0], s, first, jump);
            changes(&mut cols[0], jump);
            recommendation(&mut cols[1], o, jump);
            uncertainty(&mut cols[1], o, uncertain, jump);
            activity(&mut cols[1], s, pd, recent, jump);
        });
    } else {
        decisions(ui, s, first, jump);
        recommendation(ui, o, jump);
        uncertainty(ui, o, uncertain, jump);
        changes(ui, jump);
        activity(ui, s, pd, recent, jump);
    }
}

fn details(ui: &mut Ui, s: &Snapshot, pd: &ProjectData, focus: Focus, range: Range<usize>, jump: &mut Option<Jump>) {
    let o = &s.overview;
    let audit = &o.audit;
    match focus {
        Focus::Briefing => unreachable!(),
        Focus::Decisions => decisions(ui, s, range, jump),
        Focus::Agents => activity(ui, s, pd, range, jump),
        Focus::New | Focus::Updated | Focus::NewProposals | Focus::Uncertain | Focus::Proposals => {
            let c = s.changes();
            let (rows, hint) = match focus {
                Focus::New => (&c.new_nodes, "New entries · newest first"),
                Focus::Updated => (&c.updated_nodes, "Updated entries · newest first"),
                Focus::NewProposals => (&c.new_proposals, "New proposals · also counted in new or updated entries"),
                Focus::Uncertain => (&o.uncertain, "Open questions, risks, unknowns and unsettled claims"),
                Focus::Proposals => (&o.pending_proposals, "Proposals awaiting your review · oldest first"),
                _ => unreachable!(),
            };
            ui.label(dim(hint));
            if rows.is_empty() { ui.label(dim("No entries in this list.")); }
            for row in &rows[range] { entry(ui, row, jump); }
        }
        Focus::Experiments | Focus::Actions => {
            let rows = if focus == Focus::Experiments { &o.next_experiments } else { &audit.suggestions };
            if rows.is_empty() { ui.label(dim("No suggestions in this category.")); }
            else { ui.label(dim("Ranked suggestions only. No tasks are created or started.")); }
            for Suggestion { rank, action, experiment, experiment_reason, text, node_ids } in &rows[range] {
                let tint = if *experiment { GREEN() } else { BLUE() };
                card(ui, tint, |ui| {
                    ui.label(RichText::new(format!("#{rank:02}  {}", action.replace('_', " "))).color(tint).strong());
                    copyable(ui, RichText::new(one_line(text)).color(CREAM()));
                    if let Some(why) = experiment_reason { ui.label(dim(format!("Why: {why}"))); }
                    references(ui, o, node_ids, jump);
                });
            }
        }
        Focus::Issues => {
            if audit.duplicate_search_limited { ui.label(dim("Duplicate search limited by common terms or the pair budget.")); }
            if audit.issues.is_empty() { ui.label(dim("No issues flagged by this audit.")); }
            for issue in &audit.issues[range] {
                let (level, tint) = match issue.severity {
                    Severity::High => ("High", RED()), Severity::Medium => ("Medium", AMBER()), Severity::Low => ("Low", BLUE()),
                };
                card(ui, tint, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        chip(ui, level, tint);
                        ui.label(RichText::new(issue.kind.label()).strong());
                    });
                    copyable(ui, one_line(&issue.explanation));
                    references(ui, o, &issue.node_ids, jump);
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_shared_task_and_exact_title_pair_once_per_record() {
        let board = |id: &str, task: Option<&str>| BoardDecision {
            id: id.into(), task_id: task.map(str::to_owned), title: "Lüftung prüfen?".into(),
        };
        let technical = |id: &str, task: Option<&str>, title: &str| NodeRef {
            id: id.into(), task_id: task.map(str::to_owned), title: title.into(), kind: "decision".into(),
            status: "open".into(), stale: false, revision: 1, updated_at: "2025-01-01T00:00:00Z".into(),
        };
        let owners = [board("a", Some("x")), board("b", Some("x")), board("c", None)];
        let entries = [
            technical("1", Some("y"), "Lüftung prüfen?"),
            technical("2", None, "Lüftung prüfen?"),
            technical("3", Some("x"), "Lüftung nicht prüfen?"),
            technical("4", Some("x"), "Lüftung prüfen?"),
            technical("5", Some("x"), "Lüftung prüfen?"),
            technical("6", Some("x"), "Lüftung prüfen?"),
        ];
        use DecisionCard::{Board, Technical};
        assert_eq!(decision_cards(&owners, &entries), [
            Board(0, Some(3)), Board(1, Some(4)), Board(2, None),
            Technical(0), Technical(1), Technical(2), Technical(5),
        ]);
    }
}
