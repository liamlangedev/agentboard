//! End to end: "Resume" of an ended omp run, with a stand-in script instead of the agent (no model, no real
//! omp; the real omp is covered by `resume_real.rs`). The stand-in records what it sees from inside the cage:
//! its arguments, the session log it was given, the workspace, and it submits a report like the extension does.

mod common;

use common::real::wait_until;
use common::*;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What the stand-in does as omp. The first run (no `--continue`) creates a session log and a marker file in
/// its workspace; every run records what it saw, writes one report, tells the board it is idle and waits until
/// the test lets it "quit" (exit code 0, like Ctrl+C in omp).
const AGENT: &str = r#"OUT=/agentboard/out
printf '%s\n' "$@" > $OUT/argv.txt
env | sort > $OUT/env.txt
ls -A /agentboard/sessions > $OUT/sessions-listing.txt 2>&1
cat /agentboard/sessions/*.jsonl > $OUT/sessions-content.txt 2>/dev/null
pwd > $OUT/pwd.txt
git status --porcelain > $OUT/git-status.txt 2>&1; echo $? > $OUT/git-rc.txt
git log --oneline -1 > $OUT/git-log.txt 2>&1
if [ -e marker.txt ]; then cp marker.txt $OUT/marker-seen.txt; else echo made-by-the-first-run > marker.txt; fi
case " $* " in *" --continue "*) echo "{\"turn\":\"after the resume ($AGENTBOARD_RUN_ID)\"}" >> /agentboard/sessions/session.jsonl;; *) echo '{"turn":"the first conversation"}' > /agentboard/sessions/session.jsonl;; esac
mkdir -p $OUT/reports
printf '{"schema":"agentboard.report.v2","schema_version":2,"run_id":"%s","task_id":"%s","report_type":"progress","summary":"report of %s","timestamp":"2026-01-01T00:00:00.000Z"}' "$AGENTBOARD_RUN_ID" "$AGENTBOARD_TASK_ID" "$AGENTBOARD_RUN_ID" > $OUT/reports/.r.tmp
mv $OUT/reports/.r.tmp $OUT/reports/r-1.json
printf '{"ts":"2026-01-01T00:00:00.000Z","run_id":"%s","kind":"session_start","agent":"main","report_tool":true,"task_tool":true}\n' "$AGENTBOARD_RUN_ID" >> $OUT/events.jsonl
touch $OUT/standin-ready
while [ ! -e $OUT/quit ]; do sleep 0.2; done
exit 0
"#;

fn setup(tag: &str) -> Scratch {
    let s = Scratch::new(tag, "");
    standin_omp(&s.path().join("bin/omp"), AGENT);
    s.use_omp(&s.path().join("bin/omp"), "autostart = true\n");
    s
}

fn git(repo: &Path, args: &[&str]) {
    let o = Command::new("git").arg("-C").arg(repo).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

/// A project with a git repository and one ready task in it.
fn repo_task(s: &Scratch) -> (String, String) {
    let repo = s.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "initial"]);
    let project = s.create(&["project", "create", "Resume"])["id"].as_str().unwrap().to_owned();
    s.board().add_repository(&agentboard_core::model::Actor::user("test"), &project, repo.to_str().unwrap(), "", None).unwrap();
    let repo_id = s.board().list_repositories(&project).unwrap()[0].id.clone();
    let task = s.create(&["task", "create", &project, "Resume me", "--description", "d", "--acceptance", "a", "--repo", &repo_id, "--ready"])["id"].as_str().unwrap().to_owned();
    (project, task)
}

fn user(s: &Scratch, args: &[&str]) -> std::process::Output {
    let mut all = vec!["--json", "--actor", "user"];
    all.extend_from_slice(args);
    s.detached(&all)
}

fn new_run_of(s: &Scratch, known: &[&str]) -> String {
    s.runs().iter().map(|r| r["id"].as_str().unwrap().to_owned()).find(|id| !known.contains(&id.as_str())).expect("a new run")
}

fn wait_ready(s: &Scratch, run: &str) {
    assert!(s.wait_file(&s.run_dir(run).join("output/standin-ready"), 40), "the stand-in of {run} never ran; status {}", s.run_status(run));
}

fn quit(s: &Scratch, run: &str) {
    std::fs::write(s.run_dir(run).join("output/quit"), "").unwrap();
    assert!(s.wait_status(run, &["exited"], 30), "{run} did not end by itself: {}", s.run_status(run));
}

fn read(p: PathBuf) -> String {
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn tree(dir: &Path) -> Vec<(String, String)> {
    let mut v = vec![];
    fn walk(root: &Path, d: &Path, v: &mut Vec<(String, String)>) {
        let Ok(rd) = std::fs::read_dir(d) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(root, &p, v);
            } else {
                v.push((p.strip_prefix(root).unwrap().display().to_string(), std::fs::read_to_string(&p).unwrap_or_default()));
            }
        }
    }
    walk(dir, dir, &mut v);
    v.sort();
    v
}

#[test]
fn resume_continues_session_and_worktree_of_a_quit_run_as_a_new_run_of_the_same_task() {
    let s = setup("resume");
    let (_project, task) = repo_task(&s);
    assert!(user(&s, &["run", "start", &task, "--no-terminal"]).status.success());
    let a = new_run_of(&s, &[]);
    wait_ready(&s, &a);
    let a_out = s.run_dir(&a).join("output");
    assert!(read(a_out.join("argv.txt")).contains("Start working on the task"), "a normal start sends the autostart message");
    quit(&s, &a);
    let board = s.board();
    let a_row = board.get_run(&a).unwrap();
    let a_workdir = a_row.workdir.clone();
    assert!(Path::new(&a_workdir).join("marker.txt").exists(), "the first run worked in its worktree");
    // The old run, byte for byte, before the resume.
    let a_sessions_before = tree(&s.run_dir(&a).join("sessions"));
    assert_eq!(a_sessions_before.len(), 1, "{a_sessions_before:?}");
    let a_row_json_before = serde_json::to_value(&board.get_run(&a).unwrap()).unwrap();

    // Resume is possible and says so; only the owner can do it
    let st = s.json(&["run", "status", &a]);
    assert_eq!(st["resume"]["state"], "open", "{st}");
    let by_agent = s.detached(&["--json", "--actor", "script", "run", "resume", &a, "--no-terminal"]);
    assert!(!by_agent.status.success(), "an agent's label cannot resume a run");
    assert_eq!(s.runs().len(), 1, "a refused resume creates no run");

    // The preview says what is continued
    let p: Value = serde_json::from_slice(&user(&s, &["run", "resume", &a, "--preview"]).stdout).unwrap();
    assert_eq!(p["blockers"], serde_json::json!([]), "{p}");
    assert_eq!(p["resumed_from"]["run_id"], a.as_str());
    assert_eq!(p["resumed_from"]["workspace_exists"], true);
    assert_eq!(p["resumed_from"]["session_files"], 1);
    assert_eq!(p["workdir"], a_workdir.as_str(), "the old worktree is reused, shown in the preview");
    assert_eq!(p["branch"], a_row.branch.clone().unwrap().as_str());
    assert_eq!(p["model"], "stand/model");
    assert!(p["plan"]["mounts"].as_array().unwrap().iter().any(|m| m["inside"] == a_workdir.as_str() && m["writable"] == true), "{p}");
    assert!(p["plan"]["mounts"].as_array().unwrap().iter().any(|m| m["credential"] == true), "the login is handed over as for every start");
    let text = String::from_utf8_lossy(&s.detached(&["--actor", "user", "run", "resume", &a, "--preview"]).stdout).to_string();
    assert!(text.contains("RESUME preview") && text.contains(&format!("resumes:    run {a}")) && text.contains("nothing is sent to the agent"), "{text}");
    assert_eq!(s.runs().len(), 1, "a preview starts nothing");

    // One command resumes it
    let out = user(&s, &["run", "resume", &a, "--no-terminal"]);
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let b = new_run_of(&s, &[&a]);
    wait_ready(&s, &b);
    let b_row = board.get_run(&b).unwrap();
    assert_eq!(b_row.resumed_from.as_deref(), Some(a.as_str()));
    assert_eq!((b_row.task_id.as_str(), b_row.workdir.as_str(), b_row.branch.clone(), b_row.base_commit.clone(), b_row.worktree_path.clone()), (task.as_str(), a_workdir.as_str(), a_row.branch.clone(), a_row.base_commit.clone(), a_row.worktree_path.clone()));
    assert_eq!(b_row.model.as_deref(), Some("stand/model"));
    assert!(b_row.caged);
    let b_out = s.run_dir(&b).join("output");
    // omp got the old session log and `--continue`, the worker extension and the brief; nothing is sent to it
    let argv = read(b_out.join("argv.txt"));
    assert!(argv.lines().any(|l| l == "--continue"), "{argv}");
    assert!(!argv.contains("Start working on the task"), "no autostart message for a resumed run (autostart = true is configured): {argv}");
    assert!(argv.lines().any(|l| l == "/agentboard/ext/agentboard-omp.ts") && argv.lines().any(|l| l == "/agentboard/in/brief.md"), "{argv}");
    assert!(read(b_out.join("sessions-content.txt")).contains("the first conversation"), "the new run sees the old conversation");
    assert!(read(b_out.join("marker-seen.txt")).contains("made-by-the-first-run"), "and the old workspace");
    assert_eq!(read(b_out.join("pwd.txt")).trim(), a_workdir);
    assert_eq!(read(b_out.join("git-rc.txt")).trim(), "0", "git works in the reused worktree: {}", read(b_out.join("git-status.txt")));
    assert!(read(b_out.join("git-log.txt")).contains("initial"));
    let env = read(b_out.join("env.txt"));
    assert!(env.contains(&format!("AGENTBOARD_RUN_ID={b}")) && env.contains(&format!("AGENTBOARD_TASK_ID={task}")), "reports are for the NEW run: {env}");
    let brief = read(s.run_dir(&b).join("input/brief.md"));
    assert!(brief.contains("RESUMED run") && brief.contains(&format!("run {a}")) && brief.contains(&format!("run_id: {b}")) && brief.contains("Resume me"), "{brief}");
    // reports land on the task, as the new run's
    let b_run = board.get_run(&b).unwrap();
    assert!(wait_until(30, || { board.ingest_run_output(&b_run).unwrap(); board.list_reports_for_run(&b).unwrap().len() == 1 }));
    let rep = &board.list_reports_for_run(&b).unwrap()[0];
    assert!(rep.valid && rep.task_id == task, "{rep:?}");
    assert_eq!(board.get_run(&b).unwrap().activity, "idle");
    // the first run is untouched: the same row, the same session log, its own reports
    assert_eq!(serde_json::to_value(&board.get_run(&a).unwrap()).unwrap(), a_row_json_before);
    assert_eq!(tree(&s.run_dir(&a).join("sessions")), a_sessions_before);
    assert_eq!(board.list_reports_for_run(&a).unwrap().len(), 1);
    // the continued session log is the new run's own, so its transcript reads whole
    assert!(wait_until(10, || read(s.run_dir(&b).join("sessions/session.jsonl")).contains("after the resume")));

    // one live run per task: neither another resume nor a fresh start while B lives
    let again = user(&s, &["run", "resume", &a, "--no-terminal"]);
    assert!(!again.status.success() && String::from_utf8_lossy(&again.stderr).contains("already"), "{}", String::from_utf8_lossy(&again.stderr));
    assert!(!user(&s, &["run", "start", &task, "--no-terminal"]).status.success());
    let st = s.json(&["run", "status", &a]);
    assert_eq!(st["resume"]["state"], "disabled", "{st}");
    assert_eq!(s.runs().len(), 2);

    // B ends; resuming B continues the conversation of A and B (a chain), still in the same worktree
    quit(&s, &b);
    assert!(user(&s, &["run", "resume", &b, "--no-terminal"]).status.success());
    let c = new_run_of(&s, &[&a, &b]);
    wait_ready(&s, &c);
    let c_session = read(s.run_dir(&c).join("output/sessions-content.txt"));
    assert!(c_session.contains("the first conversation") && c_session.contains(&format!("after the resume ({b})")), "{c_session}");
    assert_eq!(read(s.run_dir(&c).join("output/git-rc.txt")).trim(), "0", "git still works after a second resume (the metadata carries the id of the first run): {}", read(s.run_dir(&c).join("output/git-status.txt")));
    assert_eq!(board.get_run(&c).unwrap().resumed_from.as_deref(), Some(b.as_str()));
    assert_eq!(board.get_run(&c).unwrap().workdir, a_workdir);
    // the history of the first run learns that it was continued
    let ev = board.list_events(None, None, Some(&a), 100, 0).unwrap();
    assert!(ev.iter().any(|e| e.kind == "run.resumed" && e.data["resumed_as"] == b.as_str()), "{ev:?}");
    quit(&s, &c);
}

#[test]
fn resume_is_refused_with_a_reason_when_nothing_can_be_continued_and_a_new_run_stays_possible() {
    let s = setup("resumeno");
    let work = s.path().join("work2");
    std::fs::create_dir_all(&work).unwrap();
    let project = s.create(&["project", "create", "No resume"])["id"].as_str().unwrap().to_owned();
    s.register_folder(&project, &work);
    let task = s.create(&["task", "create", &project, "Folder task", "--description", "d", "--acceptance", "a", "--workdir", work.to_str().unwrap(), "--ready"])["id"].as_str().unwrap().to_owned();
    assert!(user(&s, &["run", "start", &task, "--no-terminal"]).status.success());
    let a = new_run_of(&s, &[]);
    wait_ready(&s, &a);
    // while it lives there is nothing to resume
    assert_eq!(s.json(&["run", "status", &a])["resume"]["state"], "disabled");
    quit(&s, &a);
    let b = s.board();
    let disabled = |why: &str| {
        let st = s.json(&["run", "status", &a]);
        assert_eq!(st["resume"]["state"], "disabled", "{st}");
        assert!(st["resume"]["detail"].as_str().unwrap().contains(why), "{st}");
        let o = user(&s, &["run", "resume", &a, "--no-terminal"]);
        assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains(why), "{}", String::from_utf8_lossy(&o.stderr));
    };
    assert_eq!(s.json(&["run", "status", &a])["resume"]["state"], "open");
    // a Pi-era run cannot be resumed
    b.conn.execute("UPDATE runs SET harness='pi' WHERE id=?", [&a]).unwrap();
    disabled("only omp sessions can be resumed");
    b.conn.execute("UPDATE runs SET harness='omp' WHERE id=?", [&a]).unwrap();
    // the session log is gone
    let sessions = s.run_dir(&a).join("sessions");
    let moved = s.path().join("sessions-away");
    std::fs::rename(&sessions, &moved).unwrap();
    disabled("no session log");
    std::fs::rename(&moved, &sessions).unwrap();
    // the workspace is gone
    let away = s.path().join("work2-away");
    std::fs::rename(&work, &away).unwrap();
    disabled("does not exist any more");
    // a new run on the same task is offered instead and works
    std::fs::rename(&away, &work).unwrap();
    assert_eq!(s.json(&["run", "status", &a])["resume"]["state"], "open");
    assert!(user(&s, &["run", "start", &task, "--no-terminal"]).status.success(), "New run stays possible");
    let n = new_run_of(&s, &[&a]);
    wait_ready(&s, &n);
    assert_eq!(b.get_run(&n).unwrap().resumed_from, None);
    assert!(!read(s.run_dir(&n).join("output/argv.txt")).contains("--continue"));
    // another live run in the same workspace blocks a resume
    let p: Value = serde_json::from_slice(&user(&s, &["run", "resume", &a, "--preview"]).stdout).unwrap();
    assert!(p["blockers"].as_array().unwrap().iter().any(|x| x.as_str().unwrap().contains("already")), "{p}");
    quit(&s, &n);
}
