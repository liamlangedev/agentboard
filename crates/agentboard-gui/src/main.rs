//! AgentBoard GUI (egui). Reads and writes the same database as the CLI, using
//! the same core rules.

mod app;
mod dialogs;
mod state;
mod taskview;
mod theme;
mod views;

use app::*;
use eframe::egui;

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let frame_t0 = std::time::Instant::now();
        self.update_inner(ctx);
        if std::env::var_os("AGENTBOARD_GUI_STATS").is_some() && frame_t0.elapsed().as_millis() > 3 {
            eprintln!("slow frame: {:?}", frame_t0.elapsed());
        }
    }
}

impl App {
    fn update_inner(&mut self, ctx: &egui::Context) {
        if std::env::var_os("AGENTBOARD_GUI_STATS").is_some() {
            let (ev, mv) = ctx.input(|i| (i.events.iter().map(|e| format!("{:?}", e).chars().take(28).collect::<String>()).collect::<Vec<_>>(), i.pointer.is_moving()));
            let causes: Vec<String> = ctx.repaint_causes().iter().map(|c| c.to_string().rsplit('/').next().unwrap_or("").to_string()).collect();
            eprintln!("{} frame events={:?} moving={mv} causes={:?}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() % 100000).unwrap_or(0), ev, causes);
        }
        self.screenshot_hook(ctx);
        self.tick(ctx);
        self.keyboard(ctx);

        egui::TopBottomPanel::top("top")
            .frame(egui::Frame::new().fill(theme::PANEL()).inner_margin(egui::Margin { left: 8, right: 8, top: 4, bottom: 3 }).stroke(egui::Stroke::NONE))
            .show(ctx, |ui| {
                self.top_bar(ui);
            });

        // toast / error banner
        let mut dismiss = false;
        if let Some(t) = &self.toast {
            egui::TopBottomPanel::bottom("toast")
                .frame(egui::Frame::new().fill(theme::BG()).inner_margin(egui::Margin { left: 8, right: 8, top: 3, bottom: 5 }))
                .show(ctx, |ui| {
                    let col = if t.error { theme::RED() } else { theme::GREEN() };
                    theme::banner(ui, col, |ui| {
                        ui.label(egui::RichText::new(theme::it(if t.error { theme::I_WARN } else { theme::I_CHECK }, if t.error { "Error" } else { "Done" })).color(col).strong());
                        ui.label(&t.text);
                        if theme::link_btn(ui, "Dismiss").clicked() {
                            dismiss = true;
                        }
                    });
                });
        }
        if dismiss {
            self.toast = None;
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG()).inner_margin(egui::Margin { left: 8, right: 8, top: 5, bottom: 5 }))
            .show(ctx, |ui| match self.view {
            View::Projects => self.view_projects(ui),
            View::Board => self.view_board(ui),
            View::Task => self.view_task(ui),
            View::Agents => self.view_agents(ui),
            View::Settings => self.view_settings(ui),
        });

        self.show_dialog(ctx);

        let acts = std::mem::take(&mut self.acts);
        for a in acts {
            self.apply(a);
        }
    }
}

impl App {
    /// Developer/test aid: `AGENTBOARD_GUI_SHOT=/path.png` makes the app render itself into a PNG
    /// (only this window is captured) and exit. `AGENTBOARD_GUI_VIEW=projects|board:<id>|overview:<id>|agents|settings|task:<id>`
    /// selects what is shown first.
    fn screenshot_hook(&mut self, ctx: &egui::Context) {
        let shot_path = std::env::var("AGENTBOARD_GUI_SHOT").ok();
        let frames = ctx.cumulative_pass_nr();
        if frames == 3 {
            if let Ok(v) = std::env::var("AGENTBOARD_GUI_VIEW") {
                match v.as_str() {
                    "agents" => self.acts.push(Action::Go(View::Agents)),
                    "settings" => self.acts.push(Action::Go(View::Settings)),
                    "projects" => {}
                    s if s.starts_with("task:") => self.acts.push(Action::OpenTask(s[5..].to_string())),
                    s if s.starts_with("board:") => self.acts.push(Action::OpenProject(s[6..].to_string())),
                    s if s.starts_with("overview:") => {
                        self.proj_tab = 1;
                        self.acts.push(Action::OpenProject(s[9..].to_string()));
                    }
                    _ => {}
                }
            }
        }
        if frames == 6 {
            // Test aid: AGENTBOARD_GUI_SCRIPT="move <task> <status>; newtask <project> <title...>"
            // runs actions through the same code paths as the buttons/dialogs.
            if let Ok(script) = std::env::var("AGENTBOARD_GUI_SCRIPT") {
                for cmd in script.split(';').map(|c| c.trim()).filter(|c| !c.is_empty()) {
                    let parts: Vec<&str> = cmd.splitn(3, ' ').collect();
                    match parts.as_slice() {
                        ["move", id, st] => {
                            if let Ok(to) = agentboard_core::model::TaskStatus::parse(st) {
                                self.card_move(id, to);
                            }
                        }
                        ["newtask", p, title] => {
                            let d = Dialog::NewTask { project: p.to_string(), f: TaskForm { title: title.to_string(), ..Default::default() } };
                            self.commit_dialog(d);
                        }
                        ["page", lane, n] => {
                            if let (Ok(st), Ok(n)) = (agentboard_core::model::TaskStatus::parse(lane), n.parse::<usize>()) {
                                self.lane_page.insert(st.as_str(), n);
                            }
                        }
                        ["help"] => self.dialog = Some(Dialog::Help),
                        ["start", id] => self.acts.push(Action::PrepareStart { task_id: id.to_string(), request: None }),
                        ["newtaskdialog", p] => self.dialog = Some(Dialog::NewTask { project: p.to_string(), f: TaskForm::default() }),
                        _ => eprintln!("unknown script command: {cmd}"),
                    }
                }
            }
        }
        let Some(path) = shot_path else { return };
        if frames == 25 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        let shot = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        if let Some(img) = shot {
            let (w, h) = (img.width() as u32, img.height() as u32);
            let rgba: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
            if let Some(buf) = image::RgbaImage::from_raw(w, h, rgba) {
                let _ = buf.save(&path);
            }
            std::process::exit(0);
        }
        ctx.request_repaint();
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() || self.dialog.is_some() {
            return;
        }
        let pressed = |k: egui::Key| ctx.input(|i| i.key_pressed(k) && !i.modifiers.any());
        if pressed(egui::Key::Num1) {
            self.acts.push(Action::Go(View::Projects));
        }
        if pressed(egui::Key::Num2) {
            self.acts.push(Action::Go(if self.project_id.is_some() { View::Board } else { View::Projects }));
        }
        if pressed(egui::Key::Num3) {
            self.acts.push(Action::Go(View::Agents));
        }
        if pressed(egui::Key::Num4) {
            self.acts.push(Action::Go(View::Settings));
        }
        if pressed(egui::Key::R) {
            self.acts.push(Action::Refresh);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Questionmark)) {
            self.dialog = Some(Dialog::Help);
        }
        if pressed(egui::Key::Escape) && self.view == View::Task {
            self.acts.push(Action::Go(View::Board));
        }
        if pressed(egui::Key::N) {
            match (self.view, &self.project_id) {
                (View::Projects, _) | (_, None) => {
                    self.dialog = Some(Dialog::NewProject { name: String::new(), desc: String::new(), goal: String::new() });
                }
                (View::Board, Some(p)) => {
                    self.dialog = Some(Dialog::NewTask { project: p.clone(), f: TaskForm::default() });
                }
                _ => {}
            }
        }
    }
}

fn main() -> eframe::Result<()> {
    let board = match agentboard_core::Board::open_default() {
        Ok(b) => b,
        Err(e) => {
            eprintln!("agentboard-gui: cannot open the board: {e}");
            std::process::exit(e.exit_code());
        }
    };
    if let Err(e) = board.install_assets() {
        eprintln!("agentboard-gui: warning: cannot install assets: {e}");
    }
    let size = std::env::var("AGENTBOARD_GUI_SIZE")
        .ok()
        .and_then(|s| s.split_once('x').and_then(|(w, h)| Some([w.parse::<f32>().ok()?, h.parse::<f32>().ok()?])))
        .unwrap_or([1360.0, 820.0]);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("agentboard")
            .with_title("AgentBoard")
            .with_inner_size(size)
            .with_min_inner_size([380.0, 420.0]),
        ..Default::default()
    };
    eframe::run_native("AgentBoard", options, Box::new(|cc| Ok(Box::new(App::new(cc, board)))))
}
