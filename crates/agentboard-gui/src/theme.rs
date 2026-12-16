//! Look & feel. Colors and fonts follow the user's Alacritty configuration
//! (`~/.config/alacritty/alacritty.toml`), so AgentBoard matches the terminals
//! the agent runs are shown in. Falls back to a Gruvbox-dark palette.
#![allow(non_snake_case)]

use agentboard_core::model::{RunStatus, TaskStatus};
use agentboard_core::overview::ReportState;
use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, RichText};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Debug)]
pub struct Palette {
    pub bg: Color32,
    pub fg: Color32,
    pub black: Color32,
    pub sel: Color32,
    pub red: Color32,
    pub green: Color32,
    pub yellow: Color32,
    pub blue: Color32,
    pub magenta: Color32,
    pub cyan: Color32,
    pub white: Color32,
    pub bright_black: Color32,
    pub blue_dim: Color32,
    pub source: String,
}

fn hex(s: &str) -> Option<Color32> {
    let s = s.trim().trim_start_matches('#').trim_start_matches("0x");
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

fn alacritty_path() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| agentboard_core::config::home().join(".config"));
    base.join("alacritty/alacritty.toml")
}

fn load_palette() -> Palette {
    let mut p = Palette {
        bg: hex("1d2021").unwrap(),
        fg: hex("ebdbb2").unwrap(),
        black: hex("282828").unwrap(),
        sel: hex("504945").unwrap(),
        red: hex("fb4934").unwrap(),
        green: hex("b8bb26").unwrap(),
        yellow: hex("fabd2f").unwrap(),
        blue: hex("83a598").unwrap(),
        magenta: hex("d3869b").unwrap(),
        cyan: hex("8ec07c").unwrap(),
        white: hex("a89984").unwrap(),
        bright_black: hex("928374").unwrap(),
        blue_dim: hex("458588").unwrap(),
        source: "built-in Gruvbox dark".into(),
    };
    let path = alacritty_path();
    let Ok(text) = std::fs::read_to_string(&path) else { return p };
    let Ok(v) = text.parse::<toml::Table>() else { return p };
    let get = |sect: &str, key: &str| -> Option<Color32> { v.get("colors")?.get(sect)?.get(key)?.as_str().and_then(hex) };
    macro_rules! set {
        ($f:ident, $s:literal, $k:literal) => {
            if let Some(c) = get($s, $k) {
                p.$f = c;
            }
        };
    }
    set!(bg, "primary", "background");
    set!(fg, "primary", "foreground");
    set!(black, "normal", "black");
    set!(sel, "selection", "background");
    set!(red, "bright", "red");
    set!(green, "bright", "green");
    set!(yellow, "bright", "yellow");
    set!(blue, "bright", "blue");
    set!(magenta, "bright", "magenta");
    set!(cyan, "bright", "cyan");
    set!(white, "normal", "white");
    set!(bright_black, "bright", "black");
    set!(blue_dim, "normal", "blue");
    p.source = path.display().to_string();
    p
}

static PALETTE: OnceLock<Palette> = OnceLock::new();
pub fn pal() -> &'static Palette {
    PALETTE.get_or_init(load_palette)
}

pub fn RED() -> Color32 { pal().red }
pub fn AMBER() -> Color32 { pal().yellow }
pub fn GREEN() -> Color32 { pal().green }
pub fn BLUE() -> Color32 { pal().blue }
pub fn PURPLE() -> Color32 { pal().magenta }
pub fn AQUA() -> Color32 { pal().cyan }
pub fn GRAY() -> Color32 { mix(pal().white, TEXT(), 0.22) }
pub fn MUTED() -> Color32 { mix(pal().bright_black, TEXT(), 0.34) }
pub fn TEXT() -> Color32 { pal().fg }
pub fn CREAM() -> Color32 { mix(pal().fg, Color32::WHITE, 0.35) }
pub fn ACCENT() -> Color32 { pal().yellow }
pub fn ORANGE() -> Color32 { mix(pal().red, pal().yellow, 0.5) }
pub fn BG() -> Color32 { pal().bg }
pub fn PANEL() -> Color32 { mix(pal().bg, pal().black, 0.6) }
pub fn LANE() -> Color32 { mix(pal().bg, pal().black, 0.45) }
pub fn CARD() -> Color32 { mix(pal().black, pal().sel, 0.32) }
pub fn CARD_HOVER() -> Color32 { mix(pal().black, pal().sel, 0.55) }
pub fn BORDER() -> Color32 { mix(pal().black, pal().sel, 0.75) }

// ------------------------------------------------------------------- icons
static ICONS: AtomicBool = AtomicBool::new(false);

/// Nerd-font glyph when the font is available, otherwise empty (never a tofu box).
pub fn ic(glyph: &'static str) -> &'static str {
    if ICONS.load(Ordering::Relaxed) { glyph } else { "" }
}
pub const I_PROJECTS: &str = "\u{f07b}";
pub const I_BOARD: &str = "\u{f0db}";
pub const I_AGENTS: &str = "\u{f120}";
pub const I_SETTINGS: &str = "\u{f013}";
pub const I_PLUS: &str = "\u{f067}";
pub const I_PLAY: &str = "\u{f04b}";
pub const I_STOP: &str = "\u{f04d}";
pub const I_TERM: &str = "\u{f120}";
pub const I_CHECK: &str = "\u{f00c}";
pub const I_CROSS: &str = "\u{f00d}";
pub const I_LOCK: &str = "\u{f023}";
pub const I_UNLOCK: &str = "\u{f09c}";
pub const I_WARN: &str = "\u{f071}";
pub const I_BRANCH: &str = "\u{f126}";
pub const I_EDIT: &str = "\u{f040}";
pub const I_EXPORT: &str = "\u{f019}";
pub const I_REFRESH: &str = "\u{f021}";
pub const I_HELP: &str = "\u{f059}";
pub const I_GAVEL: &str = "\u{f0e3}";
pub const I_LINK: &str = "\u{f0c1}";
pub const I_CLOCK: &str = "\u{f017}";
pub const I_FILE: &str = "\u{f15c}";
pub const I_BACK: &str = "\u{f060}";
pub const I_NEXT: &str = "\u{f061}";
pub const I_EYE: &str = "\u{f06e}";
pub const I_NET: &str = "\u{f0ac}";
pub const I_REPO: &str = "\u{f1d3}";
pub const I_FOLDER: &str = "\u{f07c}";
pub const I_BAN: &str = "\u{f05e}";
pub const I_BOLT: &str = "\u{f0e7}";
pub const I_FLAG: &str = "\u{f024}";
pub const I_COPY: &str = "\u{f0c5}";

/// "icon  text" label helper.
pub fn it(glyph: &'static str, text: &str) -> String {
    let g = ic(glyph);
    if g.is_empty() { text.to_string() } else { format!("{g}   {text}") }
}

fn font_file(family: &str, style: &str) -> Option<Vec<u8>> {
    let pattern = format!("{family}:style={style}");
    let o = std::process::Command::new("fc-match").args(["-f", "%{file}|%{family}", &pattern]).output().ok()?;
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    let (path, fam) = out.split_once('|')?;
    // fc-match always returns *something*; only accept the family we asked for.
    if !fam.to_lowercase().contains(&family.to_lowercase()) || path.is_empty() {
        return None;
    }
    std::fs::read(path).ok()
}

/// Load fonts: the Alacritty font (monospace, headings, icons) and a sans UI font.
pub fn install_fonts(ctx: &egui::Context) {
    let mut defs = FontDefinitions::default();
    let mono_family = std::fs::read_to_string(alacritty_path())
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|v| v.get("font")?.get("normal")?.get("family")?.as_str().map(|s| s.to_string()))
        .unwrap_or_else(|| "JetBrainsMono Nerd Font".into());
    let mut have_mono = false;
    if let Some(d) = font_file(&mono_family, "Regular") {
        defs.font_data.insert("term".into(), Arc::new(FontData::from_owned(d)));
        have_mono = true;
        ICONS.store(mono_family.to_lowercase().contains("nerd"), Ordering::Relaxed);
    }
    if let Some(d) = font_file(&mono_family, "Bold") {
        defs.font_data.insert("term-bold".into(), Arc::new(FontData::from_owned(d)));
        defs.families.insert(FontFamily::Name("bold".into()), vec!["term-bold".into(), "term".into()]);
    }
    let mut have_sans = false;
    for fam in ["Inter", "Noto Sans", "Ubuntu"] {
        if let Some(d) = font_file(fam, "Regular") {
            defs.font_data.insert("sans".into(), Arc::new(FontData::from_owned(d)));
            have_sans = true;
            break;
        }
    }
    let prop = defs.families.get_mut(&FontFamily::Proportional).unwrap();
    if have_sans {
        prop.insert(0, "sans".into());
    }
    if have_mono {
        prop.push("term".into()); // icon fallback for proportional text
        defs.families.get_mut(&FontFamily::Monospace).unwrap().insert(0, "term".into());
    }
    let bold_key = FontFamily::Name("bold".into());
    if !defs.families.contains_key(&bold_key) {
        let m = defs.families[&FontFamily::Monospace].clone();
        defs.families.insert(bold_key, m);
    }
    // The usual UI and terminal fonts may both lack ↳.
    if let Some(data) = font_file("DejaVu Sans", "Book") {
        defs.font_data.insert("symbols".into(), Arc::new(FontData::from_owned(data)));
        defs.families.get_mut(&FontFamily::Proportional).unwrap().push("symbols".into());
    }
    ctx.set_fonts(defs);
}

pub fn bold_family() -> FontFamily {
    FontFamily::Name("bold".into())
}

/// Global look: palette, type scale, spacing, rounding.
pub fn apply(ctx: &egui::Context) {
    install_fonts(ctx);
    use egui::{FontId, TextStyle};
    let mut st = (*ctx.style()).clone();
    st.text_styles = [
        (TextStyle::Heading, FontId::new(22.0, bold_family())),
        (TextStyle::Body, FontId::proportional(14.0)),
        (TextStyle::Button, FontId::proportional(13.5)),
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Monospace, FontId::monospace(12.5)),
    ]
    .into();
    st.spacing.item_spacing = egui::vec2(4.0, 2.0);
    st.spacing.button_padding = egui::vec2(6.0, 1.0);
    st.spacing.interact_size.y = 18.0;
    st.spacing.window_margin = egui::Margin::same(6);
    st.spacing.menu_margin = egui::Margin::same(4);
    st.spacing.indent = 12.0;
    st.spacing.scroll.bar_width = 6.0;
    st.spacing.scroll.floating_width = 3.0;
    st.interaction.selectable_labels = true; // text is copyable everywhere; chrome opts out via no_select()
    st.interaction.multi_widget_text_select = true;
    let v = &mut st.visuals;
    v.dark_mode = true;
    v.panel_fill = BG();
    v.window_fill = PANEL();
    v.extreme_bg_color = mix(BG(), Color32::BLACK, 0.25);
    v.faint_bg_color = PANEL();
    v.code_bg_color = LANE();
    v.override_text_color = Some(TEXT());
    v.window_corner_radius = egui::CornerRadius::ZERO;
    v.menu_corner_radius = egui::CornerRadius::ZERO;
    v.window_stroke = egui::Stroke::new(2.0_f32, BORDER());
    v.window_shadow = egui::epaint::Shadow { offset: [0, 3], blur: 10, spread: 0, color: Color32::from_black_alpha(140) };
    v.popup_shadow = egui::epaint::Shadow { offset: [0, 2], blur: 8, spread: 0, color: Color32::from_black_alpha(120) };
    v.selection.bg_fill = pal().blue_dim;
    v.selection.stroke = egui::Stroke::new(1.0_f32, CREAM());
    v.hyperlink_color = BLUE();
    v.text_cursor.stroke = egui::Stroke::new(1.5_f32, ACCENT());
    let r = egui::CornerRadius::ZERO;
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.noninteractive, &mut v.widgets.open] {
        w.corner_radius = r;
    }
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(2.0_f32, BORDER());
    v.widgets.noninteractive.bg_fill = PANEL();
    v.widgets.inactive.bg_fill = CARD();
    v.widgets.inactive.weak_bg_fill = CARD();
    v.widgets.inactive.bg_stroke = egui::Stroke::new(2.0_f32, BORDER());
    v.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, TEXT());
    v.widgets.hovered.bg_fill = CARD_HOVER();
    v.widgets.hovered.weak_bg_fill = CARD_HOVER();
    v.widgets.hovered.bg_stroke = egui::Stroke::new(2.0_f32, mix(BORDER(), CREAM(), 0.3));
    v.widgets.hovered.fg_stroke = egui::Stroke::new(1.5_f32, CREAM());
    v.widgets.active.bg_fill = pal().sel;
    v.widgets.active.weak_bg_fill = pal().sel;
    v.widgets.open.bg_fill = CARD_HOVER();
    v.widgets.open.weak_bg_fill = CARD_HOVER();
    for w in [&mut st.visuals.widgets.hovered, &mut st.visuals.widgets.active, &mut st.visuals.widgets.open] {
        w.expansion = 0.0; // buttons must not grow on hover/click
    }
    ctx.set_style(st);
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(CARD())
        .corner_radius(egui::CornerRadius::ZERO)
        .inner_margin(egui::Margin { left: 9, right: 4, top: 3, bottom: 3 })
}

pub fn panel_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(PANEL())
        .corner_radius(egui::CornerRadius::ZERO)
        .inner_margin(egui::Margin::same(5))
}

pub fn run_color(s: RunStatus) -> Color32 {
    match s {
        RunStatus::Starting => GREEN(),
        RunStatus::Running => GREEN(),
        RunStatus::WaitingForUser => AMBER(),
        RunStatus::Exited => GRAY(),
        RunStatus::Failed => RED(),
        RunStatus::Interrupted => RED(),
        RunStatus::Unknown => RED(),
    }
}

pub fn run_label(s: RunStatus) -> &'static str {
    match s {
        RunStatus::Starting => "starting",
        RunStatus::Running => "working",
        RunStatus::WaitingForUser => "idle",
        RunStatus::Exited => "exited",
        RunStatus::Failed => "failed",
        RunStatus::Interrupted => "interrupted",
        RunStatus::Unknown => "state unknown",
    }
}

pub fn task_color(s: TaskStatus) -> Color32 {
    match s {
        TaskStatus::Backlog => MUTED(),
        TaskStatus::Ready => GRAY(),
        TaskStatus::InProgress => GREEN(),
        TaskStatus::Review => PURPLE(),
        TaskStatus::Done => GREEN(),
        TaskStatus::Blocked => RED(),
    }
}

pub fn report_color(r: ReportState) -> Color32 {
    match r {
        ReportState::None => MUTED(),
        ReportState::Pending => GRAY(),
        ReportState::FinalReceived => GREEN(),
        ReportState::Missing => RED(),
        ReportState::Rejected => RED(),
    }
}

/// Small tinted pill.
pub fn chip(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    // Keep contrast independent of the card, selection or banner behind the chip.
    let fill = mix(BG(), color, 0.08);
    let ink = mix(color, CREAM(), 0.25);
    // Allocate the whole badge as one widget. A nested Frame wraps words in
    // the sliver at the end of the row instead of moving to the next line.
    let width = if ui.layout().main_wrap { ui.max_rect().width() } else { ui.available_width() };
    let galley = ui.painter().layout(text.to_owned(), egui::FontId::proportional(12.0), ink, (width - 8.0).max(1.0));
    let (rect, response) = ui.allocate_exact_size(galley.size() + egui::vec2(8.0, 0.0), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, ui.is_enabled(), text));
    ui.painter().rect_filled(rect, 0.0, fill);
    ui.painter().galley(rect.min + egui::vec2(4.0, 0.0), galley, ink);
    response
}

pub fn dim(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).color(MUTED()).size(12.5)
}

pub fn mono(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).monospace().color(MUTED()).size(12.0)
}

pub fn hint_for(kind: &str) -> &'static str {
    match kind {
        "conflict" => "If it says \"not ready yet\": fill in the missing parts via Edit (or discuss it with the orchestrator). Otherwise reload (R) and retry.",
        "approval_required" => "This needs an explicit decision from you in the matching dialog.",
        "invalid" => "Correct the input and try again.",
        "not_found" => "The item no longer exists; reload the board (R).",
        "environment" => "Check Settings -> environment checks for the missing component.",
        "database" => "The database is busy or damaged; retry, or restore from a backup (Settings).",
        _ => "See the history of the task for details.",
    }
}

// ------------------------------------------------------------------ components

pub fn primary(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).strong().color(BG())).fill(ACCENT()).stroke(egui::Stroke::NONE).corner_radius(egui::CornerRadius::ZERO))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn ghost(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(TEXT())).fill(Color32::TRANSPARENT).stroke(egui::Stroke::new(2.0_f32, BORDER())).corner_radius(egui::CornerRadius::ZERO))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Header button without any border: `fill` is its background (a brighter one marks the main entry).
pub fn flat_btn(ui: &mut egui::Ui, text: &str, fill: Color32) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(TEXT())).fill(fill).stroke(egui::Stroke::NONE).corner_radius(egui::CornerRadius::ZERO))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Fill of the board header's "Orchestrator" button: brighter than cards and panels (the selected-card tone).
pub fn highlight_fill() -> Color32 { mix(CARD_HOVER(), TEXT(), 0.14) }

/// Compact text button for dense places (cards, rows).
pub fn link_btn(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).size(13.0).color(GRAY())).fill(Color32::TRANSPARENT).stroke(egui::Stroke::NONE).small())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn danger(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(RichText::new(text).color(RED())).fill(Color32::TRANSPARENT).stroke(egui::Stroke::new(1.0_f32, mix(RED(), BG(), 0.55))).corner_radius(egui::CornerRadius::ZERO))
}

pub fn page_header(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.label(RichText::new(title).size(26.0).family(bold_family()).color(CREAM()));
    if !subtitle.is_empty() {
        ui.label(RichText::new(subtitle).color(MUTED()));
    }
}

pub fn caption(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(text.to_uppercase()).size(12.0).family(bold_family()).color(MUTED()));
    ui.add_space(1.0);
}

pub fn dot(ui: &mut egui::Ui, color: Color32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(7.0, 12.0), egui::Sense::hover());
    ui.painter().rect_filled(egui::Rect::from_center_size(r.center(), egui::vec2(5.0, 5.0)), egui::CornerRadius::ZERO, color);
}

/// Flat colored strip flush with the left edge of a frame, full height. The only status marker.
pub fn accent_bar(ui: &egui::Ui, rect: egui::Rect, color: Color32) {
    let bar = egui::Rect::from_min_max(rect.min, egui::pos2(rect.min.x + 4.0, rect.max.y));
    ui.painter().rect_filled(bar, egui::CornerRadius::ZERO, color);
}

pub fn stat(ui: &mut egui::Ui, value: usize, label: &str, color: Color32) {
    ui.horizontal(|ui| no_select(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        ui.label(RichText::new(value.to_string()).size(24.0).family(bold_family()).color(if value == 0 { MUTED() } else { color }));
        ui.label(RichText::new(label).size(11.5).color(MUTED()));
    }));
}

pub fn tab(ui: &mut egui::Ui, text: &str, active: bool) -> egui::Response {
    let col = if active { CREAM() } else { MUTED() };
    let size = if ui.ctx().screen_rect().width() < 460.0 { 13.0 } else { 14.5 };
    let r = ui.add(egui::Label::new(RichText::new(text).size(size).color(col)).extend().sense(egui::Sense::click()));
    let y = r.rect.max.y + 3.0;
    if active {
        ui.painter().line_segment([egui::pos2(r.rect.min.x, y), egui::pos2(r.rect.max.x, y)], egui::Stroke::new(2.0_f32, ACCENT()));
    } else if r.hovered() {
        ui.painter().line_segment([egui::pos2(r.rect.min.x, y), egui::pos2(r.rect.max.x, y)], egui::Stroke::new(1.0_f32, BORDER()));
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Slightly lighter card fill for idle queue lanes (Ideas, Ready): no bar, no border.
pub fn CARD_QUEUE() -> Color32 { mix(CARD(), CARD_HOVER(), 0.7) }

/// Banner row with colored left bar (attention items).
pub fn banner<R>(ui: &mut egui::Ui, color: Color32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let fill = mix(PANEL(), color, 0.07);
    let inner = egui::Frame::new()
        .fill(fill)
        .corner_radius(egui::CornerRadius::ZERO)
        .inner_margin(egui::Margin { left: 10, right: 5, top: 2, bottom: 2 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(add).inner
        });
    accent_bar(ui, inner.response.rect, color);
    inner.inner
}

/// Brand mark only (narrow layouts).
pub fn brand_mark(ui: &mut egui::Ui) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::hover());
    ui.painter().rect_filled(r, egui::CornerRadius::ZERO, ACCENT());
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "ab", egui::FontId::new(14.0, bold_family()), BG());
}

/// Real content (titles, descriptions, reports, ids, paths): selectable and copyable.
/// Plain UI chrome is non-selectable globally (`selectable_labels = false`), so it never shows an I-beam.
pub fn copyable(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.add(egui::Label::new(text).selectable(true))
}

/// Run `add` with non-selectable labels (UI chrome: tabs, chips, card meta). No I-beam cursor there.
pub fn no_select<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.style_mut().interaction.selectable_labels = false;
        add(ui)
    })
    .inner
}
