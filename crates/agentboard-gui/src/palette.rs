use crate::app::{Action, App, Dialog, TaskForm, View};
use crate::theme::*;
use agentboard_core::model::{AdvisoryKind, TaskStatus};
use agentboard_core::resume::ResumeAvailability;
use agentboard_core::util::one_line;
use agentboard_core::{AbError, AbResult};
use eframe::egui::{self, Key, Modifiers, RichText};

enum Command {
    Run(Action),
    Layout { list: bool },
    ProjectTab(u8),
    Network(String),
    NewProject,
    NewTask(String),
    Help,
}

struct Choice {
    label: String,
    search: String,
    command: Command,
}

#[derive(Default)]
pub(crate) struct CommandPalette {
    choices: Vec<Choice>,
    matches: Vec<usize>,
    query: String,
    selected: usize,
    scroll: Option<f32>,
    error: Option<String>,
}

impl CommandPalette {
    fn add(&mut self, label: impl Into<String>, command: Command) {
        let label = label.into();
        self.choices.push(Choice { search: label.to_lowercase(), label, command });
    }

    // Keep the targets stable even if a background refresh changes the board while typing.
    fn snapshot(&mut self, app: &App) -> AbResult<()> {
        use Command::*;
        self.add("Projects", Run(Action::Go(View::Projects)));
        self.add("Agents", Run(Action::Go(View::Agents)));
        self.add("Settings", Run(Action::Go(View::Settings)));
        self.add("Refresh", Run(Action::Refresh));
        self.add("New project", NewProject);
        self.add("Help", Help);
        let task_id = match app.view {
            View::Board => app.sel_task.as_deref(),
            View::Task => app.task_id.as_deref(),
            _ => None,
        };
        let selected = task_id.and_then(|id| app.pd.as_ref()?.cards.iter().find(|c| c.task.id == id));
        if let Some(pd) = &app.pd {
            let pid = &pd.project.id;
            self.add("Compass", ProjectTab(crate::compass::TAB));
            self.add("Blocks", ProjectTab(crate::blocks::TAB));
            self.add("Board", Layout { list: false });
            self.add("List", Layout { list: true });
            self.add("Knowledge", ProjectTab(crate::knowledge::TAB));
            self.add("Knowledge network", Network(pid.clone()));
            self.add("Research", ProjectTab(crate::research::TAB));
            self.add("New task", NewTask(pid.clone()));
            self.add("Open orchestrator", Run(Action::OpenOrchestrator(pid.clone(), None)));
            if let Some(card) = selected {
                let t = &card.task;
                let title = one_line(&t.title);
                self.add(format!("Open task: {title}  |  {}  |  {}  |  {}", one_line(&pd.project.name), t.status.label(), t.id), Run(Action::OpenTask(t.id.clone())));
                self.add(format!("Discuss with orchestrator: {title}"), Run(Action::OpenOrchestrator(pid.clone(), Some(t.id.clone()))));
                if matches!(t.status, TaskStatus::Ready | TaskStatus::InProgress) && !card.run.as_ref().is_some_and(|r| r.status.is_active()) {
                    if let Some(r) = &card.run {
                        if app.board.resume_availability(&r.id)? == ResumeAvailability::Open {
                            self.add(format!("Resume preview: {title}"), Run(Action::PrepareResume(r.id.clone())));
                        }
                    }
                    self.add(format!("Start preview: {title}"), Run(Action::QuickStart(t.id.clone())));
                }
            }
        }

        let projects = app.board.list_projects()?;
        for p in &projects {
            self.add(format!("Project: {}  |  {}", one_line(&p.name), p.id), Run(Action::OpenProject(p.id.clone())));
        }
        let workers = app.board.list_runs(None, true)?;
        let mut advisory = app.board.list_advisory(None, None)?;
        advisory.retain(|a| a.status.is_active());
        for p in projects {
            let name = one_line(&p.name);
            let tasks = app.board.list_tasks(&p.id, None)?;
            for t in &tasks {
                if selected.is_some_and(|c| c.task.id == t.id) { continue; }
                let label = format!("Task: {}  |  {name}  |  {}  |  {}", one_line(&t.title), t.status.label(), t.id);
                self.add(label, Run(Action::OpenTask(t.id.clone())));
            }
            let title = |id: &str| {
                tasks.iter().find(|t| t.id == id).map(|t| one_line(&t.title))
                    .ok_or_else(|| AbError::NotFound(format!("task {id}")))
            };
            for r in workers.iter().filter(|r| r.project_id == p.id) {
                let label = format!("Worker terminal: {}  |  {name}  |  {}  |  {}  |  {}", title(&r.task_id)?, r.task_id, r.id, one_line(&r.tmux_session));
                self.add(label, Run(Action::OpenTerminal(r.id.clone())));
            }
            for a in advisory.iter().filter(|a| a.project_id == p.id) {
                let subject = a.task_id.as_deref().map(title).transpose()?.unwrap_or_default();
                let label = match a.kind {
                    AdvisoryKind::Orchestrator => format!("Orchestrator terminal: {name}"),
                    AdvisoryKind::Challenge => format!("Challenge terminal: {name}  {subject}  {}", one_line(&a.claim)),
                    AdvisoryKind::Chat => {
                        let source = a.source_run_id.as_ref().or(a.source_advisory_id.as_ref()).unwrap_or(&a.id);
                        format!("Chat terminal: {name}  {subject}  |  {source}")
                    }
                };
                let label = format!("{label}  |  {}  |  {}", a.id, one_line(&a.tmux_session));
                self.add(label, Run(Action::OpenAdvisoryTerminal(a.id.clone())));
            }
        }
        Ok(())
    }

    fn show(&mut self, ui: &mut egui::Ui, input: egui::Id) -> Option<usize> {
        let screen = ui.ctx().screen_rect();
        ui.set_width((screen.width() - 40.0).min(580.0));
        ui.style_mut().interaction.selectable_labels = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Command palette").strong().color(ACCENT()));
            ui.label(dim("↑ ↓ select   Enter open   Esc close"));
        });
        let (up, down, enter) = ui.input_mut(|i| (
            i.consume_key(Modifiers::NONE, Key::ArrowUp),
            i.consume_key(Modifiers::NONE, Key::ArrowDown),
            i.consume_key(Modifiers::NONE, Key::Enter),
        ));
        ui.memory_mut(|m| m.request_focus(input));
        let edit = egui::TextEdit::singleline(&mut self.query).id(input).desired_width(f32::INFINITY)
            .hint_text("Search commands, projects, tasks and terminals");
        if ui.add(edit).changed() {
            let query = self.query.to_lowercase();
            self.matches.clear();
            self.matches.extend(self.choices.iter().enumerate().filter_map(|(i, c)| {
                query.split_whitespace().all(|word| c.search.contains(word)).then_some(i)
            }));
            self.selected = 0;
            self.scroll = None;
        }
        if let Some(error) = &self.error {
            ui.colored_label(RED(), error);
        }
        let count = self.matches.len();
        if count > 0 {
            if down { self.selected = (self.selected + 1) % count; }
            if up { self.selected = (self.selected + count - 1) % count; }
        }
        let mut chosen = if enter { self.matches.get(self.selected).copied() } else { None };
        let row = 23.0;
        let step = row + ui.spacing().item_spacing.y;
        let height = (screen.height() - 130.0).clamp(step, 13.0 * step);
        let mut area = egui::ScrollArea::vertical().drag_to_scroll(false).auto_shrink([false, false]).max_height(height);
        if self.scroll.is_none() || up || down {
            let y = self.selected as f32 * step;
            area = area.vertical_scroll_offset(self.scroll.unwrap_or_default().clamp(y + step - height, y));
        }
        let rows = area.show_rows(ui, row, count, |ui, range| {
            ui.spacing_mut().interact_size.y = row;
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                if count == 0 { ui.label(dim("No matches")); }
                for i in range {
                    let index = self.matches[i];
                    let label = &self.choices[index].label;
                    let response = ui.selectable_label(i == self.selected, label);
                    if response.clicked() { chosen = Some(index); }
                }
            });
        });
        self.scroll = Some(rows.state.offset.y);
        chosen
    }
}

impl App {
    pub(crate) fn open_palette(&mut self) {
        if self.dialog.is_some() || self.palette.is_some() { return; }
        self.ctx.memory_mut(|m| {
            m.close_popup();
            m.request_focus(egui::Id::new("palette_search"));
        });
        let mut palette = CommandPalette::default();
        if let Err(e) = palette.snapshot(self) {
            palette.error = Some(format!("Could not load all commands: {e}"));
        }
        palette.matches.extend(0..palette.choices.len());
        self.palette = Some(palette);
    }

    pub(crate) fn show_palette(&mut self, ctx: &egui::Context) {
        let Some(palette) = self.palette.as_mut() else { return };
        let input = egui::Id::new("palette_search");
        let modal = egui::Modal::new(egui::Id::new("command_palette")).show(ctx, |ui| palette.show(ui, input));
        let cancel = modal.should_close();
        if !cancel && modal.inner.is_none() { return; }
        ctx.memory_mut(|m| m.surrender_focus(input));
        ctx.request_repaint();
        let mut palette = self.palette.take().unwrap();
        if cancel { return; }
        match palette.choices.swap_remove(modal.inner.unwrap()).command {
            Command::Run(action) => {
                if matches!(action, Action::OpenProject(_)) { self.proj_tab = crate::compass::TAB; }
                self.acts.push(action);
            }
            Command::Network(project) => {
                self.knowledge.open_graph(&project);
                self.proj_tab = crate::knowledge::TAB;
                self.acts.push(Action::Go(View::Board));
            }
            Command::ProjectTab(tab) => {
                self.proj_tab = tab;
                self.acts.push(Action::Go(View::Board));
            }
            Command::Layout { list } => {
                self.proj_tab = 0;
                self.preview_task = None;
                self.reveal_selection = self.sel_task.is_some();
                self.list_mode = list;
                self.acts.push(Action::Go(View::Board));
            }
            Command::NewProject => self.dialog = Some(Dialog::NewProject { name: String::new(), desc: String::new(), goal: String::new() }),
            Command::NewTask(project) => self.dialog = Some(Dialog::NewTask { project, f: TaskForm::default() }),
            Command::Help => self.dialog = Some(Dialog::Help),
        }
    }
}
