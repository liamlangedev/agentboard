//! Step 5 through the real binary: recipe approve / run / compare as owner-only actions, no agent installed.
mod common;
use common::Scratch;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../agentboard-core/tests/fixtures/recipes").join(name)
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

struct Setup {
    s: Scratch,
    task: String,
    recipe: PathBuf,
}

fn setup(tag: &str) -> Setup {
    // no agent configured anywhere: the default config points at no omp
    let s = Scratch::new(tag, "");
    let work = s.path().join("work");
    std::fs::create_dir_all(work.join("data")).unwrap();
    std::fs::write(work.join("data/reference.csv"), "case,reference\nc1,1.0\nc2,2.0\nc3,3.0\nc4,4.0\nc5,5.0\nc6,6.0\n").unwrap();
    std::fs::write(work.join("data/measured.csv"), "case,measured\nc1,1.1\nc2,2.2\nc3,3.0\nc4,6.0\nc5,5.3\nc6,6.0\n").unwrap();
    let task = s.ready_task();
    let b = s.board();
    let t = b.get_task(&task).unwrap();
    b.conn
        .execute(
            "INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,worktree_path,created_by,created_at,ended_at) VALUES ('r-aaaaaaaaa1',?,?,'exited',1,'ab-x',?,?,'test','2026-01-01T00:00:00.000Z','2026-01-01T01:00:00.000Z')",
            [task.as_str(), t.project_id.as_str(), work.to_str().unwrap(), work.to_str().unwrap()],
        )
        .unwrap();
    let recipe = s.path().join("recipes/toy");
    copy_dir(&fixture("toy"), &recipe);
    Setup { s, task, recipe }
}

fn code(o: &std::process::Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

fn as_actor(s: &Scratch, actor: &str, args: &[&str]) -> std::process::Output {
    let mut all = vec!["--actor", actor];
    all.extend_from_slice(args);
    s.detached(&all)
}

fn text(o: &std::process::Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

#[test]
fn approve_and_run_are_the_owners_actions_and_need_no_agent() {
    let x = setup("rcp-owner");
    let r = x.recipe.to_str().unwrap();
    // show: untrusted, with name, version, entry and digest
    let o = as_actor(&x.s, "script", &["recipe", "show", r]);
    assert_eq!(code(&o), 0, "{}", text(&o));
    let t = text(&o);
    assert!(t.contains("toy-error") && t.contains("python3 run.py") && t.contains("UNTRUSTED"), "{t}");
    // nobody but the owner approves
    for who in ["agent", "orchestrator", "script"] {
        let o = as_actor(&x.s, who, &["recipe", "approve", r]);
        assert_eq!(code(&o), 5, "{who}: {}", text(&o));
    }
    // running an untrusted recipe is refused even for the owner
    let o = as_actor(&x.s, "user", &["recipe", "run", r, "--candidate", "r-aaaaaaaaa1"]);
    assert_ne!(code(&o), 0);
    assert!(text(&o).contains("untrusted"), "{}", text(&o));
    // approve prints what it pins, no prompt
    let o = as_actor(&x.s, "user", &["recipe", "approve", r]);
    assert_eq!(code(&o), 0, "{}", text(&o));
    let t = text(&o);
    assert!(t.contains("toy-error") && t.contains("sha256 of the files") && t.contains("pinned toy-error 1"), "{t}");
    // a non-owner cannot run it, owner can
    for who in ["agent", "orchestrator", "script"] {
        let o = as_actor(&x.s, who, &["recipe", "run", r, "--candidate", "r-aaaaaaaaa1"]);
        assert_eq!(code(&o), 5, "{who}: {}", text(&o));
    }
    let o = as_actor(&x.s, "user", &["recipe", "run", r, "--candidate", "r-aaaaaaaaa1"]);
    assert_eq!(code(&o), 0, "{}", text(&o));
    let t = text(&o);
    assert!(t.contains("network none, devices none") && t.contains("5 of 6 cases ok, 1 failed, 0 missing"), "{t}");
    // line-based on the case table: a line is a case row when its first word is the case id (the text also holds random hashes)
    let row = |case: &str| t.lines().position(|l| l.split_whitespace().next() == Some(case));
    assert!(row("c4").expect("row of c4") < row("c1").expect("row of c1"), "the failing case is listed first:\n{t}");
    // the task's review shows the attempt as raw material
    let o = as_actor(&x.s, "script", &["review", "show", &x.task]);
    assert!(text(&o).contains("Recipe attempts") && text(&o).contains("5 of 6 cases ok"), "{}", text(&o));
}

#[test]
fn tampering_with_a_pinned_recipe_blocks_the_run_until_it_is_approved_again() {
    let x = setup("rcp-tamper");
    let r = x.recipe.to_str().unwrap();
    assert_eq!(code(&as_actor(&x.s, "user", &["recipe", "approve", r])), 0);
    let ok = as_actor(&x.s, "user", &["--json", "recipe", "run", r, "--candidate", "r-aaaaaaaaa1"]);
    assert_eq!(code(&ok), 0, "{}", text(&ok));
    let v: Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!(v["attempt"]["status"], "complete");
    std::fs::write(x.recipe.join("run.py"), "import sys\nsys.exit(0)\n").unwrap();
    let o = as_actor(&x.s, "user", &["recipe", "run", r, "--candidate", "r-aaaaaaaaa1"]);
    assert_ne!(code(&o), 0);
    assert!(text(&o).contains("untrusted"), "{}", text(&o));
    // the replacement writes no results: after re-approval the attempt is incomplete, every case missing
    assert_eq!(code(&as_actor(&x.s, "user", &["recipe", "approve", r])), 0);
    let o = as_actor(&x.s, "user", &["--json", "recipe", "run", r, "--candidate", "r-aaaaaaaaa1"]);
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["attempt"]["status"], "incomplete");
    assert_eq!(v["counts"]["missing"], 6);
    assert_eq!(v["counts"]["ok"], 0);
}

#[test]
fn compare_pairs_identical_conditions_and_labels_the_rest_exploratory() {
    let x = setup("rcp-compare");
    let r = x.recipe.to_str().unwrap();
    assert_eq!(code(&as_actor(&x.s, "user", &["recipe", "approve", r])), 0);
    let run = |extra: &[&str]| -> String {
        let mut a = vec!["--json", "recipe", "run", r, "--candidate", "r-aaaaaaaaa1"];
        a.extend_from_slice(extra);
        let o = as_actor(&x.s, "user", &a);
        assert_eq!(code(&o), 0, "{}", text(&o));
        serde_json::from_slice::<Value>(&o.stdout).unwrap()["attempt"]["id"].as_str().unwrap().to_string()
    };
    let a1 = run(&[]);
    std::fs::write(x.s.path().join("work/data/measured.csv"), "case,measured\nc1,1.1\nc2,2.2\nc3,3.0\nc4,4.2\nc5,5.3\nc6,6.0\n").unwrap();
    let a2 = run(&[]);
    let o = as_actor(&x.s, "script", &["recipe", "compare", &a1, &a2]);
    let t = text(&o);
    assert!(t.starts_with("paired comparison") && t.contains("fixed") && t.contains("c4"), "{t}");
    let a3 = run(&["--param", "scale=2"]);
    let o = as_actor(&x.s, "script", &["recipe", "compare", &a2, &a3]);
    let t = text(&o);
    assert!(t.starts_with("exploratory, not paired: parameters (scale) differs"), "{t}");
    let o = as_actor(&x.s, "script", &["recipe", "attempts", &x.task]);
    assert_eq!(text(&o).lines().count(), 3, "{}", text(&o));
}

#[test]
fn source_claims_can_be_written_by_an_agent_but_only_the_owner_sets_what_is_known() {
    let x = setup("rcp-source");
    let o = as_actor(&x.s, "agent", &["--json", "source", "add", &x.task, "pump delivers 3 l/min at 12 V", "--type", "datasheet", "--url", "https://example.org/ds.pdf", "--revision", "rev C 2024-03", "--at", "table 2", "--passage", "3.1 l/min typ. at 12 V", "--conditions", "water 20 C"]);
    assert_eq!(code(&o), 0, "{}", text(&o));
    let v: Value = serde_json::from_slice(&o.stdout).unwrap();
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(v["state"], "not_checked");
    assert_eq!(v["created_by"], "agent@cli");
    let o = as_actor(&x.s, "agent", &["source", "state", &id, "supported"]);
    assert_eq!(code(&o), 5, "{}", text(&o));
    let o = as_actor(&x.s, "user", &["--json", "source", "state", &id, "reachable"]);
    assert_eq!(code(&o), 0, "{}", text(&o));
    assert_eq!(serde_json::from_slice::<Value>(&o.stdout).unwrap()["state"], "reachable");
    let o = as_actor(&x.s, "script", &["review", "show", &x.task]);
    assert!(text(&o).contains("Source claims") && text(&o).contains("[reachable]") && text(&o).contains("table 2"), "{}", text(&o));
    // a locator must look like a URL or a DOI
    let o = as_actor(&x.s, "agent", &["source", "add", &x.task, "c", "--type", "paper", "--url", "ftp://x"]);
    assert_eq!(code(&o), 2);
}
