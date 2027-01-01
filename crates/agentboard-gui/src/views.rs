use crate::app::*;
use crate::state::*;
use crate::theme::*;
use agentboard_core::model::*;
use agentboard_core::overview::{ReportState, TaskCard};
use agentboard_core::util::{ago, clip, one_line, sanitize_display};
use eframe::egui::{self, Align, Color32, Layout, RichText};

mod action_cockpit;
pub(crate) use action_cockpit::Cockpit;
use action_cockpit::{Row as CockpitRow, Target as CockpitTarget, Tone as CockpitTone};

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

pub(crate) fn dependency_chip(ui: &mut egui::Ui, c: &TaskCard, all: &[TaskCard]) {
    chip(ui, &format!("↳ {}", c.blocked_dependencies.len()), ORANGE()).on_hover_ui(|ui| {
        ui.label("Waiting for these tasks to finish:");
        for id in &c.blocked_dependencies {
            if let Some(d) = all.iter().find(|a| a.task.id == *id) {
                ui.colored_label(task_color(d.task.status), format!("{} · {} · {}", d.task.status.label(), one_line(&d.task.title), id));
                if !d.task.blocked_reason.is_empty() {
                    ui.label(dim(one_line(&d.task.blocked_reason)));
                }
            } else {
                ui.label(mono(id));
            }
        }
    });
}

pub(crate) fn short_age(ts: &str) -> String {
    let mut age = ago(ts);
    if age.ends_with(" ago") {
        age.truncate(age.len() - 4);
    }
    age
}

fn live_card(c: &TaskCard) -> bool {
    c.run.as_ref().is_some_and(|r| r.status.is_active() && r.status != RunStatus::Unknown)
}

fn blocked_card(c: &TaskCard) -> bool {
    c.task.status == TaskStatus::Blocked || !c.blocked_dependencies.is_empty()
}
fn cockpit_rows(ui: &mut egui::Ui, rows: &[CockpitRow], go: &mut Option<CockpitTarget>) {
    for row in rows {
        let color = match row.tone {
            CockpitTone::Start => BLUE(),
            CockpitTone::Question | CockpitTone::Decision => AMBER(),
            CockpitTone::Review => PURPLE(),
            CockpitTone::Dependency => ORANGE(),
            CockpitTone::Danger => RED(),
            CockpitTone::Ready => AQUA(),
            CockpitTone::Idea => GRAY(),
        };
        banner(ui, color, |ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    chip(ui, row.label, color);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let action = match row.target {
                            CockpitTarget::Task(_) => "Open task",
                            CockpitTarget::Decision { .. } => "Decide",
                            CockpitTarget::Needs => "Review request",
                            CockpitTarget::Agents => "Open Agents",
                        };
                        if link_btn(ui, action).clicked() { *go = Some(row.target.clone()); }
                    });
                });
                ui.add(egui::Label::new(RichText::new(&row.title).color(CREAM()).strong()).truncate()).on_hover_text(&row.title);
                ui.add(egui::Label::new(dim(&row.why)).truncate()).on_hover_text(&row.why);
            });
        });
    }
}

fn cockpit_needs_section(ui: &mut egui::Ui, plan: &Cockpit, go: &mut Option<CockpitTarget>, filter: &mut Option<BoardFilter>) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Needs you").family(bold_family()).color(CREAM()));
        ui.label(dim(plan.needs_total.to_string()));
    });
    if plan.needs.is_empty() { ui.label(dim("Nothing waiting for you.")); }
    cockpit_rows(ui, &plan.needs, go);
    ui.horizontal_wrapped(|ui| {
        if plan.needs_total > plan.needs.len() {
            if link_btn(ui, "Owner inbox").clicked() { *filter = Some(BoardFilter::Needs); }
            if link_btn(ui, "Blockers").clicked() { *filter = Some(BoardFilter::Blocked); }
        }
        if plan.open_decisions > 0 && link_btn(ui, &format!("All decisions ({})", plan.open_decisions)).clicked() {
            *filter = Some(BoardFilter::Decisions);
        }
    });
}

fn cockpit_work_section(ui: &mut egui::Ui, plan: &Cockpit, go: &mut Option<CockpitTarget>, filter: &mut Option<BoardFilter>) {
    let ideas = plan.ready_total == 0 && !plan.ideas.is_empty();
    let (heading, count, rows, more) = if ideas {
        ("Ideas to move forward", plan.ideas.len() + plan.ideas_more, &plan.ideas, plan.ideas_more)
    } else {
        ("Ready to work on", plan.ready_total, &plan.ready, plan.ready_more)
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(heading).family(bold_family()).color(CREAM()));
        ui.label(dim(count.to_string()));
    });
    cockpit_rows(ui, rows, go);
    if count == 0 {
        ui.label(dim(if plan.backlog_total > 0 { "No ready work. Review blocked or incomplete ideas." } else { "No ready tasks." }));
    }
    if more > 0 { ui.label(dim(format!("+{more} more"))); }
    if (count == 0 || more > 0) && link_btn(ui, "Open board").clicked() {
        *filter = Some(BoardFilter::All);
    }
}

fn session_time(start: Option<&str>, end: Option<&str>, active: bool) -> String {
    let parse = |s: &str| chrono::DateTime::parse_from_rfc3339(s).ok().map(|t| t.timestamp());
    let stop = if active { Some(chrono::Utc::now().timestamp()) } else { end.and_then(parse) };
    match start.and_then(parse).zip(stop) {
        Some((a, b)) if b >= a => {
            let secs = b - a;
            format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
        }
        _ => "unknown".into(),
    }
}

impl App {
    // --------------------------------------------------------------- top bar
    pub fn top_bar(&mut self, ui: &mut egui::Ui) {
        let ui = &mut *ui;
        ui.style_mut().interaction.selectable_labels = false;
        let narrow = width_class(ui.ctx()) == Width::Narrow;
        let compact = width_class(ui.ctx()) != Width::Wide;
        ui.horizontal(|ui| {
            if ui.available_width() >= 430.0 {
                brand_mark(ui);
                ui.add_space(if narrow { 4.0 } else { 10.0 });
            }
            let pname = self.pd.as_ref().map_or("Board", |p| p.project.name.as_str());
            for (v, icon, label) in [
                (View::Projects, I_PROJECTS, "Projects"),
                (View::Board, I_BOARD, "Board"),
                (View::Agents, I_AGENTS, "Agents"),
                (View::Settings, I_SETTINGS, "Settings"),
            ] {
                let active = self.view == v || (v == View::Board && self.view == View::Task);
                let title = if v == View::Board { pname } else { label };
                let shown = if narrow { label.to_owned() } else { it(icon, &clip(&one_line(title), if compact { 16 } else { 22 })) };
                if tab(ui, &shown, active).on_hover_text(title).clicked() {
                    self.acts.push(Action::Go(if v == View::Board && self.project_id.is_none() { View::Projects } else { v }));
                }
                ui.add_space(if narrow { 4.0 } else { 8.0 });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if link_btn(ui, if ic(I_HELP).is_empty() { "?" } else { I_HELP }).on_hover_text("How AgentBoard works (?)").clicked() {
                    self.dialog = Some(Dialog::Help);
                }
                if compact {
                    let reqs: usize = self.summaries.iter().map(|s| s.n_pending_requests).sum();
                    let unknown: usize = self.summaries.iter().map(|s| s.n_unknown_runs).sum();
                    let live: usize = self.summaries.iter().map(|s| s.n_active_runs - s.n_unknown_runs).sum();
                    if link_btn(ui, if ic(I_REFRESH).is_empty() { "↻" } else { I_REFRESH }).on_hover_text("Refresh (R)").clicked() {
                        self.acts.push(Action::Refresh);
                    }
                    if ui.available_width() < 175.0 && reqs + unknown + live > 0 {
                        let color = if unknown > 0 { RED() } else if reqs > 0 { AMBER() } else { GREEN() };
                        if chip(ui, &(reqs + unknown + live).to_string(), color).interact(egui::Sense::click())
                            .on_hover_text(format!("{reqs} requests, {unknown} unknown, {live} live · Open Agents")).clicked() {
                            self.acts.push(Action::Go(View::Agents));
                        }
                        return;
                    }
                    if reqs > 0 { chip(ui, &format!("{}{}", ic(I_PLAY), reqs), AMBER()).on_hover_text("start requests waiting for you"); }
                    if unknown > 0 { chip(ui, &format!("{unknown} unknown"), RED()); }
                    if live > 0 { chip(ui, &format!("{}{}", ic(I_AGENTS), live), GREEN()).on_hover_text("live agent runs"); }
                    return;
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
                    chip(ui, &format!("{unknown} unknown"), RED());
                }
                if active > 0 {
                    chip(ui, &format!("{active} agent{} live", if active == 1 { "" } else { "s" }), GREEN());
                }
            });
        });
    }

    // -------------------------------------------------------------- projects
    pub fn view_projects(&mut self, ui: &mut egui::Ui) {
        let mut create = |ui: &mut egui::Ui| {
            let b = primary(ui, &it(I_BOLT, "New project with orchestrator"));
            #[cfg(test)]
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("new_orchestrated_project"), b.rect));
            if b.clicked() {
                self.dialog = Some(Dialog::NewOrchestratedProject { name: String::new() });
            }
        };
        ui.horizontal_wrapped(|ui| {
            page_header(ui, "Projects", "");
            if !self.summaries.is_empty() {
                if ui.available_size_before_wrap().x < 260.0 {
                    ui.end_row();
                    create(ui);
                } else {
                    ui.with_layout(Layout::right_to_left(Align::Center), &mut create);
                }
            }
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
                create(ui);
            });
            return;
        }
        egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).drag_to_scroll(false).auto_shrink([false, false]).show(ui, |ui| {
            // equal-width cards in rows (frames do not wrap on their own)
            let gap = 6.0_f32;
            let full = ui.available_width();
            let per = (((full + gap) / (270.0 + gap)).floor() as usize).clamp(1, self.summaries.len());
            let card_w = ((full - (per as f32 - 1.0) * gap) / per as f32 - 16.0).clamp(180.0, 620.0);
            ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
            for row in self.summaries.chunks(per) {
                ui.horizontal_top(|ui| {
                for s in row {
                    let id = &s.project.id;
                    let (name, goal) = (&s.project.name, &s.project.goal);
                    let n = (s.n_tasks, s.n_active_runs, s.n_review, s.n_blocked, s.n_open_decisions, s.n_pending_requests, s.n_unknown_runs);
                    let resp = card_frame().inner_margin(egui::Margin::same(8)).show(ui, |ui| ui.vertical(|ui| {
                        ui.style_mut().interaction.selectable_labels = false;
                        ui.set_width(card_w);
                        ui.horizontal(|ui| {
                            // the name gets the width the id leaves free and is cut with an ellipsis (no overlap)
                            let id_w = ui.fonts(|f| f.layout_no_wrap(id.clone(), egui::FontId::monospace(12.0), MUTED()).size().x);
                            let name_w = (ui.available_width() - id_w - 10.0).max(40.0);
                            ui.scope(|ui| {
                                ui.set_max_width(name_w);
                                ui.add(egui::Label::new(RichText::new(one_line(name)).size(18.0).family(bold_family()).color(CREAM())).truncate()).on_hover_text(name);
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| dim_id(ui, id));
                        });
                        if goal.trim().is_empty() {
                            ui.label(dim("No goal set yet"));
                        } else {
                            ui.label(RichText::new(clip(&one_line(goal), (card_w / 3.0) as usize)).color(GRAY())).on_hover_text(goal);
                        }
                        ui.add_space(3.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 9.0;
                            stat(ui, n.0, if n.0 == 1 { "task" } else { "tasks" }, TEXT());
                            stat(ui, n.1 - n.6, "live", GREEN());
                            stat(ui, n.2, "review", PURPLE());
                            stat(ui, n.3, "blocked", RED());
                        });
                        if n.4 + n.5 + n.6 > 0 {
                            ui.add_space(2.0);
                            ui.horizontal_wrapped(|ui| {
                                if n.5 > 0 { chip(ui, &format!("{} start request{} waiting", n.5, if n.5 == 1 { "" } else { "s" }), AMBER()); }
                                if n.4 > 0 { chip(ui, &format!("{} open decision{}", n.4, if n.4 == 1 { "" } else { "s" }), AMBER()); }
                                if n.6 > 0 { chip(ui, &format!("{} unknown", n.6), RED()); }
                            });
                        }
                    }));
                    let r = ui.interact(resp.response.rect, egui::Id::new(("proj", &id)), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if r.hovered() {
                        ui.painter().rect_filled(resp.response.rect, egui::CornerRadius::ZERO, Color32::from_white_alpha(10));
                    }
                    if r.clicked() {
                        self.proj_tab = crate::compass::TAB;
                        self.acts.push(Action::OpenProject(id.clone()));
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
        ui.horizontal_wrapped(|ui| {
            if narrow { ui.spacing_mut().item_spacing.x = if ui.available_width() < 440.0 { 5.0 } else { 9.0 }; }
            for (i, label) in [
                (crate::compass::TAB, "Compass".into()), (crate::blocks::TAB, "Blocks".into()),
                (0u8, if narrow { "Board".into() } else { it(I_BOARD, "Board") }),
                (2, "List".into()), (1, if narrow { "Overview".into() } else { it(I_EYE, "Overview") }),
                (crate::knowledge::TAB, "Knowledge".into()), (crate::research::TAB, "Research".into()),
            ] {
                let active = if self.proj_tab == 0 && self.list_mode { 2 } else { self.proj_tab };
                if tab(ui, &label, active == i).clicked() {
                    self.proj_tab = if i == 2 { 0 } else { i };
                    if self.proj_tab == 0 && self.list_mode != (i == 2) {
                        self.list_mode = i == 2;
                        self.preview_task = None;
                        self.reveal_selection = self.sel_task.is_some();
                    }
                }
                if !narrow { ui.add_space(6.0); }
            }
            if ui.available_size_before_wrap().x < 290.0 {
                ui.end_row();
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
        if self.proj_tab == crate::compass::TAB {
            self.view_compass(ui, &pd);
            self.pd = Some(pd);
            return;
        }
        if self.proj_tab == crate::blocks::TAB {
            self.view_blocks(ui, &pd);
            self.pd = Some(pd);
            return;
        }
        if self.proj_tab == crate::research::TAB {
            self.view_research(ui, &pd);
            self.pd = Some(pd);
            return;
        }
        if self.proj_tab == crate::knowledge::TAB {
            self.view_knowledge(ui, &pd);
            self.pd = Some(pd);
            return;
        }
        if self.proj_tab == 1 {
            self.view_overview(ui, &pd);
            self.pd = Some(pd);
            return;
        }
        self.board_status(ui, &pd);
        self.search_box(ui);
        let query = self.navigation.search.as_deref().unwrap_or_default().trim().to_lowercase();
        let filter = self.board_filter;
        let mut related = std::collections::HashSet::new();
        if filter == BoardFilter::Changes {
            related.extend(pd.changes.iter().filter_map(|e| e.task_id.as_deref()));
        } else if filter == BoardFilter::Needs {
            related.extend(pd.needs_you.iter().filter_map(|i| i.task_id.as_deref()));
            for o in &self.overlaps {
                related.extend([o.task_a.as_str(), o.task_b.as_str()]);
            }
        }
        let visible = |c: &TaskCard| match filter {
            BoardFilter::All => true,
            BoardFilter::Needs => c.task.unseen_from().is_some() || related.contains(c.task.id.as_str()),
            BoardFilter::Decisions => c.open_decisions > 0,
            BoardFilter::Live => live_card(c),
            BoardFilter::Missing => c.report_state == ReportState::Missing,
            BoardFilter::Blocked => blocked_card(c),
            BoardFilter::Changes => related.contains(c.task.id.as_str()),
            BoardFilter::Dropped => false,
        };
        let matches = |c: &TaskCard| {
            if !visible(c) { return false; }
            if query.is_empty() { return true; }
            let t = &c.task;
            t.id.contains(&query) || t.task_type.as_str().contains(&query) || t.title.to_lowercase().contains(&query)
                || t.description.to_lowercase().contains(&query)
        };
        if filter == BoardFilter::Dropped {
            self.dropped_panel(ui, &pd, &query);
            self.pd = Some(pd);
            return;
        }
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
        for lane in TaskStatus::COLUMNS {
            let mut v: Vec<&TaskCard> = pd.cards.iter().filter(|c| lane_of(c.task.status) == lane && matches(c)).collect();
            // Ideas/Ready/Done keep the queue order; In progress/Review bubble what needs you.
            if matches!(lane, TaskStatus::InProgress | TaskStatus::Review) {
                v.sort_by_key(|c| std::cmp::Reverse((c.task.status == TaskStatus::Blocked) as u8 + needs_you(c)));
            }
            cols.push((lane, v));
        }
        let count: usize = cols.iter().map(|(_, cards)| cards.len()).sum();
        if !query.is_empty() || (count == 0 && matches!(filter, BoardFilter::Live | BoardFilter::Needs)) {
            ui.label(dim(format!("{count} matching tasks")));
        }
        if self.list_mode {
            self.task_list(ui, &pd, cols.into_iter().flat_map(|(_, cards)| cards).collect());
            self.pd = Some(pd);
            return;
        }
        if self.reveal_selection {
            if let Some(id) = &self.sel_task {
                for (lane, cards) in &cols {
                    if let Some(index) = cards.iter().position(|c| c.task.id == *id) {
                        if self.folded(*lane) {
                            self.sel_task = None;
                            self.reveal_selection = false;
                        } else {
                            self.lane_page.insert(lane.as_str(), index / LANE_PAGE);
                        }
                        break;
                    }
                }
            }
        }
        self.handle_board_keys(&cols);
        let gap = 4.0_f32;
        if width_class(ui.ctx()) == Width::Narrow {
            if !cols.iter().any(|(s, cs)| *s == self.board_lane && !cs.is_empty()) {
                if let Some((s, _)) = cols.iter().find(|(_, cs)| !cs.is_empty()) {
                    self.board_lane = *s;
                }
            }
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
                    if ui.add_enabled(!cards.is_empty(), b).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.sel_task = None;
                        self.preview_task = None;
                        self.board_lane = *status;
                    }
                }
            });
            ui.add_space(3.0);
            let lane = self.board_lane;
            let cards = cols.iter().find(|(s, _)| *s == lane).map(|(_, c)| c.as_slice()).unwrap_or_default();
            egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).drag_to_scroll(false).id_salt(("lane_narrow", filter)).auto_shrink([false, false]).show(ui, |ui| {
                self.board_details(ui, &pd);
                ui.spacing_mut().item_spacing.y = gap;
                let (lo, hi) = self.lane_pager(ui, lane, cards.len());
                let w = ui.available_width() - 2.0;
                self.lane_cards(ui, &cards[lo..hi], 1, w, gap, lo, &pd.cards);
            });
            self.pd = Some(pd);
            return;
        }
        let avail = ui.available_width();
        let min_col = 235.0_f32;
        let wide = avail >= cols.len() as f32 * min_col + (cols.len() as f32 - 1.0) * gap + 4.0
            && cols.iter().filter(|(_, cards)| !cards.is_empty()).nth(1).is_some();
        let height = ui.available_height();
        if wide {
            // Columns side by side; the whole board scrolls as one (no per-column scrollbars).
            let col_w = ((avail - (cols.len() as f32 - 1.0) * gap - 4.0) / cols.len() as f32).clamp(min_col, 420.0);
            egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).drag_to_scroll(false).id_salt(("board_all", filter)).auto_shrink([false, false]).show(ui, |ui| {
                self.board_details(ui, &pd);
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
                                let w = ui.available_width();
                                self.lane_cards(ui, &cards[lo..hi], 1, w, gap, lo, &pd.cards);
                            });
                        });
                    }
                });
            });
        } else {
            // Half-width tiles: lanes are stacked as rows, cards flow in a grid; one scroll for everything.
            let per_row = 3; // half width: rows of three, 9 cards (three rows) per page
            egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).drag_to_scroll(false).id_salt(("board_rows", filter)).auto_shrink([false, false]).show(ui, |ui| {
                self.board_details(ui, &pd);
                let full = ui.available_width();
                let card_w = ((full - 6.0) - (per_row as f32 - 1.0) * gap) / per_row as f32;
                ui.spacing_mut().item_spacing.y = 4.0;
                for (status, cards) in cols.iter() {
                    if cards.is_empty() {
                        // empty lanes shrink to one slim line
                        ui.horizontal(|ui| {
                            ui.add_space(4.0);
                            self.lane_header(ui, *status, 0);
                        });
                        continue;
                    }
                    egui::Frame::new().fill(LANE()).corner_radius(egui::CornerRadius::ZERO).inner_margin(egui::Margin::same(3)).show(ui, |ui| {
                        ui.set_width(full - 6.0);
                        ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
                        let (lo, hi) = self.lane_pager(ui, *status, cards.len());
                        self.lane_cards(ui, &cards[lo..hi], per_row, card_w, gap, lo, &pd.cards);
                    });
                }
            });
        }
        self.pd = Some(pd);
    }

    /// Cards in a grid of `per_row` columns, each `card_w` wide. The cards of one row all get the height
    /// of the tallest one (measured in the previous frame, see `card_ui`).
    fn lane_cards(&mut self, ui: &mut egui::Ui, cards: &[&TaskCard], per_row: usize, card_w: f32, gap: f32, rank_base: usize, all: &[TaskCard]) {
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
                    // Filtering must not change the position shown in the actual queue.
                    let rank = if self.filtering() && matches!(c.task.status, TaskStatus::Backlog | TaskStatus::Ready) {
                        1 + all.iter().take_while(|a| a.task.id != c.task.id).filter(|a| a.task.status == c.task.status).count()
                    } else { idx };
                    ui.vertical(|ui| {
                        ui.set_width(card_w);
                        self.card_ui(ui, c, rank, target, all);
                    });
                }
            });
        }
    }

    /// Lane header with the block pager (arrows instead of a scroll area).
    /// Returns the range of cards to show.
    fn lane_pager(&mut self, ui: &mut egui::Ui, status: TaskStatus, n: usize) -> (usize, usize) {
        let pages = n.div_ceil(LANE_PAGE).max(1);
        let key = status.as_str();
        let page = (*self.lane_page.get(key).unwrap_or(&0)).min(pages - 1);
        let mut new_page = page;
        ui.horizontal(|ui| {
            self.lane_header(ui, status, n);
            if pages > 1 && !self.folded(status) {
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
                        ui.label(dim(format!("{}–{} / {n}", page * LANE_PAGE + 1, ((page + 1) * LANE_PAGE).min(n))))
                            .on_hover_text("Page Up / Page Down · List shows all pages");
                        if arrow(ui, I_BACK, "<", page > 0).clicked() {
                            new_page = page - 1;
                        }
                    });
                });
            }
        });
        if self.folded(status) { return (0, 0); }
        if new_page != page {
            self.sel_task = None;
            self.preview_task = None;
            ui.ctx().request_repaint();
        }
        if self.lane_page.get(key).copied().unwrap_or(0) != new_page {
            self.lane_page.insert(key, new_page);
        }
        (new_page * LANE_PAGE, ((new_page + 1) * LANE_PAGE).min(n))
    }

    fn lane_header(&mut self, ui: &mut egui::Ui, status: TaskStatus, n: usize) {
        let can_fold = n > 0 && !self.filtering();
        let header = no_select(ui, |ui| ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if can_fold {
                ui.colored_label(task_color(status), if self.folded(status) { "▸" } else { "▾" });
            } else {
                dot(ui, task_color(status));
            }
            ui.label(RichText::new(lane_label(status)).family(bold_family()).size(13.5).color(CREAM()));
            ui.label(RichText::new(n.to_string()).color(MUTED()));
        }));
        if can_fold {
            let b = ui.interact(header.response.rect, ui.id().with(status), egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Collapse or expand this lane · saved for this project");
            if b.clicked() { self.toggle_lane(status); }
        }
    }

    fn overview_filter(&mut self, filter: BoardFilter) {
        self.proj_tab = 0;
        self.board_filter = filter;
        self.navigation.search = None;
        self.list_mode = false;
        self.reset_selection();
    }

    fn overview_actions(&mut self, ui: &mut egui::Ui, pd: &ProjectData) {
        let plan = pd.overview_actions.get_or_init(|| action_cockpit::build(&pd.cards, &pd.needs_you, &pd.decisions));
        let mut go = None;
        let mut filter = None;
        panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            caption(ui, "Next actions");
            if pd.cards.is_empty() && plan.needs_total == 0 {
                ui.label(dim("Nothing here yet. Create a task or open a decision from Project."));
                return;
            }
            if ui.available_width() > 820.0 {
                ui.columns(2, |cols| {
                    cockpit_needs_section(&mut cols[0], plan, &mut go, &mut filter);
                    cockpit_work_section(&mut cols[1], plan, &mut go, &mut filter);
                });
            } else {
                cockpit_needs_section(ui, plan, &mut go, &mut filter);
                ui.add_space(4.0);
                cockpit_work_section(ui, plan, &mut go, &mut filter);
            }
        });
        if let Some(f) = filter { self.overview_filter(f); }
        match go {
            Some(CockpitTarget::Task(id)) => self.acts.push(Action::OpenTask(id)),
            Some(CockpitTarget::Decision { id, title }) => self.dialog = Some(Dialog::Decide { id, title, outcome: String::new() }),
            Some(CockpitTarget::Needs) => self.overview_filter(BoardFilter::Needs),
            Some(CockpitTarget::Agents) => self.acts.push(Action::Go(View::Agents)),
            None => {}
        }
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
                    for s in [TaskStatus::Backlog, TaskStatus::Ready, TaskStatus::InProgress, TaskStatus::Review, TaskStatus::Blocked, TaskStatus::Done] {
                        stat(ui, pd.cards.iter().filter(|c| c.task.status == s).count(), s.label(), task_color(s));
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
            self.overview_actions(ui, pd);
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
                section(right, "Decision history", &mut |ui| {
                    let mut history = pd.decisions.iter().rev().filter(|d| d.status != DecisionStatus::Open).take(8).peekable();
                    if history.peek().is_none() { ui.label(dim("No past decisions.")); }
                    for d in history {
                        ui.horizontal_wrapped(|ui| {
                            let color = if d.status == DecisionStatus::Decided { GREEN() } else { MUTED() };
                            chip(ui, d.status.as_str(), color);
                            if let Some(from) = d.unseen_from() { chip(ui, "new", BLUE()).on_hover_text(format!("new from {from}")); }
                            ui.label(RichText::new(clip(&one_line(&d.title), 70)).color(CREAM()));
                            if let Some(id) = &d.knowledge_id {
                                if link_btn(ui, "Knowledge").clicked() {
                                    self.knowledge.open_entry(&pd.project.id, id.clone());
                                    self.proj_tab = crate::knowledge::TAB;
                                }
                            }
                        });
                        if !d.outcome.is_empty() { ui.label(dim(clip(&one_line(&d.outcome), 110))); }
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
                            let message = if e.message.is_empty() { e.kind.clone() } else { format!("{}: {}", e.kind, e.message) };
                            ui.label(RichText::new(one_line(&message)).size(13.0));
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

    fn board_status(&mut self, ui: &mut egui::Ui, pd: &ProjectData) {
        use BoardFilter::*;
        if let Some(e) = &self.load_error {
            banner(ui, RED(), |ui| ui.label(format!("Could not read: {e}")));
        }
        let decisions = pd.needs_you.iter().filter(|i| i.category == "decision").count();
        let needs = pd.needs_you.len() + self.overlaps.len();
        let conflicts = self.overlaps.iter().filter(|o| o.merge_check.as_ref().is_some_and(|m| m.clean == Some(false))).count();
        let hard_block = pd.cards.iter().any(|c| c.task.status == TaskStatus::Blocked);
        let counts = [
            (All, pd.cards.len(), "All", GRAY(), "Show all tasks"),
            (Needs, needs, "Needs you", if conflicts > 0 || pd.needs_you.iter().any(|i| i.category == "run_problem") { RED() } else { AMBER() }, "All requests, questions, decisions, reviews, problems, new items and file overlaps"),
            (Decisions, decisions, if decisions == 1 { "decision" } else { "decisions" }, AMBER(), "Open decisions, including project decisions"),
            (Live, pd.cards.iter().filter(|c| live_card(c)).count(), "live", GREEN(), "Starting, working or waiting for you"),
            (Missing, pd.cards.iter().filter(|c| c.report_state == ReportState::Missing).count(), "No report", RED(), "Run ended without a final report"),
            (Blocked, pd.cards.iter().filter(|c| blocked_card(c)).count(), "blocked", if hard_block { RED() } else { ORANGE() }, "Blocked or waiting on unfinished dependencies"),
            (Changes, pd.changes.len(), if pd.changes.len() == 1 { "change" } else { "changes" }, BLUE(), "Events since you last looked and the affected tasks"),
            (Dropped, pd.dropped.len(), "dropped", GRAY(), "Cards that will not be pursued; restore them here"),
        ];
        let mut next = self.board_filter;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 2.0);
            for (filter, n, label, color, hint) in counts {
                let selected = self.board_filter == filter;
                if filter != All && n == 0 && !selected {
                    continue;
                }
                if filter == Needs && needs == decisions && !selected {
                    continue;
                }
                let text = if matches!(filter, All | Needs | Missing) { format!("{label} {n}") } else { format!("{n} {label}") };
                let text = RichText::new(text).size(12.5).color(if selected { BG() } else { color });
                let button = egui::Button::new(text).stroke(egui::Stroke::NONE).corner_radius(egui::CornerRadius::ZERO)
                    .fill(if selected { color } else { mix(PANEL(), color, 0.10) });
                let b = ui.add(button).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(hint);
                #[cfg(test)]
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("filter", filter)), b.rect));
                if b.clicked() { next = if selected { All } else { filter }; }
            }
            if self.navigation.search.is_none() && link_btn(ui, "/ Search").on_hover_text("Search tasks on all pages (/)").clicked() {
                self.start_search();
            }
            if conflicts > 0 {
                ui.colored_label(RED(), format!("{conflicts} merge conflict(s)"));
            }
        });
        if next != self.board_filter {
            self.board_filter = next;
            self.reset_selection();
        }
    }

    /// Dropped cards with their reason and a way back. They are not part of the lanes.
    fn dropped_panel(&mut self, ui: &mut egui::Ui, pd: &ProjectData, query: &str) {
        caption(ui, "Dropped cards (agents do not propose these again)");
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for t in pd.dropped.iter().filter(|t| query.is_empty() || t.title.to_lowercase().contains(query) || t.id.contains(query)) {
                let Some(d) = &t.dropped else { continue };
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Restore").on_hover_text(format!("Back to {}", t.status.label())).clicked() {
                        self.acts.push(Action::RestoreTask(t.id.clone()));
                    }
                    ui.label(RichText::new(one_line(&t.title)).color(CREAM()));
                    ui.label(dim(format!("{} by {} on {}: {}", t.status.label(), d.dropped_by, d.dropped_at.get(..10).unwrap_or(""), one_line(&d.reason))));
                });
            }
            if pd.dropped.is_empty() {
                ui.label(dim("Nothing dropped."));
            }
        });
    }

    pub(crate) fn board_details(&mut self, ui: &mut egui::Ui, pd: &ProjectData) {
        if self.board_filter == BoardFilter::Changes {
            caption(ui, "Since you last looked");
            let text = agentboard_core::visibility::render_changes(&self.board, &pd.changes);
            for line in text.lines() {
                copyable(ui, mono(sanitize_display(line)));
            }
            return;
        }
        if !matches!(self.board_filter, BoardFilter::Needs | BoardFilter::Decisions) {
            return;
        }
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            // the same items, order and one-line text as `agentboard needs-you` (derived from the database)
            for item in &pd.needs_you {
                if self.board_filter == BoardFilter::Decisions && item.category != "decision" {
                    continue;
                }
                let color = match item.category.as_str() {
                    "review" => PURPLE(),
                    "agent_new" => BLUE(),
                    "run_problem" => RED(),
                    _ => AMBER(),
                };
                banner(ui, color, |ui| {
                    ui.label(RichText::new(item.category_label()).color(color).strong());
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
            if self.board_filter != BoardFilter::Needs { return; }
            for o in &self.overlaps {
                let conflict = o.merge_check.as_ref().and_then(|m| m.clean) == Some(false);
                let col = if conflict { RED() } else { ORANGE() };
                let title = |id: &str| pd.cards.iter().find(|c| c.task.id == id).map(|c| clip(&one_line(&c.task.title), 28)).unwrap_or_else(|| id.to_string());
                banner(ui, col, |ui| {
                    ui.label(RichText::new(it(I_BRANCH, if conflict { "Merge conflict" } else { "Same file" })).color(col).strong());
                    ui.label(format!("\"{}\" and \"{}\" both change {}", title(&o.task_a), title(&o.task_b), o.files.iter().take(2).cloned().collect::<Vec<_>>().join(", ")));
                    ui.label(dim(if conflict { "git says these will conflict when merged" } else { "may conflict when you merge both" }));
                });
            }
        });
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
    fn card_ui(&mut self, ui: &mut egui::Ui, c: &TaskCard, rank: usize, row_h: f32, all: &[TaskCard]) {
        let t = &c.task;
        let selected = self.sel_task.as_deref() == Some(&t.id);
        let idle_queue = matches!(t.status, TaskStatus::Backlog | TaskStatus::Ready);
        // idle queue cards: lighter background instead of a bar; selection = lighter still (no outline)
        let frame = card_frame().fill(if selected { mix(CARD_HOVER(), TEXT(), 0.14) } else if idle_queue { CARD_QUEUE() } else { CARD() });
        // left bar = the most important signal on the card (none for plain idle queue cards)
        let accent = match (&c.run, t.status) {
            (_, TaskStatus::Blocked) => Some(RED()),
            (Some(r), _) if !r.caged => Some(RED()),
            (Some(r), _) if r.status.is_active() || matches!(r.status, RunStatus::Failed | RunStatus::Interrupted) => Some(run_color(r.status)),
            _ if matches!(c.report_state, ReportState::Missing | ReportState::Rejected) => Some(RED()),
            _ if idle_queue => None,
            _ => Some(task_color(t.status)),
        };
        let resp = frame.show(ui, |ui| {
            ui.style_mut().interaction.selectable_labels = false; // chrome on cards is clickable; real content opts in below
            ui.spacing_mut().item_spacing = egui::vec2(3.0, 1.0);
            ui.set_width(ui.available_width());
            let top = ui.cursor().top();
            // row 1: type + flags + age
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if idle_queue || matches!(t.status, TaskStatus::InProgress | TaskStatus::Blocked) {
                    let hint = if idle_queue { "Queue position in this lane (first = next up)" } else { "Position in the current In progress view, sorted by attention, not a start queue" };
                    ui.label(RichText::new(format!("#{rank}")).size(10.5).family(bold_family()).color(GRAY())).on_hover_text(hint);
                }
                ui.label(mono(t.task_type.as_str().to_uppercase()).size(10.5));
                if t.status == TaskStatus::Blocked {
                    chip(ui, "BLOCKED", RED());
                }
                if !c.blocked_dependencies.is_empty() {
                    dependency_chip(ui, c, all);
                }
                if let Some(from) = t.unseen_from() {
                    let r = chip(ui, "new", BLUE()).on_hover_text(format!("new from {from}: created or changed by {from} since you last opened it; opening the task clears this"));
                    #[cfg(test)]
                    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("new_chip", t.id.clone())), r.rect));
                    let _ = r;
                }
                if c.open_decisions > 0 {
                    let tip = if c.decision_titles.is_empty() { "open decision".to_string() } else { c.decision_titles.join("\n") };
                    chip(ui, &it(I_GAVEL, "decision"), AMBER()).on_hover_text(tip);
                }
                let age = short_age(&t.status_changed_at);
                let width = ui.fonts(|f| f.layout_no_wrap(age.clone(), egui::FontId::proportional(12.5), MUTED()).size().x);
                ui.add_space((ui.available_size_before_wrap().x - width - 1.0).max(0.0));
                ui.add(egui::Label::new(dim(age)).extend()).on_hover_text(format!("Status changed: {}", t.status_changed_at));
            });
            // title: real content, selectable; click selects the card, double-click opens it
            ui.add(egui::Label::new(RichText::new(one_line(&t.title)).size(14.5).color(CREAM())).wrap().selectable(true));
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
            if self.preview_task.as_ref() == Some(&t.id) {
                self.task_preview(ui, c);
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
            let row = ui.horizontal_wrapped(|ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                // text-style buttons: no border or fill, flush with the card text
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.spacing_mut().button_padding = egui::vec2(0.0, 1.0);
                let wd = &mut ui.visuals_mut().widgets;
                for w in [&mut wd.inactive, &mut wd.open] {
                    w.bg_stroke = egui::Stroke::NONE;
                    w.weak_bg_fill = Color32::TRANSPARENT;
                    w.bg_fill = Color32::TRANSPARENT;
                }
                if let Some(r) = &c.run {
                    ui.label(RichText::new(format!("{}: {}", r.harness.label(), run_label(r.status))).size(12.5).color(run_color(r.status)));
                    if !r.caged {
                        chip(ui, &it(I_UNLOCK, "UNCAGED"), RED()).on_hover_text("This run is not isolated");
                    }
                }
                let report = match c.report_state {
                    ReportState::None => None,
                    ReportState::Pending => Some("pending"),
                    ReportState::FinalReceived => Some("report sent"),
                    ReportState::Missing => Some("no report"),
                    ReportState::Rejected => Some("report invalid"),
                };
                if let Some(text) = report {
                    ui.label(RichText::new(text).size(12.0).color(report_color(c.report_state))).on_hover_text(c.report_state.label());
                }
                let active = c.run.as_ref().map(|r| r.status.is_active()).unwrap_or(false);
                if t.status == TaskStatus::Backlog {
                    if link_btn(ui, &it(I_BOLT, "Discuss")).on_hover_text("Open this project's orchestrator and name this task, so it starts with it").clicked() {
                        self.acts.push(Action::OpenOrchestrator(t.project_id.clone(), Some(t.id.clone())));
                    }
                }
                if matches!(t.status, TaskStatus::Ready | TaskStatus::InProgress) && !active {
                    match c.run.as_ref().filter(|r| !r.status.is_active()) {
                        // the latest run ended: continuing it is the main action, a fresh conversation the smaller one
                        Some(r) => {
                            // Keep the three text actions together if the status leaves too little room.
                            if ui.available_size_before_wrap().x < 148.0 {
                                ui.end_row();
                            }
                            self.resume_button(ui, r, false);
                            if link_btn(ui, "New run").on_hover_text("A fresh conversation in a new workspace: preview the start and permissions, then start").clicked() {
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
                    let label = if c.run.is_some() { RichText::new("Move") } else { RichText::new(it(I_NEXT, "Move")) };
                    ui.menu_button(label.size(12.5).color(GRAY()), |ui| {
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
        if selected && self.reveal_selection {
            resp.response.scroll_to_me(None);
            self.reveal_selection = false;
        }
        // the whole card is the click target: click selects, double-click opens (buttons keep their own clicks)
        if self.palette.is_none() && self.dialog.is_none() && !resp.inner && ui.rect_contains_pointer(resp.response.rect) {
            if ui.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary)) {
                self.acts.push(Action::OpenTask(t.id.clone()));
            } else if ui.input(|i| i.pointer.primary_clicked()) {
                if !selected { self.preview_task = None; }
                self.sel_task = Some(t.id.clone());
            }
        }
        if let Some(a) = accent {
            accent_bar(ui, resp.response.rect, a);
        }
    }

    // ---------------------------------------------------------------- agents
    pub fn view_agents(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            page_header(ui, "Agents", "");
            ui.checkbox(&mut self.show_done, "Show ended runs");
            if self.show_done && !self.archived_ids.is_empty() {
                ui.checkbox(&mut self.show_archived, "Include archived");
            }
        });
        ui.label(dim("One entry per agent session. Closing its terminal window ends an idle agent; a working one keeps running. Stop by hand: \"...\" > Stop run."));
        ui.add_space(3.0);
        self.usage_header(ui);
        ui.add_space(3.0);
        let mut runs = self.board.list_runs(None, !self.show_done).unwrap_or_default();
        if !self.show_archived {
            runs.retain(|r| r.status.is_active() || !self.archived_ids.contains(&r.project_id));
        }
        self.agent_metrics.refresh(&self.cfg, &runs, self.show_done, &self.jobs, ui.ctx());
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
            let sessions: Vec<&AdvisoryRun> = adv.iter().filter(|a| {
                !matches!(a.status, AdvisoryStatus::Requested | AdvisoryStatus::Rejected)
                    && (a.status.is_active() || leftover.contains(&a.tmux_session)
                        || (self.show_done && (self.show_archived || !self.archived_ids.contains(&a.project_id))))
            }).collect();
            if !sessions.is_empty() {
                caption(ui, &format!("Orchestrator, Challenge and chat sessions  ({})", sessions.len()));
                for a in sessions.iter().rev() {
                    let proj = self.board.get_project(&a.project_id).map(|p| p.name).unwrap_or_default();
                    card_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            chip(ui, a.kind.as_str(), GRAY());
                            Self::advisory_status(ui, a.status);
                            ui.label(RichText::new(one_line(&proj)).color(CREAM()));
                            copyable(ui, mono(&a.id));
                            ui.label(dim(a.model.as_deref().unwrap_or("default model")));
                            let active = a.status.is_active() && a.status != AdvisoryStatus::Unknown;
                            let duration = session_time(a.started_at.as_deref(), a.ended_at.as_deref(), active);
                            ui.label(dim(format!("duration {duration}  |  last event {}", a.last_event_at.as_deref().map(ago).unwrap_or_else(|| "none".into()))));
                            self.advisory_buttons(ui, a);
                            if !a.status.is_active() {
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
            if runs.is_empty() && sessions.is_empty() {
                ui.add_space(16.0);
                ui.vertical_centered(|ui| ui.label(dim("No sessions in this view.")));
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
    /// limits or warns. Fetched in the background at most every 15 minutes; always shows its age,
    /// and `unknown` with the reason when there is no answer.
    fn usage_header(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let (u, _) = agentboard_core::usage::provider_usage_cached(&self.board.cfg, move || ctx.request_repaint());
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
        let live = r.status.is_active();
        let task = self.board.get_task(&r.task_id).ok();
        let proj = self.board.get_project(&r.project_id).map(|p| p.name).unwrap_or_default();
        let resp = card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                dot(ui, run_color(r.status));
                ui.label(RichText::new(run_label(r.status)).color(run_color(r.status)));
                if live {
                    if primary(ui, &it(I_TERM, "Terminal")).on_hover_text("Focus the open window or open a new one attached to the run").clicked() {
                        self.acts.push(Action::OpenTerminal(r.id.clone()));
                    }
                } else {
                    self.ended_run_buttons(ui, r);
                }
                if ghost(ui, "Task").clicked() {
                    self.acts.push(Action::OpenTask(r.task_id.clone()));
                }
                ui.menu_button(RichText::new("...").color(GRAY()), |ui| self.run_controls(ui, r));
                ui.label(dim(one_line(&proj)));
                copyable(ui, mono(&r.id));
            });
            copyable(ui, RichText::new(task.as_ref().map(|t| one_line(&t.title)).unwrap_or_else(|| r.task_id.clone())).size(15.0).color(CREAM()));
            ui.horizontal_wrapped(|ui| {
                if r.caged {
                    ui.label(RichText::new(it(I_LOCK, "caged")).color(GRAY()).size(12.5));
                } else {
                    chip(ui, &it(I_UNLOCK, "UNCAGED"), RED());
                }
                if r.permissions["network"] == true {
                    ui.label(RichText::new(it(I_NET, "network")).color(GRAY()).size(12.5));
                }
                copyable(ui, mono(r.model.as_deref().unwrap_or("default model")));
                let duration = session_time(r.started_at.as_deref(), r.ended_at.as_deref(), live && r.status != RunStatus::Unknown);
                ui.label(dim(it(I_CLOCK, &format!("duration {duration}")))).on_hover_text(format!("Started: {}\nEnded: {}", r.started_at.as_deref().unwrap_or("unknown"), r.ended_at.as_deref().unwrap_or("—")));
                ui.label(dim(format!("last event {}", r.last_event_at.as_deref().map(ago).unwrap_or_else(|| "none".into()))));
                if let Some(code) = r.exit_code {
                    ui.colored_label(if code == 0 { MUTED() } else { RED() }, format!("exit {code}"));
                }
            });
            if let Some(metrics) = self.agent_metrics.rows.get(&r.id) {
                let u = &metrics.usage;
                ui.horizontal_wrapped(|ui| {
                    let text = match &u.unknown {
                        Some(reason) => format!("tokens unknown ({reason})"),
                        None => format!("Session tokens: {}", agentboard_core::usage::tokens_text(&u.total)),
                    };
                    ui.label(dim(text)).on_hover_ui(|ui| {
                        ui.label(agentboard_core::usage::run_usage_text(u));
                        for (model, tokens) in &u.by_model {
                            ui.label(format!("{model}: {}", agentboard_core::usage::tokens_text(tokens)));
                        }
                    });
                    if u.unreadable_lines > 0 {
                        ui.label(dim(format!("{} unreadable lines excluded", u.unreadable_lines)));
                    }
                    if let Some(cost) = &u.cost {
                        let partial = if cost.unpriced_models.is_empty() { "" } else { " (partial)" };
                        ui.label(dim(format!("est. cost {:.4}{partial}", cost.amount))).on_hover_text(agentboard_core::usage::cost_text(cost));
                    }
                    if live {
                        match &metrics.files {
                            Some(Ok(n)) => { ui.label(dim(format!("{n} changed file{}", if *n == 1 { "" } else { "s" }))).on_hover_text("Current worktree vs. base, including untracked files"); }
                            Some(Err(e)) => { ui.label(dim("changed files unknown")).on_hover_text(e); }
                            None => {}
                        }
                    }
                });
                if let Some((at, tool)) = &u.last_tool {
                    ui.label(dim(format!("Last tool: {} · {}", sanitize_display(tool), ago(&at.to_rfc3339()))));
                }
            } else {
                ui.label(dim("Reading session log…"));
            }
            if !r.status_note.is_empty() {
                copyable(ui, dim(one_line(&legacy_note(&r.status_note))));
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
                    ui.add(egui::Button::new(RichText::new("Resume").size(12.5).strong().color(ACCENT())).fill(egui::Color32::TRANSPARENT).stroke(egui::Stroke::NONE).small())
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
                let text = if big { RichText::new(it(I_PLAY, "Resume")).size(14.0) } else { RichText::new("Resume").size(12.5) };
                let b = ui.add_enabled(false, egui::Button::new(text).fill(egui::Color32::TRANSPARENT).stroke(egui::Stroke::NONE).small()).on_disabled_hover_text(format!("Cannot resume: {why}"));
                #[cfg(test)]
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("resume_disabled", key.clone())), b.rect));
                let _ = b;
            }
            Err(_) => {}
        }
    }

    pub(super) fn advisory_status(ui: &mut egui::Ui, status: AdvisoryStatus) {
        let col = match status {
            AdvisoryStatus::Starting | AdvisoryStatus::Running => GREEN(),
            AdvisoryStatus::WaitingForUser => AMBER(),
            AdvisoryStatus::Failed | AdvisoryStatus::Interrupted | AdvisoryStatus::Unknown => RED(),
            _ => MUTED(),
        };
        ui.label(RichText::new(status.as_str().replace('_', " ")).color(col));
    }

    pub(super) fn advisory_buttons(&mut self, ui: &mut egui::Ui, a: &AdvisoryRun) {
        if a.status.is_active() {
            if primary(ui, &it(I_TERM, "Terminal")).clicked() {
                self.acts.push(Action::OpenAdvisoryTerminal(a.id.clone()));
            }
        } else {
            if a.kind == AdvisoryKind::Challenge {
                self.chat_button(ui, agentboard_core::chat::ChatSource::Challenge(a.id.clone()));
            }
            let tr = link_btn(ui, "Transcript").on_hover_text("The conversation of this session, read from disk (no model, no cage)");
            #[cfg(test)]
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("adv_transcript", a.id.clone())), tr.rect));
            if tr.clicked() {
                self.acts.push(Action::ShowTranscript(TranscriptTarget::Advisory(a.id.clone())));
            }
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
                let (label, tip) = if live {
                    ("Join chat", "Focus or reconnect to the already open chat")
                } else {
                    ("Open chat", "Continue the old conversation in a new cage. Nothing is sent when it opens; it waits for you")
                };
                let b = link_btn(ui, &it(I_BOLT, label)).on_hover_text(tip);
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
