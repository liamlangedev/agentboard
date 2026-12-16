//! Exercise both raw socket roles without starting an agent or opening a user's board.
use agentboard_core::board::NewTask;
use agentboard_core::bridge;
use agentboard_core::knowledge::KnowledgeDraft;
use agentboard_core::model::Actor;
use agentboard_core::{Board, Config};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn fixture() -> (tempfile::TempDir, Board, String) {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(dir.path().join("data"));
    cfg.paths.projects_dir = Some(dir.path().join("projects"));
    let b = Board::open(cfg).unwrap();
    let project = b.create_project(&Actor::user("test"), "Orchard", "", "").unwrap();
    (dir, b, project.id)
}

fn draft(kind: &str, title: &str, status: &str) -> KnowledgeDraft {
    KnowledgeDraft {
        kind: kind.into(), title: title.into(), status: status.into(), source: "Field notes, page 3".into(),
        ..Default::default()
    }
}

fn ok(b: &Board, project: &str, op: &str, args: Value) -> Value {
    let mut response = bridge::handle(b, project, &json!({"op": op, "args": args}));
    assert_eq!(response["ok"], true, "{op}: {response}");
    response["result"].take()
}

#[test]
fn proposals_cannot_promote_edit_link_or_reach_other_projects() {
    let (_dir, b, project) = fixture();
    let owner = Actor::user("test");
    let other = b.create_project(&owner, "Elsewhere", "", "").unwrap().id;
    let task = b.create_task(&owner, &NewTask { project_id: other.clone(), title: "Private task".into(), ..Default::default() }).unwrap();
    let hidden = b.knowledge_create(&owner, &other, draft("question", "Private question", "open")).unwrap();
    let proposal = json!({"kind":"finding", "title":"Late frost", "body":"Check the baseline", "source":"Field log"});
    for (field, value) in [("status", "accepted"), ("author", "user"), ("project_id", other.as_str()), ("task_id", task.id.as_str())] {
        let mut args = proposal.clone();
        args[field] = json!(value);
        let r = bridge::handle(&b, &project, &json!({"op":"knowledge_propose", "args":args}));
        assert_eq!(r["ok"], false, "{field}: {r}");
    }
    assert!(b.knowledge_search(&project, "", None, None, 10, 0).unwrap().is_empty());
    let receipt = ok(&b, &project, "knowledge_propose", proposal);
    let id = receipt["id"].as_str().unwrap();
    for (op, args) in [
        ("knowledge_update", json!({"id":id, "status":"accepted"})),
        ("knowledge_link", json!({"from_id":id, "relation":"supports", "to_id":hidden.id})),
        ("knowledge_get", json!({"id":hidden.id})),
        ("knowledge_history", json!({"id":hidden.id})),
        ("knowledge_context", json!({"task_id":task.id})),
        ("knowledge_search", json!({"project_id":other})),
    ] {
        let r = bridge::handle(&b, &project, &json!({"op":op, "args":args}));
        assert_eq!(r["ok"], false, "{op}: {r}");
    }
    let node = b.knowledge_get(&project, id).unwrap();
    assert_eq!(node.data.status, "proposed");
    assert_eq!(node.author, "orchestrator@bridge");
    assert_eq!(node.data.source, "Field log");
    assert_eq!(ok(&b, &project, "knowledge_search", json!({"query":"private"}))["nodes"], json!([]));
    let review = ok(&b, &project, "knowledge_review", json!({}));
    assert_eq!(review["review"][0]["id"], id);
    assert_eq!(review["open"], json!([]));
}

#[test]
fn graph_review_and_revision_pages_keep_evidence_and_utf8_boundaries() {
    let (_dir, b, project) = fixture();
    let owner = Actor::user("test");
    let gap = b.knowledge_create(&owner, &project, draft("question", "Is frost increasing?", "open")).unwrap();
    let mut d = draft("finding", "Frost baseline", "unverified");
    d.body = "Δ".repeat(9000);
    d.source = "測".repeat(17000);
    let finding = b.knowledge_create(&owner, &project, d).unwrap();
    let edge = b.knowledge_link(&owner, &project, &finding.id, "contradicts", &gap.id).unwrap();
    let review = ok(&b, &project, "knowledge_review", json!({}));
    assert_eq!(review["contradictions"], json!([edge]));
    assert_eq!(review["open"][0]["id"], gap.id);
    assert_eq!(review["unverified"][0]["id"], finding.id);
    let first = ok(&b, &project, "knowledge_search", json!({"query":"frost", "limit":1}));
    let next = ok(&b, &project, "knowledge_search", json!({"query":"frost", "offset":first["next_offset"], "limit":1}));
    assert_ne!(first["nodes"][0]["id"], next["nodes"][0]["id"]);
    assert!(next["next_offset"].is_null());
    let incoming = ok(&b, &project, "knowledge_get", json!({"id":gap.id}));
    assert_eq!(incoming["edges"], json!([edge]));
    let mut offset = 0;
    let (mut body, mut source) = (String::new(), String::new());
    loop {
        let page = ok(&b, &project, "knowledge_get", json!({"id":finding.id, "offset":offset}));
        assert!(serde_json::to_string_pretty(&page).unwrap().len() <= 128 * 1024);
        body.push_str(page["node"]["body"].as_str().unwrap());
        source.push_str(page["node"]["source"].as_str().unwrap());
        let Some(next) = page["next_offset"].as_u64() else { break };
        assert!(next > offset);
        offset = next;
    }
    assert_eq!(body, finding.data.body);
    assert_eq!(source, finding.data.source);
    b.knowledge_update(&owner, &project, &finding.id, finding.revision, draft("finding", "Corrected baseline", "disputed")).unwrap();
    let history = ok(&b, &project, "knowledge_history", json!({"id":finding.id}));
    assert!(history["nodes"].as_array().unwrap().iter().any(|n| n["title"] == "Frost baseline"));
    let old = ok(&b, &project, "knowledge_history", json!({"id":finding.id, "revision":finding.revision, "offset":8999}));
    assert_eq!(old["node"]["body"], "Δ");
}

#[test]
fn a_large_task_profile_can_be_read_in_full_without_splitting_unicode() {
    let (_dir, b, project) = fixture();
    let owner = Actor::user("test");
    let task = b.create_task(&owner, &NewTask { project_id: project.clone(), title: "Survey the orchard".into(), ..Default::default() }).unwrap();
    b.set_context_profile(&owner, &project, &task.id, "research", Some(180_000)).unwrap();
    for index in 0..18 {
        let mut d = draft("finding", &format!("Survey {index}"), "unverified");
        d.task_id = Some(task.id.clone());
        d.body = "測".repeat(3000);
        b.knowledge_create(&owner, &project, d).unwrap();
    }
    let full = b.knowledge_context(&project, Some(&task.id), "auto").unwrap();
    let first = ok(&b, &project, "knowledge_context", json!({"task_id":task.id}));
    let offset = first["next_offset"].as_u64().unwrap() as usize;
    let text = first["text"].as_str().unwrap();
    assert!(text.len() <= 128 * 1024);
    assert!(text.starts_with(&full[..offset]));
    let second = ok(&b, &project, "knowledge_context", json!({"task_id":task.id, "offset":offset}));
    assert_eq!(second["text"], &full[offset..]);
    assert!(second["next_offset"].is_null());
}

fn exchange(b: &Board, project: &str, dir: &Path, session: &str, worker: bool, requests: &[impl std::fmt::Display]) -> Vec<Value> {
    let socket = dir.join("b.sock");
    let stop = Arc::new(AtomicBool::new(false));
    let serve = if worker { bridge::serve_worker } else { bridge::serve_for_session };
    let server = serve(b.cfg.clone(), project.into(), socket, Arc::clone(&stop), session.into()).unwrap();
    // Like a cage mount, a short alias reaches the socket even for a long host-side path.
    let dir = std::fs::File::open(dir).unwrap();
    let stream = UnixStream::connect(format!("/proc/self/fd/{}/b.sock", dir.as_raw_fd())).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut reader = BufReader::new(stream);
    let answers = requests.iter().map(|request| {
        writeln!(reader.get_mut(), "{request}").unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }).collect();
    drop(reader);
    stop.store(true, Ordering::Relaxed);
    server.join().unwrap();
    answers
}

#[test]
fn ambiguous_requests_cannot_overwrite_an_operation_or_a_claim() {
    let (dir, b, project) = fixture();
    let session = "o-aaaaaaaaaa";
    b.conn.execute(
        "INSERT INTO advisory_runs(id,project_id,kind,status,tmux_session,dir,created_by,created_at)
         VALUES (?,?,'orchestrator','running','ab-test','/tmp','test','now')", [session, &project],
    ).unwrap();
    let answers = exchange(&b, &project, dir.path(), session, false, &[
        r#"{"op":"overview","op":"task_create","args":{"title":"Unexpected"}}"#,
        r#"{"op":"knowledge_propose_batch","args":{"items":[{"kind":"decision","kind":"finding","title":"Ambiguous"}]}}"#,
        r#"{"op":"knowledge_propose_batch","args":null}"#,
        r#"{"op":"knowledge_audit","args":[0,"1d"]}"#,
    ]);
    assert!(answers.iter().all(|a| a["ok"] == false), "{answers:?}");
    assert!(b.knowledge_review(&project).unwrap().is_empty());
    assert!(b.list_tasks(&project, None).unwrap().is_empty());
}

#[test]
fn raw_sockets_enforce_worker_allowlist_and_record_only_returned_context_for_the_host_session() {
    let (dir, b, project) = fixture();
    let vision = b.knowledge_create(&Actor::user("test"), &project, draft("vision", "Prevent crop loss", "active")).unwrap();
    let responses = exchange(&b, &project, &dir.path().join("d".repeat(120)), "worker-one", true, &[
        json!({"op":"knowledge_search", "args":{"query":"crop"}}),
        json!({"op":"knowledge_get", "args":{"id":vision.id}}),
        json!({"op":"knowledge_get", "args":{"id":vision.id, "session":"forged"}}),
        json!({"op":"knowledge_search", "session":"forged"}),
        json!({"op":"knowledge_propose", "args":{"kind":"question", "title":"Unauthorised"}}),
        json!({"op":"knowledge_review"}),
        json!({"op":"knowledge_audit"}),
        json!({"op":"knowledge_propose_batch", "args":{"items":[{"kind":"question", "title":"Unauthorised"}]}}),
        json!({"op":"knowledge_history", "args":{"id":vision.id}}),
        json!({"op":"knowledge_context"}),
        json!({"op":"overview"}),
        json!({"op":"task_create", "args":{"title":"Unauthorised"}}),
    ]);
    assert_eq!(responses[0]["result"]["nodes"][0]["id"], vision.id);
    assert_eq!(responses[1]["result"]["node"]["id"], vision.id);
    for denied in &responses[2..] {
        assert_eq!(denied["ok"], false, "{denied}");
    }
    assert!(b.list_tasks(&project, None).unwrap().is_empty());
    assert!(b.knowledge_review(&project).unwrap().is_empty());
    assert!(b.context_history(&project, "forged").unwrap().is_empty());
    let worker = b.context_history(&project, "worker-one").unwrap();
    assert_eq!(worker.len(), 2);
    for (snapshot, answer) in worker.iter().zip(&responses) {
        assert_eq!(snapshot.text, serde_json::to_string_pretty(&answer["result"]).unwrap());
    }
    let responses = exchange(&b, &project, &dir.path().join("advisory"), "advisory-two", false, &[
        json!({"op":"knowledge_context", "args":{"role":"research"}}),
        json!({"op":"knowledge_get", "args":{"id":vision.id}}),
        json!({"op":"knowledge_audit", "args":{"since":"1d"}}),
    ]);
    let advisory = b.context_history(&project, "advisory-two").unwrap();
    assert_eq!(advisory.len(), 3);
    assert_eq!(advisory[2].role, "knowledge_audit");
    assert_eq!(advisory[2].text, serde_json::to_string_pretty(&responses[2]["result"]).unwrap());
    assert!(advisory[0].text.contains("Prevent crop loss"));
    assert_eq!(advisory[0].text, responses[0]["result"]["text"]);
    assert_eq!(advisory[1].text, serde_json::to_string_pretty(&responses[1]["result"]).unwrap());
}
