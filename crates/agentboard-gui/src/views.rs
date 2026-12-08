use crate::app::*;
use crate::state::*;
use crate::theme::*;
use agentboard_core::model::*;
use agentboard_core::overview::{ReportState, TaskCard};
use agentboard_core::util::{ago, clip, one_line};
use eframe::egui::{self, Align, Layout, RichText};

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
            ui.add_space(4.0);
            brand_mark(ui);
            ui.add_space(if narrow { 12.0 } else { 28.0 });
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
                ui.add_space(if narrow { 10.0 } else { 14.0 });
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(4.0);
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
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.vertical(|ui| page_header(ui, "Projects", "References to your existing folders and repositories. Nothing is moved or modified."));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ghost(ui, &it(I_PLUS, "New project (manual)")).on_hover_text("N").clicked() {
                    self.dialog = Some(Dialog::NewProject { name: String::new(), desc: String::new(), goal: String::new() });
                }
                if primary(ui, &it(I_BOLT, "Plan with Hermes")).on_hover_text("Talk it through with Hermes; he creates the project and tasks").clicked() {
                    self.acts.push(Action::Hermes(agentboard_core::hermes::HermesMode::NewProject));
                }
            });
        });
        ui.add_space(14.0);
        if let Some(e) = &self.load_error {
            banner(ui, RED(), |ui| ui.label(format!("Could not read the board: {e}")));
        }
        if self.summaries.is_empty() {
            ui.add_space(60.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Start with an idea").size(22.0).color(CREAM()));
                ui.label(RichText::new("Tell Hermes what you want to build. He asks questions, proposes a concept and a task plan,\ncreates the project and the tasks, and asks for Pi runs that you approve here.").color(MUTED()));
                ui.add_space(12.0);
                if primary(ui, &it(I_BOLT, "Plan a new project with Hermes")).clicked() {
                    self.acts.push(Action::Hermes(agentboard_core::hermes::HermesMode::NewProject));
                }
                ui.add_space(6.0);
                if link_btn(ui, "or create an empty project by hand").clicked() {
                    self.dialog = Some(Dialog::NewProject { name: String::new(), desc: String::new(), goal: String::new() });
                }
            });
            return;
        }
        let card_w = (ui.available_width() - 40.0).min(380.0).max(240.0);
        egui::ScrollArea::vertical().drag_to_scroll(false).auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(14.0, 14.0);
                for i in 0..self.summaries.len() {
                    let s = &self.summaries[i];
                    let id = s.project.id.clone();
                    let (name, goal) = (s.project.name.clone(), s.project.goal.clone());
                    let n = (s.n_tasks, s.n_active_runs, s.n_review, s.n_blocked, s.n_open_decisions, s.n_pending_requests, s.n_unknown_runs);
                    let resp = card_frame().inner_margin(egui::Margin::same(18)).show(ui, |ui| ui.vertical(|ui| {
                        ui.style_mut().interaction.selectable_labels = false;
                        ui.set_width(card_w);
                        ui.set_min_height(192.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(clip(&one_line(&name), 30)).size(18.0).family(bold_family()).color(CREAM()));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| dim_id(ui, &id));
                        });
                        ui.label(RichText::new(if goal.trim().is_empty() { "No goal set yet".to_string() } else { clip(&one_line(&goal), 90) }).color(if goal.trim().is_empty() { MUTED() } else { GRAY() }));
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 26.0;
                            stat(ui, n.0, "tasks", TEXT());
                            stat(ui, n.1, "live agents", GREEN());
                            stat(ui, n.2, "in review", PURPLE());
                            stat(ui, n.3, "blocked", RED());
                        });
                        if n.4 + n.5 + n.6 > 0 {
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                if n.5 > 0 { chip(ui, &format!("{} start request(s) waiting", n.5), AMBER()); }
                                if n.4 > 0 { chip(ui, &format!("{} decision(s) open", n.4), AMBER()); }
                                if n.6 > 0 { chip(ui, &format!("{} run(s) unknown", n.6), PURPLE()); }
                            });
                        }
                    }));
                    let r = ui.interact(resp.response.rect, egui::Id::new(("proj", &id)), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if r.hovered() {
                        ui.painter().rect_stroke(resp.response.rect, egui::CornerRadius::same(10), egui::Stroke::new(1.0_f32, ACCENT()), egui::StrokeKind::Inside);
                    }
                    if r.clicked() {
                        self.acts.push(Action::OpenProject(id));
                    }
                }
            });
        });
    }

    // ----------------------------------------------------------------- board
    pub fn view_board(&mut self, ui: &mut egui::Ui) {
        let Some(pd) = self.pd.take() else {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("No project selected").size(18.0));
                if primary(ui, "Choose a project").clicked() {
                    self.acts.push(Action::Go(View::Projects));
                }
            });
            return;
        };
        ui.add_space(8.0);
        self.board_header(ui, &pd);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            for (i, label) in [(0u8, it(I_BOARD, "Board")), (1u8, it(I_EYE, "Overview"))] {
                if tab(ui, &label, self.proj_tab == i).clicked() {
                    self.proj_tab = i;
                }
                ui.add_space(12.0);
            }
        });
        ui.add_space(8.0);
        if self.proj_tab == 1 {
            self.view_overview(ui, &pd);
            self.pd = Some(pd);
            return;
        }
        self.board_attention(ui, &pd);
        // Kanban columns
        if (self.card_h_next - self.card_h).abs() > 0.5 && self.card_h_next > 0.0 {
            self.card_h = self.card_h_next;
            ui.ctx().request_repaint();
        }
        self.card_h_next = 0.0;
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
            v.sort_by_key(|c| std::cmp::Reverse((c.task.status == TaskStatus::Blocked) as u8 + needs_you(c)));
            cols.push((lane, v));
        }
        self.handle_board_keys(&cols);
        ui.add_space(4.0);
        if width_class(ui.ctx()) == Width::Narrow {
            if let Some(sel) = &self.sel_task {
                if let Some((s, _)) = cols.iter().find(|(_, cs)| cs.iter().any(|c| &c.task.id == sel)) {
                    self.board_lane = *s;
                }
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for (status, cards) in &cols {
                    let on = self.board_lane == *status;
                    let text = RichText::new(format!("{}  {}", lane_label(*status), cards.len())).size(12.5).color(if on { BG() } else { task_color(*status) });
                    let b = egui::Button::new(text)
                        .fill(if on { task_color(*status) } else { LANE() })
                        .stroke(egui::Stroke::new(1.0_f32, if on { task_color(*status) } else { BORDER() }))
                        .corner_radius(egui::CornerRadius::same(16));
                    if ui.add(b).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        self.board_lane = *status;
                    }
                }
            });
            ui.add_space(6.0);
            let lane = self.board_lane;
            let cards: Vec<&TaskCard> = cols.iter().find(|(s, _)| *s == lane).map(|(_, c)| c.clone()).unwrap_or_default();
            egui::ScrollArea::vertical().drag_to_scroll(false).id_salt("lane_narrow").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                if cards.is_empty() {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| ui.label(dim(format!("No tasks in {}", lane.label()))));
                }
                for c in cards {
                    self.card_ui(ui, c);
                }
            });
            self.pd = Some(pd);
            return;
        }
        let avail = ui.available_width();
        let wide = avail >= cols.len() as f32 * 255.0 + (cols.len() as f32 - 1.0) * 12.0 + 8.0;
        let height = ui.available_height();
        if wide {
            // Columns side by side; the whole board scrolls as one (no per-column scrollbars).
            let col_w = ((avail - (cols.len() as f32 - 1.0) * 12.0 - 8.0) / cols.len() as f32).clamp(255.0, 420.0);
            egui::ScrollArea::vertical().drag_to_scroll(false).id_salt("board_all").auto_shrink([false, false]).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    for (status, cards) in cols.iter() {
                        ui.allocate_ui_with_layout(egui::vec2(col_w, 0.0), Layout::top_down(Align::LEFT), |ui| {
                            ui.set_width(col_w);
                            egui::Frame::new().fill(LANE()).corner_radius(egui::CornerRadius::same(14)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                                ui.set_width(col_w - 20.0);
                                ui.set_min_height(height - 24.0);
                                self.lane_header(ui, *status, cards.len());
                                ui.add_space(4.0);
                                ui.spacing_mut().item_spacing.y = 10.0;
                                if cards.is_empty() {
                                    ui.add_space(14.0);
                                    ui.vertical_centered(|ui| ui.label(dim("No tasks")));
                                }
                                for c in cards {
                                    self.card_ui(ui, c);
                                }
                            });
                        });
                    }
                });
            });
        } else {
            // Half-width tiles: lanes are stacked as rows, cards flow in a grid; one scroll for everything.
            let usable = avail - 44.0;
            let per_row = ((usable + 10.0) / 290.0).floor().max(1.0) as usize;
            let card_w = ((usable + 10.0) / per_row as f32 - 10.0).max(240.0);
            egui::ScrollArea::vertical().drag_to_scroll(false).id_salt("board_rows").auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(avail - 8.0);
                for (status, cards) in cols.iter() {
                    if cards.is_empty() {
                        // empty lanes shrink to one slim line
                        ui.horizontal(|ui| {
                            ui.add_space(6.0);
                            self.lane_header(ui, *status, 0);
                            ui.label(dim("no tasks"));
                        });
                        ui.add_space(4.0);
                        continue;
                    }
                    egui::Frame::new().fill(LANE()).corner_radius(egui::CornerRadius::same(14)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
                        ui.set_width(avail - 28.0);
                        let page_size = per_row * 2;
                        let paged = cards.len() > page_size;
                        let pages = (cards.len() + page_size - 1) / page_size;
                        let key = status.as_str();
                        let page = (*self.lane_page.get(key).unwrap_or(&0)).min(pages.saturating_sub(1));
                        let mut new_page = page;
                        ui.horizontal(|ui| {
                            self.lane_header(ui, *status, cards.len());
                            if paged {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    no_select(ui, |ui| {
                                        let next = ui.add_enabled(page + 1 < pages, egui::Button::new(RichText::new(ic(I_NEXT).to_string() + if ic(I_NEXT).is_empty() { ">" } else { "" })).fill(LANE()));
                                        if next.clicked() { new_page = page + 1; }
                                        let lo = page * page_size + 1;
                                        let hi = ((page + 1) * page_size).min(cards.len());
                                        ui.label(dim(format!("{lo}-{hi} of {}", cards.len())));
                                        let prev = ui.add_enabled(page > 0, egui::Button::new(RichText::new(ic(I_BACK).to_string() + if ic(I_BACK).is_empty() { "<" } else { "" })).fill(LANE()));
                                        if prev.clicked() { new_page = page - 1; }
                                    });
                                });
                            }
                        });
                        if new_page != page {
                            self.lane_page.insert(key, new_page);
                        }
                        ui.add_space(4.0);
                        ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
                        let shown: &[&TaskCard] = if paged { &cards[page * page_size..((page + 1) * page_size).min(cards.len())] } else { &cards[..] };
                        for row in shown.chunks(per_row) {
                            ui.horizontal_top(|ui| {
                                for c in row {
                                    ui.vertical(|ui| {
                                        ui.set_width(card_w);
                                        self.card_ui(ui, c);
                                    });
                                }
                            });
                        }
                    });
                    ui.add_space(8.0);
                }
            });
        }
        self.pd = Some(pd);
    }

    fn lane_header(&self, ui: &mut egui::Ui, status: TaskStatus, n: usize) {
        no_select(ui, |ui| ui.horizontal(|ui| {
            dot(ui, task_color(status));
            ui.label(RichText::new(lane_label(status)).family(bold_family()).size(13.5).color(CREAM()));
            ui.label(RichText::new(n.to_string()).color(MUTED()));
        }));
    }

    fn view_overview(&mut self, ui: &mut egui::Ui, pd: &ProjectData) {
        egui::ScrollArea::vertical().drag_to_scroll(false).id_salt("overview").auto_shrink([false, false]).show(ui, |ui| {
            let wide = ui.available_width() > 900.0;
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
                    ui.spacing_mut().item_spacing.x = 28.0;
                    for (s, col) in [(TaskStatus::Backlog, MUTED()), (TaskStatus::Ready, BLUE()), (TaskStatus::InProgress, AMBER()), (TaskStatus::Review, PURPLE()), (TaskStatus::Blocked, RED()), (TaskStatus::Done, GREEN())] {
                        stat(ui, pd.cards.iter().filter(|c| c.task.status == s).count(), s.label(), col);
                    }
                });
            });
            ui.add_space(10.0);
            ui.columns(if wide { 2 } else { 1 }, |cols| {
                let (left, right) = if wide { let (a, b) = cols.split_at_mut(1); (&mut a[0], Some(&mut b[0])) } else { (&mut cols[0], None) };
                section(left, "Goal", &mut |ui| {
                    copyable(ui, if pd.project.goal.trim().is_empty() { "Not set. Use Project > Edit goal & architecture.".to_string() } else { pd.project.goal.clone() });
                });
                left.add_space(10.0);
                section(left, "Architecture", &mut |ui| {
                    copyable(ui, if pd.project.architecture.trim().is_empty() { "Not set.".to_string() } else { pd.project.architecture.clone() });
                });
                left.add_space(10.0);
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
                if wide { right.add_space(0.0); } else { right.add_space(10.0); }
                section(right, "Decisions", &mut |ui| {
                    if pd.decisions.is_empty() {
                        ui.label(dim("No decisions recorded yet."));
                    }
                    for d in pd.decisions.iter().rev().take(8) {
                        ui.horizontal_wrapped(|ui| {
                            let (txt, col) = match d.status { DecisionStatus::Open => ("open", AMBER()), DecisionStatus::Decided => ("decided", GREEN()), DecisionStatus::Superseded => ("superseded", MUTED()) };
                            chip(ui, txt, col);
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
                right.add_space(10.0);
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
                right.add_space(10.0);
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

    fn board_header(&mut self, ui: &mut egui::Ui, pd: &ProjectData) {
        if width_class(ui.ctx()) == Width::Narrow {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(one_line(&pd.project.name)).size(22.0).family(bold_family()).color(CREAM()));
            });
            if !pd.project.goal.trim().is_empty() {
                ui.label(RichText::new(clip(&one_line(&pd.project.goal), 120)).color(GRAY()));
            }
            ui.horizontal_wrapped(|ui| {
                if primary(ui, &it(I_PLUS, "Task")).clicked() {
                    self.dialog = Some(Dialog::NewTask { project: pd.project.id.clone(), f: TaskForm::default() });
                }
                self.project_menu(ui, pd);
            });
            return;
        }
        if short_height(ui.ctx()) {
            ui.horizontal(|ui| {
                ui.label(RichText::new(one_line(&pd.project.name)).size(20.0).family(bold_family()).color(CREAM()));
                if !pd.project.goal.trim().is_empty() {
                    ui.label(RichText::new(clip(&one_line(&pd.project.goal), 70)).color(MUTED())).on_hover_text(pd.project.goal.clone());
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary(ui, &it(I_PLUS, "Task")).on_hover_text("New task (N)").clicked() {
                        self.dialog = Some(Dialog::NewTask { project: pd.project.id.clone(), f: TaskForm::default() });
                    }
                    self.project_menu(ui, pd);
                });
            });
            return;
        }
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(one_line(&pd.project.name)).size(26.0).family(bold_family()).color(CREAM()));
                    dim_id(ui, &pd.project.id);
                });
                let goal = if pd.project.goal.trim().is_empty() { "No goal set. Use Edit to describe what this project should achieve.".to_string() } else { clip(&one_line(&pd.project.goal), 140) };
                ui.label(RichText::new(goal).color(GRAY()));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary(ui, &it(I_PLUS, "New task")).on_hover_text("N").clicked() {
                    self.dialog = Some(Dialog::NewTask { project: pd.project.id.clone(), f: TaskForm::default() });
                }
                self.project_menu(ui, pd);
                ui.add_space(8.0);
                // where the work happens
                let mut where_ = vec![];
                for r in &pd.repos {
                    let exists = std::path::Path::new(&r.path).exists();
                    where_.push((it(I_BRANCH, &r.label), if exists { MUTED() } else { RED() }, r.path.clone()));
                }
                for f in &pd.folders {
                    where_.push((it(I_FOLDER, std::path::Path::new(&f.path).file_name().and_then(|s| s.to_str()).unwrap_or("folder")), MUTED(), f.path.clone()));
                }
                for (label, col, path) in where_.into_iter().rev() {
                    ui.label(RichText::new(label).color(col).size(12.5)).on_hover_text(path);
                }
            });
        });
        if !pd.project.architecture.trim().is_empty() {
            egui::CollapsingHeader::new(RichText::new("Architecture").color(MUTED()).size(12.5)).show(ui, |ui| {
                ui.label(pd.project.architecture.clone());
            });
        }
    }

    fn project_menu(&mut self, ui: &mut egui::Ui, pd: &ProjectData) {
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

    fn board_attention(&mut self, ui: &mut egui::Ui, pd: &ProjectData) {
        if let Some(e) = &self.load_error {
            banner(ui, RED(), |ui| ui.label(format!("Could not read: {e}")));
        }
        let open: Vec<&Decision> = pd.decisions.iter().filter(|d| d.status == DecisionStatus::Open).collect();
        let n_items = pd.requests.len() + open.len() + self.overlaps.len();
        if n_items == 0 {
            return;
        }
        {
            let conflicts = self.overlaps.iter().filter(|o| o.merge_check.as_ref().and_then(|m| m.clean) == Some(false)).count();
            let col = if conflicts > 0 { RED() } else { AMBER() };
            let mut toggle = false;
            banner(ui, col, |ui| {
                ui.label(RichText::new(it(I_WARN, "Needs attention")).color(col).strong());
                if !pd.requests.is_empty() { chip(ui, &format!("{} start request", pd.requests.len()), AMBER()); }
                if !open.is_empty() { chip(ui, &format!("{} decision", open.len()), AMBER()); }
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
            ui.spacing_mut().item_spacing.y = 5.0;
            let more_req = pd.requests.len().saturating_sub(2);
            let more_dec = open.len().saturating_sub(2);
            for r in pd.requests.iter().take(2) {
                let title = pd.cards.iter().find(|c| c.task.id == r.task_id).map(|c| c.task.title.clone()).unwrap_or_default();
                banner(ui, AMBER(), |ui| {
                    ui.label(RichText::new(it(I_PLAY, "Start request")).color(AMBER()).strong());
                    ui.label(format!("{} wants to start a Pi run for \"{}\"", r.requested_by, clip(&one_line(&title), 48)));
                    if primary(ui, "Review & approve").clicked() {
                        self.acts.push(Action::PrepareStart { task_id: r.task_id.clone(), request: Some(r.id.clone()) });
                    }
                    if link_btn(ui, "Reject").clicked() {
                        self.acts.push(Action::RejectRequest(r.id.clone()));
                    }
                });
            }
            if more_req > 0 {
                ui.label(dim(format!("+ {more_req} more start request(s) - see Agents")));
            }
            for d in open.iter().take(2) {
                banner(ui, AMBER(), |ui| {
                    ui.label(RichText::new(it(I_GAVEL, "Decision needed")).color(AMBER()).strong());
                    ui.label(clip(&one_line(&d.title), 90));
                    if ghost(ui, "Decide").clicked() {
                        self.dialog = Some(Dialog::Decide { id: d.id.clone(), title: d.title.clone(), outcome: String::new() });
                    }
                });
            }
            if more_dec > 0 {
                ui.label(dim(format!("+ {more_dec} more open decision(s)")));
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

    fn card_ui(&mut self, ui: &mut egui::Ui, c: &TaskCard) {
        let t = &c.task;
        let selected = self.sel_task.as_deref() == Some(&t.id);
        let mut frame = card_frame();
        if selected {
            frame = frame.fill(CARD_HOVER()).stroke(egui::Stroke::new(1.5_f32, ACCENT()));
        }
        // accent = the most important signal on the card
        let accent = match (&c.run, t.status) {
            (_, TaskStatus::Blocked) => RED(),
            (Some(r), _) if r.status.is_active() || matches!(r.status, RunStatus::Failed | RunStatus::Interrupted) => run_color(r.status),
            _ if c.report_state == ReportState::Missing => RED(),
            _ => task_color(t.status),
        };
        let min_h = (self.card_h - 24.0).max(0.0);
        let resp = frame.show(ui, |ui| {
            ui.style_mut().interaction.selectable_labels = false; // cards are clickable chrome
            ui.set_width(ui.available_width());
            ui.set_min_height(min_h);
            // row 1: type + flags
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(mono(t.task_type.as_str().to_uppercase()).size(10.5));
                match t.status {
                    TaskStatus::Blocked => { chip(ui, "BLOCKED", RED()); }
                    _ => {}
                }
                if !c.blocked_dependencies.is_empty() {
                    chip(ui, &it(I_LINK, &format!("waits for {}", c.blocked_dependencies.len())), AMBER());
                }
                if c.open_decisions > 0 {
                    chip(ui, &it(I_GAVEL, "decision"), AMBER());
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(dim(ago(&t.status_changed_at))).on_hover_text("time of the last recorded status change");
                });
            });
            // title
            let title = ui.add(egui::Label::new(RichText::new(one_line(&t.title)).size(14.5).color(CREAM())).wrap().sense(egui::Sense::click()));
            if title.double_clicked() {
                self.acts.push(Action::OpenTask(t.id.clone()));
            } else if title.clicked() {
                self.sel_task = Some(t.id.clone());
            }
            // agent / run line: assignment + technical status + cage
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                match &c.run {
                    Some(r) => {
                        dot(ui, run_color(r.status));
                        ui.label(RichText::new(format!("Pi: {}", run_label(r.status))).size(12.5).color(run_color(r.status)));
                        ui.label(RichText::new(format!(" {} ", if r.caged { ic(I_LOCK) } else { ic(I_UNLOCK) })).color(if r.caged { MUTED() } else { RED() })).on_hover_text(if r.caged { "caged run" } else { "UNCAGED run" });
                        if !r.caged {
                            ui.label(RichText::new("uncaged").size(12.0).color(RED()));
                        }
                    }
                    None => {
                        ui.label(RichText::new(it(I_USER, "no agent")).size(12.5).color(MUTED()));
                    }
                }
                if c.run.is_some() || c.report_state != ReportState::None {
                    ui.label(RichText::new(match c.report_state {
                        ReportState::FinalReceived => it(I_FILE, "report sent"),
                        ReportState::Missing => it(I_WARN, "ended without report"),
                        ReportState::Rejected => it(I_WARN, "report invalid"),
                        ReportState::Pending => it(I_CLOCK, "no report yet"),
                        ReportState::None => String::new(),
                    }).size(12.0).color(report_color(c.report_state)));
                }
            });
            // what needs attention
            if t.status == TaskStatus::Blocked && !t.blocked_reason.is_empty() {
                ui.label(RichText::new(it(I_BAN, &clip(&one_line(&t.blocked_reason), 90))).size(12.5).color(RED()));
            } else if let Some(a) = &c.attention {
                ui.label(RichText::new(it(I_WARN, &clip(&one_line(a), 90))).size(12.5).color(AMBER()));
            }
            if t.status == TaskStatus::Review && !c.issues.is_empty() {
                ui.label(RichText::new(format!("{} open evidence issue(s)", c.issues.len())).size(12.5).color(AMBER()));
            }
            // actions: one primary, rest in a menu
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let active = c.run.as_ref().map(|r| r.status.is_active()).unwrap_or(false);
                if t.status == TaskStatus::Backlog && link_btn(ui, &it(I_BOLT, "Define with Hermes")).clicked() {
                    self.acts.push(Action::Hermes(agentboard_core::hermes::HermesMode::Task(t.id.clone())));
                }
                if matches!(t.status, TaskStatus::Ready | TaskStatus::InProgress) && !active {
                    if link_btn(ui, &it(I_PLAY, "Start Pi")).clicked() {
                        self.acts.push(Action::PrepareStart { task_id: t.id.clone(), request: None });
                    }
                }
                if let Some(r) = &c.run {
                    if r.status.is_active() && link_btn(ui, &it(I_TERM, "Terminal")).clicked() {
                        self.acts.push(Action::OpenTerminal(r.id.clone()));
                    }
                }
                if link_btn(ui, &it(I_EYE, "Open")).clicked() {
                    self.acts.push(Action::OpenTask(t.id.clone()));
                }
                let mv = moves(t.status);
                if !mv.is_empty() {
                    ui.menu_button(RichText::new(it(I_NEXT, "Move")).size(12.5).color(GRAY()), |ui| {
                        for (label, to) in mv {
                            if ui.button(label).clicked() {
                                self.card_move(&t.id, to);
                                ui.close_menu();
                            }
                        }
                    });
                }
            });
        });
        accent_bar(ui, resp.response.rect, accent);
        self.card_h_next = self.card_h_next.max(resp.response.rect.height());
    }

    // ---------------------------------------------------------------- agents
    pub fn view_agents(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.vertical(|ui| page_header(ui, "Agents", "Each entry is one Pi session. Closing its terminal window does NOT stop it: use \"...\" > Stop run. Idle sessions cost nothing."));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.checkbox(&mut self.show_done, "Show ended runs");
            });
        });
        ui.add_space(10.0);
        let runs = self.board.list_runs(None, false).unwrap_or_default();
        let reqs = self.board.list_start_requests(None, true).unwrap_or_default();
        egui::ScrollArea::vertical().drag_to_scroll(false).auto_shrink([false, false]).show(ui, |ui| {
            for r in &reqs {
                let title = self.board.get_task(&r.task_id).map(|t| t.title).unwrap_or_default();
                banner(ui, AMBER(), |ui| {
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
            if runs.is_empty() {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| ui.label(dim("No runs yet. Start one from a task card.")));
            }
            let show_done = self.show_done;
            let (live, ended): (Vec<&Run>, Vec<&Run>) = runs.iter().partition(|r| r.status.is_active());
            if !live.is_empty() {
                caption(ui, &format!("Open Pi sessions  ({})", live.len()));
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
                        ui.label(RichText::new(clip(&one_line(&r.status_note), 150)).size(12.5).color(if r.status.is_active() { GRAY() } else { MUTED() }));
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
                    } else if ghost(ui, &it(I_TERM, "Terminal")).clicked() {
                        self.acts.push(Action::OpenTerminal(r.id.clone()));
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
                    if primary(ui, &it(I_TERM, "Terminal")).clicked() {
                        self.acts.push(Action::OpenTerminal(r.id.clone()));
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
        ui.add_space(6.0);
    }

    pub fn run_controls(&mut self, ui: &mut egui::Ui, r: &Run) {
        if r.status.is_active() {
            if ui.button(it(I_STOP, "Stop run")).on_hover_text("Ask the runner to stop Pi (signal only after verifying the process identity)").clicked() {
                self.acts.push(Action::StopRun(r.id.clone()));
                ui.close_menu();
            }
            if ui.button(it(I_FLAG, "Mark as interrupted / unknown...")).clicked() {
                self.dialog = Some(Dialog::MarkRun { run_id: r.id.clone(), status: RunStatus::Interrupted, reason: String::new(), force: false });
                ui.close_menu();
            }
        } else if ui.button(it(I_CROSS, "Close tmux window")).on_hover_text("Kills the finished tmux session; Pi's session log stays in the run directory").clicked() {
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
            egui::Grid::new(("permgrid", &r.id)).num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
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
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.vertical(|ui| page_header(ui, "Settings & environment", "Read-only checks. AgentBoard never changes system security settings for you."));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary(ui, &it(I_REFRESH, "Re-run checks")).clicked() {
                    self.acts.push(Action::RunDoctor);
                }
                if ghost(ui, &it(I_EXPORT, "Backup database")).clicked() {
                    self.acts.push(Action::BackupDb);
                }
            });
        });
        ui.add_space(10.0);
        egui::ScrollArea::vertical().drag_to_scroll(false).auto_shrink([false, false]).show(ui, |ui| {
            panel_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                caption(ui, "Locations");
                egui::Grid::new("paths").num_columns(2).spacing([18.0, 5.0]).show(ui, |ui| {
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
                egui::Grid::new("policy").num_columns(2).spacing([18.0, 5.0]).show(ui, |ui| {
                    let row = |ui: &mut egui::Ui, k: &str, v: bool, good_when: bool| {
                        ui.label(dim(k));
                        ui.label(RichText::new(if v { "yes" } else { "no" }).color(if v == good_when { GREEN() } else { AMBER() }));
                        ui.end_row();
                    };
                    row(ui, "Cage required", self.cfg.cage.required, true);
                    row(ui, "Network inside the cage", self.cfg.cage.network, false);
                    row(ui, "Agents may start runs without asking", self.cfg.permissions.allow_noninteractive_start, false);
                });
                ui.add_space(6.0);
                let mut on = self.cfg.permissions.allow_noninteractive_start;
                if ui.checkbox(&mut on, "Let Hermes start caged Pi runs without asking me").changed() {
                    self.acts.push(Action::SetStandingStart(on));
                }
                ui.label(dim("Off: every start needs your OK in this window. On: Hermes starts runs of well-defined tasks on his own, still isolated (cage). Uncaged starts always need you. Merging and 'done' always need you."));
            });
            ui.add_space(10.0);
            if let Some(checks) = &self.doctor {
                panel_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    caption(ui, "Environment checks");
                    egui::Grid::new("checks").num_columns(3).spacing([14.0, 7.0]).show(ui, |ui| {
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
