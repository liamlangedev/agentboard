use agentboard_core::board::NewTask;
use agentboard_core::knowledge::{KnowledgeDraft, KnowledgeNode};
use agentboard_core::model::{Actor, DecisionStatus};
use agentboard_core::{AbError, Board, Config};

fn owner() -> Actor {
    Actor::user("test")
}

fn orchestrator() -> Actor {
    Actor { kind: "orchestrator".into(), via: "bridge".into() }
}

fn fixture() -> (tempfile::TempDir, Board, String) {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(dir.path().join("data"));
    let board = Board::open(cfg).unwrap();
    let project = board.create_project(&owner(), "Test", "", "").unwrap();
    (dir, board, project.id)
}

fn knowledge(b: &Board, project: &str, kind: &str, title: &str, task: Option<&str>) -> KnowledgeNode {
    b.knowledge_create(
        &owner(),
        project,
        KnowledgeDraft {
            kind: kind.into(),
            title: title.into(),
            status: "open".into(),
            task_id: task.map(str::to_owned),
            ..Default::default()
        },
    )
    .unwrap()
}

fn linked(b: &Board, decision: &str) -> Option<String> {
    b.get_decision(decision).unwrap().knowledge_id
}

#[test]
fn links_are_explicit_owner_scoped_and_never_decide_or_silently_rebind() {
    let (_dir, b, p) = fixture();
    let other = b.create_project(&owner(), "Other", "", "").unwrap().id;
    let task = b.create_task(&owner(), &NewTask { project_id: p.clone(), title: "task".into(), ..Default::default() }).unwrap();
    let d = b.add_decision(&owner(), &p, Some(&task.id), "Choose motor", "", None).unwrap();
    let k = knowledge(&b, &p, "decision", "Choose motor", Some(&task.id));
    let k2 = knowledge(&b, &p, "decision", "Choose gearbox", None);
    let finding = knowledge(&b, &p, "finding", "Observed torque", None);
    let foreign_k = knowledge(&b, &other, "decision", "Foreign decision", None);

    assert!(matches!(b.link_decision(&orchestrator(), &d.id, &k.id), Err(AbError::ApprovalRequired(_))));
    assert!(matches!(b.link_decision(&owner(), &d.id, &finding.id), Err(AbError::Invalid(_))));
    assert!(matches!(b.link_decision(&owner(), &d.id, &foreign_k.id), Err(AbError::Invalid(_))));
    assert!(matches!(b.link_decision(&owner(), &d.id, &"k-0000000000"), Err(AbError::NotFound(_))));
    assert_eq!(linked(&b, &d.id), None);

    b.link_decision(&owner(), &d.id, &k.id).unwrap();
    assert_eq!(linked(&b, &d.id), Some(k.id.clone()));
    assert_eq!(b.get_decision(&d.id).unwrap().status, DecisionStatus::Open);
    let unchanged = b.knowledge_get(&p, &k.id).unwrap();
    assert_eq!(unchanged.data.status, "open");
    assert_eq!(unchanged.revision, k.revision);

    assert!(matches!(b.link_decision(&owner(), &d.id, &k.id), Err(AbError::Conflict(_))));
    assert!(matches!(b.link_decision(&owner(), &d.id, &k2.id), Err(AbError::Conflict(_))));
    assert_eq!(linked(&b, &d.id), Some(k.id.clone()));
    let d2 = b.add_decision(&owner(), &p, None, "Another board decision", "", None).unwrap();
    assert!(matches!(b.link_decision(&owner(), &d2.id, &k.id), Err(AbError::Conflict(_))));
    assert_eq!(linked(&b, &d2.id), None);

    let events = b.list_events(Some(&p), None, None, 50, 0).unwrap();
    let event = events.iter().find(|e| e.kind == "decision.linked").expect("link audit event");
    assert_eq!(event.actor, "user@test");
    assert_eq!(event.data["decision_id"], d.id);
    assert_eq!(event.data["knowledge_id"], k.id);
    assert!(!events.iter().any(|e| e.kind == "decision.decided" || e.kind == "decision.recorded"));

    assert!(matches!(b.unlink_decision(&orchestrator(), &d.id), Err(AbError::ApprovalRequired(_))));
    assert!(matches!(b.unlink_decision(&owner(), &d2.id), Err(AbError::NotFound(_))));
    b.unlink_decision(&owner(), &d.id).unwrap();
    assert_eq!(linked(&b, &d.id), None);
    assert!(matches!(b.unlink_decision(&owner(), &d.id), Err(AbError::NotFound(_))));

    let events = b.list_events(Some(&p), None, None, 50, 0).unwrap();
    let event = events.iter().find(|e| e.kind == "decision.unlinked").expect("unlink audit event");
    assert_eq!(event.data["decision_id"], d.id);
    assert_eq!(event.data["knowledge_id"], k.id);

    b.link_decision(&owner(), &d.id, &k2.id).unwrap();
    b.decide(&owner(), &d.id, "Use supplier A").unwrap();
    assert_eq!(linked(&b, &d.id).as_ref(), Some(&k2.id));
    assert!(b.render_project_state(&p).unwrap().contains(&k2.id));
    assert!(agentboard_core::export::export_markdown(&b, &p).unwrap().contains(&k2.id));
    assert_eq!(b.knowledge_get(&p, &k2.id).unwrap().data.status, "open");
}

#[test]
fn newly_created_items_with_matching_title_and_task_are_not_paired_automatically() {
    let (_dir, b, p) = fixture();
    let task = b.create_task(&owner(), &NewTask { project_id: p.clone(), title: "task".into(), ..Default::default() }).unwrap();
    let d = b.add_decision(&owner(), &p, Some(&task.id), "Same title", "", None).unwrap();
    let k = knowledge(&b, &p, "decision", "Same title", Some(&task.id));
    assert_eq!(linked(&b, &d.id), None);
    assert_eq!(k.data.kind, "decision");

    b.link_decision(&owner(), &d.id, &k.id).unwrap();
    let other_task = b.create_task(&owner(), &NewTask { project_id: p.clone(), title: "second".into(), ..Default::default() }).unwrap();
    let d2 = b.add_decision(&owner(), &p, Some(&other_task.id), "Same title", "", None).unwrap();
    let k2 = knowledge(&b, &p, "decision", "Same title", Some(&other_task.id));
    assert_eq!(linked(&b, &d2.id), None);
    assert_eq!(k2.data.title, "Same title");
}
