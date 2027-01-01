use crate::app::{Action, App};
use crate::state::ProjectData;
use crate::theme::*;
use crate::views::{dependency_chip, lane_label, short_age};
use agentboard_core::model::TaskStatus;
use agentboard_core::overview::{ReportState, TaskCard};
use agentboard_core::util::one_line;
use eframe::egui::{self, Align, Align2, Layout, Rect, RichText, Sense, Ui, UiBuilder, vec2};

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
enum Column {
    Task,
    #[default]
    State,
    Agent,
    Report,
    Age,
}

#[derive(Default)]
pub(crate) struct ListSort {
    column: Column,
    descending: bool,
}

fn state_order(status: TaskStatus) -> u8 {
    match status {
        TaskStatus::Backlog => 0,
        TaskStatus::Ready => 1,
        TaskStatus::InProgress => 2,
        TaskStatus::Blocked => 3,
        TaskStatus::Review => 4,
        TaskStatus::Done => 5,
    }
}

fn agent(c: &TaskCard) -> &'static str {
    c.run.as_ref().map_or("", |r| run_label(r.status))
}

fn report(state: ReportState) -> &'static str {
    match state {
        ReportState::None => "",
        ReportState::Pending => "pending",
        ReportState::FinalReceived => "sent",
        ReportState::Missing => "no report",
        ReportState::Rejected => "invalid",
    }
}

// On small tiles the title gets its own line; the other fields stay under their headers.
fn cells(row: Rect, stacked: bool) -> [Rect; 5] {
    let widths = if stacked {
        [row.width() - 284.0, 76.0, 92.0, 68.0, 48.0]
    } else {
        [row.width() - 364.0, 96.0, 128.0, 84.0, 56.0]
    };
    let mut pos = row.min;
    widths.map(|width| {
        let rect = Rect::from_min_size(pos, vec2(width, row.height()));
        pos.x += width;
        rect
    })
}

impl ListSort {
    fn header(&mut self, ui: &mut Ui, stacked: bool) {
        use Column::*;
        let fields = [(Task, "Task"), (State, "State"), (Agent, "Agent"), (Report, "Report"), (Age, "Age")];
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
        for (rect, (column, label)) in cells(row, stacked).into_iter().zip(fields) {
            let response = ui.interact(rect, ui.id().with(column), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if response.clicked() {
                self.descending = self.column == column && !self.descending;
                self.column = column;
            }
            let active = self.column == column;
            let color = if active { ACCENT() } else { GRAY() };
            let font = egui::FontId::proportional(12.5);
            ui.painter().rect_filled(rect, 0.0, if response.hovered() { CARD_HOVER() } else { PANEL() });
            ui.painter().text(rect.left_center() + vec2(4.0, 0.0), Align2::LEFT_CENTER, label, font.clone(), color);
            if active {
                let arrow = if self.descending { "↓" } else { "↑" };
                ui.painter().text(rect.right_center() - vec2(5.0, 0.0), Align2::RIGHT_CENTER, arrow, font, color);
            }
        }
    }

    fn sort(&self, cards: &mut [&TaskCard]) {
        // Stable ties retain the board's queue order. Greater age means an earlier UTC timestamp.
        cards.sort_by(|a, b| {
            let order = match self.column {
                Column::Task => a.task.title.chars().flat_map(char::to_lowercase).cmp(b.task.title.chars().flat_map(char::to_lowercase)),
                Column::State => state_order(a.task.status).cmp(&state_order(b.task.status)),
                Column::Agent => agent(a).cmp(agent(b)),
                Column::Report => report(a.report_state).cmp(report(b.report_state)),
                Column::Age => b.task.status_changed_at.cmp(&a.task.status_changed_at),
            };
            if self.descending { order.reverse() } else { order }
        });
    }
}

impl App {
    pub(crate) fn task_list(&mut self, ui: &mut Ui, pd: &ProjectData, mut cards: Vec<&TaskCard>) {
        let stacked = ui.available_width() < 620.0;
        self.list_sort.header(ui, stacked);
        self.list_sort.sort(&mut cards);
        let cols = [(TaskStatus::Backlog, cards)];
        self.handle_board_keys(&cols);
        egui::ScrollArea::vertical().id_salt(("task_list", &pd.project.id, self.board_filter))
            .drag_to_scroll(false).auto_shrink([false, false]).show(ui, |ui| {
                self.board_details(ui, pd);
                for &c in &cols[0].1 {
                    let selected = self.sel_task.as_ref() == Some(&c.task.id);
                    let size = vec2(ui.available_width(), if stacked { 44.0 } else { 25.0 });
                    let (row, response) = ui.allocate_exact_size(size, Sense::click());
                    if selected && self.reveal_selection {
                        response.scroll_to_me(None);
                        self.reveal_selection = false;
                    }
                    if ui.is_rect_visible(row) {
                        let mut child = ui.new_child(UiBuilder::new().id_salt(&c.task.id).max_rect(row));
                        self.list_row(&mut child, c, response, stacked, selected, &pd.cards);
                    }
                    if self.preview_task.as_ref() == Some(&c.task.id) {
                        self.task_preview(ui, c);
                    }
                }
            });
    }

    fn list_row(&mut self, ui: &mut Ui, c: &TaskCard, response: egui::Response, stacked: bool, selected: bool, all: &[TaskCard]) {
        let t = &c.task;
        let mut row = response.rect;
        let fill = if selected { highlight_fill() } else if response.contains_pointer() { CARD_HOVER() } else { CARD() };
        ui.painter().rect_filled(row, 0.0, fill);
        if selected { accent_bar(ui, row, ACCENT()); }
        let top = row;
        if stacked { row.min.y += 22.0; }
        let [task, state, run, evidence, age] = cells(row, stacked);
        let mut title = if stacked { Rect::from_min_max(top.min, row.right_top()) } else { task };
        let expanded = self.preview_task.as_ref() == Some(&t.id);
        let toggle = title.split_left_right_at_x(title.left() + 22.0);
        title = toggle.1;
        let button = egui::Button::new(if expanded { "−" } else { "+" }).frame(false);
        if ui.put(toggle.0, button).on_hover_text("Toggle task details").clicked() {
            self.sel_task = Some(t.id.clone());
            self.preview_task = (!expanded).then(|| t.id.clone());
        }

        let mut flags = ui.new_child(UiBuilder::new().max_rect(title).layout(Layout::right_to_left(Align::Center)));
        if c.run.as_ref().is_some_and(|r| !r.caged) {
            chip(&mut flags, "UNCAGED", RED()).on_hover_text("This run is not isolated");
        }
        if !c.blocked_dependencies.is_empty() && flags.available_width() > 166.0 {
            dependency_chip(&mut flags, c, all);
        }
        if c.open_decisions > 0 && flags.available_width() > 182.0 {
            chip(&mut flags, "decision", AMBER()).on_hover_ui(|ui| {
                for title in &c.decision_titles { ui.label(one_line(title)); }
            });
        }
        if flags.available_width() > 150.0 && t.unseen_from().is_some() {
            chip(&mut flags, "new", BLUE());
        }
        let mut text = ui.new_child(UiBuilder::new().max_rect(flags.available_rect_before_wrap()).layout(Layout::left_to_right(Align::Center)));
        // egui's truncated label shows the full text on hover. Also allow copying beyond the ellipsis.
        let title = text.add(egui::Label::new(RichText::new(one_line(&t.title)).color(CREAM())).truncate().selectable(true));
        title.context_menu(|ui| {
            if ui.button("Copy title").clicked() {
                ui.ctx().copy_text(t.title.clone());
                ui.close_menu();
            }
            if ui.button("Drop...").clicked() {
                self.dialog = Some(crate::app::Dialog::DropTask { task_id: t.id.clone(), title: t.title.clone(), reason: String::new() });
                ui.close_menu();
            }
        });
        let hit = response | title;
        if hit.double_clicked() {
            self.acts.push(Action::OpenTask(t.id.clone()));
        } else if hit.clicked() {
            if !selected { self.preview_task = None; }
            self.sel_task = Some(t.id.clone());
        }

        let mut field = |rect: Rect, text: RichText| {
            let mut cell = ui.new_child(UiBuilder::new().max_rect(rect.shrink2(vec2(4.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
            cell.add(egui::Label::new(text.size(12.0)).truncate().selectable(false))
        };
        if stacked {
            let kind = t.task_type.as_str();
            field(task, dim(kind)).on_hover_text(kind);
        }
        let label = if t.status == TaskStatus::Blocked { "Blocked" } else { lane_label(t.status) };
        field(state, RichText::new(label).color(task_color(t.status)));
        if let Some(r) = &c.run {
            field(run, RichText::new(agent(c)).color(run_color(r.status))).on_hover_text(r.harness.label());
        }
        if c.report_state != ReportState::None {
            field(evidence, RichText::new(report(c.report_state)).color(report_color(c.report_state))).on_hover_text(c.report_state.label());
        }
        field(age, dim(short_age(&t.status_changed_at))).on_hover_text(&t.status_changed_at);
    }
}
