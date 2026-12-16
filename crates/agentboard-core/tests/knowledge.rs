use agentboard_core::board::NewTask;
use agentboard_core::knowledge::{KnowledgeDraft, KnowledgeNode};
use agentboard_core::model::Actor;
use agentboard_core::{AbError, Board, Config};
use serde_json::json;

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

fn draft(title: &str) -> KnowledgeDraft {
    KnowledgeDraft { kind: "finding".into(), title: title.into(), status: "accepted".into(), ..Default::default() }
}

#[test]
fn only_the_owner_can_promote_a_proposal_and_a_stale_editor_cannot_overwrite_it() {
    let (_dir, b, p) = fixture();
    let editor = Board::open(b.cfg.clone()).unwrap();
    let agent = orchestrator();
    assert!(matches!(b.knowledge_create(&agent, &p, draft("published")), Err(AbError::ApprovalRequired(_))));
    let proposal = KnowledgeDraft { status: String::new(), ..draft("  In review  ") };
    let worker = Actor { kind: "worker".into(), via: "cli".into() };
    assert!(matches!(b.knowledge_create(&worker, &p, proposal.clone()), Err(AbError::ApprovalRequired(_))));
    assert!(matches!(b.knowledge_create_many(&agent, &p, vec![proposal.clone()]), Err(AbError::ApprovalRequired(_))));
    let n = b.knowledge_create(&agent, &p, proposal).unwrap();
    assert_eq!(n.data.title, "In review");
    assert_eq!(n.data.status, "proposed");
    assert_eq!(b.knowledge_review(&p).unwrap()[0].id, n.id);
    let before = editor.knowledge_get(&p, &n.id).unwrap();
    assert!(matches!(b.knowledge_update(&agent, &p, &n.id, n.revision, draft("approved")), Err(AbError::ApprovalRequired(_))));
    let approved = b.knowledge_update(&owner(), &p, &n.id, n.revision, draft("approved")).unwrap();
    assert!(matches!(editor.knowledge_update(&owner(), &p, &n.id, before.revision, draft("obsolete")), Err(AbError::Conflict(_))));
    assert!(b.knowledge_review(&p).unwrap().is_empty());
    let history = editor.knowledge_history(&p, &n.id).unwrap();
    assert_eq!(history.iter().map(|n| (n.revision, n.author.as_str(), n.data.title.as_str())).collect::<Vec<_>>(),
               [(2, "user@test", "approved"), (1, "orchestrator@bridge", "In review")]);
    let wire = serde_json::to_value(&approved).unwrap();
    assert_eq!(wire["status"], "accepted");
    assert_eq!(serde_json::from_value::<KnowledgeNode>(wire).unwrap().data.title, "approved");
    let events = b.list_events(Some(&p), None, None, 20, 0).unwrap();
    let updates: Vec<_> = events.iter().filter(|e| e.kind == "knowledge.updated").collect();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].data["knowledge_id"], n.id);
    assert_eq!(updates[0].data["revision"], 2);
    assert!(events.iter().any(|e| e.kind == "knowledge.created" && e.actor == "orchestrator@bridge"));
}

#[test]
fn scoped_tasks_links_and_import_rollback_do_not_leak_between_projects() {
    let (_dir, b, p) = fixture();
    let other = b.create_project(&owner(), "Other", "", "").unwrap().id;
    let task = b.create_task(&owner(), &NewTask { project_id: other.clone(), title: "Local".into(), ..Default::default() }).unwrap();
    let local = KnowledgeDraft { task_id: Some(task.id.clone()), status: "disputed".into(), ..draft("private") };
    let foreign = b.knowledge_create(&owner(), &other, local.clone()).unwrap();
    let n = b.knowledge_create(&owner(), &p, draft("visible")).unwrap();
    assert!(matches!(b.knowledge_create_many(&owner(), &p, vec![draft("rollback"), local.clone()]), Err(AbError::NotFound(_))));
    assert!(b.knowledge_update(&owner(), &p, &n.id, n.revision, local).is_err());
    assert!(b.knowledge_get(&p, &foreign.id).is_err());
    assert!(b.knowledge_history(&p, &foreign.id).is_err());
    assert!(b.knowledge_edges(&p, &foreign.id).is_err());
    assert!(b.knowledge_link(&owner(), &p, &n.id, "supports", &foreign.id).is_err());
    assert!(b.knowledge_link(&owner(), &other, &n.id, "supports", &foreign.id).is_err());
    assert!(b.knowledge_project_edges(&p).unwrap().is_empty());
    assert!(b.knowledge_review(&p).unwrap().is_empty());
    assert_eq!(b.knowledge_review(&other).unwrap()[0].id, foreign.id);
    assert_eq!(b.knowledge_index(&other, "").unwrap()[0].task_id.as_deref(), Some(task.id.as_str()));
    for query in ["private", "rollback"] {
        assert!(b.knowledge_search(&p, query, None, None, 10, 0).unwrap().is_empty());
    }
    let events = b.list_events(Some(&p), None, None, 20, 0).unwrap();
    assert_eq!(events.iter().filter(|e| e.kind.starts_with("knowledge.")).count(), 1);
}

#[test]
fn full_text_search_treats_syntax_as_text_and_only_indexes_live_revisions() {
    let (_dir, b, p) = fixture();
    let a = KnowledgeDraft { body: "Café thermal".into(), source: "notebook-271".into(), ..draft("Morning") };
    let z = KnowledgeDraft { kind: "question".into(), status: "open".into(), ..draft("Cafe thermal") };
    let nodes = b.knowledge_create_many(&owner(), &p, vec![a, z]).unwrap();
    let first = &nodes[0];
    let second = &nodes[1];
    let hits = |q| b.knowledge_search(&p, q, None, None, 10, 0).unwrap();
    assert_eq!(hits("\"cafe:ther* (").len(), 2);
    assert_eq!(hits("note-27")[0].id, first.id);
    assert!(hits("cafe OR absent").is_empty());
    assert!(hits("*\":()").is_empty());
    assert_eq!(b.knowledge_search(&p, "cafe", Some("question"), Some("open"), 1, 0).unwrap()[0].id, second.id);
    assert!(b.knowledge_search(&p, "cafe", Some("question"), Some("accepted"), 1, 0).unwrap().is_empty());
    assert_eq!(b.knowledge_search(&p, "", None, None, 1, 1).unwrap()[0].id, first.id);
    let edited = b.knowledge_update(&owner(), &p, &first.id, 1, draft("Evening")).unwrap();
    assert_eq!(hits("")[0].id, edited.id);
    assert_eq!(hits("even")[0].id, edited.id);
    assert!(hits("notebook").is_empty());
    assert!(hits("morning").is_empty());
    let labels = b.knowledge_index(&p, "cafe").unwrap();
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].id, second.id);
    assert_eq!(b.knowledge_history(&p, &first.id).unwrap()[1].data.source, "notebook-271");
}

#[test]
fn stale_propagation_follows_evidence_flow_through_cycles_until_revalidated() {
    let (_dir, b, p) = fixture();
    let add = |title| b.knowledge_create(&owner(), &p, draft(title)).unwrap().id;
    let root = add("Input");
    let claim = add("Claim");
    let choice = add("Choice");
    let summary = add("Summary");
    let unrelated = add("Neighbor");
    let upstream = add("Upstream");
    for (from, rel, to) in [
        (&root, "supports", &claim), (&choice, "depends_on", &claim),
        (&summary, "derived_from", &choice), (&summary, "informs", &root),
        (&choice, "relates_to", &unrelated), (&root, "depends_on", &upstream),
    ] {
        b.knowledge_link(&owner(), &p, from, rel, to).unwrap();
    }
    assert!(b.knowledge_review(&p).unwrap().is_empty());
    assert!(matches!(b.knowledge_link(&owner(), &p, &root, "supports", &claim), Err(AbError::Conflict(_))));
    assert!(b.knowledge_link(&owner(), &p, &root, "supports", &root).is_err());
    assert!(b.knowledge_link(&owner(), &p, &root, "invalid", &choice).is_err());
    assert!(b.knowledge_link(&orchestrator(), &p, &root, "tests", &choice).is_err());
    assert!(b.knowledge_unlink(&orchestrator(), &p, &root, "supports", &claim).is_err());
    let edges = b.knowledge_edges(&p, &root).unwrap();
    assert!(edges.iter().any(|e| e.from_id == summary && e.to_id == root && e.relation == "informs"));
    assert!(edges.iter().any(|e| e.from_id == root && e.to_id == claim && e.relation == "supports"));
    b.knowledge_update(&owner(), &p, &root, 1, KnowledgeDraft { source: "new measurements".into(), ..draft("Input") }).unwrap();
    let stale = b.knowledge_review(&p).unwrap();
    assert_eq!(stale.iter().map(|n| &n.id).collect::<Vec<_>>(), [&summary, &choice, &claim]);
    assert!(stale.iter().all(|n| n.stale && n.data.status == "accepted" && n.revision == 1));
    // Revalidating in reverse order must not re-stale a previously acknowledged descendant.
    for n in stale {
        let saved = b.knowledge_update(&owner(), &p, &n.id, n.revision, n.data).unwrap();
        assert!(!saved.stale);
    }
    assert!(b.knowledge_review(&p).unwrap().is_empty());
    assert!(b.knowledge_history(&p, &choice).unwrap()[1].stale);
    b.knowledge_unlink(&owner(), &p, &root, "supports", &claim).unwrap();
    b.knowledge_update(&owner(), &p, &root, 2, draft("Changed again")).unwrap();
    assert!(b.knowledge_review(&p).unwrap().is_empty());
    let events = b.list_events(Some(&p), None, None, 50, 0).unwrap();
    assert!(events.iter().any(|e| e.kind == "knowledge.unlinked" && e.data["to_id"] == claim));
}

#[test]
fn invalid_drafts_and_queries_are_rejected_before_publication() {
    let (_dir, b, p) = fixture();
    assert!(serde_json::from_value::<KnowledgeDraft>(json!({"kind":"finding", "title":"note", "author":"forged"})).is_err());
    for bad in [
        draft("  "), draft(&"é".repeat(201)),
        KnowledgeDraft { kind: "unrecognized".into(), ..draft("note") },
        KnowledgeDraft { status: "unrecognized".into(), ..draft("note") },
        KnowledgeDraft { body: "body\0text".into(), ..draft("note") },
        KnowledgeDraft { source: "x".repeat(20_001), ..draft("note") },
    ] {
        assert!(matches!(b.knowledge_create(&owner(), &p, bad), Err(AbError::Invalid(_))));
    }
    assert!(b.knowledge_index(&p, "").unwrap().is_empty());
    assert!(b.knowledge_search(&p, "", None, None, 201, 0).is_err());
    assert!(b.knowledge_search(&p, "", Some("bad"), None, 1, 0).is_err());
    assert!(b.knowledge_search(&p, "a\0b", None, None, 1, 0).is_err());
}
