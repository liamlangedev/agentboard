//! Project knowledge. The lightweight index, current neighborhood and optional
//! history/context are separate snapshots, invalidated by the board watcher.
mod forms;

use crate::app::{Action, App};
use crate::state::ProjectData;
use crate::theme::*;
use agentboard_core::context::ROLES;
use agentboard_core::knowledge::{KnowledgeEdge, KnowledgeNode, KnowledgeSummary, KINDS, STATUSES};
use agentboard_core::util::{ago, clip, one_line, sanitize_display};
use agentboard_core::{AbResult, Board};
use eframe::egui::{self, pos2, vec2, Color32, RichText, ScrollArea, Sense, Ui};
use forms::{choice, task_choice, Form};
use std::collections::HashMap;
use std::time::Duration;

pub(crate) const TAB: u8 = 3;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Scope {
    #[default]
    All,
    Direction,
    Research,
    Questions,
    Experiments,
    Review,
}

impl Scope {
    const TABS: [(Self, &'static str); 6] = [
        (Self::All, "All"), (Self::Direction, "Direction"), (Self::Research, "Research"), (Self::Questions, "Questions"),
        (Self::Experiments, "Experiments"), (Self::Review, "Needs review"),
    ];

    fn includes(self, row: &KnowledgeSummary) -> bool {
        match self {
            Self::All => true,
            Self::Direction => matches!(row.kind.as_str(), "vision" | "objective" | "summary" | "decision" | "requirement" | "constraint" | "risk"),
            Self::Research => matches!(row.kind.as_str(), "question" | "unknown" | "technology" | "hypothesis" | "observation"
                | "experiment" | "dataset" | "finding" | "alternative" | "failure" | "source"),
            Self::Questions => matches!(row.kind.as_str(), "question" | "unknown"),
            Self::Experiments => row.kind == "experiment",
            Self::Review => row.stale || matches!(row.status.as_str(), "proposed" | "disputed"),
        }
    }
}

struct Index {
    rows: Vec<KnowledgeSummary>,
    by_id: HashMap<String, usize>,
    counts: [usize; Scope::TABS.len()],
}

impl Index {
    fn load(board: &Board, project: &str) -> AbResult<Self> {
        let mut rows = board.knowledge_index(project, "")?;
        // Keep the project's direction above the most recent additions.
        rows.sort_by_key(|r| match r.kind.as_str() {
            "vision" => 0, "objective" => 1, "summary" => 2, _ => 3,
        });
        let counts = Scope::TABS.map(|(scope, _)| rows.iter().filter(|r| scope.includes(r)).count());
        let by_id = rows.iter().enumerate().map(|(i, r)| (r.id.clone(), i)).collect();
        Ok(Self { rows, by_id, counts })
    }

    fn get(&self, id: &str) -> Option<&KnowledgeSummary> {
        self.by_id.get(id).map(|&i| &self.rows[i])
    }
}

#[derive(Default)]
struct Filters {
    scope: Scope,
    query: String,
    kind: String,
    status: String,
    task: Option<String>,
    search_at: Option<f64>,
    matches: Option<AbResult<Vec<usize>>>,
}

impl Filters {
    fn search(&self, index: &Index, board: &Board, project: &str) -> AbResult<Vec<usize>> {
        let visible = |r: &KnowledgeSummary| self.scope.includes(r)
            && (self.kind.is_empty() || self.kind == r.kind)
            && (self.status.is_empty() || self.status == r.status)
            && (self.task.is_none() || self.task == r.task_id);
        if self.query.trim().is_empty() {
            return Ok(index.rows.iter().enumerate().filter_map(|(i, r)| visible(r).then_some(i)).collect());
        }
        Ok(board.knowledge_index(project, self.query.trim())?.iter().filter(|r| visible(r))
            .filter_map(|r| index.by_id.get(&r.id).copied()).collect())
    }

    fn controls(&mut self, ui: &mut Ui, pd: &ProjectData) -> bool {
        let mut changed = false;
        let now = ui.input(|i| i.time);
        ui.horizontal(|ui| {
            let search = egui::TextEdit::singleline(&mut self.query).id_salt("knowledge_query").char_limit(500)
                .hint_text("Search titles, text and sources").desired_width((ui.available_width() - 55.0).max(100.0));
            let response = ui.add(search);
            if response.changed() { self.search_at = Some(now + 0.2); }
            if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) { changed = true; }
            if link_btn(ui, "Reset").on_hover_text("Show all project knowledge").clicked() {
                *self = Self::default();
                changed = true;
            }
        });
        ui.horizontal_wrapped(|ui| {
            changed |= choice(ui, "Kind", &mut self.kind, KINDS, Some("All kinds"));
            changed |= choice(ui, "Status", &mut self.status, STATUSES, Some("All statuses"));
        });
        changed |= task_choice(ui, pd, &mut self.task, "All tasks");
        if let Some(at) = self.search_at {
            if now >= at { changed = true; }
            else { ui.ctx().request_repaint_after(Duration::from_secs_f64(at - now)); }
        }
        changed
    }
}

struct Detail {
    node: KnowledgeNode,
    edges: Vec<KnowledgeEdge>,
    history: Option<AbResult<Vec<KnowledgeNode>>>,
}

impl Detail {
    fn load(board: &Board, project: &str, id: &str) -> AbResult<Self> {
        Ok(Self { node: board.knowledge_get(project, id)?, edges: board.knowledge_edges(project, id)?, history: None })
    }
}

#[derive(Default)]
struct Explorer {
    filters: Filters,
    selected: Option<String>,
    trail: Vec<String>,
    detail: Option<AbResult<Detail>>,
    show_history: bool,
    compact_detail: bool,
    reset_scroll: bool,
    preview: Option<Preview>,
    form: Option<Form>,
}

#[derive(Default)]
pub(crate) struct Workspace {
    project: String,
    index: Option<AbResult<Index>>,
    explorer: Explorer,
}

impl Workspace {
    pub(crate) fn invalidate(&mut self) {
        self.index = None;
        self.explorer.filters.matches = None;
        self.explorer.detail = None;
        if let Some(preview) = &mut self.explorer.preview { preview.text = None; }
        if let Some(form) = &mut self.explorer.form { form.invalidate(); }
    }

    pub(crate) fn in_dialog(&self) -> bool {
        self.explorer.form.is_some()
    }

    pub(crate) fn preview_context(&mut self, project: &str, task: Option<String>) {
        *self = Self { project: project.into(), ..Self::default() };
        self.explorer.preview = Some(Preview { role: "research".into(), task, text: None });
    }

    pub(crate) fn open_entry(&mut self, project: &str, id: String) {
        *self = Self { project: project.into(), ..Self::default() };
        self.explorer.select(id, false);
        self.explorer.reset_scroll = true;
    }

    pub(crate) fn for_task(&mut self, project: &str, task: &str) {
        *self = Self { project: project.into(), ..Self::default() };
        self.explorer.filters.task = Some(task.into());
    }
}

impl App {
    pub(crate) fn view_knowledge(&mut self, ui: &mut Ui, pd: &ProjectData) {
        let project = &pd.project.id;
        let ws = &mut self.knowledge;
        if ws.project != *project {
            *ws = Workspace { project: project.clone(), ..Workspace::default() };
        }
        let index = match ws.index.get_or_insert_with(|| Index::load(&self.board, project)) {
            Ok(index) => index,
            Err(e) => {
                ui.colored_label(RED(), format!("Cannot load knowledge: {e}"));
                if ghost(ui, "Retry").clicked() { ws.invalidate(); }
                return;
            }
        };
        let explorer = &mut ws.explorer;
        ui.push_id(("knowledge", project), |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            explorer.show(ui, &self.board, pd, index, &mut self.acts);
        });
        let Some(form) = explorer.form.as_mut() else { return };
        match form.show(ui.ctx(), pd, index, &self.board) {
            forms::Outcome::Keep => return,
            forms::Outcome::Cancel => explorer.form = None,
            forms::Outcome::Saved(message, created) => {
                explorer.form = None;
                if let Some(id) = created {
                    explorer.filters = Filters::default();
                    explorer.select(id, false);
                    explorer.reset_scroll = true;
                }
                self.ok(message);
                self.refresh();
            }
        }
        ui.ctx().request_repaint();
    }
}

impl Explorer {
    fn select(&mut self, id: String, follow: bool) {
        if !follow { self.trail.clear(); }
        self.selected = Some(id);
        self.detail = None;
        self.show_history = false;
        self.compact_detail = true;
    }

    fn refilter(&mut self) {
        self.filters.matches = None;
        self.filters.search_at = None;
        self.selected = None;
        self.detail = None;
        self.trail.clear();
        self.reset_scroll = true;
        self.show_history = false;
        self.compact_detail = false;
    }

    fn show(&mut self, ui: &mut Ui, board: &Board, pd: &ProjectData, index: &Index, acts: &mut Vec<Action>) {
        if let Some(preview) = &mut self.preview {
            if preview.show(ui, pd, board) { self.preview = None; }
            return;
        }
        let compact = ui.available_width() < 740.0;
        ui.horizontal_wrapped(|ui| {
            if primary(ui, "New entry").clicked() {
                self.form = Some(Form::new_entry(&self.filters));
            }
            if ghost(ui, "Context preview").on_hover_text("See which knowledge a role would receive").clicked() {
                let selected = self.selected.as_deref().and_then(|id| index.get(id));
                let task = self.filters.task.clone().or_else(|| selected.and_then(|r| r.task_id.clone()));
                self.preview = Some(Preview { role: "auto".into(), task, text: None });
            }
            ui.add_space(6.0);
            for ((scope, title), count) in Scope::TABS.into_iter().zip(index.counts) {
                let color = if scope == Scope::Review && count > 0 { AMBER() } else { TEXT() };
                let label = RichText::new(format!("{title}  {count}")).color(color);
                if ui.selectable_label(self.filters.scope == scope, label).clicked() {
                    self.filters = Filters { scope, ..Default::default() };
                    self.refilter();
                }
            }
        });
        if self.filters.scope == Scope::Review {
            banner(ui, AMBER(), |ui| ui.label("Review agent proposals, disputed claims and entries affected by changed evidence."));
        } else if !compact && !pd.project.goal.trim().is_empty() {
            ui.add(egui::Label::new(dim(format!("Project goal   /   {}", one_line(&pd.project.goal)))).truncate());
        }
        ui.separator();
        if compact {
            if self.compact_detail && self.selected.is_some() {
                if ghost(ui, "Back to results").clicked() { self.compact_detail = false; }
                self.details(ui, board, pd, index, acts);
            } else {
                self.results(ui, board, pd, index);
            }
        } else {
            ui.horizontal_top(|ui| {
                let list_width = (ui.available_width() * 0.32).clamp(298.0, 460.0);
                ui.vertical(|ui| {
                    ui.set_width(list_width);
                    self.results(ui, board, pd, index);
                });
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    self.details(ui, board, pd, index, acts);
                });
            });
        }
    }

    fn results(&mut self, ui: &mut Ui, board: &Board, pd: &ProjectData, index: &Index) {
        if self.filters.controls(ui, pd) { self.refilter(); }
        if self.filters.matches.is_none() {
            let results = self.filters.search(index, board, &pd.project.id);
            if let Ok(rows) = &results {
                let current = self.selected.as_ref().and_then(|id| index.by_id.get(id));
                if self.trail.is_empty() && !current.is_some_and(|i| rows.contains(i)) {
                    self.selected = rows.first().map(|&i| index.rows[i].id.clone());
                    self.detail = None;
                    self.show_history = false;
                }
            }
            self.filters.matches = Some(results);
        }
        let rows = match self.filters.matches.as_ref().unwrap() {
            Ok(rows) => rows,
            Err(e) => { ui.colored_label(RED(), e.to_string()); return; }
        };
        if rows.is_empty() {
            ui.add_space(10.0);
            if index.rows.is_empty() { ui.label("Start with a vision, a question or a finding. Use New entry to add it here."); }
            else if self.filters.scope == Scope::Review && index.counts[Scope::Review as usize] == 0 { ui.label("Nothing needs review."); }
            else { ui.label("No matches. Reset the filters or add a new entry."); }
            return;
        }
        ui.label(dim(if rows.len() == 1 { "1 matching entry".into() } else { format!("{} matching entries", rows.len()) }));
        let mut area = ScrollArea::vertical().id_salt("results").drag_to_scroll(false).auto_shrink([false, false]);
        if std::mem::take(&mut self.reset_scroll) { area = area.vertical_scroll_offset(0.0); }
        let mut open = None;
        area.show_rows(ui, 48.0, rows.len(), |ui, range| {
            for &i in &rows[range] {
                let row = &index.rows[i];
                if result_card(ui, row, self.selected.as_ref() == Some(&row.id)) { open = Some(row.id.clone()); }
            }
        });
        if let Some(id) = open { self.select(id, false); }
    }

    fn details(&mut self, ui: &mut Ui, board: &Board, pd: &ProjectData, index: &Index, acts: &mut Vec<Action>) {
        let Some(id) = &self.selected else { return };
        let project = &pd.project.id;
        let detail = match self.detail.get_or_insert_with(|| Detail::load(board, project, id)) {
            Ok(detail) => detail,
            Err(e) => { ui.colored_label(RED(), e.to_string()); return; }
        };
        let n = &detail.node;
        let mut back = false;
        let mut next = None;
        ui.horizontal_wrapped(|ui| {
            if let Some(prev) = self.trail.last().and_then(|key| index.get(key)) {
                back = ghost(ui, &it(I_BACK, &clip(&one_line(&prev.title), 22))).clicked();
            }
            if ghost(ui, "Edit entry").clicked() { self.form = Some(Form::edit(n, false)); }
            if n.data.status == "proposed" && primary(ui, "Promote proposal").clicked() { self.form = Some(Form::edit(n, true)); }
            if ghost(ui, "Add link").clicked() { self.form = Some(Form::link(n)); }
            if ui.selectable_label(self.show_history, format!("History ({})", n.revision)).clicked() {
                self.show_history = !self.show_history;
            }
        });
        ScrollArea::vertical().id_salt(("knowledge_detail", id, self.show_history)).drag_to_scroll(false)
            .auto_shrink([false, false]).show(ui, |ui| {
                if self.show_history {
                    let history = detail.history.get_or_insert_with(|| board.knowledge_history(project, id));
                    match history {
                        Ok(rows) => for revision in rows {
                            panel_frame().show(ui, |ui| node_text(ui, revision, pd, acts));
                        },
                        Err(e) => { ui.colored_label(RED(), e.to_string()); }
                    }
                    return;
                }
                if index.get(id).is_some_and(|r| r.stale) {
                    banner(ui, AMBER(), |ui| ui.label("Linked evidence changed. Check the connections, then edit and save to revalidate this entry."));
                }
                panel_frame().inner_margin(egui::Margin::same(10)).show(ui, |ui| node_text(ui, n, pd, acts));
                if !detail.edges.is_empty() {
                    next = neighborhood(ui, n, &detail.edges, index, &mut self.form);
                } else {
                    caption(ui, "Connections");
                    ui.label(dim("No links yet. Connect this entry to evidence, questions or decisions with Add link."));
                }
            });
        if let Some(next) = next {
            self.trail.push(id.clone());
            self.select(next, true);
        } else if back {
            let prev = self.trail.pop().unwrap();
            self.select(prev, true);
        }
    }
}

pub(crate) fn status_color(status: &str) -> Color32 {
    match status {
        "proposed" | "unverified" | "hypothesis" => AMBER(),
        "disputed" | "refuted" => RED(),
        "supported" | "reproduced" | "accepted" | "observed" => GREEN(),
        "closed" | "superseded" => MUTED(),
        _ => AQUA(),
    }
}

fn result_card(ui: &mut Ui, row: &KnowledgeSummary, selected: bool) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
    let response = ui.interact(rect, ui.id().with(&row.id), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let fill = if selected { highlight_fill() } else if response.hovered() { CARD_HOVER() } else { CARD() };
    ui.painter().rect_filled(rect, 0.0, fill);
    if selected { accent_bar(ui, rect, ACCENT()); }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(9.0, 4.0))));
    child.spacing_mut().item_spacing.y = 2.0;
    child.add(egui::Label::new(RichText::new(one_line(&row.title)).color(CREAM())).truncate().selectable(false));
    child.horizontal(|ui| {
        chip(ui, &row.kind, BLUE());
        chip(ui, &row.status, status_color(&row.status));
        if row.stale { chip(ui, "stale", AMBER()); }
        if row.task_id.is_some() { ui.label(dim("task")); }
    });
    response.clicked()
}

fn node_text(ui: &mut Ui, node: &KnowledgeNode, pd: &ProjectData, acts: &mut Vec<Action>) {
    ui.set_width(ui.available_width());
    let d = &node.data;
    ui.horizontal_wrapped(|ui| {
        chip(ui, &d.kind, BLUE());
        chip(ui, &d.status, status_color(&d.status));
        if node.stale { chip(ui, "stale", AMBER()); }
        copyable(ui, mono(&node.id));
        ui.label(dim(format!("Revision {}  /  {}  /  {}", node.revision, one_line(&node.author), ago(&node.updated_at))))
            .on_hover_text(&node.updated_at);
    });
    copyable(ui, RichText::new(one_line(&d.title)).size(20.0).family(bold_family()).color(CREAM()));
    if !d.body.is_empty() { copyable(ui, sanitize_display(&d.body)); }
    if !d.source.is_empty() {
        caption(ui, "Source");
        copyable(ui, sanitize_display(&d.source));
    }
    if let Some(task) = &d.task_id {
        let title = pd.cards.iter().find(|c| c.task.id == *task).map(|c| one_line(&c.task.title)).unwrap_or_default();
        if ghost(ui, &format!("Open task  /  {task}  {title}")).clicked() { acts.push(Action::OpenTask(task.clone())); }
    }
}

/// Root-and-branches graph, rather than a force layout: labels remain readable,
/// incoming and outgoing arrows are distinct and even large neighborhoods scroll.
fn neighborhood(ui: &mut Ui, n: &KnowledgeNode, edges: &[KnowledgeEdge], index: &Index, form: &mut Option<Form>) -> Option<String> {
    caption(ui, &format!("Connections  /  {}", edges.len()));
    let root = card_frame().fill(highlight_fill()).show(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(one_line(&n.data.title)).color(ACCENT())).truncate().selectable(false));
    });
    let mut branch = root.response.rect.left_bottom() + vec2(12.0, 0.0);
    let mut next = None;
    for edge in edges {
        let incoming = edge.to_id == n.id;
        let id = if incoming { &edge.from_id } else { &edge.to_id };
        let linked = index.get(id);
        let color = match edge.relation.as_str() {
            "contradicts" | "supersedes" => ORANGE(),
            "supports" | "answers" => GREEN(),
            _ => BLUE(),
        };
        ui.horizontal(|ui| {
            ui.add_space(32.0);
            let width = (ui.available_width() - 65.0).max(130.0);
            let (rect, _) = ui.allocate_exact_size(vec2(width, 50.0), Sense::hover());
            if !ui.is_rect_visible(rect) { return; }
            let key = (&edge.from_id, &edge.relation, &edge.to_id);
            let hit = ui.interact(rect, ui.id().with(key), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let elbow = pos2(branch.x, rect.center().y);
            let stroke = egui::Stroke::new(1.5_f32, color);
            ui.painter().line_segment([branch, elbow], egui::Stroke::new(1.5_f32, BORDER()));
            let (from, to) = if incoming { (rect.left_center(), elbow) } else { (elbow, rect.left_center()) };
            ui.painter().arrow(from, to - from, stroke);
            branch = elbow;
            ui.painter().rect_filled(rect, 0.0, if hit.hovered() { CARD_HOVER() } else { CARD() });
            let mut cell = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 4.0))).layout(egui::Layout::top_down(egui::Align::Min)));
            cell.spacing_mut().item_spacing.y = 2.0;
            cell.horizontal(|ui| {
                let direction = if incoming { "Incoming" } else { "Outgoing" };
                ui.label(dim(direction));
                chip(ui, &edge.relation.replace('_', " "), color);
                if let Some(r) = linked {
                    if ui.available_width() > 140.0 {
                        chip(ui, &r.kind, BLUE());
                        chip(ui, &r.status, status_color(&r.status));
                    }
                }
            });
            let title = linked.map(|r| one_line(&r.title)).unwrap_or_else(|| id.clone());
            cell.add(egui::Label::new(RichText::new(title).color(CREAM())).truncate().selectable(false));
            if hit.clicked() { next = Some(id.clone()); }
            if link_btn(ui, "Unlink").clicked() { *form = Some(Form::unlink(edge)); }
        });
    }
    next
}

struct Preview {
    role: String,
    task: Option<String>,
    text: Option<AbResult<String>>,
}

impl Preview {
    fn show(&mut self, ui: &mut Ui, pd: &ProjectData, board: &Board) -> bool {
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            close = ghost(ui, "Back to knowledge").clicked();
            ui.label("Role");
            let mut changed = false;
            egui::ComboBox::from_id_salt("preview_role").selected_text(&self.role).show_ui(ui, |ui| {
                for role in std::iter::once("auto").chain(ROLES.iter().copied()) {
                    if ui.selectable_label(self.role == role, role).clicked() {
                        self.role = role.to_string();
                        changed = true;
                    }
                }
            });
            changed |= task_choice(ui, pd, &mut self.task, "Project only");
            if changed { self.text = None; }
        });
        ui.label(dim("Preview of the current knowledge for this role and task. No agent is started."));
        let text = self.text.get_or_insert_with(|| board.knowledge_context(&pd.project.id, self.task.as_deref(), &self.role)
            .map(|s| sanitize_display(&s)));
        match text {
            Ok(text) => {
                if link_btn(ui, "Copy context").clicked() { ui.ctx().copy_text(text.clone()); }
                ScrollArea::vertical().id_salt((&self.role, &self.task)).drag_to_scroll(false).show(ui, |ui| {
                    copyable(ui, RichText::new(text.as_str()).monospace());
                });
            }
            Err(e) => { ui.colored_label(RED(), e.to_string()); }
        }
        close
    }
}
