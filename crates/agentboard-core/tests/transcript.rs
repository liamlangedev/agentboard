//! The read-only transcript of omp session logs: a real journal written by omp 19.4.11 (scripted provider),
//! long tool output clipped with a visible marker, a log that is not omp JSONL, damaged lines.
use agentboard_core::transcript::*;
use std::path::Path;

fn fixture_dir(tag: &str) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let sess = d.path().join("sessions");
    std::fs::create_dir_all(&sess).unwrap();
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/chats/omp-session.jsonl"), sess.join(format!("{tag}.jsonl"))).unwrap();
    d
}

#[test]
fn a_real_omp_journal_reads_in_order_with_user_assistant_and_tool_messages() {
    let d = fixture_dir("2026-01-01T00-00-00Z_x");
    let t = read_transcript(&d.path().join("sessions"), false);
    assert!(t.unreadable.is_none(), "{:?}", t.unreadable);
    let kinds: Vec<(&str, Option<&str>)> = t.items.iter().filter(|i| i.kind != "note").map(|i| (i.kind.as_str(), i.tool.as_deref())).collect();
    assert_eq!(kinds, vec![("user", None), ("tool call", Some("bash")), ("tool result", Some("bash")), ("assistant", None)]);
    let text = render_text(&t);
    let order = |needle: &str| text.find(needle).unwrap_or_else(|| panic!("{needle} missing in\n{text}"));
    assert!(order("please run a demo") < order("echo hello-from-tool") && order("echo hello-from-tool") < order("all done here"));
    assert!(text.contains("model: agentboard-fake/scripted") && text.contains("session ended"));
}

#[test]
fn long_tool_output_is_clipped_with_a_visible_marker_and_full_shows_everything() {
    let d = tempfile::tempdir().unwrap();
    let sess = d.path().join("s");
    std::fs::create_dir_all(&sess).unwrap();
    let big = "x".repeat(5000);
    let long_assistant = "y".repeat(5000);
    let lines = [
        serde_json::json!({"type":"message","timestamp":"t1","message":{"role":"user","content":[{"type":"text","text":"go"}]}}),
        serde_json::json!({"type":"message","timestamp":"t2","message":{"role":"toolResult","toolName":"bash","content":[{"type":"text","text":big}]}}),
        serde_json::json!({"type":"message","timestamp":"t3","message":{"role":"assistant","content":[{"type":"text","text":long_assistant}]}}),
    ];
    std::fs::write(sess.join("a.jsonl"), lines.iter().map(|l| l.to_string()).collect::<Vec<_>>().join("\n")).unwrap();
    let t = read_transcript(&sess, false);
    let tool = t.items.iter().find(|i| i.kind == "tool result").unwrap();
    assert!(tool.clipped && tool.full_chars == 5000 && tool.text.contains("clipped: 2000 of 5000 characters shown") && tool.text.contains("--full"), "{}", tool.text);
    let a = t.items.iter().find(|i| i.kind == "assistant").unwrap();
    assert!(!a.clipped && a.text.len() == 5000, "what the agent said is never clipped");
    let f = read_transcript(&sess, true);
    assert!(f.items.iter().all(|i| !i.clipped) && f.items.iter().find(|i| i.kind == "tool result").unwrap().text.len() == 5000);
}

#[test]
fn a_log_that_is_not_omp_jsonl_says_format_not_readable_and_damaged_lines_are_counted() {
    let d = tempfile::tempdir().unwrap();
    let s = d.path().join("s");
    std::fs::create_dir_all(&s).unwrap();
    std::fs::write(s.join("old.jsonl"), "binary-ish \u{1}\u{2} not json\nanother one\n").unwrap();
    let t = read_transcript(&s, false);
    assert!(t.items.is_empty() && t.unreadable.as_deref().unwrap().contains("format not readable"), "{t:?}");
    assert_eq!(render_text(&t).trim(), t.unreadable.unwrap());
    // one good message plus one damaged line: readable, with the damage reported
    std::fs::write(s.join("old.jsonl"), "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n{oops\n").unwrap();
    let t = read_transcript(&s, false);
    assert!(t.unreadable.is_none() && t.items.len() == 1 && t.unreadable_lines == 1, "{t:?}");
    // no log at all
    let t = read_transcript(&d.path().join("missing"), false);
    assert!(t.unreadable.as_deref().unwrap().contains("no session log"));
}
