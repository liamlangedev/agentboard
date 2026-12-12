use crate::app::*;
use crate::theme::*;
use crate::views::{dim_id, moves};
use agentboard_core::model::*;
use agentboard_core::util::{ago, clip, one_line, sanitize_display};
use eframe::egui::{self, RichText};

fn section(ui: &mut egui::Ui, title: &str, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    caption(ui, title);
    copyable(ui, sanitize_display(text.trim()));
}

fn form_from(t: &Task) -> TaskForm {
    TaskForm {
        title: t.title.clone(),
        task_type: TaskType::ALL.iter().position(|x| *x == t.task_type).unwrap_or(0),
        description: t.description.clone(),
        goal: t.goal.clone(),
        inputs: t.inputs.clone(),
        constraints: t.constraints.clone(),
        acceptance: t.acceptance_criteria.clone(),
        evidence: t.required_evidence.clone(),
        contract: t.interface_contract.clone(),
        repo: t.repository_id.clone(),
        workdir: t.workdir.clone().unwrap_or_default(),
        ready: false,
    }
}

/// The history lines of the messages sent to one run: (state, text). State is what the board recorded:
/// `queued`, `delivered` or `delivery unknown`.
pub fn message_lines(messages: &[RunMessage], run_id: &str) -> Vec<(String, String)> {
    messages
        .iter()
        .filter(|m| m.run_id == run_id)
        .map(|m| {
            let seen = match (&m.delivered_at, &m.acknowledged_at) {
                (Some(d), Some(a)) => format!(", handed to the agent {} and a turn started {}", ago(d), ago(a)),
                (Some(d), None) => format!(", handed to the agent {}; no turn since", ago(d)),
                _ => String::new(),
            };
            (m.state.clone(), format!("#{} from {} {}{}: {}", m.seq, m.sender, ago(&m.created_at), seen, one_line(&m.text)))
        })
        .collect()
}

impl App {
    pub fn view_task(&mut self, ui: &mut egui::Ui) {
        let Some(td) = self.td.take() else {
            ui.label("Task not found.");
            if ui.button("Back to board").clicked() {
                self.acts.push(Action::Go(View::Board));
            }
            return;
        };
        let t = td.task.clone();
        let active_run = td.runs.iter().find(|r| r.status.is_active()).cloned();
        // ---- header
        ui.horizontal(|ui| {
            if link_btn(ui, &it(I_BACK, "Board")).on_hover_text("Esc").clicked() {
                self.acts.push(Action::Go(View::Board));
            }
            ui.label(dim("/"));
            copyable(ui, mono(&t.id));
        });
        ui.horizontal_wrapped(|ui| {
            copyable(ui, RichText::new(one_line(&t.title)).size(22.0).family(bold_family()).color(CREAM()));
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            chip(ui, t.status.label(), task_color(t.status));
            chip(ui, t.task_type.as_str(), GRAY());
            if let Some(r) = &active_run {
                chip(ui, &format!("{} {}", r.harness.label(), run_label(r.status)), run_color(r.status));
                if !r.caged { chip(ui, "UNCAGED", RED()); }
            }
            if !td.runs.is_empty() { chip(ui, td.report_state.label(), report_color(td.report_state)); }
            ui.label(dim(format!("status changed {}", ago(&t.status_changed_at))));
        });
        if t.status == TaskStatus::Blocked {
            banner(ui, RED(), |ui| ui.label(RichText::new(it(I_BAN, &format!("Blocked: {}", one_line(&t.blocked_reason)))).color(RED())));
        }
        // ---- actions: one contextual primary, a few ghosts, the rest in "More"
        ui.horizontal_wrapped(|ui| {
            match (&active_run, t.status) {
                (Some(r), _) => {
                    if primary(ui, &it(I_TERM, "Open terminal")).clicked() {
                        self.acts.push(Action::OpenTerminal(r.id.clone()));
                    }
                }
                (None, TaskStatus::Ready | TaskStatus::InProgress) => {
                    if primary(ui, &it(I_PLAY, "Start Pi")).on_hover_text("Preview the start and permissions before confirming").clicked() {
                        self.acts.push(Action::QuickStart(t.id.clone()));
                    }
                }
                (None, TaskStatus::Backlog) => {
                    if primary(ui, &it(I_BOLT, "Define with Hermes")).clicked() {
                        self.acts.push(Action::Hermes(agentboard_core::hermes::HermesMode::Task(t.id.clone())));
                    }
                }
                (None, TaskStatus::Review) => {
                    if primary(ui, &it(I_CHECK, "Approve as done...")).clicked() {
                        self.card_move(&t.id, TaskStatus::Done);
                    }
                }
                _ => {}
            }
            for (label, to) in moves(t.status) {
                if to == TaskStatus::Done && active_run.is_none() {
                    continue; // already the primary action
                }
                if ghost(ui, label).clicked() {
                    self.card_move(&t.id, to);
                }
            }
            if ghost(ui, &it(I_EDIT, "Edit")).clicked() {
                self.dialog = Some(Dialog::EditTask { task_id: t.id.clone(), version: t.version, f: form_from(&t) });
            }
            ui.menu_button(RichText::new("More...").color(TEXT()), |ui| {
                if active_run.is_none() && matches!(t.status, TaskStatus::Ready | TaskStatus::InProgress) && ui.button(it(I_PLAY, "Start agent with options...")).on_hover_text("Choose agent (Pi or omp), branch, model, or start uncaged").clicked() {
                    self.acts.push(Action::PrepareStart { task_id: t.id.clone(), request: None });
                    ui.close_menu();
                }
                if ui.button(it(I_FILE, "Submit a report yourself")).on_hover_text("For work done without an agent").clicked() {
                    self.dialog = Some(Dialog::SubmitReport { task_id: t.id.clone(), rtype: 2, summary: String::new(), tests: String::new(), open_items: String::new() });
                    ui.close_menu();
                }
                if ui.button(it(I_LINK, "Add dependency")).clicked() {
                    let choices: Vec<(String, String)> = self
                        .pd
                        .as_ref()
                        .map(|p| p.cards.iter().filter(|c| c.task.id != t.id && !t.dependencies.contains(&c.task.id)).map(|c| (c.task.id.clone(), c.task.title.clone())).collect())
                        .unwrap_or_default();
                    if choices.is_empty() {
                        self.ok("No other task available as dependency.");
                    } else {
                        self.dialog = Some(Dialog::AddDep { task_id: t.id.clone(), choices, chosen: 0 });
                    }
                    ui.close_menu();
                }
                if ui.button(it(I_BOLT, "Challenge a claim...")).on_hover_text("A fresh read-only session that sees only one claim and its evidence").clicked() {
                    self.dialog = Some(Dialog::NewChallenge { task_id: t.id.clone(), report_id: None, claim: String::new() });
                    ui.close_menu();
                }
                if ui.button(it(I_GAVEL, "Open a decision")).clicked() {
                    self.dialog = Some(Dialog::NewDecision { project: t.project_id.clone(), task: Some(t.id.clone()), title: String::new(), body: String::new() });
                    ui.close_menu();
                }
                ui.separator();
                ui.label(dim("Explicit override (recorded with reason)"));
                for st in TaskStatus::ALL.iter().filter(|x| **x != t.status && **x != TaskStatus::Done) {
                    if ui.button(format!("Force to {}", st.label())).clicked() {
                        self.dialog = Some(Dialog::Override { task_id: t.id.clone(), to: *st, reason: String::new() });
                        ui.close_menu();
                    }
                }
            });
        });
        ui.add_space(2.0);
        egui::ScrollArea::vertical().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).drag_to_scroll(false).auto_shrink([false, false]).show(ui, |ui| {
            // comfortable reading width, centered under the action row
            let full = ui.available_width();
            let col = 722.0_f32.min(full);
            ui.horizontal_top(|ui| {
            ui.add_space(((full - col) / 2.0).max(0.0));
            ui.vertical(|ui| {
            ui.set_width(col);
            // ---- open decisions: the questions waiting for you, with their full text
            for d in td.decisions.iter().filter(|d| d.status == DecisionStatus::Open) {
                let resp = panel_frame().inner_margin(egui::Margin { left: 10, right: 5, top: 5, bottom: 5 }).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(it(I_GAVEL, "Decision needed")).family(bold_family()).color(AMBER()));
                        if ghost(ui, "Decide").clicked() {
                            self.dialog = Some(Dialog::Decide { id: d.id.clone(), title: d.title.clone(), outcome: String::new() });
                        }
                    });
                    copyable(ui, RichText::new(sanitize_display(d.title.trim())).color(CREAM()));
                    if !d.body.trim().is_empty() {
                        copyable(ui, sanitize_display(d.body.trim()));
                    }
                });
                accent_bar(ui, resp.response.rect, AMBER());
            }
            // ---- verification first: this is what decides about done
            let started = !td.runs.is_empty() || !td.reports.is_empty() || t.status == TaskStatus::Review;
            if t.status != TaskStatus::Done && started {
                let col = if td.issues.is_empty() { GREEN() } else { AMBER() };
                let resp = panel_frame().inner_margin(egui::Margin { left: 10, right: 5, top: 5, bottom: 5 }).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(it(I_EYE, "Before you approve")).family(bold_family()).color(col));
                    if td.issues.is_empty() {
                        ui.label(dim("No open evidence issues recorded. Reports are agent statements, not proof: check the diff yourself."));
                    } else {
                        for i in &td.issues {
                            copyable(ui, RichText::new(format!("\u{2022}  {i}")).size(13.0));
                        }
                    }
                    if let Some(i) = &td.integration {
                        copyable(ui, RichText::new(it(I_BRANCH, i)).size(13.0).color(ORANGE()));
                    }
                });
                accent_bar(ui, resp.response.rect, col);
            } else if let Some(i) = &td.integration {
                ui.label(RichText::new(it(I_BRANCH, i)).color(ORANGE()));
            }
            section(ui, "Description", &t.description);
            section(ui, "Goal", &t.goal);
            section(ui, "Inputs", &t.inputs);
            section(ui, "Constraints / out of scope", &t.constraints);
            section(ui, "Interface contract", &t.interface_contract);
            section(ui, "Acceptance criteria", &t.acceptance_criteria);
            section(ui, "Required evidence", &t.required_evidence);
            if let Some(w) = &t.workdir {
                ui.label(dim(format!("Work folder: {w}")));
            }
            if let Some(r) = &t.repository_id {
                ui.label(dim(format!("Repository: {r}")));
            }
            // dependencies
            if !t.dependencies.is_empty() {
                caption(ui, "Depends on");
            }
            for d in &t.dependencies {
                let dt = self.board.get_task(d).ok();
                ui.horizontal(|ui| {
                    if let Some(dt) = &dt {
                        chip(ui, dt.status.label(), task_color(dt.status));
                        if ui.link(one_line(&dt.title)).clicked() {
                            self.acts.push(Action::OpenTask(dt.id.clone()));
                        }
                    }
                    dim_id(ui, d);
                    if ui.small_button("remove").clicked() {
                        self.acts.push(Action::RemoveDep { task: t.id.clone(), dep: d.clone() });
                    }
                });
            }
            // runs
            caption(ui, "Agent runs");
            if td.runs.is_empty() {
                ui.label(dim("No runs yet."));
            }
            for r in td.runs.iter().rev() {
                self.task_run_ui(ui, r, &td);
            }
            // answers of Challenge sessions: agent output, never a verdict
            for n in &td.notes {
                let resp = panel_frame().inner_margin(egui::Margin { left: 10, right: 5, top: 5, bottom: 5 }).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(it(I_BOLT, &sanitize_display(&n.label))).color(PURPLE()));
                    copyable(ui, sanitize_display(n.body.trim()));
                    ui.label(dim(format!("stored {}", ago(&n.created_at))));
                });
                accent_bar(ui, resp.response.rect, PURPLE());
            }
            if started {
            // review: changes
            ui.separator();
            ui.horizontal(|ui| {
                caption(ui, "Changes, branch, worktree");
                if ui.small_button("reload git info").clicked() {
                    self.acts.push(Action::ReloadReview(t.id.clone()));
                }
                if self.jobs.review_running {
                    ui.label(dim("reading git..."));
                }
            });
            match &self.review {
                None => {
                    ui.label(dim("(git information loads in the background)"));
                }
                Some(info) => {
                    for rc in &info.runs {
                        if rc.branch.is_none() {
                            continue;
                        }
                        panel_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(format!("Run {}  branch {}", rc.run_id, rc.branch.clone().unwrap_or_default()));
                            ui.label(dim(format!("worktree {}{}", rc.worktree.clone().unwrap_or_default(), if rc.worktree_exists { "" } else { "  (MISSING)" })));
                            ui.label(dim(format!("base {} = {}", rc.base_ref.clone().unwrap_or_default(), rc.base_commit.clone().unwrap_or_default())));
                            if let Some(c) = &rc.changes {
                                ui.label(format!("{} changed file(s), {} commit(s) ahead of base, {} uncommitted entr(y/ies)", c.files.len(), c.commits_ahead.len(), c.uncommitted.len()));
                                for f in c.files.iter().take(25) {
                                    ui.label(RichText::new(f).monospace().small());
                                }
                                if c.files.len() > 25 {
                                    ui.label(dim(format!("... and {} more", c.files.len() - 25)));
                                }
                                if !c.uncommitted.is_empty() {
                                    ui.colored_label(AMBER(), "Uncommitted changes exist in the worktree; they are not part of any merge until committed.");
                                }
                            }
                            if let (Some(tg), Some(m)) = (&rc.target, &rc.merge_check) {
                                let (txt, col) = match m.clean {
                                    Some(true) => ("no textual conflicts (committed state only)", GREEN()),
                                    Some(false) => ("CONFLICTS reported by git", RED()),
                                    None => ("unknown", AMBER()),
                                };
                                ui.horizontal(|ui| {
                                    ui.label(format!("Merge into {tg}:"));
                                    ui.colored_label(col, txt);
                                });
                                if !m.conflicting_files.is_empty() {
                                    ui.colored_label(RED(), format!("conflicting: {}", m.conflicting_files.join(", ")));
                                }
                            }
                            if !rc.note.is_empty() {
                                ui.label(dim(&rc.note));
                            }
                            if rc.worktree_exists && ui.button("Show diff").clicked() {
                                self.acts.push(Action::ShowDiff(rc.run_id.clone()));
                            }
                            ui.label(dim("Merging is done by you with git; AgentBoard never merges or pushes."));
                        });
                    }
                    for o in &info.overlaps {
                        ui.colored_label(AMBER(), format!("Overlap: {} and {} both change {} - {}", o.task_a, o.task_b, o.files.join(", "), o.note));
                    }
                }
            }
            // reports
            caption(ui, &format!("Reports ({})", td.reports.len()));
            ui.label(dim("A report is a statement by the agent (or by you), not proof."));
            for rep in td.reports.iter().rev() {
                self.report_ui(ui, rep);
            }
            }
            // decisions
            if td.decisions.iter().any(|d| d.status != DecisionStatus::Open) {
                ui.separator();
                caption(ui, "Decided / superseded");
                for d in td.decisions.iter().filter(|d| d.status != DecisionStatus::Open) {
                    ui.horizontal_wrapped(|ui| {
                        chip(ui, d.status.as_str(), if d.status == DecisionStatus::Open { AMBER() } else { GRAY() });
                        ui.label(one_line(&d.title));
                        if !d.outcome.is_empty() {
                            ui.label(dim(format!("> {}", clip(&one_line(&d.outcome), 100))));
                        }
                        if d.status == DecisionStatus::Open && ui.small_button("Decide").clicked() {
                            self.dialog = Some(Dialog::Decide { id: d.id.clone(), title: d.title.clone(), outcome: String::new() });
                        }
                    });
                }
            }
            // history
            ui.separator();
            egui::CollapsingHeader::new(RichText::new("History").strong()).default_open(false).show(ui, |ui| {
                for e in &td.events {
                    copyable(ui, RichText::new(format!("{}  {:<14} {:<22} {}", &e.ts[..19.min(e.ts.len())], e.actor, e.kind, clip(&one_line(&e.message), 100))).small().monospace());
                }
            });
            });
            });
        });
        self.td = Some(td);
    }

    fn task_run_ui(&mut self, ui: &mut egui::Ui, r: &Run, td: &crate::state::TaskData) {
        panel_frame().inner_margin(egui::Margin::same(5)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                chip(ui, run_label(r.status), run_color(r.status));
                if r.caged { chip(ui, "cage ACTIVE", GREEN()); } else { chip(ui, "NO CAGE", RED()); }
                copyable(ui, RichText::new(&r.id).monospace());
                ui.label(dim(format!("created {} by {}", ago(&r.created_at), r.created_by)));
            });
            let has_final = td.reports.iter().any(|x| x.run_id.as_deref() == Some(&r.id) && x.valid && x.body.as_ref().map(|b| b.report_type == ReportType::Final).unwrap_or(false));
            ui.label(dim(format!(
                "last recorded event {} | agent signal: {} | final report: {}{}",
                r.last_event_at.as_deref().map(ago).unwrap_or_else(|| "none".into()),
                r.activity,
                if has_final { "received" } else if r.status.is_active() { "pending" } else { "MISSING" },
                r.exit_code.map(|c| format!(" | exit code {c} (process result only)")).unwrap_or_default()
            )));
            if !r.status_note.is_empty() {
                ui.label(dim(clip(&one_line(&r.status_note), 160)));
            }
            // messages the orchestrator sent to this run, with the board's own record of what became of them
            let lines = message_lines(&td.messages, &r.id);
            if !lines.is_empty() {
                ui.label(RichText::new("Messages from the orchestrator").strong());
                for (state, line) in lines {
                    let col = match state.as_str() { "delivered" => GREEN(), "queued" => AMBER(), _ => RED() };
                    ui.horizontal_wrapped(|ui| {
                        chip(ui, &state, col);
                        copyable(ui, line);
                    });
                }
            }
            self.permissions_ui(ui, r);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Open / reconnect terminal").clicked() {
                    self.acts.push(Action::OpenTerminal(r.id.clone()));
                }
                self.run_controls(ui, r);
            });
        });
    }

    fn report_ui(&mut self, ui: &mut egui::Ui, rep: &Report) {
        match (&rep.body, rep.valid) {
            (Some(b), true) => {
                let title = format!("[{}] {} - {} ({})", b.report_type, clip(&one_line(&b.summary), 90), ago(&rep.received_at), rep.source);
                egui::CollapsingHeader::new(title).id_salt(&rep.id).show(ui, |ui| {
                    copyable(ui, sanitize_display(&b.summary));
                    for (name, list) in [("Changes", &b.changes), ("Open items", &b.open_items), ("Decisions needed", &b.decisions_needed), ("Risks", &b.risks)] {
                        if !list.is_empty() {
                            ui.label(RichText::new(name).strong());
                            for x in list {
                                copyable(ui, format!("\u{2022} {}", one_line(x)));
                            }
                        }
                    }
                    ui.label(RichText::new("Tests / checks").strong());
                    if b.tests.is_empty() {
                        ui.colored_label(AMBER(), "none listed");
                    }
                    for t in &b.tests {
                        let col = match t.result {
                            TestResult::Passed => GREEN(),
                            TestResult::Failed => RED(),
                            TestResult::NotRun => AMBER(),
                            TestResult::Unknown => AMBER(),
                        };
                        ui.horizontal_wrapped(|ui| {
                            chip(ui, t.result.as_str(), col);
                            copyable(ui, clip(&one_line(&t.command_or_description), 140));
                            if let Some(e) = &t.evidence_reference {
                                ui.label(dim(format!("evidence: {}", clip(&one_line(e), 100))));
                            }
                        });
                    }
                    ui.label(dim(format!("architecture impact: {} | report {}", b.architecture_impact, rep.id)));
                    if ui.button(it(I_BOLT, "Challenge a claim of this report...")).on_hover_text("A fresh read-only session that sees only the claim and the evidence").clicked() {
                        self.dialog = Some(Dialog::NewChallenge { task_id: rep.task_id.clone(), report_id: Some(rep.id.clone()), claim: String::new() });
                    }
                });
            }
            _ => {
                ui.colored_label(RED(), format!("REJECTED report {} ({}): {}", rep.id, rep.source_file.clone().unwrap_or_default(), one_line(rep.rejection_reason.as_deref().unwrap_or(""))));
            }
        }
    }
}
