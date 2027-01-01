//! The Compass page: goal, mode and the settled, rejected, next, open and idea points of a project.
//! Calm lists instead of cards. The owner is the actor (user@gui), so no quote is needed. Writes go through
//! `Action::Compass`; the staleness check runs when the project data is loaded, never per frame.
use crate::app::{Action, App};
use crate::state::ProjectData;
use crate::theme::*;
use agentboard_core::board::ProjectUpdate;
use agentboard_core::compass::{CompassEntry, EntryDraft, Mode, Section};
use agentboard_core::compass_check::CompassFlag;
use agentboard_core::util::{ago, sanitize_display};
use agentboard_core::Board;
use eframe::egui::{self, Align, Layout, RichText};

pub(crate) const TAB: u8 = 5;

/// Loaded together with the project; refreshed whenever the board changes.
#[derive(Default)]
pub struct CompassData {
    pub entries: Vec<CompassEntry>,
    pub mode: Option<Mode>,
    pub flags: Vec<CompassFlag>,
}

impl CompassData {
    pub fn load(b: &Board, project: &str) -> CompassData {
        CompassData {
            entries: b.compass_entries(project).unwrap_or_default(),
            mode: b.project_mode(project).ok(),
            flags: b.compass_check(project).unwrap_or_default(),
        }
    }
}

pub enum CompassAct {
    Add { section: Section, text: String, reason: String },
    Move { id: String, to: Section, reason: String },
    Confirm(String),
    Remove(String),
    Mode(Mode),
    Goal { version: i64, text: String },
    /// A flag without an entry offers its command.
    Copy(String),
}

pub struct CompassUi {
    project: String,
    goal_edit: Option<String>,
    section: Section,
    text: String,
    why: String,
    /// Entry that is being moved to Rejected and the reason typed so far.
    reject: Option<(String, String)>,
    flags_open: bool,
    /// Entry a flag pointed to: scrolled into view and tinted once.
    focus: Option<String>,
    refocus_input: bool,
}

impl Default for CompassUi {
    fn default() -> Self {
        CompassUi { project: String::new(), goal_edit: None, section: Section::Idea, text: String::new(), why: String::new(), reject: None, flags_open: false, focus: None, refocus_input: false }
    }
}

fn color(s: Section) -> egui::Color32 {
    match s { Section::Fixed => GREEN(), Section::Rejected => RED(), Section::Next => BLUE(), Section::Open => AMBER(), Section::Idea => MUTED() }
}

fn hint(s: Section) -> &'static str {
    match s {
        Section::Fixed => "settled, do not reopen",
        Section::Rejected => "do not propose again",
        Section::Next => "what comes next",
        Section::Open => "not decided yet",
        Section::Idea => "loose thoughts",
    }
}

impl App {
    pub(crate) fn view_compass(&mut self, ui: &mut egui::Ui, pd: &ProjectData) {
        if self.compass.project != pd.project.id {
            self.compass = CompassUi { project: pd.project.id.clone(), ..Default::default() };
        }
        let (st, acts) = (&mut self.compass, &mut self.acts);
        let c = &pd.compass;
        egui::ScrollArea::vertical().id_salt(("compass", &pd.project.id)).auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(860.0));
            ui.spacing_mut().item_spacing.y = 6.0;
            goal(ui, st, acts, pd);
            mode(ui, acts, c.mode.unwrap_or(Mode::Build));
            flags(ui, st, &c.flags, &c.entries, acts);
            ui.add_space(4.0);
            add_line(ui, st, acts);
            for section in Section::ALL {
                let rows: Vec<_> = c.entries.iter().filter(|e| e.section == section).collect();
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(section.label()).size(16.0).family(bold_family()).color(color(section)));
                    ui.label(dim(format!("{}  ·  {}", rows.len(), hint(section))));
                });
                if rows.is_empty() {
                    ui.label(dim("Nothing here."));
                }
                for e in rows {
                    entry(ui, st, acts, e);
                }
            }
            ui.add_space(24.0);
        });
    }
}

fn goal(ui: &mut egui::Ui, st: &mut CompassUi, acts: &mut Vec<Action>, pd: &ProjectData) {
    ui.label(RichText::new("GOAL").size(12.0).family(bold_family()).color(MUTED()));
    if let Some(text) = &mut st.goal_edit {
        ui.add(egui::TextEdit::multiline(text).desired_rows(2).desired_width(f32::INFINITY).hint_text("Where is this project going?"));
        let mut done = None;
        ui.horizontal(|ui| {
            if primary(ui, "Save").clicked() { done = Some(true); }
            if ghost(ui, "Cancel").clicked() { done = Some(false); }
        });
        match done {
            Some(true) => acts.push(Action::Compass(CompassAct::Goal { version: pd.project.version, text: std::mem::take(text) })),
            Some(false) => {}
            None => return,
        }
        st.goal_edit = None;
        return;
    }
    ui.horizontal_top(|ui| {
        let empty = pd.project.goal.trim().is_empty();
        let t = if empty { "No goal yet. Write one line about where this project is going.".to_string() } else { sanitize_display(&pd.project.goal) };
        ui.add(egui::Label::new(RichText::new(t).size(15.5).color(if empty { MUTED() } else { CREAM() })).wrap());
        if link_btn(ui, "Edit").on_hover_text("Edit the goal in place").clicked() {
            st.goal_edit = Some(pd.project.goal.clone());
        }
    });
}

fn mode(ui: &mut egui::Ui, acts: &mut Vec<Action>, current: Mode) {
    ui.horizontal_wrapped(|ui| {
        ui.label(dim("Mode"));
        for (m, label, tip) in [(Mode::Explore, "Explore", "Collect and sort material. Agents make no finished concepts and no cards."), (Mode::Build, "Build", "Work on cards, with review.")] {
            if ui.selectable_label(current == m, label).on_hover_text(tip).clicked() && current != m {
                acts.push(Action::Compass(CompassAct::Mode(m)));
            }
        }
        ui.label(dim(match current {
            Mode::Explore => "collect and sort, no finished concepts",
            Mode::Build => "work on cards",
        }));
    });
}

fn flags(ui: &mut egui::Ui, st: &mut CompassUi, flags: &[CompassFlag], entries: &[CompassEntry], acts: &mut Vec<Action>) {
    if flags.is_empty() { return; }
    let shown = if st.flags_open { flags.len() } else { 1 };
    for f in &flags[..shown] {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            dot(ui, AMBER());
            let r = ui.add(egui::Label::new(RichText::new(sanitize_display(&f.message)).size(13.0).color(TEXT())).wrap().sense(egui::Sense::click()))
                .on_hover_text(format!("{}\nClick: {}", f.command, if f.entry_id.is_some() { "show the point" } else { "copy the command" }))
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if r.clicked() {
                match f.entry_id.as_ref().filter(|id| entries.iter().any(|e| &e.id == *id)) {
                    Some(id) => st.focus = Some(id.clone()),
                    None => acts.push(Action::Compass(CompassAct::Copy(f.command.clone()))),
                }
            }
        });
    }
    if flags.len() > 1 && link_btn(ui, &if st.flags_open { "Show less".to_string() } else { format!("{} more to check", flags.len() - 1) }).clicked() {
        st.flags_open = !st.flags_open;
    }
}

fn add_line(ui: &mut egui::Ui, st: &mut CompassUi, acts: &mut Vec<Action>) {
    let mut submit = false;
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("compass_section").selected_text(st.section.label()).width(80.0).show_ui(ui, |ui| {
            for s in Section::ALL { ui.selectable_value(&mut st.section, s, s.label()); }
        });
        let r = ui.add(egui::TextEdit::singleline(&mut st.text).desired_width(ui.available_width() - 4.0).hint_text("Add a point, Enter adds it").id(egui::Id::new("compass_input")));
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) { submit = true; }
        if st.refocus_input { r.request_focus(); st.refocus_input = false; }
    });
    if st.section == Section::Rejected {
        ui.add(egui::TextEdit::singleline(&mut st.why).desired_width(f32::INFINITY).hint_text("Why (optional)"));
    }
    if submit && !st.text.trim().is_empty() {
        let why = if st.section == Section::Rejected { std::mem::take(&mut st.why) } else { String::new() };
        acts.push(Action::Compass(CompassAct::Add { section: st.section, text: std::mem::take(&mut st.text), reason: why }));
        st.refocus_input = true;
    }
}

fn entry(ui: &mut egui::Ui, st: &mut CompassUi, acts: &mut Vec<Action>, e: &CompassEntry) {
    let bg = ui.painter().add(egui::Shape::Noop);
    let width = ui.available_width();
    let row = ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(egui::vec2((width - 34.0).max(60.0), 0.0), Layout::top_down(Align::Min), |ui| {
            ui.set_min_width((width - 34.0).max(60.0));
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.add(egui::Label::new(RichText::new(sanitize_display(&e.text)).size(14.5).color(CREAM())).wrap());
            if !e.reason.is_empty() {
                ui.add(egui::Label::new(dim(format!("why: {}", sanitize_display(&e.reason)))).wrap());
            }
            if !e.quote.is_empty() {
                ui.add(egui::Label::new(dim(format!("owner: \u{201c}{}\u{201d}", sanitize_display(&e.quote)))).wrap());
            }
            ui.add(egui::Label::new(RichText::new(format!("{} by {}", ago(&e.updated_at), e.created_by)).size(11.0).color(mix(MUTED(), BG(), 0.3))));
        });
        let wd = &mut ui.visuals_mut().widgets;
        for w in [&mut wd.inactive, &mut wd.hovered, &mut wd.active, &mut wd.open] {
            w.bg_stroke = egui::Stroke::NONE;
        }
        wd.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
        ui.menu_button(RichText::new("\u{22ef}").color(MUTED()), |ui| {
            ui.label(dim("Move to"));
            for s in Section::ALL.into_iter().filter(|s| *s != e.section) {
                if ui.button(s.label()).clicked() {
                    if s == Section::Rejected {
                        st.reject = Some((e.id.clone(), String::new()));
                    } else {
                        acts.push(Action::Compass(CompassAct::Move { id: e.id.clone(), to: s, reason: String::new() }));
                    }
                    ui.close_menu();
                }
            }
            ui.separator();
            if ui.button("Still true").on_hover_text("Reset the age of this point").clicked() {
                acts.push(Action::Compass(CompassAct::Confirm(e.id.clone())));
                ui.close_menu();
            }
            if ui.button(RichText::new("Remove").color(RED())).clicked() {
                acts.push(Action::Compass(CompassAct::Remove(e.id.clone())));
                ui.close_menu();
            }
        });
    });
    if st.focus.as_deref() == Some(&e.id) {
        ui.scroll_to_rect(row.response.rect, Some(Align::Center));
        ui.painter().set(bg, egui::Shape::rect_filled(row.response.rect.expand(3.0), 0.0, mix(BG(), AMBER(), 0.12)));
        if ui.input(|i| i.pointer.any_click()) { st.focus = None; }
    }
    if st.reject.as_ref().is_some_and(|(id, _)| *id == e.id) {
        let mut done = None;
        ui.horizontal(|ui| {
            let why = &mut st.reject.as_mut().unwrap().1;
            let r = ui.add(egui::TextEdit::singleline(why).desired_width((ui.available_width() - 150.0).max(80.0)).hint_text("Why is it rejected? (optional)"));
            if !r.has_focus() && !r.lost_focus() { r.request_focus(); }
            if primary(ui, "Reject").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) { done = Some(true); }
            if link_btn(ui, "Cancel").clicked() { done = Some(false); }
        });
        match done {
            Some(true) => {
                let (id, reason) = st.reject.take().unwrap();
                acts.push(Action::Compass(CompassAct::Move { id, to: Section::Rejected, reason }));
            }
            Some(false) => st.reject = None,
            None => {}
        }
    }
}

impl App {
    pub(crate) fn apply_compass(&mut self, act: CompassAct) {
        let (actor, Some(project)) = (self.actor(), self.project_id.clone()) else { return };
        let b = &self.board;
        let r = match act {
            CompassAct::Add { section, text, reason } => b.compass_add(&actor, &project, section, &EntryDraft { text, reason, ..Default::default() }).map(|_| ()),
            CompassAct::Move { id, to, reason } => b.compass_move(&actor, &id, to, &reason, "").map(|_| ()),
            CompassAct::Confirm(id) => b.compass_confirm(&actor, &id, "").map(|_| ()),
            CompassAct::Remove(id) => b.compass_retire(&actor, &id, "", "").map(|_| ()),
            CompassAct::Mode(m) => b.set_project_mode(&actor, &project, m, ""),
            CompassAct::Copy(text) => {
                self.ctx.copy_text(text.clone());
                self.ok(format!("Copied: {text}"));
                return;
            }
            CompassAct::Goal { version, text } => b.update_project(&actor, &project, &ProjectUpdate { goal: Some(text.trim().to_string()), ..Default::default() }, Some(version)).map(|_| ()),
        };
        if self.result(r).is_some() {
            self.refresh();
        }
    }
}
