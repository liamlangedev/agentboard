//! The Blocks page: a direction split into parts, with the options for each part side by side.
//! The owner clicks an option to take it into the set or rules it out; the line under the direction says
//! what the set is made of and what does not connect yet.
use crate::app::{Action, App};
use crate::state::ProjectData;
use crate::theme::*;
use agentboard_core::blocks::{Block, BlockDraft, Kit};
use agentboard_core::util::sanitize_display;
use agentboard_core::Board;
use eframe::egui::{self, RichText};

pub(crate) const TAB: u8 = 6;
const CARD_WIDTH: f32 = 270.0;

#[derive(Default)]
pub struct BlocksData {
    pub blocks: Vec<Block>,
    pub kits: Vec<Kit>,
}

impl BlocksData {
    pub fn load(b: &Board, project: &str) -> BlocksData {
        BlocksData { blocks: b.list_blocks(project).unwrap_or_default(), kits: b.block_kits(project).unwrap_or_default() }
    }
}

pub enum BlockAct {
    Choose { id: String, choice: &'static str },
    Add(BlockDraft),
}

#[derive(Default)]
pub struct BlocksUi {
    project: String,
    draft: BlockDraft,
    /// Block whose details are unfolded.
    open: Option<String>,
    show_out: bool,
}

impl App {
    pub(crate) fn view_blocks(&mut self, ui: &mut egui::Ui, pd: &ProjectData) {
        if self.blocks.project != pd.project.id {
            self.blocks = BlocksUi { project: pd.project.id.clone(), ..Default::default() };
        }
        let (st, acts, data) = (&mut self.blocks, &mut self.acts, &pd.blocks);
        egui::ScrollArea::vertical().id_salt(("blocks", &pd.project.id)).auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(ui.available_width() - 10.0); // the scroll bar floats over the content
            ui.spacing_mut().item_spacing.y = 5.0;
            add_line(ui, st, acts);
            let out = data.blocks.iter().filter(|b| b.choice == "out").count();
            if out > 0 && link_btn(ui, &if st.show_out { "Hide ruled out".into() } else { format!("Show {out} ruled out") }).clicked() {
                st.show_out = !st.show_out;
            }
            if data.blocks.is_empty() {
                ui.add_space(8.0);
                ui.label("No blocks yet.");
                ui.add(egui::Label::new(dim("A block is one option for one part of what you want, for example: wristband, signal, motion sensor. Agents collect them when a task is open-ended. You pick and combine.")).wrap());
            }
            for kit in &data.kits {
                direction(ui, st, acts, kit, &data.blocks);
            }
            ui.add_space(24.0);
        });
    }

    pub(crate) fn apply_block(&mut self, act: BlockAct) {
        let (actor, Some(project)) = (self.actor(), self.project_id.clone()) else { return };
        let r = match act {
            BlockAct::Choose { id, choice } => self.board.choose_block(&actor, &id, choice, "", "").map(|_| ()),
            BlockAct::Add(draft) => {
                let (direction, part) = (draft.direction.clone(), draft.part.clone());
                let r = self.board.add_block(&actor, &project, draft);
                if r.is_ok() { self.blocks.draft = BlockDraft { direction, part, ..Default::default() }; }
                r.map(|_| ())
            }
        };
        if self.result(r).is_some() {
            self.refresh();
        }
    }
}

fn add_line(ui: &mut egui::Ui, st: &mut BlocksUi, acts: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        let w = ((ui.available_width() - 70.0) / 3.0 - 8.0).max(60.0);
        let mut enter = false;
        for (text, hint) in [(&mut st.draft.direction, "Direction"), (&mut st.draft.part, "Part"), (&mut st.draft.title, "Option")] {
            let r = ui.add(egui::TextEdit::singleline(text).id_salt(hint).desired_width(w).hint_text(hint));
            enter |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        }
        let full = [&st.draft.direction, &st.draft.part, &st.draft.title].iter().all(|t| !t.trim().is_empty());
        if (ui.add_enabled_ui(full, |ui| ghost(ui, "Add")).inner.clicked() || enter) && full {
            acts.push(Action::Block(BlockAct::Add(st.draft.clone())));
        }
    });
}

fn direction(ui: &mut egui::Ui, st: &mut BlocksUi, acts: &mut Vec<Action>, kit: &Kit, all: &[Block]) {
    ui.add_space(8.0);
    ui.add(egui::Label::new(RichText::new(sanitize_display(&kit.direction)).size(19.0).family(bold_family()).color(CREAM())).wrap());
    let set = kit.picked.iter().map(|b| b.data.title.as_str()).collect::<Vec<_>>().join(" + ");
    let line = if set.is_empty() { "Your set is empty. Click Take on what you like.".into() } else { format!("Your set: {}", sanitize_display(&set)) };
    ui.add(egui::Label::new(RichText::new(line).size(14.0).color(if set.is_empty() { MUTED() } else { GREEN() })).wrap());
    for (block, need) in &kit.missing {
        let from: Vec<&str> = all.iter().filter(|b| b.direction == kit.direction && b.choice.is_empty() && b.offers(need)).map(|b| b.data.title.as_str()).collect();
        let help = if from.is_empty() { "no block gives it yet".to_string() } else { format!("available from {}", from.join(" or ")) };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            dot(ui, AMBER());
            ui.add(egui::Label::new(RichText::new(sanitize_display(&format!("{block} needs {need}: {help}"))).size(13.0)).wrap());
        });
    }
    if !kit.open_parts.is_empty() {
        ui.add(egui::Label::new(dim(format!("Nothing taken yet for: {}", sanitize_display(&kit.open_parts.join(", "))))).wrap());
    }
    let mut parts: Vec<&str> = vec![];
    for b in all.iter().filter(|b| b.direction == kit.direction) {
        if !parts.contains(&b.part.as_str()) { parts.push(&b.part); }
    }
    for part in parts {
        let rows: Vec<&Block> = all.iter().filter(|b| b.direction == kit.direction && b.part == part && (st.show_out || b.choice != "out")).collect();
        if rows.is_empty() { continue; }
        caption(ui, &sanitize_display(part));
        let gap = 6.0;
        let columns = (((ui.available_width() + gap) / (CARD_WIDTH + gap)).floor() as usize).clamp(1, 4);
        let width = (ui.available_width() - gap * (columns as f32 - 1.0)) / columns as f32;
        for chunk in rows.chunks(columns) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for b in chunk { card(ui, st, acts, b, width); }
            });
        }
    }
}

fn stage(s: &str) -> (&'static str, egui::Color32) {
    match s {
        "works" => ("works", GREEN()),
        "tried" => ("tried", BLUE()),
        "researched" => ("researched", AMBER()),
        _ => ("idea", MUTED()),
    }
}

fn card(ui: &mut egui::Ui, st: &mut BlocksUi, acts: &mut Vec<Action>, b: &Block, width: f32) {
    let (picked, out) = (b.choice == "picked", b.choice == "out");
    let open = st.open.as_deref() == Some(&b.id);
    let frame = egui::Frame::new().fill(if picked { mix(CARD(), GREEN(), 0.13) } else if out { PANEL() } else { CARD() })
        .inner_margin(egui::Margin { left: 10, right: 6, top: 5, bottom: 5 });
    let r = ui.allocate_ui_with_layout(egui::vec2(width, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| frame.show(ui, |ui| {
        ui.set_width(width - 16.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.add(egui::Label::new(RichText::new(sanitize_display(&b.data.title)).size(14.5).color(if out { MUTED() } else { CREAM() })).wrap());
        let clip = |t: &str| if open { sanitize_display(t) } else { sanitize_display(&agentboard_core::util::clip(t, 150)) };
        if !b.data.what.is_empty() { ui.add(egui::Label::new(RichText::new(clip(&b.data.what)).size(13.0)).wrap()); }
        for (name, text) in [("gives", &b.data.gives), ("needs", &b.data.needs), ("effort", &b.data.effort)] {
            if !text.is_empty() { ui.add(egui::Label::new(dim(format!("{name}: {}", clip(text)))).wrap()); }
        }
        if open {
            for (name, text) in [("evidence", &b.data.evidence), ("where", &b.data.location), ("reason", &b.choice_reason)] {
                if !text.is_empty() { ui.add(egui::Label::new(dim(format!("{name}: {}", sanitize_display(text)))).wrap()); }
            }
            ui.label(dim(format!("{} by {}", b.id, b.created_by)));
        }
        ui.horizontal_wrapped(|ui| {
            let (label, color) = stage(&b.data.stage);
            chip(ui, label, color);
            let mut choose = |choice| acts.push(Action::Block(BlockAct::Choose { id: b.id.clone(), choice }));
            if picked || out {
                if link_btn(ui, if picked { "Put back" } else { "Bring back" }).clicked() { choose(""); }
            } else {
                if link_btn(ui, "Take").on_hover_text("Take it into your set. Several per part are fine.").clicked() { choose("picked"); }
                if link_btn(ui, "Rule out").clicked() { choose("out"); }
            }
            if link_btn(ui, if open { "Less" } else { "More" }).clicked() { st.open = (!open).then(|| b.id.clone()); }
        });
    }));
    if picked { accent_bar(ui, r.inner.response.rect, GREEN()); }
}
