use crate::app::{width_class, Action, App, BoardFilter, Width};
use crate::theme::*;
use crate::views::{moves, LANE_PAGE};
use agentboard_core::ids::{check_id, IdKind};
use agentboard_core::model::TaskStatus;
use agentboard_core::overview::TaskCard;
use agentboard_core::util::write_atomic;
use agentboard_core::AbResult;
use eframe::egui::{self, Key};
use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct BoardNavigation {
    pub search: Option<String>,
    focus_search: bool,
    folded: BTreeSet<TaskStatus>,
}

fn search_id() -> egui::Id {
    egui::Id::new("board_search")
}

impl App {
    fn folds_path(&self, project: &str) -> AbResult<std::path::PathBuf> {
        check_id(IdKind::Project, project)?;
        Ok(self.cfg.data_dir().join("gui").join(format!("{project}.json")))
    }

    pub(crate) fn reset_navigation(&mut self, project: &str) {
        self.navigation = BoardNavigation::default();
        self.board_lane = TaskStatus::InProgress;
        self.board_filter = BoardFilter::All;
        self.reset_selection();
        let load = || -> AbResult<BTreeSet<TaskStatus>> {
            match std::fs::read(self.folds_path(project)?) {
                Ok(data) => Ok(serde_json::from_slice(&data)?),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeSet::new()),
                Err(e) => Err(e.into()),
            }
        };
        match load() {
            Ok(folded) => self.navigation.folded = folded,
            Err(e) => self.fail(&e),
        }
    }

    pub(crate) fn reset_selection(&mut self) {
        self.sel_task = None;
        self.preview_task = None;
        self.reveal_selection = false;
        self.lane_page.clear();
    }

    pub(crate) fn filtering(&self) -> bool {
        self.board_filter != BoardFilter::All || self.navigation.search.as_ref().is_some_and(|q| !q.trim().is_empty())
    }

    pub(crate) fn folded(&self, status: TaskStatus) -> bool {
        !self.filtering() && self.navigation.folded.contains(&status)
    }

    pub(crate) fn toggle_lane(&mut self, status: TaskStatus) {
        if !self.navigation.folded.remove(&status) {
            self.navigation.folded.insert(status);
            self.sel_task = None;
            self.preview_task = None;
        }
        let save = || -> AbResult<()> {
            if let Some(id) = self.project_id.as_deref() {
                write_atomic(&self.folds_path(id)?, &serde_json::to_vec(&self.navigation.folded)?)?;
            }
            Ok(())
        };
        if let Err(e) = save() { self.fail(&e); }
    }

    pub(crate) fn start_search(&mut self) {
        self.navigation.search.get_or_insert_with(String::new);
        self.navigation.focus_search = true;
    }

    fn close_search(&mut self) {
        self.ctx.memory_mut(|m| m.surrender_focus(search_id()));
        self.navigation.search = None;
        self.navigation.focus_search = false;
        self.reset_selection();
    }

    pub(crate) fn board_shortcuts(&mut self, ctx: &egui::Context) {
        let editing = ctx.memory(|m| m.has_focus(search_id()));
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            if editing {
                self.close_search();
            } else if self.preview_task.take().is_none() {
                if self.navigation.search.is_some() {
                    self.close_search();
                } else if self.board_filter != BoardFilter::All {
                    self.board_filter = BoardFilter::All;
                    self.reset_selection();
                } else {
                    self.sel_task = None;
                }
            }
            return;
        }
        if ctx.wants_keyboard_input() { return; }
        // On German layouts '/' is Shift+7. Don't insert the triggering character into the field.
        let slash = ctx.input_mut(|i| {
            if i.modifiers.ctrl || i.modifiers.alt || i.modifiers.command { return false; }
            let mut slash = i.key_pressed(Key::Slash) && !i.modifiers.shift;
            i.events.retain(|e| {
                if matches!(e, egui::Event::Text(s) if s == "/") { slash = true; false } else { true }
            });
            slash
        });
        if slash {
            self.start_search();
            return;
        }
        let filter = ctx.input(|i| {
            if i.modifiers.any() { None }
            else if i.key_pressed(Key::F) { Some(BoardFilter::Needs) }
            else if i.key_pressed(Key::L) { Some(BoardFilter::Live) }
            else { None }
        });
        if let Some(filter) = filter {
            self.board_filter = if self.board_filter == filter { BoardFilter::All } else { filter };
            self.reset_selection();
        }
    }

    pub(crate) fn search_box(&mut self, ui: &mut egui::Ui) {
        let Some(query) = &mut self.navigation.search else { return };
        if std::mem::take(&mut self.navigation.focus_search) {
            ui.memory_mut(|m| m.request_focus(search_id()));
        }
        let (changed, close) = ui.horizontal(|ui| {
            let edit = egui::TextEdit::singleline(query).id(search_id()).hint_text("Search all pages · title, ID, type, description").desired_width((ui.available_width() - 48.0).min(540.0));
            let field = ui.add(edit);
            if field.has_focus() && ui.input(|i| i.key_pressed(Key::ArrowDown)) { field.surrender_focus(); }
            (field.changed(), link_btn(ui, "Esc").on_hover_text("Clear search").clicked())
        }).inner;
        if close { self.close_search(); } else if changed { self.reset_selection(); }
    }

    /// In list mode `cols` contains a single, already sorted, unpaged column.
    pub(crate) fn handle_board_keys(&mut self, cols: &[(TaskStatus, Vec<&TaskCard>)]) {
        if self.ctx.wants_keyboard_input() || self.dialog.is_some() || self.palette.is_some() || self.ctx.memory(|m| m.any_popup_open()) {
            return;
        }
        let (key, alt) = self.ctx.input(|i| {
            let key = [Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown, Key::PageUp, Key::PageDown, Key::Enter, Key::Space, Key::T]
                .into_iter().find(|&k| i.key_pressed(k));
            (key, i.modifiers.alt)
        });
        let Some(key) = key else { return };
        if self.ctx.input(|i| i.modifiers.command || i.modifiers.ctrl || i.modifiers.shift) { return; }
        let available = |i: usize| !cols[i].1.is_empty() && (self.list_mode || !self.folded(cols[i].0));
        let current = self.sel_task.as_ref().and_then(|id| {
            (0..cols.len()).filter(|&i| available(i)).find_map(|i| {
                cols[i].1.iter().position(|c| &c.task.id == id).map(|row| (i, row))
            })
        });
        let Some(first) = (0..cols.len()).find(|&i| available(i)) else { return };
        let paging = matches!(key, Key::PageDown | Key::PageUp);
        // A narrow window only shows one lane. Start there, not in an off-screen queue.
        let current_lane = if !self.list_mode && width_class(&self.ctx) == Width::Narrow {
            (0..cols.len()).find(|&i| available(i) && cols[i].0 == self.board_lane)
        } else { None };
        let fallback = if let Some(i) = current_lane {
            i
        } else if paging && !self.list_mode {
            (0..cols.len()).find(|&i| available(i) && cols[i].1.len() > LANE_PAGE).unwrap_or(first)
        } else { first };
        let (mut col, mut row) = current.unwrap_or_else(|| {
            let page = if self.list_mode { 0 } else { self.lane_page.get(cols[fallback].0.as_str()).copied().unwrap_or(0) };
            (fallback, (page * LANE_PAGE).min(cols[fallback].1.len() - 1))
        });
        let card = cols[col].1[row];
        if alt {
            if current.is_some() && matches!(key, Key::ArrowLeft | Key::ArrowRight) {
                let mv = moves(card.task.status);
                let want = if key == Key::ArrowRight { mv.iter().find(|(_, s)| *s != TaskStatus::InProgress || card.task.status != TaskStatus::Review) } else { mv.iter().find(|(l, _)| l.starts_with("Back")) };
                if let Some((_, to)) = want { self.card_move(&card.task.id, *to); }
            }
            return;
        }
        match key {
            Key::Enter => {
                if current.is_some() || self.navigation.search.is_some() {
                    self.acts.push(Action::OpenTask(card.task.id.clone()));
                }
                return;
            }
            Key::T => {
                if current.is_none() {
                    self.ok("Select a task first.");
                } else if let Some(run) = &card.run {
                    self.acts.push(Action::OpenTerminal(run.id.clone()));
                } else {
                    self.ok("This task has no agent terminal.");
                }
                return;
            }
            Key::Space => {
                self.preview_task = if self.preview_task.as_ref() == Some(&card.task.id) { None } else { Some(card.task.id.clone()) };
            }
            Key::PageDown if self.list_mode => row += LANE_PAGE,
            Key::PageUp if self.list_mode => row = row.saturating_sub(LANE_PAGE),
            Key::PageDown => row = ((row / LANE_PAGE + 1).min((cols[col].1.len() - 1) / LANE_PAGE)) * LANE_PAGE,
            Key::PageUp => row = (row / LANE_PAGE).saturating_sub(1) * LANE_PAGE,
            _ if current.is_none() => {}
            Key::ArrowUp => row = row.saturating_sub(1),
            Key::ArrowDown => row += 1,
            Key::ArrowLeft => col = (0..col).rev().find(|&i| available(i)).unwrap_or(col),
            Key::ArrowRight => col = (col + 1..cols.len()).find(|&i| available(i)).unwrap_or(col),
            _ => return,
        }
        row = row.min(cols[col].1.len() - 1);
        if key != Key::Space { self.preview_task = None; }
        self.sel_task = Some(cols[col].1[row].task.id.clone());
        if !self.list_mode {
            self.lane_page.insert(cols[col].0.as_str(), row / LANE_PAGE);
        }
        self.reveal_selection = true;
    }

    pub(crate) fn task_preview(&self, ui: &mut egui::Ui, card: &TaskCard) {
        let task = &card.task;
        copyable(ui, mono(&task.id));
        for (label, text) in [("Goal", &task.goal), ("Description", &task.description), ("Acceptance", &task.acceptance_criteria), ("Evidence", &task.required_evidence)] {
            if !text.trim().is_empty() {
                ui.label(dim(label));
                copyable(ui, text.as_str());
            }
        }
        for question in &card.decision_titles {
            copyable(ui, egui::RichText::new(question).color(AMBER()));
        }
        if let Some(r) = &card.run {
            copyable(ui, mono(&r.id));
            if !r.status_note.is_empty() { copyable(ui, r.status_note.as_str()); }
        }
        ui.label(dim("Enter: open task · Esc: close preview"));
    }
}
