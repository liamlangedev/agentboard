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
    ui.add_space(3.0);
    ui.horizontal(|ui| {
        let ok = ui.add_enabled(enabled, egui::Button::new(RichText::new(ok_label).strong()));
        // Where the primary button is this frame; the headless GUI tests click there.
        #[cfg(test)]
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("dialog_ok"), (ok.rect, enabled)));
        if ok.clicked() {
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
            ui.checkbox(&mut f.ready, "well defined, ready to start (otherwise it is an idea)");
        }
    });
    multiline(ui, "What should be done?", &mut f.description, 4);
    multiline(ui, "How do you know it is done? (acceptance criteria)", &mut f.acceptance, 3);
    egui::CollapsingHeader::new("More details (optional)").id_salt("task_more").default_open(!(f.goal.is_empty() && f.inputs.is_empty() && f.constraints.is_empty() && f.evidence.is_empty() && f.contract.is_empty())).show(ui, |ui| {
        multiline(ui, "Goal", &mut f.goal, 2);
        multiline(ui, "Inputs (files, data, links)", &mut f.inputs, 2);
        multiline(ui, "Limits / out of scope", &mut f.constraints, 2);
        multiline(ui, "Proof you want to see (tests, sources, measurements)", &mut f.evidence, 2);
        multiline(ui, "Interface contract (only if components must fit together)", &mut f.contract, 2);
    });
    if f.repo.is_none() {
        ui.label("Work folder for tasks without repository (optional, absolute path of an existing folder)");
        ui.text_edit_singleline(&mut f.workdir);
    }
}

impl App {
    pub fn show_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.dialog.take() else { return };
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !ctx.wants_keyboard_input();
        let start_title = match &d {
            Dialog::StartRun { preview: Ok(p), .. } => format!("Start {} on this task", p.harness.label()),
            _ => "Start the agent on this task".to_string(),
        };
        let title = match &d {
            Dialog::NewProject { .. } => "New project",
            Dialog::EditProject { .. } => "Edit project",
            Dialog::RegisterRepo { .. } => "Register existing git repository",
            Dialog::RegisterFolder { .. } => "Register existing folder",
            Dialog::NewTask { .. } => "New task",
            Dialog::EditTask { .. } => "Edit task",
            Dialog::StartRun { .. } => start_title.as_str(),
            Dialog::Approve { .. } => "Approve completion (done)",
            Dialog::Block { .. } => "Block task",
            Dialog::Override { .. } => "Explicit override",
            Dialog::NewDecision { .. } => "New decision",
            Dialog::Decide { .. } => "Record decision",
            Dialog::AddDep { .. } => "Add dependency",
            Dialog::MarkRun { .. } => "Mark run",
            Dialog::SubmitReport { .. } => "Submit a report",
            Dialog::Confirm { .. } => "Review and confirm",
            Dialog::StopRun { .. } | Dialog::CloseSession { .. } | Dialog::RejectRequest { .. } => "Confirm action",
            Dialog::Diff { .. } => "Diff against base",
            Dialog::Help => "How AgentBoard works",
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
            .default_width(560.0_f32.min(ctx.screen_rect().width() - 16.0))
            .max_height(ctx.screen_rect().height() - 16.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).drag_to_scroll(false).auto_shrink([true, true]).show(ui, |ui| match &mut d {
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
                    Dialog::StartRun { preview, opts, base, model, uncaged, uncaged_text, open_terminal, show_mounts, task_id, request } => {
                        let mut refresh = false;
                        match preview {
                            Err(e) => {
                                ui.colored_label(RED(), format!("Cannot prepare the start: {e}"));
                                outcome = buttons(ui, "Start", false);
                            }
                            Ok(p) => {
                                let who = p.harness.label();
                                ui.label(RichText::new(one_line(&p.task_title)).strong());
                                if request.is_some() {
                                    ui.colored_label(AMBER(), "This start was requested by another actor; nothing happens until you confirm.");
                                }
                                // plain-language summary first; the technical list is one click away
                                let where_ = match &p.branch {
                                    Some(b) => format!("an isolated copy of your repository on a new branch ({})", b.replace("r-0000000000", "<new>")),
                                    None => "a separate working folder".to_string(),
                                };
                                if p.caged {
                                    ui.label(format!("{who} will work in {where_}."));
                                    ui.label("The cage exposes the mounts and permissions listed in the confirmation preview, including any credentials or extra folders.");
                                    ui.label("It cannot merge, push or mark the task done. You do that, after checking.");
                                } else {
                                    ui.colored_label(RED(), format!("UNCAGED: {who} gets full access to everything your user can touch."));
                                }
                                ui.horizontal_wrapped(|ui| {
                                    if p.caged { chip(ui, "isolated (cage)", GREEN()); } else { chip(ui, "NO CAGE", RED()); }
                                    chip(ui, if p.plan.network { "internet: yes" } else { "internet: no" }, if p.plan.network { AMBER() } else { GRAY() });
                                    if p.base_commit.is_some() { chip(ui, "repo copy", GRAY()); }
                                    chip(ui, &format!("agent: {}", p.binary.as_ref().map(|b| b.version.clone()).unwrap_or_else(|| who.to_string())), GRAY());
                                    if !p.plan.device_nodes.is_empty() { chip(ui, "devices: all hardware", AMBER()); }
                                });
                                for w in p.warnings.iter().filter(|w| w.contains("uncommitted") || w.contains("dependencies") || w.contains("credentials") || w.contains("devices:") || w.contains(".env") || w.contains("omp version")) {
                                    ui.colored_label(AMBER(), w.to_string());
                                }
                                for b in &p.blockers {
                                    ui.colored_label(RED(), b.to_string());
                                }
                                egui::CollapsingHeader::new(RichText::new("Technical details (permissions)").color(MUTED())).id_salt("start_tech").show(ui, |ui| {
                                    ui.label(format!("Workspace (writable): {}", p.workdir));
                                    if let (Some(b), Some(c)) = (&p.branch, &p.base_commit) {
                                        ui.label(format!("New branch {}", b.replace("r-0000000000", "r-<new>")));
                                        ui.label(format!("Starts from {} = {}", p.base_ref.clone().unwrap_or_default(), c));
                                    }
                                    ui.label(format!("Git metadata: {}", p.plan.git_metadata));
                                    if let Some(b) = &p.binary {
                                        ui.label(format!("Program: {}  ({})", b.path, b.short()));
                                    }
                                    ui.label(format!("Devices: {}", p.plan.devices));
                                    for (class, nodes) in agentboard_core::devices::listing(&p.plan.device_nodes) {
                                        ui.label(RichText::new(format!("  {class}: {}", nodes.join(" "))).small().monospace());
                                    }
                                    ui.label(format!("Processes: {}", p.plan.processes));
                                    ui.label(format!("Still needs your approval: {}", p.plan.needs_user_approval.join("; ")));
                                    for w in &p.warnings {
                                        ui.colored_label(AMBER(), w.to_string());
                                    }
                                    ui.checkbox(show_mounts, "Show every mount of the cage");
                                    if *show_mounts {
                                        for m in &p.plan.mounts {
                                            ui.label(RichText::new(format!("{}  {}{}  ({})", if m.writable { "rw" } else { "ro" }, m.inside, if m.credential { "  [CREDENTIALS]" } else { "" }, m.why.clone())).small().monospace());
                                        }
                                    }
                                });
                                ui.separator();
                                ui.horizontal(|ui| {
                                    ui.label("Start from branch (empty = default)");
                                    if ui.text_edit_singleline(base).changed() {
                                        refresh = true;
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Agent");
                                    // Only an explicit choice is stored; untouched, the configured default applies.
                                    for h in Harness::ALL {
                                        let choice = ui.selectable_label(p.harness == *h, h.label());
                                        // Where the choice is drawn; the headless GUI tests click there.
                                        #[cfg(test)]
                                        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("harness_choice", h.as_str())), choice.rect));
                                        if choice.clicked() && p.harness != *h {
                                            opts.harness = Some(*h);
                                            refresh = true;
                                        }
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label(if p.harness == Harness::Omp { "Model (required unless set in the configuration)".to_string() } else { format!("Model (empty = {who} default)") });
                                    if ui.text_edit_singleline(model).changed() { refresh = true; }
                                });
                                if ui.checkbox(open_terminal, "Open a terminal window after the start").changed() { refresh = true; }
                                egui::CollapsingHeader::new(RichText::new("Advanced: start WITHOUT cage").color(RED())).show(ui, |ui| {
                                    ui.colored_label(RED(), format!("An uncaged {who} can read, change and delete everything your user can, including other projects, credentials and devices. The run is marked UNCAGED everywhere."));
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
                            let mut opts = opts.clone();
                            opts.base_ref = if base.trim().is_empty() { None } else { Some(base.trim().to_string()) };
                            opts.uncaged = *uncaged;
                            opts.model = if model.trim().is_empty() { None } else { Some(model.trim().to_string()) };
                            opts.open_terminal = *open_terminal;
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
                    Dialog::Confirm { preview, .. } => {
                        for line in preview.summary() {
                            ui.label(line);
                        }
                        ui.add_space(4.0);
                        ui.label(RichText::new("Nothing happens unless you confirm. If the board changes meanwhile, you are asked again.").weak());
                        outcome = buttons(ui, "Confirm", true);
                    }
                    Dialog::StopRun { .. } | Dialog::CloseSession { .. } | Dialog::RejectRequest { .. } => {}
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
                        let h = |ui: &mut egui::Ui, t: &str| { ui.add_space(3.0); ui.label(RichText::new(t).size(15.5).color(CREAM())); };
                        h(ui, "What is this?");
                        ui.label("A task board for working with AI coding agents (Pi or omp) without losing control. You create tasks, the agent works on them in a terminal window you can watch and talk to, and nothing counts as done until you say so.");
                        h(ui, "The lanes");
                        ui.label("Ideas: rough thoughts, not defined well enough to start yet.\nReady: well defined (what to do + how to check it) and can be started. The board refuses Ready without those two; Hermes can help you define an idea, or you fill it in via Edit.\nIn progress: an agent (Pi or omp), or you, is working on it. A red BLOCKED flag means it waits for something.\nReview: the agent says it is finished; you check it.\nDone: only after YOU approve. Done does not mean merged.\nA lane with more than 9 cards shows 9 at a time: use the arrows in its header.");
                        h(ui, "What the labels on a card mean");
                        ui.label("Agent working = Pi or omp is busy right now.\nAgent idle = it answered and waits for your next message in its terminal.\nAgent exited = its program ended normally (this does not mean the task is finished).\nAgent interrupted / failed = it stopped unexpectedly; the work stays in the branch.\nreport sent = the agent sent its final report (a claim, not proof).\nended without report = the agent stopped before reporting: check manually.\ncaged = the agent runs isolated; red UNCAGED = no isolation at all.");
                        h(ui, "Same file / merge conflict");
                        ui.label("Each run works on its own copy of the repo. If two tasks edit the same file, AgentBoard warns you, because merging both may conflict. It never merges for you.");
                        h(ui, "Closing the window");
                        ui.label("Closing the terminal window of an idle agent (waiting for your message) ends it. An agent that is working keeps running in the background, and ends once it is idle and no window is open. Reopen a window with Terminal on the card or under Agents; \"...\" > Stop run ends a run by hand.");
                        h(ui, "Keyboard");
                        for (k, v) in [("1 2 3 4", "Projects / Board / Agents / Settings"), ("R", "refresh"), ("N", "new project or task"), ("Arrows + Enter", "select / open a card"), ("Esc", "close dialog / back")] {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(k).strong().monospace());
                                ui.label(v);
                            });
                        }
                        ui.add_space(4.0);
                        if primary(ui, "Got it").clicked() {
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
                if let Dialog::Confirm { preview, action } = d {
                    let confirmation = preview.confirm_gui();
                    if !self.commit_dialog(*action.clone(), Some(confirmation))
                        && !matches!(&*action, Dialog::StopRun { .. } | Dialog::CloseSession { .. } | Dialog::RejectRequest { .. }) {
                        self.dialog = Some(*action);
                    }
                } else if matches!(d, Dialog::StartRun { .. } | Dialog::Approve { .. }) {
                    // Approve: the ack checkbox rule is enforced by commit_dialog.
                    match self.confirm_shown_state(&d) {
                        Ok(c) => {
                            if !self.commit_dialog(d.clone(), c) {
                                self.dialog = Some(d);
                            }
                        }
                        Err(e) => {
                            self.fail(&e);
                            // Show the current state again instead of the stale one.
                            if let Dialog::StartRun { task_id, opts, base, model, uncaged, open_terminal, preview, .. } = &mut d {
                                let o = crate::app::start_opts(opts, base, model, *uncaged, *open_terminal);
                                *preview = self.board.start_preview(task_id, &o).map_err(|e| e.to_string());
                            }
                            self.dialog = Some(d);
                        }
                    }
                } else {
                    match self.stage_confirmation(d.clone()) {
                        Ok(true) => {}
                        Ok(false) => {
                            if !self.commit_dialog(d.clone(), None) {
                                self.dialog = Some(d);
                            }
                        }
                        Err(e) => {
                            self.fail(&e);
                            self.dialog = Some(d);
                        }
                    }
                }
            }
        }
    }
}
