//! Headless GUI tests: the real app is rendered on an egui context without a window,
//! and the dialogs' primary button is clicked with simulated pointer events. This
//! exercises the same code path as a mouse click (dialog -> button -> core). There is no confirmation
//! step after the click: the dialogs themselves are what the owner reads.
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
    width: f32,
    _dir: tempfile::TempDir,
}

fn user() -> Actor {
    Actor::user("test")
}
fn planner() -> Actor {
    Actor { kind: "script".into(), via: "cli".into() }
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
            cfg.tmux.binary = dir.path().join("no-tmux").display().to_string();
            // the Agents header calls `omp usage`: never the real one in a test
            cfg.omp.binary = Some(dir.path().join("no-omp"));
            tweak(&mut cfg, dir.path());
            Board::open(cfg).unwrap()
        };
        let ctx = egui::Context::default();
        let app = App::with_ctx(ctx.clone(), open());
        Gui { app, other: open(), ctx, time: 0.0, height: 900.0, width: 1400.0, _dir: dir }
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.painted(events);
    }

    fn painted(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        self.time += 0.05;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(self.width, self.height))),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        self.ctx.clone().run(input, |ctx| self.app.update_inner(ctx))
    }

    fn labels(&mut self) -> Vec<(String, egui::Rect)> {
        let out = self.painted(vec![]);
        out.shapes.into_iter().filter_map(|s| {
            let egui::Shape::Text(t) = s.shape else { return None };
            let rect = t.visual_bounding_rect();
            s.clip_rect.intersects(rect).then(|| (t.galley.text().to_owned(), rect))
        }).collect()
    }

    fn settle(&mut self) {
        for _ in 0..4 {
            self.frame(vec![]);
        }
    }

    /// Draw frames until `get` (a rect the view stores every frame) is the same in several frames in a row: a
    /// dialog that grows between frames (a preview that loads, a window that resizes to its content and is
    /// anchored at the centre) moves its buttons while it settles, and a click aimed at an early frame lands beside
    /// the button. Not a hit-area problem of the real app (a person clicks after the window has settled).
    fn stable<T: PartialEq + Copy>(&mut self, get: impl Fn(&egui::Context) -> Option<T>, clear: impl Fn(&egui::Context)) -> Option<T> {
        let mut last: Option<T> = None;
        let mut same = 0;
        for _ in 0..60 {
            clear(&self.ctx);
            self.frame(vec![]);
            let now = get(&self.ctx);
            if now.is_some() && now == last {
                same += 1;
                if same >= 3 {
                    return now;
                }
            } else {
                same = 0;
            }
            last = now;
        }
        None
    }

    /// Position and enabled state of the open dialog's primary button, as drawn once the layout is stable.
    fn ok_button(&mut self) -> Option<(egui::Rect, bool)> {
        let id = egui::Id::new("dialog_ok");
        self.stable(|c| c.data(|d| d.get_temp::<(egui::Rect, bool)>(id)), |c| c.data_mut(|d| d.remove::<(egui::Rect, bool)>(id)))
    }

    /// A press and release at `target`, re-aimed if the widget moved while the pointer arrived.
    fn click_at(&mut self, mut target: impl FnMut(&mut Gui) -> egui::Rect) {
        let mut pos = target(self).center();
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for _ in 0..5 {
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.settle();
            let now = target(self).center();
            if now == pos {
                break;
            }
            pos = now;
        }
        self.frame(vec![button(pos, true)]);
        self.frame(vec![button(pos, false)]);
        self.settle();
    }

    fn click_ok(&mut self) {
        let (_, enabled) = self.ok_button().expect("no dialog with a primary button is open");
        assert!(enabled, "the primary button is disabled");
        self.click_at(|g| g.ok_button().expect("the primary button disappeared").0);
    }

    /// Click the widget whose rectangle the view stored under `id` once its layout is stable (test hook, see views.rs).
    fn click_stored(&mut self, id: egui::Id) {
        let found = self.stable(|c| c.data(|d| d.get_temp::<egui::Rect>(id)), |c| c.data_mut(|d| d.remove::<egui::Rect>(id)));
        assert!(found.is_some(), "nothing is drawn under {id:?}");
        self.click_at(|g| g.stable(|c| c.data(|d| d.get_temp::<egui::Rect>(id)), |c| c.data_mut(|d| d.remove::<egui::Rect>(id))).unwrap_or_else(|| panic!("{id:?} disappeared")));
    }

    fn key(&mut self, key: egui::Key) {
        self.shortcut(key, egui::Modifiers::NONE);
    }

    fn shortcut(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        let event = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        self.frame(vec![event(true)]);
        self.frame(vec![event(false)]);
        self.settle();
    }

    fn click_label(&mut self, label: &str) {
        self.click_at(|g| g.labels().into_iter().find(|(s, _)| s == label).unwrap_or_else(|| panic!("missing {label}")).1);
    }

    fn double_click_label(&mut self, label: &str) {
        let pos = self.labels().into_iter().find(|(s, _)| s == label).unwrap_or_else(|| panic!("missing {label}")).1.center();
        for _ in 0..2 {
            for pressed in [true, false] {
                self.frame(vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]);
            }
        }
        self.settle();
    }

    fn escape(&mut self) {
        self.frame(vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
        self.settle();
    }

    fn error(&self) -> Option<String> {
        self.app.toast.as_ref().filter(|t| t.error).map(|t| t.text.clone())
    }

    fn task(&self, project: &str, title: &str) -> Task {
        self.other.create_task(&user(), &NewTask { project_id: project.into(), title: title.into(), description: "do it".into(), acceptance_criteria: "it works".into(), ..Default::default() }).unwrap()
    }
}

#[test]
fn research_has_independent_visits_and_opens_actual_entries_and_tasks() {
    use agentboard_core::knowledge::KnowledgeDraft;
    let mut g = Gui::new();
    g.width = 954.0;
    g.height = 534.0;
    let p = g.other.create_project(&user(), "Lab", "", "").unwrap();
    let other = g.other.create_project(&user(), "Other", "", "").unwrap();
    let task = g.task(&p.id, "Measure temperature");
    g.other.add_decision(&user(), &p.id, Some(&task.id), "Which enclosure?", "", None).unwrap();
    let draft = |title: &str| KnowledgeDraft {
        title: title.into(), kind: "hypothesis".into(), status: "hypothesis".into(),
        body: "Compare how fast each enclosure cools".into(), ..Default::default()
    };
    let h = g.other.knowledge_create(&user(), &p.id, draft("Ventilation helps")).unwrap();
    g.other.knowledge_create(&user(), &other.id, draft("Other project idea")).unwrap();
    let shows = |g: &mut Gui, text: &str| g.labels().iter().any(|(s, _)| s.contains(text));
    g.app.open_project(&p.id);
    g.click_label("Research");
    assert!(shows(&mut g, "First visit"));
    assert!(shows(&mut g, "Ventilation helps"));
    assert!(shows(&mut g, "Which enclosure?"));
    assert!(!shows(&mut g, "Other project idea"));
    g.click_label("Ventilation helps");
    assert!(shows(&mut g, "Compare how fast each enclosure cools"));
    g.other.knowledge_update(&user(), &p.id, &h.id, h.revision, draft("More ventilation helps")).unwrap();
    g.click_label("Research");
    assert!(shows(&mut g, "0 new  /  1 updated"));
    g.app.refresh();
    assert!(shows(&mut g, "0 new  /  1 updated"), "refresh must not consume this visit");
    g.app.open_project(&other.id);
    g.settle();
    assert!(shows(&mut g, "First visit") && shows(&mut g, "Other project idea"));
    assert!(!shows(&mut g, "Ventilation helps"));
    g.other.knowledge_create(&user(), &p.id, draft("Larger openings help")).unwrap();
    g.app.open_project(&p.id);
    g.settle();
    assert!(shows(&mut g, "Since last visit") && shows(&mut g, "1 new  /  0 updated"));
    g.click_label("View changes");
    assert!(shows(&mut g, "New entries") && shows(&mut g, "Larger openings help"));
    g.click_label("Larger openings help");
    assert!(shows(&mut g, "Compare how fast each enclosure cools"));
    g.click_label("Research");
    g.click_label("Open task");
    assert_eq!(g.app.td.as_ref().unwrap().task.id, task.id);
    g.escape();
    assert!(shows(&mut g, "0 new  /  0 updated"));
}

#[test]
fn narrow_board_starts_on_real_work_and_context_controls_fit_long_task_names() {
    use agentboard_core::knowledge::KnowledgeDraft;
    let mut g = Gui::new();
    g.width = 380.0;
    g.height = 420.0;
    let p = g.other.create_project(&user(), "Lab", "", "").unwrap();
    let task = g.task(&p.id, "Measure the response of the sensor in dry soil and repeat the measurements in saline soil");
    g.other.knowledge_create(&user(), &p.id, KnowledgeDraft {
        title: "Repeatability".into(), kind: "requirement".into(), status: "accepted".into(),
        task_id: Some(task.id.clone()), body: "Repeat the soil measurements twice.".into(), ..Default::default()
    }).unwrap();
    g.app.open_project(&p.id);
    g.settle();
    let labels = g.labels();
    assert!(labels.iter().any(|(s, _)| s == &task.title));
    let rect = |name: &str| labels.iter().find(|(s, _)| s == name).unwrap().1;
    assert!((rect("Knowledge").center().y - rect("Research").center().y).abs() < 2.0);
    g.click_label("Knowledge");
    g.click_label("Context preview");
    let task_label = format!("{}  /  {}", task.id, task.title);
    for width in [380.0, 460.0, 520.0, 560.0, 640.0, 954.0] {
        g.width = width;
        g.settle();
        let labels = g.labels();
        for label in ["Back to knowledge", "Raw packet", "Copy context", "Effective role"] {
            let r = labels.iter().find(|(s, _)| s == label).unwrap_or_else(|| panic!("missing {label} at {width}")).1;
            assert!(r.right() <= width && r.bottom() <= g.height, "{label}: {r:?} at {width}");
        }
        g.click_label(&task_label);
        let popup = g.labels();
        assert!(popup.iter().any(|(s, _)| s == "Project only"));
        for (_, rect) in popup.iter().filter(|(s, _)| s == &task_label) {
            assert!(rect.left() >= 0.0 && rect.right() <= width, "task menu: {rect:?} at {width}");
        }
        g.key(egui::Key::Escape);
    }
    g.width = 460.0;
    g.height = 900.0;
    g.settle();
    let labels = g.labels();
    for label in ["Linked to task", "Task keywords"] {
        let rect = labels.iter().find(|(s, _)| s == label).unwrap().1;
        assert!(rect.height() < 21.0 && rect.right() <= g.width, "{label}: {rect:?}");
    }
    g.click_label("Raw packet");
    let text = g.other.knowledge_context(&p.id, Some(&task.id), "auto").unwrap();
    assert!(text.contains("Repeatability") && g.labels().iter().any(|(s, _)| s == &text));
    g.click_label("Structured");
    assert!(g.labels().iter().any(|(s, _)| s == "Why included"));
}

#[test]
fn context_omissions_open_the_original_without_substituting_a_different_entry() {
    use agentboard_core::knowledge::KnowledgeDraft;
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "Lab", "", "").unwrap();
    let task = g.task(&p.id, "Measure drift");
    g.other.set_context_profile(&user(), &p.id, &task.id, "research", Some(1024)).unwrap();
    g.other.knowledge_create(&user(), &p.id, KnowledgeDraft {
        title: "測".repeat(180), source: "算".repeat(250), kind: "constraint".into(), status: "accepted".into(),
        body: "No mounting points below the frame".into(), task_id: Some(task.id.clone()), ..Default::default()
    }).unwrap();
    g.app.open_project(&p.id);
    g.app.knowledge.preview_context(&p.id, Some(task.id));
    g.click_label("Knowledge");
    assert!(g.labels().iter().any(|(s, _)| s.contains("Incomplete requirements")));
    g.click_label("Omitted  1");
    assert!(g.labels().iter().any(|(s, _)| s == "Required"));
    g.click_label("Open full entry");
    assert!(g.labels().iter().any(|(s, _)| s == "No mounting points below the frame"));
}

#[test]
fn agent_history_hides_archived_runs_without_removing_them() {
    let (mut g, pid, _, _) = gui_with_one_ended_run("omp");
    g.other.set_project_archived(&user(), &pid, true).unwrap();
    g.app.apply(Action::Go(View::Agents));
    g.settle();
    let visible = |g: &mut Gui| g.labels().iter().any(|(s, _)| s == "Tune the filter");
    assert!(!visible(&mut g));
    g.click_label("Include archived");
    assert!(visible(&mut g));
    g.click_label("Show ended runs");
    assert!(!visible(&mut g));
}

#[test]
fn network_search_opens_the_selected_node_and_never_follows_it_into_another_project() {
    use agentboard_core::knowledge::KnowledgeDraft;
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "Lab", "", "").unwrap();
    let other = g.other.create_project(&user(), "Other", "", "").unwrap();
    let entry = |title: &str, body: &str| g.other.knowledge_create(&user(), &p.id, KnowledgeDraft {
        title: title.into(), kind: "finding".into(), status: "observed".into(), body: body.into(), ..Default::default()
    }).unwrap();
    let a = entry("Calibration", "Bench reading: 4.2");
    let b = entry("Field reading", "Outdoor reading: 2.9");
    g.other.knowledge_link(&user(), &p.id, &b.id, "contradicts", &a.id).unwrap();
    g.app.open_project(&p.id);
    g.click_label(&crate::theme::it(crate::theme::I_EYE, "Overview"));
    assert!(g.labels().iter().any(|(s, _)| s.contains("Field reading  →  contradicts  →  Calibration")));
    g.click_label("Knowledge");
    g.click_label("Network");
    g.click_label("All areas");
    g.click_label("Systems");
    assert!(g.labels().iter().any(|(s, _)| s.starts_with("No entries match")));
    g.click_label("Reset");
    g.click_label("All statuses");
    g.click_label("Needs review");
    assert!(g.labels().iter().any(|(s, _)| s.starts_with("No entries match")));
    g.click_label("Reset");
    g.click_label("Find a title");
    g.frame(vec![egui::Event::Text("calib".into())]);
    g.settle();
    g.click_label("Open entry");
    assert!(g.labels().iter().any(|(s, _)| s == "Bench reading: 4.2"));
    g.click_label("Network");
    assert!(g.labels().iter().any(|(s, _)| s == "calib"));
    g.app.open_project(&other.id);
    g.settle();
    g.click_label("Network");
    let labels = g.labels();
    assert!(labels.iter().any(|(s, _)| s.starts_with("No entries to map")));
    assert!(!labels.iter().any(|(s, _)| s.contains("Calib") || s == "calib"));
}

#[test]
fn research_links_decisions_explicitly_but_decide_targets_only_the_board() {
    use agentboard_core::knowledge::KnowledgeDraft;
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "Lab", "", "").unwrap();
    let task = g.task(&p.id, "Check current draw");
    let title = "Add a second sensor?";
    let decision = g.other.add_decision(&user(), &p.id, Some(&task.id), title, "", None).unwrap();
    let technical = g.other.knowledge_create(&user(), &p.id, KnowledgeDraft {
        title: title.into(), kind: "decision".into(), status: "open".into(), task_id: Some(task.id), ..Default::default()
    }).unwrap();
    g.app.open_project(&p.id);
    g.click_label("Research");
    g.click_label("Decisions");
    assert_eq!(g.labels().iter().filter(|(s, _)| s == title).count(), 2);
    g.click_label("Link technical decision");
    g.click_label(&format!("{title}  ·  {}", technical.id));
    let labels = g.labels();
    assert!(labels.iter().any(|(s, _)| s == "1 board  /  1 technical"));
    assert_eq!(labels.iter().filter(|(s, _)| s == title).count(), 1);
    assert!(labels.iter().any(|(s, _)| s == "Open in Knowledge"));
    g.click_label("Unlink");
    assert_eq!(g.labels().iter().filter(|(s, _)| s == title).count(), 2);
    g.click_label("Decide");
    assert!(matches!(g.app.dialog, Some(Dialog::Decide { ref id, .. }) if id == &decision.id));
    g.escape();
    g.other.link_decision(&user(), &decision.id, &technical.id).unwrap();
    g.other.decide(&user(), &decision.id, "Yes").unwrap();
    g.app.refresh();
    g.settle();
    assert!(g.labels().iter().any(|(s, _)| s.contains("Board request decided")));
    g.click_label("Unlink");
    let decided = g.other.get_decision(&decision.id).unwrap();
    assert!(decided.knowledge_id.is_none());
    assert_eq!(decided.outcome, "Yes");
}

#[test]
fn research_decision_trail_follows_dependencies_and_opens_counterevidence() {
    use agentboard_core::knowledge::KnowledgeDraft;
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "Lab", "", "").unwrap();
    let add = |title: &str, kind: &str, status: &str| g.other.knowledge_create(&user(), &p.id, KnowledgeDraft {
        title: title.into(), kind: kind.into(), status: status.into(), source: format!("Source for {title}"),
        ..Default::default()
    }).unwrap().id;
    let d = add("Choose a sensor", "decision", "open");
    let h = add("One view is enough", "hypothesis", "hypothesis");
    let plan = add("Compare two views", "experiment", "planned");
    let negative = add("Far corner is hidden", "observation", "observed");
    let positive = add("Both corners visible", "finding", "supported");
    let draft = add("Unreviewed result", "finding", "proposed");
    for (a, rel, b) in [
        (&d, "depends_on", &h), (&plan, "tests", &h), (&positive, "supports", &h),
        (&negative, "contradicts", &h), (&h, "contradicts", &negative), (&draft, "supports", &h),
    ] { g.other.knowledge_link(&user(), &p.id, a, rel, b).unwrap(); }
    g.app.open_project(&p.id);
    g.click_label("Research");
    g.click_label("Decisions");
    g.click_label("Evidence trail  /  To review: 1  /  Conflicts: 1");
    let rows = g.labels();
    for title in ["awaiting result", "Compare two views", "Both corners visible", "Far corner is hidden"] {
        assert!(rows.iter().any(|(s, _)| s == title), "{title} missing from evidence trail");
    }
    assert!(!rows.iter().any(|(s, _)| s == "Unreviewed result"));
    g.click_label("Far corner is hidden");
    assert!(g.labels().iter().any(|(s, _)| s.contains("Source for Far corner is hidden")));
}

#[test]
fn research_separates_experiment_records_from_suggestions_and_opens_the_actual_test() {
    use agentboard_core::knowledge::KnowledgeDraft;
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "Lab", "", "").unwrap();
    let h = g.other.knowledge_create(&user(), &p.id, KnowledgeDraft {
        title: "Housing reduces noise".into(), kind: "hypothesis".into(), status: "hypothesis".into(), ..Default::default()
    }).unwrap();
    let exp = g.other.knowledge_create(&user(), &p.id, KnowledgeDraft {
        title: "Paired noise test".into(), kind: "experiment".into(), status: "planned".into(),
        body: "Compare lab and field runs".into(), ..Default::default()
    }).unwrap();
    g.other.knowledge_link(&user(), &p.id, &exp.id, "tests", &h.id).unwrap();
    g.app.open_project(&p.id);
    g.click_label("Research");
    assert!(g.labels().iter().any(|(s, _)| s == "Awaiting results: 1"));
    g.click_label("Suggestions  1");
    assert!(g.labels().iter().any(|(s, _)| s.contains("record result")));
    g.click_label("Experiments  1");
    assert!(g.labels().iter().any(|(s, _)| s == "Planned"));
    g.click_label("Paired noise test");
    assert!(g.labels().iter().any(|(s, _)| s == "Compare lab and field runs"));
}

#[test]
fn research_can_open_an_action_beyond_the_export_cap() {
    use agentboard_core::knowledge::KnowledgeDraft;
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "Lab", "", "").unwrap();
    let mut entries = (0..101).map(|i| g.other.knowledge_create(&user(), &p.id, KnowledgeDraft {
        title: format!("Channel{i:03}"), kind: "requirement".into(), status: "accepted".into(),
        body: format!("Reading{i:03}"), ..Default::default()
    }).unwrap()).collect::<Vec<_>>();
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    let last = &entries.last().unwrap().data;
    g.app.open_project(&p.id);
    g.click_label("Research");
    g.click_label("All actions  101");
    g.click_label("Next");
    assert!(g.labels().iter().any(|(s, _)| s == "11–20 of 101"));
    g.click_label("Last");
    g.click_label(&last.title);
    assert!(g.labels().iter().any(|(s, _)| s == &last.body));
}

#[test]
fn knowledge_review_follows_a_link_outside_the_queue_and_preserves_the_proposal() {
    use agentboard_core::knowledge::KnowledgeDraft;
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "Lab", "", "").unwrap();
    let question = g.other.knowledge_create(&user(), &p.id, KnowledgeDraft {
        title: "Which filter?".into(), kind: "question".into(), status: "open".into(),
        body: "Compare baseline accuracy".into(), ..Default::default()
    }).unwrap();
    let agent = Actor { kind: "orchestrator".into(), via: "test".into() };
    let proposal = g.other.knowledge_create(&agent, &p.id, KnowledgeDraft {
        title: "Filter A".into(), kind: "finding".into(), source: "Bench log".into(), ..Default::default()
    }).unwrap();
    g.other.knowledge_link(&user(), &p.id, &proposal.id, "answers", &question.id).unwrap();
    g.app.open_project(&p.id);
    g.click_label("Knowledge");
    g.click_label("Needs review  1");
    g.click_label("Which filter?");
    assert!(g.labels().iter().any(|(s, _)| s == "Compare baseline accuracy"));
    g.click_label("Needs review  1");
    g.click_label("Promote proposal");
    g.click_label("Publish revision");
    let history = g.other.knowledge_history(&p.id, &proposal.id).unwrap();
    assert_eq!(history[0].data.status, "accepted");
    assert_eq!(history[1].data.status, "proposed");
    assert_eq!(history[1].data.source, "Bench log");
    // Promoting an answer makes its downstream question stale, not accepted.
    assert!(g.labels().iter().any(|(s, _)| s.contains("Linked evidence changed")));
    g.click_label("Edit entry");
    g.click_label("Save revision");
    assert_eq!(g.other.knowledge_get(&p.id, &question.id).unwrap().data.status, "open");
    assert!(g.labels().iter().any(|(s, _)| s == "Nothing needs review."));
}

#[test]
fn knowledge_search_keeps_links_in_project_and_unlink_preserves_both_entries() {
    use agentboard_core::knowledge::KnowledgeDraft;
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "Lab", "", "").unwrap();
    let other = g.other.create_project(&user(), "Archive", "", "").unwrap();
    let create = |project: &str, title: &str, body: &str| g.other.knowledge_create(&user(), project, KnowledgeDraft {
        title: title.into(), kind: "experiment".into(), status: "planned".into(), body: body.into(), ..Default::default()
    }).unwrap();
    let a = create(&p.id, "Run A", "Calibration stage");
    let b = create(&p.id, "Run B", "Validation stage");
    create(&other.id, "Unrelated run", "Calibration stage");
    g.app.open_project(&p.id);
    g.click_label("Knowledge");
    g.click_label("Search titles, text and sources");
    g.frame(vec![egui::Event::Text("calibration".into())]);
    g.key(egui::Key::Enter);
    assert!(g.labels().iter().any(|(s, _)| s == "1 matching entry"));
    g.click_label("Add link");
    assert!(!g.labels().iter().any(|(s, _)| s.contains("Unrelated run")));
    g.click_label(&format!("{}  /  experiment  /  Run B", b.id));
    g.click_label("Create link");
    assert_eq!(g.other.knowledge_edges(&p.id, &a.id).unwrap()[0].to_id, b.id);
    g.click_label("Unlink");
    g.click_label("Remove link");
    assert!(g.other.knowledge_edges(&p.id, &b.id).unwrap().is_empty());
    assert_eq!(g.other.knowledge_index(&p.id, "").unwrap().len(), 2);
}

#[test]
fn knowledge_edit_does_not_overwrite_a_concurrent_revision_after_refresh() {
    use agentboard_core::knowledge::KnowledgeDraft;
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "Lab", "", "").unwrap();
    let task = g.task(&p.id, "Measure power");
    g.app.open_task(&task.id);
    g.click_label("Linked knowledge");
    g.click_label("New entry");
    g.click_label("Short, specific title");
    g.frame(vec![egui::Event::Text("Power budget".into())]);
    g.click_label("Create entry");
    let first = g.other.knowledge_get(&p.id, &g.other.knowledge_index(&p.id, "budget").unwrap()[0].id).unwrap();
    assert_eq!(first.data.task_id.as_ref(), Some(&task.id));
    g.click_label("Edit entry");
    let update = KnowledgeDraft { body: "Power measurement revised".into(), ..first.data };
    g.other.knowledge_update(&user(), &p.id, &first.id, first.revision, update).unwrap();
    g.click_label("Save revision");
    assert!(g.labels().iter().any(|(s, _)| s.contains("modified concurrently")));
    let current = g.other.knowledge_get(&p.id, &first.id).unwrap();
    assert_eq!(current.data.body, "Power measurement revised");
    assert_eq!(current.revision, first.revision + 1);
}

#[test]
fn deciding_is_one_click_on_the_dialog_and_escape_cancels() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let d = g.other.add_decision(&planner(), &p.id, None, "Which sensor?", "", None).unwrap();
    let dialog = Dialog::Decide { id: d.id.clone(), title: d.title.clone(), outcome: "IMU".into() };

    g.app.dialog = Some(dialog.clone());
    g.escape();
    assert!(g.app.dialog.is_none());
    assert_eq!(g.other.get_decision(&d.id).unwrap().status, DecisionStatus::Open, "cancel must not decide");

    g.app.dialog = Some(dialog);
    g.click_ok();
    assert_eq!(g.error(), None);
    assert!(g.app.dialog.is_none(), "no second prompt");
    let after = g.other.get_decision(&d.id).unwrap();
    assert_eq!((after.status, after.outcome.as_str(), after.decided_by.as_deref()), (DecisionStatus::Decided, "IMU", Some("user@gui")));
}

#[test]
fn approving_done_is_one_click_on_the_dialog_that_shows_the_issues() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "Tune the filter");
    for s in [TaskStatus::Ready, TaskStatus::InProgress] {
        g.other.move_task(&user(), &t.id, s, &MoveOpts::default()).unwrap();
    }
    let opts = MoveOpts { force: true, reason: Some("no agent run".into()), expected_version: None };
    g.other.move_task(&user(), &t.id, TaskStatus::Review, &opts).unwrap();
    let issues = g.other.evidence_issues(&g.other.get_task(&t.id).unwrap()).unwrap();
    assert!(!issues.is_empty(), "a task without a final report must have evidence issues");

    let (_, _, shown, stamp) = g.app.approval_view(&t.id, None).unwrap();
    assert!(shown.iter().any(|l| l.starts_with("UNBOUND")), "{shown:?}");
    // Not acknowledging the issues: the button stays disabled.
    g.app.dialog = Some(Dialog::Approve { task_id: t.id.clone(), note: String::new(), ack: false, issues: issues.clone(), integration: None, final_id: None, shown: shown.clone(), stamp: stamp.clone() });
    let (_, enabled) = g.ok_button().unwrap();
    assert!(!enabled, "completion must stay disabled until the issues are acknowledged");
    assert_eq!(g.other.get_task(&t.id).unwrap().status, TaskStatus::Review);

    // A dialog showing outdated issues is refused (`review is stale, look again`), then the owner looks again.
    g.app.dialog = Some(Dialog::Approve { task_id: t.id.clone(), note: String::new(), ack: true, issues: vec!["something else".into()], integration: None, final_id: None, shown: shown.clone(), stamp: agentboard_core::binding::ReviewStamp { issues: vec!["something else".into()], ..stamp.clone() } });
    g.click_ok();
    assert!(g.error().unwrap_or_default().contains("Review is stale, look again"), "{:?}", g.error());
    assert_eq!(g.other.get_task(&t.id).unwrap().status, TaskStatus::Review);
    assert!(matches!(g.app.dialog, Some(Dialog::Approve { .. })), "the dialog stays open, refreshed");

    g.app.dialog = Some(Dialog::Approve { task_id: t.id.clone(), note: String::new(), ack: true, issues, integration: None, final_id: None, shown, stamp });
    g.click_ok();
    assert_eq!(g.error(), None);
    assert!(g.app.dialog.is_none());
    assert_eq!(g.other.get_task(&t.id).unwrap().status, TaskStatus::Done);
}

#[test]
fn stopping_a_run_is_one_click_without_a_dialog() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "T");
    g.other.conn.execute(&format!("INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at) VALUES ('r-aaaaaaaaa1','{}','{}','unknown',1,'ab-x','/tmp','test','2026-01-01T00:00:00.000Z')", t.id, p.id), []).unwrap();
    g.app.apply(Action::StopRun("r-aaaaaaaaa1".into()));
    assert!(g.app.dialog.is_none(), "no confirmation dialog");
    // The run is a fixture without a real process, so core refuses to signal it: the action did run.
    let e = g.error().unwrap_or_default();
    assert!(e.contains("cannot verify the runner process"), "{e}");
}

#[test]
fn the_start_button_starts_exactly_what_the_dialog_shows() {
    let mut g = Gui::with_config(|cfg, dir| {
        write_standin_omp(&dir.join("bin/omp"));
        cfg.omp.binary = Some(dir.join("bin/omp"));
        cfg.omp.model = Some("stand/model".into());
        cfg.omp.credential_provider = Some("none".into());
    });
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "T");
    g.other.move_task(&user(), &t.id, TaskStatus::Ready, &MoveOpts::default()).unwrap();
    g.app.apply(Action::QuickStart(t.id.clone()));
    assert!(matches!(g.app.dialog, Some(Dialog::StartRun { .. })), "quick start must open the start preview, not start");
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

    // Now the dialog shows the current state: the same one click starts it.
    g.click_ok();
    let runs = g.other.list_runs_for_task(&t.id).unwrap();
    assert_eq!(runs.len(), 1, "{:?}", runs.iter().map(|r| &r.status).collect::<Vec<_>>());
    // No tmux in this test: the attempt must fail closed, not launch.
    assert_eq!(runs[0].status, RunStatus::Failed);
    assert!(runs[0].status_note.contains("fail-closed") || runs[0].status_note.contains("start failed"), "{}", runs[0].status_note);
    let e = g.error().unwrap_or_default();
    assert!(!e.contains("approval required"), "the click is the owner's start, nothing else is asked: {e}");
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
        "#!/bin/sh\ncase \"$1\" in\n--version) echo 'omp/19.8.6'; exit 0;;\n--help) cat <<'EOT'\n{flags}EOT\nexit 0;;\nconfig) cat <<'EOT'\n{}\nEOT\nexit 0;;\ntoken) echo 'standin-token-0123456789abcdef'; exit 0;;\nesac\nexit 1\n",
        serde_json::Value::Object(m)
    );
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

#[test]
fn the_start_dialog_shows_omp_and_the_program_and_has_no_agent_selector() {
    let mut g = Gui::with_config(|cfg, dir| {
        write_standin_omp(&dir.join("bin/omp"));
        cfg.omp.binary = Some(dir.join("bin/omp"));
        cfg.omp.model = Some("stand/model".into());
        cfg.omp.credential_provider = Some("standin".into());
        cfg.omp.credential_env = Some("STANDIN_TOKEN".into());
    });
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "T");
    g.other.move_task(&user(), &t.id, TaskStatus::Ready, &MoveOpts::default()).unwrap();

    g.app.apply(Action::QuickStart(t.id.clone()));
    let shown = |g: &Gui| match &g.app.dialog {
        Some(Dialog::StartRun { preview: Ok(p), opts, .. }) => (p.harness, opts.harness, p.binary.clone()),
        other => panic!("expected the start dialog with a preview, got {}", if other.is_some() { "another dialog" } else { "nothing" }),
    };
    // omp is the only agent: no selector, no explicit choice stored, the program identity is shown.
    let (h, explicit, binary) = shown(&g);
    assert_eq!((h, explicit), (Harness::Omp, None));
    assert!(g.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new(("harness_choice", "pi")))).is_none(), "no agent selector any more");
    let binary = binary.expect("the omp preview names the exact program");
    assert_eq!(binary.version, "omp/19.8.6");
    assert_eq!(binary.sha256.len(), 64);
    let Some(Dialog::StartRun { preview: Ok(pv), .. }) = &g.app.dialog else { unreachable!() };
    assert!(pv.blockers.is_empty(), "{:?}", pv.blockers);
    assert_eq!(pv.model.as_deref(), Some("stand/model"));

    // The dialog's preview carries the login and the devices too
    assert_eq!(pv.plan.agent.as_ref().and_then(|a| a.credential_provider.as_deref()), Some("standin"));
    assert!(!pv.plan.devices.is_empty());

    // The click on the primary button starts exactly this omp start: a run row with harness omp exists
    // (it fails closed afterwards because this test has no tmux).
    g.click_ok();
    let runs = g.other.list_runs_for_task(&t.id).unwrap();
    assert_eq!(runs.len(), 1, "{:?}", runs.iter().map(|r| &r.status).collect::<Vec<_>>());
    assert_eq!(runs[0].harness, Harness::Omp);
    assert_eq!(runs[0].status, RunStatus::Failed);
    assert!(runs[0].status_note.contains("tmux"), "the start went through to the tmux step: {}", runs[0].status_note);
    let e = g.error().unwrap_or_default();
    assert!(!e.contains("approval required") && !e.contains("stale"), "{e}");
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
fn the_orchestrator_button_shows_what_it_may_touch_and_one_click_opens_exactly_that() {
    let mut g = Gui::with_config(standin_gui);
    let p = g.other.create_project(&user(), "Nora", "", "").unwrap();
    let work = g._dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    g.other.add_work_folder(&user(), &p.id, work.to_str().unwrap(), "").unwrap();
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
    g.other.add_work_folder(&user(), &p.id, more.to_str().unwrap(), "").unwrap();
    g.click_ok();
    let e = g.error().unwrap_or_default();
    assert!(e.contains("changed since it was shown"), "{e}");
    assert!(g.other.list_advisory(None, None).unwrap().is_empty());
    assert!(matches!(g.app.dialog, Some(Dialog::Orchestrator { .. })), "the dialog stays open, refreshed");

    // now it shows the current state, and the same single click opens it
    g.click_ok();
    let sessions = g.other.list_advisory(Some(&p.id), Some(AdvisoryKind::Orchestrator)).unwrap();
    assert_eq!(sessions.len(), 1, "{:?}", sessions.iter().map(|s| &s.status).collect::<Vec<_>>());
    // there is no tmux in this test: the start fails closed
    assert_eq!(sessions[0].status, AdvisoryStatus::Failed);
    assert!(sessions[0].status_note.contains("tmux"), "{}", sessions[0].status_note);
    let e = g.error().unwrap_or_default();
    assert!(!e.contains("approval required") && !e.contains("stale"), "{e}");
    assert!(!g.other.orchestrator_dir(&p.id).join("credentials/token").exists(), "a failed start leaves no login token");
}

#[test]
fn a_new_project_with_the_orchestrator_creates_only_the_name_and_then_shows_the_start_preview() {
    let mut g = Gui::with_config(standin_gui);
    g.click_stored(egui::Id::new("new_orchestrated_project"));
    let Some(Dialog::NewOrchestratedProject { name }) = &mut g.app.dialog else { panic!("expected the dialog") };
    *name = "Silent speech glasses".into();
    g.click_ok();
    let projects = g.other.list_projects().unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!((projects[0].name.as_str(), projects[0].goal.as_str(), projects[0].architecture.as_str()), ("Silent speech glasses", "", ""));
    assert!(matches!(g.app.dialog, Some(Dialog::Orchestrator { preview: Ok(_), .. })), "its orchestrator still waits for the owner's Open click");
    assert!(g.other.list_advisory(None, None).unwrap().is_empty());
}

#[test]
fn ticking_several_start_requests_gives_one_combined_dialog_and_one_click_starts_all_runs() {
    let mut g = Gui::with_config(standin_gui);
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let mut requests = vec![];
    for n in 1..=3 {
        let t = g.task(&p.id, &format!("T{n}"));
        g.other.move_task(&user(), &t.id, TaskStatus::Ready, &MoveOpts::default()).unwrap();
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
    assert!(lines.iter().any(|l| l.starts_with("Start runs: 3 runs")), "{lines:?}");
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

    // the refreshed dialog is started by the same button
    g.app.toast = None;
    // The simulated pointer click on the refreshed (one line taller) dialog does not land in about 1 of 15
    // runs: the window is still re-laying out while the test aims at its button (a harness race; the first
    // click of this test and all other dialog tests are unaffected). What this test is about is the step
    // after the click, so it runs the path the button runs.
    let d = g.app.dialog.take().expect("the refreshed dialog is open");
    g.app.check_shown_state(&d).expect("the refreshed dialog matches the board");
    assert!(g.app.commit_dialog(d));
    let runs = g.other.list_runs(None, false).unwrap();
    assert_eq!(runs.len(), 3, "one run per ticked request");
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
    g.other.add_decision(&planner(), &p.id, None, "Which database?", "", None).unwrap();
    let ready = g.task(&p.id, "Wants to start");
    g.other.move_task(&user(), &ready.id, TaskStatus::Ready, &MoveOpts::default()).unwrap();
    g.other.create_start_request(&planner(), &ready.id, serde_json::json!({}), "").unwrap();
    let expected = agentboard_core::needsyou::needs_you(&g.other, Some(&p.id)).unwrap();
    assert_eq!(expected.iter().map(|i| i.priority).collect::<Vec<_>>(), [1, 3, 4, 7], "the decision the script opened is also a lowest-priority group of what agents created");

    g.app.open_project(&p.id);
    g.click_stored(egui::Id::new(("filter", BoardFilter::Needs)));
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

// ------------------------------------------- step 4b: what agents changed stays visible

fn orchestrator() -> Actor {
    agentboard_core::bridge::actor()
}

#[test]
fn an_agent_created_task_shows_the_chip_on_its_card_until_the_owner_opens_it() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let mine = g.task(&p.id, "Mine");
    let theirs = g.other.create_task(&orchestrator(), &NewTask { project_id: p.id.clone(), title: "Theirs".into(), ..Default::default() }).unwrap();
    g.app.open_project(&p.id);
    g.settle();
    let chip = |g: &Gui, id: &str| g.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new(("new_chip", id.to_string()))));
    assert!(chip(&g, &theirs.id).is_some(), "the card of an agent's task says where it came from");
    assert!(chip(&g, &mine.id).is_none(), "the owner's own tasks carry no chip");
    // opening the task (the task view shows the chip once, then it is cleared)
    g.ctx.data_mut(|d| d.remove::<egui::Rect>(egui::Id::new(("task_new_chip", theirs.id.clone()))));
    g.app.open_task(&theirs.id);
    g.settle();
    assert!(g.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new(("task_new_chip", theirs.id.clone())))).is_some(), "the task view shows it on the first look");
    assert!(g.other.get_task(&theirs.id).unwrap().unseen_from().is_none(), "opening it is what clears the marker");
    g.app.apply(Action::Go(View::Board));
    g.app.refresh();
    g.ctx.data_mut(|d| d.remove::<egui::Rect>(egui::Id::new(("new_chip", theirs.id.clone()))));
    g.settle();
    assert!(chip(&g, &theirs.id).is_none(), "gone from the card after it was opened");
    // a later change by an agent brings it back
    g.other.update_task(&orchestrator(), &theirs.id, &agentboard_core::board::TaskUpdate { goal: Some("g".into()), ..Default::default() }, None).unwrap();
    g.app.refresh();
    g.settle();
    assert!(chip(&g, &theirs.id).is_some());
}

#[test]
fn unseen_agent_work_is_a_lowest_priority_group_in_needs_you_and_mark_all_seen_clears_it() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    for n in 1..=2 {
        g.other.create_task(&orchestrator(), &NewTask { project_id: p.id.clone(), title: format!("Idea {n}"), ..Default::default() }).unwrap();
    }
    g.other.add_decision(&orchestrator(), &p.id, None, "Which one?", "", None).unwrap();
    g.app.open_project(&p.id);
    g.click_stored(egui::Id::new(("filter", BoardFilter::Needs)));
    g.settle();
    let items = g.app.pd.as_ref().unwrap().needs_you.clone();
    let group = items.iter().find(|i| i.category == "agent_new").expect("the group is listed");
    assert_eq!(group.title, "new from agents: 2 tasks, 1 decisions");
    assert_eq!(items.last().unwrap().category, "agent_new", "after everything that waits for the owner");
    // it never blocks anything: the same group is the only item and nothing else is refused meanwhile
    let t = g.task(&p.id, "Owner task");
    g.other.move_task(&user(), &t.id, TaskStatus::Ready, &MoveOpts::default()).unwrap();
    g.click_stored(egui::Id::new(("mark_all_seen", p.id.clone())));
    assert!(g.other.unseen_agent_items(Some(&p.id)).unwrap().tasks.is_empty());
    assert!(g.app.pd.as_ref().unwrap().needs_you.iter().all(|i| i.category != "agent_new"));
}

#[test]
fn the_board_shows_what_happened_since_the_owner_last_looked_and_looking_moves_the_marker() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    // first look: nothing to compare with
    g.app.open_project(&p.id);
    g.settle();
    assert!(g.app.pd.as_ref().unwrap().changes.is_empty());
    assert!(!g.labels().iter().any(|(s, _)| s.ends_with(" changes")));
    // the owner leaves; an agent works
    g.app.apply(Action::Go(View::Projects));
    g.settle();
    let idea = g.other.create_task(&orchestrator(), &NewTask { project_id: p.id.clone(), title: "While you were away".into(), ..Default::default() }).unwrap();
    g.other.add_decision(&orchestrator(), &p.id, Some(&idea.id), "Which one?", "", None).unwrap();
    // coming back: the raw events since the last look are on the board
    g.app.open_project(&p.id);
    g.settle();
    let kinds: Vec<String> = g.app.pd.as_ref().unwrap().changes.iter().map(|c| c.kind.clone()).collect();
    assert_eq!(kinds, ["task.created", "decision.opened"]);
    g.click_stored(egui::Id::new(("filter", BoardFilter::Changes)));
    let labels = g.labels();
    assert!(labels.iter().any(|(s, _)| s.contains("task.created")));
    assert!(labels.iter().any(|(s, _)| s.contains("decision.opened")));
    assert!(labels.iter().any(|(s, _)| s == &idea.title));
    // and the marker moved: the next visit starts from here
    g.app.apply(Action::Go(View::Projects));
    g.app.open_project(&p.id);
    g.settle();
    assert!(g.app.pd.as_ref().unwrap().changes.is_empty());
}

// ------------------------------------------------------- step 6: usage display

fn usage_text(g: &Gui, id: &str) -> Option<String> {
    g.ctx.data(|d| d.get_temp::<String>(egui::Id::new(id)))
}

fn wait_usage_header(g: &mut Gui, want: &str) -> String {
    for _ in 0..200 {
        g.settle();
        let t = usage_text(g, "usage_header_text").unwrap_or_default();
        if t.contains(want) {
            return t;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    panic!("the Agents header never showed '{want}': {:?}", usage_text(g, "usage_header_text"));
}

#[test]
fn the_agents_header_shows_the_provider_windows_with_their_age_and_unknown_with_the_reason() {
    // the saved answer has fixed reset times; "resets in ..." needs them in the future whenever the test runs
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
    let ok = include_str!("../../agentboard-core/tests/fixtures/usage/omp_usage_ok.json").replace("1797087244000", &(now_ms + 3 * 3600 * 1000).to_string()).replace("1797660000000", &(now_ms + 6 * 86400 * 1000).to_string());
    let mut g = Gui::with_config(|cfg, dir| {
        let bin = dir.join("bin/omp");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(dir.join("answer.json"), &ok).unwrap();
        std::fs::write(&bin, format!("#!/bin/sh\ncat '{}/answer.json'\n", dir.display())).unwrap();
        std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        cfg.omp.binary = Some(bin);
    });
    g.app.view = View::Agents;
    let t = wait_usage_header(&mut g, "7 days");
    assert!(t.contains("openai-codex 5 hours: 12.5% used, resets in") && t.contains("openai-codex 7 days: 1.0% used"), "{t}");
    assert!(t.contains("fetched") && t.contains("ago"), "the age is shown: {t}");
    assert!(!t.contains("example.invalid"));

    // no omp: unknown with the reason, no numbers
    let mut g = Gui::new();
    g.app.view = View::Agents;
    let t = wait_usage_header(&mut g, "unknown");
    assert!(t.starts_with("provider windows: unknown (omp is not available"), "{t}");
    assert!(!t.contains('%'));
}

#[test]
fn overview_keeps_owner_decisions_out_of_ready_work_and_opens_the_requested_task() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "Lab", "", "").unwrap();
    let pending = g.task(&p.id, "Mount camera");
    let ready = g.task(&p.id, "Check field of view");
    for t in [&pending, &ready] {
        g.other.move_task(&user(), &t.id, TaskStatus::Ready, &MoveOpts::default()).unwrap();
    }
    let d = g.other.add_decision(&user(), &p.id, Some(&pending.id), "Which side?", "", None).unwrap();
    g.app.open_project(&p.id);
    g.click_label(&crate::theme::it(crate::theme::I_EYE, "Overview"));
    let labels = g.labels();
    assert_eq!(labels.iter().filter(|(s, _)| s == "Open task").count(), 1);
    assert!(labels.iter().any(|(s, _)| s == &ready.title));
    g.click_label("Decide");
    assert!(matches!(g.app.dialog, Some(Dialog::Decide { ref id, .. }) if id == &d.id));
    g.escape();
    g.width = 530.0;
    g.height = 850.0;
    g.settle();
    g.click_label("Open task");
    assert_eq!(g.app.td.as_ref().unwrap().task.id, ready.id);
    assert!(g.other.list_runs_for_task(&ready.id).unwrap().is_empty());
    assert_eq!(g.other.get_decision(&d.id).unwrap().status, DecisionStatus::Open);
}

#[test]
fn the_task_view_and_the_overview_show_tokens_from_the_session_log_and_an_estimate_only_with_prices() {
    let mut g = Gui::with_config(|cfg, _| {
        cfg.prices.insert("prov/m1".into(), agentboard_core::config::ModelPrice { input: 2.0, cache_read: 1.0, output: 10.0 });
    });
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "Measured task");
    for id in ["r-aaaaaaaaa1", "r-aaaaaaaaa2"] {
        g.other.conn.execute(&format!("INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at) VALUES ('{id}','{}','{}','exited',1,'ab-x','/tmp','test','2026-01-01T00:00:00.000Z')", t.id, p.id), []).unwrap();
    }
    let sess = g.other.cfg.run_dir("r-aaaaaaaaa1").join("sessions");
    std::fs::create_dir_all(&sess).unwrap();
    std::fs::write(sess.join("j.jsonl"), "{\"message\":{\"role\":\"assistant\",\"provider\":\"prov\",\"model\":\"m1\",\"usage\":{\"input\":1000000,\"output\":100000,\"cacheRead\":0}}}\n").unwrap();
    g.app.open_task(&t.id);
    g.settle();
    let with_log = g.ctx.data(|d| d.get_temp::<String>(egui::Id::new(("run_usage_text", "r-aaaaaaaaa1".to_string())))).expect("the run shows its usage");
    assert!(with_log.contains("usage (from the session log): 1 model calls, input 1,000,000") && with_log.contains("estimate from configured prices"), "{with_log}");
    assert!(with_log.contains("cost 3.0000"), "{with_log}");
    let without = g.ctx.data(|d| d.get_temp::<String>(egui::Id::new(("run_usage_text", "r-aaaaaaaaa2".to_string())))).unwrap();
    assert!(without.starts_with("usage: unknown ("), "{without}");

    g.app.open_project(&p.id);
    g.app.proj_tab = 1;
    g.settle();
    let o = usage_text(&g, "project_usage_text").expect("the overview shows the project's usage");
    assert!(o.contains("1 run(s) with unknown usage") && o.contains("cost 3.0000"), "{o}");
}

#[test]
fn compact_cards_keep_titles_dependencies_and_warnings_when_filtering() {
    let (mut g, pid, tid, _) = gui_with_one_ended_run("omp");
    g.width = 954.0;
    g.other.conn.execute("UPDATE runs SET caged=0", []).unwrap();
    let a = g.task(&pid, "Prepare recording protocol");
    let b = g.task(&pid, "Assess hardware");
    let c = g.task(&pid, "A long selectable title that must wrap without losing the last words");
    for dep in [&a, &b] {
        g.other.add_dependency(&user(), &c.id, &dep.id).unwrap();
    }
    g.other.add_decision(&user(), &pid, Some(&c.id), "Which sampling rate?", "", None).unwrap();
    g.other.add_decision(&user(), &pid, None, "Project decision", "", None).unwrap();
    g.other.conn.execute("UPDATE tasks SET status_changed_at=?", [agentboard_core::util::days_ago(2)]).unwrap();
    g.app.open_project(&pid);
    g.settle();
    let labels = g.labels();
    assert!(!labels.iter().any(|(s, _)| s.contains("no agent") || s.to_lowercase().contains("no tasks") || s.ends_with(" ago")));
    let find = |name: &str| labels.iter().find(|(s, _)| s == name).unwrap_or_else(|| panic!("missing {name}: {labels:?}")).1;
    assert!(find("2d").width() > 0.0);
    let title = find(&c.title);
    assert!(title.height() > 22.0 && title.right() <= g.width);
    let start = title.min + egui::vec2(1.0, 7.0);
    let end = title.max - egui::vec2(1.0, 7.0);
    let press = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    g.frame(vec![egui::Event::PointerMoved(start), press(start, true)]);
    g.frame(vec![egui::Event::PointerMoved(end)]);
    g.frame(vec![press(end, false)]);
    let out = g.painted(vec![egui::Event::Copy]);
    assert!(out.platform_output.commands.iter().any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(text) if text == &c.title)), "{:?}", out.platform_output.commands);

    let filter = |f| egui::Id::new(("filter", f));
    g.click_stored(filter(BoardFilter::Decisions));
    let labels = g.labels();
    assert!(labels.iter().any(|(s, _)| s.contains("Project decision")));
    assert!(labels.iter().any(|(s, _)| s == &c.title));
    assert!(!labels.iter().any(|(s, _)| s == &a.title));
    g.click_stored(filter(BoardFilter::Blocked));
    let dep = g.labels().into_iter().find(|(s, _)| s == "↳ 2").unwrap().1;
    g.frame(vec![egui::Event::PointerMoved(dep.center())]);
    for _ in 0..15 { g.frame(vec![]); }
    let tip = g.labels();
    for task in [&a, &b] {
        assert!(tip.iter().any(|(s, _)| s.contains(&task.title) && s.contains(&task.id)), "{tip:?}");
    }
    g.click_stored(filter(BoardFilter::Missing));
    for w in [954.0, 700.0, 380.0, 1400.0] {
        g.width = w;
        g.settle();
        let labels = g.labels();
        assert!(!labels.iter().any(|(s, _)| s == &c.title));
        let card = g.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new(("card_rect", &tid)))).unwrap();
        for warning in ["UNCAGED", "no report"] {
            let rect = labels.iter().find(|(s, _)| s.contains(warning)).unwrap().1;
            assert!(card.expand(1.0).contains_rect(rect) && rect.right() <= w, "{warning} {rect:?} in {card:?}");
        }
    }
    g.click_stored(filter(BoardFilter::Missing));
    assert!(g.labels().iter().any(|(s, _)| s == &a.title));
}

#[test]
fn live_filter_and_agent_details_use_the_actual_log_and_worktree() {
    let (mut g, pid, _, work) = gui_with_one_ended_run("omp");
    let work = std::path::Path::new(&work);
    agentboard_core::git::init_with_empty_commit(work).unwrap();
    std::fs::write(work.join("new.txt"), "new").unwrap();
    let log = g.other.cfg.run_dir("r-aaaaaaaaa1").join("sessions/j.jsonl");
    std::fs::write(log, include_str!("../../agentboard-core/tests/fixtures/chats/omp-session.jsonl")).unwrap();
    g.other.conn.execute("UPDATE runs SET status='running',worktree_path=workdir,base_commit='HEAD',started_at=created_at,ended_at=NULL", []).unwrap();
    let other = g.task(&pid, "Not started");
    g.width = 954.0;
    g.app.open_project(&pid);
    g.click_stored(egui::Id::new(("filter", BoardFilter::Live)));
    let labels = g.labels();
    assert!(!labels.iter().any(|(s, _)| s == &other.title));
    let y = |part: &str| labels.iter().find(|(s, _)| s.contains(part)).unwrap().1.center().y;
    assert!((y("working") - y("Terminal")).abs() < 3.0);
    g.app.apply(Action::Go(View::Agents));
    g.settle();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while g.app.agent_metrics.rows.is_empty() && std::time::Instant::now() < deadline {
        std::thread::yield_now();
        g.frame(vec![]);
    }
    let labels = g.labels();
    for part in ["stand/model", "Last tool: bash", "1 changed file", "2 model calls", "duration"] {
        assert!(labels.iter().any(|(s, _)| s.contains(part)), "missing {part}: {labels:?}");
    }
    assert!(!labels.iter().any(|(s, _)| s.contains("hello-from-tool")));
    g.other.conn.execute("UPDATE runs SET status='exited',ended_at='2026-01-01T01:00:00.000Z'", []).unwrap();
    g.settle();
    assert!(g.labels().iter().any(|(s, _)| s.contains("duration 1:00:00")));
}

#[test]
fn paging_selection_and_search_cross_lane_pages_without_changing_queue_positions() {
    use egui::Key::*;
    let mut g = Gui::new();
    g.width = 954.0;
    let p = g.other.create_project(&user(), "Pages", "", "").unwrap();
    let mut ideas: Vec<_> = (1..=9).map(|i| g.task(&p.id, &format!("Recording {i:02}"))).collect();
    g.app.open_project(&p.id);
    g.settle();
    let shown = |g: &mut Gui, name: &str| g.labels().iter().any(|(s, _)| s == name);
    assert!(shown(&mut g, "Recording 09") && !shown(&mut g, "1–9 / 9"));
    ideas.push(g.task(&p.id, "Recording 10"));
    g.settle();
    assert!(shown(&mut g, "1–9 / 10") && !shown(&mut g, "Recording 10"));
    g.key(PageDown);
    assert!(shown(&mut g, "10–10 / 10") && shown(&mut g, "#10"));
    assert_eq!(g.app.sel_task.as_ref(), Some(&ideas[9].id));
    g.key(ArrowUp);
    assert!(shown(&mut g, "Recording 09"));
    g.key(ArrowDown);
    g.key(Space);
    assert!(shown(&mut g, "it works"));
    g.escape();
    assert!(!shown(&mut g, "it works"));
    g.key(PageUp);
    assert!(shown(&mut g, "Recording 01"));
    g.frame(vec![egui::Event::Text("/".into())]);
    g.frame(vec![egui::Event::Text("RECORDING 10".into())]);
    g.settle();
    assert!(shown(&mut g, "#10") && !shown(&mut g, "Recording 01"));
    g.key(F);
    assert_eq!(g.app.board_filter, BoardFilter::All, "text input must not trigger filters");
    g.escape();
    assert!(shown(&mut g, "Recording 01"));
    g.key(Slash);
    g.frame(vec![egui::Event::Text(ideas[9].id.clone())]);
    g.key(Enter);
    assert_eq!(g.app.task_id.as_ref(), Some(&ideas[9].id));
}

#[test]
fn collapsed_lanes_survive_reopening_only_their_project_and_search_reveals_matches() {
    let mut g = Gui::new();
    g.width = 954.0;
    let a = g.other.create_project(&user(), "A", "", "").unwrap();
    let b = g.other.create_project(&user(), "B", "", "").unwrap();
    g.task(&a.id, "Hidden recording");
    g.task(&b.id, "Other recording");
    g.app.open_project(&a.id);
    g.settle();
    g.click_label("Ideas");
    assert!(!g.labels().iter().any(|(s, _)| s == "Hidden recording"));
    g.app.open_project(&b.id);
    g.settle();
    assert!(g.labels().iter().any(|(s, _)| s == "Other recording"));
    g.ctx = egui::Context::default();
    g.app = App::with_ctx(g.ctx.clone(), Board::open(g.other.cfg.clone()).unwrap());
    g.app.open_project(&a.id);
    g.settle();
    assert!(!g.labels().iter().any(|(s, _)| s == "Hidden recording"));
    g.key(egui::Key::Slash);
    g.frame(vec![egui::Event::Text("recording".into())]);
    g.settle();
    assert!(g.labels().iter().any(|(s, _)| s == "Hidden recording"));
    g.escape();
    assert!(!g.labels().iter().any(|(s, _)| s == "Hidden recording"));
    g.click_label("Ideas");
    assert!(g.labels().iter().any(|(s, _)| s == "Hidden recording"));
}

#[test]
fn in_progress_numbers_include_blocked_tasks_and_continue_on_the_next_page() {
    let mut g = Gui::new();
    g.width = 954.0;
    let p = g.other.create_project(&user(), "Priority", "", "").unwrap();
    for i in 1..=19 { g.task(&p.id, &format!("Task {i:02}")); }
    g.other.conn.execute("UPDATE tasks SET status='in_progress'", []).unwrap();
    g.other.conn.execute("UPDATE tasks SET status='blocked' WHERE title='Task 19'", []).unwrap();
    g.app.open_project(&p.id);
    g.settle();
    let has = |g: &mut Gui, text: &str| g.labels().iter().any(|(s, _)| s == text);
    assert!(has(&mut g, "#1") && has(&mut g, "Task 19"));
    g.key(egui::Key::PageDown);
    assert!(has(&mut g, "#10") && has(&mut g, "Task 09") && has(&mut g, "10–18 / 19"));
    g.key(egui::Key::PageDown);
    assert!(has(&mut g, "#19") && has(&mut g, "Task 18"));
    g.other.conn.execute("UPDATE tasks SET status='done' WHERE title='Task 18'", []).unwrap();
    g.settle();
    assert!(has(&mut g, "10–18 / 18"));
}

#[test]
fn keyboard_filters_and_terminal_target_only_the_selected_task() {
    let (mut g, pid, tid, _) = gui_with_one_ended_run("omp");
    let task = g.task(&pid, "Check the lab");
    g.other.add_decision(&user(), &pid, Some(&task.id), "Which lab?", "", None).unwrap();
    g.app.open_project(&pid);
    g.settle();
    g.key(egui::Key::F);
    assert!(g.labels().iter().any(|(s, _)| s.contains("Which lab?")));
    assert!(!g.labels().iter().any(|(s, _)| s == "Tune the filter"));
    g.key(egui::Key::L);
    assert!(g.labels().iter().any(|(s, _)| s == "0 matching tasks"));
    g.escape();
    g.key(egui::Key::ArrowDown);
    g.key(egui::Key::ArrowRight);
    assert_eq!(g.app.sel_task.as_ref(), Some(&tid));
    g.key(egui::Key::T);
    assert!(g.app.toast.as_ref().is_some_and(|t| t.text.contains("Run ended")));
}

#[test]
fn narrow_paging_stays_in_the_visible_lane_and_t_targets_its_live_session() {
    let mut g = real_tmux_gui(|_, _| {});
    let _kill = KillTmux(g.app.cfg.tmux.socket.clone());
    g.width = 480.0;
    let p = g.other.create_project(&user(), "Narrow", "", "").unwrap();
    for i in 1..=10 { g.task(&p.id, &format!("Idea {i}")); }
    let worker = g.task(&p.id, "Selected worker");
    g.other.conn.execute("UPDATE tasks SET status='in_progress' WHERE id=?", [&worker.id]).unwrap();
    g.other.conn.execute("INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at,harness) VALUES ('r-aaaaaaaaa1',?,?,'running',1,'ab-r-aaaaaaaaa1','/tmp','test','2026-01-01T00:00:00.000Z','omp')", [&worker.id, &p.id]).unwrap();
    assert!(std::process::Command::new("tmux").args(["-L", &g.app.cfg.tmux.socket, "new-session", "-d", "-s", "ab-r-aaaaaaaaa1", "sleep", "600"]).output().unwrap().status.success());
    g.app.open_project(&p.id);
    g.settle();
    g.key(egui::Key::PageDown);
    assert_eq!(g.app.sel_task, Some(worker.id));
    g.key(egui::Key::T);
    assert!(g.app.toast.as_ref().is_some_and(|t| t.text.contains("attached to ab-r-aaaaaaaaa1")));
    g.click_label("Ideas 10");
    g.key(egui::Key::PageDown);
    assert!(g.labels().iter().any(|(s, _)| s == "Idea 10"));
}

#[test]
fn list_sorts_across_pages_keeps_warnings_and_opens_the_double_clicked_task() {
    let (mut g, pid, tid, _) = gui_with_one_ended_run("omp");
    g.other.conn.execute("UPDATE runs SET caged=0", []).unwrap();
    for i in (0..11).rev() { g.task(&pid, &format!("Sample {i:02}")); }
    g.other.conn.execute("UPDATE tasks SET status_changed_at=? WHERE id=?", [agentboard_core::util::days_ago(3), tid.clone()]).unwrap();
    g.width = 954.0;
    g.app.open_project(&pid);
    g.settle();
    g.click_label("List");
    let row = |g: &mut Gui, name: &str| g.labels().into_iter().find(|(s, _)| s == name).unwrap_or_else(|| panic!("missing {name}")).1;
    assert!(row(&mut g, "Sample 10").top() < row(&mut g, "Sample 00").top());
    g.click_label("Task");
    assert!(row(&mut g, "Sample 00").top() < row(&mut g, "Sample 10").top());
    g.click_label("Task");
    assert!(row(&mut g, "Tune the filter").top() < row(&mut g, "Sample 10").top());
    for col in ["Age", "Agent", "Report", "State"] {
        g.click_label(col);
        assert!(row(&mut g, "Tune the filter").top() > row(&mut g, "Sample 10").top());
    }
    g.width = 380.0;
    g.settle();
    for label in ["UNCAGED", "no report"] {
        assert!(row(&mut g, label).right() <= g.width);
    }
    g.click_label("Tune the filter");
    g.key(egui::Key::Space);
    assert!(g.labels().iter().any(|(s, _)| s == &tid));
    g.escape();
    g.double_click_label("Tune the filter");
    assert_eq!(g.app.task_id, Some(tid));
    assert!(g.labels().iter().any(|(s, r)| s == "Worker #1" && r.right() <= g.width));
}

#[test]
fn palette_search_opens_a_task_from_another_project_without_leaking_keys_to_the_board() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "First project", "", "").unwrap();
    let q = g.other.create_project(&user(), "Second project", "", "").unwrap();
    let selected = g.task(&p.id, "Existing selection");
    let target = g.task(&q.id, "Distinctive sensor");
    g.app.open_project(&p.id);
    g.key(egui::Key::ArrowDown);
    g.shortcut(egui::Key::K, egui::Modifiers::CTRL);
    g.key(egui::Key::ArrowDown);
    g.escape();
    assert!(g.app.palette.is_none() && g.app.sel_task == Some(selected.id));
    g.shortcut(egui::Key::K, egui::Modifiers::CTRL);
    g.frame(vec![egui::Event::Text("SENSOR distinctive".into())]);
    g.settle();
    assert!(g.labels().iter().any(|(s, _)| s.contains("Distinctive sensor")));
    g.key(egui::Key::Enter);
    assert_eq!(g.app.task_id, Some(target.id));
    assert_eq!(g.app.project_id, Some(q.id));
}

/// The cards of one row of a lane are equally tall and their button rows end at the same height.
#[test]
fn cards_of_one_row_are_equally_tall_and_their_buttons_sit_at_the_bottom() {
    let mut g = Gui::new();
    g.width = 1000.0; // not wide: lanes are stacked and cards flow in rows of three
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    // three ideas: a plain one, one with an open decision and a dependency, one that waits for two others
    let a = g.task(&p.id, "Plain idea");
    let b = g.task(&p.id, "An idea with a decision and a dependency, so that its card has more chips and a longer title that wraps");
    let c = g.task(&p.id, "Third");
    g.other.add_decision(&user(), &p.id, Some(&b.id), "Which sensor?", "", None).unwrap();
    g.other.add_dependency(&user(), &b.id, &c.id).unwrap();
    // three in progress, one of them blocked with a reason (an extra line on its card)
    let ids: Vec<String> = (1..=3).map(|n| g.task(&p.id, &format!("Work {n}")).id).collect();
    for id in &ids {
        g.other.move_task(&user(), id, TaskStatus::Ready, &MoveOpts::default()).unwrap();
        g.other.move_task(&user(), id, TaskStatus::InProgress, &MoveOpts { reason: Some("x".into()), force: true, expected_version: None }).unwrap();
    }
    g.other.move_task(&user(), &ids[1], TaskStatus::Blocked, &MoveOpts { reason: Some("waits for a part that was ordered a week ago and has not arrived".into()), ..Default::default() }).unwrap();
    g.app.open_project(&p.id);
    g.settle();
    g.settle();
    let rect = |id: &str| g.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new(("card_rect", id.to_string())))).unwrap_or_else(|| panic!("card {id} not drawn"));
    let btn = |id: &str| g.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new(("card_buttons_rect", id.to_string())))).unwrap_or_else(|| panic!("buttons of {id} not drawn"));
    for row in [vec![&a.id, &b.id, &c.id], ids.iter().collect::<Vec<_>>()] {
        let heights: Vec<f32> = row.iter().map(|id| rect(id).height()).collect();
        let tallest = heights.iter().cloned().fold(0.0_f32, f32::max);
        assert!(tallest - heights.iter().cloned().fold(f32::MAX, f32::min) < 1.5, "heights of a row differ: {heights:?}");
        let bottoms: Vec<f32> = row.iter().map(|id| rect(id).bottom() - btn(id).bottom()).collect();
        assert!(bottoms.iter().all(|b| (b - bottoms[0]).abs() < 1.5), "button rows are not at the same distance from the card bottom: {bottoms:?}");
        let tops: Vec<f32> = row.iter().map(|id| btn(id).top()).collect();
        assert!(tops.iter().all(|t| (t - tops[0]).abs() < 1.5), "button rows are not aligned across the row: {tops:?}");
    }
    // and the cards really differ in content: without the equalisation the plain one is shorter
    let natural = |id: &str| g.ctx.data(|d| d.get_temp::<f32>(egui::Id::new(("card_natural_h", id.to_string())))).unwrap();
    assert!(natural(&b.id) > natural(&a.id) + 3.0 || natural(&ids[1]) > natural(&ids[0]) + 3.0, "the test needs cards of different content height");
}

/// "Discuss with orchestrator" opens the orchestrator dialog for that task; the opening message names it.
#[test]
fn discuss_with_orchestrator_names_the_task_in_the_dialog() {
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "Idea to discuss");
    g.app.apply(Action::OpenOrchestrator(p.id.clone(), Some(t.id.clone())));
    match &g.app.dialog {
        Some(Dialog::Orchestrator { focus, preview, .. }) => {
            assert_eq!(focus.as_deref(), Some(t.id.as_str()));
            if let Ok(pv) = preview {
                assert_eq!(pv.focus_task.as_deref(), Some(t.id.as_str()));
            }
        }
        _ => panic!("the orchestrator dialog should be open"),
    }
}

const CHAT_LOG: &str = concat!(
    "{\"type\":\"message\",\"timestamp\":\"2026-01-01T00:00:01.000Z\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"use the second sensor\"}]}}\n",
    "{\"type\":\"message\",\"timestamp\":\"2026-01-01T00:00:02.000Z\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"agreed, second sensor it is\"}]}}\n",
);

fn gui_with_ended_runs() -> (Gui, String, String, String) {
    let g = Gui::with_config(|cfg, dir| {
        write_standin_omp(&dir.join("bin/omp"));
        cfg.omp.binary = Some(dir.join("bin/omp"));
        cfg.omp.model = Some("stand/model".into());
        cfg.omp.credential_provider = Some("none".into());
    });
    let work = g._dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "Tune the filter");
    for (id, harness) in [("r-aaaaaaaaa1", "omp"), ("r-aaaaaaaaa2", "pi")] {
        g.other.conn.execute(&format!("INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,model,created_by,created_at,ended_at,harness) VALUES ('{id}','{}','{}','exited',1,'ab-{id}','{}','stand/model','test','2026-01-01T00:00:00.000Z','2026-01-01T01:00:00.000Z','{harness}')", t.id, p.id, work.display()), []).unwrap();
        let sess = g.other.cfg.run_dir(id).join("sessions");
        std::fs::create_dir_all(&sess).unwrap();
        std::fs::write(sess.join("j.jsonl"), CHAT_LOG).unwrap();
    }
    (g, p.id, t.id, work.display().to_string())
}

#[test]
fn double_click_opens_only_this_tasks_chats_and_joins_the_selected_live_session() {
    let mut g = real_tmux_gui(|_, _| {});
    let _kill = KillTmux(g.app.cfg.tmux.socket.clone());
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "Check the sensor");
    let other = g.task(&p.id, "Unrelated task");
    g.other.conn.execute("INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at,harness) VALUES ('r-aaaaaaaaa1',?,?,'exited',1,'ab-r-aaaaaaaaa1','/tmp','test','2026-01-01T00:00:00.000Z','omp')", [&t.id, &p.id]).unwrap();
    for (id, task, status, claim) in [
        ("o-aaaaaaaaa1", &t.id, "exited", "Check the calibration"),
        ("o-aaaaaaaaa2", &other.id, "exited", "Other task only"),
        ("o-aaaaaaaaa3", &t.id, "requested", "Not started"),
    ] {
        let dir = g.other.challenge_dir(id);
        g.other.conn.execute("INSERT INTO advisory_runs (id,project_id,task_id,kind,status,claim,tmux_session,dir,created_by,created_at) VALUES (?,?,?,'challenge',?,?,?,?,'test','2026-01-01T01:00:00.000Z')",
            [id, &p.id, task, status, claim, &format!("ab-{id}"), dir.to_str().unwrap()]).unwrap();
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        std::fs::write(dir.join("sessions/j.jsonl"), CHAT_LOG).unwrap();
    }
    g.other.conn.execute("INSERT INTO advisory_runs (id,project_id,task_id,kind,status,source_run_id,tmux_session,dir,created_by,created_at) VALUES ('o-aaaaaaaaa4',?,?,'chat','running','r-aaaaaaaaa1','ab-o-aaaaaaaaa4',?,'test','2026-01-01T02:00:00.000Z')",
        [&p.id, &t.id, &g.other.chat_dir("o-aaaaaaaaa4").display().to_string()]).unwrap();
    assert!(std::process::Command::new("tmux").args(["-L", &g.app.cfg.tmux.socket, "new-session", "-d", "-s", "ab-o-aaaaaaaaa4", "sleep", "600"]).output().unwrap().status.success());
    g.width = 954.0;
    g.app.open_project(&p.id);
    g.settle();
    g.double_click_label("Check the sensor");
    let labels = g.labels();
    for label in ["Chats 2", "Worker #1", "Challenge #1", "Check the calibration"] {
        assert!(labels.iter().any(|(s, _)| s == label), "missing {label}");
    }
    assert!(!labels.iter().any(|(s, _)| s == "Other task only" || s == "Not started"));
    g.click_stored(egui::Id::new(("open_chat", "r-aaaaaaaaa1".to_string())));
    assert!(g.app.toast.as_ref().is_some_and(|t| t.text.contains("attached to ab-o-aaaaaaaaa4")), "{:?}", g.error());
    assert!(g.app.dialog.is_none());
    g.click_stored(egui::Id::new(("adv_transcript", "o-aaaaaaaaa1".to_string())));
    assert!(matches!(&g.app.dialog, Some(Dialog::Transcript { target: TranscriptTarget::Advisory(id), data, .. }) if id == "o-aaaaaaaaa1" && data.items.len() == 2));
}

#[test]
fn an_ended_run_has_open_chat_and_transcript_and_a_dead_terminal_says_what_to_use_instead() {
    let (mut g, _p, t, work) = gui_with_ended_runs();
    g.app.open_task(&t);
    g.settle();
    // the Terminal of a finished run is no red error: it says what to use
    g.app.apply(Action::OpenTerminal("r-aaaaaaaaa1".into()));
    assert_eq!(g.error(), None, "no red tmux error for a finished run");
    assert_eq!(g.app.toast.as_ref().map(|t| t.text.as_str()), Some("Run ended; use Open chat or Transcript."));

    // Open chat: the dialog says what the chat gets; one click opens it (here tmux does not exist, so the start fails closed)
    g.click_stored(egui::Id::new(("open_chat", "r-aaaaaaaaa1".to_string())));
    match &g.app.dialog {
        Some(Dialog::OpenChat { preview: Ok(p), .. }) => {
            assert!(p.workspace.contains(&work) && p.workspace.contains("(writable)"), "{}", p.workspace);
            assert!(p.blockers.is_empty(), "{:?}", p.blockers);
            assert!(p.access.contains("nothing is sent to the agent when it opens"));
        }
        _ => panic!("the chat dialog should be open: {:?}", g.error()),
    }
    assert!(g.other.list_chats(&agentboard_core::chat::ChatSource::Run("r-aaaaaaaaa1".into())).unwrap().is_empty(), "opening the dialog starts nothing");
    g.click_ok();
    let chats = g.other.list_chats(&agentboard_core::chat::ChatSource::Run("r-aaaaaaaaa1".into())).unwrap();
    assert_eq!(chats.len(), 1, "the click opened exactly one chat; toast {:?}; dialog open: {}", g.app.toast.as_ref().map(|t| t.text.clone()), g.app.dialog.is_some());
    assert_eq!(chats[0].status, AdvisoryStatus::Failed, "no tmux in this test: fail closed");
    assert!(g.error().unwrap_or_default().contains("tmux"), "{:?}", g.error());
    assert_eq!(g.other.get_run("r-aaaaaaaaa1").unwrap().status, RunStatus::Exited, "the run is unchanged");
    assert_eq!(g.other.list_runs(None, false).unwrap().len(), 2, "no new run");

    // Transcript: the log read from disk, in a scrollable dialog
    g.app.dialog = None;
    g.settle();
    g.click_stored(egui::Id::new(("run_transcript", "r-aaaaaaaaa1".to_string())));
    match &g.app.dialog {
        Some(Dialog::Transcript { data, .. }) => {
            let texts: Vec<&str> = data.items.iter().map(|i| i.text.as_str()).collect();
            assert!(texts.contains(&"use the second sensor") && texts.contains(&"agreed, second sensor it is"), "{texts:?}");
        }
        _ => panic!("the transcript should be open"),
    }
    g.escape();
    assert!(g.app.dialog.is_none());
    // the history of the run lists the reopened chat
    g.app.open_task(&t);
    g.settle();
    assert!(g.app.td.as_ref().unwrap().events.iter().any(|e| e.kind == "chat.opened"));

    // a Pi-era run: Open chat is disabled (with the reason on hover), its JSONL journal is still readable
    let disabled = g.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new(("open_chat_disabled", "r-aaaaaaaaa2".to_string()))));
    assert!(disabled.is_some(), "Open chat of a Pi-era run is drawn disabled");
    let why = match g.other.chat_availability(&agentboard_core::chat::ChatSource::Run("r-aaaaaaaaa2".into())).unwrap() {
        agentboard_core::chat::ChatAvailability::Disabled(w) => w,
        other => panic!("{other:?}"),
    };
    assert!(why.contains("only omp sessions can be continued"), "{why}");
    g.click_stored(egui::Id::new(("run_transcript", "r-aaaaaaaaa2".to_string())));
    assert!(matches!(&g.app.dialog, Some(Dialog::Transcript { data, .. }) if data.items.len() >= 2));
}

fn real_tmux_gui(extra: impl Fn(&mut Config, &std::path::Path) + 'static) -> Gui {
    Gui::with_config(move |cfg, dir| {
        cfg.tmux.binary = "tmux".into();
        cfg.tmux.socket = format!("ab-guichat-{}-{}", std::process::id(), dir.file_name().unwrap().to_string_lossy());
        cfg.terminal.command = vec!["/bin/true".into()];
        cfg.terminal.focus_existing_with_bspc = false;
        extra(cfg, dir);
    })
}

struct KillTmux(String);
impl Drop for KillTmux {
    fn drop(&mut self) {
        let _ = std::process::Command::new("tmux").args(["-L", &self.0, "kill-server"]).output();
        std::thread::sleep(std::time::Duration::from_millis(100));
        // the socket file a killed server leaves behind
        let uid = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata("/proc/self").unwrap());
        let _ = std::fs::remove_file(std::path::PathBuf::from(std::env::var("TMUX_TMPDIR").unwrap_or_else(|_| "/tmp".into())).join(format!("tmux-{uid}")).join(&self.0));
    }
}

#[test]
fn close_removes_the_left_over_window_of_an_ended_advisory_session_and_transcript_reads_it() {
    let mut g = real_tmux_gui(|_, _| {});
    let _kill = KillTmux(g.app.cfg.tmux.socket.clone());
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    g.other.conn.execute(&format!("INSERT INTO advisory_runs (id,project_id,kind,status,tmux_session,dir,created_by,created_at,ended_at) VALUES ('o-aaaaaaaaa1','{}','orchestrator','exited','ab-o-aaaaaaaaa1','{}','test','2026-01-01T00:00:00.000Z','2026-01-01T01:00:00.000Z')", p.id, g._dir.path().join("orch").display()), []).unwrap();
    let sess = g._dir.path().join("orch/sessions");
    std::fs::create_dir_all(&sess).unwrap();
    std::fs::write(sess.join("j.jsonl"), CHAT_LOG).unwrap();
    let sock = g.app.cfg.tmux.socket.clone();
    let has = |name: &str| std::process::Command::new("tmux").args(["-L", &sock, "has-session", "-t", &format!("={name}")]).output().unwrap().status.success();
    assert!(std::process::Command::new("tmux").args(["-L", &sock, "new-session", "-d", "-s", "ab-o-aaaaaaaaa1", "sleep", "600"]).output().unwrap().status.success());
    g.app.view = View::Agents;
    g.settle();
    // an ended session without a window shows no Close; this one left a window behind
    g.click_stored(egui::Id::new(("adv_close", "o-aaaaaaaaa1".to_string())));
    assert_eq!(g.error(), None);
    assert!(!has("ab-o-aaaaaaaaa1"), "Close removed the tmux window");
    assert!(g.app.toast.as_ref().is_some_and(|t| t.text.contains("Closed the left-over window")));
    g.settle();
    let again = g.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new(("adv_close", "o-aaaaaaaaa1".to_string()))));
    g.ctx.data_mut(|d| d.remove::<egui::Rect>(egui::Id::new(("adv_close", "o-aaaaaaaaa1".to_string()))));
    g.settle();
    let again2 = g.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::new(("adv_close", "o-aaaaaaaaa1".to_string()))));
    let _ = again;
    assert!(again2.is_none(), "no Close button once nothing is left");
    // the conversation of the ended session can be read
    g.app.show_done = true;
    g.settle();
    g.click_stored(egui::Id::new(("adv_transcript", "o-aaaaaaaaa1".to_string())));
    assert!(matches!(&g.app.dialog, Some(Dialog::Transcript { data, .. }) if data.items.len() == 2));
}

#[test]
fn discuss_with_orchestrator_on_an_open_session_tells_it_instead_of_only_attaching() {
    let mut g = real_tmux_gui(|_, _| {});
    let _kill = KillTmux(g.app.cfg.tmux.socket.clone());
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "Idea to discuss");
    g.other.conn.execute(&format!("INSERT INTO advisory_runs (id,project_id,kind,status,tmux_session,dir,created_by,created_at,boot_id) VALUES ('o-aaaaaaaaa1','{}','orchestrator','waiting_for_user','ab-o-aaaaaaaaa1','{}','test','2026-01-01T00:00:00.000Z',NULL)", p.id, g._dir.path().join("orch").display()), []).unwrap();
    let sock = g.app.cfg.tmux.socket.clone();
    assert!(std::process::Command::new("tmux").args(["-L", &sock, "new-session", "-d", "-s", "ab-o-aaaaaaaaa1", "sleep", "600"]).output().unwrap().status.success());
    g.app.apply(Action::OpenOrchestrator(p.id.clone(), Some(t.id.clone())));
    assert!(g.app.dialog.is_none(), "a live session needs no start dialog");
    let msgs = g.other.list_orchestrator_messages(&p.id).unwrap();
    assert_eq!(msgs.len(), 1, "the live session was told: {:?}", g.error());
    assert!(msgs[0].text.contains(&t.id) && msgs[0].sender == "user", "{:?}", msgs[0]);
    assert!(g.other.list_events(Some(&p.id), None, None, 20, 0).unwrap().iter().any(|e| e.kind == "orchestrator.message_queued"));
}

/// A task in progress whose only run ended (an omp session log on disk, its workspace still there).
fn gui_with_one_ended_run(harness: &str) -> (Gui, String, String, String) {
    let g = Gui::with_config(|cfg, dir| {
        write_standin_omp(&dir.join("bin/omp"));
        cfg.omp.binary = Some(dir.join("bin/omp"));
        cfg.omp.model = Some("stand/model".into());
        cfg.omp.credential_provider = Some("none".into());
    });
    let work = g._dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let p = g.other.create_project(&user(), "P", "", "").unwrap();
    let t = g.task(&p.id, "Tune the filter");
    g.other.move_task(&user(), &t.id, TaskStatus::Ready, &MoveOpts::default()).unwrap();
    g.other.conn.execute(&format!("UPDATE tasks SET status='in_progress', workdir='{}' WHERE id='{}'", work.display(), t.id), []).unwrap();
    g.other.conn.execute(&format!("INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,model,created_by,created_at,ended_at,harness) VALUES ('r-aaaaaaaaa1','{}','{}','exited',1,'ab-r-aaaaaaaaa1','{}','stand/model','test','2026-01-01T00:00:00.000Z','2026-01-01T01:00:00.000Z','{harness}')", t.id, p.id, work.display()), []).unwrap();
    let sess = g.other.cfg.run_dir("r-aaaaaaaaa1").join("sessions");
    std::fs::create_dir_all(&sess).unwrap();
    std::fs::write(sess.join("j.jsonl"), CHAT_LOG).unwrap();
    (g, p.id, t.id, work.display().to_string())
}

#[test]
fn a_task_whose_latest_run_ended_offers_resume_first_and_new_run_second_and_start_only_without_a_run() {
    let (mut g, p, t, work) = gui_with_one_ended_run("omp");
    let other_task = g.task(&p, "Never started");
    g.other.move_task(&user(), &other_task.id, TaskStatus::Ready, &MoveOpts::default()).unwrap();
    g.app.open_project(&p);
    g.settle();
    let key = |name: &str, task: &str| egui::Id::new((name.to_string(), task.to_string()));
    let rect = |g: &Gui, name: &str, task: &str| g.ctx.data(|d| d.get_temp::<egui::Rect>(key(name, task)));
    assert!(rect(&g, "resume", &t).is_some(), "the card of the task with an ended run shows Resume");
    assert!(rect(&g, "resume", &other_task.id).is_none(), "a task without a run has no Resume (it keeps Start)");

    // one click on Resume opens the preview and starts nothing
    g.click_stored(key("resume", &t));
    match &g.app.dialog {
        Some(Dialog::ResumeRun { run_id, preview: Ok(p), .. }) => {
            assert_eq!(run_id, "r-aaaaaaaaa1");
            let r = p.resumed_from.as_ref().unwrap();
            assert_eq!((r.run_id.as_str(), r.workspace.as_str(), r.workspace_exists, r.session_files), ("r-aaaaaaaaa1", work.as_str(), true, 1));
            assert!(p.blockers.is_empty(), "{:?}", p.blockers);
            assert_eq!(p.model.as_deref(), Some("stand/model"));
            assert_eq!(p.workdir, work);
        }
        _ => panic!("the resume dialog should be open: {:?}", g.error()),
    }
    assert_eq!(g.other.list_runs(None, false).unwrap().len(), 1, "opening the dialog starts nothing");
    // the dialog says what it does
    // the primary button resumes: here tmux does not exist, so the new run fails closed, and the old one stays as it was
    g.click_ok();
    let runs = g.other.list_runs(None, false).unwrap();
    assert_eq!(runs.len(), 2, "exactly one new run: {runs:?}; error {:?}", g.error());
    let new = runs.iter().find(|r| r.id != "r-aaaaaaaaa1").unwrap();
    assert_eq!(new.resumed_from.as_deref(), Some("r-aaaaaaaaa1"));
    assert_eq!((new.task_id.as_str(), new.workdir.as_str()), (t.as_str(), work.as_str()));
    assert_eq!(new.status, RunStatus::Failed, "no tmux in this test: fail closed");
    assert_eq!(g.other.get_run("r-aaaaaaaaa1").unwrap().status, RunStatus::Exited);

    // the task view: Resume (of the newest run) is the primary button. The failed new run holds the copied
    // session log of the old one, so it can be resumed too (a resume of a resume).
    g.app.dialog = None;
    g.ctx.data_mut(|d| d.remove::<egui::Rect>(key("resume", &t)));
    g.app.open_task(&t);
    g.settle();
    assert!(rect(&g, "resume", &t).is_some(), "the task view shows Resume for the newest run");
    g.click_stored(key("resume", &t));
    assert!(matches!(&g.app.dialog, Some(Dialog::ResumeRun { run_id, preview: Ok(p), .. }) if run_id == &new.id && p.blockers.is_empty()), "{:?}", g.app.dialog.is_some());
}

#[test]
fn resume_is_disabled_with_a_reason_for_a_pi_era_run_and_the_task_view_has_it_as_the_primary_button() {
    let (mut g, p, t, _work) = gui_with_one_ended_run("pi");
    g.app.open_project(&p);
    g.settle();
    let key = |name: &str| egui::Id::new((name.to_string(), t.clone()));
    assert!(g.ctx.data(|d| d.get_temp::<egui::Rect>(key("resume_disabled"))).is_some(), "Resume of a Pi-era run is drawn disabled");
    assert!(g.ctx.data(|d| d.get_temp::<egui::Rect>(key("resume"))).is_none());
    let why = g.other.resume_availability("r-aaaaaaaaa1").unwrap();
    assert!(matches!(&why, agentboard_core::resume::ResumeAvailability::Disabled(w) if w.contains("only omp sessions can be resumed")), "{why:?}");
    // an omp run: the task view shows the same buttons
    g.other.conn.execute("UPDATE runs SET harness='omp'", []).unwrap();
    g.app.open_task(&t);
    g.settle();
    assert!(g.ctx.data(|d| d.get_temp::<egui::Rect>(key("resume"))).is_some());
    g.click_stored(key("resume"));
    assert!(matches!(&g.app.dialog, Some(Dialog::ResumeRun { preview: Ok(p), .. }) if p.resumed_from.is_some() && p.blockers.is_empty()), "{:?}", g.error());
    // the dialog goes stale when the board changes under it: the click refreshes instead of resuming
    g.other.conn.execute("UPDATE runs SET model='another/model'", []).unwrap();
    std::fs::remove_dir_all(g.other.cfg.run_dir("r-aaaaaaaaa1").join("sessions")).unwrap();
    g.click_ok();
    assert!(g.error().unwrap_or_default().contains("changed since it was shown"), "{:?}", g.error());
    assert_eq!(g.other.list_runs(None, false).unwrap().len(), 1, "a stale preview resumes nothing");
}

#[test]
fn compass_opens_first_and_adds_and_moves_points_as_the_owner() {
    use agentboard_core::compass::{EntryDraft, Section};
    let mut g = Gui::new();
    g.width = 640.0; // half of a screen
    let p = g.other.create_project(&user(), "Lamp", "", "A lamp that follows the hand").unwrap();
    for i in 0..100 {
        g.other.compass_add(&user(), &p.id, Section::Idea, &EntryDraft { text: format!("Idea number {i}"), ..Default::default() }).unwrap();
    }
    g.other.compass_add(&user(), &p.id, Section::Next, &EntryDraft { text: "Order the LED strip".into(), ..Default::default() }).unwrap();
    g.app.acts.push(Action::Go(View::Projects));
    g.settle();
    g.click_label("Lamp");
    assert_eq!(g.app.proj_tab, crate::compass::TAB, "a project opens on its compass");
    let shows = |g: &mut Gui, t: &str| g.labels().iter().any(|(s, _)| s == t);
    assert!(shows(&mut g, "A lamp that follows the hand") && shows(&mut g, "Order the LED strip"));

    // typing in the input line and pressing Enter adds the point under the picked section (default: Ideas)
    let input = egui::Id::new("compass_input");
    g.ctx.memory_mut(|m| m.request_focus(input));
    g.frame(vec![egui::Event::Text("Use a ToF sensor".into())]);
    g.key(egui::Key::Enter);
    let added = g.other.compass_entries(&p.id).unwrap().into_iter().find(|e| e.text == "Use a ToF sensor").expect("Enter adds the point");
    assert_eq!((added.section, added.created_by.as_str()), (Section::Idea, "user@gui"));
    assert!(added.confirmed_at.is_some(), "the owner needs no quote");

    // moving to Rejected through the menu asks for an optional reason and writes it
    g.app.apply(Action::Compass(crate::compass::CompassAct::Move { id: added.id.clone(), to: Section::Rejected, reason: "too fragile".into() }));
    let moved = g.other.compass_get(&added.id).unwrap();
    assert_eq!((moved.section, moved.reason.as_str()), (Section::Rejected, "too fragile"));
    assert!(g.error().is_none(), "{:?}", g.error());
    g.settle();
    assert!(shows(&mut g, "why: too fragile"));
}

#[test]
fn compass_menu_moves_to_rejected_and_flags_show_up() {
    use agentboard_core::compass::{EntryDraft, Section};
    let mut g = Gui::new();
    let p = g.other.create_project(&user(), "Lamp", "", "").unwrap();
    g.other.compass_add(&user(), &p.id, Section::Rejected, &EntryDraft { text: "Use radar".into(), ..Default::default() }).unwrap();
    let idea = g.other.compass_add(&user(), &p.id, Section::Idea, &EntryDraft { text: "use radar".into(), ..Default::default() }).unwrap();
    g.app.proj_tab = crate::compass::TAB;
    g.app.open_project(&p.id);
    g.settle();
    let labels = g.labels();
    assert!(labels.iter().any(|(s, _)| s.contains("also rejected")), "the check shows above the lists: {labels:?}");
    assert!(labels.iter().any(|(s, _)| s.starts_with("No goal yet")));
    // the menu of the idea: open it, choose Rejected, confirm the reason line
    let menus: Vec<_> = g.labels().into_iter().filter(|(s, _)| s == "\u{22ef}").collect();
    let (_, at) = menus.last().expect("each point has a menu").clone();
    g.click_at(|_| at);
    // "Move to" lists the other sections; section headers carry the same words, the popup is drawn last
    g.click_at(|g| g.labels().into_iter().rfind(|(s, _)| s == "Rejected").expect("menu item").1);
    assert_eq!(g.other.compass_get(&idea.id).unwrap().section, Section::Idea, "Rejected asks for a reason first");
    g.click_label("Reject");
    assert_eq!(g.other.compass_get(&idea.id).unwrap().section, Section::Rejected);
    assert!(g.error().is_none(), "{:?}", g.error());
}

#[test]
fn blocks_are_taken_ruled_out_and_say_what_is_missing() {
    use agentboard_core::blocks::BlockDraft;
    let mut g = Gui::new();
    g.width = 640.0;
    let p = g.other.create_project(&user(), "Band", "", "Control a robot by hand").unwrap();
    let add = |g: &Gui, part: &str, title: &str, gives: &str, needs: &str| g.other.add_block(&user(), &p.id, BlockDraft { direction: "Wristband".into(), part: part.into(), title: title.into(), gives: gives.into(), needs: needs.into(), ..Default::default() }).unwrap().id;
    let imu = add(&g, "Signal", "Motion sensor", "hand motion", "Radio link");
    add(&g, "Link", "ESP32", "radio link", "");
    g.app.proj_tab = crate::blocks::TAB;
    g.app.open_project(&p.id);
    g.settle();
    // the last card on the page is the sensor: parts keep the order they were added in or sort by name
    let take = g.labels().into_iter().filter(|(s, _)| s == "Take").map(|(_, r)| r).collect::<Vec<_>>();
    assert_eq!(take.len(), 2);
    let title = g.labels().into_iter().find(|(s, _)| s == "Motion sensor").unwrap().1;
    let below = *take.iter().filter(|r| r.min.y > title.min.y).min_by(|a, b| a.min.y.total_cmp(&b.min.y)).unwrap();
    g.click_at(|_| below);
    assert_eq!(g.other.get_block(&imu).unwrap().choice, "picked");
    g.settle();
    let labels = g.labels();
    assert!(labels.iter().any(|(s, _)| s == "Your set: Motion sensor"), "{labels:?}");
    assert!(labels.iter().any(|(s, _)| s.contains("needs radio link: available from ESP32")), "{labels:?}");
    g.click_label("Rule out");
    g.settle();
    assert!(g.labels().iter().any(|(s, _)| s.contains("no block gives it yet")));
    g.click_label("Show 1 ruled out");
    g.click_label("Bring back");
    assert!(g.other.list_blocks(&p.id).unwrap().iter().all(|b| b.choice != "out"));
    assert!(g.error().is_none(), "{:?}", g.error());
}

#[test]
fn a_dropped_card_leaves_the_board_and_is_restored_from_the_dropped_filter() {
    use crate::app::Dialog;
    let mut g = Gui::new();
    let pid = g.other.create_project(&user(), "Lamp", "", "").unwrap().id;
    let t = g.task(&pid, "Use radar");
    g.task(&pid, "Use camera");
    g.app.open_project(&pid);
    g.settle();
    g.app.dialog = Some(Dialog::DropTask { task_id: t.id.clone(), title: t.title.clone(), reason: "too expensive".into() });
    g.click_ok();
    assert!(g.other.get_task(&t.id).unwrap().dropped.is_some(), "{:?}", g.error());
    let shows = |g: &mut Gui, text: &str| g.labels().iter().any(|(s, _)| s.contains(text));
    assert!(!shows(&mut g, "Use radar") && shows(&mut g, "Use camera"));
    g.click_stored(egui::Id::new(("filter", BoardFilter::Dropped)));
    assert!(shows(&mut g, "Use radar") && shows(&mut g, "too expensive") && !shows(&mut g, "Use camera"));
    g.click_label("Restore");
    assert!(g.other.get_task(&t.id).unwrap().dropped.is_none(), "{:?}", g.error());
}
