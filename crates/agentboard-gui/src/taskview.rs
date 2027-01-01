use crate::app::*;
use crate::theme::*;
use crate::views::{dim_id, moves, short_age};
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
        // the newest run of the task, when it has ended: what "Resume" would continue
        let last_ended = td.runs.last().filter(|r| !r.status.is_active()).cloned();
        // ---- header
        ui.horizontal(|ui| {
            if link_btn(ui, &it(I_BACK, "Board")).clicked() {
                self.proj_tab = 0;
                self.acts.push(Action::Go(View::Board));
            }
            ui.label(dim("/"));
            copyable(ui, mono(&t.id));
            if link_btn(ui, "Linked knowledge").on_hover_text("Browse or add knowledge for this task").clicked() {
                self.knowledge.for_task(&t.project_id, &t.id);
                self.proj_tab = crate::knowledge::TAB;
                self.acts.push(Action::Go(View::Board));
            }
        });
        ui.horizontal_wrapped(|ui| {
            copyable(ui, RichText::new(one_line(&t.title)).size(22.0).family(bold_family()).color(CREAM()));
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            chip(ui, t.status.label(), task_color(t.status));
            chip(ui, t.task_type.as_str(), GRAY());
            if let Some(from) = t.unseen_from() {
                let r = chip(ui, "new", BLUE()).on_hover_text(format!("new from {from}: created by {}; shown until you have opened it", t.created_by));
                #[cfg(test)]
                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("task_new_chip", t.id.clone())), r.rect));
                let _ = r;
            }
            if let Some(r) = &active_run {
                chip(ui, &format!("{} {}", r.harness.label(), run_label(r.status)), run_color(r.status));
                if !r.caged { chip(ui, "UNCAGED", RED()); }
            }
            if !td.runs.is_empty() { chip(ui, td.report_state.label(), report_color(td.report_state)); }
            ui.label(dim(format!("status changed {}", ago(&t.status_changed_at))));
        });
        if let Some(from) = t.unseen_from() {
            ui.label(dim(format!("new from {from} (created by {}); shown until you have opened it", t.created_by)));
        }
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
                    match last_ended.clone() {
                        // the latest run ended: Resume is the main action, a fresh conversation the secondary one
                        Some(r) => {
                            self.resume_button(ui, &r, true);
                            if ghost(ui, &it(I_PLUS, "New run")).on_hover_text("A fresh conversation in a new workspace: preview the start and permissions, then start").clicked() {
                                self.acts.push(Action::QuickStart(t.id.clone()));
                            }
                        }
                        None => {
                            if primary(ui, &it(I_PLAY, "Start agent")).on_hover_text("Preview the start and permissions, then start").clicked() {
                                self.acts.push(Action::QuickStart(t.id.clone()));
                            }
                        }
                    }
                }
                (None, TaskStatus::Backlog) => {
                    if primary(ui, &it(I_BOLT, "Discuss with orchestrator")).on_hover_text("Open this project's orchestrator and name this task, so it starts with it").clicked() {
                        self.acts.push(Action::OpenOrchestrator(t.project_id.clone(), Some(t.id.clone())));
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
                if active_run.is_none() && matches!(t.status, TaskStatus::Ready | TaskStatus::InProgress) && ui.button(it(I_PLAY, if last_ended.is_some() { "New run with options..." } else { "Start agent with options..." })).on_hover_text("Choose branch, model, or start uncaged").clicked() {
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
                if ui.button(it(I_BAN, "Drop...")).on_hover_text("Not pursued: leaves the board, agents stop proposing it. Can be restored").clicked() {
                    self.dialog = Some(Dialog::DropTask { task_id: t.id.clone(), title: t.title.clone(), reason: String::new() });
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
        self.task_chats_ui(ui, &td);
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
                        if let Some(from) = d.unseen_from() {
                            chip(ui, "new", BLUE()).on_hover_text(format!("new from {from}; shown until you have opened it"));
                        }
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
            // the issues of the selected final plus the candidate checks (what the approval is bound to);
            // until the review has loaded, the default list
            let shown_issues: Vec<String> = self.review.as_ref().filter(|r| r.task_id == t.id).map(|r| r.evidence_issues.clone()).unwrap_or_else(|| td.issues.clone());
            if t.status != TaskStatus::Done && started {
                let col = if shown_issues.is_empty() { GREEN() } else { AMBER() };
                let resp = panel_frame().inner_margin(egui::Margin { left: 10, right: 5, top: 5, bottom: 5 }).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(it(I_EYE, "Before you approve")).family(bold_family()).color(col));
                    if shown_issues.is_empty() {
                        ui.label(dim("No open evidence issues recorded. Reports are agent statements, not proof: check the diff yourself."));
                    } else {
                        for i in &shown_issues {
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
            if !started {
                notes_ui(ui, &td.notes);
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
            self.binding_ui(ui, &t.id);
            // reports
            caption(ui, &format!("Reports ({})", td.reports.len()));
            ui.label(dim("A report is a statement by the agent (or by you), not proof."));
            for rep in td.reports.iter().rev() {
                self.report_ui(ui, rep, "all");
            }
            // answers of Challenge sessions, next to the reports they dispute: agent output, never a verdict
            notes_ui(ui, &td.notes);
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

    fn task_chats_ui(&mut self, ui: &mut egui::Ui, td: &crate::state::TaskData) {
        let count = td.runs.len() + td.challenges.len();
        if count == 0 { return; }
        let live_chat = |id: &str| td.reopened.get(id)?.iter().rev().find(|c| c.status.is_active());
        let height = (ui.available_height() * 0.3).clamp(48.0, 144.0);
        panel_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(format!("Chats {count}")).family(bold_family()).color(CREAM()));
            egui::ScrollArea::vertical().id_salt(("task_chats", &td.task.id))
                .max_height(height).min_scrolled_height(24.0).auto_shrink([false, true]).drag_to_scroll(false).show(ui, |ui| {
                // Keep live terminals first, even when an older conversation was reopened.
                for active in [true, false] {
                    for (i, r) in td.runs.iter().enumerate().rev() {
                        let chat = live_chat(&r.id);
                        if active != (r.status.is_active() || chat.is_some()) { continue; }
                        ui.push_id(&r.id, |ui| ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(format!("Worker #{}", i + 1)).color(CREAM())).on_hover_text(&r.id);
                            if let Some(c) = chat {
                                Self::advisory_status(ui, c.status);
                            } else {
                                ui.colored_label(run_color(r.status), run_label(r.status));
                            }
                            if !r.caged { chip(ui, "UNCAGED", RED()); }
                            if r.status.is_active() {
                                if link_btn(ui, &it(I_TERM, "Terminal")).clicked() {
                                    self.acts.push(Action::OpenTerminal(r.id.clone()));
                                }
                            } else {
                                self.ended_run_buttons(ui, r);
                            }
                            let model = chat.and_then(|c| c.model.as_deref()).or(r.model.as_deref()).unwrap_or(r.harness.label());
                            let time = chat.map(|c| &c.created_at).unwrap_or(&r.created_at);
                            ui.label(dim(format!("{}  {}", short_age(time), model))).on_hover_text(time);
                            if let Some(parent) = &r.resumed_from {
                                ui.label(dim(format!("from {parent}")));
                            }
                        }));
                    }
                    for (i, a) in td.challenges.iter().enumerate().rev() {
                        let session = live_chat(&a.id).unwrap_or(a);
                        if active != session.status.is_active() { continue; }
                        ui.push_id(&a.id, |ui| ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(format!("Challenge #{}", i + 1)).color(CREAM())).on_hover_text(&a.id);
                            Self::advisory_status(ui, session.status);
                            self.advisory_buttons(ui, a);
                            ui.label(dim(short_age(&session.created_at))).on_hover_text(&session.created_at);
                            ui.add(egui::Label::new(dim(one_line(&a.claim))).truncate()).on_hover_text(&a.claim);
                        }));
                    }
                }
            });
        });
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
            let usage = agentboard_core::usage::run_usage(&self.board.cfg, &r.id);
            let usage_text = agentboard_core::usage::run_usage_text(&usage);
            #[cfg(test)]
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("run_usage_text", r.id.clone())), usage_text.clone()));
            for l in usage_text.lines() {
                ui.label(dim(l));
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
            // chats of this run: the history of going back into it
            for c in td.reopened.get(&r.id).into_iter().flatten() {
                ui.label(dim(format!(
                    "chat reopened {} ({}){}{}",
                    &c.created_at[..19.min(c.created_at.len())],
                    c.status.as_str().replace('_', " "),
                    c.ended_at.as_ref().map(|e| format!(", ended {}", &e[..19.min(e.len())])).unwrap_or_default(),
                    if c.workspace_mode == "none" { ", without a workspace" } else { "" }
                )));
            }
            ui.horizontal_wrapped(|ui| {
                self.run_controls(ui, r);
            });
        });
    }

    fn report_ui(&mut self, ui: &mut egui::Ui, rep: &Report, salt: &str) {
        match (&rep.body, rep.valid) {
            (Some(b), true) => {
                let title = format!("[{}] {} - {} ({})", b.report_type, clip(&one_line(&b.summary), 90), ago(&rep.received_at), rep.source);
                egui::CollapsingHeader::new(title).id_salt((salt, &rep.id)).default_open(!rep.body.as_ref().map(|b| b.proposals.is_empty()).unwrap_or(true) && self.board.list_proposals(None, Some(&rep.task_id), Some(&rep.id), true).map(|v| !v.is_empty()).unwrap_or(false)).show(ui, |ui| {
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
                    if !b.proposals.is_empty() {
                        ui.label(RichText::new(format!("Proposals ({}): ideas of the worker, nothing happens unless you keep one", b.proposals.len())).strong());
                    }
                    for (n, p) in b.proposals.iter().enumerate() {
                        let index = n + 1;
                        let decision = self.board.proposal_decision(&rep.id, index).ok().flatten();
                        panel_frame().inner_margin(egui::Margin::same(5)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(format!("#{index}")).monospace());
                                copyable(ui, RichText::new(sanitize_display(p.title.trim())).color(CREAM()));
                            });
                            for (label, v) in [("Observation", &p.observation), ("Proposed experiment", &p.proposed_experiment), ("Expected benefit", &p.expected_benefit), ("Cost or downside", &p.cost_or_downside), ("Evidence", &p.evidence_ref), ("Scope", &p.scope)] {
                                if !v.trim().is_empty() {
                                    copyable(ui, format!("{label}: {}", sanitize_display(v.trim())));
                                }
                            }
                            match &decision {
                                Some(d) if d.decision == "kept" => {
                                    chip(ui, &format!("kept as idea {}", d.task_id.clone().unwrap_or_default()), GREEN());
                                }
                                Some(d) => {
                                    chip(ui, &d.decision, GRAY());
                                }
                                None => {
                                    ui.horizontal(|ui| {
                                        let keep = primary(ui, "Keep as idea");
                                        #[cfg(test)]
                                        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("keep_proposal", rep.id.clone(), index)), keep.rect));
                                        if keep.on_hover_text("Creates one backlog task from this proposal").clicked() {
                                            self.acts.push(Action::ProposalDecision { report_id: rep.id.clone(), index, keep: true });
                                        }
                                        let dismiss = ghost(ui, "Dismiss");
                                        #[cfg(test)]
                                        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("dismiss_proposal", rep.id.clone(), index)), dismiss.rect));
                                        if dismiss.clicked() {
                                            self.acts.push(Action::ProposalDecision { report_id: rep.id.clone(), index, keep: false });
                                        }
                                    });
                                }
                            }
                        });
                    }
                    ui.label(dim(format!("schema v{} | architecture impact: {} | report {}", b.schema_version, b.architecture_impact, rep.id)));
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

    /// The review panel's raw material, next to the selected final: what the review is bound to, the files
    /// of the work, the artifacts, the tests as reported and the reports of the run in order. Nothing here
    /// is summarised by the board.
    fn binding_ui(&mut self, ui: &mut egui::Ui, task_id: &str) {
        let Some(info) = self.review.clone().filter(|r| r.task_id == task_id) else { return };
        let bd = &info.binding;
        ui.separator();
        caption(ui, "Review is bound to");
        panel_frame().inner_margin(egui::Margin::same(6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label("Selected final report:");
                match &bd.final_id {
                    Some(f) => copyable(ui, mono(f)),
                    None => chip(ui, "none", AMBER()),
                };
                ui.label(dim(if bd.explicit { "(picked by you)" } else { "(default: latest valid final of the latest run)" }));
                if let Some(r) = &bd.run_id {
                    ui.label(dim(format!("run {r}")));
                }
            });
            if bd.finals.len() > 1 || bd.explicit {
                ui.label(dim("Final reports of this task (you can review another one):"));
                for f in &bd.finals {
                    ui.horizontal_wrapped(|ui| {
                        let selected = bd.final_id.as_deref() == Some(f.report_id.as_str());
                        copyable(ui, mono(&f.report_id));
                        ui.label(dim(format!("{} {}{}", f.run_id.clone().unwrap_or_else(|| format!("written by {}", f.source)), ago(&f.received_at), if f.default { "  [default]" } else { "" })));
                        if selected {
                            chip(ui, "reviewing", GREEN());
                        } else {
                            let b = ghost(ui, "Review this one");
                            #[cfg(test)]
                            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(("select_final", f.report_id.clone())), b.rect));
                            if b.clicked() {
                                self.acts.push(Action::SelectFinal(Some(f.report_id.clone())));
                            }
                        }
                    });
                }
                if bd.explicit && ghost(ui, "Back to the default").clicked() {
                    self.acts.push(Action::SelectFinal(None));
                }
            }
            match &bd.candidate {
                Some(c) => {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("Work state ({}):", c.kind));
                        copyable(ui, mono(&format!("{} {}", c.branch.clone().map(|b| format!("branch {b}")).unwrap_or_default(), c.head.clone().map(|h| h.chars().take(10).collect::<String>()).unwrap_or_default())));
                        copyable(ui, mono(&c.digest.chars().take(16).collect::<String>()));
                        if bd.candidate_provisional {
                            chip(ui, "PROVISIONAL: the run is still live", AMBER());
                        }
                    });
                }
                None => {
                    ui.label(dim("No work state could be read."));
                }
            }
            if let Some(why) = &bd.unbound_reason {
                ui.horizontal_wrapped(|ui| {
                    chip(ui, "UNBOUND", AMBER());
                    ui.label(dim(format!("{why}. You can still approve; the history will say so.")));
                });
            } else {
                ui.label(dim("A changed file, a new final report or changed issues make a pending approval ask you again."));
            }
        });
        if let Some(c) = &bd.candidate {
            if !c.entries.is_empty() {
                egui::CollapsingHeader::new(format!("Changed / new files in the work ({})", c.entries.len())).id_salt("cand_files").show(ui, |ui| {
                    for e in c.entries.iter().take(300) {
                        ui.label(RichText::new(format!("{:<2} {}  {}{}", e.state, e.path, e.size.map(|n| format!("{n} bytes")).unwrap_or_else(|| e.kind.clone()), e.note.as_ref().map(|n| format!("  ({n})")).unwrap_or_default())).monospace().small());
                    }
                    if c.entries.len() > 300 {
                        ui.label(dim(format!("... and {} more (agentboard review show --json lists all)", c.entries.len() - 300)));
                    }
                });
            }
        }
        if !info.artifacts.is_empty() {
            egui::CollapsingHeader::new(format!("Artifacts of the run ({})", info.artifacts.len())).id_salt("run_artifacts").show(ui, |ui| {
                for a in &info.artifacts {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&a.path).monospace().small());
                        ui.label(dim(format!("{} bytes", a.bytes)));
                    });
                    if a.is_image {
                        self.image_ui(ui, &a.run_id, &a.path, a.bytes);
                    }
                }
            });
        }
        if !info.tests.is_empty() {
            ui.label(RichText::new("Tests as reported (statements)").strong());
            for t in &info.tests {
                ui.horizontal_wrapped(|ui| {
                    let col = match t.result {
                        TestResult::Passed => GREEN(),
                        TestResult::Failed => RED(),
                        _ => AMBER(),
                    };
                    chip(ui, t.result.as_str(), col);
                    copyable(ui, clip(&one_line(&t.command_or_description), 140));
                    if let Some(e) = &t.evidence_reference {
                        let (txt, c) = match t.evidence_present {
                            Some(true) => ("evidence file present in the run's artifacts", GREEN()),
                            Some(false) => ("evidence file NOT found in the run's artifacts", RED()),
                            None => ("not checked", GRAY()),
                        };
                        ui.label(dim(format!("evidence: {}", clip(&one_line(e), 80))));
                        chip(ui, txt, c);
                    }
                });
            }
        }
        if !info.run_reports.is_empty() {
            ui.label(RichText::new(format!("Reports of run {} in the order they arrived", bd.run_id.clone().unwrap_or_default())).strong());
            for rep in info.run_reports.clone().iter() {
                self.report_ui(ui, rep, "run");
            }
        }
    }

    /// A PNG artifact, decoded on demand: at most 4 MiB of file and 4096 x 4096 pixels, never a symlink.
    fn image_ui(&mut self, ui: &mut egui::Ui, run_id: &str, path: &str, bytes: u64) {
        const MAX_BYTES: u64 = 4 * 1024 * 1024;
        const MAX_SIDE: u32 = 4096;
        let key = format!("{run_id}/{path}");
        egui::CollapsingHeader::new(format!("show image {path}")).id_salt(("img", &key)).show(ui, |ui| {
            if bytes > MAX_BYTES {
                ui.label(dim(format!("not shown: {bytes} bytes is over the {MAX_BYTES} byte limit")));
                return;
            }
            if !self.images.contains_key(&key) {
                let loaded = agentboard_core::review::read_run_artifact(&self.board, run_id, path, MAX_BYTES).map_err(|e| e.to_string()).and_then(|data| {
                    use image::ImageDecoder;
                    let dec = image::codecs::png::PngDecoder::new(std::io::Cursor::new(data)).map_err(|e| e.to_string())?;
                    let (w, h) = dec.dimensions();
                    if w > MAX_SIDE || h > MAX_SIDE {
                        return Err(format!("not shown: {w} x {h} pixels is over the {MAX_SIDE} x {MAX_SIDE} limit"));
                    }
                    let img = image::DynamicImage::from_decoder(dec).map_err(|e| e.to_string())?.to_rgba8();
                    let ci = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
                    Ok(self.ctx.load_texture(format!("artifact:{key}"), ci, egui::TextureOptions::LINEAR))
                });
                self.images.insert(key.clone(), loaded);
            }
            match self.images.get(&key) {
                Some(Ok(tex)) => {
                    let size = tex.size_vec2();
                    let scale = (ui.available_width() / size.x).min(1.0);
                    ui.image((tex.id(), size * scale));
                }
                Some(Err(e)) => {
                    ui.label(dim(e.clone()));
                }
                None => {}
            }
        });
    }
}

/// Answers of Challenge sessions (draft notes): agent output, never a verdict.
fn notes_ui(ui: &mut egui::Ui, notes: &[TaskNote]) {
    for n in notes {
        let resp = panel_frame().inner_margin(egui::Margin { left: 10, right: 5, top: 5, bottom: 5 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(it(I_BOLT, &sanitize_display(&n.label))).color(PURPLE()));
            copyable(ui, sanitize_display(n.body.trim()));
            ui.label(dim(format!("stored {}", ago(&n.created_at))));
        });
        accent_bar(ui, resp.response.rect, PURPLE());
    }
}
