//! GitHub by default: a FAKE `gh` script and local bare repositories as remotes. The real `gh` is never
//! run; `Github::with_binary` is the test-only way past `AGENTBOARD_GITHUB=off`.

use agentboard_core::board::Board;
use agentboard_core::github::{self, Github, Mode};
use agentboard_core::model::Actor;
use agentboard_core::needsyou::needs_you;
use agentboard_core::Config;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").arg("-C").arg(dir).args(args).env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t").env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

struct Fx {
    d: tempfile::TempDir,
    b: Board,
    project: String,
    gh: Github,
}

impl Fx {
    fn remotes(&self) -> PathBuf {
        self.d.path().join("remotes")
    }
    fn log(&self) -> String {
        std::fs::read_to_string(self.d.path().join("gh.log")).unwrap_or_default()
    }
    fn new() -> Fx {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("remotes")).unwrap();
        let bin = d.path().join("gh");
        // FAKE gh: logs every call; `repo create` makes a bare repository and adds origin; the files
        // `public` and `loggedout` in remotes/ change its answers.
        std::fs::write(&bin, format!(r#"#!/bin/sh
echo "$@" >> "{root}/gh.log"
R="{root}/remotes"
case "$1 $2" in
"auth status") [ -e "$R/loggedout" ] && exit 1; exit 0;;
"repo create") NAME="$3"; [ -e "$R/$NAME.git" ] && {{ echo "GraphQL: Name already exists on this account" >&2; exit 1; }}
  git init -q --bare "$R/$NAME.git"; git -C "$6" remote add origin "$R/$NAME.git"; exit 0;;
"repo view") [ -e "$R/public" ] && echo false || echo true; exit 0;;
esac
exit 0
"#, root = d.path().display())).unwrap();
        std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let mut cfg = Config::default();
        cfg.paths.data_dir = Some(d.path().join("data"));
        let b = Board::open(cfg).unwrap();
        let project = b.create_project(&Actor::user("t"), "P", "", "").unwrap().id;
        let gh = Github::with_binary(bin.to_str().unwrap());
        Fx { d, b, project, gh }
    }
    fn repo(&self, name: &str) -> (String, PathBuf) {
        let p = self.d.path().join(name);
        std::fs::create_dir_all(&p).unwrap();
        git(&p, &["init", "-q", "-b", "main"]);
        std::fs::write(p.join("a.txt"), "hello").unwrap();
        git(&p, &["add", "."]);
        git(&p, &["commit", "-qm", "first"]);
        let r = self.b.add_repository(&Actor::user("t"), &self.project, p.to_str().unwrap(), "", None).unwrap();
        (r.id, p)
    }
    fn commit(&self, p: &Path, file: &str, body: &str) {
        std::fs::write(p.join(file), body).unwrap();
        git(p, &["add", "."]);
        git(p, &["commit", "-qm", file]);
    }
    fn events(&self, kind: &str) -> i64 {
        self.b.conn.query_row("SELECT count(*) FROM events WHERE kind=?", [kind], |r| r.get(0)).unwrap()
    }
}

#[test]
fn the_switch_means_no_call_to_the_binary_at_all() {
    let f = Fx::new();
    let (id, _) = f.repo("proj");
    std::env::set_var("AGENTBOARD_GITHUB", "off");
    let mut cfg = Config::default();
    cfg.github.binary = f.d.path().join("gh").display().to_string();
    let off = Github::from_config(&cfg);
    assert!(!off.enabled());
    assert!(github::publish_repository(&off, &f.b, &Actor::user("t"), &id, None).unwrap_err().to_string().contains("switched off"));
    assert!(github::push_repository(&off, &f.b, &Actor::user("t"), &id).is_err());
    assert!(github::needs_items_with(&off, &f.b, &f.project).is_empty());
    assert!(github::doctor_check(&cfg).1.contains("switched off"));
    assert_eq!(f.log(), "", "the fake gh was never started");
}

#[test]
fn publish_creates_a_private_repo_pushes_and_never_reuses_a_name() {
    let f = Fx::new();
    let (id, p) = f.repo("proj");
    let a = Actor::user("t");
    github::publish_repository(&f.gh, &f.b, &a, &id, None).unwrap();
    assert!(f.log().contains("repo create proj --private"));
    assert_eq!(git(&f.remotes().join("proj.git"), &["rev-parse", "main"]), git(&p, &["rev-parse", "main"]));
    assert_eq!(f.events("github.published"), 1);
    let again = github::publish_repository(&f.gh, &f.b, &a, &id, None).unwrap_err().to_string();
    assert!(again.contains("already has an origin"), "{again}");
    // the name is taken on GitHub: clear error with a suggestion, nothing overwritten
    let (id2, p2) = f.repo("other");
    std::fs::create_dir_all(f.remotes().join("other.git")).unwrap();
    let e = github::publish_repository(&f.gh, &f.b, &a, &id2, None).unwrap_err().to_string();
    assert!(e.contains("already exists") && e.contains("--name other-2"), "{e}");
    assert!(git(&p2, &["remote"]).is_empty());
    // public is refused, and agents cannot publish
    let mut public = f.gh.clone();
    public.visibility = "public".into();
    assert!(github::publish_repository(&public, &f.b, &a, &id2, Some("x")).unwrap_err().to_string().contains("refused"));
    assert!(github::publish_repository(&f.gh, &f.b, &Actor::runner(), &id2, Some("x")).is_err());
}

#[test]
fn a_secret_in_a_commit_stops_the_push_and_names_file_and_commit_but_not_the_secret() {
    let f = Fx::new();
    let (id, p) = f.repo("proj");
    f.commit(&p, "config.txt", &format!("token = ghp_{}", "a1B2c3D4".repeat(5)));
    f.commit(&p, ".env", "X=1");
    let e = github::publish_repository(&f.gh, &f.b, &Actor::user("t"), &id, None).unwrap_err().to_string();
    assert!(e.contains("config.txt") && e.contains(".env") && e.contains("nothing was pushed"), "{e}");
    assert!(!e.contains("a1B2c3D4"));
    // a tag or a file named like the branch must not hide it from the check
    git(&p, &["tag", "main", "main~2"]);
    std::fs::write(p.join("main"), "").unwrap();
    assert!(github::publish_repository(&f.gh, &f.b, &Actor::user("t"), &id, None).unwrap_err().to_string().contains("config.txt"));
    assert!(!f.log().contains("repo create"), "no repository is created before the check passes");
    let (_, p2) = f.repo("big");
    std::fs::File::create(p2.join("blob.bin")).unwrap().set_len(51 * 1024 * 1024).unwrap();
    git(&p2, &["add", "."]);
    git(&p2, &["commit", "-qm", "big"]);
    assert!(github::scan_commits(&p2, &["main"]).unwrap().iter().any(|x| x.path == "blob.bin" && x.what.contains("50 MB")));
}

#[test]
fn automatic_pushes_only_send_run_branches_to_a_confirmed_private_remote_and_never_force() {
    let f = Fx::new();
    let (id, p) = f.repo("proj");
    github::publish_repository(&f.gh, &f.b, &Actor::user("t"), &id, None).unwrap();
    let bare = f.remotes().join("proj.git");
    let base = git(&p, &["rev-parse", "main"]);
    git(&p, &["checkout", "-q", "-b", "ab/run_1/task_1"]);
    f.commit(&p, "w.txt", "work");
    git(&p, &["checkout", "-q", "main"]);
    f.commit(&p, "m.txt", "main work");
    github::auto_push_run_branch(&f.gh, &f.b, &id, "ab/run_1/task_1", &base);
    git(&bare, &["rev-parse", "ab/run_1/task_1"]);
    assert_eq!(git(&bare, &["rev-parse", "main"]), git(&p, &["rev-parse", "main"]), "AgentBoard published it, so main follows");
    assert_eq!(f.events("github.pushed"), 1);
    // the owner's command sends main too, but a diverged branch is skipped and the remote stays as it was
    let other = f.d.path().join("clone");
    git(f.d.path(), &["clone", "-q", bare.to_str().unwrap(), other.to_str().unwrap()]);
    git(&other, &["checkout", "-q", "ab/run_1/task_1"]);
    f.commit(&other, "theirs.txt", "someone else");
    git(&other, &["push", "-q", "origin", "ab/run_1/task_1"]);
    git(&p, &["fetch", "-q", "origin"]);
    git(&p, &["checkout", "-q", "ab/run_1/task_1"]);
    f.commit(&p, "w2.txt", "more");
    git(&p, &["branch", "later", "main"]);
    let theirs = git(&bare, &["rev-parse", "ab/run_1/task_1"]);
    let o = github::push_branches(&f.gh, &p, Mode::Explicit, &[]).unwrap();
    assert!(o.pushed.contains(&"later".to_string()) && !o.pushed.iter().any(|b| b.starts_with("ab/")), "{o:?}");
    assert_eq!(o.skipped.len(), 1, "{o:?}");
    assert_eq!(git(&bare, &["rev-parse", "ab/run_1/task_1"]), theirs);
    // a remote that gh does not call private gets no automatic push
    std::fs::write(f.remotes().join("public"), "").unwrap();
    let (id3, p3) = f.repo("third");
    let bare3 = f.remotes().join("third.git");
    git(&f.remotes(), &["init", "-q", "--bare", "third.git"]);
    git(&p3, &["remote", "add", "origin", bare3.to_str().unwrap()]);
    let base3 = git(&p3, &["rev-parse", "main"]);
    git(&p3, &["checkout", "-q", "-b", "ab/run_9/task_9"]);
    f.commit(&p3, "w.txt", "work");
    github::auto_push_run_branch(&f.gh, &f.b, &id3, "ab/run_9/task_9", &base3);
    assert!(git(&bare3, &["branch", "--list"]).is_empty());
    // a private remote somebody else set up gets the run branch only, never main
    std::fs::remove_file(f.remotes().join("public")).unwrap();
    let (id4, p4) = f.repo("fourth");
    let bare4 = f.remotes().join("fourth.git");
    git(&f.remotes(), &["init", "-q", "--bare", "fourth.git"]);
    git(&p4, &["remote", "add", "origin", bare4.to_str().unwrap()]);
    let base4 = git(&p4, &["rev-parse", "main"]);
    git(&p4, &["checkout", "-q", "-b", "ab/run_8/task_8"]);
    f.commit(&p4, "w.txt", "work");
    // ... and nothing at all while a second push address is configured that nobody checked
    git(&p4, &["remote", "set-url", "--add", "--push", "origin", bare4.to_str().unwrap()]);
    git(&p4, &["remote", "set-url", "--add", "--push", "origin", bare3.to_str().unwrap()]);
    github::auto_push_run_branch(&f.gh, &f.b, &id4, "ab/run_8/task_8", &base4);
    assert!(git(&bare4, &["branch", "--list"]).is_empty());
    git(&p4, &["config", "--unset-all", "remote.origin.pushurl"]);
    github::auto_push_run_branch(&f.gh, &f.b, &id4, "ab/run_8/task_8", &base4);
    assert_eq!(git(&bare4, &["branch", "--list", "--format=%(refname:short)"]), "ab/run_8/task_8");
    assert_eq!(f.events("github.failed"), 2);
}

#[test]
fn a_failure_shows_once_in_needs_you_until_a_later_push_worked() {
    let f = Fx::new();
    let (id, p) = f.repo("proj");
    github::publish_repository(&f.gh, &f.b, &Actor::user("t"), &id, None).unwrap();
    let base = git(&p, &["rev-parse", "main"]);
    git(&p, &["checkout", "-q", "-b", "ab/run_2/task_2"]);
    f.commit(&p, "w.txt", "work");
    std::fs::write(f.remotes().join("loggedout"), "").unwrap();
    github::auto_push_run_branch(&f.gh, &f.b, &id, "ab/run_2/task_2", &base);
    github::auto_push_run_branch(&f.gh, &f.b, &id, "ab/run_2/task_2", &base);
    let items = github::needs_items_with(&f.gh, &f.b, &f.project);
    assert_eq!(items.iter().filter(|i| i.category == "github_failed").count(), 1, "{items:?}");
    assert!(items[0].detail.contains("gh auth login"), "{}", items[0].detail);
    std::fs::remove_file(f.remotes().join("loggedout")).unwrap();
    github::push_repository(&f.gh, &f.b, &Actor::user("t"), &id).unwrap();
    assert!(github::needs_items_with(&f.gh, &f.b, &f.project).iter().all(|i| i.category != "github_failed"));
}

#[test]
fn existing_repos_are_not_published_and_give_one_low_priority_item_per_project() {
    let f = Fx::new();
    let (a, _) = f.repo("one");
    f.repo("two");
    let items = github::needs_items_with(&f.gh, &f.b, &f.project);
    assert_eq!(items.len(), 1);
    assert_eq!((items[0].priority, items[0].category.as_str()), (8, "github_copy"));
    assert!(items[0].detail.contains(&format!("agentboard github publish {a}")) && items[0].detail.contains("no GitHub copy"));
    assert_eq!(f.log(), "", "registering and listing never calls gh");
    // under the switch (as in every cargo run) the library's own needs_you adds nothing
    assert!(needs_you(&f.b, Some(&f.project)).unwrap().iter().all(|i| !i.category.starts_with("github")));
}
