//! The evidence part of the review: recipe attempts (independent recomputations), their case tables, plots
//! from stored PNGs, the comparison of two attempts, the owner's link from a reported test to an attempt and
//! the source claims. Raw material only: counts, rows, numbers with units. No sentence about the numbers
//! is generated here.

use crate::app::*;
use crate::theme::*;
use agentboard_core::evidence::{AttemptDetail, CaseRow, Comparison, CaseValue};
use agentboard_core::review::ReviewInfo;
use agentboard_core::util::{ago, clip, one_line, sanitize_display};
use eframe::egui::{self, RichText};
use std::collections::BTreeMap;

pub const MAX_PLOT_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_PLOT_SIDE: u32 = 4096;

fn status_color(s: &str) -> egui::Color32 {
    match s {
        "ok" | "complete" => GREEN(),
        "failed" | "missing" | "invalid" | "duplicate" => RED(),
        "incomplete" => AMBER(),
        _ => GRAY(), // unknown, running
    }
}

pub fn values_text(v: &BTreeMap<String, CaseValue>) -> String {
    if v.is_empty() {
        return "-".into();
    }
    v.iter().map(|(k, x)| format!("{k} = {}{}", x.value, if x.unit.is_empty() { String::new() } else { format!(" {}", x.unit) })).collect::<Vec<_>>().join("   ")
}

impl App {
    /// The cached case table of an attempt (read on first use; the cache is cleared whenever the board changes).
    fn attempt_detail_cached(&mut self, id: &str) -> Result<AttemptDetail, String> {
        if !self.evidence_cache.contains_key(id) {
            let r = self.board.attempt_detail(id).map_err(|e| e.to_string());
            self.evidence_cache.insert(id.to_string(), r);
        }
        self.evidence_cache[id].clone()
    }

    /// A stored PNG, decoded on demand: at most 4 MiB and 4096 x 4096 pixels, checked against its hash.
    pub fn plot_ui(&mut self, ui: &mut egui::Ui, sha: &str, label: &str) {
        let key = format!("blob:{sha}");
        if !self.images.contains_key(&key) {
            let loaded = self.board.read_blob(sha, MAX_PLOT_BYTES).map_err(|e| e.to_string()).and_then(|data| {
                use image::ImageDecoder;
                let dec = image::codecs::png::PngDecoder::new(std::io::Cursor::new(data)).map_err(|e| e.to_string())?;
                let (w, h) = dec.dimensions();
                if w > MAX_PLOT_SIDE || h > MAX_PLOT_SIDE {
                    return Err(format!("not shown: {w} x {h} pixels is over the {MAX_PLOT_SIDE} x {MAX_PLOT_SIDE} limit"));
                }
                let img = image::DynamicImage::from_decoder(dec).map_err(|e| e.to_string())?.to_rgba8();
                let ci = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
                Ok(self.ctx.load_texture(key.clone(), ci, egui::TextureOptions::LINEAR))
            });
            self.images.insert(key.clone(), loaded);
        }
        match self.images.get(&key) {
            Some(Ok(tex)) => {
                let size = tex.size_vec2();
                let scale = (ui.available_width().min(560.0) / size.x).min(1.0);
                ui.image((tex.id(), size * scale));
                ui.label(dim(format!("{label} (stored plot, sha256 {}; axes and units are the recipe's own)", &sha[..12])));
            }
            Some(Err(e)) => {
                ui.label(dim(e.clone()));
            }
            None => {}
        }
    }

    fn case_table(&mut self, ui: &mut egui::Ui, d: &AttemptDetail) {
        // failing and missing cases first (the core sorts), then the rest
        egui::Grid::new(("cases", &d.attempt.id)).num_columns(4).striped(true).spacing([14.0, 3.0]).show(ui, |ui| {
            for h in ["case", "status", "values", "note"] {
                ui.label(RichText::new(h).small().color(MUTED()));
            }
            ui.end_row();
            for c in &d.cases {
                ui.label(RichText::new(&c.case_id).monospace());
                chip(ui, &c.status, status_color(&c.status));
                ui.label(RichText::new(values_text(&c.values)).monospace().small());
                ui.label(dim(sanitize_display(&c.note)));
                ui.end_row();
            }
        });
        #[cfg(test)]
        {
            let order: Vec<(String, String)> = d.cases.iter().map(|c| (c.case_id.clone(), c.status.clone())).collect();
            ui.ctx().data_mut(|m| m.insert_temp(egui::Id::new(("evidence_cases", d.attempt.id.clone())), order));
        }
        for c in &d.cases {
            for a in c.artifacts.iter().filter(|a| a.format == "png") {
                let (sha, label) = (a.sha256.clone(), format!("{}: {}", c.case_id, a.path));
                self.plot_ui(ui, &sha, &label);
            }
            let others: Vec<String> = c.artifacts.iter().filter(|a| a.format != "png").map(|a| format!("{} ({}, {} bytes, sha256 {})", a.path, a.format, a.size, &a.sha256[..12])).collect();
            if !others.is_empty() {
                ui.label(dim(format!("{}: files stored, not drawn: {}", c.case_id, others.join(", "))));
            }
        }
    }

    fn comparison_ui(&mut self, ui: &mut egui::Ui, c: &Comparison) {
        panel_frame().inner_margin(egui::Margin::same(6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if let Some(label) = &c.label {
                #[cfg(test)]
                ui.ctx().data_mut(|m| m.insert_temp(egui::Id::new("evidence_compare_label"), label.clone()));
                ui.horizontal_wrapped(|ui| {
                    chip(ui, "EXPLORATORY, NOT PAIRED", AMBER());
                    ui.label(dim(label.clone()));
                });
                for (name, counts, rows) in [(&c.a, &c.counts_a, &c.table_a), (&c.b, &c.counts_b, &c.table_b)] {
                    ui.label(RichText::new(format!("{name}: {}", counts.line())).strong());
                    self.plain_table(ui, ("cmp", name.as_str()), rows);
                }
            } else {
                ui.horizontal_wrapped(|ui| {
                    chip(ui, "PAIRED", GREEN());
                    ui.label(dim("same recipe version, inputs digest, parameters and case inventory"));
                });
                ui.label(format!("a {}: {}", c.a, c.counts_a.line()));
                ui.label(format!("b {}: {}", c.b, c.counts_b.line()));
                egui::Grid::new(("paired", &c.a, &c.b)).num_columns(5).striped(true).spacing([14.0, 3.0]).show(ui, |ui| {
                    for h in ["case", "change", "a", "b", ""] {
                        ui.label(RichText::new(h).small().color(MUTED()));
                    }
                    ui.end_row();
                    for r in &c.rows {
                        ui.label(RichText::new(&r.case_id).monospace());
                        let col = match r.category.as_str() {
                            "new failure" => RED(),
                            "unpaired" => AMBER(),
                            "still failing" => RED(),
                            "fixed" => GREEN(),
                            _ => GRAY(),
                        };
                        chip(ui, &r.category, col);
                        ui.label(RichText::new(format!("{}  {}", r.a_status, values_text(&r.a_values))).monospace().small());
                        ui.label(RichText::new(format!("{}  {}", r.b_status, values_text(&r.b_values))).monospace().small());
                        ui.label(dim(r.note.clone()));
                        ui.end_row();
                    }
                });
                #[cfg(test)]
                ui.ctx().data_mut(|m| m.insert_temp(egui::Id::new("evidence_pairs"), c.rows.iter().map(|r| (r.case_id.clone(), r.category.clone())).collect::<Vec<_>>()));
            }
            if ghost(ui, "Close comparison").clicked() {
                self.acts.push(Action::CloseCompare);
            }
        });
    }

    fn plain_table(&mut self, ui: &mut egui::Ui, id: (&str, &str), rows: &[CaseRow]) {
        egui::Grid::new(id).num_columns(3).striped(true).spacing([14.0, 3.0]).show(ui, |ui| {
            for c in rows {
                ui.label(RichText::new(&c.case_id).monospace());
                chip(ui, &c.status, status_color(&c.status));
                ui.label(RichText::new(values_text(&c.values)).monospace().small());
                ui.end_row();
            }
        });
    }

    /// Attempts of the task, their case tables, the comparison and the source claims.
    pub fn evidence_ui(&mut self, ui: &mut egui::Ui, info: &ReviewInfo) {
        let cand = info.binding.candidate_digest().map(str::to_string);
        let attempts = self.attempts.clone();
        if !attempts.is_empty() {
            ui.separator();
            caption(ui, "Independent recomputation (recipes, no model)");
            ui.label(dim("A recipe recomputes numbers from the raw outputs in a cage with no network, credentials, database or devices. Counts and rows are shown as they are; a missing, duplicate or wrong case is never counted as ok."));
            for a in &attempts {
                let current = cand.as_deref() == Some(a.candidate_digest.as_str());
                let open = self.evidence_open.contains(&a.id);
                panel_frame().inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        copyable(ui, mono(&a.id));
                        ui.label(RichText::new(format!("{} {}", a.recipe_name, a.recipe_version)).strong());
                        chip(ui, &a.status, status_color(&a.status));
                        ui.label(a.counts.line());
                        if !current {
                            chip(ui, "measured an OLDER state of the work", AMBER());
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(dim(format!("candidate {}  run {}  {}  parameters {}", &a.candidate_digest[..12], a.run_id, ago(&a.started_at), serde_json::to_string(&a.parameters).unwrap_or_default())));
                    });
                    if !a.reason.is_empty() {
                        ui.label(dim(format!("reason: {}", clip(&one_line(&a.reason), 300))));
                    }
                    ui.horizontal_wrapped(|ui| {
                        let b = ghost(ui, if open { "Hide cases" } else { "Show cases" });
                        #[cfg(test)]
                        ui.ctx().data_mut(|m| m.insert_temp(egui::Id::new(("evidence_toggle", a.id.clone())), b.rect));
                        if b.clicked() {
                            self.acts.push(Action::ToggleAttempt(a.id.clone()));
                        }
                        for o in attempts.iter().filter(|o| o.id != a.id) {
                            if o.started_at < a.started_at {
                                continue;
                            }
                            if link_btn(ui, &format!("compare with {}", &o.id)).clicked() {
                                self.acts.push(Action::CompareAttempts(a.id.clone(), o.id.clone()));
                            }
                        }
                    });
                    if open {
                        match self.attempt_detail_cached(&a.id) {
                            Ok(d) => {
                                for an in &d.attempt.anomalies {
                                    ui.label(RichText::new(format!("anomaly: {}", sanitize_display(an))).color(AMBER()).small());
                                }
                                self.case_table(ui, &d);
                                egui::CollapsingHeader::new("Reproducibility record").id_salt(("repro", &a.id)).show(ui, |ui| {
                                    let at = &d.attempt;
                                    for line in [
                                        format!("recipe files sha256 {}", at.recipe_digest),
                                        format!("candidate sha256 {} ({})", at.candidate_digest, at.candidate_id),
                                        format!("inputs sha256 {} ({} files)", at.inputs_digest, at.inputs.len()),
                                        format!("case inventory sha256 {}", at.inventory_digest),
                                        format!("entry (no shell): {}", at.entry.join(" ")),
                                        format!("limits: {}", at.limits.line()),
                                        format!("environment: {}", at.environment),
                                        format!("started {} by {}, ended {}", at.started_at, at.started_by, at.ended_at.clone().unwrap_or_else(|| "-".into())),
                                    ] {
                                        ui.label(RichText::new(sanitize_display(&line)).monospace().small());
                                    }
                                    if !at.log.is_empty() {
                                        ui.label(RichText::new(clip(&at.log, 4000)).monospace().small());
                                    }
                                });
                            }
                            Err(e) => {
                                ui.label(dim(e));
                            }
                        }
                    }
                });
            }
        }
        if let Some(c) = self.compare.clone() {
            self.comparison_ui(ui, &c);
        }
        if !info.sources.is_empty() {
            ui.separator();
            caption(ui, "Source claims");
            ui.label(dim("The board checks the shape of a record, not whether the claim is true. Only you set the state."));
            for s in &info.sources {
                panel_frame().inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        copyable(ui, mono(&s.id));
                        chip(ui, &s.state.replace('_', " "), match s.state.as_str() {
                            "supported" => GREEN(),
                            "contradicted" => RED(),
                            "reachable" => AMBER(),
                            _ => GRAY(),
                        });
                        ui.label(dim(format!("by {}{}", s.created_by, s.state_by.as_ref().map(|b| format!("; state set by {b} {}", ago(s.state_at.as_deref().unwrap_or("")))).unwrap_or_default())));
                    });
                    copyable(ui, sanitize_display(&s.claim));
                    for (l, v) in [("source", &s.source_type), ("url / doi", &s.locator), ("revision / date", &s.revision), ("page / table", &s.location), ("passage", &s.passage), ("conditions", &s.conditions), ("conflicting evidence", &s.conflicting)] {
                        if !v.is_empty() {
                            ui.label(dim(format!("{l}: {}", sanitize_display(v))));
                        }
                    }
                    ui.horizontal_wrapped(|ui| {
                        for st in agentboard_core::sources::STATES {
                            if *st != s.state && ghost(ui, &format!("Set: {}", st.replace('_', " "))).clicked() {
                                self.acts.push(Action::SourceState(s.id.clone(), st.to_string()));
                            }
                        }
                    });
                });
            }
        }
    }

    /// The four facts of one reported test, side by side and separate: what the report claims, whether
    /// evidence is present, what the independent recomputation measured, and what the owner decided.
    pub fn test_facts_ui(&mut self, ui: &mut egui::Ui, info: &ReviewInfo, t: &agentboard_core::review::TestCheck) {
        let report = info.binding.final_id.clone();
        ui.horizontal_wrapped(|ui| {
            ui.label(dim("independent result:"));
            match &t.link {
                Some(l) => {
                    match info.attempts.iter().find(|a| a.brief.id == l.attempt_id) {
                        Some(a) => {
                            chip(ui, &a.brief.status, status_color(&a.brief.status));
                            ui.label(format!("{} {}: {}", a.brief.recipe_name, a.brief.id, a.brief.counts.line()));
                            if !a.current {
                                chip(ui, "OLDER state of the work", AMBER());
                            }
                        }
                        None => {
                            ui.label(dim(format!("attempt {}", l.attempt_id)));
                        }
                    }
                    ui.label(dim("owner:"));
                    let col = match l.disposition.as_str() {
                        "accepted" => GREEN(),
                        "disputed" => RED(),
                        _ => GRAY(),
                    };
                    chip(ui, &l.disposition, col);
                }
                None => {
                    chip(ui, "none linked", GRAY());
                    ui.label(dim("owner: no disposition"));
                }
            }
        });
        let Some(report) = report else { return };
        if info.attempts.is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(dim("link this test to an attempt:"));
            for a in info.attempts.iter().rev().take(6) {
                let linked = t.link.as_ref().is_some_and(|l| l.attempt_id == a.brief.id);
                if !linked && link_btn(ui, &format!("{} {}", a.brief.recipe_name, &a.brief.id)).clicked() {
                    self.acts.push(Action::LinkTest { report_id: report.clone(), index: t.index, attempt_id: a.brief.id.clone(), disposition: "open".into() });
                }
            }
            if let Some(l) = &t.link {
                for d in ["accepted", "disputed", "open"] {
                    if l.disposition != d && ghost(ui, d).clicked() {
                        self.acts.push(Action::LinkTest { report_id: report.clone(), index: t.index, attempt_id: l.attempt_id.clone(), disposition: d.into() });
                    }
                }
                if link_btn(ui, "unlink").clicked() {
                    self.acts.push(Action::UnlinkTest { report_id: report.clone(), index: t.index });
                }
            }
        });
    }
}
