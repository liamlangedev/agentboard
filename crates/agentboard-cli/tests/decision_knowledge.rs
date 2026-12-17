mod common;

use common::Scratch;
use serde_json::Value;

fn owner(s: &Scratch, args: &[&str]) -> Value {
    let mut cli = vec!["--json", "--actor", "user"];
    cli.extend_from_slice(args);
    let out = s.detached(&cli);
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

fn linked(s: &Scratch, decision: &str) -> Option<String> {
    s.board().get_decision(decision).unwrap().knowledge_id
}

#[test]
fn cli_link_and_unlink_require_owner_and_never_rebind() {
    let s = Scratch::new("decision-link", "");
    let project = s.create(&["project", "create", "Lab"]);
    let p = project["id"].as_str().unwrap();
    let task = s.create(&["task", "create", p, "Choose"]);
    let t = task["id"].as_str().unwrap();
    let board_decision = s.create(&["decision", "add", p, "Choose motor", "--task", t]);
    let d = board_decision["id"].as_str().unwrap();
    let k = owner(&s, &["knowledge", "create", p, "decision", "Choose motor", "--status", "open", "--task", t]);
    let k = k["id"].as_str().unwrap();
    let k2 = owner(&s, &["knowledge", "create", p, "decision", "Choose gearbox", "--status", "open"]);
    let k2 = k2["id"].as_str().unwrap();
    let finding = owner(&s, &["knowledge", "create", p, "finding", "Observed torque", "--status", "open"]);
    let finding = finding["id"].as_str().unwrap();

    assert_eq!(s.detached(&["decision", "link", d, k]).status.code(), Some(5));
    assert_eq!(s.detached(&["--actor", "user", "decision", "link", d, finding]).status.code(), Some(2));
    assert_eq!(s.detached(&["--actor", "user", "decision", "link", d, "k-0000000000"]).status.code(), Some(3));
    assert_eq!(linked(&s, d), None);

    let result = owner(&s, &["decision", "link", d, k]);
    assert_eq!(result["decision_id"], d);
    assert_eq!(result["knowledge_id"], k);
    assert_eq!(result["linked"], true);
    assert_eq!(linked(&s, d).as_deref(), Some(k));

    assert_eq!(s.detached(&["--actor", "user", "decision", "link", d, k]).status.code(), Some(4));
    assert_eq!(s.detached(&["--actor", "user", "decision", "link", d, k2]).status.code(), Some(4));
    assert_eq!(linked(&s, d).as_deref(), Some(k));
    let d2 = s.create(&["decision", "add", p, "Another board decision"]);
    assert_eq!(s.detached(&["--actor", "user", "decision", "link", d2["id"].as_str().unwrap(), k]).status.code(), Some(4));
    assert_eq!(linked(&s, d2["id"].as_str().unwrap()), None);

    let list = s.json(&["decision", "list", p]);
    let first = list.as_array().unwrap().iter().find(|row| row["id"] == d).unwrap();
    assert_eq!(first["status"], "open");
    assert_eq!(first["knowledge_id"], k);
    let text = s.detached(&["decision", "list", p]);
    assert!(String::from_utf8_lossy(&text.stdout).contains(k));
    assert_eq!(s.json(&["knowledge", "show", p, k])["node"]["status"], "open");
    let events = s.board().list_events(Some(p), None, None, 50, 0).unwrap();
    assert!(events.iter().any(|e| e.kind == "decision.linked" && e.data["knowledge_id"] == k));

    assert_eq!(s.detached(&["decision", "unlink", d]).status.code(), Some(5));
    let result = owner(&s, &["decision", "unlink", d]);
    assert_eq!(result["decision_id"], d);
    assert_eq!(result["unlinked"], true);
    assert_eq!(linked(&s, d), None);
    assert_eq!(s.detached(&["--actor", "user", "decision", "unlink", d]).status.code(), Some(3));
    let events = s.board().list_events(Some(p), None, None, 50, 0).unwrap();
    assert!(events.iter().any(|e| e.kind == "decision.unlinked" && e.data["knowledge_id"] == k));
}
