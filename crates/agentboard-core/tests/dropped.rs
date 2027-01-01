use agentboard_core::board::{MoveOpts, NewTask};
use agentboard_core::model::{Actor, TaskStatus};
use agentboard_core::{bridge, export, AbError, Board, Config};
use serde_json::json;

fn owner() -> Actor { Actor::user("test") }

#[test]
fn a_dropped_card_leaves_every_live_reader_keeps_its_status_and_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(dir.path().join("data"));
    let b = Board::open(cfg).unwrap();
    let p = b.create_project(&owner(), "Lamp", "", "A lamp").unwrap().id;
    let mk = |title: &str| b.create_task(&owner(), &NewTask { project_id: p.clone(), title: title.into(), description: "do it".into(), acceptance_criteria: "it works".into(), ..Default::default() }).unwrap();
    let (old, keep, dep) = (mk("Use radar"), mk("Use camera"), mk("Depends on radar"));
    b.add_dependency(&owner(), &dep.id, &old.id).unwrap();
    let agent = Actor { kind: "agent".into(), via: "cli".into() };

    // a reason is required; an agent needs the owner's words; an active run blocks it
    assert!(matches!(b.drop_task(&owner(), &old.id, "  ", ""), Err(AbError::Invalid(_))));
    assert!(matches!(b.drop_task(&agent, &old.id, "too costly", ""), Err(AbError::ApprovalRequired(_))));
    b.conn.execute("INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at) VALUES ('r-aaaaaaaaa1',?,?,'running',1,'ab-x','/tmp','test','now')", [&old.id, &p]).unwrap();
    assert!(matches!(b.drop_task(&owner(), &old.id, "too costly", ""), Err(AbError::Conflict(_))));
    b.conn.execute("UPDATE runs SET status='exited'", []).unwrap();

    b.drop_task(&agent, &old.id, "too costly", "radar is out").unwrap();
    assert!(matches!(b.drop_task(&owner(), &old.id, "again", ""), Err(AbError::Conflict(_))));
    assert!(b.list_tasks(&p, None).unwrap().iter().all(|t| t.id != old.id));
    assert_eq!(b.dropped_tasks(&p).unwrap()[0].dropped.as_ref().unwrap().reason, "too costly");
    assert_eq!(b.get_task(&old.id).unwrap().status, TaskStatus::Backlog);
    // moving, starting and requesting a run say how to restore
    for e in [
        b.move_task(&owner(), &old.id, TaskStatus::Ready, &MoveOpts::default()).unwrap_err().to_string(),
        b.create_start_request(&owner(), &old.id, json!({}), "").unwrap_err().to_string(),
        b.start_preview(&old.id, &Default::default()).unwrap().blockers.join(";"),
    ] {
        assert!(e.contains("task restore"), "{e}");
    }
    // a dropped dependency warns and does not block
    let o = b.move_task(&owner(), &dep.id, TaskStatus::Ready, &MoveOpts::default()).unwrap();
    assert!(o.warnings.iter().any(|w| w.contains("was dropped")), "{:?}", o.warnings);
    assert!(b.open_dependencies(&b.get_task(&dep.id).unwrap()).unwrap().is_empty());
    // agents read it; the export keeps it, marked
    let state = b.render_project_state(&p).unwrap();
    assert!(state.contains("Dropped (do not propose again)") && state.contains("Use radar") && state.contains("too costly"));
    assert!(b.compass_brief(&p).unwrap().contains("Use radar"));
    let j = export::export_json(&b, &p).unwrap();
    assert!(j["tasks"].as_array().unwrap().iter().any(|t| t["id"] == old.id.as_str() && t["dropped"]["reason"] == "too costly"));
    // the bridge needs the quote too
    bridge::handle(&b, &p, &json!({"op": "task_drop", "args": {"task_id": keep.id, "reason": "x", "quote": ""}}));
    assert!(b.get_task(&keep.id).unwrap().dropped.is_none());
    bridge::handle(&b, &p, &json!({"op": "task_drop", "args": {"task_id": keep.id, "reason": "x", "quote": "drop the camera"}}));
    assert!(b.get_task(&keep.id).unwrap().dropped.is_some());
    b.restore_task(&owner(), &keep.id, "").unwrap();

    let t = b.restore_task(&agent, &old.id, "bring it back").unwrap();
    assert_eq!((t.status, t.dropped), (TaskStatus::Backlog, None));
    assert!(b.list_tasks(&p, None).unwrap().iter().any(|t| t.id == old.id));
    assert!(!b.render_project_state(&p).unwrap().contains("Dropped (do not propose again)"));
}
