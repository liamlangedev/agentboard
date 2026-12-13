//! `agentboard usage` and `run show` through the real binary: display only, unknown as unknown.
mod common;
use common::{make_executable, Scratch};

fn insert_run(s: &Scratch, task: &str, id: &str) {
    let b = s.board();
    let t = b.get_task(task).unwrap();
    b.conn
        .execute(
            "INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at,ended_at) VALUES (?,?,?,'exited',1,'ab-x','/tmp','test','2026-01-01T00:00:00.000Z','2026-01-01T01:00:00.000Z')",
            [id, task, t.project_id.as_str()],
        )
        .unwrap();
}

fn msg(model: &str, i: u64, c: u64, o: u64) -> String {
    format!(r#"{{"type":"message","message":{{"role":"assistant","provider":"prov","model":"{model}","usage":{{"input":{i},"output":{o},"cacheRead":{c}}}}}}}"#)
}

#[test]
fn usage_and_run_show_display_windows_tokens_and_an_estimate_only_from_configured_prices() {
    let s = Scratch::new("usage", "[prices.\"prov/m1\"]\ninput = 2\ncache_read = 1\noutput = 10\n");
    let omp = s.path().join("bin/omp");
    std::fs::create_dir_all(omp.parent().unwrap()).unwrap();
    let fixture = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../agentboard-core/tests/fixtures/usage/omp_usage_ok.json")).unwrap();
    // the saved answer has fixed reset times; "resets in ..." needs them in the future whenever the test runs
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
    let fixture = fixture.replace("1797087244000", &(now_ms + 3 * 3600 * 1000).to_string()).replace("1797660000000", &(now_ms + 6 * 86400 * 1000).to_string());
    std::fs::write(s.path().join("answer.json"), fixture).unwrap();
    make_executable(&omp, &format!("#!/bin/sh\n[ \"$1 $2\" = \"usage --json\" ] || exit 9\ncat '{}/answer.json'\n", s.path().display()));
    s.use_omp(&omp, "");
    let task = s.ready_task();
    insert_run(&s, &task, "r-aaaaaaaaa1");
    insert_run(&s, &task, "r-aaaaaaaaa2");
    let sess = s.run_dir("r-aaaaaaaaa1").join("sessions");
    std::fs::create_dir_all(&sess).unwrap();
    std::fs::write(sess.join("j.jsonl"), format!("{}\n{}\n{}\n", msg("m1", 1_000_000, 1_000_000, 100_000), msg("m1", 1_000_000, 0, 0), msg("m2", 5, 5, 5))).unwrap();

    let out = s.detached(&["usage"]);
    let t = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{t}{}", String::from_utf8_lossy(&out.stderr));
    assert!(t.contains("openai-codex 5 hours: 12.5% used, resets in"), "{t}");
    assert!(t.contains("openai-codex 7 days: 1.0% used"), "{t}");
    assert!(t.contains("from `omp usage`, fetched"), "{t}");
    assert!(t.contains("3 model calls, input 2,000,005"), "{t}");
    assert!(t.contains("1 run(s) with unknown usage"), "the run without a log is unknown, not zero: {t}");
    assert!(t.contains("estimate from configured prices") && t.contains("prov/m2"), "{t}");
    assert!(!t.contains("example.invalid"));

    let j = s.json(&["usage"]);
    assert_eq!(j["provider_windows"]["windows"].as_array().unwrap().len(), 2);
    // 2 + 1 + 1 (second call input) ... = 2*1 + 1*1 + 10*0.1 + 2*1 = 6.0
    let amount = j["projects"][0]["usage"]["cost"]["amount"].as_f64().unwrap();
    assert!((amount - 6.0).abs() < 1e-9, "{j}");

    // run show: tokens with their origin; a run without a log says unknown
    let o = String::from_utf8_lossy(&s.detached(&["run", "show", "r-aaaaaaaaa1"]).stdout).to_string();
    assert!(o.contains("usage (from the session log): 3 model calls") && o.contains("estimate from configured prices"), "{o}");
    let o = String::from_utf8_lossy(&s.detached(&["run", "show", "r-aaaaaaaaa2"]).stdout).to_string();
    assert!(o.contains("usage: unknown ("), "{o}");

    // no omp at all: unknown with the reason, the command still succeeds
    let s2 = Scratch::new("usage2", "[omp]\nbinary = \"/nonexistent/omp\"\n");
    let out = s2.detached(&["usage"]);
    let t = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && t.contains("provider windows: unknown (omp is not available"), "{t}");
}
