//! Headless GUI tests: the real app is rendered on an egui context without a window,
//! and the dialogs' primary button is clicked with simulated pointer events. This
//! exercises the same code path as a mouse click (dialog -> confirm -> core).
use crate::app::*;
use agentboard_core::board::{MoveOpts, NewTask};
use agentboard_core::model::*;
use agentboard_core::runs::StartOpts;
use agentboard_core::{Board, Config};
use eframe::egui;

struct Gui {
    app: App,
    /// A second connection, standing in for "something else changed the board".
    other: Board,
    ctx: egui::Context,
    time: f64,
    height: f32,
    _dir: tempfile::TempDir,
}

fn user() -> Actor {
    Actor::user("test")
}
fn planner() -> Actor {
    Actor { kind: "hermes".into(), via: "cli".into() }
}

impl Gui {
    fn new() -> Gui {
        Gui::with_config(|_, _| {})
    }

    /// `tweak` may adjust the configuration of both connections (called with the scratch dir).
    fn with_config(tweak: impl Fn(&mut Config, &std::path::Path)) -> Gui {
        let dir = tempfile::tempdir().unwrap();
        let open = || {
            let mut cfg = Config::default();
            cfg.paths.data_dir = Some(dir.path().join("data"));
            cfg.tmux.socket = format!("ab-guitest-{}", std::process::id());
            // Nothing here may launch a real agent: a start attempt ends in a failed run record.
            cfg.pi.agent_dir = dir.path().join("no-agent");
            cfg.pi.release_dir = Some(dir.path().join("no-release"));
            cfg.tmux.binary = dir.path().join("no-tmux").display().to_string();
            tweak(&mut cfg, dir.path());
            Board::open(cfg).unwrap()
        };
        let ctx = egui::Context::default();
        let app = App::with_ctx(ctx.clone(), open());
        Gui { app, other: open(), ctx, time: 0.0, height: 900.0, _dir: dir }
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, self.height))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let ctx = self.ctx.clone();
        let _ = ctx.run(input, |ctx| self.app.update_inner(ctx));
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.frame(vec![]);
        }
    }

    /// Position and enabled state of the open dialog's primary button, as drawn now.
    fn ok_button(&mut self) -> Option<(egui::Rect, bool)> {
        let id = egui::Id::new("dialog_ok");
        self.ctx.data_mut(|d| d.remove::<(egui::Rect, bool)>(id));
        self.settle();
        self.ctx.data(|d| d.get_temp::<(egui::Rect, bool)>(id))
    }

    fn click_ok(&mut self) {
        let (rect, enabled) = self.ok_button().expect("no dialog with a primary button is open");
        assert!(enabled, "the primary button is disabled");
        let pos = rect.center();
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(vec![egui::Event::PointerMoved(pos)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.settle();
    }

    /// Click the segment of the start dialog's agent selector that is labelled `harness` ("pi" | "omp").
    fn click_harness(&mut self, harness: &str) {
        let id = egui::Id::new(("harness_choice", harness.to_string()));
        self.settle();
        let rect = self.ctx.data(|d| d.get_temp::<egui::Rect>(id)).unwrap_or_else(|| panic!("the start dialog shows no agent selector entry '{harness}'"));
        let pos = rect.center();
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(vec![egui::Event::PointerMoved(pos)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.settle();
    }

    /// Click the widget whose rectangle the view stored under `id` this frame (test hook, see views.rs).
    fn click_stored(&mut self, id: egui::Id) {
        self.settle();
        let rect = self.ctx.data(|d| d.get_temp::<egui::Rect>(id)).unwrap_or_else(|| panic!("nothing is drawn under {id:?}"));
        let pos = rect.center();
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        self.frame(vec![egui::Event::PointerMoved(pos)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
        self.settle();
    }

    fn escape(&mut self) {
        self.frame(vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
        self.settle();
    }

    fn confirm_lines(&self) -> Vec<String> {
        match &self.app.dialog {
            Some(Dialog::Confirm { preview, .. }) => preview.summary(),
            _ => panic!("expected the confirmation dialog, toast: {:?}", self.app.toast.as_ref().map(|t| t.text.clone())),
        }
    }

    fn error(&self) -> Option<String> {
        self.app.toast.as_ref().filter(|t| t.error).map(|t| t.text.clone())
    }

    fn task(&self, project: &str, title: &str) -> Task {
        self.other.create_task(&user(), &NewTask { project_id: project.into(), title: title.into(), description: "do it".into(), acceptance_criteria: "it works".into(), ..Default::default() }).unwrap()
    }
}

#[test]
fn deciding_takes_a_second_click_and_escape_cancels() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let d = g.other.add_decision(&planner(), &p.id, None, "Which sensor?", "", None, None).unwrap();
    let dialog = Dialog::Decide { id: d.id.clone(), title: d.title.clone(), outcome: "IMU".into() };

    g.app.dialog = Some(dialog.clone());
    g.click_ok();
    let lines = g.confirm_lines();
    assert!(lines.iter().any(|l| l.contains("Which sensor?")) && lines.iter().any(|l| l.contains("IMU")), "{lines:?}");
    assert!(lines.len() <= 6, "confirmation should be short: {lines:?}");
    assert_eq!(g.other.get_decision(&d.id).unwrap().status, DecisionStatus::Open, "first click must not decide");

    g.escape();
    assert!(g.app.dialog.is_none());
    assert_eq!(g.other.get_decision(&d.id).unwrap().status, DecisionStatus::Open, "cancel must not decide");

    g.app.dialog = Some(dialog);
    g.click_ok();
    g.click_ok();
    assert_eq!(g.error(), None);
    let after = g.other.get_decision(&d.id).unwrap();
    assert_eq!((after.status, after.outcome.as_str()), (DecisionStatus::Decided, "IMU"));
}

#[test]
fn a_changed_board_refuses_the_confirmation() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let d = g.other.add_decision(&planner(), &p.id, None, "Which sensor?", "", None, None).unwrap();
    g.app.dialog = Some(Dialog::Decide { id: d.id.clone(), title: d.title.clone(), outcome: "IMU".into() });
    g.click_ok();
    g.confirm_lines();
    let c = g.other.confirmation_preview("decision.supersede", &d.id, serde_json::json!({"note": "obsolete"})).unwrap().confirm_gui();
    g.other.supersede_decision(&user(), &d.id, "obsolete", Some(c)).unwrap();
    g.click_ok();
    assert!(g.error().is_some(), "a stale confirmation must show an error");
    assert_eq!(g.other.get_decision(&d.id).unwrap().status, DecisionStatus::Superseded);
}

#[test]
fn approving_done_is_one_click_on_the_dialog_that_shows_the_issues() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "Tune the filter");
    for s in [TaskStatus::Ready, TaskStatus::InProgress] {
        g.other.move_task(&user(), &t.id, s, &MoveOpts::default(), None).unwrap();
    }
    let opts = MoveOpts { force: true, reason: Some("no agent run".into()), expected_version: None };
    let c = g.other.confirmation_preview("task.move", &t.id, serde_json::json!({"to": "review", "reason": opts.reason, "force": true, "expected_version": null})).unwrap().confirm_gui();
    g.other.move_task(&user(), &t.id, TaskStatus::Review, &opts, Some(c)).unwrap();
    let issues = g.other.evidence_issues(&g.other.get_task(&t.id).unwrap()).unwrap();
    assert!(!issues.is_empty(), "a task without a final report must have evidence issues");

    let (_, _, shown, stamp) = g.app.approval_view(&t.id, None).unwrap();
    assert!(shown.iter().any(|l| l.starts_with("UNBOUND")), "{shown:?}");
    // Not acknowledging the issues: the click does nothing and consumes nothing.
    g.app.dialog = Some(Dialog::Approve { task_id: t.id.clone(), note: String::new(), ack: false, issues: issues.clone(), integration: None, final_id: None, shown: shown.clone(), stamp: stamp.clone() });
    let (_, enabled) = g.ok_button().unwrap();
    assert!(!enabled, "completion must stay disabled until the issues are acknowledged");
    assert_eq!(g.other.get_task(&t.id).unwrap().status, TaskStatus::Review);

    // A dialog showing outdated issues is refused, then the user must look again.
    g.app.dialog = Some(Dialog::Approve { task_id: t.id.clone(), note: String::new(), ack: true, issues: vec!["something else".into()], integration: None, final_id: None, shown: shown.clone(), stamp: agentboard_core::binding::ReviewStamp { issues: vec!["something else".into()], ..stamp.clone() } });
    g.click_ok();
    assert!(g.error().is_some());
    assert_eq!(g.other.get_task(&t.id).unwrap().status, TaskStatus::Review);

    g.app.dialog = Some(Dialog::Approve { task_id: t.id.clone(), note: String::new(), ack: true, issues, integration: None, final_id: None, shown, stamp });
    g.click_ok();
    assert_eq!(g.error(), None);
    assert!(g.app.dialog.is_none());
    assert_eq!(g.other.get_task(&t.id).unwrap().status, TaskStatus::Done);
}

#[test]
fn stopping_a_run_asks_once_and_survives_agent_activity() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "T");
    g.other.conn.execute(&format!("INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at) VALUES ('r-aaaaaaaaa1','{}','{}','unknown',1,'ab-x','/tmp','test','2026-01-01T00:00:00.000Z')", t.id, p.id), []).unwrap();
    g.app.apply(Action::StopRun("r-aaaaaaaaa1".into()));
    let lines = g.confirm_lines();
    assert!(lines.iter().any(|l| l.contains("Stop run") && l.contains("r-aaaaaaaaa1")), "{lines:?}");
    // The agent keeps reporting while the dialog is open.
    g.other.conn.execute("UPDATE runs SET activity='working', activity_at='2026-01-01T00:00:09.000Z', last_event_at='2026-01-01T00:00:09.000Z', events_offset=99 WHERE id='r-aaaaaaaaa1'", []).unwrap();
    g.click_ok();
    // The run is a fixture without a real process, so core refuses to signal it. What
    // matters here: the confirmation itself was accepted, not rejected as stale.
    let e = g.error().unwrap_or_default();
    assert!(e.is_empty() || e.contains("cannot verify the runner process"), "{e}");
    assert!(!e.contains("stale") && !e.contains("confirmation"), "{e}");
    assert!(g.app.dialog.is_none());
}

#[test]
fn the_start_button_confirms_exactly_what_the_dialog_shows() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "T");
    g.other.move_task(&user(), &t.id, TaskStatus::Ready, &MoveOpts::default(), None).unwrap();
    g.app.apply(Action::QuickStart(t.id.clone()));
    assert!(matches!(g.app.dialog, Some(Dialog::StartRun { .. })), "quick start must open the start dialog, not start");
    assert!(g.other.list_runs_for_task(&t.id).unwrap().is_empty(), "opening the dialog must not start anything");

    // The board changes while the dialog is open (a new unfinished dependency shows up in
    // the preview): the click is refused as outdated and nothing starts.
    let dep = g.task(&p.id, "Dependency");
    g.other.add_dependency(&user(), &t.id, &dep.id).unwrap();
    g.settle();
    g.click_ok();
    let e = g.error().unwrap_or_default();
    assert!(e.contains("preview changed"), "expected the outdated-preview refusal, got: {e}");
    assert!(g.other.list_runs_for_task(&t.id).unwrap().is_empty(), "an outdated dialog must not start anything");
    assert!(matches!(g.app.dialog, Some(Dialog::StartRun { .. })), "the dialog stays open, refreshed");

    // Now the dialog shows the current state: the same click is the confirmation.
    g.click_ok();
    let runs = g.other.list_runs_for_task(&t.id).unwrap();
    assert_eq!(runs.len(), 1, "{:?}", runs.iter().map(|r| &r.status).collect::<Vec<_>>());
    // No Pi release and no tmux in this test: the attempt must fail closed, not launch.
    assert_eq!(runs[0].status, RunStatus::Failed);
    assert!(runs[0].status_note.contains("fail-closed") || runs[0].status_note.contains("start failed"), "{}", runs[0].status_note);
    let e = g.error().unwrap_or_default();
    assert!(!e.contains("needs human confirmation"), "the click must supply the confirmation: {e}");
}

/// A stand-in that answers like omp for the checks of a start (`--version`, `--help`, `config list`,
/// `token`); nothing here ever runs an agent: tmux does not exist in this test, so a start ends as a
/// failed run record.
fn write_standin_omp(path: &std::path::Path) {
    use agentboard_core::omp;
    let flags: String = omp::REQUIRED_FLAGS.iter().map(|f| format!("      {f}=<value>\n")).collect();
    let mut m = serde_json::Map::new();
    for (k, v) in omp::required_settings() {
        m.insert(k.to_string(), serde_json::json!({"value": v}));
    }
    let body = format!(
        "#!/bin/sh\ncase \"$1\" in\n--version) echo 'omp/19.4.11'; exit 0;;\n--help) cat <<'EOT'\n{flags}EOT\nexit 0;;\nconfig) cat <<'EOT'\n{}\nEOT\nexit 0;;\ntoken) echo 'standin-token-0123456789abcdef'; exit 0;;\nesac\nexit 1\n",
        serde_json::Value::Object(m)
    );
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

#[test]
fn the_start_dialog_offers_the_agent_and_the_confirmation_shows_the_harness_and_the_program() {
    let mut g = Gui::with_config(|cfg, dir| {
        write_standin_omp(&dir.join("bin/omp"));
        cfg.omp.binary = Some(dir.join("bin/omp"));
        cfg.omp.model = Some("stand/model".into());
        cfg.omp.credential_provider = Some("standin".into());
        cfg.omp.credential_env = Some("STANDIN_TOKEN".into());
    });
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "T");
    g.other.move_task(&user(), &t.id, TaskStatus::Ready, &MoveOpts::default(), None).unwrap();

    g.app.apply(Action::QuickStart(t.id.clone()));
    let shown = |g: &Gui| match &g.app.dialog {
        Some(Dialog::StartRun { preview: Ok(p), opts, .. }) => (p.harness, opts.harness, p.binary.clone()),
        other => panic!("expected the start dialog with a preview, got {}", if other.is_some() { "another dialog" } else { "nothing" }),
    };
    // Untouched, the configured default applies (Pi) and no explicit choice is stored.
    let (h, explicit, binary) = shown(&g);
    assert_eq!((h, explicit), (Harness::Pi, None));
    assert!(binary.is_none());

    // Choosing omp in the dialog re-previews with omp: the program identity is now part of what is shown.
    g.click_harness("omp");
    let (h, explicit, binary) = shown(&g);
    assert_eq!((h, explicit), (Harness::Omp, Some(Harness::Omp)));
    let binary = binary.expect("the omp preview names the exact program");
    assert_eq!(binary.version, "omp/19.4.11");
    assert_eq!(binary.sha256.len(), 64);
    let Some(Dialog::StartRun { preview: Ok(pv), .. }) = &g.app.dialog else { unreachable!() };
    assert!(pv.blockers.is_empty(), "{:?}", pv.blockers);
    assert_eq!(pv.model.as_deref(), Some("stand/model"));

    // The confirmation of that start (what the terminal prompt and the GUI show) carries the same facts.
    let opts = StartOpts { harness: Some(Harness::Omp), ..Default::default() };
    let lines = g.other.confirmation_preview("run.start", &t.id, serde_json::json!({"opts": opts, "request_id": null})).unwrap().summary();
    let sha = &binary.sha256[..16];
    assert!(lines.iter().any(|l| l.starts_with("Agent: omp omp/19.4.11") && l.contains(sha)), "{lines:?}");
    assert!(lines.iter().any(|l| l.starts_with("Program: ") && l.contains("bin/omp")), "{lines:?}");
    assert!(lines.iter().any(|l| l.starts_with("Login: standin token")), "{lines:?}");
    assert!(lines.iter().any(|l| l.starts_with("Devices: ")), "{lines:?}");
    // ... and a Pi start is told apart from it
    let pi_lines = g.other.confirmation_preview("run.start", &t.id, serde_json::json!({"opts": StartOpts::default(), "request_id": null})).unwrap().summary();
    assert!(pi_lines.iter().any(|l| l == "Agent: pi"), "{pi_lines:?}");

    // Switching back is possible, and the choice is explicit then
    g.click_harness("pi");
    assert_eq!(shown(&g).1, Some(Harness::Pi));
    g.click_harness("omp");

    // The click on the primary button confirms exactly this omp start: a run row with harness omp exists
    // (it fails closed afterwards because this test has no tmux), and it was not refused for lack of a human.
    g.click_ok();
    let runs = g.other.list_runs_for_task(&t.id).unwrap();
    assert_eq!(runs.len(), 1, "{:?}", runs.iter().map(|r| &r.status).collect::<Vec<_>>());
    assert_eq!(runs[0].harness, Harness::Omp);
    assert_eq!(runs[0].status, RunStatus::Failed);
    assert!(runs[0].status_note.contains("tmux"), "the start went through to the tmux step: {}", runs[0].status_note);
    let e = g.error().unwrap_or_default();
    assert!(!e.contains("needs human confirmation") && !e.contains("stale"), "{e}");
    assert!(!g.other.cfg.run_dir(&runs[0].id).join("credentials/token").exists(), "a failed start leaves no login token");
}

fn standin_gui(cfg: &mut Config, dir: &std::path::Path) {
    write_standin_omp(&dir.join("bin/omp"));
    cfg.omp.binary = Some(dir.join("bin/omp"));
    cfg.omp.model = Some("stand/model".into());
    cfg.omp.credential_provider = Some("standin".into());
    cfg.omp.credential_env = Some("STANDIN_TOKEN".into());
    cfg.paths.projects_dir = Some(dir.join("projects"));
}

#[test]
fn the_orchestrator_button_shows_what_it_may_touch_and_one_click_confirms_exactly_that() {
    let mut g = Gui::with_config(standin_gui);
    let p = g.other.create_project(&user(), "Nora", "", "").unwrap();
    let work = g._dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let c = g.other.confirmation_preview("project.register_folder", &p.id, serde_json::json!({"path": work.to_str().unwrap(), "label": ""})).unwrap().confirm_gui();
    g.other.add_work_folder(&user(), &p.id, work.to_str().unwrap(), "", Some(c)).unwrap();
    g.app.open_project(&p.id);
    g.settle();

    // the project's board has the button; it opens a review dialog, it does not start anything
    g.click_stored(egui::Id::new("orchestrator_button"));
    let Some(Dialog::Orchestrator { preview: Ok(pv), .. }) = &g.app.dialog else { panic!("expected the orchestrator dialog") };
    assert!(pv.blockers.is_empty(), "{:?}", pv.blockers);
    assert!(pv.access.contains(&work.display().to_string()) && pv.access.contains("read-write: its own scratch directory only"), "{}", pv.access);
    assert_eq!(pv.model.as_deref(), Some("stand/model"));
    assert!(g.other.list_advisory(None, None).unwrap().is_empty(), "opening the dialog must not start anything");

    // the board changes while the dialog is open (a folder is registered): the click is refused as outdated
    let more = g._dir.path().join("more");
    std::fs::create_dir_all(&more).unwrap();
    let c = g.other.confirmation_preview("project.register_folder", &p.id, serde_json::json!({"path": more.to_str().unwrap(), "label": ""})).unwrap().confirm_gui();
    g.other.add_work_folder(&user(), &p.id, more.to_str().unwrap(), "", Some(c)).unwrap();
    g.click_ok();
    let e = g.error().unwrap_or_default();
    assert!(e.contains("changed since it was shown"), "{e}");
    assert!(g.other.list_advisory(None, None).unwrap().is_empty());
    assert!(matches!(g.app.dialog, Some(Dialog::Orchestrator { .. })), "the dialog stays open, refreshed");

    // now it shows the current state, and the same click is the confirmation
    g.click_ok();
    let sessions = g.other.list_advisory(Some(&p.id), Some(AdvisoryKind::Orchestrator)).unwrap();
    assert_eq!(sessions.len(), 1, "{:?}", sessions.iter().map(|s| &s.status).collect::<Vec<_>>());
    // there is no tmux in this test: the start fails closed after the confirmation was accepted
    assert_eq!(sessions[0].status, AdvisoryStatus::Failed);
    assert!(sessions[0].status_note.contains("tmux"), "{}", sessions[0].status_note);
    let e = g.error().unwrap_or_default();
    assert!(!e.contains("needs human confirmation") && !e.contains("stale"), "{e}");
    assert!(!g.other.orchestrator_dir(&p.id).join("credentials/token").exists(), "a failed start leaves no login token");
    let used: i64 = g.other.conn.query_row("SELECT COUNT(*) FROM consumed_confirmations", [], |r| r.get(0)).unwrap();
    assert!(used >= 3, "the two registrations and the start each consumed one confirmation: {used}");
}

#[test]
fn a_new_project_with_the_orchestrator_creates_only_the_name_and_then_asks_for_the_confirmation() {
    let mut g = Gui::with_config(standin_gui);
    g.click_stored(egui::Id::new("new_orchestrated_project"));
    let Some(Dialog::NewOrchestratedProject { name }) = &mut g.app.dialog else { panic!("expected the dialog") };
    *name = "Silent speech glasses".into();
    g.click_ok();
    let projects = g.other.list_projects().unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!((projects[0].name.as_str(), projects[0].goal.as_str(), projects[0].architecture.as_str()), ("Silent speech glasses", "", ""));
    assert!(matches!(g.app.dialog, Some(Dialog::Orchestrator { preview: Ok(_), .. })), "its orchestrator still waits for the owner's confirmation");
    assert!(g.other.list_advisory(None, None).unwrap().is_empty());
}

#[test]
fn ticking_several_start_requests_gives_one_combined_dialog_and_one_click_reserves_all_runs() {
    let mut g = Gui::with_config(standin_gui);
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let mut requests = vec![];
    for n in 1..=3 {
        let t = g.task(&p.id, &format!("T{n}"));
        g.other.move_task(&user(), &t.id, TaskStatus::Ready, &MoveOpts::default(), None).unwrap();
        let opts = StartOpts { harness: Some(Harness::Omp), ..Default::default() };
        requests.push(g.other.create_start_request(&planner(), &t.id, serde_json::to_value(&opts).unwrap(), "").unwrap());
    }
    g.app.view = View::Agents;
    g.settle();
    for r in &requests {
        g.click_stored(egui::Id::new(("batch_check", r.id.clone())));
    }
    assert_eq!(g.app.batch_sel.len(), 3);
    g.click_stored(egui::Id::new("batch_start_button"));
    let lines = match &g.app.dialog {
        Some(Dialog::StartBatch { shown, .. }) => shown.clone(),
        _ => panic!("expected the combined dialog, toast {:?}", g.error()),
    };
    assert!(lines.iter().any(|l| l.starts_with("Start runs: 3 runs with ONE confirmation")), "{lines:?}");
    for n in 1..=3 {
        assert!(lines.iter().any(|l| l.starts_with(&format!("Run {n}: T"))), "{lines:?}");
    }
    assert!(g.other.list_runs(None, false).unwrap().is_empty(), "the dialog starts nothing");

    // a task changes while the dialog is open: the click is refused and the dialog refreshes
    let first_task = requests[0].task_id.clone();
    let dep = g.task(&p.id, "Dependency");
    g.other.add_dependency(&user(), &first_task, &dep.id).unwrap();
    g.click_ok();
    assert!(g.error().unwrap_or_default().contains("changed since it was shown"), "{:?}", g.error());
    assert!(g.other.list_runs(None, false).unwrap().is_empty());
    assert!(matches!(g.app.dialog, Some(Dialog::StartBatch { .. })));

    // the refreshed dialog is confirmed by the same single click
    let before: i64 = g.other.conn.query_row("SELECT COUNT(*) FROM consumed_confirmations", [], |r| r.get(0)).unwrap();
    g.click_ok();
    let runs = g.other.list_runs(None, false).unwrap();
    assert_eq!(runs.len(), 3, "one run per ticked request");
    let after: i64 = g.other.conn.query_row("SELECT COUNT(*) FROM consumed_confirmations", [], |r| r.get(0)).unwrap();
    assert_eq!(after - before, 1, "one confirmation for all three");
    // no tmux here: every launch fails closed, each one on its own, and the requests count as approved
    assert!(runs.iter().all(|r| r.status == RunStatus::Failed && r.status_note.contains("tmux") && r.harness == Harness::Omp), "{:?}", runs.iter().map(|r| (&r.status, &r.status_note)).collect::<Vec<_>>());
    assert!(g.other.list_start_requests(None, true).unwrap().is_empty());
    assert!(g.app.batch_sel.is_empty());
}

#[test]
fn the_run_history_shows_every_message_with_its_state() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "Worker task");
    g.other.conn.execute(&format!("INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at,harness) VALUES ('r-aaaaaaaaa1','{}','{}','running',1,'ab-x','/tmp','test','2026-01-01T00:00:00.000Z','omp')", t.id, p.id), []).unwrap();
    let who = agentboard_core::bridge::actor();
    let m1 = g.other.send_run_message(&who, "r-aaaaaaaaa1", "use the second sensor").unwrap();
    let m2 = g.other.send_run_message(&who, "r-aaaaaaaaa1", "and log the timestamps").unwrap();
    g.other.conn.execute("UPDATE run_messages SET delivered_at='2026-01-01T00:00:05.000Z', acknowledged_at='2026-01-01T00:00:09.000Z' WHERE id=?", [&m1.id]).unwrap();
    g.app.open_task(&t.id);
    g.settle();
    let td = g.app.td.as_ref().unwrap();
    let lines = crate::taskview::message_lines(&td.messages, "r-aaaaaaaaa1");
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].0, "delivered");
    assert!(lines[0].1.contains("#1 from orchestrator") && lines[0].1.contains("use the second sensor") && lines[0].1.contains("a turn started"), "{lines:?}");
    assert_eq!(lines[1].0, "queued", "a live run without a receipt: queued, nothing inferred");
    // the run ends without a receipt for the second message: delivery unknown
    g.other.conn.execute("UPDATE runs SET status='exited' WHERE id='r-aaaaaaaaa1'", []).unwrap();
    g.app.refresh();
    g.settle();
    let lines = crate::taskview::message_lines(&g.app.td.as_ref().unwrap().messages, "r-aaaaaaaaa1");
    assert_eq!((lines[0].0.as_str(), lines[1].0.as_str()), ("delivered", "delivery unknown"), "{lines:?}");
    assert!(lines[1].1.contains(&m2.text), "{lines:?}");
}

// ------------------------------------------------------- step 4: review, proposals, needs you

impl Gui {
    fn run_with_reports(&self, task: &Task, run: &str, created: &str, reports: &[serde_json::Value]) {
        let work = self._dir.path().join(format!("work-{run}"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("result.txt"), run).unwrap();
        self.other.conn.execute(&format!("INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at) VALUES ('{run}','{}','{}','exited',1,'ab-x','{}','test','{created}')", task.id, task.project_id, work.display()), []).unwrap();
        let dir = self.other.run_out_dir(run).join("reports");
        std::fs::create_dir_all(&dir).unwrap();
        for (i, r) in reports.iter().enumerate() {
            let mut r = r.clone();
            r["run_id"] = run.into();
            r["task_id"] = task.id.clone().into();
            std::fs::write(dir.join(format!("{i}.json")), r.to_string()).unwrap();
        }
        self.other.ingest_run_output(&self.other.get_run(run).unwrap()).unwrap();
    }

    fn wait_review(&mut self, pred: impl Fn(&agentboard_core::review::ReviewInfo) -> bool) {
        for _ in 0..200 {
            self.settle();
            if self.app.review.as_ref().map(&pred).unwrap_or(false) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        panic!("the review did not load as expected");
    }
}

fn final_json(result: &str) -> serde_json::Value {
    serde_json::json!({"schema": "agentboard.report.v2", "schema_version": 2, "report_type": "final", "summary": "done", "architecture_impact": "none", "tests": [{"command_or_description": "check", "result": result}]})
}

#[test]
fn the_review_panel_follows_the_selected_final_and_proposal_buttons_are_one_click() {
    let mut g = Gui::new();
    g.height = 4000.0; // the whole task view on screen, no scrolling in the test
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "Tune");
    let mut prog = serde_json::json!({"schema": "agentboard.report.v2", "schema_version": 2, "report_type": "progress", "summary": "p", "architecture_impact": "none"});
    prog["proposals"] = serde_json::json!([{"title": "Cache it", "observation": "slow", "proposed_experiment": "memoise"}, {"title": "Batch it", "observation": "chatty", "proposed_experiment": "batch"}]);
    g.run_with_reports(&t, "r-aaaaaaaaa1", "2026-01-01T00:00:00.000Z", &[prog, final_json("failed")]);
    g.run_with_reports(&t, "r-bbbbbbbbb1", "2026-01-02T00:00:00.000Z", &[final_json("passed")]);
    g.other.conn.execute("UPDATE tasks SET status='review' WHERE id=?", [&t.id]).unwrap();
    let finals = g.other.finals_of(&t.id).unwrap();
    let (old, new) = (finals[0].id.clone(), finals[1].id.clone());
    g.app.open_task(&t.id);
    g.wait_review(|r| r.binding.final_id.is_some());
    let info = g.app.review.clone().unwrap();
    assert_eq!(info.binding.final_id.as_deref(), Some(new.as_str()), "default: latest final of the latest run");
    assert!(!info.evidence_issues.iter().any(|i| i.starts_with("test failed")));
    assert!(info.binding.candidate.as_ref().unwrap().entries.iter().any(|e| e.path == "result.txt"));
    assert_eq!(info.run_reports.len(), 1);

    // pick the other final: the panel is bound to it and the issues change
    g.click_stored(egui::Id::new(("select_final", old.clone())));
    g.wait_review(|r| r.binding.final_id.as_deref() == Some(old.as_str()));
    let info = g.app.review.clone().unwrap();
    assert!(info.binding.explicit && info.evidence_issues.iter().any(|i| i.starts_with("test failed")), "{:?}", info.evidence_issues);
    assert_eq!(info.run_reports.len(), 2, "the reports of the selected run, in order");
    // the approval dialog carries the selection
    g.app.apply(Action::PrepareApprove(t.id.clone()));
    assert!(matches!(&g.app.dialog, Some(Dialog::Approve { final_id: Some(f), .. }) if *f == old));
    g.app.dialog = None;

    // one click keeps a proposal: no prompt, exactly one backlog task
    let rep = g.other.list_proposals(Some(&p.id), None, None, true).unwrap()[0].report_id.clone();
    g.click_stored(egui::Id::new(("keep_proposal", rep.clone(), 1)));
    assert!(g.app.dialog.is_none(), "no confirmation prompt");
    assert_eq!(g.other.list_tasks(&p.id, None).unwrap().iter().filter(|x| x.title == "Cache it").count(), 1);
    g.click_stored(egui::Id::new(("dismiss_proposal", rep.clone(), 2)));
    assert_eq!(g.other.get_proposal(&rep, 2).unwrap().decision.unwrap().decision, "dismissed");
    assert!(g.other.list_proposals(Some(&p.id), None, None, true).unwrap().is_empty());
}

#[test]
fn needs_you_in_the_gui_is_the_core_list_in_the_same_order_and_survives_a_restart() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let review = g.task(&p.id, "In review");
    g.run_with_reports(&review, "r-aaaaaaaaa1", "2026-01-01T00:00:00.000Z", &[final_json("passed")]);
    g.other.conn.execute("UPDATE tasks SET status='review' WHERE id=?", [&review.id]).unwrap();
    g.other.add_decision(&planner(), &p.id, None, "Which database?", "", None, None).unwrap();
    let ready = g.task(&p.id, "Wants to start");
    g.other.move_task(&user(), &ready.id, TaskStatus::Ready, &MoveOpts::default(), None).unwrap();
    g.other.create_start_request(&planner(), &ready.id, serde_json::json!({}), "").unwrap();
    let expected = agentboard_core::needsyou::needs_you(&g.other, Some(&p.id)).unwrap();
    assert_eq!(expected.iter().map(|i| i.priority).collect::<Vec<_>>(), [1, 3, 4]);

    g.app.open_project(&p.id);
    g.app.attention_open = true;
    g.settle();
    assert_eq!(g.app.pd.as_ref().unwrap().needs_you, expected);
    let ys: Vec<f32> = expected.iter().map(|i| g.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new(("needs_item", i.ref_id.clone())))).unwrap_or_else(|| panic!("{} is not drawn", i.ref_id)).min.y).collect();
    assert!(ys.windows(2).all(|w| w[0] < w[1]), "drawn in priority order: {ys:?}");

    // a new window on the same board shows the same items (nothing lives in GUI state)
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(g._dir.path().join("data"));
    let again = App::with_ctx(egui::Context::default(), Board::open(cfg).unwrap());
    let mut again = again;
    again.open_project(&p.id);
    assert_eq!(again.pd.as_ref().unwrap().needs_you, expected);
}
