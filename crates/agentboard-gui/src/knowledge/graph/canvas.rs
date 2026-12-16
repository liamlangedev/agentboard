//! Map renderer. All geometry is in logical pixels. The card, its hit area and
//! its edge ports share the same rectangle, including while the camera moves.
use super::*;

#[derive(Default)]
pub(super) struct Labels {
    key: Option<(Vec2, f32)>,
    titles: Vec<Option<Arc<egui::Galley>>>,
}

struct Style {
    card: Vec2,
    pad: f32,
    font: f32,
    header: f32,
    rows: usize,
}

impl Style {
    fn new(cell: Vec2) -> Self {
        let w = (cell.x * 0.80).min(268.0);
        let h = (cell.y * 0.74).min(114.0);
        let header = if h >= 75.0 && w >= 163.0 { 23.0 } else { 0.0 };
        let pad = if header > 0.0 { 12.0 } else if w > 125.0 { 9.0 } else { 5.0 };
        let font = if w > 217.0 && h > 92.0 { 15.0 } else if w > 137.0 && h > 52.0 { 13.5 } else { 12.0 };
        let rows = if w < 58.0 { 0 } else { ((h - header - 3.0) / (font * 1.42)).floor().clamp(0.0, 4.0) as usize };
        Self { card: vec2(w, h), pad, font, header, rows }
    }

    fn title(&self, painter: &Painter, title: &str) -> Arc<egui::Galley> {
        let mut job = egui::text::LayoutJob::simple(title.to_owned(), FontId::proportional(self.font),
            Color32::PLACEHOLDER, self.card.x - 2.0 * self.pad);
        job.wrap.max_rows = self.rows;
        painter.layout_job(job)
    }
}

pub(super) fn draw(ui: &mut Ui, net: &mut Network, index: &Index, camera: &mut Camera) -> Action {
    let (rect, response) = ui.allocate_exact_size(net.size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let pointer = response.hover_pos();
    if response.dragged() { camera.pan += response.drag_delta(); }
    if let Some(mouse) = pointer {
        let zoom = ui.input(|i| i.zoom_delta() * (i.smooth_scroll_delta.y * 0.005).exp());
        if zoom != 1.0 { camera.zoom_at(zoom, mouse - rect.center()); }
    }
    let origin = rect.center() + camera.pan;
    let cell = net.grid.cell * camera.zoom;
    let map = Rect::from_center_size(origin, net.size * camera.zoom);
    let style = Style::new(cell);
    let pos = |i: usize| origin + net.points[i].offset * camera.zoom;
    let bounds = |i| Rect::from_center_size(pos(i), style.card);
    let hover = pointer.and_then(|mouse| net.grid.order.iter().find(|&&i| bounds(i).contains(mouse)).copied());
    let background = mix(BG(), Color32::BLACK, 0.17);
    painter.rect_filled(rect, 5.0, background);
    let dot = mix(background, TEXT(), 0.09);
    let step = 24.0;
    let mut y = rect.top() + (origin.y - rect.top()).rem_euclid(step);
    while y < rect.bottom() {
        let mut x = rect.left() + (origin.x - rect.left()).rem_euclid(step);
        while x < rect.right() {
            painter.circle_filled(egui::pos2(x, y), 0.85, dot);
            x += step;
        }
        y += step;
    }
    let active = net.focus.or(hover);
    let strong = |l: &Link| net.focus.is_some() && l.highlighted || hover.is_some_and(|i| l.from == i || l.to == i);
    let paint_link = |l: &Link, bright| {
        let a = bounds(l.from);
        let b = bounds(l.to);
        if !rect.intersects(a.union(b).expand(cell.max_elem() * 0.5)) { return; }
        let color = if bright { l.color() } else if active.is_some() { mix(background, l.color(), 0.18) }
            else if l.relation == "contradicts" { RED() } else { mix(background, l.color(), 0.72) };
        let weight: f32 = if bright { 2.6 } else if l.relation == "contradicts" { 2.0 } else { 1.5 };
        wire(&painter, a, b, cell, map, l.lane, Stroke::new(weight, color));
    };
    for &k in net.visible.iter().rev() {
        let l = &net.links[k];
        if !strong(l) { paint_link(l, false); }
    }
    if active.is_some() {
        for &k in net.visible.iter().rev() {
            let l = &net.links[k];
            if strong(l) { paint_link(l, true); }
        }
    }
    let key = (style.card, ui.ctx().pixels_per_point());
    if net.labels.key != Some(key) {
        net.labels.key = Some(key);
        net.labels.titles.clear();
        net.labels.titles.resize(net.points.len(), None);
    }
    for &i in &net.grid.order {
        let r = bounds(i);
        if !rect.intersects(r) { continue; }
        let p = &net.points[i];
        let row = &index.rows[i];
        let selected = active == Some(i) || hover == Some(i);
        let direct = active.and_then(|root| p.links.iter().map(|&k| &net.links[k]).find(|l| l.other(i) == root));
        let faded = active.is_some() && !selected && !p.highlighted && !p.matched && direct.is_none();
        let tone = |c| if faded { mix(background, c, 0.44) } else { c };
        let tint = tint(p.area);
        let accent = tone(tint);
        if style.rows == 0 {
            let radius = (r.width().min(r.height()) * 0.42).clamp(1.0, 11.0);
            painter.circle_filled(r.center(), radius, accent);
            if selected || p.matched { painter.circle_stroke(r.center(), radius + 2.0, Stroke::new(1.5_f32, CREAM())); }
            continue;
        }
        let hot = selected || p.matched;
        let stroke = if hot { accent } else if let Some(link) = direct { link.color() } else { tone(mix(CARD(), tint, 0.37)) };
        let fill = if hot { mix(CARD(), tint, 0.15) } else if faded { PANEL() } else { mix(PANEL(), tint, 0.056) };
        painter.rect_filled(r.translate(vec2(0.0, 3.0)), 6.0, Color32::from_black_alpha(52));
        painter.rect(r, 6.0, fill, Stroke::new(if hot { 2.0_f32 } else { 1.0_f32 }, stroke), egui::StrokeKind::Inside);
        let title = net.labels.titles[i].get_or_insert_with(|| style.title(&painter, &p.title));
        let card = painter.with_clip_rect(rect.intersect(r));
        let start = r.left() + style.pad;
        let top = r.center().y - (style.header + title.size().y) * 0.5;
        if style.header > 0.0 {
            let center = egui::pos2(start + 4.0, top + 8.0);
            card.circle_filled(center, 3.7, accent);
            let kind = &row.kind;
            let label = card.text(center + vec2(11.0, 0.0), egui::Align2::LEFT_CENTER, kind.to_uppercase(),
                FontId::new(11.5, bold_family()), accent);
            let (detail, color) = if let Some(link) = direct {
                let s = link.relation.replace('_', " ");
                (if link.from == i { format!("{s} →") } else { format!("← {s}") }, link.color())
            } else if row.stale { ("stale".to_owned(), AMBER()) }
            else { (row.status.clone(), if matches!(row.status.as_str(), "disputed" | "refuted") { RED() } else { MUTED() }) };
            let meta = card.layout_no_wrap(detail, FontId::proportional(12.0), tone(color));
            let x = r.right() - style.pad - meta.size().x;
            if x > label.right() + 5.0 {
                card.galley(egui::pos2(x, center.y - meta.size().y * 0.5), meta, TEXT());
            }
        } else {
            card.line_segment([r.left_top() + vec2(2.0, 5.0), r.left_bottom() + vec2(2.0, -5.0)], Stroke::new(2.5_f32, accent));
        }
        card.galley(egui::pos2(start, top + style.header), title.clone(), tone(CREAM()));
    }
    if let Some(i) = hover {
        let open = response.double_clicked();
        let focus = response.clicked();
        response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_ui_at_pointer(|ui| {
            ui.set_max_width(340.0);
            let row = &index.rows[i];
            ui.label(RichText::new(&net.points[i].title).strong());
            ui.horizontal_wrapped(|ui| {
                chip(ui, &row.kind, tint(net.points[i].area));
                chip(ui, &row.status, status_color(&row.status));
                if row.stale { chip(ui, "stale", AMBER()); }
                ui.label(dim(format!("Links: {}", net.points[i].links.len())));
            });
        });
        if open { return Action::Open(i); }
        if focus { return Action::Focus((net.focus != Some(i)).then_some(i)); }
    } else {
        if response.clicked() { return Action::Focus(None); }
        response.on_hover_cursor(egui::CursorIcon::Grab);
    }
    Action::None
}

// Route longer connections in the gutters. Keep the arrow direction even for
// adjacent nodes with reciprocal edges. No paths pass through unrelated cards.
fn wire(painter: &Painter, a: Rect, b: Rect, cell: Vec2, map: Rect, lane: f32, stroke: Stroke) {
    let d = b.center() - a.center();
    let mut points = [Pos2::ZERO; 6];
    let sx = d.x.signum();
    let sy = d.y.signum();
    let half = a.size() * 0.5;
    let gap = (cell - a.size()) * 0.5;
    let shift = (lane * 6.0).clamp(-half.min_elem() * 0.5, half.min_elem() * 0.5);
    let len = if d.y.abs() < 0.1 && d.x.abs() < 1.1 * cell.x {
        points[0] = a.center() + vec2(half.x * sx, shift);
        points[1] = b.center() + vec2(-half.x * sx, shift);
        2
    } else if d.x.abs() < 0.1 && d.y.abs() < 1.1 * cell.y {
        points[0] = a.center() + vec2(shift, half.y * sy);
        points[1] = b.center() + vec2(shift, -half.y * sy);
        2
    } else if d.y.abs() < 1.1 * cell.y {
        let top_row = a.center().y < map.top() + cell.y;
        let sy = if d.y.abs() < 0.1 { if top_row { 1.0 } else { -1.0 } } else { sy };
        let track = a.center().y + sy * (half.y + gap.y * if top_row && d.y.abs() < 0.1 { 0.65 } else { 1.0 })
            + lane * (gap.y * 0.27).min(6.0);
        points[0] = a.center() + vec2(half.x * 0.53 * sx + shift, half.y * sy);
        points[1] = egui::pos2(points[0].x, track);
        points[3] = b.center() + vec2(-half.x * 0.53 * sx + shift, if d.y.abs() < 0.1 { half.y * sy } else { -half.y * sy });
        points[2] = egui::pos2(points[3].x, track);
        4
    } else {
        let rightmost = a.center().x > map.right() - cell.x;
        let sx = if d.x.abs() < 0.1 { if rightmost { -1.0 } else { 1.0 } } else { sx };
        let single = map.width() < 1.5 * cell.x;
        let gutter = if single { 0.5 + lane * 0.15 } else { 1.0 + lane * 0.22 * sx };
        let track = a.center().x + sx * (half.x + gap.x * gutter);
        points[0] = a.center() + vec2(half.x * sx, half.y * 0.52 * sy + shift);
        points[1] = egui::pos2(track, points[0].y);
        points[5] = b.center() + vec2(if d.x.abs() < 0.1 { half.x * sx } else { -half.x * sx }, -half.y * 0.52 * sy + shift);
        points[4] = egui::pos2(b.center().x - 0.5 * cell.x * sx, points[5].y);
        if d.x.abs() < 1.1 * cell.x {
            points[2] = egui::pos2(track, points[5].y);
            points[3] = points[5];
            4
        } else {
            points[2] = egui::pos2(track, b.center().y - cell.y * 0.5 * sy);
            points[3] = egui::pos2(points[4].x, points[2].y);
            6
        }
    };
    let mut start = points[0];
    for corner in points[..len].windows(3) {
        let (v, w) = (corner[0] - corner[1], corner[2] - corner[1]);
        let r = 10.0_f32.min(0.45 * v.length().min(w.length()));
        let before = corner[1] + v.normalized() * r;
        let after = corner[1] + w.normalized() * r;
        painter.line_segment([start, before], stroke);
        painter.add(egui::epaint::QuadraticBezierShape::from_points_stroke([before, corner[1], after], false, Color32::TRANSPARENT, stroke));
        start = after;
    }
    let tip = points[len - 1];
    painter.line_segment([start, tip], stroke);
    let dir = (tip - start).normalized();
    let normal = vec2(-dir.y, dir.x);
    let arm = (tip - start).length().min(6.0);
    if arm >= 3.0 {
        painter.circle_filled(points[0], 2.2, stroke.color);
        for sign in [-0.55, 0.55] { painter.line_segment([tip - dir * arm + normal * (arm * sign), tip], stroke); }
    }
}
