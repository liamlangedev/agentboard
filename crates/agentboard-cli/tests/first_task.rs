//! Release scenario: a scratch repository, real cage and tmux runner, no model or account.

mod common;

use common::{standin_omp, Scratch};
use serde_json::{json, Value};
use std::{fs, process::Command};

#[test]
fn first_task_goes_from_checkout_to_owner_approval() {
    let s = Scratch::new("first-task", "");
    let repo = s.path().join("work");
    let git = |args: &[&str]| {
        let out = Command::new("git").current_dir(&repo).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    git(&["init", "-b", "main"]);
    fs::write(repo.join("hello.txt"), "hello\n").unwrap();
    git(&["add", "hello.txt"]);
    git(&["-c", "user.name=AgentBoard Test", "-c", "user.email=test@example.invalid", "commit", "-m", "Initial checkout"]);
    let base = git(&["rev-parse", "HEAD"]);

    let bin = s.path().join("bin/omp");
    standin_omp(&bin, r#"
set -eu
mkdir -p "$AGENTBOARD_OUT/reports"
printf 'hello from AgentBoard\n' > hello.txt
grep -Fx 'hello from AgentBoard' hello.txt > /agentboard/artifacts/check.txt
printf '{"schema":"agentboard.report.v2","schema_version":2,"run_id":"%s","task_id":"%s","report_type":"final","summary":"Updated greeting","tests":[{"command_or_description":"Check greeting","result":"passed","evidence_reference":"/agentboard/artifacts/check.txt"}]}\n' "$AGENTBOARD_RUN_ID" "$AGENTBOARD_TASK_ID" > "$AGENTBOARD_OUT/reports/final.json"
"#);
    s.use_omp(&bin, "");
    let owner = |args: &[&str]| {
        let mut cli = vec!["--json", "--actor", "user"];
        cli.extend_from_slice(args);
        let out = s.detached(&cli);
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let p = owner(&["project", "create", "Greeting"]);
    let project = p["id"].as_str().unwrap();
    let r = owner(&["project", "add-repo", project, repo.to_str().unwrap(), "--base", "main"]);
    let t = owner(&["task", "create", project, "Update greeting", "--type", "code", "--repo", r["id"].as_str().unwrap(), "--goal", "Change the greeting", "--acceptance", "Check greeting", "--ready"]);
    let task = t["id"].as_str().unwrap();
    let preview = owner(&["run", "preview", task]);
    assert_eq!(preview["blockers"], json!([]), "{preview}");
    assert_eq!(preview["caged"], true);
    owner(&["run", "start", task, "--no-terminal"]);
    let runs = s.runs();
    assert_eq!(runs.len(), 1, "{runs:?}");
    let run = runs[0]["id"].as_str().unwrap();
    assert!(s.wait_status(run, &["exited"], 10), "run status: {}", s.run_status(run));

    assert_eq!(owner(&["review", "request", task])["task"]["status"], "review");
    let review = owner(&["review", "show", task]);
    assert_eq!(review["binding"]["run_id"], run);
    assert_eq!(review["binding"]["bound"], true, "{review}");
    assert_eq!(review["tests"][0]["evidence_present"], true);
    let diff = owner(&["review", "diff", run]);
    assert!(diff["diff"].as_str().unwrap().contains("+hello from AgentBoard"), "{diff}");
    let refused = s.detached(&["--json", "--actor", "script", "review", "approve", task]);
    assert_eq!(refused.status.code(), Some(5), "{}", String::from_utf8_lossy(&refused.stderr));
    assert_eq!(owner(&["review", "approve", task])["task"]["status"], "done");
    assert_eq!(git(&["rev-parse", "HEAD"]), base);
    assert_eq!(git(&["status", "--porcelain"]), "");
    assert_eq!(fs::read_to_string(repo.join("hello.txt")).unwrap(), "hello\n");
}
