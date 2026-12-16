//! The tile determines the aspect ratio, not the knowledge kind. Place related
//! entries in adjacent slots, leaving a routing channel on every side of a card.
use super::{Network, Vec2, vec2};

#[derive(Default)]
pub(super) struct Grid {
    pub cell: Vec2,
    pub order: Vec<usize>,
}

impl Grid {
    pub fn readable_zoom(&self) -> f32 {
        (251.0 / self.cell.x).max(112.0 / self.cell.y).clamp(1.0, 40.0)
    }
}

pub(super) fn arrange(net: &mut Network) -> Grid {
    let size = net.size;
    let n = net.entries;
    let mut order: Vec<_> = net.points.iter().enumerate().filter_map(|(i, p)| p.visible.then_some(i)).collect();
    if order.is_empty() { return Grid::default(); }
    // Favor room for multiline titles in portrait and more columns in a short tile.
    let ideal = (n as f32 * size.x / size.y / 2.15).sqrt();
    // Avoid columns narrower than a long word in short landscape tiles.
    let max_cols = (size.x / 215.0).floor().max(1.0) as usize;
    let max_rows = (size.y / 60.0).floor().max(1.0) as usize;
    // Once labels cannot all fit, preserve the shape of the viewport instead
    // of stretching a large project into an arbitrarily wide strip.
    let cols = if n <= max_cols * max_rows {
        (ideal.round() as usize).clamp(n.div_ceil(max_rows), n.min(max_cols))
    } else {
        (ideal.round() as usize).clamp(1, n)
    };
    let rows = n.div_ceil(cols);
    let cell = vec2(size.x / cols as f32, size.y / rows as f32);
    order.sort_by(|&a, &b| {
        let (a, b) = (&net.points[a], &net.points[b]);
        a.area.cmp(&b.area).then(a.title.cmp(&b.title))
    });
    // Align incomplete rows to the same columns. Shifting their centers would
    // put their ports in the routing channels of the intervening full rows.
    let vacancies = rows * cols - n;
    let offset = |slot: usize| {
        let x = (slot % cols) as f32 + 0.5;
        let y = (slot / cols) as f32 + 0.5;
        vec2(x * cell.x, y * cell.y) - size * 0.5
    };
    let slot = |i: usize| {
        if rows == 1 { return i; }
        let top = vacancies / 2;
        let bottom = vacancies - top;
        if i < cols - top { i + top / 2 }
        else if i < n - (cols - bottom) { i + top }
        else { i + top + bottom.div_ceil(2) }
    };
    let mut slots = vec![0; net.points.len()];
    for (s, &i) in order.iter().enumerate() { slots[i] = slot(s); }
    // Fixed passes on small networks only. A swap only changes incident edges;
    // no all-pairs force simulation and no layout work on pan or selection.
    if n <= 96 && net.visible.len() < 640 {
        let distance = |a: usize, b: usize| {
            let x = (a % cols).abs_diff(b % cols);
            let y = (a / cols).abs_diff(b / cols);
            13 * x * x + 10 * y * y + if x + y == 1 { 0 } else { 19 }
        };
        for _ in 0..10 {
            let mut changed = false;
            for a in 0..n {
                let cost = |i: usize, pos: usize, except: usize| -> usize {
                    net.points[i].links.iter().map(|&k| {
                        let link = &net.links[k];
                        let j = link.other(i);
                        if j == except { return 0; }
                        let weight = if link.relation == "contradicts" { 3 } else if link.provider().is_some() { 2 } else { 1 };
                        weight * distance(pos, slots[j])
                    }).sum()
                };
                let i = order[a];
                let mut best = (0, a);
                for (b, &j) in order.iter().enumerate() {
                    if a == b { continue; }
                    let old = cost(i, slots[i], j) + cost(j, slots[j], i);
                    let new = cost(i, slots[j], j) + cost(j, slots[i], i);
                    if old > new + best.0 { best = (old - new, b); }
                }
                if best.1 != a {
                    slots.swap(i, order[best.1]);
                    order.swap(a, best.1);
                    changed = true;
                }
            }
            if !changed { break; }
        }
    }
    for &i in &order {
        net.points[i].offset = offset(slots[i]);
    }
    // Assign independent tracks only where spans overlap in the same gutter.
    // Use a bounded number of tracks rather than reducing the gap between
    // cards on very dense maps. Adjacent links keep their reciprocal lanes.
    let mut tracks = vec![[0_u8; 2]; rows * cols];
    for &k in &net.visible {
        let l = &mut net.links[k];
        let (a, b) = (slots[l.from], slots[l.to]);
        let (x, y) = (a % cols, a / cols);
        let (u, v) = (b % cols, b / cols);
        l.lane = l.parallel;
        if x.abs_diff(u) + y.abs_diff(v) == 1 { continue; }
        let vertical = y.abs_diff(v) > 1;
        let lane = usize::from(vertical);
        let (start, end, stride) = if vertical {
            let channel = if x > u { x - 1 } else { x.min(cols.saturating_sub(2)) };
            (y.min(v) * cols + channel, y.max(v) * cols + channel, cols)
        } else {
            let channel = if y == v { y.saturating_sub(1) } else { y.min(v) };
            (channel * cols + x.min(u), channel * cols + x.max(u), 1)
        };
        let span = (start..=end).step_by(stride);
        let used = span.clone().fold(0_u8, |mask, j| mask | tracks[j][lane]);
        let bucket = used.trailing_ones().min(4);
        for j in span { tracks[j][lane] |= 1 << bucket; }
        l.lane = [0.0, -1.0, 1.0, -2.0, 2.0][bucket as usize];
    }
    Grid { cell, order }
}
