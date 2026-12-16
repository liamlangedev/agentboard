use agentboard_core::board::NewTask;
use agentboard_core::knowledge::KnowledgeDraft;
use agentboard_core::model::{Actor, TaskType};
use agentboard_core::{Board, Config};
use serde_json::json;

fn setup() -> (tempfile::TempDir, Board, Actor, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(dir.path().into());
    let b = Board::open(cfg).unwrap();
    let owner = Actor::user("test");
    let p = b.create_project(&owner, "Research", "", "").unwrap();
    let t = b
        .create_task(
            &owner,
            &NewTask {
                project_id: p.id.clone(),
                title: "Compare optical measurements".into(),
                task_type: Some(TaskType::Research),
                ..Default::default()
            },
        )
        .unwrap();
    (dir, b, owner, p.id, t.id)
}

#[test]
fn task_context_follows_graph_and_respects_scope_role_budget_and_evidence_status() {
    let (_dir, b, user, p, task) = setup();
    let other = b.create_project(&user, "Other", "", "").unwrap();
    let add = |project: &str, title: &str, status: &str, task_id: Option<String>| {
        b.knowledge_create(
            &user,
            project,
            KnowledgeDraft {
                kind: "component".into(),
                title: title.into(),
                body: "Überprüfung ‒ 測定".repeat(500),
                status: status.into(),
                task_id,
                source: "lab log".into(),
            },
        )
        .unwrap()
        .id
    };
    let main = add(&p, "Baseline", "observed", Some(task.clone()));
    let link = add(&p, "Apparatus", "observed", None);
    let far = add(&p, "Calibration record", "supported", None);
    add(&p, "Optical measurements elsewhere", "proposed", Some(task.clone()));
    add(&p, "Obsolete optical measurements", "superseded", Some(task.clone()));
    add(&other.id, "Private optical measurements", "observed", None);
    b.knowledge_link(&user, &p, &main, "depends_on", &link).unwrap();
    b.knowledge_link(&user, &p, &link, "derived_from", &far).unwrap();
    let context = || b.knowledge_context(&p, Some(&task), "auto").unwrap();
    let text = context();
    assert!(
        text.contains("research") && text.contains("Calibration record") && text.contains(&format!("{link} derived_from {far}")),
        "{text}"
    );
    assert!(!text.contains("optical measurements"));
    assert!(b.knowledge_context(&other.id, Some(&task), "research").is_err());
    assert!(b.set_context_profile(&user, &p, &task, "ml", Some(10)).is_err());
    b.set_context_profile(&user, &p, &task, "ml", Some(1024)).unwrap();
    let small = context();
    assert!(
        small.contains("Baseline") && small.contains("ml") && small.len() <= 1024,
        "{small}"
    );
    b.set_context_profile(&user, &p, &task, "auto", None).unwrap();
    assert_eq!(context(), text);
}

#[test]
fn concepts_can_reach_an_unlinked_document_without_a_literal_task_match() {
    let (_dir, b, user, p, task) = setup();
    for (title, body) in [("Interferometry", "optical"), ("Unexpected drift", "Interferometry")] {
        b.knowledge_create(
            &user,
            &p,
            KnowledgeDraft {
                kind: "component".into(),
                title: title.into(),
                body: body.into(),
                status: "observed".into(),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let text = b.knowledge_context(&p, Some(&task), "research").unwrap();
    assert!(text.contains("Unexpected drift"), "{text}");
}

#[test]
fn research_report_ingest_is_idempotent_unverified_and_archive_is_reversible() {
    let (_dir, b, user, p, task) = setup();
    let id = "r-aaaaaaaaaa";
    b.conn.execute("INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at) VALUES (?,?,?,'running',1,'ab-test','/tmp','test','now')", [id,&task,&p]).unwrap();
    assert!(b.set_project_archived(&user, &p, true).is_err());
    let run = b.get_run(id).unwrap();
    let reports = b.run_out_dir(id).join("reports");
    std::fs::create_dir_all(&reports).unwrap();
    for kind in ["progress", "final"] {
        let report =
            json!({"schema":"agentboard.report.v1","run_id":id,"task_id":task,"report_type":kind,"summary":"Unconfirmed claim"});
        std::fs::write(reports.join(format!("{kind}.json")), report.to_string()).unwrap();
    }
    b.ingest_run_output(&run).unwrap();
    b.ingest_run_output(&run).unwrap();
    let review = b.knowledge_review(&p).unwrap();
    assert_eq!(review.len(), 1);
    assert_eq!(review[0].data.status, "proposed");
    assert_eq!(review[0].data.task_id.as_deref(), Some(task.as_str()));
    assert!(!b
        .knowledge_context(&p, Some(&task), "auto")
        .unwrap()
        .contains("Unconfirmed claim"));
    b.conn.execute("UPDATE runs SET status='exited' WHERE id=?", [id]).unwrap();
    assert!(b.set_project_archived(&Actor::runner(), &p, true).is_err());
    b.set_project_archived(&user, &p, true).unwrap();
    assert!(b.list_projects().unwrap().is_empty());
    assert_eq!(b.archived_projects().unwrap()[0].id, p);
    b.set_project_archived(&user, &p, false).unwrap();
    assert_eq!(b.list_projects().unwrap()[0].id, p);
    assert_eq!(b.knowledge_review(&p).unwrap()[0].id, review[0].id);
}
