//! Step 5: offline recipes, validation of their output, evidence storage, comparison. No agent, no model:
//! the recipes are small Python scripts run in the real recipe cage (bubblewrap).

use agentboard_core::board::NewTask;
use agentboard_core::evidence::Comparison;
use agentboard_core::model::*;
use agentboard_core::{AbError, Board, Config};
use std::path::{Path, PathBuf};

fn user() -> Actor {
    Actor::user("test")
}
fn actor(kind: &str) -> Actor {
    Actor { kind: kind.into(), via: "cli".into() }
}

pub struct Env {
    pub dir: tempfile::TempDir,
    pub b: Board,
    pub task: Task,
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/recipes").join(name)
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let t = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &t);
        } else {
            std::fs::copy(e.path(), &t).unwrap();
        }
    }
}

pub const REFERENCE: &str = "case,reference\nc1,1.0\nc2,2.0\nc3,3.0\nc4,4.0\nc5,5.0\nc6,6.0\n";
pub const MEASURED: &str = "case,measured\nc1,1.1\nc2,2.2\nc3,3.0\nc4,6.0\nc5,5.3\nc6,6.0\n";
pub const MEASURED_FIXED: &str = "case,measured\nc1,1.1\nc2,2.2\nc3,3.0\nc4,4.2\nc5,5.3\nc6,6.0\n";

impl Env {
    pub fn new() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.paths.data_dir = Some(dir.path().join("data"));
        let b = Board::open(cfg).unwrap();
        let p = b.create_project(&user(), "p", "", "").unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir_all(work.join("data")).unwrap();
        std::fs::write(work.join("data/reference.csv"), REFERENCE).unwrap();
        std::fs::write(work.join("data/measured.csv"), MEASURED).unwrap();
        let task = b.create_task(&user(), &NewTask { project_id: p.id.clone(), title: "t".into(), description: "d".into(), acceptance_criteria: "a".into(), ..Default::default() }).unwrap();
        Env { dir, b, task }
    }

    pub fn work(&self) -> PathBuf {
        self.dir.path().join("work")
    }

    /// A run row (no process) that worked in `root`.
    pub fn run_in(&self, id: &str, root: &Path) -> String {
        self.b
            .conn
            .execute(
                "INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,worktree_path,created_by,created_at,ended_at) VALUES (?,?,?,'exited',1,'ab-x',?,?,'test','2026-01-01T00:00:00.000Z','2026-01-01T01:00:00.000Z')",
                rusqlite::params![id, self.task.id, self.task.project_id, root.to_str().unwrap(), root.to_str().unwrap()],
            )
            .unwrap();
        id.to_string()
    }

    pub fn run(&self) -> String {
        self.run_in("r-aaaaaaaaa1", &self.work())
    }

    /// A copy of a fixture recipe below the scratch dir (so a test can change it).
    pub fn recipe(&self, name: &str) -> PathBuf {
        let to = self.dir.path().join("recipes").join(name);
        copy_dir(&fixture(name), &to);
        to
    }

    pub fn approved(&self, name: &str) -> PathBuf {
        let r = self.recipe(name);
        self.b.approve_recipe(&user(), r.to_str().unwrap()).unwrap();
        r
    }
}

fn p(kv: &[(&str, &str)]) -> Vec<(String, String)> {
    kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn run_toy(e: &Env, recipe: &Path, run: &str, params: &[(&str, &str)]) -> agentboard_core::evidence::AttemptDetail {
    e.b.run_recipe(&user(), recipe.to_str().unwrap(), run, &p(params)).unwrap()
}

fn case<'a>(d: &'a agentboard_core::evidence::AttemptDetail, id: &str) -> &'a agentboard_core::evidence::CaseRow {
    d.cases.iter().find(|c| c.case_id == id).unwrap_or_else(|| panic!("no case {id}"))
}

// ------------------------------------------------------------------ the happy path and the failing case

#[test]
fn a_recipe_recomputes_a_known_failure_and_the_known_passes_without_any_agent() {
    let e = Env::new();
    let run = e.run();
    let r = e.approved("toy");
    let d = run_toy(&e, &r, &run, &[]);
    assert_eq!(d.attempt.status, "complete", "{}", d.attempt.reason);
    assert_eq!(d.counts.line(), "5 of 6 cases ok, 1 failed, 0 missing");
    assert_eq!(case(&d, "c4").status, "failed");
    assert_eq!(case(&d, "c4").values["error"].unit, "m");
    assert!((case(&d, "c4").values["error"].value - 2.0).abs() < 1e-9);
    assert_eq!(case(&d, "c1").status, "ok");
    // failing cases come first, in the stored table too
    assert_eq!(d.cases[0].case_id, "c4");
    let stored = e.b.attempt_detail(&d.attempt.id).unwrap();
    assert_eq!(stored.cases[0].case_id, "c4");
    assert_eq!(stored.attempt.parameters["scale"], 1.0);
    assert_eq!(stored.attempt.inputs.len(), 1);
    assert_eq!(stored.attempt.inputs[0].path, "data/reference.csv");
    assert_eq!(stored.attempt.environment["cage"]["network"], false);
    // a deliberate repeat is a new attempt, not a reuse
    let again = run_toy(&e, &r, &run, &[]);
    assert_ne!(again.attempt.id, d.attempt.id);
    assert_eq!(e.b.list_attempts(&e.task.id).unwrap().len(), 2);
}

#[test]
fn a_scale_parameter_changes_the_numbers_and_is_recorded_typed() {
    let e = Env::new();
    let run = e.run();
    let r = e.approved("toy");
    let d = run_toy(&e, &r, &run, &[("scale", "0.1")]);
    assert_eq!(d.counts.line(), "6 of 6 cases ok, 0 failed, 0 missing");
    assert_eq!(d.attempt.parameters["scale"], 0.1);
    // outside the contract is refused before anything runs
    let err = e.b.run_recipe(&user(), r.to_str().unwrap(), &run, &p(&[("scale", "100")])).unwrap_err();
    assert!(err.to_string().contains("outside"), "{err}");
    let err = e.b.run_recipe(&user(), r.to_str().unwrap(), &run, &p(&[("nope", "1")])).unwrap_err();
    assert!(err.to_string().contains("no parameter"), "{err}");
    let err = e.b.run_recipe(&user(), r.to_str().unwrap(), &run, &p(&[("fault", "rm -rf")])).unwrap_err();
    assert!(err.to_string().contains("not one of"), "{err}");
}

// ------------------------------------------------------------------ trust

#[test]
fn a_new_recipe_is_untrusted_a_changed_one_is_untrusted_again_and_only_the_owner_pins() {
    let e = Env::new();
    let run = e.run();
    let r = e.recipe("toy");
    // worker-written, never approved: not runnable
    let err = e.b.run_recipe(&user(), r.to_str().unwrap(), &run, &[]).unwrap_err();
    assert!(matches!(err, AbError::Conflict(_)) && err.to_string().contains("untrusted"), "{err}");
    assert!(!e.b.recipe_info(r.to_str().unwrap()).unwrap().trusted);
    // neither a worker nor the planner pins it
    for who in ["agent", "orchestrator", "hermes", "script"] {
        let err = e.b.approve_recipe(&actor(who), r.to_str().unwrap()).unwrap_err();
        assert!(matches!(err, AbError::ApprovalRequired(_)), "{who}: {err}");
    }
    assert!(!e.b.recipe_info(r.to_str().unwrap()).unwrap().trusted);
    let info = e.b.approve_recipe(&user(), r.to_str().unwrap()).unwrap();
    assert!(info.trusted && info.digest.len() == 64 && info.entry == ["python3", "run.py"]);
    assert_eq!(run_toy(&e, &r, &run, &[]).attempt.status, "complete");
    // any change of any file makes it untrusted again, also a file the entry command runs
    let script = std::fs::read_to_string(r.join("run.py")).unwrap();
    std::fs::write(r.join("run.py"), format!("{script}\n# tampered\n")).unwrap();
    assert!(!e.b.recipe_info(r.to_str().unwrap()).unwrap().trusted);
    let err = e.b.run_recipe(&user(), r.to_str().unwrap(), &run, &[]).unwrap_err();
    assert!(err.to_string().contains("untrusted"), "{err}");
    // restoring the exact bytes restores the pin (the pin is the digest of the files)
    std::fs::write(r.join("run.py"), script).unwrap();
    assert!(e.b.recipe_info(r.to_str().unwrap()).unwrap().trusted);
    // a new file counts as a change, too
    std::fs::write(r.join("extra.py"), "x = 1\n").unwrap();
    assert!(!e.b.recipe_info(r.to_str().unwrap()).unwrap().trusted);
}

#[test]
fn running_is_the_owners_action_and_a_symlink_in_a_recipe_is_refused() {
    let e = Env::new();
    let run = e.run();
    let r = e.approved("toy");
    for who in ["agent", "orchestrator", "hermes", "script", "runner"] {
        let err = e.b.run_recipe(&actor(who), r.to_str().unwrap(), &run, &[]).unwrap_err();
        assert!(matches!(err, AbError::ApprovalRequired(_)), "{who}: {err}");
    }
    assert!(e.b.list_attempts(&e.task.id).unwrap().is_empty(), "a refused run leaves no attempt");
    // the preview is not an action: anyone may look
    let pv = e.b.recipe_preview(r.to_str().unwrap(), &run, &[]).unwrap();
    assert!(pv.blockers.is_empty() && pv.cases == 6 && pv.cage.network == "none" && pv.cage.devices == "none");
    assert_eq!(pv.inputs.len(), 1);
    // a symlink inside a recipe (it could point anywhere) is refused when the recipe is read
    std::os::unix::fs::symlink("/etc/passwd", r.join("link")).unwrap();
    let err = e.b.recipe_info(r.to_str().unwrap()).unwrap_err();
    assert!(err.to_string().contains("symlink"), "{err}");
}

#[test]
fn an_input_pattern_that_matches_nothing_blocks_the_run() {
    let e = Env::new();
    let run = e.run();
    let r = e.approved("toy");
    std::fs::remove_file(e.work().join("data/reference.csv")).unwrap();
    let pv = e.b.recipe_preview(r.to_str().unwrap(), &run, &[]).unwrap();
    assert!(pv.blockers.iter().any(|b| b.contains("matches no file")), "{:?}", pv.blockers);
    assert!(e.b.run_recipe(&user(), r.to_str().unwrap(), &run, &[]).is_err());
}

// ------------------------------------------------------------------ validation: nothing ever improves an average

fn fault(e: &Env, f: &str) -> agentboard_core::evidence::AttemptDetail {
    let r = e.approved("toy");
    e.b.run_recipe(&user(), r.to_str().unwrap(), "r-aaaaaaaaa1", &p(&[("fault", f)])).unwrap()
}

#[test]
fn every_violation_of_the_contract_gives_the_right_status_and_never_counts_as_ok() {
    let e = Env::new();
    e.run();
    let ok_baseline = fault(&e, "none").counts.ok;
    assert_eq!(ok_baseline, 5);

    // missing case
    let d = fault(&e, "missing");
    assert_eq!(d.attempt.status, "incomplete");
    assert_eq!(case(&d, "c3").status, "missing");
    assert_eq!(d.counts.missing, 1);
    assert_eq!(d.counts.expected, 6, "a missing case stays in the denominator");
    assert!(d.counts.ok < ok_baseline);
    assert_eq!(d.counts.line(), "4 of 6 cases ok, 1 failed, 1 missing");

    // duplicate: neither row counts
    let d = fault(&e, "duplicate");
    assert_eq!(d.attempt.status, "incomplete");
    assert_eq!(case(&d, "c1").status, "duplicate");
    assert!(case(&d, "c1").values.is_empty());
    assert_eq!(d.counts.ok, 4);

    // wrong id: the row of c2 is gone (missing), the unknown id is an anomaly, not a case
    let d = fault(&e, "wrong_id");
    assert_eq!(d.attempt.status, "incomplete");
    assert_eq!(case(&d, "c2").status, "missing");
    assert!(d.attempt.anomalies.iter().any(|a| a.contains("zz9") && a.contains("not in the expected inventory")), "{:?}", d.attempt.anomalies);
    assert!(d.cases.iter().all(|c| c.case_id != "zz9"));

    // NaN
    let d = fault(&e, "nan");
    assert_eq!(d.attempt.status, "incomplete");
    assert_eq!(case(&d, "c2").status, "invalid");
    assert!(case(&d, "c2").note.contains("finite") || case(&d, "c2").note.contains("number"), "{}", case(&d, "c2").note);
    assert!(case(&d, "c2").values.is_empty());

    // wrong unit
    let d = fault(&e, "wrong_unit");
    assert_eq!(d.attempt.status, "incomplete");
    assert_eq!(case(&d, "c2").status, "invalid");
    assert!(case(&d, "c2").note.contains("unit 'mm'"), "{}", case(&d, "c2").note);

    // a status other than ok / failed, a value outside the contract, an artifact path outside the output dir
    let d = fault(&e, "bad_status");
    assert_eq!(case(&d, "c2").status, "invalid");
    let d = fault(&e, "extra_value");
    assert_eq!(case(&d, "c2").status, "invalid");
    let d = fault(&e, "path_escape");
    assert_eq!(case(&d, "c2").status, "invalid");
    assert!(case(&d, "c2").note.contains("relative"), "{}", case(&d, "c2").note);

    // a line that is not JSON at all
    let d = fault(&e, "garbage_line");
    assert_eq!(d.attempt.status, "incomplete");
    assert!(d.attempt.anomalies.iter().any(|a| a.contains("not valid JSON")));
    assert_eq!(d.counts.ok, 5, "the cases themselves were fine");

    // non-zero exit with every row present: rows kept, attempt incomplete
    let d = fault(&e, "exit1");
    assert_eq!(d.attempt.status, "incomplete");
    assert_eq!(d.attempt.exit_code, Some(1));
    assert!(d.attempt.reason.contains("exit status 1"), "{}", d.attempt.reason);
    assert_eq!(d.counts.expected, 6);

    // output over the limit (1 MB): killed or flagged, never complete
    let d = fault(&e, "huge");
    assert_eq!(d.attempt.status, "incomplete");
    assert!(d.attempt.reason.contains("output"), "{}", d.attempt.reason);
}

#[test]
fn a_timeout_kills_the_recipe_and_leaves_the_unfinished_case_missing() {
    let e = Env::new();
    e.run();
    let t = std::time::Instant::now();
    let d = fault(&e, "hang");
    assert!(t.elapsed().as_secs() < 30);
    assert_eq!(d.attempt.status, "incomplete");
    assert!(d.attempt.reason.contains("wall-time limit of 4 s"), "{}", d.attempt.reason);
    assert_eq!(case(&d, "c6").status, "missing");
    assert_eq!(d.counts.ok + d.counts.failed, 5);
    assert_eq!(d.counts.expected, 6);
    // nothing of the cage survives the kill
    let leftover = std::process::Command::new("sh").args(["-c", "pgrep -f 'time.sleep\\(600\\)' || true"]).output().unwrap();
    assert!(String::from_utf8_lossy(&leftover.stdout).trim().is_empty(), "a recipe process outlived its attempt");
}

#[test]
fn the_process_and_memory_limits_kill_the_attempt_and_it_is_never_complete() {
    let e = Env::new();
    e.run();
    let t = std::time::Instant::now();
    let d = fault(&e, "forks");
    assert_eq!(d.attempt.status, "incomplete");
    assert!(d.attempt.reason.contains("process limit of 16"), "{}", d.attempt.reason);
    assert_eq!(d.counts.ok, 0);
    let d = fault(&e, "memory");
    assert_eq!(d.attempt.status, "incomplete");
    assert!(d.attempt.reason.contains("memory limit of 512 MB"), "{}", d.attempt.reason);
    assert!(t.elapsed().as_secs() < 30, "the monitor must not wait for the wall limit");
}

#[test]
fn a_candidate_that_changes_while_the_recipe_runs_makes_the_attempt_unknown() {
    let e = Env::new();
    let run = e.run();
    let r = e.approved("toy");
    let file = e.work().join("data/measured.csv");
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(1200));
        std::fs::write(file, MEASURED_FIXED).unwrap();
    });
    // the hang gives the host time to change the work; the wall limit then ends the attempt
    let d = run_toy(&e, &r, &run, &[("fault", "hang")]);
    t.join().unwrap();
    assert_eq!(d.attempt.status, "unknown", "{}", d.attempt.reason);
    assert!(d.attempt.reason.contains("changed while the recipe ran"), "{}", d.attempt.reason);
}

#[test]
fn a_stored_candidate_that_no_longer_matches_its_work_is_refused() {
    let e = Env::new();
    let run = e.run();
    let r = e.approved("toy");
    let d = run_toy(&e, &r, &run, &[]);
    std::fs::write(e.work().join("data/measured.csv"), MEASURED_FIXED).unwrap();
    let err = e.b.run_recipe(&user(), r.to_str().unwrap(), &d.attempt.candidate_id, &[]).unwrap_err();
    assert!(matches!(err, AbError::Conflict(_)) && err.to_string().contains("changed since candidate"), "{err}");
    // naming the run captures its work as it is now: a new candidate, a new digest
    let d2 = run_toy(&e, &r, &run, &[]);
    assert_ne!(d2.attempt.candidate_digest, d.attempt.candidate_digest);
    assert_eq!(d2.counts.line(), "6 of 6 cases ok, 0 failed, 0 missing");
    // a digest prefix names the older stored candidate too, but only while it still matches
    assert!(e.b.run_recipe(&user(), r.to_str().unwrap(), &d2.attempt.candidate_digest[..16], &[]).is_ok());
    assert!(e.b.run_recipe(&user(), r.to_str().unwrap(), &d.attempt.candidate_digest[..16], &[]).is_err());
}

// ------------------------------------------------------------------ the cage

#[test]
fn inside_the_recipe_cage_there_is_no_network_credential_database_device_and_the_candidate_is_read_only() {
    let e = Env::new();
    let run = e.run();
    // things that must not exist inside: the board database (named by its host path), a credential-like
    // file next to the candidate and a secret in the environment of the calling process
    let canary = e.dir.path().join("canary-credential.txt");
    std::fs::write(&canary, "secret").unwrap();
    std::env::set_var("AB_TEST_CANARY_SECRET", "canary-value");
    let r = e.recipe("probe");
    let toml = std::fs::read_to_string(r.join("recipe.toml")).unwrap().replace(
        "entry = [\"python3\", \"probe.py\"]",
        &format!("entry = [\"python3\", \"probe.py\", {:?}, {:?}]", e.b.cfg.db_path().display().to_string(), canary.display().to_string()),
    );
    std::fs::write(r.join("recipe.toml"), toml).unwrap();
    e.b.approve_recipe(&user(), r.to_str().unwrap()).unwrap();
    let d = run_toy(&e, &r, &run, &[]);
    assert_eq!(d.attempt.status, "complete", "{} {}", d.attempt.reason, d.attempt.log);
    for c in &d.cases {
        assert_eq!(c.status, "ok", "{}: {} ({:?})", c.case_id, c.note, c.values);
    }
    assert_eq!(d.cases.len(), 6);
    // the candidate was not changed by the attempt
    assert!(!e.work().join("written-by-recipe").exists());
    // the plan itself: no network flag, no device nodes, no credential mounts, only what the plan names
    let plan = agentboard_core::cage::recipe_plan(&agentboard_core::cage::RecipePlanInput { cfg: &e.b.cfg, candidate_root: &e.work(), recipe_dir: &r, in_dir: &r, out_dir: &r, scratch_dir: &r });
    assert!(!plan.network && plan.device_nodes.is_empty() && plan.agent.is_none());
    assert!(plan.mounts.iter().all(|m| !m.credential));
    let args: Vec<String> = agentboard_core::cage::recipe_bwrap_args(&plan).iter().map(|a| a.to_string_lossy().to_string()).collect();
    assert!(!args.iter().any(|a| a == "--share-net" || a == "--dev-bind-try" || a == "--dev-bind"), "{args:?}");
    assert!(args.windows(3).any(|w| w[0] == "--ro-bind" && w[2] == "/agentboard/candidate"), "the candidate is mounted read-only");
}

// ------------------------------------------------------------------ artifacts

#[test]
fn a_plot_is_stored_content_addressed_and_read_back_checked_against_its_hash() {
    let e = Env::new();
    let run = e.run();
    let r = e.approved("plot");
    let d = run_toy(&e, &r, &run, &[]);
    assert_eq!(d.attempt.status, "complete", "{} {}", d.attempt.reason, d.attempt.log);
    let art = &d.cases[0].artifacts[0];
    assert_eq!((art.path.as_str(), art.format.as_str()), ("error.png", "png"));
    let bytes = e.b.read_blob(&art.sha256, 1 << 20).unwrap();
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(bytes.len() as u64, art.size);
    // the file lives below the data dir under its hash; changing it is noticed
    let path = e.b.blob_path(&art.sha256);
    assert!(path.starts_with(e.dir.path().join("data/evidence")));
    std::fs::write(&path, b"other").unwrap();
    assert!(e.b.read_blob(&art.sha256, 1 << 20).unwrap_err().to_string().contains("does not match its hash"));
    // a size bound for reading
    assert!(e.b.read_blob(&art.sha256, 3).is_err());
}

#[test]
fn artifact_checks_reject_a_fake_png_a_huge_png_a_symlink_and_a_path_outside() {
    use agentboard_core::evidence::validate_results;
    use agentboard_core::recipe::RecipeDef;
    let def = RecipeDef::parse("name = \"x\"\nversion = \"1\"\nentry = [\"true\"]\n[cases]\nids = [\"a\"]\n").unwrap();
    let out = tempfile::tempdir().unwrap();
    let inv = vec!["a".to_string()];
    let judge = |art: &str| validate_results(&def, &inv, &format!("{{\"case_id\":\"a\",\"status\":\"ok\",\"artifacts\":[\"{art}\"]}}\n"), out.path()).rows.remove(0).row;
    std::fs::write(out.path().join("fake.png"), b"not a png at all, just text long enough to pass the size").unwrap();
    assert_eq!(judge("fake.png").status, "invalid");
    // 5000 x 10 pixels: over the side limit
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend_from_slice(&[0, 0, 0, 13]);
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&5000u32.to_be_bytes());
    png.extend_from_slice(&10u32.to_be_bytes());
    png.extend_from_slice(&[8, 0, 0, 0, 0, 0, 0, 0, 0]);
    std::fs::write(out.path().join("wide.png"), &png).unwrap();
    let r = judge("wide.png");
    assert_eq!(r.status, "invalid");
    assert!(r.note.contains("5000 x 10"), "{}", r.note);
    std::os::unix::fs::symlink("/etc/passwd", out.path().join("link.csv")).unwrap();
    assert_eq!(judge("link.csv").status, "invalid");
    assert_eq!(judge("../x").status, "invalid");
    assert_eq!(judge("/etc/passwd").status, "invalid");
    // an SVG is stored as data, labelled svg (the GUI never draws it)
    std::fs::write(out.path().join("a.svg"), "<svg onload=alert(1)/>").unwrap();
    let r = judge("a.svg");
    assert_eq!((r.status.as_str(), r.artifacts[0].format.as_str()), ("ok", "svg"));
}

// ------------------------------------------------------------------ comparison

fn compare(e: &Env, a: &str, b: &str) -> Comparison {
    e.b.compare_attempts(a, b).unwrap()
}

#[test]
fn identical_conditions_give_a_paired_table_with_fixed_and_new_failures() {
    let e = Env::new();
    let run = e.run();
    let r = e.approved("toy");
    let before = run_toy(&e, &r, &run, &[]);
    // the worker fixes c4 and breaks c1
    std::fs::write(e.work().join("data/measured.csv"), "case,measured\nc1,3.1\nc2,2.2\nc3,3.0\nc4,4.2\nc5,5.3\nc6,6.0\n").unwrap();
    let after = run_toy(&e, &r, &run, &[]);
    assert_ne!(before.attempt.candidate_digest, after.attempt.candidate_digest);
    let c = compare(&e, &before.attempt.id, &after.attempt.id);
    assert!(c.paired && c.differing.is_empty() && c.label.is_none());
    let cat = |id: &str| c.rows.iter().find(|r| r.case_id == id).unwrap().category.clone();
    assert_eq!(cat("c4"), "fixed");
    assert_eq!(cat("c1"), "new failure");
    assert_eq!(cat("c2"), "still clean");
    assert_eq!(c.rows[0].case_id, "c1", "new failures come first");
    assert_eq!(c.rows.len(), 6);
    let text = agentboard_core::evidence::render_comparison(&c);
    assert!(text.starts_with("paired comparison"));
}

#[test]
fn a_missing_case_on_one_side_is_unpaired_never_an_improvement() {
    let e = Env::new();
    e.run();
    let r = e.approved("toy");
    let a = e.b.run_recipe(&user(), r.to_str().unwrap(), "r-aaaaaaaaa1", &[]).unwrap();
    let b = e.b.run_recipe(&user(), r.to_str().unwrap(), "r-aaaaaaaaa1", &p(&[("fault", "missing")])).unwrap();
    // different parameters (fault), so exploratory; use the same fault for a paired view of a missing case
    let c = compare(&e, &a.attempt.id, &b.attempt.id);
    assert!(!c.paired);
    assert!(c.label.as_ref().unwrap().contains("parameters (fault)"), "{:?}", c.label);
    let b2 = e.b.run_recipe(&user(), r.to_str().unwrap(), "r-aaaaaaaaa1", &p(&[("fault", "missing")])).unwrap();
    let c = compare(&e, &b.attempt.id, &b2.attempt.id);
    assert!(c.paired);
    let row = c.rows.iter().find(|r| r.case_id == "c3").unwrap();
    assert_eq!(row.category, "unpaired");
    assert!(row.note.contains("neither an improvement"));
}

#[test]
fn a_mismatch_refuses_the_pairing_and_names_the_differing_field() {
    let e = Env::new();
    let run = e.run();
    let r = e.approved("toy");
    let a = run_toy(&e, &r, &run, &[]);
    // other parameters
    let b = run_toy(&e, &r, &run, &[("scale", "2")]);
    let c = compare(&e, &a.attempt.id, &b.attempt.id);
    assert!(!c.paired && c.rows.is_empty());
    assert_eq!(c.differing, vec!["parameters (scale)"]);
    assert!(c.label.as_ref().unwrap().starts_with("exploratory, not paired: parameters (scale) differs"));
    assert_eq!(c.table_a.len(), 6);
    assert_eq!(c.table_b.len(), 6);
    assert!(agentboard_core::evidence::render_comparison(&c).starts_with("exploratory, not paired"));
    // other inputs (the declared reference data)
    std::fs::write(e.work().join("data/reference.csv"), "case,reference\nc1,1.0\nc2,2.0\nc3,3.0\nc4,4.5\nc5,5.0\nc6,6.0\n").unwrap();
    let d = run_toy(&e, &r, &run, &[]);
    let c = compare(&e, &a.attempt.id, &d.attempt.id);
    assert!(!c.paired && c.differing == vec!["inputs digest"], "{:?}", c.differing);
    // another recipe version
    let toml = std::fs::read_to_string(r.join("recipe.toml")).unwrap().replace("version = \"1\"", "version = \"2\"");
    std::fs::write(r.join("recipe.toml"), toml).unwrap();
    e.b.approve_recipe(&user(), r.to_str().unwrap()).unwrap();
    let v2 = run_toy(&e, &r, &run, &[]);
    let c = compare(&e, &d.attempt.id, &v2.attempt.id);
    assert!(!c.paired && c.differing == vec!["recipe version"], "{:?}", c.differing);
    // another case inventory
    let toml = std::fs::read_to_string(r.join("recipe.toml")).unwrap().replace("count = 6", "count = 5");
    std::fs::write(r.join("recipe.toml"), toml).unwrap();
    e.b.approve_recipe(&user(), r.to_str().unwrap()).unwrap();
    let v3 = run_toy(&e, &r, &run, &[]);
    let c = compare(&e, &v2.attempt.id, &v3.attempt.id);
    assert!(!c.paired);
    assert!(c.differing.contains(&"case inventory".to_string()), "{:?}", c.differing);
}

// ------------------------------------------------------------------ the owner's links and the review

#[test]
fn the_review_lists_attempts_and_the_owner_links_a_reported_test_to_one() {
    let e = Env::new();
    let run = e.run();
    // a final report that claims a passing test
    let rep = {
        let dir = e.b.run_out_dir(&run).join("reports");
        std::fs::create_dir_all(&dir).unwrap();
        let body = serde_json::json!({"schema": "agentboard.report.v1", "report_type": "final", "summary": "done", "tests": [{"command_or_description": "python evaluate.py", "result": "passed"}], "architecture_impact": "none", "run_id": run, "task_id": e.task.id});
        std::fs::write(dir.join("final.json"), body.to_string()).unwrap();
        e.b.ingest_run_output(&e.b.get_run(&run).unwrap()).unwrap();
        e.b.list_reports_for_run(&run).unwrap().into_iter().next().unwrap().id
    };
    e.b.conn.execute("UPDATE tasks SET status='review' WHERE id=?", [&e.task.id]).unwrap();
    let r = e.approved("toy");
    let d = run_toy(&e, &r, &run, &[]);
    let info = agentboard_core::review::review_info(&e.b, &e.task.id).unwrap();
    assert_eq!(info.attempts.len(), 1);
    assert!(info.attempts[0].current, "the attempt measured the candidate this review is bound to");
    assert_eq!(info.attempts[0].brief.counts.failed, 1);
    assert_eq!(info.tests[0].index, 0);
    assert!(info.tests[0].link.is_none(), "reported result and independent result stay separate until the owner links them");
    // the owner links; a non-owner cannot
    assert!(matches!(e.b.link_test(&actor("agent"), &rep, 0, &d.attempt.id, "open").unwrap_err(), AbError::ApprovalRequired(_)));
    assert!(e.b.link_test(&user(), &rep, 3, &d.attempt.id, "open").is_err(), "no such test entry");
    let l = e.b.link_test(&user(), &rep, 0, &d.attempt.id, "disputed").unwrap();
    assert_eq!((l.disposition.as_str(), l.attempt_id.as_str()), ("disputed", d.attempt.id.as_str()));
    let info = agentboard_core::review::review_info(&e.b, &e.task.id).unwrap();
    assert_eq!(info.tests[0].link.as_ref().unwrap().disposition, "disputed");
    // the reported statement itself is untouched
    assert_eq!(info.tests[0].result, TestResult::Passed);
    // a changed candidate: the old attempt stays, but is no longer "current"
    std::fs::write(e.work().join("data/measured.csv"), MEASURED_FIXED).unwrap();
    let info = agentboard_core::review::review_info(&e.b, &e.task.id).unwrap();
    assert_eq!(info.attempts.len(), 1);
    assert!(!info.attempts[0].current);
    e.b.unlink_test(&user(), &rep, 0).unwrap();
    assert!(e.b.test_link(&rep, 0).unwrap().is_none());
    // recipe events are in the change feed's raw log
    let log = e.b.list_events(None, Some(&e.task.id), None, 50, 0).unwrap();
    assert!(log.iter().any(|ev| ev.kind == "recipe.attempt_finished"));
}

#[test]
fn an_attempt_whose_process_vanished_reads_as_unknown_never_pending() {
    let e = Env::new();
    let run = e.run();
    let r = e.approved("toy");
    let d = run_toy(&e, &r, &run, &[]);
    e.b.conn.execute("UPDATE recipe_attempts SET status='running', pid_starttime=1, ended_at=NULL WHERE id=?", [&d.attempt.id]).unwrap();
    let a = e.b.get_attempt(&d.attempt.id).unwrap();
    assert_eq!(a.status, "unknown");
    assert!(a.reason.contains("without recording a result"));
}
