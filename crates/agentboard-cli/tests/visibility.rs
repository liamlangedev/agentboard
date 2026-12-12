//! CLI side of "what agents changed": chips in `task list` / `task show` until the owner opens the task,
//! `agentboard seen`, and the change feed `agentboard changes`. Library-level behaviour is in the core tests.

mod common;

use common::Scratch;

fn text(out: &std::process::Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

#[test]
fn chips_stay_until_the_owner_opens_the_task_and_seen_is_the_owners() {
    let s = Scratch::new("cliseen", "");
    let project = s.json(&["project", "create", "P"])["id"].as_str().unwrap().to_owned();
    let mine = {
        let out = s.detached(&["--json", "--actor", "user", "task", "create", &project, "Mine"]);
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()["id"].as_str().unwrap().to_owned()
    };
    let out = s.detached(&["--json", "--actor", "hermes", "task", "create", &project, "From Hermes"]);
    let theirs = serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()["id"].as_str().unwrap().to_owned();

    // an agent reading the list does not clear anything and sees the same chips
    let list = text(&s.detached(&["--actor", "hermes", "task", "list", &project]));
    assert!(list.contains("[new from hermes]") && list.lines().filter(|l| l.contains("[new from")).count() == 1, "{list}");
    assert!(!list.lines().any(|l| l.contains("Mine") && l.contains("[new from")), "{list}");
    // the owner's `task show` shows the chip and who created it, and opening clears it
    let show = text(&s.detached(&["--actor", "user", "task", "show", &theirs]));
    assert!(show.contains("[new from hermes]") && show.contains("created by hermes@cli"), "{show}");
    let again = text(&s.detached(&["--actor", "user", "task", "show", &theirs]));
    assert!(!again.contains("[new from"), "{again}");
    assert!(again.contains("created by hermes@cli"), "who created it stays visible: {again}");
    assert!(!text(&s.detached(&["--actor", "user", "task", "show", &mine])).contains("[new from"));
    // an agent opening a task does not count as the owner opening it
    s.detached(&["--actor", "hermes", "task", "update", &theirs, "--goal", "g"]);
    let _ = text(&s.detached(&["--actor", "hermes", "task", "show", &theirs]));
    assert!(text(&s.detached(&["--actor", "user", "task", "list", &project])).contains("[new from hermes]"));
    // "mark all seen" is the owner's
    assert_eq!(s.detached(&["--actor", "hermes", "seen", &project]).status.code(), Some(5));
    let out = s.detached(&["--json", "--actor", "user", "seen", &project]);
    assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("\"marked\": 1"), "{}", text(&out));
    assert!(!text(&s.detached(&["--actor", "user", "task", "list", &project])).contains("[new from"));
}

#[test]
fn the_change_feed_is_the_raw_event_list_grouped_and_moves_the_marker_only_for_the_owner() {
    let s = Scratch::new("clifeed", "");
    let project = s.json(&["project", "create", "P"])["id"].as_str().unwrap().to_owned();
    let t = s.json(&["task", "create", &project, "Before"])["id"].as_str().unwrap().to_owned();
    // the owner looks (listing the board is looking)
    assert!(s.detached(&["--actor", "user", "task", "list", &project]).status.success());
    assert!(text(&s.detached(&["--actor", "user", "changes", &project])).contains("no changes"));
    // work happens
    let a = s.detached(&["--json", "--actor", "hermes", "task", "create", &project, "Idea from Hermes"]);
    assert!(a.status.success());
    s.detached(&["--actor", "hermes", "decision", "add", &project, "Which sensor?"]);
    s.detached(&["--actor", "user", "task", "update", &t, "--goal", "mine"]);
    // an agent asking does not move the owner's marker
    let feed = text(&s.detached(&["--actor", "hermes", "changes", &project]));
    let head = format!("== project {project} P");
    for want in [head.as_str(), "-- hermes@cli", "-- user@cli", "tasks:", "decisions:", "task.created", "Idea from Hermes", "decision.opened", "Which sensor?", "task.updated"] {
        assert!(feed.contains(want), "{want} missing in:\n{feed}");
    }
    assert!(!feed.contains("Before"), "what happened before the look is not in the feed: {feed}");
    let json = s.json(&["changes", &project]);
    assert_eq!(json["changes"].as_array().unwrap().len(), 3, "{json}");
    // the owner reads it: raw lines, and reading it is looking
    let first = text(&s.detached(&["--actor", "user", "changes", &project]));
    assert!(first.contains("Idea from Hermes"), "{first}");
    assert!(text(&s.detached(&["--actor", "user", "changes", &project])).contains("no changes"), "the marker moved");
    // --since reads the log without moving anything
    let since = text(&s.detached(&["--actor", "user", "changes", &project, "--since", "1h"]));
    assert!(since.contains("Idea from Hermes") && since.contains("Before"), "{since}");
    assert!(text(&s.detached(&["--actor", "user", "changes", &project, "--since", "2999-01-01"])).contains("no changes"));
    assert_eq!(s.detached(&["--actor", "user", "changes", &project, "--since", "yesterday"]).status.code(), Some(2));
}
