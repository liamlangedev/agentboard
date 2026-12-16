//! Owner's read-only research briefing. Visiting Research is independent of opening the
//! board. Cache the previous watermark for the whole visit, including live refreshes.
use crate::app::{Action, App, Dialog};
use crate::state::ProjectData;
use crate::theme::*;
use agentboard_core::ids::{check_id, IdKind};
use agentboard_core::maintenance::{NodeRef, ResearchOverview, Severity};
use agentboard_core::util::{one_line, write_atomic};
use agentboard_core::{AbError, AbResult, Board};
use eframe::egui::{self, Color32, RichText, ScrollArea, Ui};

pub(crate) const TAB: u8 = 4;

#[derive(Default, Clone, Copy, PartialEq, Eq, Hash)]
enum Focus {
    #[default]
    Experiments,
    Actions,
    Issues,
    Changes,
}

#[derive(Default)]
pub(crate) struct Dashboard {
    project: String,
    previous: Option<i64>,
    saved: Option<i64>,
    snapshot: Option<AbResult<ResearchOverview>>,
    warning: Option<String>,
    focus: Focus,
}

impl Dashboard {
    pub(crate) fn leave(&mut self) {
        if !self.project.is_empty() { *self = Self::default(); }
    }

    pub(crate) fn invalidate(&mut self) {
        self.snapshot = None;
    }

    fn load(&mut self, b: &Board) -> AbResult<ResearchOverview> {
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
        Ok(o)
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
        if dash.snapshot.is_none() {
            let entering = dash.previous.is_none();
            let result = dash.load(&self.board);
            if let Ok(o) = &result {
                if entering && o.next_experiments.is_empty() {
                    dash.focus = if !o.audit.suggestions.is_empty() { Focus::Actions } else { Focus::Issues };
                }
            }
            dash.snapshot = Some(result);
        }
        let o = match dash.snapshot.as_ref().unwrap() {
            Ok(o) => o,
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
            let first = dash.previous == Some(0);
            let changes = o.changes.as_ref().expect("event snapshots always include changes");
            banner(ui, AQUA(), |ui| {
                let title = if first { "First visit" } else { "Since last visit" };
                ui.label(RichText::new(title).color(AQUA()).strong());
                ui.label(format!("{} new  /  {} updated  /  {} new proposals", changes.new_total, changes.updated_total, changes.proposals_total))
                    .on_hover_text("New proposals are included in the entry counts. Updates count revised entries, not individual edits.");
                if changes.links_added + changes.links_removed > 0 {
                    ui.label(dim(format!("Links +{} / -{}", changes.links_added, changes.links_removed)));
                }
                if link_btn(ui, "View changes").clicked() { dash.focus = Focus::Changes; }
                if ui.available_size_before_wrap().x > 145.0 {
                    ui.label(dim(format!("{} entries  /  {} links", o.audit.node_count, o.audit.edge_count)));
                }
            });
            if o.audit.node_count == 0 {
                ui.horizontal_wrapped(|ui| {
                    ui.label("No project knowledge yet. Start with a question or hypothesis.");
                    if ghost(ui, "Browse knowledge").clicked() { jump = Some(Jump::Knowledge); }
                });
            }
            if ui.available_width() >= 750.0 {
                ui.columns(2, |cols| {
                    let left = &mut cols[0];
                    focus_tabs(left, &mut dash.focus, o);
                    area(dash.focus).show(left, |ui| focus_rows(ui, dash.focus, o, &mut jump));
                    area("briefing").show(&mut cols[1], |ui| briefing(ui, o, &mut jump));
                });
            } else {
                area(("compact", dash.focus)).show(ui, |ui| {
                    focus_tabs(ui, &mut dash.focus, o);
                    focus_rows(ui, dash.focus, o, &mut jump);
                    briefing(ui, o, &mut jump);
                });
            }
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

fn area(salt: impl std::hash::Hash) -> ScrollArea {
    ScrollArea::vertical().id_salt(salt).auto_shrink([false, false]).drag_to_scroll(false)
}

fn focus_tabs(ui: &mut Ui, focus: &mut Focus, o: &ResearchOverview) {
    ui.horizontal_wrapped(|ui| {
        for (f, label, total) in [
            (Focus::Experiments, "Next experiments", o.next_experiments_total),
            (Focus::Actions, "All actions", o.audit.suggestions_total),
            (Focus::Issues, "Audit issues", o.audit.issues_total),
        ] {
            if tab(ui, &format!("{label}  {total}"), *focus == f).clicked() { *focus = f; }
        }
    });
    ui.add_space(3.0);
}

fn references(ui: &mut Ui, ids: &[String], jump: &mut Option<Jump>) {
    ui.horizontal_wrapped(|ui| {
        ui.label(dim("Knowledge"));
        for id in ids {
            if link_btn(ui, id).on_hover_text("Open this entry in Knowledge").clicked() {
                *jump = Some(Jump::Entry(id.clone()));
            }
        }
    });
}

fn notice(ui: &mut Ui, shown: usize, total: usize) {
    if shown < total { ui.label(dim(format!("Showing {shown} of {total}"))); }
}

fn focus_rows(ui: &mut Ui, focus: Focus, o: &ResearchOverview, jump: &mut Option<Jump>) {
    let audit = &o.audit;
    match focus {
        Focus::Changes => {
            let c = o.changes.as_ref().unwrap();
            if c.new_total + c.updated_total + c.links_added + c.links_removed == 0 {
                ui.label(dim("No knowledge changes since the previous Research visit."));
                return;
            }
            entries(ui, "New entries", &c.new_nodes, c.new_total, GREEN(), jump);
            entries(ui, "Updated entries", &c.updated_nodes, c.updated_total, AQUA(), jump);
            ui.label(dim(format!("Links: {} added, {} removed", c.links_added, c.links_removed)));
        }
        Focus::Experiments | Focus::Actions => {
            let (rows, total) = if focus == Focus::Experiments { (&o.next_experiments, o.next_experiments_total) }
                else { (&audit.suggestions, audit.suggestions_total) };
            if rows.is_empty() { ui.label(dim("No suggestions in this category.")); }
            else { ui.label(dim("Ranked suggestions only. No tasks are created or started.")); }
            notice(ui, rows.len(), total);
            for s in rows {
                let tint = if s.experiment { GREEN() } else { BLUE() };
                let card = card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("#{:02}", s.rank)).color(tint).family(bold_family()));
                        ui.label(dim(s.action.replace('_', " ").to_uppercase()));
                    });
                    copyable(ui, RichText::new(one_line(&s.text)).color(CREAM()));
                    references(ui, &s.node_ids, jump);
                });
                accent_bar(ui, card.response.rect, tint);
            }
        }
        Focus::Issues => {
            if audit.duplicate_search_limited { ui.label(dim("Duplicate search limited by common terms or the pair budget.")); }
            if audit.issues.is_empty() { ui.label(dim("No issues flagged by this audit.")); }
            notice(ui, audit.issues.len(), audit.issues_total);
            for issue in &audit.issues {
                let (level, tint) = match issue.severity {
                    Severity::High => ("High", RED()), Severity::Medium => ("Medium", AMBER()), Severity::Low => ("Low", BLUE()),
                };
                let card = card_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        chip(ui, level, tint);
                        ui.label(RichText::new(issue.kind.label()).strong());
                    });
                    copyable(ui, one_line(&issue.explanation));
                    references(ui, &issue.node_ids, jump);
                });
                accent_bar(ui, card.response.rect, tint);
            }
        }
    }
}

fn section(ui: &mut Ui, title: &str, count: usize, tint: Color32) {
    ui.horizontal_wrapped(|ui| {
        dot(ui, tint);
        ui.label(RichText::new(title).size(15.0).color(CREAM()).family(bold_family()));
        ui.label(RichText::new(count.to_string()).color(tint).strong());
    });
}

fn task_link(ui: &mut Ui, id: Option<&str>, jump: &mut Option<Jump>) {
    if let Some(id) = id {
        if link_btn(ui, "Open task").on_hover_text(id).clicked() { *jump = Some(Jump::Task(id.into())); }
    }
}

fn entry(ui: &mut Ui, row: &NodeRef, jump: &mut Option<Jump>) {
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            chip(ui, if row.kind == "decision" { "technical decision" } else { &row.kind }, BLUE());
            chip(ui, &row.status, crate::knowledge::status_color(&row.status));
            if row.stale { chip(ui, "stale", AMBER()); }
            task_link(ui, row.task_id.as_deref(), jump);
        });
        let title = one_line(&row.title);
        let label = egui::Label::new(RichText::new(title.as_str()).color(AQUA())).truncate().sense(egui::Sense::click());
        if ui.add(label).on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(format!("Open {} in Knowledge\n{title}", row.id)).clicked() {
            *jump = Some(Jump::Entry(row.id.clone()));
        }
    });
}

fn entries(ui: &mut Ui, title: &str, rows: &[NodeRef], total: usize, tint: Color32, jump: &mut Option<Jump>) {
    section(ui, title, total, tint);
    notice(ui, rows.len(), total);
    let preview = rows.len().min(2);
    for row in &rows[..preview] { entry(ui, row, jump); }
    if rows.len() > preview {
        ui.push_id(title, |ui| {
            ui.collapsing(format!("{} more", rows.len() - preview), |ui| {
                for row in &rows[preview..] { entry(ui, row, jump); }
            });
        });
    }
}

fn briefing(ui: &mut Ui, o: &ResearchOverview, jump: &mut Option<Jump>) {
    section(ui, "Open decisions", o.open_decisions_total + o.board_decisions_total, AMBER());
    let decisions = |ui: &mut Ui, jump: &mut Option<Jump>, skip: usize, take: usize| {
        for d in o.board_decisions.iter().skip(skip).take(take) {
            card_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    chip(ui, "board decision", AMBER());
                    if link_btn(ui, "Decide").on_hover_text(&d.id).clicked() {
                        *jump = Some(Jump::Decision(d.id.clone(), d.title.clone()));
                    }
                    task_link(ui, d.task_id.as_deref(), jump);
                });
                ui.add(egui::Label::new(one_line(&d.title)).truncate()).on_hover_text(&d.title);
            });
        }
        for row in o.open_decisions.iter().skip(skip).take(take) { entry(ui, row, jump); }
    };
    decisions(ui, jump, 0, 1);
    let more = o.board_decisions.len().saturating_sub(1) + o.open_decisions.len().saturating_sub(1);
    if more > 0 { ui.collapsing(format!("{more} more decisions"), |ui| decisions(ui, jump, 1, usize::MAX)); }
    notice(ui, o.board_decisions.len() + o.open_decisions.len(), o.board_decisions_total + o.open_decisions_total);
    entries(ui, "Pending proposals", &o.pending_proposals, o.audit.proposals.count, PURPLE(), jump);
    entries(ui, "Uncertain", &o.uncertain, o.uncertain_total, ORANGE(), jump);
}
