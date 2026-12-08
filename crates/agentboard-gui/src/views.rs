use crate::app::*;
use crate::state::*;
use crate::theme::*;
use agentboard_core::model::*;
use agentboard_core::overview::{ReportState, TaskCard};
use agentboard_core::util::{ago, clip, one_line};
use eframe::egui::{self, Align, Layout, RichText};

pub fn moves(s: TaskStatus) -> Vec<(&'static str, TaskStatus)> {
    match s {
        TaskStatus::Backlog => vec![("Mark ready", TaskStatus::Ready)],
        TaskStatus::Ready => vec![("Begin work", TaskStatus::InProgress)],
        TaskStatus::InProgress => vec![("Request review", TaskStatus::Review), ("Block", TaskStatus::Blocked)],
        TaskStatus::Review => vec![("Back to work", TaskStatus::InProgress), ("Approve as done", TaskStatus::Done)],
        TaskStatus::Blocked => vec![("Unblock", TaskStatus::Ready), ("Resume work", TaskStatus::InProgress)],
        TaskStatus::Done => vec![],
    }
}

impl App {
    pub fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("AgentBoard");
            ui.separator();
            let pname = self.pd.as_ref().map(|p| p.project.name.clone());
            for (v, label) in [(View::Projects, "Projects (1)"), (View::Board, "Board (2)"), (View::Agents, "Agents (3)"), (View::Settings, "Settings (4)")] {
                let mut text = label.to_string();
                if v == View::Board {
                    if let Some(n) = &pname {
                        text = format!("Board: {} (2)", clip(&one_line(n), 24));
                    }
                }
                let cur = self.view == v || (v == View::Board && self.view == View::Task);
                if ui.selectable_label(cur, text).clicked() {
                    if v == View::Board && self.project_id.is_none() {
                        self.acts.push(Action::Go(View::Projects));
                    } else {
                        self.acts.push(Action::Go(v));
                    }
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("?").on_hover_text("Keyboard shortcuts").clicked() {
                    self.dialog = Some(Dialog::Help);
                }
                if ui.button("Refresh (R)").clicked() {
                    self.acts.push(Action::Refresh);
                }
                let unknown: usize = self.summaries.iter().map(|s| s.n_unknown_runs).sum();
                if unknown > 0 {
                    chip(ui, &format!("{unknown} run(s) with UNKNOWN state"), PURPLE);
                }
                let active: usize = self.summaries.iter().map(|s| s.n_active_runs).sum();
                if active > 0 {
                    chip(ui, &format!("{active} active run(s)"), GREEN);
                }
            });
        });
    }

    // ------------------------------------------------------------------ projects
    pub fn view_projects(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Projects");
            if ui.button("New project (N)").clicked() {
                self.dialog = Some(Dialog::NewProject { name: String::new(), desc: String::new(), goal: String::new() });
            }
        });
        ui.label(dim("Projects are references to your existing folders and repositories; nothing is moved or modified."));
        ui.separator();
        if let Some(e) = &self.load_error {
            ui.colored_label(RED, format!("Could not read the board: {e}"));
        }
        if self.summaries.is_empty() {
            ui.add_space(20.0);
            ui.label("No projects yet. Create one with \"New project\", then register a repository or folder inside it.");
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let ids: Vec<String> = self.summaries.iter().map(|s| s.project.id.clone()).collect();
            for (i, id) in ids.iter().enumerate() {
                let s = &self.summaries[i];
                let frame = panel_frame();
                let (name, goal, desc) = (s.project.name.clone(), s.project.goal.clone(), s.project.description.clone());
                let counts = (s.n_tasks, s.n_active_runs, s.n_unknown_runs, s.n_open_decisions, s.n_review, s.n_blocked, s.n_pending_requests);
                frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if ui.add(egui::Label::new(RichText::new(one_line(&name)).heading()).sense(egui::Sense::click())).clicked() {
                            self.acts.push(Action::OpenProject(id.clone()));
                        }
                        dim_id(ui, id);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Open").clicked() {
                                self.acts.push(Action::OpenProject(id.clone()));
                            }
                        });
                    });
                    if !desc.is_empty() {
                        ui.label(clip(&one_line(&desc), 160));
                    }
                    if !goal.is_empty() {
                        ui.label(dim(format!("Goal: {}", clip(&one_line(&goal), 200))));
                    }
                    ui.horizontal_wrapped(|ui| {
                        chip(ui, &format!("{} tasks", counts.0), GRAY);
                        if counts.1 > 0 { chip(ui, &format!("{} active runs", counts.1), GREEN); }
                        if counts.2 > 0 { chip(ui, &format!("{} UNKNOWN runs", counts.2), PURPLE); }
                        if counts.3 > 0 { chip(ui, &format!("{} open decisions", counts.3), AMBER); }
                        if counts.4 > 0 { chip(ui, &format!("{} in review", counts.4), PURPLE); }
                        if counts.5 > 0 { chip(ui, &format!("{} blocked", counts.5), RED); }
                        if counts.6 > 0 { chip(ui, &format!("{} start request(s) waiting for you", counts.6), AMBER); }
                    });
                });
            }
        });
    }

    // -------------------------------------------------------------------- board
    pub fn view_board(&mut self, ui: &mut egui::Ui) {
        let Some(pd) = self.pd.take() else {
            ui.label("No project selected.");
            if ui.button("Go to projects").clicked() {
                self.acts.push(Action::Go(View::Projects));
            }
            return;
        };
        self.board_header(ui, &pd);
        ui.separator();
        self.board_attention(ui, &pd);
        // Agents strip: active and unclear runs of this project.
        let mut right_acts = vec![];
        let active: Vec<&Run> = pd.runs.iter().filter(|r| r.status.is_active()).collect();
        if !active.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Agents").strong());
                for r in &active {
                    let title = pd.cards.iter().find(|c| c.task.id == r.task_id).map(|c| c.task.title.clone()).unwrap_or_default();
                    card_frame().inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            chip(ui, run_label(r.status), run_color(r.status));
                            if !r.caged { chip(ui, "UNCAGED", RED); }
                            ui.label(RichText::new(clip(&one_line(&title), 32)).strong());
                            if ui.small_button("Terminal").clicked() {
                                right_acts.push(Action::OpenTerminal(r.id.clone()));
                            }
                        });
                    });
                }
            });
            ui.add_space(4.0);
        }
        self.acts.extend(right_acts);
        // Kanban columns
        let mut cols: Vec<(TaskStatus, Vec<&TaskCard>)> = vec![];
        for s in TaskStatus::COLUMNS {
            cols.push((s, pd.cards.iter().filter(|c| c.task.status == s).collect()));
        }
        cols.insert(4, (TaskStatus::Blocked, pd.cards.iter().filter(|c| c.task.status == TaskStatus::Blocked).collect()));
        // keyboard selection order = visual order
        self.handle_board_keys(&cols);
        let col_w = 285.0_f32;
        egui::CentralPanel::default().frame(egui::Frame::new()).show_inside(ui, |ui| {
        let height = ui.available_height();
        egui::ScrollArea::horizontal().id_salt("board_h").auto_shrink([false, false]).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                for (i, (status, cards)) in cols.iter().enumerate() {
                    ui.allocate_ui_with_layout(egui::vec2(col_w, height), Layout::top_down(Align::LEFT), |ui| {
                        ui.set_width(col_w);
                        egui::Frame::new().fill(LANE).corner_radius(egui::CornerRadius::same(12)).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                        ui.set_min_height(height - 18.0);
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                            ui.painter().circle_filled(r.center(), 4.0, task_color(*status));
                            ui.label(RichText::new(status.label()).strong());
                            chip(ui, &format!("{}", cards.len()), GRAY);
                        });
                        ui.add_space(2.0);
                        egui::ScrollArea::vertical().id_salt(("col", i)).auto_shrink([false, false]).show(ui, |ui| {
                            ui.set_width(col_w - 30.0);
                            if cards.is_empty() {
                                ui.label(dim("empty"));
                            }
                            for c in cards {
                                self.card_ui(ui, c);
                            }
                        });
                        });
                    });
                    ui.add_space(8.0);
                }
            });
        });
        });
        self.pd = Some(pd);
    }

    fn board_header(&mut self, ui: &mut egui::Ui, pd: &ProjectData) {
        ui.horizontal(|ui| {
            ui.heading(one_line(&pd.project.name));
            dim_id(ui, &pd.project.id);
            if ui.button("Edit").clicked() {
                self.dialog = Some(Dialog::EditProject { id: pd.project.id.clone(), version: pd.project.version, name: pd.project.name.clone(), desc: pd.project.description.clone(), goal: pd.project.goal.clone(), arch: pd.project.architecture.clone() });
            }
            if ui.button("+ Task (N)").clicked() {
                self.dialog = Some(Dialog::NewTask { project: pd.project.id.clone(), f: TaskForm { ready: false, ..Default::default() } });
            }
            if ui.button("Register repo").clicked() {
                self.dialog = Some(Dialog::RegisterRepo { project: pd.project.id.clone(), path: String::new(), label: String::new(), base: String::new() });
            }
            if ui.button("Register folder").clicked() {
                self.dialog = Some(Dialog::RegisterFolder { project: pd.project.id.clone(), path: String::new() });
            }
            if ui.button("+ Decision").clicked() {
                self.dialog = Some(Dialog::NewDecision { project: pd.project.id.clone(), task: None, title: String::new(), body: String::new() });
            }
            if ui.button("Export JSON+MD").clicked() {
                self.acts.push(Action::ExportProject(pd.project.id.clone()));
            }
        });
        egui::CollapsingHeader::new("Goal, architecture, repositories").default_open(false).show(ui, |ui| {
            ui.label(RichText::new("Goal").strong());
            ui.label(if pd.project.goal.trim().is_empty() { "not set".to_string() } else { pd.project.goal.clone() });
            ui.label(RichText::new("Architecture").strong());
            ui.label(if pd.project.architecture.trim().is_empty() { "not set".to_string() } else { pd.project.architecture.clone() });
            ui.label(RichText::new("Repositories").strong());
            if pd.repos.is_empty() && pd.folders.is_empty() {
                ui.label(dim("none registered (tasks then work in an empty private workspace)"));
            }
            for r in &pd.repos {
                let exists = std::path::Path::new(&r.path).exists();
                ui.label(format!("{}  {}  {}{}", r.label, r.id, r.path, if exists { "" } else { "   (MISSING on disk)" }));
            }
            for f in &pd.folders {
                ui.label(format!("folder {}", f.path));
            }
        });
    }

    fn board_attention(&mut self, ui: &mut egui::Ui, pd: &ProjectData) {
        let open: Vec<&Decision> = pd.decisions.iter().filter(|d| d.status == DecisionStatus::Open).collect();
        let mut any = false;
        if !pd.requests.is_empty() || !open.is_empty() || !self.overlaps.is_empty() {
            panel_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().id_salt("attention").max_height(84.0).auto_shrink([false, true]).show(ui, |ui| {
                for r in &pd.requests {
                    any = true;
                    let title = pd.cards.iter().find(|c| c.task.id == r.task_id).map(|c| c.task.title.clone()).unwrap_or_default();
                    ui.horizontal(|ui| {
                        chip(ui, "START REQUEST", AMBER);
                        ui.label(format!("{} wants to start \"{}\"", r.requested_by, clip(&one_line(&title), 50)));
                        if ui.button("Review & approve").clicked() {
                            self.acts.push(Action::PrepareStart { task_id: r.task_id.clone(), request: Some(r.id.clone()) });
                        }
                        if ui.button("Reject").clicked() {
                            self.acts.push(Action::RejectRequest(r.id.clone()));
                        }
                    });
                }
                for d in &open {
                    ui.horizontal(|ui| {
                        chip(ui, "DECISION NEEDED", AMBER);
                        ui.label(clip(&one_line(&d.title), 90));
                        if ui.button("Decide").clicked() {
                            self.dialog = Some(Dialog::Decide { id: d.id.clone(), title: d.title.clone(), outcome: String::new() });
                        }
                    });
                }
                for o in &self.overlaps {
                    ui.horizontal_wrapped(|ui| {
                        chip(ui, "POSSIBLE OVERLAP", AMBER);
                        ui.label(format!("{} and {} both change {} - {}", o.task_a, o.task_b, o.files.iter().take(3).cloned().collect::<Vec<_>>().join(", "), o.note));
                    });
                }
                });
            });
        }
        if let Some(e) = &self.load_error {
            ui.colored_label(RED, format!("Could not read: {e}"));
        }
    }

    fn handle_board_keys(&mut self, cols: &[(TaskStatus, Vec<&TaskCard>)]) {
        if self.ctx.wants_keyboard_input() || self.dialog.is_some() {
            return;
        }
        let (left, right, up, down, enter, alt) = self.ctx.input(|i| {
            (
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::Enter),
                i.modifiers.alt,
            )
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
                let moves = moves(c.task.status);
                let want = if right { moves.iter().find(|(_, s)| !matches!(s, TaskStatus::InProgress) || c.task.status != TaskStatus::Review) } else { moves.iter().find(|(l, _)| l.starts_with("Back")) };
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
        if enter {
            if let Some(id) = self.sel_task.clone() {
                if cur.is_some() {
                    self.acts.push(Action::OpenTask(id));
                }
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
        let selected = self.sel_task.as_deref() == Some(&c.task.id);
        let mut frame = card_frame();
        if selected {
            frame = frame.stroke(egui::Stroke::new(1.5_f32, BLUE)).fill(CARD_HOVER);
        }
        if c.task.status == TaskStatus::Blocked {
            frame = frame.stroke(egui::Stroke::new(1.5_f32, RED));
        }
        let t = &c.task;
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                chip(ui, t.task_type.as_str(), GRAY);
                if t.status == TaskStatus::Blocked {
                    chip(ui, "BLOCKED", RED);
                }
                if !c.blocked_dependencies.is_empty() {
                    chip(ui, &format!("waits for {}", c.blocked_dependencies.len()), AMBER);
                }
                if c.open_decisions > 0 {
                    chip(ui, "decision open", AMBER);
                }
            });
            let title = ui.add(egui::Label::new(RichText::new(one_line(&t.title)).strong()).wrap().sense(egui::Sense::click()));
            if title.clicked() {
                self.sel_task = Some(t.id.clone());
            }
            if title.double_clicked() {
                self.acts.push(Action::OpenTask(t.id.clone()));
            }
            // agent / role
            match &c.run {
                Some(r) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(dim("Agent:"));
                        ui.label(RichText::new("Pi").small());
                        ui.label(dim(&r.id));
                        if r.caged { chip(ui, "caged", GRAY); } else { chip(ui, "UNCAGED", RED); }
                    });
                }
                None => {
                    ui.label(dim("Agent: none assigned"));
                }
            }
            // two separate statuses: business and technical
            ui.horizontal_wrapped(|ui| {
                ui.label(dim("Task:"));
                ui.label(RichText::new(t.status.label()).small().color(task_color(t.status)));
                ui.label(dim("Run:"));
                match &c.run {
                    Some(r) => ui.label(RichText::new(run_label(r.status)).small().color(run_color(r.status))),
                    None => ui.label(dim("no run")),
                };
            });
            if c.run.is_some() || c.report_state != ReportState::None {
                ui.label(RichText::new(c.report_state.label()).small().color(report_color(c.report_state)));
            }
            if let Some(a) = &c.attention {
                ui.label(RichText::new(format!("! {}", clip(&one_line(a), 100))).small().color(AMBER));
            }
            if t.status == TaskStatus::Blocked && !t.blocked_reason.is_empty() {
                ui.label(RichText::new(format!("blocked: {}", clip(&one_line(&t.blocked_reason), 100))).small().color(RED));
            }
            if !c.issues.is_empty() && t.status == TaskStatus::Review {
                ui.label(RichText::new(format!("{} open evidence issue(s)", c.issues.len())).small().color(AMBER));
            }
            ui.label(dim(format!("status changed {}", ago(&t.status_changed_at))));
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("Open").clicked() {
                    self.acts.push(Action::OpenTask(t.id.clone()));
                }
                let active = c.run.as_ref().map(|r| r.status.is_active()).unwrap_or(false);
                if matches!(t.status, TaskStatus::Ready | TaskStatus::InProgress) && !active && ui.small_button("Start Pi...").clicked() {
                    self.acts.push(Action::PrepareStart { task_id: t.id.clone(), request: None });
                }
                if let Some(r) = &c.run {
                    if ui.small_button("Terminal").clicked() {
                        self.acts.push(Action::OpenTerminal(r.id.clone()));
                    }
                }
                let mv = moves(t.status);
                if !mv.is_empty() {
                    ui.menu_button("Move", |ui| {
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
    }

    // -------------------------------------------------------------------- agents
    pub fn view_agents(&mut self, ui: &mut egui::Ui) {
        ui.heading("Agent runs");
        ui.label(dim("All runs across projects. A running process is not the same as productive work; finished is not the same as done."));
        ui.checkbox(&mut self.show_done, "Show ended runs");
        ui.separator();
        let runs = self.board.list_runs(None, false).unwrap_or_default();
        let reqs = self.board.list_start_requests(None, true).unwrap_or_default();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for r in &reqs {
                let title = self.board.get_task(&r.task_id).map(|t| t.title).unwrap_or_default();
                ui.horizontal(|ui| {
                    chip(ui, "START REQUEST", AMBER);
                    ui.label(format!("{} wants to start \"{}\"", r.requested_by, clip(&one_line(&title), 50)));
                    if ui.button("Review & approve").clicked() {
                        self.acts.push(Action::PrepareStart { task_id: r.task_id.clone(), request: Some(r.id.clone()) });
                    }
                    if ui.button("Reject").clicked() {
                        self.acts.push(Action::RejectRequest(r.id.clone()));
                    }
                });
            }
            if runs.is_empty() {
                ui.label("No runs yet. Start one from a task (\"Start Pi...\").");
            }
            let show_done = self.show_done;
            for r in runs.iter().filter(|r| show_done || r.status.is_active()) {
                self.run_row(ui, r);
            }
        });
    }

    fn run_row(&mut self, ui: &mut egui::Ui, r: &Run) {
        let task = self.board.get_task(&r.task_id).ok();
        let proj = self.board.get_project(&r.project_id).map(|p| p.name).unwrap_or_default();
        panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                chip(ui, run_label(r.status), run_color(r.status));
                if r.caged { chip(ui, "cage ACTIVE", GREEN); } else { chip(ui, "NO CAGE", RED); }
                if r.caged && r.permissions["network"] == serde_json::json!(true) { chip(ui, "network", GRAY); }
                ui.label(RichText::new(task.as_ref().map(|t| one_line(&t.title)).unwrap_or_default()).strong());
                ui.label(dim(format!("{} | {} | {}", clip(&one_line(&proj), 24), r.id, r.model.clone().unwrap_or_else(|| "default model".into()))));
            });
            ui.label(dim(format!(
                "started {} | last recorded event {} | agent signal: {}{}{}",
                r.started_at.as_deref().map(ago).unwrap_or_else(|| "-".into()),
                r.last_event_at.as_deref().map(ago).unwrap_or_else(|| "none".into()),
                r.activity,
                r.exit_code.map(|c| format!(" | exit code {c}")).unwrap_or_default(),
                if r.status_note.is_empty() { String::new() } else { format!(" | {}", clip(&one_line(&r.status_note), 100)) },
            )));
            self.permissions_ui(ui, r);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Open / reconnect terminal").clicked() {
                    self.acts.push(Action::OpenTerminal(r.id.clone()));
                }
                if ui.button("Task").clicked() {
                    self.acts.push(Action::OpenTask(r.task_id.clone()));
                }
                self.run_controls(ui, r);
            });
        });
    }

    pub fn run_controls(&mut self, ui: &mut egui::Ui, r: &Run) {
        if r.status.is_active() {
            if ui.button("Stop").on_hover_text("Ask the runner to stop Pi (signal only sent after verifying the process identity)").clicked() {
                self.acts.push(Action::StopRun(r.id.clone()));
            }
            if ui.button("Mark...").on_hover_text("Record an unclear run as interrupted or unknown").clicked() {
                self.dialog = Some(Dialog::MarkRun { run_id: r.id.clone(), status: RunStatus::Interrupted, reason: String::new(), force: false });
            }
        } else if ui.button("Close tmux window").on_hover_text("Kills the finished tmux session (output stays in Pi's session log)").clicked() {
            self.acts.push(Action::CloseSession(r.id.clone()));
        }
        if ui.button("Copy attach command").clicked() {
            self.acts.push(Action::CopyAttach(r.id.clone()));
        }
    }

    pub fn permissions_ui(&mut self, ui: &mut egui::Ui, r: &Run) {
        let plan: Option<agentboard_core::cage::CagePlan> = serde_json::from_value(r.permissions.clone()).ok();
        egui::CollapsingHeader::new(RichText::new("Permissions of this run").small()).id_salt(("perm", &r.id)).show(ui, |ui| {
            let Some(p) = plan else {
                ui.label("permissions not recorded");
                return;
            };
            ui.label(format!("Cage: {}", if p.caged { "ACTIVE (bubblewrap)" } else { "NONE - this run was started UNCAGED" }));
            ui.label(format!("Network: {}", if p.network { "yes (anything readable in the cage could be sent out)" } else { "no" }));
            ui.label(format!("Workspace (writable): {}", p.workdir));
            ui.label(format!("Git metadata: {}", p.git_metadata));
            ui.label(format!("Devices: {}", p.devices));
            ui.label(format!("Processes: {}", p.processes));
            ui.label(format!("Needs your approval: {}", p.needs_user_approval.join("; ")));
            for w in &p.warnings {
                ui.colored_label(AMBER, format!("warning: {w}"));
            }
            if !p.mounts.is_empty() {
                ui.label(RichText::new("Mounts").strong());
                for m in &p.mounts {
                    ui.label(RichText::new(format!("{}  {}{}   ({})", if m.writable { "rw" } else { "ro" }, m.inside, if m.credential { "   [CREDENTIALS]" } else { "" }, m.why)).small().monospace());
                }
            }
        });
    }

    // ------------------------------------------------------------------ settings
    pub fn view_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Settings & environment");
        ui.horizontal(|ui| {
            if ui.button("Re-run checks").clicked() {
                self.acts.push(Action::RunDoctor);
            }
            if ui.button("Backup database").clicked() {
                self.acts.push(Action::BackupDb);
            }
        });
        ui.separator();
        ui.label(format!("Config file: {}", self.cfg.source.as_ref().map(|p| p.display().to_string()).unwrap_or_default()));
        ui.label(format!("Database:    {}", self.cfg.db_path().display()));
        ui.label(format!("Runs:        {}", self.cfg.runs_dir().display()));
        ui.label(format!("Worktrees:   {}", self.cfg.worktree_root().display()));
        ui.label(format!("Exports:     {}", self.cfg.exports_dir().display()));
        ui.label(format!("Cage required: {}   network in cage: {}   standing permission for non-interactive start: {}", self.cfg.cage.required, self.cfg.cage.network, self.cfg.permissions.allow_noninteractive_start));
        ui.label(dim("Edit the TOML file to change these; AgentBoard never changes system security settings for you."));
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if let Some(checks) = &self.doctor {
                for c in checks {
                    let (mark, col) = match c.status {
                        "ok" => ("ok", GREEN),
                        "warn" => ("warning", AMBER),
                        _ => ("FAILED", RED),
                    };
                    ui.horizontal_wrapped(|ui| {
                        chip(ui, mark, col);
                        ui.label(RichText::new(&c.name).strong());
                        ui.label(one_line(&c.detail));
                    });
                }
            }
        });
    }
}

pub fn dim_id(ui: &mut egui::Ui, id: &str) {
    ui.label(dim(id));
}
