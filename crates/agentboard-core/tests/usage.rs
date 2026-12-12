//! Usage display: parsers on saved outputs (good and malformed), the cache, unknown-as-unknown, the
//! session journal sums and the configured-price estimate. No network, no model, no credential.
use agentboard_core::config::ModelPrice;
use agentboard_core::usage::*;
use agentboard_core::Config;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn fixture(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/usage").join(name)).unwrap()
}

/// A stand-in `omp` that prints `body` for `usage --json`, logs its argv and counts its calls.
fn standin(dir: &Path, body: &str, exit: i32) -> PathBuf {
    let bin = dir.join("omp");
    let out = dir.join("answer.txt");
    std::fs::write(&out, body).unwrap();
    std::fs::write(
        &bin,
        format!("#!/bin/sh\necho \"$@\" >> '{d}/argv.log'\ncat '{o}'\nexit {exit}\n", d = dir.display(), o = out.display()),
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    bin
}

fn cfg_with(bin: PathBuf, data: &Path) -> Config {
    let mut c = Config::default();
    c.omp.binary = Some(bin);
    c.paths.data_dir = Some(data.to_path_buf());
    c
}

#[test]
fn a_saved_output_parses_to_windows_without_any_account_identifier() {
    let w = parse_omp_usage(&fixture("omp_usage_ok.json")).unwrap();
    assert_eq!(w.len(), 2);
    assert_eq!((w[0].provider.as_str(), w[0].window.as_str(), w[0].used_percent, w[0].resets_at_ms), ("openai-codex", "5 hours", Some(12.5), Some(1797087244000)));
    assert_eq!(w[1].window, "7 days");
    assert!((w[1].used_percent.unwrap() - 1.0).abs() < 1e-9);
    assert_eq!(w[1].status.as_deref(), Some("ok"));
    let dump = serde_json::to_string(&w).unwrap();
    assert!(!dump.contains("example.invalid") && !dump.contains("acct-secret"), "{dump}");
}

#[test]
fn several_accounts_are_numbered_and_missing_labels_and_fractions_are_derived() {
    let w = parse_omp_usage(&fixture("omp_usage_two_accounts.json")).unwrap();
    assert_eq!(w.len(), 2);
    assert_eq!((w[0].account, w[0].used_percent), (1, Some(50.0)));
    assert_eq!((w[1].account, w[1].window.as_str(), w[1].used_percent), (2, "7 days", Some(90.0)));
    let u = ProviderUsage { fetched_at_ms: now_ms(), windows: w, unknown: None };
    let text = provider_lines(&u).join("\n");
    assert!(text.contains("anthropic (account 2) 7 days: 90.0% used"), "{text}");
}

#[test]
fn malformed_or_unrecognised_outputs_are_errors_never_numbers() {
    for f in ["omp_usage_truncated.json", "omp_usage_other_shape.json", "omp_usage_text_only.txt"] {
        let r = parse_omp_usage(&fixture(f));
        assert!(r.is_err(), "{f}: {r:?}");
    }
    assert!(parse_omp_usage("").is_err());
    assert!(parse_omp_usage("[]").is_err());
    // a window without a number stays unknown, it is not turned into 0
    let w = parse_omp_usage(&fixture("omp_usage_no_number.json")).unwrap();
    assert_eq!(w[0].used_percent, None);
    assert!(window_line(&w[0], false, now_ms()).contains("unknown"));
}

#[test]
fn the_command_is_called_with_fixed_arguments_and_the_answer_is_cached_with_its_age() {
    let d = tempfile::tempdir().unwrap();
    let cfg = cfg_with(standin(d.path(), &fixture("omp_usage_ok.json"), 0), d.path());
    let a = provider_usage(&cfg, false);
    assert!(a.unknown.is_none() && a.windows.len() == 2);
    let b = provider_usage(&cfg, false);
    assert_eq!(a.fetched_at_ms, b.fetched_at_ms, "the second call must come from the cache");
    let log = std::fs::read_to_string(d.path().join("argv.log")).unwrap();
    assert_eq!(log.lines().collect::<Vec<_>>(), vec!["usage --json"], "one call, no credential or other argument");
    assert!(provider_lines(&b).iter().any(|l| l.contains("fetched 0s ago") || l.contains("fetched 1s ago")), "{:?}", provider_lines(&b));
    // forcing asks again
    provider_usage(&cfg, true);
    assert_eq!(std::fs::read_to_string(d.path().join("argv.log")).unwrap().lines().count(), 2);
    // an old answer says how old it is
    let old = ProviderUsage { fetched_at_ms: now_ms() - 5 * 60_000, ..a };
    assert!(provider_lines(&old).iter().any(|l| l.contains("fetched 5m ago")));
}

#[test]
fn every_failure_is_unknown_with_a_reason_and_never_the_previous_numbers() {
    let d = tempfile::tempdir().unwrap();
    // missing binary
    let mut cfg = cfg_with(d.path().join("nope"), d.path());
    let u = fetch_provider_usage(&cfg);
    assert!(u.windows.is_empty() && u.unknown.as_deref().unwrap().contains("not available"), "{u:?}");
    // exit code != 0
    cfg.omp.binary = Some(standin(d.path(), "boom\n", 3));
    let u = fetch_provider_usage(&cfg);
    assert!(u.windows.is_empty() && u.unknown.as_deref().unwrap().contains("failed"), "{u:?}");
    // garbage output, then the text-only format
    cfg.omp.binary = Some(standin(d.path(), "not json at all", 0));
    let u = fetch_provider_usage(&cfg);
    assert!(u.windows.is_empty() && u.unknown.as_deref().unwrap().contains("not recognised"), "{u:?}");
    // no accounts
    cfg.omp.binary = Some(standin(d.path(), r#"{"reports":[]}"#, 0));
    assert!(fetch_provider_usage(&cfg).unknown.as_deref().unwrap().contains("no authenticated account"));
    // a good answer followed by a failure: the failure shows no windows
    let d2 = tempfile::tempdir().unwrap();
    let mut cfg2 = cfg_with(standin(d2.path(), &fixture("omp_usage_ok.json"), 0), d2.path());
    assert!(provider_usage(&cfg2, true).unknown.is_none());
    cfg2.omp.binary = Some(d2.path().join("omp"));
    standin(d2.path(), "", 1);
    let after = provider_usage(&cfg2, true);
    assert!(after.windows.is_empty() && after.unknown.is_some());
    assert!(provider_lines(&after)[0].starts_with("provider windows: unknown ("));
}

#[test]
fn a_command_that_does_not_answer_in_time_is_unknown() {
    let d = tempfile::tempdir().unwrap();
    let bin = d.path().join("omp");
    std::fs::write(&bin, "#!/bin/sh\nexec sleep 30\n").unwrap();
    std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let cfg = cfg_with(bin, d.path());
    let t = std::time::Instant::now();
    let u = fetch_provider_usage_within(&cfg, Duration::from_millis(500));
    assert!(t.elapsed() < Duration::from_secs(10));
    assert!(u.unknown.as_deref().unwrap().contains("did not answer"), "{u:?}");
}

fn write_journal(dir: &Path, name: &str, lines: &[&str]) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(name), lines.join("\n") + "\n").unwrap();
}

fn assistant(provider: &str, model: &str, input: u64, cache: u64, output: u64) -> String {
    format!(r#"{{"type":"message","id":"x","message":{{"role":"assistant","provider":"{provider}","model":"{model}","content":[],"usage":{{"input":{input},"output":{output},"cacheRead":{cache},"cacheWrite":7,"totalTokens":1,"cost":{{"total":99.0}}}}}}}}"#)
}

#[test]
fn a_synthetic_journal_is_summed_per_run_and_unreadable_lines_are_reported() {
    let d = tempfile::tempdir().unwrap();
    let cfg = cfg_with(PathBuf::from("/nonexistent"), d.path());
    let sessions = cfg.run_dir("r-1").join("sessions");
    write_journal(&sessions.join("--agentboard--"), "a.jsonl", &[
        r#"{"type":"session","id":"s"}"#,
        &assistant("p", "m1", 100, 1000, 10),
        r#"{"type":"message","message":{"role":"user","content":"hi","usage":{"input":5000}}}"#,
        "this line is not json {",
        &assistant("p", "m1", 50, 2000, 5),
        r#"{"type":"message","message":{"role":"assistant","content":[]}}"#,
    ]);
    write_journal(&sessions, "sub.jsonl", &[&assistant("p", "m2", 1, 2, 3)]);
    let u = run_usage(&cfg, "r-1");
    assert!(u.unknown.is_none());
    assert_eq!((u.total.calls, u.total.input, u.total.cache_read, u.total.output), (3, 151, 3002, 18));
    assert_eq!(u.by_model["p/m1"].calls, 2);
    assert_eq!(u.unreadable_lines, 1);
    assert_eq!(u.journal_files, 2);
    assert!(u.cost.is_none(), "no prices configured: tokens only, the journal's own cost is not used");
    let t = run_usage_text(&u);
    assert!(t.contains("from the session log") && t.contains("3 model calls") && t.contains("1 unreadable"), "{t}");
    // a changed journal is re-read
    write_journal(&sessions, "sub.jsonl", &[&assistant("p", "m2", 1, 2, 3), &assistant("p", "m2", 1, 2, 3)]);
    assert_eq!(run_usage(&cfg, "r-1").total.calls, 4);
}

#[test]
fn a_missing_or_empty_or_unreadable_journal_is_unknown_not_zero() {
    let d = tempfile::tempdir().unwrap();
    let cfg = cfg_with(PathBuf::from("/nonexistent"), d.path());
    let u = run_usage(&cfg, "r-none");
    assert!(u.unknown.as_deref().unwrap().contains("no session log"), "{u:?}");
    assert!(run_usage_text(&u).starts_with("usage: unknown ("));
    std::fs::create_dir_all(cfg.run_dir("r-empty").join("sessions")).unwrap();
    assert!(run_usage(&cfg, "r-empty").unknown.is_some());
    // a journal without any assistant message is a known zero
    write_journal(&cfg.run_dir("r-zero").join("sessions"), "a.jsonl", &[r#"{"type":"session"}"#]);
    let z = run_usage(&cfg, "r-zero");
    assert!(z.unknown.is_none() && z.total.calls == 0);
}

#[test]
fn cost_exists_only_with_configured_prices_and_says_what_is_not_priced() {
    let d = tempfile::tempdir().unwrap();
    let mut cfg = cfg_with(PathBuf::from("/nonexistent"), d.path());
    for r in ["r-a", "r-b"] {
        write_journal(&cfg.run_dir(r).join("sessions"), "a.jsonl", &[&assistant("prov", "m1", 1_000_000, 2_000_000, 500_000), &assistant("prov", "other", 10, 10, 10)]);
    }
    assert!(run_usage(&cfg, "r-a").cost.is_none());
    assert!(project_usage(&cfg, &["r-a".into()]).cost.is_none());
    cfg.prices.insert("prov/m1".into(), ModelPrice { input: 2.0, cache_read: 0.5, output: 10.0 });
    let u = run_usage(&cfg, "r-a");
    let c = u.cost.unwrap();
    assert!((c.amount - (2.0 + 1.0 + 5.0)).abs() < 1e-9, "{c:?}");
    assert_eq!(c.unpriced_models, vec!["prov/other".to_string()]);
    assert!(cost_text(&c).contains("estimate from configured prices") && cost_text(&c).contains("prov/other"));
    // the bare model name works as the key too
    cfg.prices.clear();
    cfg.prices.insert("m1".into(), ModelPrice { input: 1.0, cache_read: 0.0, output: 0.0 });
    assert!((run_usage(&cfg, "r-a").cost.unwrap().amount - 1.0).abs() < 1e-9);
    // project: sum of its runs; a run with no log counts as unknown, not as zero
    let p = project_usage(&cfg, &["r-a".into(), "r-b".into(), "r-gone".into()]);
    assert_eq!((p.runs, p.runs_with_unknown_usage, p.total.calls), (3, 1, 4));
    assert!((p.cost.unwrap().amount - 2.0).abs() < 1e-9);
}

#[test]
fn prices_load_from_the_toml_config() {
    let d = tempfile::tempdir().unwrap();
    let f = d.path().join("c.toml");
    std::fs::write(&f, "[prices.\"openai-codex/gpt-6-luna\"]\ninput = 1.5\ncache_read = 0.15\noutput = 6\n").unwrap();
    let cfg = Config::load_from(&f).unwrap();
    let p = price_for(&cfg, "openai-codex/gpt-6-luna").unwrap();
    assert_eq!((p.input, p.cache_read, p.output), (1.5, 0.15, 6.0));
    assert!(Config::default().prices.is_empty(), "no built-in price table");
}
