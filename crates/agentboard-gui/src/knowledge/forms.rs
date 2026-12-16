use super::{Filters, Index, Scope};
use crate::state::ProjectData;
use crate::theme::*;
use agentboard_core::knowledge::{KnowledgeDraft, KnowledgeEdge, KnowledgeNode, KINDS, RELATIONS, STATUSES};
use agentboard_core::model::Actor;
use agentboard_core::util::one_line;
use agentboard_core::{AbResult, Board};
use eframe::egui::{self, RichText, ScrollArea, TextEdit, Ui};

pub(super) fn choice(ui: &mut Ui, id: &str, value: &mut String, options: &[&str], empty: Option<&str>) -> bool {
    let mut changed = false;
    let label = if value.is_empty() { empty.unwrap_or(id) } else { value.as_str() };
    egui::ComboBox::from_id_salt(id).width(122.0).selected_text(label.replace('_', " ")).show_ui(ui, |ui| {
        if let Some(empty) = empty {
            if ui.selectable_label(value.is_empty(), empty).clicked() {
                value.clear();
                changed = true;
            }
        }
        for &option in options {
            if ui.selectable_label(value == option, option.replace('_', " ")).clicked() {
                *value = option.into();
                changed = true;
            }
        }
    });
    changed
}

pub(super) fn task_choice(ui: &mut Ui, pd: &ProjectData, task: &mut Option<String>, empty: &str) -> bool {
    let mut changed = false;
    let selected = match task.as_deref() {
        None => empty.into(),
        Some(id) => pd.cards.iter().find(|c| c.task.id == id)
            .map(|c| format!("{}  /  {}", id, one_line(&c.task.title))).unwrap_or_else(|| id.into()),
    };
    // ComboBox::width is a minimum, and its popup disables wrapping by default.
    let width = ui.available_width().min(500.0);
    let picker = egui::ComboBox::from_id_salt("knowledge_task").selected_text(selected).width(width);
    let picker = if ui.style().wrap_mode == Some(egui::TextWrapMode::Truncate) { picker.truncate() } else { picker.wrap() };
    picker.show_ui(ui, |ui| {
        ui.set_max_width((width - 20.0).max(0.0));
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
        if ui.selectable_label(task.is_none(), empty).clicked() {
            *task = None;
            changed = true;
        }
        for card in &pd.cards {
            let t = &card.task;
            if ui.selectable_label(task.as_ref() == Some(&t.id), format!("{}  /  {}", t.id, one_line(&t.title))).clicked() {
                *task = Some(t.id.clone());
                changed = true;
            }
        }
    });
    changed
}

pub(super) struct Form {
    action: Change,
    error: Option<String>,
}

enum Change {
    Write { base: Option<(String, i64)>, draft: KnowledgeDraft, promote: bool },
    Link { current: String, other: String, relation: String, incoming: bool, search: String, choices: Option<Vec<usize>> },
    Unlink(KnowledgeEdge),
}

pub(super) enum Outcome {
    Keep,
    Cancel,
    Saved(&'static str, Option<String>),
}

impl Form {
    pub(super) fn new_entry(filters: &Filters) -> Self {
        let kind: &str = if !filters.kind.is_empty() { &filters.kind } else {
            match filters.scope {
                Scope::Direction => "objective",
                Scope::Questions => "question",
                Scope::Experiments => "experiment",
                _ => "finding",
            }
        };
        let status = match kind { "question" => "open", "experiment" => "planned", _ => "unverified" };
        let draft = KnowledgeDraft { kind: kind.into(), status: status.into(), task_id: filters.task.clone(), ..Default::default() };
        Self { action: Change::Write { base: None, draft, promote: false }, error: None }
    }

    pub(super) fn edit(n: &KnowledgeNode, promote: bool) -> Self {
        let mut draft = n.data.clone();
        if promote { draft.status = "accepted".into(); }
        Self { action: Change::Write { base: Some((n.id.clone(), n.revision)), draft, promote }, error: None }
    }

    pub(super) fn link(n: &KnowledgeNode) -> Self {
        Self {
            action: Change::Link {
                current: n.id.clone(), other: String::new(), relation: "relates_to".into(), incoming: false, search: String::new(), choices: None,
            },
            error: None,
        }
    }

    pub(super) fn invalidate(&mut self) {
        if let Change::Link { choices, .. } = &mut self.action { *choices = None; }
    }

    pub(super) fn unlink(edge: &KnowledgeEdge) -> Self {
        Self { action: Change::Unlink(edge.clone()), error: None }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context, pd: &ProjectData, index: &Index, board: &Board) -> Outcome {
        let mut cancel = false;
        let mut save = false;
        let screen = ctx.screen_rect();
        let modal = egui::Modal::new(egui::Id::new("knowledge_form")).show(ctx, |ui| {
            ui.set_width((screen.width() - 44.0).min(640.0));
            ui.spacing_mut().item_spacing.y = 5.0;
            let (title, apply, enabled) = match &self.action {
                Change::Write { base, draft, promote } => {
                    let valid = !draft.title.trim().is_empty();
                    if *promote { ("Review proposal", "Publish revision", valid && draft.status != "proposed") }
                    else if base.is_none() { ("New knowledge entry", "Create entry", valid) }
                    else { ("Edit knowledge entry", "Save revision", valid) }
                }
                Change::Link { other, .. } => ("Connect entries", "Create link", !other.is_empty()),
                Change::Unlink(_) => ("Remove this connection?", "Remove link", true),
            };
            ui.heading(title);
            ScrollArea::vertical().id_salt(title).max_height((screen.height() - 168.0).max(120.0)).drag_to_scroll(false).show(ui, |ui| {
                match &mut self.action {
                    Change::Write { base, draft, promote } => {
                        if let Some((id, revision)) = base {
                            ui.label(dim(format!("{id}  /  Based on revision {revision}")));
                        }
                        if *promote { ui.label("Check the evidence and choose a status other than proposed. Publishing keeps the original revision in history."); }
                        edit_fields(ui, pd, draft);
                    }
                    Change::Link { current, other, relation, incoming, search, choices } => {
                        ui.label("Choose another entry by title or ID");
                        let reset = ui.add(TextEdit::singleline(search).desired_width(f32::INFINITY).hint_text("Filter entries")).changed();
                        if reset {
                            other.clear();
                            *choices = None;
                        }
                        let choices = choices.get_or_insert_with(|| {
                            let query = search.trim().to_lowercase();
                            index.rows.iter().enumerate().filter_map(|(i, row)| {
                                let matches = query.is_empty() || row.id.contains(&query) || row.title.to_lowercase().contains(&query);
                                (row.id != *current && matches).then_some(i)
                            }).collect()
                        });
                        let mut area = ScrollArea::vertical().id_salt("link_choices").max_height(172.0).auto_shrink([false, false]);
                        if reset { area = area.vertical_scroll_offset(0.0); }
                        area.show_rows(ui, 22.0, choices.len(), |ui, range| {
                            ui.spacing_mut().interact_size.y = 22.0;
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                            if choices.is_empty() { ui.label(dim("No other matching entries in this project.")); }
                            for &i in &choices[range] {
                                let row = &index.rows[i];
                                let label = format!("{}  /  {}  /  {}", row.id, row.kind, one_line(&row.title));
                                if ui.selectable_label(*other == row.id, label).clicked() { other.clone_from(&row.id); }
                            }
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Relationship");
                            choice(ui, "relation", relation, RELATIONS, None);
                            ui.checkbox(incoming, "Reverse direction");
                        });
                        let (from, to) = if *incoming { (other, current) } else { (current, other) };
                        link_preview(ui, index, from, relation, to);
                    }
                    Change::Unlink(edge) => {
                        link_preview(ui, index, &edge.from_id, &edge.relation, &edge.to_id);
                        ui.label(dim("Both entries and their histories will remain available."));
                    }
                }
            });
            if let Some(e) = &self.error { ui.colored_label(RED(), e); }
            ui.horizontal(|ui| {
                save = ui.add_enabled_ui(enabled, |ui| {
                    if matches!(self.action, Change::Unlink(_)) { danger(ui, apply) } else { primary(ui, apply) }
                }).inner.clicked();
                cancel = ghost(ui, "Cancel").clicked();
            });
        });
        if cancel || (modal.should_close() && ctx.input(|i| i.key_pressed(egui::Key::Escape))) { return Outcome::Cancel; }
        if !save { return Outcome::Keep; }
        match self.commit(board, &Actor::user("gui"), &pd.project.id) {
            Ok(outcome) => outcome,
            Err(e) => { self.error = Some(e.to_string()); Outcome::Keep }
        }
    }

    fn commit(&self, board: &Board, actor: &Actor, project: &str) -> AbResult<Outcome> {
        Ok(match &self.action {
            Change::Write { base: None, draft, .. } => {
                let node = board.knowledge_create(actor, project, draft.clone())?;
                Outcome::Saved("Knowledge entry created.", Some(node.id))
            }
            Change::Write { base: Some((id, revision)), draft, .. } => {
                board.knowledge_update(actor, project, id, *revision, draft.clone())?;
                Outcome::Saved("Knowledge revision saved.", None)
            }
            Change::Link { current, other, relation, incoming, .. } => {
                let (from, to) = if *incoming { (other, current) } else { (current, other) };
                board.knowledge_link(actor, project, from, relation, to)?;
                Outcome::Saved("Entries linked.", None)
            }
            Change::Unlink(edge) => {
                board.knowledge_unlink(actor, project, &edge.from_id, &edge.relation, &edge.to_id)?;
                Outcome::Saved("Link removed.", None)
            }
        })
    }
}

fn edit_fields(ui: &mut Ui, pd: &ProjectData, draft: &mut KnowledgeDraft) {
    caption(ui, "Title");
    ui.add(TextEdit::singleline(&mut draft.title).desired_width(f32::INFINITY).char_limit(200).hint_text("Short, specific title"));
    ui.horizontal_wrapped(|ui| {
        ui.label("Kind");
        choice(ui, "entry_kind", &mut draft.kind, KINDS, None);
        ui.label("Status");
        choice(ui, "entry_status", &mut draft.status, STATUSES, None);
    });
    caption(ui, "Details");
    ui.add(TextEdit::multiline(&mut draft.body).desired_width(f32::INFINITY).desired_rows(7).char_limit(20_000)
        .hint_text("What is known? What remains uncertain?"));
    caption(ui, "Source");
    ui.add(TextEdit::multiline(&mut draft.source).desired_width(f32::INFINITY).desired_rows(2).char_limit(20_000)
        .hint_text("Evidence, citation, URL or file path"));
    caption(ui, "Related task");
    task_choice(ui, pd, &mut draft.task_id, "No task");
}

fn link_preview(ui: &mut Ui, index: &Index, from: &str, relation: &str, to: &str) {
    let label = |id: &str| match index.get(id) {
        Some(row) => format!("{}  /  {}", id, one_line(&row.title)),
        None => "Choose an entry above".into(),
    };
    panel_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(label(from));
        ui.label(RichText::new(format!("↓  {}", relation.replace('_', " "))).color(AQUA()));
        ui.label(label(to));
    });
}
