use agentboard_core::model::{RunStatus, TaskStatus};
use agentboard_core::overview::ReportState;
use eframe::egui::{self, Color32, RichText};

pub const RED: Color32 = Color32::from_rgb(251, 73, 52);
pub const AMBER: Color32 = Color32::from_rgb(250, 189, 47);
pub const GREEN: Color32 = Color32::from_rgb(184, 187, 38);
pub const BLUE: Color32 = Color32::from_rgb(131, 165, 152);
pub const GRAY: Color32 = Color32::from_rgb(168, 153, 132);
pub const PURPLE: Color32 = Color32::from_rgb(211, 134, 155);
pub const BG: Color32 = Color32::from_rgb(29, 32, 33);
pub const PANEL: Color32 = Color32::from_rgb(40, 40, 40);
pub const LANE: Color32 = Color32::from_rgb(35, 36, 36);
pub const CARD: Color32 = Color32::from_rgb(50, 48, 47);
pub const CARD_HOVER: Color32 = Color32::from_rgb(60, 56, 54);
pub const BORDER: Color32 = Color32::from_rgb(80, 73, 69);
pub const TEXT: Color32 = Color32::from_rgb(235, 219, 178);

/// Global look: palette, type scale, spacing, rounding.
pub fn apply(ctx: &egui::Context) {
    use egui::{FontId, TextStyle};
    let mut st = (*ctx.style()).clone();
    st.text_styles = [
        (TextStyle::Heading, FontId::proportional(21.0)),
        (TextStyle::Body, FontId::proportional(14.0)),
        (TextStyle::Button, FontId::proportional(13.5)),
        (TextStyle::Small, FontId::proportional(11.5)),
        (TextStyle::Monospace, FontId::monospace(12.5)),
    ]
    .into();
    st.spacing.item_spacing = egui::vec2(8.0, 7.0);
    st.spacing.button_padding = egui::vec2(10.0, 5.0);
    st.spacing.interact_size.y = 26.0;
    let v = &mut st.visuals;
    v.dark_mode = true;
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = Color32::from_rgb(29, 32, 33);
    v.faint_bg_color = PANEL;
    v.override_text_color = Some(TEXT);
    v.window_corner_radius = egui::CornerRadius::same(12);
    v.window_stroke = egui::Stroke::new(1.0_f32, BORDER);
    v.selection.bg_fill = Color32::from_rgb(69, 133, 136);
    v.hyperlink_color = BLUE;
    let r = egui::CornerRadius::same(7);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.noninteractive] {
        w.corner_radius = r;
    }
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, BORDER);
    v.widgets.inactive.bg_fill = Color32::from_rgb(60, 56, 54);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(60, 56, 54);
    v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, Color32::from_rgb(102, 92, 84));
    v.widgets.hovered.bg_fill = Color32::from_rgb(80, 73, 69);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(80, 73, 69);
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, BLUE);
    v.widgets.active.bg_fill = Color32::from_rgb(69, 133, 136);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(69, 133, 136);
    ctx.set_style(st);
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(CARD)
        .stroke(egui::Stroke::new(1.0_f32, BORDER))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::same(11))
}

pub fn panel_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(egui::Stroke::new(1.0_f32, BORDER))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::same(12))
}

pub fn run_color(s: RunStatus) -> Color32 {
    match s {
        RunStatus::Starting => BLUE,
        RunStatus::Running => GREEN,
        RunStatus::WaitingForUser => AMBER,
        RunStatus::Exited => GRAY,
        RunStatus::Failed => RED,
        RunStatus::Interrupted => RED,
        RunStatus::Unknown => PURPLE,
    }
}

pub fn run_label(s: RunStatus) -> &'static str {
    match s {
        RunStatus::Starting => "starting",
        RunStatus::Running => "running",
        RunStatus::WaitingForUser => "waiting for you",
        RunStatus::Exited => "exited",
        RunStatus::Failed => "FAILED",
        RunStatus::Interrupted => "INTERRUPTED",
        RunStatus::Unknown => "UNKNOWN",
    }
}

pub fn task_color(s: TaskStatus) -> Color32 {
    match s {
        TaskStatus::Backlog => GRAY,
        TaskStatus::Ready => BLUE,
        TaskStatus::InProgress => AMBER,
        TaskStatus::Review => PURPLE,
        TaskStatus::Done => GREEN,
        TaskStatus::Blocked => RED,
    }
}

pub fn report_color(r: ReportState) -> Color32 {
    match r {
        ReportState::None => GRAY,
        ReportState::Pending => GRAY,
        ReportState::FinalReceived => GREEN,
        ReportState::Missing => RED,
        ReportState::Rejected => RED,
    }
}

/// Small colored "pill" label.
pub fn chip(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    let fill = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 38);
    egui::Frame::new()
        .fill(fill)
        .corner_radius(egui::CornerRadius::same(20))
        .inner_margin(egui::Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().strong().color(color));
        })
        .response
}

pub fn dim(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).color(GRAY).small()
}

pub fn hint_for(kind: &str) -> &'static str {
    match kind {
        "conflict" => "Reload the board (R) and retry; the state may have changed meanwhile or another run is active.",
        "approval_required" => "This needs an explicit decision from you in the matching dialog.",
        "invalid" => "Correct the input and try again.",
        "not_found" => "The item no longer exists; reload the board (R).",
        "environment" => "Check Settings -> environment checks for the missing component.",
        "database" => "The database is busy or damaged; retry, or restore from a backup (Settings).",
        _ => "See the history of the task for details.",
    }
}
