//! A project-wide map. Row numbers only live as long as the parent's Index;
//! selection survives a refresh by public ID. No queries during pan or zoom.
use super::{choice, status_color, task_choice, Index, Scope};
use crate::state::ProjectData;
use crate::theme::*;
use agentboard_core::knowledge::{KnowledgeEdge, KnowledgeSummary, KINDS, STATUSES};
use agentboard_core::util::one_line;
use agentboard_core::{AbResult, Board};
use eframe::egui::{self, vec2, Color32, FontId, Painter, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, Ui, Vec2};
mod layout;
mod canvas;
use std::collections::VecDeque;
use std::sync::Arc;

const AREAS: &[&str] = &["Direction", "Questions", "Experiments", "Evidence", "Systems"];

// Areas are a visual grouping of entry kinds, not inferred tags or decisions.
fn area(kind: &str) -> usize {
    match kind {
        "vision" | "objective" | "requirement" | "constraint" | "decision" | "summary" => 0,
        "question" | "unknown" | "hypothesis" | "alternative" | "risk" => 1,
        "experiment" | "dataset" | "observation" | "failure" => 2,
        "finding" | "source" => 3,
        _ => 4,
    }
}

fn tint(area: usize) -> Color32 {
    match area { 0 => AMBER(), 1 => PURPLE(), 2 => BLUE(), 3 => AQUA(), _ => ORANGE() }
}

#[derive(Default)]
struct Filters {
    area: String,
    kind: String,
    status: String,
    task: Option<String>,
}

impl Filters {
    fn includes(&self, row: &KnowledgeSummary) -> bool {
        (self.area.is_empty() || self.area == AREAS[area(&row.kind)])
            && (self.kind.is_empty() || self.kind == row.kind)
            && (self.task.is_none() || self.task == row.task_id)
            && match self.status.as_str() {
                "" => true,
                "Needs review" => Scope::Review.includes(row),
                "Stale" => row.stale,
                status => status == row.status,
            }
    }

    fn controls(&mut self, ui: &mut Ui, pd: &ProjectData) -> bool {
        let mut changed = choice(ui, "map_area", &mut self.area, AREAS, Some("All areas"));
        changed |= choice(ui, "map_kind", &mut self.kind, KINDS, Some("All kinds"));
        let current = if self.status.is_empty() { "All statuses" } else { &self.status };
        egui::ComboBox::from_id_salt("map_status").width(130.0).selected_text(current).show_ui(ui, |ui| {
            for option in ["All statuses", "Needs review", "Stale"].into_iter().chain(STATUSES.iter().copied()) {
                let value = if option == "All statuses" { "" } else { option };
                if ui.selectable_label(self.status == value, option).clicked() {
                    self.status = value.into();
                    changed = true;
                }
            }
        });
        if !pd.cards.is_empty() || self.task.is_some() {
            let slot = vec2(ui.max_rect().width().min(264.0), ui.spacing().interact_size.y);
            ui.allocate_ui_with_layout(slot, egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                changed |= task_choice(ui, pd, &mut self.task, "All tasks");
            });
        }
        changed
    }
}

struct Point {
    title: String,
    search: String,
    area: usize,
    links: Vec<usize>,
    visible: bool,
    matched: bool,
    highlighted: bool,
    offset: Vec2,
}

struct Link {
    from: usize,
    to: usize,
    relation: String,
    parallel: f32, // Original port within the pair, independent of the current layout.
    lane: f32,
    highlighted: bool,
}

impl Link {
    // Return the evidence-provider endpoint. Arrows always show the stored
    // relation, including when a claim points back to its source.
    fn provider(&self) -> Option<usize> {
        match self.relation.as_str() {
            "supports" | "tests" | "produces" | "informs" | "answers" => Some(self.from),
            "derived_from" | "depends_on" => Some(self.to),
            _ => None,
        }
    }

    fn color(&self) -> Color32 {
        if self.relation == "contradicts" { RED() }
        else if self.provider().is_some() { GREEN() }
        else { BLUE() }
    }

    fn other(&self, i: usize) -> usize {
        if i == self.from { self.to } else { self.from }
    }
}

#[derive(Default)]
struct Network {
    points: Vec<Point>,
    links: Vec<Link>,
    visible: Vec<usize>, // link indices, contradictions first
    grid: layout::Grid,
    entries: usize,
    evidence: usize,
    conflicts: usize,
    matches: Vec<usize>,
    focus: Option<usize>,
    trail: Vec<usize>, // direct links followed by upstream links in traversal order
    size: Vec2,
    labels: canvas::Labels,
}

impl Network {
    fn new(index: &Index, edges: Vec<KnowledgeEdge>) -> Self {
        let points = index.rows.iter().map(|r| {
            let title = one_line(&r.title);
            Point {
                search: title.to_lowercase(), title, area: area(&r.kind), links: Vec::new(),
                visible: false, matched: false, highlighted: false, offset: Vec2::ZERO,
            }
        }).collect();
        // A concurrent write can add an endpoint between the index and edge reads.
        let mut links: Vec<_> = edges.into_iter().filter_map(|edge| Some(Link {
            from: *index.by_id.get(&edge.from_id)?, to: *index.by_id.get(&edge.to_id)?,
            relation: edge.relation, parallel: 0.0, lane: 0.0, highlighted: false,
        })).collect();
        // Separate parallel and reciprocal arrows, even if they have different meanings.
        let pair = |l: &Link| (l.from.min(l.to), l.from.max(l.to));
        links.sort_by_key(pair);
        for group in links.chunk_by_mut(|a, b| pair(a) == pair(b)) {
            let middle = (group.len() - 1) as f32 * 0.5;
            for (i, l) in group.iter_mut().enumerate() {
                l.parallel = i as f32 - middle;
            }
        }
        links.sort_by_key(|l| (l.relation != "contradicts", l.provider().is_none()));
        Self { points, links, ..Default::default() }
    }

    fn filter(&mut self, index: &Index, filters: &Filters) {
        self.visible.clear();
        self.entries = 0;
        self.evidence = 0;
        self.conflicts = 0;
        self.size = Vec2::ZERO;
        for (i, p) in self.points.iter_mut().enumerate() {
            p.links.clear();
            p.visible = filters.includes(&index.rows[i]);
            if p.visible {
                self.entries += 1;
            }
        }
        for (i, l) in self.links.iter().enumerate() {
            if self.points[l.from].visible && self.points[l.to].visible {
                self.visible.push(i);
                self.points[l.from].links.push(i);
                self.points[l.to].links.push(i);
                self.evidence += usize::from(l.provider().is_some());
                self.conflicts += usize::from(l.relation == "contradicts");
            }
        }
    }

    fn find(&mut self, query: &str) {
        let query = query.trim().to_lowercase();
        self.matches.clear();
        for (i, p) in self.points.iter_mut().enumerate() {
            p.matched = p.visible && !query.is_empty() && p.search.contains(&query);
            if p.matched { self.matches.push(i); }
        }
    }

    fn select(&mut self, focus: Option<usize>) {
        self.focus = focus;
        self.trail.clear();
        for p in &mut self.points { p.highlighted = false; }
        for l in &mut self.links { l.highlighted = false; }
        let Some(root) = focus else { return };
        // Follow only upstream evidence beyond the first hop. A visited set is
        // separate from highlighting: a direct neighbor can also be an ancestor.
        let mut visited = vec![false; self.points.len()];
        visited[root] = true;
        let mut queue = VecDeque::from([root]);
        while let Some(i) = queue.pop_front() {
            for &k in &self.points[i].links {
                let l = &mut self.links[k];
                let other = l.other(i);
                let upstream = l.provider() == Some(other);
                if upstream && !visited[other] {
                    visited[other] = true;
                    queue.push_back(other);
                }
                if !l.highlighted && (i == root || upstream) {
                    l.highlighted = true;
                    self.trail.push(k);
                }
            }
        }
        self.points[root].highlighted = true;
        for &k in &self.trail {
            let l = &self.links[k];
            self.points[l.from].highlighted = true;
            self.points[l.to].highlighted = true;
        }
    }

    fn layout(&mut self, size: Vec2) {
        if size == self.size { return; }
        self.size = size;
        self.grid = layout::arrange(self);
        self.labels = canvas::Labels::default();
    }
}

struct Camera {
    pan: Vec2,
    zoom: f32,
}

impl Default for Camera {
    fn default() -> Self { Self { pan: Vec2::ZERO, zoom: 1.0 } }
}

impl Camera {
    fn zoom_at(&mut self, factor: f32, anchor: Vec2) {
        let zoom = (self.zoom * factor).clamp(0.35, 40.0);
        self.pan = anchor + (self.pan - anchor) * (zoom / self.zoom);
        self.zoom = zoom;
    }
}

#[derive(Default)]
pub(super) struct Graph {
    data: Option<AbResult<Network>>,
    filters: Filters,
    expanded: bool,
    query: String,
    selected: Option<String>,
    camera: Camera,
}

impl Graph {
    pub(super) fn invalidate(&mut self) { self.data = None; }

    pub(super) fn show(&mut self, ui: &mut Ui, board: &Board, pd: &ProjectData, index: &Index) -> Option<String> {
        if index.rows.is_empty() {
            ui.label("No entries to map. Return to the list and use New entry to start.");
            return None;
        }
        let fresh = self.data.is_none();
        let data = self.data.get_or_insert_with(|| board.knowledge_project_edges(&pd.project.id).map(|edges| Network::new(index, edges)));
        let net = match data {
            Ok(net) => net,
            Err(e) => {
                ui.colored_label(RED(), format!("Cannot load links: {e}"));
                if ghost(ui, "Retry").clicked() { self.invalidate(); }
                return None;
            }
        };
        let wide = ui.available_width() >= 1230.0;
        let narrow = ui.available_width() < 640.0;
        let mut changed = false;
        let mut search = false;
        let mut next = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = if narrow { 4.0 } else { 8.0 };
            let reserve = if wide { 1020.0 } else if narrow { 214.0 } else { 388.0 };
            let width = (ui.available_width() - reserve).clamp(82.0, 320.0);
            let response = ui.add(egui::TextEdit::singleline(&mut self.query).id_salt("map_query")
                .hint_text("Find a title").char_limit(500).desired_width(width))
                .on_hover_text("Highlight titles in the current map. Press Enter for the next match.");
            search = response.changed();
            next = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if next { response.request_focus(); }
            if wide { changed = self.filters.controls(ui, pd); }
            else { ui.toggle_value(&mut self.expanded, "Filters"); }
            if link_btn(ui, "Reset").on_hover_text("Clear filters, search and focus").clicked() {
                self.filters = Filters::default();
                self.query.clear();
                self.expanded = false;
                changed = true;
            }
            if !narrow {
                ui.add_space((ui.available_size_before_wrap().x - 160.0).max(0.0));
            }
            if ghost(ui, "−").on_hover_text("Zoom out").clicked() { self.camera.zoom_at(0.8, Vec2::ZERO); }
            if !narrow { ui.label(mono(format!("{:3.0}%", self.camera.zoom * 100.0))); }
            if ghost(ui, "+").on_hover_text("Zoom in").clicked() { self.camera.zoom_at(1.25, Vec2::ZERO); }
            if ghost(ui, "Fit").on_hover_text("Fit the map to the window").clicked() { self.camera = Camera::default(); }
        });
        if !wide && self.expanded {
            ui.horizontal_wrapped(|ui| { changed |= self.filters.controls(ui, pd); });
        }
        if fresh || changed { net.filter(index, &self.filters); }
        if fresh || changed || search { net.find(&self.query); }
        let mut jump = false;
        if fresh || changed || search || next {
            let focus = if next && !net.matches.is_empty() {
                let at = net.matches.iter().position(|&i| Some(i) == net.focus);
                Some(net.matches[at.map_or(0, |i| (i + 1) % net.matches.len())])
            } else if search || changed {
                net.matches.first().copied()
            } else {
                self.selected.as_ref().and_then(|id| index.by_id.get(id)).copied().filter(|&i| net.points[i].visible)
            };
            if changed { self.camera = Camera::default(); }
            jump = focus.is_some() && (next || search || changed);
            net.select(focus);
            self.selected = focus.map(|i| index.rows[i].id.clone());
        }
        if net.entries == 0 {
            ui.label("No entries match these filters. Reset to show the full map.");
            return None;
        }
        // Keep the graph full width. A persistent side list costs a whole column
        // of titles on a half-screen tile. The links menu retains every edge.
        let size = ui.available_size();
        let footer = if narrow { 74.0 } else { 62.0 };
        net.layout(vec2(size.x.max(1.0), (size.y - footer).max(42.0)));
        if let Some(i) = net.focus.filter(|_| jump) {
            self.camera.zoom = self.camera.zoom.max(net.grid.readable_zoom());
            self.camera.pan = -net.points[i].offset * self.camera.zoom;
        }
        let mut action = canvas::draw(ui, net, index, &mut self.camera);
        inspector(ui, net, index, !self.query.trim().is_empty(), narrow, &mut action);
        match action {
            Action::None => (),
            Action::Open(i) => return Some(index.rows[i].id.clone()),
            Action::Focus(focus) => {
                net.select(focus);
                self.selected = focus.map(|i| index.rows[i].id.clone());
                if let Some(i) = focus {
                    let offset = net.points[i].offset * self.camera.zoom;
                    if self.camera.zoom < net.grid.readable_zoom() || !Rect::from_center_size(Pos2::ZERO, net.size)
                        .shrink(28.0).contains((offset + self.camera.pan).to_pos2()) {
                        self.camera.zoom = self.camera.zoom.max(net.grid.readable_zoom());
                        self.camera.pan = -net.points[i].offset * self.camera.zoom;
                    }
                }
                ui.ctx().request_repaint();
            }
        }
        None
    }
}

enum Action {
    None,
    Focus(Option<usize>),
    Open(usize),
}

fn inspector(ui: &mut Ui, net: &Network, index: &Index, searching: bool, narrow: bool, action: &mut Action) {
    let links = if net.focus.is_some() { &net.trail } else { &net.visible };
    let mut controls = |ui: &mut Ui| {
        if let Some(i) = net.focus {
            if primary(ui, "Open entry").clicked() { *action = Action::Open(i); }
            if ghost(ui, "Clear focus").clicked() { *action = Action::Focus(None); }
        }
        link_menu(ui, net, links, action);
    };
    ui.horizontal(|ui| {
        if let Some(i) = net.focus {
            let r = &index.rows[i];
            chip(ui, &r.kind, tint(net.points[i].area));
            chip(ui, &r.status, status_color(&r.status));
            if r.stale { chip(ui, "stale", AMBER()); }
            let left = (ui.available_width() - if narrow { 0.0 } else { 287.0 }).max(10.0);
            ui.allocate_ui_with_layout(vec2(left, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(&net.points[i].title).color(CREAM())).truncate())
                    .on_hover_text(&net.points[i].title);
            });
        } else if searching && net.matches.is_empty() {
            ui.label(RichText::new("No matching titles").color(AMBER()));
        } else {
            for (color, name, n) in [(GREEN(), "Evidence", net.evidence), (RED(), "Conflicts", net.conflicts),
                (BLUE(), "Other", net.visible.len() - net.evidence - net.conflicts)] {
                let (rect, _) = ui.allocate_exact_size(vec2(15.0, 10.0), Sense::hover());
                ui.painter().line_segment([rect.left_center(), rect.right_center()], Stroke::new(2.0_f32, color));
                ui.label(format!("{name} {n}"));
            }
        }
        if !narrow { ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), &mut controls); }
    });
    if narrow { ui.horizontal_wrapped(controls); }
    else {
        ui.horizontal(|ui| {
            if searching { ui.label(dim(format!("Matches: {}   ·   Enter for next", net.matches.len()))); }
            else if let Some(i) = net.focus {
                let n = net.points[i].links.len();
                ui.label(dim(format!("{n} direct   ·   {} upstream", links.len() - n)));
            } else { ui.label(dim(format!("{} entries   ·   {} links", net.entries, net.visible.len()))); }
            if ui.available_width() >= 435.0 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(dim("Drag to pan    ·    Scroll to zoom    ·    Double-click to open"));
                });
            }
        });
    }
}

fn link_menu(ui: &mut Ui, net: &Network, links: &[usize], action: &mut Action) {
    ui.menu_button(format!("Links ({})", links.len()), |ui| {
        ui.set_width((ui.ctx().screen_rect().width() - 48.0).min(360.0));
        ui.set_max_height(210.0);
        if links.is_empty() { ui.label("No links in this view."); }
        else { link_rows(ui, net, links, action); }
    });
}

fn link_rows(ui: &mut Ui, net: &Network, links: &[usize], action: &mut Action) {
    ScrollArea::vertical().id_salt(("map_links", net.focus)).auto_shrink([false, true]).drag_to_scroll(false)
        .show_rows(ui, 64.0, links.len(), |ui, range| {
            for &k in &links[range] {
                let l = &net.links[k];
                let (rect, hit) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::click());
                let next = match net.focus {
                    Some(i) if i == l.from || i == l.to => l.other(i),
                    _ => l.provider().unwrap_or(l.from),
                };
                ui.painter().rect_filled(rect, 0.0, if hit.hovered() { CARD_HOVER() } else { CARD() });
                accent_bar(ui, rect, l.color());
                let mut cell = ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(9.0, 3.0)))
                    .layout(egui::Layout::top_down(egui::Align::Min)));
                cell.spacing_mut().item_spacing.y = 1.0;
                let from = &net.points[l.from].title;
                let to = &net.points[l.to].title;
                let relation = l.relation.replace('_', " ");
                cell.add(egui::Label::new(from).truncate().selectable(false));
                cell.add(egui::Label::new(RichText::new(format!("  {relation}  ↓")).size(12.5).color(l.color()).strong()).selectable(false));
                cell.add(egui::Label::new(to).truncate().selectable(false));
                if hit.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_ui(|ui| {
                    ui.set_max_width(300.0);
                    ui.label(format!("{from} {relation} {to}"));
                    ui.label(dim(format!("Focus: {}", net.points[next].title)));
                }).clicked() {
                    *action = Action::Focus(Some(next));
                    ui.close_menu();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_respects_evidence_direction_cycles_and_filtered_endpoints() {
        let rows: Vec<_> = [
            ("choice", "decision"), ("claim", "finding"), ("data", "dataset"),
            ("paper", "source"), ("dissent", "finding"), ("other", "question"),
        ].into_iter().map(|(id, kind)| KnowledgeSummary {
            id: id.into(), kind: kind.into(), title: id.into(), task_id: None,
            status: "accepted".into(), stale: id == "claim",
        }).collect();
        let by_id = rows.iter().enumerate().map(|(i, r)| (r.id.clone(), i)).collect();
        let index = Index { rows, by_id, counts: Default::default() };
        let edges = [
            ("claim", "supports", "choice"),
            ("claim", "derived_from", "data"),
            ("paper", "informs", "data"),
            ("paper", "depends_on", "claim"),
            ("dissent", "contradicts", "choice"),
            ("other", "supports", "dissent"),
            ("claim", "answers", "other"),
        ].into_iter().map(|(from, relation, to)| KnowledgeEdge {
            from_id: from.into(), relation: relation.into(), to_id: to.into(),
        }).collect();
        let mut net = Network::new(&index, edges);
        net.filter(&index, &Filters::default());
        net.select(Some(0));
        let relations: Vec<_> = net.trail.iter().map(|&i| net.links[i].relation.as_str()).collect();
        assert_eq!(relations, ["contradicts", "supports", "derived_from", "informs", "depends_on"]);
        assert!(!net.points[5].highlighted);
        net.filter(&index, &Filters { status: "Needs review".into(), ..Default::default() });
        net.select(Some(1));
        assert_eq!(net.entries, 1);
        assert!(net.trail.is_empty());
        assert_eq!(net.conflicts, 0);
    }

    #[test]
    fn half_screen_layout_keeps_all_cards_inside_the_map_without_overlap() {
        for count in [1, 2, 5, 15, 17, 20, 116] {
            let rows: Vec<_> = (0..count).map(|i| KnowledgeSummary {
                id: format!("key-{i}"), kind: "question".into(), title: format!("Question {i}"), task_id: None,
                status: "open".into(), stale: false,
            }).collect();
            let by_id = rows.iter().enumerate().map(|(i, r)| (r.id.clone(), i)).collect();
            let index = Index { rows, by_id, counts: Default::default() };
            let mut net = Network::new(&index, vec![]);
            net.filter(&index, &Filters::default());
            for size in [vec2(938.0, 851.0), vec2(938.0, 341.0)] {
                net.layout(size);
                let canvas = Rect::from_center_size(Pos2::ZERO, size);
                let occupied = |p: &Point| Rect::from_center_size(p.offset.to_pos2(), net.grid.cell * 0.99);
                for (i, p) in net.points.iter().enumerate() {
                    assert!(canvas.contains_rect(occupied(p)));
                    assert!(net.points[..i].iter().all(|q| !occupied(q).intersects(occupied(p))));
                }
            }
        }
    }

    #[test]
    fn zoom_preserves_the_point_under_the_pointer_even_at_limits() {
        let mut camera = Camera { pan: vec2(-38.0, 62.0), zoom: 2.0 };
        let anchor = vec2(41.0, 30.0);
        let point = (anchor - camera.pan) / camera.zoom;
        for factor in [1.25, 100.0, 0.0001] {
            camera.zoom_at(factor, anchor);
            assert!((camera.pan + point * camera.zoom - anchor).length() < 0.001);
        }
    }
}
