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

fn dim_text(s: &str) -> RichText {
    RichText::new(s).color(MUTED())
}

fn sanitize_text(s: &str) -> String {
    agentboard_core::util::sanitize_display(s)
}

/// What an advisory session is, what it may touch and what the owner is told before opening it.
/// "omp <version>" (omp's own version string may already start with "omp").
fn omp_label(b: Option<&agentboard_core::omp::BinaryIdentity>) -> String {
    match b.map(|b| b.version.trim()) {
        Some(v) if v.starts_with("omp") => v.to_string(),
        Some(v) => format!("omp {v}"),
        None => "omp".to_string(),
    }
}

fn advisory_summary(ui: &mut egui::Ui, p: &agentboard_core::advisory::AdvisoryPreview, intro: &str) {
    ui.label(RichText::new(format!("Project {}", one_line(&p.project_name))).strong());
    ui.label(intro);
    ui.horizontal_wrapped(|ui| {
        // a chip never wraps inside itself (the last one of a full row used to be squeezed into a column of single letters)
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        chip(ui, "isolated (cage)", GREEN());
        chip(ui, if p.plan.network { "internet: yes" } else { "internet: no" }, if p.plan.network { AMBER() } else { GRAY() });
        chip(ui, &omp_label(p.binary.as_ref()), GRAY());
        chip(ui, &format!("model: {}", p.model.clone().unwrap_or_else(|| "none".into())), GRAY());
        chip(ui, "no database, no hardware", GRAY());
        if p.resume && p.kind != AdvisoryKind::Chat { chip(ui, "continues its session", BLUE()); }
    });
    ui.label(p.access.clone());
    for w in &p.warnings {
        ui.colored_label(AMBER(), w.to_string());
    }
    for b in &p.blockers {
        ui.colored_label(RED(), b.to_string());
    }
    egui::CollapsingHeader::new(RichText::new("Every mount of the cage").color(MUTED())).id_salt("adv_mounts").show(ui, |ui| {
        for m in &p.plan.mounts {
            ui.label(RichText::new(format!("{}  {}{}  ({})", if m.writable { "rw" } else { "ro" }, m.inside, if m.credential { "  [CREDENTIALS]" } else { "" }, m.why)).small().monospace());
        }
    });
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
            Dialog::ResumeRun { .. } => "Resume this run",
            Dialog::Approve { .. } => "Approve completion (done)",
            Dialog::Block { .. } => "Block task",
            Dialog::DropTask { .. } => "Drop task",
            Dialog::Override { .. } => "Explicit override",
            Dialog::NewDecision { .. } => "New decision",
            Dialog::Decide { .. } => "Record decision",
            Dialog::AddDep { .. } => "Add dependency",
            Dialog::MarkRun { .. } => "Mark run",
            Dialog::SubmitReport { .. } => "Submit a report",
            Dialog::Orchestrator { .. } => "Open the orchestrator of this project",
            Dialog::NewOrchestratedProject { .. } => "New project with the orchestrator",
            Dialog::StartBatch { .. } => "Start several runs",
            Dialog::NewChallenge { .. } => "Challenge a claim",
            Dialog::ChallengePreview { .. } => "Start the Challenge session",
            Dialog::StopRun { .. } | Dialog::CloseSession { .. } | Dialog::RejectRequest { .. } => "Action",
            Dialog::Diff { .. } => "Diff against base",
            Dialog::OpenChat { .. } => "Open the chat of this session again",
            Dialog::Transcript { title, .. } => title.as_str(),
            Dialog::Help => "How AgentBoard works",
        };
        let is_transcript = matches!(d, Dialog::Transcript { .. });
        let repos: Vec<Repository> = self.pd.as_ref().map(|p| p.repos.clone()).unwrap_or_default();
        let mut outcome = Outcome::Keep;
        let mut open = true;
        let diffs = &self.diffs;
        egui::Window::new(title)
            .collapsible(false)
            .resizable(true)
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_width(if is_transcript { 900.0_f32 } else { 560.0_f32 }.min(ctx.screen_rect().width() - 16.0))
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
                    Dialog::StartRun { preview, opts, base, model, uncaged, open_terminal, show_mounts, task_id, request } => {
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
                                    ui.colored_label(AMBER(), "This start was requested by another actor; it starts only when you press Start.");
                                }
                                // plain-language summary first; the technical list is one click away
                                let where_ = match &p.branch {
                                    Some(b) => format!("an isolated copy of your repository on a new branch ({})", b.replace("r-0000000000", "<new>")),
                                    None => "a separate working folder".to_string(),
                                };
                                if p.caged {
                                    ui.label(format!("{who} will work in {where_}."));
                                    ui.label("The cage exposes the mounts and permissions listed below, including any credentials or extra folders.");
                                    ui.label("It cannot merge, push or mark the task done. You do that, after checking.");
                                } else {
                                    ui.colored_label(RED(), format!("UNCAGED: {who} gets full access to everything your user can touch."));
                                }
                                ui.horizontal_wrapped(|ui| {
                                    if p.caged { chip(ui, "isolated (cage)", GREEN()); } else { chip(ui, "NO CAGE", RED()); }
                                    chip(ui, if p.plan.network { "internet: yes" } else { "internet: no" }, if p.plan.network { AMBER() } else { GRAY() });
                                    if p.base_commit.is_some() { chip(ui, "repo copy", GRAY()); }
                                    chip(ui, &omp_label(p.binary.as_ref()), GRAY());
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
                                    ui.label("Model (required unless set in the configuration)");
                                    if ui.text_edit_singleline(model).changed() { refresh = true; }
                                });
                                if ui.checkbox(open_terminal, "Open a terminal window after the start").changed() { refresh = true; }
                                egui::CollapsingHeader::new(RichText::new("Advanced: start WITHOUT cage").color(RED())).show(ui, |ui| {
                                    ui.colored_label(RED(), format!("An uncaged {who} can read, change and delete everything your user can, including other projects, credentials and devices. The run is marked UNCAGED everywhere."));
                                    if ui.checkbox(uncaged, "I want to start this run uncaged").changed() {
                                        refresh = true;
                                    }
                                });
                                let label = if *uncaged { "Start UNCAGED" } else { "Start" };
                                outcome = buttons(ui, label, p.blockers.is_empty());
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
                    Dialog::ResumeRun { run_id, preview, model, uncaged, open_terminal, show_mounts } => {
                        let mut refresh = false;
                        match preview {
                            Err(e) => {
                                ui.colored_label(RED(), format!("Cannot prepare the resume: {e}"));
                                outcome = buttons(ui, "Resume", false);
                            }
                            Ok(p) => {
                                ui.label(RichText::new(one_line(&p.task_title)).strong());
                                if let Some(r) = &p.resumed_from {
                                    ui.label(format!("Continues the conversation of run {} ({} session file(s)) in the SAME workspace:", r.run_id, r.session_files));
                                    ui.label(RichText::new(format!("{}   ({})", r.workspace, if r.workspace_exists { "exists" } else { "MISSING" })).monospace().color(if r.workspace_exists { TEXT() } else { RED() }));
                                    ui.label("A new run of this task, so reports keep arriving here. Nothing is sent to the agent: it waits for you.");
                                }
                                if p.caged {
                                    ui.label("The cage exposes the mounts listed below. It cannot merge, push or mark the task done.");
                                } else {
                                    ui.colored_label(RED(), format!("UNCAGED: {} gets full access to everything your user can touch.", p.harness.label()));
                                }
                                ui.horizontal_wrapped(|ui| {
                                    if p.caged { chip(ui, "isolated (cage)", GREEN()); } else { chip(ui, "NO CAGE", RED()); }
                                    chip(ui, if p.plan.network { "internet: yes" } else { "internet: no" }, if p.plan.network { AMBER() } else { GRAY() });
                                    chip(ui, "same workspace", GRAY());
                                    if !p.plan.device_nodes.is_empty() { chip(ui, "devices: all hardware", AMBER()); }
                                });
                                ui.label(format!("Model: {}   ({})", p.model.clone().unwrap_or_else(|| "?".into()), omp_label(p.binary.as_ref())));
                                for w in p.warnings.iter().filter(|w| w.contains("chat of this run") || w.contains("extra path") || w.contains("UNCAGED") || w.contains("credentials") || w.contains("devices:") || w.contains(".env") || w.contains("omp version")) {
                                    ui.colored_label(AMBER(), w.to_string());
                                }
                                for b in &p.blockers {
                                    ui.colored_label(RED(), b.to_string());
                                }
                                egui::CollapsingHeader::new(RichText::new("Technical details (permissions)").color(MUTED())).id_salt("resume_tech").show(ui, |ui| {
                                    if let Some(r) = &p.resumed_from {
                                        ui.label(format!("Session log copied from: {} (the old run is not changed)", r.session_dir));
                                    }
                                    ui.label("The agent gets the task brief and the report tool. The files of the workspace are used as they are now, including your own changes.");
                                    ui.label(format!("Workspace (writable): {}", p.workdir));
                                    if let Some(b) = &p.branch {
                                        ui.label(format!("Branch (the old run's): {b}"));
                                    }
                                    ui.label(format!("Git metadata: {}", p.plan.git_metadata));
                                    if let Some(b) = &p.binary {
                                        ui.label(format!("Program: {}  ({})", b.path, b.short()));
                                    }
                                    ui.label(format!("Devices: {}", p.plan.devices));
                                    ui.label(format!("Processes: {}", p.plan.processes));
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
                                    ui.label("Model (default: the one of the old run)");
                                    if ui.text_edit_singleline(model).changed() { refresh = true; }
                                });
                                ui.checkbox(open_terminal, "Open a terminal window after the start");
                                egui::CollapsingHeader::new(RichText::new("Advanced: resume WITHOUT cage").color(RED())).show(ui, |ui| {
                                    ui.colored_label(RED(), "An uncaged agent can read, change and delete everything your user can. The run is marked UNCAGED everywhere.");
                                    if ui.checkbox(uncaged, "I want to resume this run uncaged").changed() { refresh = true; }
                                });
                                outcome = buttons(ui, if *uncaged { "Resume UNCAGED" } else { "Resume" }, p.blockers.is_empty());
                            }
                        }
                        if refresh {
                            *preview = self.board.resume_preview(run_id, &crate::app::resume_opts(model, *uncaged)).map_err(|e| e.to_string());
                        }
                    }
                    Dialog::NewOrchestratedProject { name } => {
                        ui.label("Name of the new project");
                        ui.text_edit_singleline(name);
                        ui.label(dim_text("Only the name is created. Its orchestrator then asks you about the project; nothing else is set up before you agree to it."));
                        outcome = buttons(ui, "Create and open the orchestrator", !name.trim().is_empty());
                    }
                    Dialog::Orchestrator { project, focus, preview, model } => {
                        let mut refresh = false;
                        match preview {
                            Err(e) => {
                                ui.colored_label(RED(), format!("Cannot prepare the orchestrator: {e}"));
                                outcome = buttons(ui, "Open", false);
                            }
                            Ok(p) => {
                                if let Some(t) = &p.focus_task {
                                    ui.label(RichText::new(format!("Opened from task {t}: its opening message names this task so the orchestrator starts with it.")).strong());
                                }
                                advisory_summary(ui, p, "The orchestrator is an omp session you talk to in a terminal window, one per project, resumable. A first open sends it the current board state, a resumed session only what changed since its last open.");
                                ui.horizontal(|ui| {
                                    ui.label("Model (required unless set in the configuration)");
                                    if ui.text_edit_singleline(model).changed() {
                                        refresh = true;
                                    }
                                });
                                outcome = buttons(ui, if p.resume { "Continue" } else { "Open" }, p.blockers.is_empty());
                            }
                        }
                        if refresh {
                            let m = if model.trim().is_empty() { None } else { Some(model.trim().to_string()) };
                            *preview = self.board.advisory_preview(AdvisoryKind::Orchestrator, project, None, None, m.as_deref()).map(|mut p| { p.focus_task = focus.clone(); p }).map_err(|e| e.to_string());
                        }
                    }
                    Dialog::ChallengePreview { id, preview } => {
                        if let Ok(a) = self.board.get_advisory(id) {
                            ui.label(RichText::new("Claim").strong());
                            copyable(ui, sanitize_text(&a.claim));
                        }
                        match preview {
                            Err(e) => {
                                ui.colored_label(RED(), format!("Cannot prepare the Challenge: {e}"));
                                outcome = buttons(ui, "Start", false);
                            }
                            Ok(p) => {
                                advisory_summary(ui, p, "A Challenge is a fresh session that sees only this claim and its evidence (never the author's transcript). It answers with the strongest counter-observation and the cheapest check; it decides nothing.");
                                outcome = buttons(ui, "Start", p.blockers.is_empty());
                            }
                        }
                    }
                    Dialog::NewChallenge { claim, report_id, .. } => {
                        ui.label(if report_id.is_some() { "The claim of this report that you dispute (as precisely as you can):" } else { "The claim of this task that you dispute (as precisely as you can):" });
                        multiline(ui, "", claim, 5);
                        ui.label(dim_text("Next you see what the Challenge session gets. It starts when you press Start there."));
                        outcome = buttons(ui, "Continue", !claim.trim().is_empty());
                    }
                    Dialog::StartBatch { shown, open_terminals, requests } => {
                        ui.label(format!("{} start requests, one combined preview. One click starts all of them; each run gets its own cage and worktree.", requests.len()));
                        for line in shown.iter() {
                            let col = if line.starts_with("Overlap") || line.starts_with("Warning") { AMBER() } else { TEXT() };
                            ui.label(RichText::new(line.clone()).color(col));
                        }
                        ui.checkbox(open_terminals, "Open a terminal window for each run");
                        outcome = buttons(ui, &format!("Start {} runs", requests.len()), true);
                    }
                    Dialog::Approve { note, ack, issues, integration, shown, .. } => {
                        ui.label("You are about to mark this task as DONE. This is your decision; it does not merge or push anything.");
                        for line in shown.iter() {
                            let col = if line.starts_with("UNBOUND") { AMBER() } else { TEXT() };
                            ui.label(RichText::new(line.clone()).color(col));
                        }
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
                    Dialog::DropTask { title, reason, .. } => {
                        ui.label(RichText::new(one_line(title)).strong());
                        ui.label("Agents will not propose it again. It keeps its status and can be restored. Why is it not pursued?");
                        ui.text_edit_singleline(reason);
                        outcome = buttons(ui, "Drop", !reason.trim().is_empty());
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
                    Dialog::StopRun { .. } | Dialog::CloseSession { .. } | Dialog::RejectRequest { .. } => {}
                    Dialog::OpenChat { source, preview, model } => {
                        let mut refresh = false;
                        match preview {
                            Err(e) => {
                                ui.colored_label(RED(), format!("Cannot prepare the chat: {e}"));
                                outcome = buttons(ui, "Open chat", false);
                            }
                            Ok(p) => {
                                ui.label(RichText::new(format!("Workspace: {}", p.workspace)).strong());
                                advisory_summary(ui, p, "Opening the chat starts omp again on the old session of this run in a new cage, with the same settings and login as every session. Nothing is sent to the agent when it opens: it waits for you. It does not change the task or the run, and nothing it does is reported to the board.");
                                ui.horizontal(|ui| {
                                    ui.label("Model (default: the one of the old run)");
                                    if ui.text_edit_singleline(model).changed() {
                                        refresh = true;
                                    }
                                });
                                outcome = buttons(ui, "Open chat", p.blockers.is_empty());
                            }
                        }
                        if refresh {
                            let m = if model.trim().is_empty() { None } else { Some(model.trim().to_string()) };
                            *preview = self.board.chat_preview(source, m.as_deref()).map_err(|e| e.to_string());
                        }
                    }
                    Dialog::Transcript { target, full, data, .. } => {
                        ui.horizontal(|ui| {
                            if ui.checkbox(full, "Show long tool output in full").changed() {
                                let r = match target {
                                    TranscriptTarget::Run(id) => self.board.run_transcript(id, *full),
                                    TranscriptTarget::Advisory(id) => self.board.advisory_transcript(id, *full),
                                };
                                if let Ok(t) = r {
                                    *data = t;
                                }
                            }
                            ui.label(dim_text(&format!("{} message(s) from {} session file(s); read from disk, no model and no cage", data.items.len(), data.files.len())));
                        });
                        if let Some(why) = &data.unreadable {
                            ui.colored_label(AMBER(), why.clone());
                        }
                        let mut last_file = 0;
                        for (i, it) in data.items.iter().enumerate() {
                            if it.file != last_file {
                                last_file = it.file;
                                ui.add_space(4.0);
                                ui.label(dim_text(&format!("session file {}: {}", it.file, data.files.get(it.file - 1).cloned().unwrap_or_default())));
                            }
                            let (who, col) = match it.kind.as_str() {
                                "user" => ("you".to_string(), CREAM()),
                                "assistant" => ("agent".to_string(), GREEN()),
                                "thinking" => ("agent (thinking)".to_string(), MUTED()),
                                "tool call" => (format!("tool call {}", it.tool.clone().unwrap_or_default()), BLUE()),
                                "tool result" => (format!("tool result {}", it.tool.clone().unwrap_or_default()), GRAY()),
                                "note" => (String::new(), MUTED()),
                                other => (other.to_string(), GRAY()),
                            };
                            if it.kind == "note" {
                                ui.label(RichText::new(format!("-- {}", it.text)).small().color(MUTED()));
                                continue;
                            }
                            ui.add_space(3.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(who).strong().color(col));
                                ui.label(dim_text(it.ts.as_deref().unwrap_or("")));
                                if it.clipped {
                                    ui.colored_label(AMBER(), format!("clipped ({} characters in all)", it.full_chars));
                                }
                            });
                            ui.add(egui::Label::new(RichText::new(agentboard_core::util::sanitize_display(&it.text)).monospace().small().color(egui::Color32::from_gray(210))).selectable(true));
                            let _ = i;
                        }
                        if data.unreadable_lines > 0 {
                            ui.colored_label(AMBER(), format!("{} line(s) of the log could not be read", data.unreadable_lines));
                        }
                        ui.add_space(6.0);
                        if ui.button("Close (Esc)").clicked() {
                            outcome = Outcome::Cancel;
                        }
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
                        let h = |ui: &mut egui::Ui, t: &str| { ui.add_space(3.0); ui.label(RichText::new(t).size(15.5).color(CREAM())); };
                        h(ui, "What is this?");
                        ui.label("A task board for working with AI coding agents (omp) without losing control. You create tasks, the agent works on them in a terminal window you can watch and talk to, and nothing counts as done until you say so.");
                        h(ui, "The lanes");
                        ui.label("Ideas: rough thoughts, not defined well enough to start yet.\nReady: well defined (what to do + how to check it) and can be started. The board refuses Ready without those two; the orchestrator can help you define an idea (\"Discuss with orchestrator\"), or you fill it in via Edit.\nIn progress: an agent (omp), or you, is working on it. A red BLOCKED flag means it waits for something.\nReview: the agent says it is finished; you check it.\nDone: only after YOU approve. Done does not mean merged.\nA lane with more than 9 cards shows 9 at a time: use the arrows in its header.");
                        ui.label("Click a counter to filter the board, then click it again or choose All to reset. Changes lists events since your last visit. Decisions includes project decisions. Blocked also includes tasks waiting on dependencies: hover ↳ for titles and states.");
                        h(ui, "What the labels on a card mean");
                        ui.label("Agent working = omp is busy right now.\nAgent idle = it answered and waits for your next message in its terminal.\nAgent exited = its program ended normally (this does not mean the task is finished).\nAgent interrupted / failed = it stopped unexpectedly; the work stays in the branch.\nreport sent = the agent sent its final report (a claim, not proof).\nno report = the agent stopped before reporting: check manually.\ncaged = the agent runs isolated; red UNCAGED = no isolation at all.");
                        h(ui, "Orchestrator, messages, Challenge");
                        ui.label("Each project has one orchestrator: an omp session you talk to in a terminal (button \"Orchestrator\" on the board). It continues where it stopped and gets the current board state when it first opens and only what changed when it opens again. It creates ideas (it cannot mark a task ready), orders tasks, opens decisions, asks for worker starts and messages running workers; it cannot decide, start, approve or register folders, that stays with you. What agents created or changed shows the chip \"new\" (hover: who) until you open it. Several start requests can be ticked in the Agents view and started with one click. A message to a worker is shown on its run: queued, delivered or delivery unknown. \"Challenge a claim\" starts a fresh read-only session that sees only one claim and its evidence; its answer is stored as a draft note, never as a verdict.");
                        h(ui, "Same file / merge conflict");
                        ui.label("Each run works on its own copy of the repo. If two tasks edit the same file, AgentBoard warns you, because merging both may conflict. It never merges for you.");
                        h(ui, "Task chats");
                        ui.label("Double-click a card or list row to see its Chats. Terminal connects to a live agent. Join chat returns to an already reopened conversation. Open chat previews a restart; Transcript only reads the log.");
                        h(ui, "Closing the window");
                        ui.label("Closing the terminal window of an idle agent (waiting for your message) ends it, and nothing stays behind: an ended session leaves no tmux window. To carry on where you stopped (you quit omp, closed the window, or the run ended), use Resume on the task card or in the task view: it starts a NEW run of the same task that continues the same conversation in the same workspace, loads the task brief and the report tool, and sends nothing (the agent waits for you), so its reports keep arriving on the task; New run starts a fresh conversation in a new workspace instead. To only talk about a finished run, use Open chat on the run (omp continues the old session in a new cage, nothing is sent when it opens, nothing is reported), or Transcript to read it without any model. Escape in omp stops the current turn: the card then says idle (omp waits for you). \"Discuss with orchestrator\" on an already open orchestrator sends it a message (shown as queued, delivered or delivery unknown). An agent that is working keeps running in the background, and ends once it is idle and no window is open. Reopen a window with Terminal on the card or under Agents; \"...\" > Stop run ends a run by hand.");
                        h(ui, "Keyboard");
                        for (k, v) in [
                            ("Ctrl+K", "commands, projects, tasks and terminals"),
                            ("1 2 3 4", "Projects / Board / Agents / Settings"), ("R", "refresh"), ("N", "new project or task"),
                            ("/", "search tasks across all pages"), ("F / L", "toggle Needs you / live agents"),
                            ("Arrows + Enter", "select / open a task"), ("Page Up / Down", "previous / next nine tasks"),
                            ("Space / T", "preview / focus terminal"), ("Esc", "close search, preview, filter or dialog / back"),
                        ] {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(k).strong().monospace());
                                ui.label(v);
                            });
                        }
                        ui.label("Click a lane heading to fold it for this project. Filters and searches temporarily show matches in folded lanes. List shows all matching tasks; click a heading to sort, double-click a row to open it. Numbers in Ideas and Ready are queue positions; In progress is ranked by attention.");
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
                                if matches!(d, Dialog::StartRun { .. } | Dialog::ResumeRun { .. } | Dialog::Approve { .. } | Dialog::Orchestrator { .. } | Dialog::ChallengePreview { .. } | Dialog::StartBatch { .. }) {
                    // Approve: the ack checkbox rule is enforced by commit_dialog.
                    match self.check_shown_state(&d) {
                        Ok(()) => {
                            if !self.commit_dialog(d.clone()) {
                                self.dialog = Some(d);
                            }
                        }
                        Err(e) => {
                            self.fail(&e);
                            // Show the current state again instead of the stale one.
                            match &mut d {
                                Dialog::StartRun { task_id, opts, base, model, uncaged, open_terminal, preview, .. } => {
                                    let o = crate::app::start_opts(opts, base, model, *uncaged, *open_terminal);
                                    *preview = self.board.start_preview(task_id, &o).map_err(|e| e.to_string());
                                }
                                Dialog::ResumeRun { run_id, model, uncaged, preview, .. } => {
                                    *preview = self.board.resume_preview(run_id, &crate::app::resume_opts(model, *uncaged)).map_err(|e| e.to_string());
                                }
                                Dialog::Orchestrator { project, focus, preview, model } => {
                                    let m = if model.trim().is_empty() { None } else { Some(model.trim().to_string()) };
                                    *preview = self.board.advisory_preview(AdvisoryKind::Orchestrator, project, None, None, m.as_deref()).map(|mut p| { p.focus_task = focus.clone(); p }).map_err(|e| e.to_string());
                                }
                                Dialog::ChallengePreview { id, preview } => {
                                    *preview = self.board.get_advisory(id).and_then(|a| {
                                        let subject = agentboard_core::advisory::Subject { task_id: a.task_id.clone(), report_id: a.report_id.clone(), claim: a.claim.clone() };
                                        self.board.advisory_preview(AdvisoryKind::Challenge, &a.project_id, Some(&subject), Some(id), None)
                                    }).map_err(|e| e.to_string());
                                }
                                Dialog::StartBatch { requests, shown, .. } => {
                                    if let Ok(p) = self.batch_preview(requests) {
                                        *shown = p.lines;
                                    }
                                }
                                Dialog::Approve { task_id, issues, integration, shown, stamp, final_id, .. } => {
                                    if let Ok((i, n, s, st)) = self.approval_view(task_id, final_id.as_deref()) {
                                        *issues = i;
                                        *integration = n;
                                        *shown = s;
                                        *stamp = st;
                                    }
                                }
                                _ => {}
                            }
                            self.dialog = Some(d);
                        }
                    }
                } else if !self.commit_dialog(d.clone()) {
                    self.dialog = Some(d);
                }
            }
        }
    }
}
