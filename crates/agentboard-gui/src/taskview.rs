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
    ui.label(RichText::new(title).size(15.0).strong().color(egui::Color32::from_rgb(251, 241, 199)));
    ui.label(sanitize_display(text.trim()));
    ui.add_space(4.0);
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
        ui.horizontal(|ui| {
            if ui.button("< Board (Esc)").clicked() {
                self.acts.push(Action::Go(View::Board));
            }
            ui.heading(one_line(&t.title));
            dim_id(ui, &t.id);
            chip(ui, t.status.label(), task_color(t.status));
            chip(ui, t.task_type.as_str(), GRAY);
            ui.label(dim(format!("last status change {}", ago(&t.status_changed_at))));
        });
        if t.status == TaskStatus::Blocked {
            ui.colored_label(RED, format!("Blocked: {}", one_line(&t.blocked_reason)));
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("Edit").clicked() {
                self.dialog = Some(Dialog::EditTask { task_id: t.id.clone(), version: t.version, f: form_from(&t) });
            }
            let active = td.runs.iter().any(|r| r.status.is_active());
            if matches!(t.status, TaskStatus::Ready | TaskStatus::InProgress) && !active && ui.button("Start Pi...").clicked() {
                self.acts.push(Action::PrepareStart { task_id: t.id.clone(), request: None });
            }
            for (label, to) in moves(t.status) {
                if ui.button(label).clicked() {
                    self.card_move(&t.id, to);
                }
            }
            if ui.button("Submit report...").on_hover_text("Write a report yourself (e.g. for work done without an agent)").clicked() {
                self.dialog = Some(Dialog::SubmitReport { task_id: t.id.clone(), rtype: 2, summary: String::new(), tests: String::new(), open_items: String::new() });
            }
            if ui.button("+ Dependency").clicked() {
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
            }
            if ui.button("+ Decision").clicked() {
                self.dialog = Some(Dialog::NewDecision { project: t.project_id.clone(), task: Some(t.id.clone()), title: String::new(), body: String::new() });
            }
            egui::ComboBox::from_id_salt("override").selected_text("Override move...").show_ui(ui, |ui| {
                for s in TaskStatus::ALL.iter().filter(|s| **s != t.status && **s != TaskStatus::Done) {
                    if ui.selectable_label(false, format!("force > {}", s.label())).clicked() {
                        self.dialog = Some(Dialog::Override { task_id: t.id.clone(), to: *s, reason: String::new() });
                    }
                }
            });
        });
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // verification overview first: this is what decides about done
            let rs = td.report_state;
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Report state:").strong());
                ui.label(RichText::new(rs.label()).color(report_color(rs)));
            });
            if t.status != TaskStatus::Done {
                if td.issues.is_empty() {
                    ui.label(dim("No open evidence issues recorded. Reports are agent statements, not proof: check the diff yourself."));
                } else {
                    panel_frame().show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new("Open evidence issues / contradictions").strong().color(AMBER));
                        for i in &td.issues {
                            ui.label(format!("\u{2022} {i}"));
                        }
                    });
                }
            }
            if let Some(i) = &td.integration {
                ui.label(RichText::new(i).color(AMBER));
            }
            ui.separator();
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
            ui.separator();
            ui.label(RichText::new("Dependencies").strong());
            if t.dependencies.is_empty() {
                ui.label(dim("none"));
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
            ui.separator();
            ui.label(RichText::new("Agent runs").strong());
            if td.runs.is_empty() {
                ui.label(dim("No runs yet."));
            }
            for r in td.runs.iter().rev() {
                self.task_run_ui(ui, r, &td);
            }
            // review: changes
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Changes, branch, worktree").strong());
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
                                    ui.colored_label(AMBER, "Uncommitted changes exist in the worktree; they are not part of any merge until committed.");
                                }
                            }
                            if let (Some(tg), Some(m)) = (&rc.target, &rc.merge_check) {
                                let (txt, col) = match m.clean {
                                    Some(true) => ("no textual conflicts (committed state only)", GREEN),
                                    Some(false) => ("CONFLICTS reported by git", RED),
                                    None => ("unknown", AMBER),
                                };
                                ui.horizontal(|ui| {
                                    ui.label(format!("Merge into {tg}:"));
                                    ui.colored_label(col, txt);
                                });
                                if !m.conflicting_files.is_empty() {
                                    ui.colored_label(RED, format!("conflicting: {}", m.conflicting_files.join(", ")));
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
                        ui.colored_label(AMBER, format!("Overlap: {} and {} both change {} - {}", o.task_a, o.task_b, o.files.join(", "), o.note));
                    }
                }
            }
            // reports
            ui.separator();
            ui.label(RichText::new(format!("Reports ({})", td.reports.len())).strong());
            ui.label(dim("A report is a statement by the agent (or by you), not proof."));
            for rep in td.reports.iter().rev() {
                self.report_ui(ui, rep);
            }
            // decisions
            if !td.decisions.is_empty() {
                ui.separator();
                ui.label(RichText::new("Decisions linked to this task").strong());
                for d in &td.decisions {
                    ui.horizontal_wrapped(|ui| {
                        chip(ui, d.status.as_str(), if d.status == DecisionStatus::Open { AMBER } else { GRAY });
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
                    ui.label(RichText::new(format!("{}  {:<14} {:<22} {}", &e.ts[..19.min(e.ts.len())], e.actor, e.kind, clip(&one_line(&e.message), 100))).small().monospace());
                }
            });
        });
        self.td = Some(td);
    }

    fn task_run_ui(&mut self, ui: &mut egui::Ui, r: &Run, td: &crate::state::TaskData) {
        panel_frame().inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                chip(ui, run_label(r.status), run_color(r.status));
                if r.caged { chip(ui, "cage ACTIVE", GREEN); } else { chip(ui, "NO CAGE", RED); }
                ui.label(RichText::new(&r.id).monospace());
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
                    ui.label(sanitize_display(&b.summary));
                    for (name, list) in [("Changes", &b.changes), ("Open items", &b.open_items), ("Decisions needed", &b.decisions_needed), ("Risks", &b.risks)] {
                        if !list.is_empty() {
                            ui.label(RichText::new(name).strong());
                            for x in list {
                                ui.label(format!("\u{2022} {}", one_line(x)));
                            }
                        }
                    }
                    ui.label(RichText::new("Tests / checks").strong());
                    if b.tests.is_empty() {
                        ui.colored_label(AMBER, "none listed");
                    }
                    for t in &b.tests {
                        let col = match t.result {
                            TestResult::Passed => GREEN,
                            TestResult::Failed => RED,
                            TestResult::NotRun => AMBER,
                            TestResult::Unknown => AMBER,
                        };
                        ui.horizontal_wrapped(|ui| {
                            chip(ui, t.result.as_str(), col);
                            ui.label(clip(&one_line(&t.command_or_description), 140));
                            if let Some(e) = &t.evidence_reference {
                                ui.label(dim(format!("evidence: {}", clip(&one_line(e), 100))));
                            }
                        });
                    }
                    ui.label(dim(format!("architecture impact: {} | report {}", b.architecture_impact, rep.id)));
                });
            }
            _ => {
                ui.colored_label(RED, format!("REJECTED report {} ({}): {}", rep.id, rep.source_file.clone().unwrap_or_default(), one_line(rep.rejection_reason.as_deref().unwrap_or(""))));
            }
        }
    }
}
