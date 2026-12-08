use crate::app::*;
use crate::theme::*;
use agentboard_core::model::*;
use agentboard_core::util::one_line;
use eframe::egui::{self, RichText};

pub enum Outcome {
    Keep,
    Cancel,
    Commit,
}

fn multiline(ui: &mut egui::Ui, label: &str, text: &mut String, rows: usize) {
    ui.label(label);
    ui.add(egui::TextEdit::multiline(text).desired_rows(rows).desired_width(f32::INFINITY));
}

fn buttons(ui: &mut egui::Ui, ok_label: &str, enabled: bool) -> Outcome {
    let mut out = Outcome::Keep;
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.add_enabled(enabled, egui::Button::new(RichText::new(ok_label).strong())).clicked() {
            out = Outcome::Commit;
        }
        if ui.button("Cancel (Esc)").clicked() {
            out = Outcome::Cancel;
        }
    });
    out
}

fn task_form(ui: &mut egui::Ui, f: &mut TaskForm, repos: &[Repository], creating: bool) {
    ui.label("Title");
    ui.text_edit_singleline(&mut f.title);
    ui.horizontal(|ui| {
        ui.label("Type");
        egui::ComboBox::from_id_salt("ttype").selected_text(TaskType::ALL[f.task_type].as_str()).show_ui(ui, |ui| {
            for (i, t) in TaskType::ALL.iter().enumerate() {
                ui.selectable_value(&mut f.task_type, i, t.as_str());
            }
        });
        ui.label("Repository");
        let cur = f.repo.as_ref().and_then(|id| repos.iter().find(|r| &r.id == id)).map(|r| r.label.clone()).unwrap_or_else(|| "none".into());
        egui::ComboBox::from_id_salt("trepo").selected_text(cur).show_ui(ui, |ui| {
            ui.selectable_value(&mut f.repo, None, "none (no git)");
            for r in repos {
                ui.selectable_value(&mut f.repo, Some(r.id.clone()), format!("{} ({})", r.label, r.path));
            }
        });
        if creating {
            ui.checkbox(&mut f.ready, "start in Ready");
        }
    });
    multiline(ui, "Description", &mut f.description, 3);
    multiline(ui, "Goal", &mut f.goal, 2);
    multiline(ui, "Inputs", &mut f.inputs, 2);
    multiline(ui, "Constraints / out of scope", &mut f.constraints, 2);
    multiline(ui, "Acceptance criteria", &mut f.acceptance, 3);
    multiline(ui, "Required evidence (tests, sources, measurements)", &mut f.evidence, 2);
    multiline(ui, "Interface contract (optional)", &mut f.contract, 2);
    if f.repo.is_none() {
        ui.label("Work folder for tasks without repository (optional, absolute path of an existing folder)");
        ui.text_edit_singleline(&mut f.workdir);
    }
}

impl App {
    pub fn show_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.dialog.take() else { return };
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !ctx.wants_keyboard_input();
        let title = match &d {
            Dialog::NewProject { .. } => "New project",
            Dialog::EditProject { .. } => "Edit project",
            Dialog::RegisterRepo { .. } => "Register existing git repository",
            Dialog::RegisterFolder { .. } => "Register existing folder",
            Dialog::NewTask { .. } => "New task",
            Dialog::EditTask { .. } => "Edit task",
            Dialog::StartRun { .. } => "Start Pi run - review permissions",
            Dialog::Approve { .. } => "Approve completion (done)",
            Dialog::Block { .. } => "Block task",
            Dialog::Override { .. } => "Explicit override",
            Dialog::NewDecision { .. } => "New decision",
            Dialog::Decide { .. } => "Record decision",
            Dialog::AddDep { .. } => "Add dependency",
            Dialog::MarkRun { .. } => "Mark run",
            Dialog::SubmitReport { .. } => "Submit a report",
            Dialog::Diff { .. } => "Diff against base",
            Dialog::Help => "Keyboard shortcuts",
        };
        let repos: Vec<Repository> = self.pd.as_ref().map(|p| p.repos.clone()).unwrap_or_default();
        let mut outcome = Outcome::Keep;
        let mut open = true;
        let diffs = &self.diffs;
        egui::Window::new(title)
            .collapsible(false)
            .resizable(true)
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_width(620.0_f32.min(ctx.screen_rect().width() - 32.0))
            .max_height(ctx.screen_rect().height() * 0.9)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().drag_to_scroll(false).auto_shrink([true, true]).show(ui, |ui| match &mut d {
                    Dialog::NewProject { name, desc, goal } => {
                        ui.label("Name");
                        ui.text_edit_singleline(name);
                        multiline(ui, "Description", desc, 2);
                        multiline(ui, "Goal", goal, 3);
                        outcome = buttons(ui, "Create project", !name.trim().is_empty());
                    }
                    Dialog::EditProject { name, desc, goal, arch, .. } => {
                        ui.label("Name");
                        ui.text_edit_singleline(name);
                        multiline(ui, "Description", desc, 2);
                        multiline(ui, "Goal", goal, 3);
                        multiline(ui, "Architecture (short summary)", arch, 5);
                        outcome = buttons(ui, "Save", !name.trim().is_empty());
                    }
                    Dialog::RegisterRepo { path, label, base, .. } => {
                        ui.label("Absolute path of an existing repository (it is only read, never moved or modified)");
                        ui.text_edit_singleline(path);
                        ui.label("Label (optional)");
                        ui.text_edit_singleline(label);
                        ui.label("Default base branch for new worktrees (optional, e.g. main)");
                        ui.text_edit_singleline(base);
                        outcome = buttons(ui, "Register", !path.trim().is_empty());
                    }
                    Dialog::RegisterFolder { path, .. } => {
                        ui.label("Absolute path of an existing folder (no git needed)");
                        ui.text_edit_singleline(path);
                        outcome = buttons(ui, "Register", !path.trim().is_empty());
                    }
                    Dialog::NewTask { f, .. } => {
                        task_form(ui, f, &repos, true);
                        outcome = buttons(ui, "Create task", !f.title.trim().is_empty());
                    }
                    Dialog::EditTask { f, .. } => {
                        task_form(ui, f, &repos, false);
                        outcome = buttons(ui, "Save", !f.title.trim().is_empty());
                    }
                    Dialog::StartRun { preview, base, model, uncaged, uncaged_text, open_terminal, show_mounts, task_id, request } => {
                        let mut refresh = false;
                        match preview {
                            Err(e) => {
                                ui.colored_label(RED(), format!("Cannot prepare the start: {e}"));
                                outcome = buttons(ui, "Start", false);
                            }
                            Ok(p) => {
                                ui.label(RichText::new(one_line(&p.task_title)).strong());
                                if request.is_some() {
                                    ui.colored_label(AMBER(), "This start was requested by another actor; nothing happens until you confirm.");
                                }
                                ui.horizontal_wrapped(|ui| {
                                    if p.caged { chip(ui, "cage ACTIVE (bubblewrap)", GREEN()); } else { chip(ui, "NO CAGE - UNCAGED", RED()); }
                                    chip(ui, if p.plan.network { "network: yes" } else { "network: no" }, if p.plan.network { AMBER() } else { GRAY() });
                                });
                                ui.label(format!("Workspace (writable): {}", p.workdir));
                                if let (Some(b), Some(c)) = (&p.branch, &p.base_commit) {
                                    ui.label(format!("New branch {}", b.replace("r-0000000000", "r-<new>")));
                                    ui.label(format!("Starts from {} = {}", p.base_ref.clone().unwrap_or_default(), c));
                                }
                                ui.label(format!("Git metadata: {}", p.plan.git_metadata));
                                ui.label(format!("Devices: {}", p.plan.devices));
                                ui.label(format!("Processes: {}", p.plan.processes));
                                ui.label(format!("Still needs your approval: {}", p.plan.needs_user_approval.join("; ")));
                                for w in &p.warnings {
                                    ui.colored_label(AMBER(), format!("{w}"));
                                }
                                for b in &p.blockers {
                                    ui.colored_label(RED(), format!("{b}"));
                                }
                                ui.checkbox(show_mounts, "Show every mount of the cage");
                                if *show_mounts {
                                    for m in &p.plan.mounts {
                                        ui.label(RichText::new(format!("{}  {}{}  ({})", if m.writable { "rw" } else { "ro" }, m.inside, if m.credential { "  [CREDENTIALS]" } else { "" }, m.why.clone())).small().monospace());
                                    }
                                }
                                ui.separator();
                                ui.horizontal(|ui| {
                                    ui.label("Base branch/commit");
                                    if ui.text_edit_singleline(base).lost_focus() {
                                        refresh = true;
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Model (empty = Pi default)");
                                    ui.text_edit_singleline(model);
                                });
                                ui.checkbox(open_terminal, "Open a terminal window after the start");
                                egui::CollapsingHeader::new(RichText::new("Advanced: start WITHOUT cage").color(RED())).show(ui, |ui| {
                                    ui.colored_label(RED(), "An uncaged Pi can read, change and delete everything your user can, including other projects, credentials and devices. The run is marked UNCAGED everywhere.");
                                    if ui.checkbox(uncaged, "I want to start this run uncaged").changed() {
                                        refresh = true;
                                    }
                                    if *uncaged {
                                        ui.label("Type UNCAGED to confirm");
                                        ui.text_edit_singleline(uncaged_text);
                                    }
                                });
                                let ok = p.blockers.is_empty() && (!*uncaged || uncaged_text.trim() == "UNCAGED");
                                let label = if *uncaged { "Start UNCAGED" } else { "Confirm and start" };
                                outcome = buttons(ui, label, ok);
                            }
                        }
                        if refresh {
                            let opts = agentboard_core::runs::StartOpts {
                                base_ref: if base.trim().is_empty() { None } else { Some(base.trim().to_string()) },
                                uncaged: *uncaged,
                                model: if model.trim().is_empty() { None } else { Some(model.trim().to_string()) },
                                ..Default::default()
                            };
                            *preview = self.board.start_preview(task_id, &opts).map_err(|e| e.to_string());
                        }
                    }
                    Dialog::Approve { note, ack, issues, integration, .. } => {
                        ui.label("You are about to mark this task as DONE. This is your decision; it does not merge or push anything.");
                        if let Some(i) = integration {
                            ui.colored_label(AMBER(), i.clone());
                        }
                        if issues.is_empty() {
                            ui.label("No open evidence issues recorded. Agent reports are statements, not proof.");
                        } else {
                            ui.colored_label(AMBER(), "Open issues (completing anyway is recorded in the history):");
                            for i in issues.iter() {
                                ui.label(format!("\u{2022} {i}"));
                            }
                            ui.checkbox(ack, "I acknowledge these open issues and want to complete anyway");
                        }
                        ui.label("Note (optional)");
                        ui.text_edit_singleline(note);
                        outcome = buttons(ui, "Mark as done", issues.is_empty() || *ack);
                    }
                    Dialog::Block { reason, .. } => {
                        ui.label("What is this task waiting for?");
                        ui.text_edit_singleline(reason);
                        outcome = buttons(ui, "Block", !reason.trim().is_empty());
                    }
                    Dialog::Override { to, reason, .. } => {
                        ui.colored_label(AMBER(), format!("This move to \"{}\" is not a standard transition or skips a precondition. It is allowed only as your explicit decision and is recorded with your reason.", to.label()));
                        ui.label("Reason (required)");
                        ui.text_edit_singleline(reason);
                        outcome = buttons(ui, "Apply override", !reason.trim().is_empty());
                    }
                    Dialog::NewDecision { title, body, .. } => {
                        ui.label("Decision / question");
                        ui.text_edit_singleline(title);
                        multiline(ui, "Context", body, 4);
                        outcome = buttons(ui, "Open decision", !title.trim().is_empty());
                    }
                    Dialog::Decide { title, outcome: text, .. } => {
                        ui.label(RichText::new(one_line(title)).strong());
                        multiline(ui, "Your decision", text, 4);
                        outcome = buttons(ui, "Record decision", !text.trim().is_empty());
                    }
                    Dialog::AddDep { choices, chosen, .. } => {
                        ui.label("This task depends on:");
                        egui::ComboBox::from_id_salt("dep").selected_text(choices.get(*chosen).map(|c| one_line(&c.1)).unwrap_or_default()).show_ui(ui, |ui| {
                            for (i, (_, t)) in choices.iter().enumerate() {
                                ui.selectable_value(chosen, i, one_line(t));
                            }
                        });
                        outcome = buttons(ui, "Add", true);
                    }
                    Dialog::MarkRun { status, reason, force, .. } => {
                        ui.label("Record what you know about this run. This does not touch the process.");
                        ui.horizontal(|ui| {
                            ui.selectable_value(status, RunStatus::Interrupted, "interrupted");
                            ui.selectable_value(status, RunStatus::Unknown, "unknown / unclear");
                        });
                        ui.label("Reason (required)");
                        ui.text_edit_singleline(reason);
                        ui.checkbox(force, "Force even if the runner process still looks alive");
                        outcome = buttons(ui, "Mark", !reason.trim().is_empty());
                    }
                    Dialog::SubmitReport { rtype, summary, tests, open_items, .. } => {
                        ui.horizontal(|ui| {
                            for (i, t) in ReportType::ALL.iter().enumerate() {
                                ui.selectable_value(rtype, i, t.as_str());
                            }
                        });
                        multiline(ui, "Summary", summary, 4);
                        multiline(ui, "Tests / checks, one per line: description::passed|failed|not_run|unknown", tests, 4);
                        multiline(ui, "Open items, one per line", open_items, 3);
                        outcome = buttons(ui, "Submit report", !summary.trim().is_empty());
                    }
                    Dialog::Diff { run_id } => {
                        match diffs.get(run_id) {
                            None => {
                                ui.label("reading diff...");
                            }
                            Some(Err(e)) => {
                                ui.colored_label(RED(), e.clone());
                            }
                            Some(Ok((text, truncated))) => {
                                if text.trim().is_empty() {
                                    ui.label("No tracked changes against the base (untracked files are listed on the task).");
                                }
                                for line in text.lines().take(4000) {
                                    let col = if line.starts_with('+') && !line.starts_with("+++") {
                                        GREEN()
                                    } else if line.starts_with('-') && !line.starts_with("---") {
                                        RED()
                                    } else if line.starts_with("@@") {
                                        BLUE()
                                    } else {
                                        egui::Color32::from_gray(200)
                                    };
                                    ui.label(RichText::new(agentboard_core::util::sanitize_display(line)).monospace().small().color(col));
                                }
                                if *truncated {
                                    ui.colored_label(AMBER(), "[diff truncated]");
                                }
                            }
                        }
                        if ui.button("Close (Esc)").clicked() {
                            outcome = Outcome::Cancel;
                        }
                    }
                    Dialog::Help => {
                        for (k, v) in [
                            ("1 2 3 4", "Projects / Board / Agents / Settings"),
                            ("R", "refresh and reconcile runs"),
                            ("N", "new project (Projects) or new task (Board)"),
                            ("Arrow keys", "select a card on the board"),
                            ("Enter", "open the selected card"),
                            ("Alt+Right / Alt+Left", "move the selected card forward / back (standard transitions only)"),
                            ("Esc", "close dialog / back to the board"),
                            ("?", "this help"),
                        ] {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(k).strong().monospace());
                                ui.label(v);
                            });
                        }
                        ui.add_space(6.0);
                        ui.label(dim("Every action in the GUI uses the same rules as the CLI; both read and write the same database."));
                        if ui.button("Close").clicked() {
                            outcome = Outcome::Cancel;
                        }
                    }
                });
            });
        if !open || esc {
            outcome = Outcome::Cancel;
        }
        match outcome {
            Outcome::Keep => self.dialog = Some(d),
            Outcome::Cancel => {}
            Outcome::Commit => {
                let keep = !self.commit_dialog(d.clone());
                if keep {
                    self.dialog = Some(d);
                }
            }
        }
    }
}
