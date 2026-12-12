//! The cutover (step 7): Hermes and Pi are gone from AgentBoard, old data stays readable.

use agentboard_core::board::NewTask;
use agentboard_core::config::{Config, LEGACY_SECTIONS};
use agentboard_core::model::*;
use agentboard_core::{export, Board};
use std::path::{Path, PathBuf};

fn user() -> Actor {
    Actor::user("test")
}

fn board_in(dir: &Path) -> Board {
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(dir.join("data"));
    cfg.tmux.binary = dir.join("no-tmux").display().to_string();
    Board::open(cfg).unwrap()
}

/// A database that holds a run of the Pi days (`harness = 'pi'`, an old-style cage plan without an
/// agent section, a Pi session file and a report in its run dir).
fn board_with_old_pi_run(dir: &Path) -> (Board, Task) {
    let b = board_in(dir);
    let p = b.create_project(&user(), "Old", "", "").unwrap();
    let t = b.create_task(&user(), &NewTask { project_id: p.id.clone(), title: "from the Pi days".into(), description: "d".into(), acceptance_criteria: "a".into(), ..Default::default() }).unwrap();
    let plan = serde_json::json!({
        "caged": true, "network": true, "workdir": "/tmp", "git_metadata": "none (no repository)",
        "devices": "none: minimal /dev", "processes": "p", "env_passed": ["PATH"], "needs_user_approval": [],
        "warnings": [], "must_be_hidden": [],
        "mounts": [{"host": "/usr", "inside": "/usr", "writable": false, "optional": false, "why": "x"}]
    });
    b.conn
        .execute(
            "INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at,harness,permissions,pi_pid,pi_starttime,runner_pid,runner_starttime,boot_id)
             VALUES ('r-aaaaaaaaa2',?,?,'running',1,'ab-gone','/tmp','user@cli','2026-01-01T00:00:00.000Z','pi',?,999999,1,999998,1,'boot-of-before')",
            rusqlite::params![t.id, p.id, plan.to_string()],
        )
        .unwrap();
    let run_dir = b.cfg.run_dir("r-aaaaaaaaa2");
    std::fs::create_dir_all(run_dir.join("sessions")).unwrap();
    std::fs::write(run_dir.join("sessions/2026-01-01_pi.jsonl"), "{\"type\":\"session\"}\n").unwrap();
    (b, t)
}

#[test]
fn a_database_with_a_pi_run_opens_lists_exports_backs_up_and_reconciles() {
    let d = tempfile::tempdir().unwrap();
    let (b, t) = board_with_old_pi_run(d.path());
    drop(b);
    // opened again, as after an upgrade
    let b = board_in(d.path());
    let run = b.get_run("r-aaaaaaaaa2").unwrap();
    assert_eq!(run.harness, Harness::Pi);
    assert_eq!(run.harness.label(), "pi (removed)");
    assert_eq!(b.list_runs_for_task(&t.id).unwrap().len(), 1);
    assert_eq!(b.list_runs(None, true).unwrap().len(), 1);
    assert!(run.pi_pid.is_some() && run.pi_starttime.is_some(), "the column names stay");
    // the session file stays where it was
    assert!(b.cfg.run_dir(&run.id).join("sessions/2026-01-01_pi.jsonl").exists());

    let json = export::export_json(&b, &t.project_id).unwrap().to_string();
    assert!(json.contains("r-aaaaaaaaa2"), "the run is in the export");
    assert!(export::export_markdown(&b, &t.project_id).unwrap().contains("r-aaaaaaaaa2"));
    let dest = d.path().join("backup.sqlite3");
    let out = export::backup_database(&b, Some(&dest)).unwrap();
    let copy = rusqlite::Connection::open(out).unwrap();
    let harness: String = copy.query_row("SELECT harness FROM runs WHERE id='r-aaaaaaaaa2'", [], |r| r.get(0)).unwrap();
    assert_eq!(harness, "pi");

    // reconcile only records that nothing is alive any more; it starts and interprets nothing
    let changes = b.reconcile().unwrap();
    assert!(changes.iter().any(|c| c.contains("r-aaaaaaaaa2")), "{changes:?}");
    assert_eq!(b.get_run("r-aaaaaaaaa2").unwrap().status, RunStatus::Interrupted);

    // nothing can be started from it
    let plan: agentboard_core::cage::CagePlan = serde_json::from_value(run.permissions.clone()).unwrap();
    let err = b.agent_command(&run, &plan).unwrap_err().to_string();
    assert!(err.contains("removed"), "{err}");
    // cage-inspect still works on the stored plan
    let text = b.cage_inspect("r-aaaaaaaaa2", &[]).unwrap();
    assert!(text.contains("== identity"), "{text}");
}

#[test]
fn legacy_pi_and_hermes_sections_do_not_break_startup_and_doctor_warns_once() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("config.toml");
    std::fs::write(
        &path,
        "[paths]\nmin_free_mb = 1\n[pi]\nmodel = \"x/y\"\nagent_dir = \"/nowhere\"\nrelease_dir = \"/nowhere\"\n[hermes]\nbinary = \"hermes\"\nargs = [\"-m\", \"a\"]\n[run]\nharness = \"omp\"\n[omp]\nmodel = \"stand/model\"\n",
    )
    .unwrap();
    let cfg = Config::load_from(&path).unwrap();
    assert_eq!(cfg.legacy_keys, LEGACY_SECTIONS.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(cfg.omp.model.as_deref(), Some("stand/model"));
    assert!(!cfg.to_toml().contains("[pi]") && !cfg.to_toml().contains("[hermes]"), "the effective configuration has no such sections");
    let mut cfg = cfg;
    cfg.paths.data_dir = Some(d.path().join("data"));
    Board::open(cfg.clone()).unwrap();
    let old: Vec<_> = agentboard_core::doctor::run_checks(&cfg).into_iter().filter(|c| c.name == "config (old sections)").collect();
    assert_eq!(old.len(), 1, "exactly one warning");
    assert_eq!(old[0].status, "warn");
    assert!(old[0].detail.contains("[pi]") && old[0].detail.contains("[hermes]"));
    // a clean configuration has none
    let clean = agentboard_core::doctor::run_checks(&Config::default());
    assert!(!clean.iter().any(|c| c.name == "config (old sections)"));
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        if name == "target" || name == ".git" || name == "node_modules" {
            continue;
        }
        if p.is_dir() {
            walk(&p, out);
        } else if matches!(p.extension().and_then(|x| x.to_str()), Some("rs" | "md" | "ts" | "toml" | "py")) {
            out.push(p);
        }
    }
}

/// No Hermes or Pi code path remains. The words may stay only where they are history or legacy handling.
#[test]
fn no_hermes_or_pi_worker_code_path_remains() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for gone in ["crates/agentboard-core/src/hermes.rs", "hermes-skill", "pi-extension/agentboard.ts"] {
        assert!(!root.join(gone).exists(), "{gone} must be gone");
    }
    // files that may mention the words, and why
    let allowed: &[&str] = &[
        "crates/agentboard-core/tests/cutover.rs",      // this test
        "crates/agentboard-core/src/config.rs",         // LEGACY_SECTIONS: old [pi]/[hermes] keys are ignored
        "crates/agentboard-core/src/cage.rs",           // ~/.pi/agent and ~/.hermes stay hidden from every cage
        "crates/agentboard-core/tests/fixtures/recipes/probe/probe.py", // the recipe probe checks the same paths are hidden
        "crates/agentboard-cli/tests/omp_real.rs",      // checks ~/.pi is hidden in the real cage
        "docs/acceptance.md", "docs/operations.md", "docs/security.md", "README.md", // historical notes / removal notes
        "docs/handoff/ui-compact-rework.md",
    ];
    let mut files = vec![];
    walk(&root, &mut files);
    let mut hits = vec![];
    for f in files {
        let rel = f.strip_prefix(&root).unwrap().to_string_lossy().to_string();
        if allowed.contains(&rel.as_str()) {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        for (i, l) in text.lines().enumerate() {
            let low = l.to_lowercase();
            if low.contains("hermes") || l.contains("pi_command") || l.contains("PI_RELEASE") || l.contains("pi-extension/agentboard.ts") || l.contains("pi_release_dir") || l.contains("pi_node_dir") {
                hits.push(format!("{rel}:{}: {}", i + 1, l.trim()));
            }
        }
    }
    assert!(hits.is_empty(), "leftovers:\n{}", hits.join("\n"));
}
