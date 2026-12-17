mod common;

use common::Scratch;
use serde_json::{json, Value};
use std::fs;

fn owner(s: &Scratch, args: &[&str]) -> Value {
    let mut cli = vec!["--json", "--actor", "user"];
    cli.extend_from_slice(args);
    let out = s.detached(&cli);
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn review_preserves_unedited_evidence_and_checks_the_reviewed_version() {
    let s = Scratch::new("knowledge-review", "");
    let project = s.create(&["project", "create", "Lab"]);
    let p = project["id"].as_str().unwrap();
    let task = s.create(&["task", "create", p, "Measure latency"]);
    let t = task["id"].as_str().unwrap();
    let proposed = s.detached(&["--json", "--actor", "orchestrator", "knowledge", "create", p, "finding", "Latency", "--source", "run 9", "--body", "594 ns", "--task", t]);
    assert!(proposed.status.success(), "{}", String::from_utf8_lossy(&proposed.stderr));
    let node: Value = serde_json::from_slice(&proposed.stdout).unwrap();
    let id = node["id"].as_str().unwrap();
    let version = node["revision"].to_string();
    assert_eq!(s.json(&["knowledge", "review", p])[0]["id"], id);
    let preview = || s.json(&["knowledge", "context", p, "--task", t])["text"].as_str().unwrap().to_owned();
    assert!(!preview().contains("594 ns"));
    let update = ["knowledge", "update", p, id, "--version", &version, "--status", "accepted"];
    assert_eq!(s.detached(&update).status.code(), Some(5));
    let result = owner(&s, &update);
    assert_eq!(result["source"], "run 9");
    assert_eq!(result["task_id"], t);
    assert!(preview().contains("594 ns"));
    let stale = s.detached(&["--actor", "user", "knowledge", "update", p, id, "--version", &version, "--body", "lost update"]);
    assert_eq!(stale.status.code(), Some(4));
    let history = s.json(&["knowledge", "history", p, id]);
    let revisions = history.as_array().unwrap();
    assert_eq!(revisions.len(), 2);
    assert!(revisions.iter().all(|n| n["body"] == "594 ns"));
    assert!(revisions.iter().any(|n| n["status"] == "proposed"));
    owner(&s, &["knowledge", "profile", p, t, "research", "--budget", "1024"]);
    let custom = preview();
    assert!(custom.contains("research") && custom.len() <= 1024 && custom.contains("594 ns"), "{custom}");
    owner(&s, &["knowledge", "profile", p, t, "auto"]);
    assert!(!preview().contains("research"));
}

#[test]
fn downstream_review_marks_stale_claims_and_owner_can_revalidate_without_retyping() {
    let s = Scratch::new("knowledge-stale", "");
    let project = s.create(&["project", "create", "Lab"]);
    let p = project["id"].as_str().unwrap();
    let source = owner(&s, &["knowledge", "create", p, "source", "Bench notebook", "--status", "observed"]);
    let claim = owner(&s, &["knowledge", "create", p, "finding", "Result", "--status", "supported", "--body", "not lost"]);
    let a = source["id"].as_str().unwrap();
    let b = claim["id"].as_str().unwrap();
    owner(&s, &["knowledge", "link", p, a, "supports", b]);
    owner(&s, &["knowledge", "update", p, a, "--version", &source["revision"].to_string(), "--body", "corrected"]);
    let review = s.detached(&["knowledge", "review", p]);
    assert!(review.status.success());
    let lines = String::from_utf8(review.stdout).unwrap();
    assert!(lines.lines().any(|line| line.contains(b) && line.contains("[stale]")), "{lines}");
    let checked = owner(&s, &["knowledge", "update", p, b, "--version", &claim["revision"].to_string()]);
    assert_eq!(checked["body"], "not lost");
    assert_eq!(s.json(&["knowledge", "review", p]), json!([]));
}

#[test]
fn local_sources_keep_unicode_provenance_and_links_in_a_project_only_export() {
    let s = Scratch::new("knowledge-doc", "");
    let project = s.create(&["project", "create", "Lab"]);
    let p = project["id"].as_str().unwrap();
    let other = s.create(&["project", "create", "Other"]);
    let other = other["id"].as_str().unwrap();
    owner(&s, &["knowledge", "create", other, "question", "unrelated question"]);
    let path = s.path().join("work/notes.md");
    let body = format!("a{} ![remote](https://example.invalid/x)\nEndmarker", "界".repeat(4100));
    fs::write(&path, &body).unwrap();
    let import = ["knowledge", "import", p, path.to_str().unwrap()];
    assert_eq!(s.detached(&import).status.code(), Some(5));
    let imported = owner(&s, &import);
    let parts = imported.as_array().unwrap();
    assert_eq!(parts.iter().map(|n| n["body"].as_str().unwrap()).collect::<String>(), body);
    assert!(parts.iter().all(|n| n["kind"] == "source" && n["source"].as_str().unwrap().contains("notes.md; text SHA-256")));
    let first = parts.first().unwrap()["id"].as_str().unwrap();
    let last = parts.last().unwrap()["id"].as_str().unwrap();
    assert_ne!(first, last);
    assert_eq!(s.json(&["knowledge", "search", p, "Endmarker", "--kind", "source"])[0]["id"], last);
    assert_eq!(s.json(&["knowledge", "search", other, "Endmarker"]), json!([]));
    owner(&s, &["knowledge", "link", p, first, "relates_to", last]);
    assert_eq!(s.json(&["knowledge", "show", p, last])["edges"][0]["from_id"], first);
    let output = s.path().join("knowledge.md");
    let export = ["knowledge", "export", p, "--output", output.to_str().unwrap()];
    owner(&s, &export);
    let md = fs::read_to_string(&output).unwrap();
    assert!(md.contains("Endmarker") && md.contains("notes.md") && md.contains(&format!("`relates_to` → [{last}](#{last})")));
    assert!(!md.contains("unrelated question") && !md.contains(s.path().to_str().unwrap()));
    assert!(md.lines().find(|line| line.contains("![remote]")).unwrap().starts_with("    "));
    owner(&s, &["knowledge", "unlink", p, first, "relates_to", last]);
    assert_eq!(s.json(&["knowledge", "edges", p, last]), json!([]));
    assert!(!s.detached(&export).status.success());
    assert_eq!(fs::read_to_string(output).unwrap(), md);
}

#[test]
fn bad_documents_do_not_leave_partial_sources() {
    let s = Scratch::new("knowledge-bad", "");
    let project = s.create(&["project", "create", "Lab"]);
    let p = project["id"].as_str().unwrap();
    let text = s.path().join("work/bad.txt");
    fs::write(&text, format!("{}\0", "example ".repeat(2000))).unwrap();
    let out = s.detached(&["--actor", "user", "--json", "knowledge", "import", p, text.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(serde_json::from_slice::<Value>(&out.stderr).unwrap()["error"]["kind"], "invalid");
    let pdf = s.path().join("work/notes.PDF");
    fs::write(&pdf, "%PDF-1.7").unwrap();
    let out = s.command(&["--actor", "user", "knowledge", "import", p, pdf.to_str().unwrap()]).env("PATH", s.path()).output().unwrap();
    assert_eq!(out.status.code(), Some(6));
    assert!(String::from_utf8_lossy(&out.stderr).contains("pdftotext"));
    assert_eq!(s.json(&["knowledge", "list", p]), json!([]));
}

#[test]
fn archive_hides_without_deleting_or_blocking_read_access() {
    let s = Scratch::new("project-archive", "");
    let project = s.create(&["project", "create", "Lab"]);
    let p = project["id"].as_str().unwrap();
    let item = owner(&s, &["knowledge", "create", p, "question", "Still accessible?"]);
    assert_eq!(s.detached(&["project", "archive", p]).status.code(), Some(5));
    owner(&s, &["project", "archive", p]);
    assert_eq!(s.json(&["project", "list"]), json!([]));
    assert_eq!(s.json(&["project", "archived"])[0]["id"], p);
    assert_eq!(s.json(&["knowledge", "list", p])[0]["id"], item["id"]);
    owner(&s, &["project", "restore", p]);
    assert_eq!(s.json(&["project", "list"])[0]["id"], p);
}

#[test]
fn audit_reports_gaps_and_next_steps_for_one_project_without_changing_anything() {
    let s = Scratch::new("knowledge-audit", "");
    let project = s.create(&["project", "create", "Lab"]);
    let p = project["id"].as_str().unwrap();
    let other = s.create(&["project", "create", "Other"]);
    owner(&s, &["knowledge", "create", other["id"].as_str().unwrap(), "hypothesis", "Foreign hypothesis", "--status", "hypothesis"]);
    let question = owner(&s, &["knowledge", "create", p, "question", "Is the torque sufficient?", "--status", "open"]);
    let decision = owner(&s, &["knowledge", "create", p, "decision", "Choose the motor", "--status", "open"]);
    let q = question["id"].as_str().unwrap();
    let d = decision["id"].as_str().unwrap();
    owner(&s, &["knowledge", "link", p, d, "depends_on", q]);
    owner(&s, &["knowledge", "create", p, "hypothesis", "Gearing doubles torque", "--status", "hypothesis"]);
    let board_decision = s.create(&["decision", "add", p, "Approve motor budget?"]);
    let before = s.json(&["knowledge", "list", p]);
    let tasks = s.json(&["task", "list", p]);
    let audit = s.json(&["knowledge", "audit", p]);
    assert_eq!(audit["project_id"], p);
    assert_eq!(audit["node_count"], 3);
    assert_eq!(audit["suggestions"][0]["action"], "answer_question");
    assert_eq!(audit["suggestions"][0]["node_ids"], json!([q, d]));
    assert_eq!(audit["counts"]["untested_hypothesis"], 1);
    assert!(!audit.to_string().contains("Foreign hypothesis"));
    let out = s.detached(&["knowledge", "audit", p]);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("unanswered question") && text.contains("Suggested next steps"), "{text}");
    let overview = s.json(&["knowledge", "overview", p, "--since", "1d"]);
    assert_eq!(overview["changes"]["new_total"], 3);
    assert_eq!(overview["open_decisions"][0]["id"], d);
    assert_eq!(overview["board_decisions"][0]["id"], board_decision["id"]);
    assert_eq!(overview["next_experiments"][0]["node_ids"], json!([q, d]));
    assert!(overview["next_experiments"].as_array().unwrap().iter().all(|s| s["experiment"] == true));
    let out = s.detached(&["knowledge", "overview", p, "--since", "2999-01-01"]);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    for expected in ["0 new, 0 updated", "Open board decisions", "Approve motor budget?", "technical knowledge", "Next experiments", q, d] {
        assert!(text.contains(expected), "{expected} missing: {text}");
    }
    assert_eq!(s.json(&["knowledge", "list", p]), before);
    assert_eq!(s.json(&["task", "list", p]), tasks);
    assert_eq!(s.detached(&["knowledge", "audit", "p-0123456789"]).status.code(), Some(3));
    assert_eq!(s.detached(&["knowledge", "overview", p, "--since", "yesterday-ish"]).status.code(), Some(2));
}

#[test]
fn context_json_exposes_structured_coverage_without_changing_text() {
    let s = Scratch::new("knowledge-context-coverage", "");
    let project = s.create(&["project", "create", "Lab"]);
    let p = project["id"].as_str().unwrap();
    let task = s.create(&["task", "create", p, "Measure drift"]);
    let t = task["id"].as_str().unwrap();
    owner(&s, &["knowledge", "profile", p, t, "ml", "--budget", "1024"]);
    let body = "Überprüfung ‒ 測定".repeat(500);
    let decision = owner(&s, &["knowledge", "create", p, "decision", "Keep sensor sealed", "--status", "accepted", "--body", &body, "--source", "lab"]);
    let active = owner(&s, &["knowledge", "create", p, "constraint", "Keep lens dry", "--status", "active", "--body", &body, "--source", "lab"]);
    let long_source = "測".repeat(1000);
    let optional = owner(&s, &["knowledge", "create", p, "vision", "Optional optical evidence", "--status", "accepted", "--body", &body, "--source", &long_source]);
    let proposed = owner(&s, &["knowledge", "create", p, "constraint", "Hidden proposal", "--status", "proposed", "--body", "must not leak"]);

    let value = s.json(&["knowledge", "context", p, "--task", t]);
    let text = value["text"].as_str().unwrap();
    assert_eq!(text, s.board().knowledge_context(&p, Some(t), "auto").unwrap());
    assert!(text.len() <= 1024, "{}", text.len());
    assert!(text.contains("Context warning") && text.contains("Keep sensor sealed"));
    assert!(!text.contains("Hidden proposal"));
    assert_eq!(value["role"], "ml");
    assert_eq!(value["origin"], "saved_profile");
    assert_eq!(value["budget"], 1024);
    let coverage = &value["coverage"];
    assert_eq!(coverage["required_total"], 2);
    assert_eq!(coverage["required_excerpt"], 2);
    assert_eq!(coverage["required_omitted"], 0);
    assert_eq!(coverage["required_complete"], 0);
    assert_eq!(coverage["incomplete"], true);
    assert_eq!(coverage["omitted"], 1);
    let missing = coverage["missing"].as_array().unwrap();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0]["id"], optional["id"]);
    assert_eq!(missing[0]["title"], "Optional optical evidence");
    assert_eq!(missing[0]["required"], false);
    assert_eq!(missing[0]["stale"], false);
    assert!(missing.iter().all(|m| m["id"] != proposed["id"]));
    assert!(missing.iter().all(|m| m["id"] != decision["id"] && m["id"] != active["id"]));

    let plain = s.detached(&["knowledge", "context", p, "--task", t]);
    assert!(plain.status.success());
    assert_eq!(String::from_utf8(plain.stdout).unwrap(), format!("{text}\n"));
}
