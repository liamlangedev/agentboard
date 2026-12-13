use crate::app::*;
use crate::state::*;
use crate::theme::*;
use agentboard_core::model::*;
use agentboard_core::overview::{ReportState, TaskCard};
use agentboard_core::util::{ago, clip, one_line, sanitize_display};
use eframe::egui::{self, Align, Color32, Layout, RichText};

pub fn moves(s: TaskStatus) -> Vec<(&'static str, TaskStatus)> {
    match s {
        TaskStatus::Backlog => vec![("Ready to start (well defined)", TaskStatus::Ready)],
        TaskStatus::Ready => vec![("I work on it myself", TaskStatus::InProgress)],
        TaskStatus::InProgress => vec![("Request review", TaskStatus::Review), ("Block...", TaskStatus::Blocked)],
        TaskStatus::Review => vec![("Back to work", TaskStatus::InProgress), ("Approve as done...", TaskStatus::Done)],
        TaskStatus::Blocked => vec![("Unblock", TaskStatus::Ready), ("Resume work", TaskStatus::InProgress)],
        TaskStatus::Done => vec![],
    }
}

pub fn lane_label(s: TaskStatus) -> &'static str {
    match s {
        TaskStatus::Backlog => "Ideas",
        TaskStatus::Ready => "Ready",
        TaskStatus::InProgress | TaskStatus::Blocked => "In progress",
        TaskStatus::Review => "Review",
        TaskStatus::Done => "Done",
    }
}

/// Cards per lane page (blocks of 9 = 3 rows of 3, arrows in the lane header).
pub const LANE_PAGE: usize = 9;

pub fn dim_id(ui: &mut egui::Ui, id: &str) {
    copyable(ui, mono(id));
}

impl App {
    // --------------------------------------------------------------- top bar
    pub fn top_bar(&mut self, ui: &mut egui::Ui) {
        let ui = &mut *ui;
        ui.style_mut().interaction.selectable_labels = false;
        let narrow = width_class(ui.ctx()) == Width::Narrow;
        let compact = width_class(ui.ctx()) != Width::Wide;
        ui.horizontal(|ui| {
            brand_mark(ui);
            ui.add_space(if narrow { 4.0 } else { 10.0 });
            let pname = self.pd.as_ref().map(|p| clip(&one_line(&p.project.name), 22));
            let tabs = [
                (View::Projects, it(I_PROJECTS, "Projects")),
                (View::Board, it(I_BOARD, &pname.clone().unwrap_or_else(|| "Board".into()))),
                (View::Agents, it(I_AGENTS, "Agents")),
                (View::Settings, it(I_SETTINGS, "Settings")),
            ];
            for (v, label) in tabs {
                let active = self.view == v || (v == View::Board && self.view == View::Task);
                let shown = if narrow && !ic(I_BOARD).is_empty() { label.split("   ").next().unwrap_or(&label).to_string() } else { label.clone() };
                if tab(ui, &shown, active).on_hover_text(label.split("   ").last().unwrap_or("")).clicked() {
                    self.acts.push(Action::Go(if v == View::Board && self.project_id.is_none() { View::Projects } else { v }));
                }
                ui.add_space(if narrow { 4.0 } else { 8.0 });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if compact {
                    if link_btn(ui, ic(I_HELP)).on_hover_text("How AgentBoard works (?)").clicked() {
                        self.dialog = Some(Dialog::Help);
                    }
                    let reqs: usize = self.summaries.iter().map(|s| s.n_pending_requests).sum();
                    let live: usize = self.summaries.iter().map(|s| s.n_active_runs).sum();
                    if link_btn(ui, ic(I_REFRESH)).on_hover_text("Refresh (R)").clicked() {
                        self.acts.push(Action::Refresh);
                    }
                    if reqs > 0 { chip(ui, &format!("{}{}", ic(I_PLAY), reqs), AMBER()).on_hover_text("start requests waiting for you"); }
                    if live > 0 { chip(ui, &format!("{}{}", ic(I_AGENTS), live), GREEN()).on_hover_text("live / unclear agent runs"); }
                    return;
                }
                if link_btn(ui, ic(I_HELP)).on_hover_text("How AgentBoard works (?)").clicked() {
                    self.dialog = Some(Dialog::Help);
                }
                if link_btn(ui, &it(I_REFRESH, "Refresh")).on_hover_text("Reload and reconcile runs (R)").clicked() {
                    self.acts.push(Action::Refresh);
                }
                let unknown: usize = self.summaries.iter().map(|s| s.n_unknown_runs).sum();
                let active: usize = self.summaries.iter().map(|s| s.n_active_runs).sum::<usize>() - unknown;
                let reqs: usize = self.summaries.iter().map(|s| s.n_pending_requests).sum();
                if reqs > 0 {
                    chip(ui, &format!("{reqs} start request{} waiting", if reqs == 1 { "" } else { "s" }), AMBER());
                }
                if unknown > 0 {
                    chip(ui, &format!("{unknown} unknown"), PURPLE());
                }
                if active > 0 {
                    chip(ui, &format!("{active} agent{} live", if active == 1 { "" } else { "s" }), GREEN());
                }
            });
        });
    }

    // -------------------------------------------------------------- projects
    pub fn view_projects(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            page_header(ui, "Projects", "");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let b = primary(ui, &it(I_BOLT, "New project with orchestrator"));
                #[cfg(test)]
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("new_orchestrated_project"), b.rect));
                if b.clicked() {
                    self.dialog = Some(Dialog::NewOrchestratedProject { name: String::new() });
                }
            });
        });
        ui.add_space(4.0);
        if let Some(e) = &self.load_error {
            banner(ui, RED(), |ui| ui.label(format!("Could not read the board: {e}")));
        }
        if self.summaries.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No projects yet").size(22.0).color(CREAM()));
                ui.label(RichText::new("Tell the orchestrator your idea. It interviews you and plans the project with you, step by step.").color(MUTED()));
                ui.add_space(6.0);
                if primary(ui, &it(I_BOLT, "New project with orchestrator")).clicked() {
                    self.dialog = Some(Dialog::NewOrchestratedProject { name: String::new() });
                }
            });
            return;
        }
        egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).drag_to_scroll(false).auto_shrink([false, false]).show(ui, |ui| {
            // equal-width cards in rows (frames do not wrap on their own)
            let gap = 6.0_f32;
            let full = ui.available_width();
            let per = (((full + gap) / (270.0 + gap)).floor() as usize).max(1);
            let card_w = ((full - (per as f32 - 1.0) * gap) / per as f32 - 16.0).max(180.0);
            ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
            let all: Vec<usize> = (0..self.summaries.len()).collect();
            for row in all.chunks(per) {
                ui.horizontal_top(|ui| {
                for &i in row {
                    let s = &self.summaries[i];
                    let id = s.project.id.clone();
                    let (name, goal) = (s.project.name.clone(), s.project.goal.clone());
                    let n = (s.n_tasks, s.n_active_runs, s.n_review, s.n_blocked, s.n_open_decisions, s.n_pending_requests, s.n_unknown_runs);
                    let resp = card_frame().inner_margin(egui::Margin::same(8)).show(ui, |ui| ui.vertical(|ui| {
                        ui.style_mut().interaction.selectable_labels = false;
                        ui.set_width(card_w);
                        ui.horizontal(|ui| {
                            // the name gets the width the id leaves free and is cut with an ellipsis (no overlap)
                            let id_w = ui.fonts(|f| f.layout_no_wrap(id.clone(), egui::FontId::monospace(11.5), MUTED()).size().x);
                            let name_w = (ui.available_width() - id_w - 10.0).max(40.0);
                            ui.scope(|ui| {
                                ui.set_max_width(name_w);
                                ui.add(egui::Label::new(RichText::new(one_line(&name)).size(18.0).family(bold_family()).color(CREAM())).truncate()).on_hover_text(name.clone());
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| dim_id(ui, &id));
                        });
                        ui.label(RichText::new(if goal.trim().is_empty() { "No goal set yet".to_string() } else { clip(&one_line(&goal), 90) }).color(if goal.trim().is_empty() { MUTED() } else { GRAY() }));
                        ui.add_space(3.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 9.0;
                            stat(ui, n.0, "tasks", TEXT());
                            stat(ui, n.1, "live", GREEN());
                            stat(ui, n.2, "review", PURPLE());
                            stat(ui, n.3, "blocked", RED());
                        });
                        if n.4 + n.5 + n.6 > 0 {
                            ui.add_space(2.0);
                            ui.horizontal_wrapped(|ui| {
                                if n.5 > 0 { chip(ui, &format!("{} start request(s) waiting", n.5), AMBER()); }
                                if n.4 > 0 { chip(ui, &format!("{} decision(s) open", n.4), AMBER()); }
                                if n.6 > 0 { chip(ui, &format!("{} run(s) unknown", n.6), PURPLE()); }
                            });
                        }
                    }));
                    let r = ui.interact(resp.response.rect, egui::Id::new(("proj", &id)), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if r.hovered() {
                        ui.painter().rect_filled(resp.response.rect, egui::CornerRadius::ZERO, Color32::from_white_alpha(10));
                    }
                    if r.clicked() {
                        self.acts.push(Action::OpenProject(id));
                    }
                }
                });
            }
        });
    }

    // ----------------------------------------------------------------- board
    pub fn view_board(&mut self, ui: &mut egui::Ui) {
        let Some(pd) = self.pd.take() else {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No project selected").size(18.0));
                if primary(ui, "Choose a project").clicked() {
                    self.acts.push(Action::Go(View::Projects));
                }
            });
            return;
        };
        // One slim row: tabs on the left, project menu + new task on the right.
        // Name, id, goal, repos and architecture live in the Overview tab (name also in the top bar).
        let narrow = width_class(ui.ctx()) == Width::Narrow;
        ui.horizontal(|ui| {
            for (i, label) in [(0u8, it(I_BOARD, "Board")), (1u8, it(I_EYE, "Overview"))] {
                if tab(ui, &label, self.proj_tab == i).clicked() {
                    self.proj_tab = i;
                }
                ui.add_space(6.0);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary(ui, &it(I_PLUS, if narrow { "Task" } else { "New task" })).on_hover_text("New task (N)").clicked() {
                    self.dialog = Some(Dialog::NewTask { project: pd.project.id.clone(), f: TaskForm::default() });
                }
                self.project_menu(ui, &pd);
                let b = flat_btn(ui, &it(I_BOLT, "Orchestrator"), highlight_fill()).on_hover_text("Talk to this project's orchestrator in a terminal (resumable; it gets the current board state)");
                #[cfg(test)]
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("orchestrator_button"), b.rect));
                if b.clicked() {
                    self.acts.push(Action::OpenOrchestrator(pd.project.id.clone(), None));
                }
            });
        });
        ui.add_space(5.0);
        if self.proj_tab == 1 {
            self.view_overview(ui, &pd);
            self.pd = Some(pd);
            return;
        }
        self.board_attention(ui, &pd);
        let needs_you = |c: &TaskCard| -> u8 {
            match c.run.as_ref().map(|r| r.status) {
                Some(RunStatus::WaitingForUser) => 3,
                Some(RunStatus::Failed | RunStatus::Interrupted | RunStatus::Unknown) => 2,
                _ if c.attention.is_some() => 1,
                _ => 0,
            }
        };
        // Five lanes: Ideas, Ready, In progress, Review, Done. Blocked sits in "In progress" with a red flag.
        let lane_of = |s: TaskStatus| match s {
            TaskStatus::InProgress | TaskStatus::Blocked => TaskStatus::InProgress,
            other => other,
        };
        let mut cols: Vec<(TaskStatus, Vec<&TaskCard>)> = vec![];
        for lane in [TaskStatus::Backlog, TaskStatus::Ready, TaskStatus::InProgress, TaskStatus::Review, TaskStatus::Done] {
            let mut v: Vec<&TaskCard> = pd.cards.iter().filter(|c| lane_of(c.task.status) == lane).collect();
            // Ideas/Ready/Done keep the queue order; In progress/Review bubble what needs you.
            if matches!(lane, TaskStatus::InProgress | TaskStatus::Review) {
                v.sort_by_key(|c| std::cmp::Reverse((c.task.status == TaskStatus::Blocked) as u8 + needs_you(c)));
            }
            cols.push((lane, v));
        }
        self.handle_board_keys(&cols);
        let gap = 4.0_f32;
        if width_class(ui.ctx()) == Width::Narrow {
            if let Some(sel) = &self.sel_task {
                if let Some((s, _)) = cols.iter().find(|(_, cs)| cs.iter().any(|c| &c.task.id == sel)) {
                    self.board_lane = *s;
                }
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
                for (status, cards) in &cols {
                    let on = self.board_lane == *status;
                    let text = RichText::new(format!("{} {}", lane_label(*status), cards.len())).size(12.5).color(if on { BG() } else { task_color(*status) });
                    let b = egui::Button::new(text)
                        .fill(if on { task_color(*status) } else { LANE() })
                        .stroke(egui::Stroke::new(2.0_f32, if on { task_color(*status) } else { BORDER() }))
                        .corner_radius(egui::CornerRadius::ZERO);
                    if ui.add(b).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.board_lane = *status;
                    }
                }
            });
            ui.add_space(3.0);
            let lane = self.board_lane;
            let cards: Vec<&TaskCard> = cols.iter().find(|(s, _)| *s == lane).map(|(_, c)| c.clone()).unwrap_or_default();
            egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).drag_to_scroll(false).id_salt("lane_narrow").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = gap;
                let (lo, hi) = self.lane_pager(ui, lane, cards.len());
                if cards.is_empty() {
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| ui.label(dim(format!("No tasks in {}", lane.label()))));
                }
                let w = ui.available_width() - 2.0;
                self.lane_cards(ui, &cards[lo..hi], 1, w, gap, lo);
            });
            self.pd = Some(pd);
            return;
        }
        let avail = ui.available_width();
        let min_col = 235.0_f32;
        let wide = avail >= cols.len() as f32 * min_col + (cols.len() as f32 - 1.0) * gap + 4.0;
        let height = ui.available_height();
        if wide {
            // Columns side by side; the whole board scrolls as one (no per-column scrollbars).
            let col_w = ((avail - (cols.len() as f32 - 1.0) * gap - 4.0) / cols.len() as f32).clamp(min_col, 420.0);
            egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).drag_to_scroll(false).id_salt("board_all").auto_shrink([false, false]).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for (status, cards) in cols.iter() {
                        ui.allocate_ui_with_layout(egui::vec2(col_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                            ui.set_width(col_w);
                            egui::Frame::new().fill(LANE()).corner_radius(egui::CornerRadius::ZERO).inner_margin(egui::Margin::same(3)).show(ui, |ui| {
                                ui.set_width(col_w - 10.0);
                                ui.set_min_height((height - 12.0).max(0.0));
                                ui.spacing_mut().item_spacing.y = gap;
                                let (lo, hi) = self.lane_pager(ui, *status, cards.len());
                                if cards.is_empty() {
                                    ui.label(dim("No tasks"));
                                }
                                let w = ui.available_width();
                                self.lane_cards(ui, &cards[lo..hi], 1, w, gap, lo);
                            });
                        });
                    }
                });
            });
        } else {
            // Half-width tiles: lanes are stacked as rows, cards flow in a grid; one scroll for everything.
            let per_row = 3; // half width: rows of three, 9 cards (three rows) per page
            egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).drag_to_scroll(false).id_salt("board_rows").auto_shrink([false, false]).show(ui, |ui| {
                let full = ui.available_width();
                let card_w = ((full - 6.0) - (per_row as f32 - 1.0) * gap) / per_row as f32;
                ui.spacing_mut().item_spacing.y = 4.0;
                for (status, cards) in cols.iter() {
                    if cards.is_empty() {
                        // empty lanes shrink to one slim line
                        ui.horizontal(|ui| {
                            ui.add_space(4.0);
                            self.lane_header(ui, *status, 0);
                            ui.label(dim("no tasks"));
                        });
                        continue;
                    }
                    egui::Frame::new().fill(LANE()).corner_radius(egui::CornerRadius::ZERO).inner_margin(egui::Margin::same(3)).show(ui, |ui| {
                        ui.set_width(full - 6.0);
                        ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
                        let (lo, hi) = self.lane_pager(ui, *status, cards.len());
                        self.lane_cards(ui, &cards[lo..hi], per_row, card_w, gap, lo);
                    });
                }
            });
        }
        self.pd = Some(pd);
    }

    /// Cards in a grid of `per_row` columns, each `card_w` wide. The cards of one row all get the height
    /// of the tallest one (measured in the previous frame, see `card_ui`).
    fn lane_cards(&mut self, ui: &mut egui::Ui, cards: &[&TaskCard], per_row: usize, card_w: f32, gap: f32, rank_base: usize) {
        let mut idx = rank_base;
        for row in cards.chunks(per_row) {
            let target = row
                .iter()
                .map(|c| ui.ctx().data(|d| d.get_temp::<f32>(egui::Id::new(("card_natural_h", c.task.id.clone())))).unwrap_or(0.0))
                .fold(0.0_f32, f32::max);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for c in row {
                    idx += 1;
                    let rank = idx;
                    ui.vertical(|ui| {
                        ui.set_width(card_w);
                        self.card_ui(ui, c, rank, target);
                    });
                }
            });
        }
    }

    /// Lane header with the block pager (6 cards per page, arrows instead of a scroll area).
    /// Returns the range of cards to show.
    fn lane_pager(&mut self, ui: &mut egui::Ui, status: TaskStatus, n: usize) -> (usize, usize) {
        let pages = n.div_ceil(LANE_PAGE).max(1);
        let key = status.as_str();
        let page = (*self.lane_page.get(key).unwrap_or(&0)).min(pages - 1);
        let mut new_page = page;
        ui.horizontal(|ui| {
            self.lane_header(ui, status, n);
            if pages > 1 {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    no_select(ui, |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        let arrow = |ui: &mut egui::Ui, glyph: &'static str, fallback: &str, on: bool| {
                            let text = if ic(glyph).is_empty() { fallback.to_string() } else { ic(glyph).to_string() };
                            ui.add_enabled(on, egui::Button::new(RichText::new(text).size(13.0)).min_size(egui::vec2(20.0, 16.0)).fill(LANE())).on_hover_cursor(egui::CursorIcon::PointingHand)
                        };
                        if arrow(ui, I_NEXT, ">", page + 1 < pages).clicked() {
                            new_page = page + 1;
                        }
                        ui.label(dim(format!("{}-{} of {n}", page * LANE_PAGE + 1, ((page + 1) * LANE_PAGE).min(n))));
                        if arrow(ui, I_BACK, "<", page > 0).clicked() {
                            new_page = page - 1;
                        }
                    });
                });
            }
        });
        if new_page != page {
            self.lane_page.insert(key, new_page);
        }
        (page * LANE_PAGE, ((page + 1) * LANE_PAGE).min(n))
    }

    fn lane_header(&self, ui: &mut egui::Ui, status: TaskStatus, n: usize) {
        no_select(ui, |ui| ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            dot(ui, task_color(status));
            ui.label(RichText::new(lane_label(status)).family(bold_family()).size(13.5).color(CREAM()));
            ui.label(RichText::new(n.to_string()).color(MUTED()));
        }));
    }

    fn view_overview(&mut self, ui: &mut egui::Ui, pd: &ProjectData) {
        egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).drag_to_scroll(false).id_salt("overview").auto_shrink([false, false]).show(ui, |ui| {
            let wide = ui.available_width() > 820.0;
            let section = |ui: &mut egui::Ui, title: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
                panel_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    caption(ui, title);
                    add(ui);
                });
            };
            // counts
            panel_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    for (s, col) in [(TaskStatus::Backlog, MUTED()), (TaskStatus::Ready, BLUE()), (TaskStatus::InProgress, AMBER()), (TaskStatus::Review, PURPLE()), (TaskStatus::Blocked, RED()), (TaskStatus::Done, GREEN())] {
                        stat(ui, pd.cards.iter().filter(|c| c.task.status == s).count(), s.label(), col);
                    }
                });
                if pd.usage.runs > 0 {
                    let mut t = format!("Runs of this project (from the session logs): {}", agentboard_core::usage::tokens_text(&pd.usage.total));
                    if pd.usage.runs_with_unknown_usage > 0 {
                        t.push_str(&format!("; {} run(s) with unknown usage not included", pd.usage.runs_with_unknown_usage));
                    }
                    #[cfg(test)]
                    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("project_usage_text"), t.clone() + &pd.usage.cost.as_ref().map(|c| format!("\n{}", agentboard_core::usage::cost_text(c))).unwrap_or_default()));
                    ui.label(dim(t));
                    if let Some(c) = &pd.usage.cost {
                        ui.label(dim(agentboard_core::usage::cost_text(c)));
                    }
                }
            });
            ui.add_space(5.0);
            ui.columns(if wide { 2 } else { 1 }, |cols| {
                let (left, right) = if wide { let (a, b) = cols.split_at_mut(1); (&mut a[0], Some(&mut b[0])) } else { (&mut cols[0], None) };
                section(left, "Goal", &mut |ui| {
                    copyable(ui, if pd.project.goal.trim().is_empty() { "Not set. Use Project > Edit goal & architecture.".to_string() } else { pd.project.goal.clone() });
                });
                left.add_space(5.0);
                section(left, "Architecture", &mut |ui| {
                    copyable(ui, if pd.project.architecture.trim().is_empty() { "Not set.".to_string() } else { pd.project.architecture.clone() });
                });
                left.add_space(5.0);
                section(left, "Where the work happens", &mut |ui| {
                    if pd.repos.is_empty() && pd.folders.is_empty() {
                        ui.label(dim("No repository or folder registered. Tasks then use an empty private workspace."));
                    }
                    for r in &pd.repos {
                        let ok = std::path::Path::new(&r.path).exists();
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(it(I_BRANCH, &r.label)).color(CREAM()));
                            copyable(ui, mono(&r.path));
                            if let Some(b) = &r.default_base { chip(ui, &format!("base {b}"), GRAY()); }
                            if !ok { chip(ui, "missing on disk", RED()); }
                        });
                    }
                    for f in &pd.folders {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(it(I_FOLDER, "folder")).color(CREAM()));
                            copyable(ui, mono(&f.path));
                        });
                    }
                });
                let right = right.unwrap_or(left);
                if wide { right.add_space(0.0); } else { right.add_space(5.0); }
                section(right, "Decisions", &mut |ui| {
                    if pd.decisions.is_empty() {
                        ui.label(dim("No decisions recorded yet."));
                    }
                    for d in pd.decisions.iter().rev().take(8) {
                        ui.horizontal_wrapped(|ui| {
                            let (txt, col) = match d.status { DecisionStatus::Open => ("open", AMBER()), DecisionStatus::Decided => ("decided", GREEN()), DecisionStatus::Superseded => ("superseded", MUTED()) };
                            chip(ui, txt, col);
                            if let Some(from) = d.unseen_from() {
                                chip(ui, "new", BLUE()).on_hover_text(format!("new from {from}; shown until you have opened it"));
                            }
                            ui.label(RichText::new(clip(&one_line(&d.title), 70)).color(CREAM()));
                            if d.status == DecisionStatus::Open && ghost(ui, "Decide").clicked() {
                                self.dialog = Some(Dialog::Decide { id: d.id.clone(), title: d.title.clone(), outcome: String::new() });
                            }
                        });
                        if !d.outcome.is_empty() {
                            ui.label(dim(format!("   {}", clip(&one_line(&d.outcome), 110))));
                        }
                    }
                });
                right.add_space(5.0);
                section(right, "Agents", &mut |ui| {
                    let live: Vec<&Run> = pd.runs.iter().filter(|r| r.status.is_active()).collect();
                    if live.is_empty() {
                        ui.label(dim("No live agents."));
                    }
                    for r in live {
                        let title = pd.cards.iter().find(|c| c.task.id == r.task_id).map(|c| c.task.title.clone()).unwrap_or_default();
                        ui.horizontal_wrapped(|ui| {
                            dot(ui, run_color(r.status));
                            ui.label(RichText::new(run_label(r.status)).color(run_color(r.status)));
                            ui.label(RichText::new(clip(&one_line(&title), 40)).color(CREAM()));
                            if !r.caged { chip(ui, "UNCAGED", RED()); }
                            if link_btn(ui, &it(I_TERM, "Terminal")).clicked() {
                                self.acts.push(Action::OpenTerminal(r.id.clone()));
                            }
                        });
                    }
                });
                right.add_space(5.0);
                section(right, "Recent activity", &mut |ui| {
                    for e in &pd.events {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(mono(ago(&e.ts)));
                            ui.label(dim(&e.actor));
                            ui.label(RichText::new(clip(&one_line(&if e.message.is_empty() { e.kind.clone() } else { format!("{}: {}", e.kind, e.message) }), 90)).size(12.5));
                        });
                    }
                });
            });
        });
    }

    fn project_menu(&mut self, ui: &mut egui::Ui, pd: &ProjectData) {
        // no border; the fill stays the default one
        let wd = &mut ui.visuals_mut().widgets;
        for w in [&mut wd.inactive, &mut wd.hovered, &mut wd.active, &mut wd.open] {
            w.bg_stroke = egui::Stroke::NONE;
        }
        ui.menu_button(RichText::new(it(I_FOLDER, "Project")).color(TEXT()), |ui| {
                    if ui.button(it(I_EDIT, "Edit goal & architecture")).clicked() {
                        self.dialog = Some(Dialog::EditProject { id: pd.project.id.clone(), version: pd.project.version, name: pd.project.name.clone(), desc: pd.project.description.clone(), goal: pd.project.goal.clone(), arch: pd.project.architecture.clone() });
                        ui.close_menu();
                    }
                    if ui.button(it(I_REPO, "Register git repository")).clicked() {
                        self.dialog = Some(Dialog::RegisterRepo { project: pd.project.id.clone(), path: String::new(), label: String::new(), base: String::new() });
                        ui.close_menu();
                    }
                    if ui.button(it(I_FOLDER, "Register folder")).clicked() {
                        self.dialog = Some(Dialog::RegisterFolder { project: pd.project.id.clone(), path: String::new() });
                        ui.close_menu();
                    }
                    if ui.button(it(I_GAVEL, "Open a decision")).clicked() {
                        self.dialog = Some(Dialog::NewDecision { project: pd.project.id.clone(), task: None, title: String::new(), body: String::new() });
                        ui.close_menu();
                    }
                    ui.separator();
                    if ui.button(it(I_EXPORT, "Export JSON + Markdown")).clicked() {
                        self.acts.push(Action::ExportProject(pd.project.id.clone()));
                        ui.close_menu();
                    }
                });
    }

    /// "Since you last looked": the raw events after the moment the owner last opened this project, grouped by
    /// actor and kind. Facts only; nothing here asks for anything.
    fn board_feed(&mut self, ui: &mut egui::Ui, pd: &ProjectData) {
        if pd.changes.is_empty() {
            return;
        }
        let text = agentboard_core::visibility::render_changes(&self.board, &pd.changes);
        let header = egui::CollapsingHeader::new(RichText::new(format!("Since you last looked: {} changes", pd.changes.len())).color(MUTED()))
            .id_salt("feed")
            .show(ui, |ui| {
                egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                    for line in text.lines() {
                        ui.add(egui::Label::new(RichText::new(sanitize_display(line)).small().monospace()).selectable(true));
                    }
                });
            });
        #[cfg(test)]
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("feed_header"), header.header_response.rect));
        let _ = header;
    }

    fn board_attention(&mut self, ui: &mut egui::Ui, pd: &ProjectData) {
        if let Some(e) = &self.load_error {
            banner(ui, RED(), |ui| ui.label(format!("Could not read: {e}")));
        }
        self.board_feed(ui, pd);
        let n_items = pd.needs_you.len() + self.overlaps.len();
        if n_items == 0 {
            return;
        }
        {
            let conflicts = self.overlaps.iter().filter(|o| o.merge_check.as_ref().and_then(|m| m.clean) == Some(false)).count();
            let col = if conflicts > 0 { RED() } else { AMBER() };
            let mut toggle = false;
            banner(ui, col, |ui| {
                ui.label(RichText::new(it(I_WARN, "Needs you")).color(col).strong());
                for cat in ["start_request", "challenge_request", "question", "decision", "review", "run_problem", "message", "agent_new"] {
                    let n = pd.needs_you.iter().filter(|i| i.category == cat).count();
                    if n > 0 {
                        if let Some(first) = pd.needs_you.iter().find(|i| i.category == cat) {
                            chip(ui, &format!("{n} {}", first.category_label().to_lowercase()), AMBER());
                        }
                    }
                }
                if conflicts > 0 { chip(ui, &format!("{conflicts} merge conflict"), RED()); }
                let ov = self.overlaps.len() - conflicts;
                if ov > 0 { chip(ui, &format!("{ov} same-file"), ORANGE()); }
                if link_btn(ui, if self.attention_open { "Hide" } else { "Show" }).clicked() {
                    toggle = true;
                }
            });
            if toggle {
                self.attention_open = !self.attention_open;
            }
            if !self.attention_open {
                return;
            }
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            // the same items, order and one-line text as `agentboard needs-you` (derived from the database)
            for item in &pd.needs_you {
                banner(ui, AMBER(), |ui| {
                    ui.label(RichText::new(item.category_label()).color(AMBER()).strong());
                    ui.add(egui::Label::new(clip(&one_line(&item.line()[item.category_label().len() + 2..]), 150)).truncate()).on_hover_text(sanitize_display(&item.line()));
                    match item.category.as_str() {
                        "start_request" => {
                            if primary(ui, "Review & approve").clicked() {
                                if let Some(t) = &item.task_id {
                                    self.acts.push(Action::PrepareStart { task_id: t.clone(), request: Some(item.ref_id.clone()) });
                                }
                            }
                            if link_btn(ui, "Reject").clicked() {
                                self.acts.push(Action::RejectRequest(item.ref_id.clone()));
                            }
                        }
                        "challenge_request" => {
                            if ghost(ui, "Open Agents").clicked() {
                                self.acts.push(Action::Go(View::Agents));
                            }
                        }
                        "agent_new" => {
                            let r = ghost(ui, "Mark all seen");
                            #[cfg(test)]
                            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("mark_all_seen", item.project_id.clone())), r.rect));
                            if r.clicked() {
                                self.acts.push(Action::MarkAllSeen(item.project_id.clone()));
                            }
                        }
                        "decision" => {
                            if ghost(ui, "Decide").clicked() {
                                self.dialog = Some(Dialog::Decide { id: item.ref_id.clone(), title: item.title.clone(), outcome: String::new() });
                            }
                        }
                        _ => {
                            if let Some(t) = &item.task_id {
                                if ghost(ui, "Open task").clicked() {
                                    self.acts.push(Action::OpenTask(t.clone()));
                                }
                            }
                        }
                    }
                    #[cfg(test)]
                    {
                        let r = ui.min_rect();
                        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("needs_item", item.ref_id.clone())), r));
                    }
                });
            }
            let more = self.overlaps.len().saturating_sub(2);
            for o in self.overlaps.iter().take(2) {
                let conflict = o.merge_check.as_ref().and_then(|m| m.clean) == Some(false);
                let col = if conflict { RED() } else { ORANGE() };
                let title = |id: &str| pd.cards.iter().find(|c| c.task.id == id).map(|c| clip(&one_line(&c.task.title), 28)).unwrap_or_else(|| id.to_string());
                banner(ui, col, |ui| {
                    ui.label(RichText::new(it(I_BRANCH, if conflict { "Merge conflict" } else { "Same file" })).color(col).strong());
                    ui.label(format!("\"{}\" and \"{}\" both change {}", title(&o.task_a), title(&o.task_b), o.files.iter().take(2).cloned().collect::<Vec<_>>().join(", ")));
                    ui.label(dim(if conflict { "git says these will conflict when merged" } else { "may conflict when you merge both" }));
                });
            }
            if more > 0 {
                ui.label(dim(format!("+ {more} more")));
            }
        });
    }

    fn handle_board_keys(&mut self, cols: &[(TaskStatus, Vec<&TaskCard>)]) {
        if self.ctx.wants_keyboard_input() || self.dialog.is_some() {
            return;
        }
        let (left, right, up, down, enter, alt) = self.ctx.input(|i| {
            (i.key_pressed(egui::Key::ArrowLeft), i.key_pressed(egui::Key::ArrowRight), i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::Enter), i.modifiers.alt)
        });
        let pos = |id: &Option<String>| -> Option<(usize, usize)> {
            let id = id.as_ref()?;
            for (ci, (_, cs)) in cols.iter().enumerate() {
                if let Some(ri) = cs.iter().position(|c| &c.task.id == id) {
                    return Some((ci, ri));
                }
            }
            None
        };
        let cur = pos(&self.sel_task);
        if alt && (left || right) {
            if let Some((ci, ri)) = cur {
                let c = cols[ci].1[ri];
                let mv = moves(c.task.status);
                let want = if right { mv.iter().find(|(_, s)| *s != TaskStatus::InProgress || c.task.status != TaskStatus::Review) } else { mv.iter().find(|(l, _)| l.starts_with("Back")) };
                if let Some((_, to)) = want {
                    self.card_move(&c.task.id, *to);
                }
            }
            return;
        }
        let first = || cols.iter().enumerate().find(|(_, (_, c))| !c.is_empty()).map(|(ci, _)| (ci, 0usize));
        let next = match (cur, left, right, up, down) {
            (None, true, _, _, _) | (None, _, true, _, _) | (None, _, _, true, _) | (None, _, _, _, true) => first(),
            (Some((ci, ri)), true, _, _, _) => (0..ci).rev().find(|k| !cols[*k].1.is_empty()).map(|k| (k, ri.min(cols[k].1.len() - 1))),
            (Some((ci, ri)), _, true, _, _) => (ci + 1..cols.len()).find(|k| !cols[*k].1.is_empty()).map(|k| (k, ri.min(cols[k].1.len() - 1))),
            (Some((ci, ri)), _, _, true, _) => Some((ci, ri.saturating_sub(1))),
            (Some((ci, ri)), _, _, _, true) => Some((ci, (ri + 1).min(cols[ci].1.len().saturating_sub(1)))),
            _ => None,
        };
        if let Some((ci, ri)) = next {
            if let Some(c) = cols[ci].1.get(ri) {
                self.sel_task = Some(c.task.id.clone());
                self.lane_page.insert(cols[ci].0.as_str(), ri / LANE_PAGE);
            }
        }
        if enter && cur.is_some() {
            if let Some(id) = self.sel_task.clone() {
                self.acts.push(Action::OpenTask(id));
            }
        }
    }

    pub fn card_move(&mut self, id: &str, to: TaskStatus) {
        match to {
            TaskStatus::Done => self.acts.push(Action::PrepareApprove(id.to_string())),
            TaskStatus::Blocked => self.dialog = Some(Dialog::Block { task_id: id.to_string(), reason: String::new() }),
            TaskStatus::Review => self.acts.push(Action::RequestReview(id.to_string())),
            _ => self.acts.push(Action::MoveTask { id: id.to_string(), to }),
        }
    }

    /// `row_h`: natural content height of the tallest card of this row (0 = unknown); a shorter card pads
    /// itself above its button row so that the buttons sit at the bottom and all cards of the row are equally tall.
    fn card_ui(&mut self, ui: &mut egui::Ui, c: &TaskCard, rank: usize, row_h: f32) {
        let t = &c.task;
        let selected = self.sel_task.as_deref() == Some(&t.id);
        let idle_queue = matches!(t.status, TaskStatus::Backlog | TaskStatus::Ready);
        // idle queue cards: lighter background instead of a bar; selection = lighter still (no outline)
        let frame = card_frame().fill(if selected { mix(CARD_HOVER(), TEXT(), 0.14) } else if idle_queue { CARD_QUEUE() } else { CARD() });
        // left bar = the most important signal on the card (none for plain idle queue cards)
        let accent = match (&c.run, t.status) {
            (_, TaskStatus::Blocked) => Some(RED()),
            (Some(r), _) if r.status.is_active() || matches!(r.status, RunStatus::Failed | RunStatus::Interrupted) => Some(run_color(r.status)),
            _ if c.report_state == ReportState::Missing => Some(RED()),
            _ if idle_queue => None,
            _ => Some(task_color(t.status)),
        };
        let resp = frame.show(ui, |ui| {
            ui.style_mut().interaction.selectable_labels = false; // chrome on cards is clickable; real content opts in below
            ui.spacing_mut().item_spacing = egui::vec2(3.0, 1.0);
            ui.set_width(ui.available_width());
            let top = ui.cursor().top();
            // row 1: type + flags + age
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if matches!(t.status, TaskStatus::Backlog | TaskStatus::Ready) {
                    ui.label(RichText::new(format!("#{rank}")).size(10.5).family(bold_family()).color(ACCENT())).on_hover_text("place in the queue of this lane (first = next up)");
                }
                ui.label(mono(t.task_type.as_str().to_uppercase()).size(10.5));
                if t.status == TaskStatus::Blocked {
                    chip(ui, "BLOCKED", RED());
                }
                if !c.blocked_dependencies.is_empty() {
                    chip(ui, &it(I_LINK, &format!("waits for {}", c.blocked_dependencies.len())), AMBER());
                }
                if let Some(from) = t.unseen_from() {
                    let r = chip(ui, "new", BLUE()).on_hover_text(format!("new from {from}: created or changed by {from} since you last opened it; opening the task clears this"));
                    #[cfg(test)]
                    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("new_chip", t.id.clone())), r.rect));
                    let _ = r;
                }
                if c.open_decisions > 0 {
                    // same chip as "waits for"; the open question(s) show on hover
                    let tip = if c.decision_titles.is_empty() { "open decision".to_string() } else { c.decision_titles.join("\n") };
                    chip(ui, &it(I_GAVEL, "decision"), AMBER()).on_hover_text(tip);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(dim(ago(&t.status_changed_at))).on_hover_text("time of the last recorded status change");
                });
            });
            // title: real content, selectable; click selects the card, double-click opens it
            ui.add(egui::Label::new(RichText::new(one_line(&t.title)).size(14.5).color(CREAM())).selectable(true));
            // agent / run line: technical status + cage + report
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 1.0);
                match &c.run {
                    Some(r) => {
                        dot(ui, run_color(r.status));
                        ui.label(RichText::new(format!("{}: {}", r.harness.label(), run_label(r.status))).size(12.5).color(run_color(r.status)));
                        // caged is the normal case and not shown; only an UNCAGED run is marked
                        if !r.caged {
                            chip(ui, &it(I_UNLOCK, "UNCAGED"), RED()).on_hover_text(format!("UNCAGED run: {} is not isolated", r.harness.label()));
                        }
                    }
                    None => {
                        ui.label(RichText::new(it(I_USER, "no agent")).size(12.5).color(MUTED()));
                    }
                }
                if c.run.is_some() || c.report_state != ReportState::None {
                    ui.label(RichText::new(match c.report_state {
                        ReportState::FinalReceived => it(I_FILE, "report sent"),
                        ReportState::Missing => it(I_WARN, "no report"),
                        ReportState::Rejected => it(I_WARN, "report invalid"),
                        ReportState::Pending => it(I_CLOCK, "no report yet"),
                        ReportState::None => String::new(),
                    }).size(12.0).color(report_color(c.report_state)));
                }
            });
            // what needs attention: one line, full text on hover and selectable
            let one = |ui: &mut egui::Ui, text: String, col: egui::Color32| {
                ui.add(egui::Label::new(RichText::new(text.clone()).size(12.5).color(col)).truncate().selectable(true)).on_hover_text(text);
            };
            if t.status == TaskStatus::Blocked && !t.blocked_reason.is_empty() {
                one(ui, it(I_BAN, &one_line(&t.blocked_reason)), RED());
            } else if let Some(a) = &c.attention {
                one(ui, it(I_WARN, &one_line(a)), AMBER());
            }
            if t.status == TaskStatus::Review && !c.issues.is_empty() {
                one(ui, format!("{} open evidence issue(s)", c.issues.len()), AMBER());
            }
            // Fill up to the height of the row's tallest card, so the button row sits at the card's bottom.
            let ctx = ui.ctx().clone();
            let row_key = egui::Id::new(("card_buttons_h", t.id.clone()));
            let buttons_h = ctx.data(|d| d.get_temp::<f32>(row_key)).unwrap_or(0.0);
            let used = ui.cursor().top() - top;
            let spacing_y = ui.spacing().item_spacing.y;
            let want = row_h - used - buttons_h;
            let pad = if buttons_h > 0.0 && want > spacing_y + 0.5 { want - spacing_y } else { 0.0 };
            if pad > 0.0 {
                ui.add_space(pad);
            }
            // actions: contextual ones inline, moves in a menu
            let row = ui.horizontal(|ui| {
                // text-style buttons: no border or fill, flush with the card text
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.spacing_mut().button_padding = egui::vec2(0.0, 1.0);
                let wd = &mut ui.visuals_mut().widgets;
                for w in [&mut wd.inactive, &mut wd.open] {
                    w.bg_stroke = egui::Stroke::NONE;
                    w.weak_bg_fill = Color32::TRANSPARENT;
                    w.bg_fill = Color32::TRANSPARENT;
                }
                let active = c.run.as_ref().map(|r| r.status.is_active()).unwrap_or(false);
                if t.status == TaskStatus::Backlog {
                    let label = if ui.available_width() >= 290.0 { "Discuss with orchestrator" } else { "Discuss" };
                    if link_btn(ui, &it(I_BOLT, label)).on_hover_text("Open this project's orchestrator and name this task, so it starts with it").clicked() {
                        self.acts.push(Action::OpenOrchestrator(t.project_id.clone(), Some(t.id.clone())));
                    }
                }
                if matches!(t.status, TaskStatus::Ready | TaskStatus::InProgress) && !active {
                    match c.run.as_ref().filter(|r| !r.status.is_active()) {
                        // the latest run ended: continuing it is the main action, a fresh conversation the smaller one
                        Some(r) => {
                            self.resume_button(ui, r, false);
                            if link_btn(ui, &it(I_PLUS, "New run")).on_hover_text("A fresh conversation in a new workspace: preview the start and permissions, then start").clicked() {
                                self.acts.push(Action::QuickStart(t.id.clone()));
                            }
                        }
                        None => {
                            if link_btn(ui, &it(I_PLAY, "Start")).on_hover_text("Preview the start and permissions, then start").clicked() {
                                self.acts.push(Action::QuickStart(t.id.clone()));
                            }
                        }
                    }
                }
                if let Some(r) = &c.run {
                    if r.status.is_active() && link_btn(ui, &it(I_TERM, "Terminal")).clicked() {
                        self.acts.push(Action::OpenTerminal(r.id.clone()));
                    }
                }
                let mv = moves(t.status);
                let queued = matches!(t.status, TaskStatus::Backlog | TaskStatus::Ready);
                if !mv.is_empty() || queued {
                    ui.menu_button(RichText::new(it(I_NEXT, "Move")).size(12.5).color(GRAY()), |ui| {
                        for (label, to) in mv {
                            if ui.button(label).clicked() {
                                self.card_move(&t.id, to);
                                ui.close_menu();
                            }
                        }
                        if queued {
                            ui.separator();
                            for (label, q) in [("To front (next up)", QueueMove::Front), ("Earlier", QueueMove::Up), ("Later", QueueMove::Down), ("To back", QueueMove::Back)] {
                                if ui.button(label).clicked() {
                                    self.acts.push(Action::ReorderTask { id: t.id.clone(), mv: q });
                                    ui.close_menu();
                                }
                            }
                        }
                    });
                }
            });
            let natural = (ui.min_rect().bottom() - top) - if pad > 0.0 { pad + spacing_y } else { 0.0 };
            let nat_key = egui::Id::new(("card_natural_h", t.id.clone()));
            let (old_nat, old_btn) = (ctx.data(|d| d.get_temp::<f32>(nat_key)).unwrap_or(0.0), buttons_h);
            ctx.data_mut(|d| {
                d.insert_temp(nat_key, natural);
                d.insert_temp(row_key, row.response.rect.height());
            });
            if (old_nat - natural).abs() > 0.5 || (old_btn - row.response.rect.height()).abs() > 0.5 {
                ctx.request_repaint();
            }
            #[cfg(test)]
            ctx.data_mut(|d| d.insert_temp(egui::Id::new(("card_buttons_rect", t.id.clone())), row.response.rect));
            ui.rect_contains_pointer(row.response.rect)
        });
        #[cfg(test)]
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("card_rect", t.id.clone())), resp.response.rect));
        // the whole card is the click target: click selects, double-click opens (buttons keep their own clicks)
        if !resp.inner && ui.rect_contains_pointer(resp.response.rect) {
            if ui.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary)) {
                self.acts.push(Action::OpenTask(t.id.clone()));
            } else if ui.input(|i| i.pointer.primary_clicked()) {
                self.sel_task = Some(t.id.clone());
            }
        }
        if let Some(a) = accent {
            accent_bar(ui, resp.response.rect, a);
        }
    }

    // ---------------------------------------------------------------- agents
    pub fn view_agents(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            page_header(ui, "Agents", "");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.checkbox(&mut self.show_done, "Show ended runs");
            });
        });
        ui.label(dim("One entry per agent session. Closing its terminal window ends an idle agent; a working one keeps running. Stop by hand: \"...\" > Stop run."));
        ui.add_space(3.0);
        self.usage_header(ui);
        ui.add_space(3.0);
        let runs = self.board.list_runs(None, false).unwrap_or_default();
        let reqs = self.board.list_start_requests(None, true).unwrap_or_default();
        egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).drag_to_scroll(false).auto_shrink([false, false]).show(ui, |ui| {
            if reqs.len() > 1 {
                ui.horizontal(|ui| {
                    ui.label(dim("Tick several start requests to start them together (one combined preview, one click)."));
                    if !self.batch_sel.is_empty() {
                        let b = primary(ui, &format!("Review & start {} together", self.batch_sel.len()));
                        #[cfg(test)]
                        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("batch_start_button"), b.rect));
                        if b.clicked() {
                            self.acts.push(Action::PrepareBatch);
                        }
                    }
                });
            }
            self.batch_sel.retain(|id| reqs.iter().any(|r| &r.id == id));
            for r in &reqs {
                let title = self.board.get_task(&r.task_id).map(|t| t.title).unwrap_or_default();
                banner(ui, AMBER(), |ui| {
                    if reqs.len() > 1 {
                        let mut on = self.batch_sel.contains(&r.id);
                        let c = ui.checkbox(&mut on, "");
                        #[cfg(test)]
                        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("batch_check", r.id.clone())), c.rect));
                        if c.changed() {
                            if on { self.batch_sel.insert(r.id.clone()); } else { self.batch_sel.remove(&r.id); }
                        }
                    }
                    ui.label(RichText::new(it(I_PLAY, "Start request")).color(AMBER()).strong());
                    ui.label(format!("{} wants to start \"{}\"", r.requested_by, clip(&one_line(&title), 50)));
                    if primary(ui, "Review & approve").clicked() {
                        self.acts.push(Action::PrepareStart { task_id: r.task_id.clone(), request: Some(r.id.clone()) });
                    }
                    if link_btn(ui, "Reject").clicked() {
                        self.acts.push(Action::RejectRequest(r.id.clone()));
                    }
                });
            }
            // orchestrator and Challenge sessions
            let adv = self.board.list_advisory(None, None).unwrap_or_default();
            for c in adv.iter().filter(|a| a.status == AdvisoryStatus::Requested) {
                banner(ui, AMBER(), |ui| {
                    ui.label(RichText::new(it(I_BOLT, "Challenge request")).color(AMBER()).strong());
                    ui.label(format!("{} asks to challenge: \"{}\"", c.requested_by.clone().unwrap_or_default(), clip(&one_line(&c.claim), 70)));
                    if primary(ui, "Review & start").clicked() {
                        self.acts.push(Action::PrepareChallengeStart(c.id.clone()));
                    }
                    if link_btn(ui, "Reject").clicked() {
                        self.acts.push(Action::RejectChallenge(c.id.clone()));
                    }
                });
            }
            // ended sessions whose tmux window is still there (a leftover): always shown, with Close
            let leftover: Vec<String> = if adv.iter().any(|a| !a.status.is_active() && !matches!(a.status, AdvisoryStatus::Requested | AdvisoryStatus::Rejected)) { agentboard_core::tmux::list_sessions(&self.cfg) } else { vec![] };
            let sessions: Vec<&AdvisoryRun> = adv.iter().filter(|a| !matches!(a.status, AdvisoryStatus::Requested | AdvisoryStatus::Rejected) && (a.status.is_active() || self.show_done || leftover.contains(&a.tmux_session))).collect();
            if !sessions.is_empty() {
                caption(ui, &format!("Orchestrator, Challenge and chat sessions  ({})", sessions.len()));
                for a in sessions.iter().rev() {
                    let proj = self.board.get_project(&a.project_id).map(|p| p.name).unwrap_or_default();
                    card_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            chip(ui, a.kind.as_str(), PURPLE());
                            let col = if a.status.is_active() { GREEN() } else { MUTED() };
                            ui.label(RichText::new(a.status.as_str().replace('_', " ")).color(col));
                            ui.label(RichText::new(one_line(&proj)).color(CREAM()));
                            copyable(ui, mono(&a.id));
                            ui.label(dim(format!("started {}  |  last activity {}", a.started_at.as_deref().map(ago).unwrap_or_else(|| "-".into()), a.last_event_at.as_deref().map(ago).unwrap_or_else(|| "none".into()))));
                            if a.status.is_active() && primary(ui, &it(I_TERM, "Terminal")).clicked() {
                                self.acts.push(Action::OpenAdvisoryTerminal(a.id.clone()));
                            }
                            if !a.status.is_active() {
                                if a.kind == AdvisoryKind::Challenge {
                                    self.chat_button(ui, agentboard_core::chat::ChatSource::Challenge(a.id.clone()));
                                }
                                let tr = link_btn(ui, "Transcript").on_hover_text("The conversation of this session, read from disk (no model, no cage)");
                                #[cfg(test)]
                                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("adv_transcript", a.id.clone())), tr.rect));
                                if tr.clicked() {
                                    self.acts.push(Action::ShowTranscript(TranscriptTarget::Advisory(a.id.clone())));
                                }
                                if leftover.contains(&a.tmux_session) {
                                    let cl = link_btn(ui, &it(I_CROSS, "Close")).on_hover_text("This ended session left a tmux window behind: remove it (the conversation stays on disk)");
                                    #[cfg(test)]
                                    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("adv_close", a.id.clone())), cl.rect));
                                    if cl.clicked() {
                                        self.acts.push(Action::CloseAdvisory(a.id.clone()));
                                    }
                                }
                            }
                        });
                        if a.kind == AdvisoryKind::Chat {
                            ui.label(dim(format!("continues {}  |  workspace: {}", a.source_run_id.clone().or(a.source_advisory_id.clone()).unwrap_or_default(), if a.workspace.is_empty() { "none".to_string() } else { a.workspace.clone() })));
                        }
                        if !a.claim.is_empty() {
                            ui.label(dim(format!("claim: {}", clip(&one_line(&a.claim), 140))));
                        }
                    });
                }
            }
            if runs.is_empty() {
                ui.add_space(16.0);
                ui.vertical_centered(|ui| ui.label(dim("No runs yet. Start one from a task card.")));
            }
            let show_done = self.show_done;
            let (live, ended): (Vec<&Run>, Vec<&Run>) = runs.iter().partition(|r| r.status.is_active());
            if !live.is_empty() {
                caption(ui, &format!("Open agent sessions  ({})", live.len()));
                for r in live {
                    self.run_row(ui, r);
                }
            }
            if show_done && !ended.is_empty() {
                caption(ui, &format!("Ended  ({})", ended.len()));
                for r in ended {
                    self.run_row(ui, r);
                }
            }
        });
    }

    /// Provider windows (5 hours / 7 days) as `omp usage` reports them. Display only: nothing here
    /// limits or warns. Fetched in the background and cached about a minute; always shows its age,
    /// and `unknown` with the reason when there is no answer.
    fn usage_header(&mut self, ui: &mut egui::Ui) {
        let (u, loading) = agentboard_core::usage::provider_usage_cached(&self.board.cfg);
        if loading {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
        }
        let lines: Vec<String> = match &u {
            Some(u) => agentboard_core::usage::provider_lines(u),
            None => vec!["provider windows: loading ...".into()],
        };
        #[cfg(test)]
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("usage_header_text"), lines.join("\n")));
        panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            caption(ui, "Model capacity (display only)");
            for (i, l) in lines.iter().enumerate() {
                let known = u.as_ref().map(|u| u.unknown.is_none()).unwrap_or(false);
                if l.contains("unknown") && !known {
                    ui.label(RichText::new(l).color(AMBER()));
                } else if i + 1 == lines.len() && known {
                    ui.label(dim(l));
                } else {
                    ui.label(RichText::new(l).color(CREAM()));
                }
            }
        });
    }

    fn run_row(&mut self, ui: &mut egui::Ui, r: &Run) {
        let narrow = width_class(ui.ctx()) == Width::Narrow;
        let task = self.board.get_task(&r.task_id).ok();
        let proj = self.board.get_project(&r.project_id).map(|p| p.name).unwrap_or_default();
        let resp = card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(task.as_ref().map(|t| one_line(&t.title)).unwrap_or_default()).size(15.0).color(CREAM()));
                        ui.label(dim(format!("in {}", clip(&one_line(&proj), 30))));
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        dot(ui, run_color(r.status));
                        ui.label(RichText::new(run_label(r.status)).color(run_color(r.status)));
                        ui.label(dim("|"));
                        if r.caged {
                            ui.label(RichText::new(it(I_LOCK, "caged")).color(GRAY()).size(12.5));
                        } else {
                            ui.label(RichText::new(it(I_UNLOCK, "UNCAGED")).color(RED()).size(12.5));
                        }
                        if r.permissions["network"] == serde_json::json!(true) {
                            ui.label(RichText::new(it(I_NET, "network")).color(GRAY()).size(12.5));
                        }
                        ui.label(dim("|"));
                        copyable(ui, mono(&r.id));
                        ui.label(dim(r.model.clone().unwrap_or_else(|| "default model".into())));
                    });
                    ui.label(dim(format!(
                        "started {}  |  last activity {}{}",
                        r.started_at.as_deref().map(ago).unwrap_or_else(|| "-".into()),
                        r.last_event_at.as_deref().map(ago).unwrap_or_else(|| "none".into()),
                        r.exit_code.map(|c| format!("  |  exit code {c}")).unwrap_or_default(),
                    )));
                    if !r.status_note.is_empty() {
                        ui.label(RichText::new(clip(&one_line(&legacy_note(&r.status_note)), 150)).size(12.5).color(if r.status.is_active() { GRAY() } else { MUTED() }));
                    }
                });
                if narrow {
                    return;
                }
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if r.status.is_active() {
                        if primary(ui, &it(I_TERM, "Terminal")).on_hover_text("Focus the open window or open a new one attached to the run").clicked() {
                            self.acts.push(Action::OpenTerminal(r.id.clone()));
                        }
                    } else {
                        self.ended_run_buttons(ui, r);
                    }
                    if ghost(ui, "Task").clicked() {
                        self.acts.push(Action::OpenTask(r.task_id.clone()));
                    }
                    ui.menu_button(RichText::new("...").color(GRAY()), |ui| {
                        self.run_controls(ui, r);
                    });
                });
            });
            if narrow {
                ui.horizontal_wrapped(|ui| {
                    if r.status.is_active() {
                        if primary(ui, &it(I_TERM, "Terminal")).clicked() {
                            self.acts.push(Action::OpenTerminal(r.id.clone()));
                        }
                    } else {
                        self.ended_run_buttons(ui, r);
                    }
                    if ghost(ui, "Task").clicked() {
                        self.acts.push(Action::OpenTask(r.task_id.clone()));
                    }
                    ui.menu_button(RichText::new("...").color(GRAY()), |ui| self.run_controls(ui, r));
                });
            }
            self.permissions_ui(ui, r);
        });
        accent_bar(ui, resp.response.rect, run_color(r.status));
        ui.add_space(3.0);
    }

    /// "Resume" for the ended run `r` of a task: continue its conversation and workspace as a new run. Drawn
    /// disabled, with the reason on hover, when that is impossible (the owner then has "New run").
    /// `big`: the task view's primary button, else the text-style button of a card.
    pub fn resume_button(&mut self, ui: &mut egui::Ui, r: &Run, big: bool) {
        use agentboard_core::resume::ResumeAvailability;
        #[cfg(test)]
        let key = r.task_id.clone();
        let tip = "Continue the same conversation in the same workspace as a new run of this task. Nothing is sent to the agent when it opens; it waits for you";
        match self.board.resume_availability(&r.id) {
            Ok(ResumeAvailability::Open) => {
                let b = if big {
                    primary(ui, &it(I_PLAY, "Resume")).on_hover_text(tip)
                } else {
                    ui.add(egui::Button::new(RichText::new(it(I_PLAY, "Resume")).size(12.5).strong().color(ACCENT())).fill(egui::Color32::TRANSPARENT).stroke(egui::Stroke::NONE).small())
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(tip)
                };
                #[cfg(test)]
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("resume", key.clone())), b.rect));
                if b.clicked() {
                    self.acts.push(Action::PrepareResume(r.id.clone()));
                }
            }
            Ok(ResumeAvailability::Disabled(why)) => {
                let b = ui.add_enabled(false, egui::Button::new(RichText::new(it(I_PLAY, "Resume")).size(if big { 14.0 } else { 12.5 })).fill(egui::Color32::TRANSPARENT).stroke(egui::Stroke::NONE).small()).on_disabled_hover_text(format!("Cannot resume: {why}"));
                #[cfg(test)]
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("resume_disabled", key.clone())), b.rect));
                let _ = b;
            }
            Err(_) => {}
        }
    }

    /// "Open chat" (or a disabled one with its reason) for an ended run or Challenge.
    pub fn chat_button(&mut self, ui: &mut egui::Ui, source: agentboard_core::chat::ChatSource) {
        use agentboard_core::chat::ChatAvailability;
        #[cfg(test)]
        let key = source.id().to_string();
        let av = self.board.chat_availability(&source);
        match av {
            Ok(ChatAvailability::Open) | Ok(ChatAvailability::Live(_)) => {
                let live = matches!(av, Ok(ChatAvailability::Live(_)));
                let b = link_btn(ui, &it(I_BOLT, if live { "Chat (open)" } else { "Open chat" })).on_hover_text("Continue the old conversation in a new cage. Nothing is sent when it opens; it waits for you");
                #[cfg(test)]
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("open_chat", key.clone())), b.rect));
                if b.clicked() {
                    self.acts.push(Action::OpenChat(source));
                }
            }
            Ok(ChatAvailability::Disabled(why)) => {
                let b = ui.add_enabled(false, egui::Button::new(RichText::new(it(I_BOLT, "Open chat")).size(12.5)).fill(egui::Color32::TRANSPARENT).stroke(egui::Stroke::NONE).small()).on_disabled_hover_text(why.clone());
                #[cfg(test)]
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("open_chat_disabled", key.clone())), b.rect));
                let _ = b;
            }
            Err(_) => {}
        }
    }

    /// Buttons of an ended run: Open chat and Transcript.
    pub fn ended_run_buttons(&mut self, ui: &mut egui::Ui, r: &Run) {
        self.chat_button(ui, agentboard_core::chat::ChatSource::Run(r.id.clone()));
        let tr = link_btn(ui, &it(I_FILE, "Transcript")).on_hover_text("The conversation of this run, read from disk (no model, no cage)");
        #[cfg(test)]
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("run_transcript", r.id.clone())), tr.rect));
        if tr.clicked() {
            self.acts.push(Action::ShowTranscript(TranscriptTarget::Run(r.id.clone())));
        }
    }

    pub fn run_controls(&mut self, ui: &mut egui::Ui, r: &Run) {
        if r.status.is_active() {
            if ui.button(it(I_STOP, "Stop run")).on_hover_text("Ask the runner to stop the agent (signal only after verifying the process identity)").clicked() {
                self.acts.push(Action::StopRun(r.id.clone()));
                ui.close_menu();
            }
            if ui.button(it(I_FLAG, "Mark as interrupted / unknown...")).clicked() {
                self.dialog = Some(Dialog::MarkRun { run_id: r.id.clone(), status: RunStatus::Interrupted, reason: String::new(), force: false });
                ui.close_menu();
            }
        } else if ui.button(it(I_CROSS, "Close tmux window")).on_hover_text("Kills the finished tmux session; the session log stays in the run directory").clicked() {
            self.acts.push(Action::CloseSession(r.id.clone()));
            ui.close_menu();
        }
        if ui.button(it(I_COPY, "Copy attach command")).clicked() {
            self.acts.push(Action::CopyAttach(r.id.clone()));
            ui.close_menu();
        }
    }

    pub fn permissions_ui(&mut self, ui: &mut egui::Ui, r: &Run) {
        let plan: Option<agentboard_core::cage::CagePlan> = serde_json::from_value(r.permissions.clone()).ok();
        egui::CollapsingHeader::new(RichText::new(it(I_LOCK, "Permissions")).size(12.5).color(MUTED())).id_salt(("perm", &r.id)).show(ui, |ui| {
            let Some(p) = plan else {
                ui.label("permissions not recorded");
                return;
            };
            egui::Grid::new(("permgrid", &r.id)).num_columns(2).spacing([10.0, 2.0]).show(ui, |ui| {
                let row = |ui: &mut egui::Ui, k: &str, v: String, col: egui::Color32| {
                    ui.label(dim(k));
                    ui.label(RichText::new(v).color(col).size(12.5));
                    ui.end_row();
                };
                row(ui, "Cage", if p.caged { "active (bubblewrap)".into() } else { "NONE - started uncaged".into() }, if p.caged { GREEN() } else { RED() });
                row(ui, "Network", if p.network { "yes - readable data could leave the cage".into() } else { "no".into() }, if p.network { AMBER() } else { GRAY() });
                row(ui, "Workspace", p.workdir.clone(), TEXT());
                row(ui, "Git metadata", p.git_metadata.clone(), GRAY());
                row(ui, "Devices", p.devices.clone(), GRAY());
                row(ui, "Processes", p.processes.clone(), GRAY());
                row(ui, "Needs you", p.needs_user_approval.join(", "), GRAY());
            });
            for w in &p.warnings {
                ui.label(RichText::new(it(I_WARN, w)).size(12.5).color(AMBER()));
            }
            if !p.mounts.is_empty() {
                caption(ui, "Mounts");
                for m in &p.mounts {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(if m.writable { "rw" } else { "ro" }).monospace().color(if m.writable { AMBER() } else { MUTED() }));
                        ui.label(RichText::new(&m.inside).monospace().size(12.0));
                        if m.credential {
                            chip(ui, "credentials", RED());
                        }
                        ui.label(dim(&m.why));
                    });
                }
            }
        });
    }

    // -------------------------------------------------------------- settings
    pub fn view_settings(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            page_header(ui, "Settings & environment", "");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary(ui, &it(I_REFRESH, "Re-run checks")).clicked() {
                    self.acts.push(Action::RunDoctor);
                }
                if ghost(ui, &it(I_EXPORT, "Backup database")).clicked() {
                    self.acts.push(Action::BackupDb);
                }
            });
        });
        ui.label(dim("Read-only checks. AgentBoard never changes system security settings for you."));
        ui.add_space(3.0);
        egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).drag_to_scroll(false).auto_shrink([false, false]).show(ui, |ui| {
            panel_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                caption(ui, "Locations");
                egui::Grid::new("paths").num_columns(2).spacing([10.0, 2.0]).show(ui, |ui| {
                    for (k, v) in [
                        ("Config file", self.cfg.source.as_ref().map(|p| p.display().to_string()).unwrap_or_default()),
                        ("Database", self.cfg.db_path().display().to_string()),
                        ("Runs", self.cfg.runs_dir().display().to_string()),
                        ("Worktrees", self.cfg.worktree_root().display().to_string()),
                        ("Exports", self.cfg.exports_dir().display().to_string()),
                        ("Colors & font", pal().source.clone()),
                    ] {
                        ui.label(dim(k));
                        copyable(ui, RichText::new(v).monospace().size(12.0));
                        ui.end_row();
                    }
                });
                caption(ui, "Policy");
                egui::Grid::new("policy").num_columns(2).spacing([10.0, 2.0]).show(ui, |ui| {
                    let row = |ui: &mut egui::Ui, k: &str, v: bool, good_when: bool| {
                        ui.label(dim(k));
                        ui.label(RichText::new(if v { "yes" } else { "no" }).color(if v == good_when { GREEN() } else { AMBER() }));
                        ui.end_row();
                    };
                    row(ui, "Cage required", self.cfg.cage.required, true);
                    row(ui, "Network inside the cage", self.cfg.cage.network, false);
                });
                ui.label(dim("Only you start runs: you see the preview first, then one click."));
            });
            ui.add_space(4.0);
            if let Some(checks) = &self.doctor {
                panel_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    caption(ui, "Environment checks");
                    egui::Grid::new("checks").num_columns(3).spacing([8.0, 3.0]).show(ui, |ui| {
                        for c in checks {
                            let (mark, col) = match c.status {
                                "ok" => (ic(I_CHECK), GREEN()),
                                "warn" => (ic(I_WARN), AMBER()),
                                _ => (ic(I_CROSS), RED()),
                            };
                            ui.label(RichText::new(if mark.is_empty() { c.status } else { mark }).color(col));
                            ui.label(RichText::new(&c.name).color(CREAM()));
                            ui.label(RichText::new(one_line(&c.detail)).size(12.5).color(GRAY()));
                            ui.end_row();
                        }
                    });
                });
            }
        });
    }
}

/// Runs of the removed Pi worker carry its name in their stored status text; show "agent" instead.
fn legacy_note(note: &str) -> String {
    match note.strip_prefix("Pi ") {
        Some(rest) => format!("agent {rest}"),
        None => note.to_string(),
    }
}
