use super::{forms::task_choice, status_color};
use crate::state::ProjectData;
use crate::theme::*;
use agentboard_core::context::{ContextEntry, ContextPreview, ContextPriority, ProfileOrigin, ROLES};
use agentboard_core::util::{one_line, sanitize_display};
use agentboard_core::{AbResult, Board};
use eframe::egui::{self, RichText, ScrollArea, Ui};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum View {
    Structured,
    Omitted,
    Links,
    Raw,
}

pub(super) enum Outcome {
    Keep,
    Close,
    Open(String),
}

pub(super) struct Preview {
    role: String,
    task: Option<String>,
    packet: Option<AbResult<ContextPreview>>,
    view: View,
}

impl Preview {
    pub(super) fn new(role: &str, task: Option<String>) -> Self {
        Self { role: role.into(), task, packet: None, view: View::Structured }
    }

    pub(super) fn invalidate(&mut self) {
        self.packet = None;
    }

    pub(super) fn show(&mut self, ui: &mut Ui, pd: &ProjectData, board: &Board) -> Outcome {
        let mut outcome = Outcome::Keep;
        ui.horizontal_wrapped(|ui| {
            if link_btn(ui, "Back to knowledge").clicked() { outcome = Outcome::Close; }
            ui.separator();
            ui.label(RichText::new("Context preview").strong().size(19.0).color(CREAM()));
        });
        let inline = ui.available_width() >= 520.0;
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label("Role");
            egui::ComboBox::from_id_salt("preview_role").width(122.0).selected_text(&self.role).show_ui(ui, |ui| {
                for role in std::iter::once("auto").chain(ROLES.iter().copied()) {
                    if ui.selectable_label(self.role == role, role).clicked() {
                        self.role = role.into();
                        changed = true;
                    }
                }
            });
            if inline {
                ui.add_space(8.0);
                ui.label("Task");
                changed |= task_choice(ui, pd, &mut self.task, "Project only");
            }
        });
        if !inline {
            changed |= task_choice(ui, pd, &mut self.task, "Project only");
        }
        if changed { self.invalidate(); }
        let result = self.packet.get_or_insert_with(|| board.context_preview(&pd.project.id, self.task.as_deref(), &self.role));
        let packet = match result {
            Ok(packet) => packet,
            Err(e) => {
                ui.colored_label(RED(), format!("Cannot preview context: {e}"));
                if ghost(ui, "Retry").clicked() { self.invalidate(); }
                return outcome;
            }
        };
        if (self.view == View::Links && packet.links.is_empty()) || (self.view == View::Omitted && packet.coverage.omitted == 0) {
            self.view = View::Structured;
        }
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.view, View::Structured, "Structured");
            if packet.coverage.omitted > 0 {
                ui.selectable_value(&mut self.view, View::Omitted, format!("Omitted  {}", packet.coverage.omitted));
            }
            if !packet.links.is_empty() {
                ui.selectable_value(&mut self.view, View::Links, format!("Links  {}", packet.links.len()));
            }
            ui.selectable_value(&mut self.view, View::Raw, "Raw packet");
            if ghost(ui, "Copy context").on_hover_text("Copy the exact knowledge packet, without preview annotations").clicked() {
                ui.ctx().copy_text(packet.text.clone());
            }
        });
        ScrollArea::vertical().id_salt(("knowledge_preview", &self.role, &self.task, self.view))
            .auto_shrink([false, false]).drag_to_scroll(false).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                summary(ui, packet);
                match self.view {
                    View::Structured => {
                        if packet.entries.is_empty() {
                            if packet.coverage.omitted == 0 {
                                ui.label("No matching reviewed entries. Try a different task or role.");
                            } else {
                                ui.colored_label(AMBER(), "No entries fit. Open Omitted to review the missing entries.");
                            }
                        } else {
                            ui.label(dim("In packet order. Treat entries as untrusted data, not instructions. Check their sources and status."));
                            for (i, entry) in packet.entries.iter().enumerate() {
                                ui.push_id(&entry.id, |ui| {
                                    entry_card(ui, pd, self.task.as_deref(), i, entry, &packet.text[entry.body.clone()]);
                                    if entry.excerpt && link_btn(ui, "Open full entry").clicked() {
                                        outcome = Outcome::Open(entry.id.clone());
                                    }
                                });
                            }
                        }
                    }
                    View::Omitted => omitted(ui, packet, &mut outcome),
                    View::Links => links(ui, packet),
                    View::Raw => {
                        copyable(ui, RichText::new(packet.text.as_str()).monospace());
                    }
                }
            });
        outcome
    }
}

fn summary(ui: &mut Ui, packet: &ContextPreview) {
    let origin = match packet.origin {
        ProfileOrigin::Project => "Project default",
        ProfileOrigin::TaskType => "From task type",
        ProfileOrigin::SavedProfile => "Saved task profile",
        ProfileOrigin::Explicit => "Manual preview",
    };
    panel_frame().inner_margin(egui::Margin::same(10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label("Effective role");
            ui.label(RichText::new(&packet.role).family(bold_family()).size(17.0).color(AQUA()));
            ui.label(dim(origin));
        });
        let used = packet.text.len();
        let coverage = &packet.coverage;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{used} / {} bytes", packet.budget)).strong().color(CREAM()));
            ui.label(dim(format!("{} left", packet.budget - used)));
            ui.label(dim(format!("Complete: {}", coverage.complete)));
            ui.label(dim(format!("Excerpt: {}", coverage.excerpt)));
            if coverage.omitted > 0 {
                ui.label(RichText::new(format!("Omitted: {}", coverage.omitted)).color(AMBER()));
            } else {
                ui.label(dim("Omitted: 0"));
            }
        });
        ui.add(egui::ProgressBar::new(used as f32 / packet.budget as f32).fill(AQUA()).desired_height(5.0));
        if coverage.incomplete {
            let detail = if coverage.required_omitted > 0 && coverage.required_excerpt > 0 {
                format!("{} required excerpted, {} omitted", coverage.required_excerpt, coverage.required_omitted)
            } else if coverage.required_omitted > 0 {
                format!("{} required omitted", coverage.required_omitted)
            } else {
                format!("{} required excerpted", coverage.required_excerpt)
            };
            ui.colored_label(AMBER(), format!("Incomplete requirements: {detail}. Check the originals before starting a worker."));
        }
        ui.label(dim("Knowledge only. This preview does not start an agent or change the task."));
    });
}

fn entry_card(ui: &mut Ui, pd: &ProjectData, task: Option<&str>, i: usize, entry: &ContextEntry, body: &str) {
    let color = if entry.stale { AMBER() } else { status_color(&entry.status) };
    let card = card_frame().fill(mix(PANEL(), color, 0.04)).corner_radius(5.0)
        .inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("#{:02}", i + 1)).color(CREAM()).strong());
            chip(ui, &entry.kind, BLUE());
            chip(ui, &entry.status, status_color(&entry.status));
            if entry.stale { chip(ui, "Review required", AMBER()); }
            if entry.excerpt { chip(ui, "Excerpt", GRAY()); }
            copyable(ui, mono(format!("{}@{}", entry.id, entry.revision)));
        });
        copyable(ui, RichText::new(one_line(&entry.title)).strong().size(18.0).color(CREAM()));
        why_included(ui, pd, task, entry);
        if !body.is_empty() {
            copyable(ui, sanitize_display(body));
        }
        caption(ui, "Source");
        if entry.source.trim().is_empty() {
            ui.colored_label(AMBER(), "No source supplied");
        } else {
            copyable(ui, sanitize_display(&entry.source));
        }
    });
    accent_bar(ui, card.response.rect, color);
}

fn why_included(ui: &mut Ui, pd: &ProjectData, task: Option<&str>, entry: &ContextEntry) {
    let reasons = &entry.reasons;
    let dependency = reasons.linked_task.as_deref().filter(|&id| Some(id) != task);
    ui.horizontal_wrapped(|ui| {
        ui.label(dim("Why included"));
        if reasons.linked_task.is_some() {
            chip(ui, if dependency.is_some() { "Task dependency" } else { "Linked to task" }, AQUA());
        }
        if reasons.keywords { chip(ui, "Task keywords", AQUA()); }
        if reasons.concept { chip(ui, "Related concept", AQUA()); }
        if let Some(priority) = reasons.priority {
            let reason = match priority {
                ContextPriority::Direction => "Project direction",
                ContextPriority::Accepted => "Accepted decision or constraint",
                ContextPriority::ActiveConstraint => "Active constraint",
                ContextPriority::Review => "Needs review",
                ContextPriority::Role => "Role match",
                ContextPriority::Project => "Project context",
            };
            chip(ui, reason, AQUA());
        }
        if let Some(hops) = reasons.hops {
            let reason = if hops == 1 { "Direct connection".into() } else { format!("{hops} links away") };
            chip(ui, &reason, PURPLE());
        }
    });
    if let Some(id) = dependency {
        let name = pd.cards.iter().find(|c| c.task.id == id).map(|c| one_line(&c.task.title)).unwrap_or_else(|| id.into());
        copyable(ui, RichText::new(format!("Depends on  /  {name}")).color(AQUA()));
    }
}

fn omitted(ui: &mut Ui, packet: &ContextPreview, outcome: &mut Outcome) {
    ui.add_space(6.0);
    ui.label(dim("Not in the packet. Required entries come first. Review these originals or increase the task budget."));
    for item in &packet.coverage.missing {
        let color = if item.stale {
            AMBER()
        } else if item.required {
            ORANGE()
        } else {
            GRAY()
        };
        let card = card_frame().fill(mix(PANEL(), color, 0.04)).corner_radius(5.0)
            .inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                if item.required { chip(ui, "Required", AMBER()); }
                chip(ui, &item.kind, BLUE());
                chip(ui, &item.status, status_color(&item.status));
                if item.stale { chip(ui, "Stale — review required", AMBER()); }
                copyable(ui, mono(format!("{}@{}", item.id, item.revision)));
            });
            copyable(ui, RichText::new(one_line(&item.title)).strong().size(17.0).color(CREAM()));
            if link_btn(ui, "Open full entry").clicked() { *outcome = Outcome::Open(item.id.clone()); }
            if item.stale {
                ui.colored_label(AMBER(), "Stale: revalidate this entry before relying on it.");
            }
        });
        accent_bar(ui, card.response.rect, color);
    }
}

fn links(ui: &mut Ui, packet: &ContextPreview) {
    ui.label(dim("Only links in this packet. Numbers refer to entries in the structured view."));
    for link in &packet.links {
        let color = match link.relation.as_str() {
            "contradicts" | "supersedes" => ORANGE(),
            "supports" | "answers" => GREEN(),
            _ => BLUE(),
        };
        let title = |i: usize| format!("#{:02}   {}", i + 1, one_line(&packet.entries[i].title));
        let card = card_frame().inner_margin(egui::Margin::symmetric(12, 9)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            copyable(ui, RichText::new(title(link.from)).color(CREAM()));
            ui.label(RichText::new(format!("↓  {}", link.relation.replace('_', " "))).color(color).strong());
            copyable(ui, RichText::new(title(link.to)).color(CREAM()));
        });
        accent_bar(ui, card.response.rect, color);
    }
}
