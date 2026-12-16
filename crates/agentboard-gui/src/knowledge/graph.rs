//! A project-wide map. Row numbers only live as long as the parent's Index;
//! selection survives a refresh by public ID. No queries during pan or zoom.
use super::{choice, status_color, task_choice, Index, Scope};
use crate::state::ProjectData;
use crate::theme::*;
use agentboard_core::knowledge::{KnowledgeEdge, KnowledgeSummary, KINDS, STATUSES};
use agentboard_core::util::one_line;
use agentboard_core::{AbResult, Board};
use eframe::egui::{self, vec2, Color32, FontId, Painter, Pos2, Rect, RichText, ScrollArea, Sense, Shape, Stroke, Ui, Vec2};
use std::cmp::Reverse;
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
    radius: f32,
}

struct Link {
    from: usize,
    to: usize,
    relation: String,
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

struct Cluster {
    area: usize,
    members: Vec<usize>,
    bounds: Rect,
}

#[derive(Default)]
struct Network {
    points: Vec<Point>,
    links: Vec<Link>,
    visible: Vec<usize>, // link indices, contradictions first
    clusters: Vec<Cluster>,
    entries: usize,
    evidence: usize,
    conflicts: usize,
    matches: Vec<usize>,
    focus: Option<usize>,
    trail: Vec<usize>, // direct links followed by upstream links in traversal order
    size: Vec2,
    labels: Option<LabelCache>,
}

impl Network {
    fn new(index: &Index, edges: Vec<KnowledgeEdge>) -> Self {
        let points = index.rows.iter().map(|r| {
            let title = one_line(&r.title);
            Point {
                search: title.to_lowercase(), title, area: area(&r.kind), links: Vec::new(),
                visible: false, matched: false, highlighted: false, offset: Vec2::ZERO, radius: 0.0,
            }
        }).collect();
        // A concurrent write can add an endpoint between the index and edge reads.
        let mut links: Vec<_> = edges.into_iter().filter_map(|edge| Some(Link {
            from: *index.by_id.get(&edge.from_id)?, to: *index.by_id.get(&edge.to_id)?,
            relation: edge.relation, lane: 0.0, highlighted: false,
        })).collect();
        // Separate parallel and reciprocal arrows, even if they have different meanings.
        let pair = |l: &Link| (l.from.min(l.to), l.from.max(l.to));
        links.sort_by_key(pair);
        for group in links.chunk_by_mut(|a, b| pair(a) == pair(b)) {
            let middle = (group.len() - 1) as f32 * 0.5;
            for (i, l) in group.iter_mut().enumerate() {
                l.lane = (i as f32 - middle) * if l.from < l.to { 1.0 } else { -1.0 };
            }
        }
        links.sort_by_key(|l| (l.relation != "contradicts", l.provider().is_none()));
        Self { points, links, ..Default::default() }
    }

    fn filter(&mut self, index: &Index, filters: &Filters) {
        self.clusters = (0..AREAS.len()).map(|area| Cluster { area, members: Vec::new(), bounds: Rect::NOTHING }).collect();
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
                self.clusters[p.area].members.push(i);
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
        self.clusters.retain(|c| !c.members.is_empty());
        for c in &mut self.clusters {
            c.members.sort_by_key(|&i| Reverse(self.points[i].links.len()));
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
        self.labels = None;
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
        pack(&mut self.clusters, Rect::from_center_size(Pos2::ZERO, size));
        for c in &self.clusters {
            let n = c.members.len();
            let half = c.bounds.size() * 0.5;
            let spread = vec2((half.x * 0.78).max(1.0), (half.y * 0.78 - 17.0).max(half.y * 0.42));
            let spacing = (spread.x * spread.y / n as f32).sqrt();
            // Hubs near the center, then a sunflower spiral. No force simulation
            // or pairwise repulsion; isolates and dense clusters use the same pass.
            for (rank, &i) in c.members.iter().enumerate() {
                let p = &mut self.points[i];
                let unit = if n == 2 {
                    let d = if rank == 0 { -0.5 } else { 0.5 };
                    if spread.x >= spread.y { vec2(d, 0.0) } else { vec2(0.0, d) }
                } else {
                    let angle = rank as f32 * 2.3999631 + c.area as f32;
                    vec2(angle.cos(), angle.sin()) * (rank as f32 / n as f32).sqrt()
                };
                p.offset = c.bounds.center().to_vec2() + unit * spread;
                p.radius = (5.5 + (p.links.len() as f32).sqrt() * 1.6).min(12.0).min(spacing * 0.36).max(1.5);
            }
        }
    }
}

// Recursive partition of at most five areas, weighted by population. Sublinear
// weights keep small, important areas readable next to a large evidence set.
fn pack(clusters: &mut [Cluster], rect: Rect) {
    if clusters.is_empty() { return; }
    if clusters.len() == 1 {
        clusters[0].bounds = rect;
        return;
    }
    let weight = |c: &Cluster| (c.members.len() as f32 + 2.0).sqrt();
    let total: f32 = clusters.iter().map(weight).sum();
    let mut at = 1;
    let mut fraction = weight(&clusters[0]) / total;
    while at < clusters.len() - 1 {
        let next = fraction + weight(&clusters[at]) / total;
        if (next - 0.5).abs() >= (fraction - 0.5).abs() { break; }
        fraction = next;
        at += 1;
    }
    let axis = usize::from(rect.width() < 1.25 * rect.height());
    let mut a = rect;
    let mut b = rect;
    a.max[axis] = rect.min[axis] + rect.size()[axis] * fraction.clamp(0.23, 0.77);
    b.min[axis] = a.max[axis];
    let (left, right) = clusters.split_at_mut(at);
    pack(left, a);
    pack(right, b);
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
        let wide = ui.available_width() >= 1030.0;
        let mut changed = false;
        let mut search = false;
        let mut next = false;
        ui.horizontal_wrapped(|ui| {
            let reserve = if wide { 860.0 } else { 215.0 };
            let width = (ui.available_width() - reserve).clamp(82.0, 340.0);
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
            if ghost(ui, "−").on_hover_text("Zoom out").clicked() { self.camera.zoom_at(0.8, Vec2::ZERO); }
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
        let size = ui.available_size();
        let side = size.x >= 870.0 && size.y >= 330.0;
        let mut map_size = size;
        if side { map_size.x -= (size.x * 0.25).clamp(270.0, 360.0); }
        else { map_size.y = (size.y - 62.0).max(48.0); }
        net.layout(map_size);
        if jump { reveal(&mut self.camera, net); }
        let mut action = Action::None;
        let searching = !self.query.trim().is_empty();
        if side {
            ui.horizontal_top(|ui| {
                action = canvas(ui, net, index, &mut self.camera);
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    inspector(ui, net, index, searching, true, &mut action);
                });
            });
        } else {
            action = canvas(ui, net, index, &mut self.camera);
            inspector(ui, net, index, searching, false, &mut action);
        }
        match action {
            Action::None => (),
            Action::Open(i) => return Some(index.rows[i].id.clone()),
            Action::Focus(focus) => {
                net.select(focus);
                self.selected = focus.map(|i| index.rows[i].id.clone());
                reveal(&mut self.camera, net);
                ui.ctx().request_repaint();
            }
        }
        None
    }
}

fn reveal(camera: &mut Camera, net: &Network) {
    if let Some(i) = net.focus {
        let offset = net.points[i].offset * camera.zoom;
        if !Rect::from_center_size(Pos2::ZERO, net.size).shrink(14.0).contains((offset + camera.pan).to_pos2()) {
            camera.pan = -offset;
        }
    }
}

enum Action {
    None,
    Focus(Option<usize>),
    Open(usize),
}

fn inspector(ui: &mut Ui, net: &Network, index: &Index, searching: bool, side: bool, action: &mut Action) {
    let count = if searching && net.matches.is_empty() { "No matching titles".into() }
        else if searching && net.matches.len() == 1 { "1 match".into() }
        else if searching { format!("{} matches  /  Enter for next", net.matches.len()) }
        else {
            let entries = if net.entries == 1 { "entry" } else { "entries" };
            let links = if net.visible.len() == 1 { "link" } else { "links" };
            format!("{} {entries}   /   {} {links}", net.entries, net.visible.len())
        };
    let conflicts = if net.conflicts == 1 { "1 contradiction".into() } else { format!("{} contradictions", net.conflicts) };
    let links = if net.focus.is_some() { &net.trail } else { &net.visible };
    if side {
        caption(ui, "Network");
        ui.label(RichText::new(&count).size(16.0).color(CREAM()));
        ui.horizontal_wrapped(|ui| {
            chip(ui, &format!("{} evidence", net.evidence), GREEN());
            chip(ui, &conflicts, RED());
            chip(ui, &format!("{} other", net.visible.len() - net.evidence - net.conflicts), BLUE());
        });
        ui.separator();
    }
    if let Some(i) = net.focus {
        let r = &index.rows[i];
        ui.horizontal(|ui| {
            if !side {
                chip(ui, &r.status, status_color(&r.status));
                if r.stale { chip(ui, "stale", AMBER()); }
            }
            ui.add(egui::Label::new(RichText::new(&net.points[i].title).strong().color(CREAM())).truncate())
                .on_hover_text(&net.points[i].title);
        });
        if side {
            ui.horizontal_wrapped(|ui| {
                chip(ui, &r.kind, tint(net.points[i].area));
                chip(ui, &r.status, status_color(&r.status));
                if r.stale { chip(ui, "stale", AMBER()); }
            });
        }
        ui.horizontal_wrapped(|ui| {
            if primary(ui, "Open entry").clicked() { *action = Action::Open(i); }
            if ghost(ui, "Overview").clicked() { *action = Action::Focus(None); }
            if !side { link_menu(ui, net, links, action); }
        });
        if side {
            ui.separator();
            let direct = net.points[i].links.len();
            ui.label(dim(format!("{direct} direct links   /   {} upstream", links.len() - direct)));
        }
    } else if side {
        ui.label("Select a node to trace its neighbors and upstream evidence.");
        ui.label(dim("Drag to pan. Scroll to zoom. Double-click to open."));
        ui.separator();
        caption(ui, "Connections");
    } else {
        ui.horizontal(|ui| {
            link_menu(ui, net, links, action);
            ui.add(egui::Label::new(count).truncate());
        });
        ui.horizontal_wrapped(|ui| {
            chip(ui, &format!("{} evidence", net.evidence), GREEN());
            chip(ui, &conflicts, RED());
            if ui.available_width() > 160.0 { ui.label(dim("Drag to pan, scroll to zoom.")); }
        });
    }
    if side {
        if links.is_empty() { ui.label(dim("No links in this view.")); }
        else { link_rows(ui, net, links, action, false); }
    }
}

fn link_menu(ui: &mut Ui, net: &Network, links: &[usize], action: &mut Action) {
    ui.menu_button(format!("Links ({})", links.len()), |ui| {
        ui.set_width((ui.ctx().screen_rect().width() - 48.0).min(360.0));
        ui.set_max_height(210.0);
        if links.is_empty() { ui.label("No links in this view."); }
        else { link_rows(ui, net, links, action, true); }
    });
}

fn link_rows(ui: &mut Ui, net: &Network, links: &[usize], action: &mut Action, menu: bool) {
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
                    if menu { ui.close_menu(); }
                }
            }
        });
}

fn canvas(ui: &mut Ui, net: &mut Network, index: &Index, camera: &mut Camera) -> Action {
    let (rect, response) = ui.allocate_exact_size(net.size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, PANEL());
    let pointer = response.hover_pos();
    if response.dragged() { camera.pan += response.drag_delta(); }
    if let Some(mouse) = pointer {
        let zoom = ui.input(|input| input.zoom_delta() * (input.smooth_scroll_delta.y * 0.005).exp());
        if zoom != 1.0 { camera.zoom_at(zoom, mouse - rect.center()); }
    }
    let origin = rect.center() + camera.pan;
    let pos = |i: usize| origin + net.points[i].offset * camera.zoom;
    let radius = |i: usize| (net.points[i].radius * camera.zoom.sqrt()).clamp(1.5, 14.0);
    let mut hover = None;
    let mut distance = f32::INFINITY;
    for c in &net.clusters {
        let center = origin + c.bounds.center().to_vec2() * camera.zoom;
        let half = c.bounds.size() * (0.475 * camera.zoom);
        let color = tint(c.area);
        painter.add(Shape::ellipse_filled(center, half, mix(PANEL(), color, 0.055)));
        painter.add(Shape::ellipse_stroke(center, half, Stroke::new(1.0_f32, mix(PANEL(), color, 0.27))));
    }
    // The strongest links are last so a dense web of references cannot bury them.
    for &k in net.visible.iter().rev() {
        let l = &net.links[k];
        if net.focus.is_some() && l.highlighted { continue; }
        arrow(&painter, l, pos(l.from), pos(l.to), radius(l.to), net.focus.is_some());
    }
    for &k in net.trail.iter().rev() {
        let l = &net.links[k];
        arrow(&painter, l, pos(l.from), pos(l.to), radius(l.to), false);
    }
    let dpi = ui.ctx().pixels_per_point();
    if !net.labels.as_ref().is_some_and(|cache| cache.rect == rect && cache.origin == origin
        && cache.zoom == camera.zoom && cache.dpi == dpi)
    {
        net.labels = Some(LabelCache::build(&painter, net, rect, origin, camera.zoom, dpi));
    }
    for c in &net.clusters {
        for &i in &c.members {
            let at = pos(i);
            if !rect.expand(20.0).contains(at) { continue; }
            let p = &net.points[i];
            let r = radius(i);
            if let Some(mouse) = pointer {
                let d = mouse.distance_sq(at);
                if d < distance && d <= (r + 6.0).max(11.0).powi(2) { hover = Some(i); distance = d; }
            }
            let color = tint(c.area);
            let dimmed = net.focus.is_some() && !p.highlighted && !p.matched;
            painter.circle_filled(at, r + 1.5, PANEL());
            painter.circle_filled(at, r, if dimmed { mix(PANEL(), color, 0.4) } else { color });
            if net.focus == Some(i) || p.matched {
                painter.circle_stroke(at, r + 4.0, Stroke::new(2.0_f32, if net.focus == Some(i) { CREAM() } else { AMBER() }));
            }
        }
    }
    for (id, bounds, galley) in &net.labels.as_ref().unwrap().rows {
        let focused = id.is_some() && *id == net.focus;
        painter.rect_filled(*bounds, 3.0, if focused { CARD_HOVER() } else { PANEL() });
        painter.galley(bounds.center() - galley.size() * 0.5, galley.clone(), TEXT());
        if id.is_some() && pointer.is_some_and(|mouse| bounds.contains(mouse)) { hover = *id; }
    }
    let mut action = Action::None;
    if response.clicked() { action = Action::Focus(hover); }
    if let Some(i) = hover {
        if response.double_clicked() { action = Action::Open(i); }
        painter.circle_stroke(pos(i), radius(i) + 3.0, Stroke::new(2.0_f32, CREAM()));
        response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_ui_at_pointer(|ui| {
            ui.set_max_width(310.0);
            ui.label(RichText::new(&net.points[i].title).strong());
            let r = &index.rows[i];
            ui.horizontal_wrapped(|ui| {
                chip(ui, &r.kind, tint(net.points[i].area));
                chip(ui, &r.status, status_color(&r.status));
                if r.stale { chip(ui, "stale", AMBER()); }
                ui.label(dim(format!("{} links", net.points[i].links.len())));
            });
        });
    } else { response.on_hover_cursor(egui::CursorIcon::Grab); }
    action
}

fn arrow(painter: &Painter, l: &Link, start: Pos2, end: Pos2, radius: f32, dimmed: bool) {
    if !Rect::from_two_pos(start, end).expand(15.0).intersects(painter.clip_rect()) { return; }
    let conflict = l.relation == "contradicts";
    let color = mix(PANEL(), l.color(), if dimmed { 0.17 } else if conflict || l.highlighted { 1.0 } else { 0.7 });
    let width: f32 = if dimmed { 1.0 } else if conflict { 2.8 } else if l.highlighted { 2.2 } else { 1.5 };
    let stroke = Stroke::new(width, color);
    let dir = (end - start).normalized();
    let normal = vec2(-dir.y, dir.x);
    let shift = normal * (l.lane * 5.0).clamp(-radius, radius);
    let tip = end + shift - dir * (radius + 2.0);
    painter.line_segment([start + shift, tip], stroke);
    if dimmed || (tip - start).length_sq() < 22.0 * 22.0 { return; }
    for side in [-1.0, 1.0] {
        painter.line_segment([tip, tip - dir * 7.0 + normal * side * 3.5], stroke);
    }
    if conflict {
        let at = start + (end - start) * 0.5 + shift;
        painter.circle_filled(at, 9.0, RED());
        painter.text(at, egui::Align2::CENTER_CENTER, "!", FontId::proportional(14.0), PANEL());
    }
}

struct LabelCache {
    rect: Rect,
    origin: Pos2,
    zoom: f32,
    dpi: f32,
    rows: Vec<(Option<usize>, Rect, Arc<egui::Galley>)>,
}

impl LabelCache {
    fn build(painter: &Painter, net: &Network, rect: Rect, origin: Pos2, zoom: f32, dpi: f32) -> Self {
        let pos = |i: usize| origin + net.points[i].offset * zoom;
        let radius = |i: usize| (net.points[i].radius * zoom.sqrt()).clamp(1.5, 14.0);
        let mut labels = Labels::new(rect);
        let mut rows = Vec::new();
        for c in &net.clusters {
            for &i in &c.members {
                labels.block(Rect::from_center_size(pos(i), Vec2::splat(2.0 * radius(i) + 3.0)));
            }
        }
        for &k in &net.visible[..net.conflicts] {
            let l = &net.links[k];
            if net.focus.is_some() && !l.highlighted { continue; }
            let at = pos(l.from) + (pos(l.to) - pos(l.from)) * 0.5;
            labels.block(Rect::from_center_size(at, Vec2::splat(18.0)));
        }
        for c in &net.clusters {
            let header = origin + c.bounds.center_top().to_vec2() * zoom + vec2(0.0, 13.0);
            let text = format!("{}  ·  {}", AREAS[c.area], c.members.len());
            let galley = painter.layout_no_wrap(text, FontId::proportional(13.5), tint(c.area));
            let bounds = Rect::from_center_size(header, galley.size() + vec2(10.0, 2.0));
            if rect.contains_rect(bounds) && !labels.cells(bounds).any(|i| labels.occupied[i]) {
                labels.block(bounds);
                rows.push((None, bounds, galley));
            }
        }
        // Round-robin across clusters so a large first area cannot use every label.
        let mut budget = 100;
        let mut label = |i: usize| {
            if budget == 0 || !rect.contains(pos(i)) { return; }
            let p = &net.points[i];
            if net.focus.is_some() && !p.highlighted && !p.matched { return; }
            budget -= 1;
            if let Some((bounds, galley)) = labels.place(painter, pos(i), radius(i), &p.title, net.focus == Some(i)) {
                rows.push((Some(i), bounds, galley));
            }
        };
        if let Some(i) = net.focus { label(i); }
        for rank in 0..net.clusters.iter().map(|c| c.members.len()).max().unwrap_or(0) {
            for c in &net.clusters {
                if let Some(&i) = c.members.get(rank) {
                    if net.focus != Some(i) { label(i); }
                }
            }
        }
        Self { rect, origin, zoom, dpi, rows }
    }
}

// Screen-space occupancy grid. Label work is bounded even when thousands of
// points are in view, and labels never cover a node or another title.
struct Labels {
    rect: Rect,
    stride: usize,
    occupied: Vec<bool>,
}

impl Labels {
    fn new(rect: Rect) -> Self {
        let stride = (rect.width() / 6.0) as usize + 1;
        Self { rect, stride, occupied: vec![false; stride * ((rect.height() / 6.0) as usize + 1)] }
    }

    fn cells(&self, rect: Rect) -> impl Iterator<Item = usize> {
        let stride = self.stride;
        let min = (rect.min - self.rect.min) / 6.0;
        let max = (rect.max - self.rect.min) / 6.0;
        (min.y as usize..=max.y as usize).flat_map(move |y| (min.x as usize..=max.x as usize).map(move |x| y * stride + x))
    }

    fn block(&mut self, rect: Rect) {
        let rect = rect.intersect(self.rect);
        if rect.is_positive() {
            for i in self.cells(rect) { self.occupied[i] = true; }
        }
    }

    fn place(&mut self, painter: &Painter, point: Pos2, radius: f32, text: &str, focus: bool) -> Option<(Rect, Arc<egui::Galley>)> {
        let color = if focus { CREAM() } else { TEXT() };
        for width in [190.0, 110.0, 68.0] {
            let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), FontId::proportional(13.0), color);
            job.wrap.max_width = width;
            job.wrap.max_rows = 1;
            job.wrap.break_anywhere = true;
            let galley = painter.layout_job(job);
            let size = galley.size() + vec2(8.0, 3.0);
            for side in [1.0, -1.0] {
                let center = point + vec2(0.0, side * (radius + 8.0 + size.y * 0.5));
                let rect = Rect::from_center_size(center, size);
                if !self.rect.contains_rect(rect) || self.cells(rect).any(|i| self.occupied[i]) { continue; }
                self.block(rect);
                return Some((rect, galley));
            }
        }
        None
    }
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
