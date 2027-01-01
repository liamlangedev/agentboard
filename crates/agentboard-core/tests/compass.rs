use agentboard_core::compass::{EntryDraft, Mode, Section, MAX_BRIEF};
use agentboard_core::model::Actor;
use agentboard_core::{git, AbError, Board, Config};

fn owner() -> Actor { Actor::user("test") }
fn agent() -> Actor { Actor { kind: "agent".into(), via: "cli".into() } }
fn says(text: &str, quote: &str) -> EntryDraft { EntryDraft { text: text.into(), quote: quote.into(), ..Default::default() } }

fn fixture() -> (tempfile::TempDir, Board, String) {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(dir.path().join("data"));
    let b = Board::open(cfg).unwrap();
    let p = b.create_project(&owner(), "Lamp", "", "A lamp that follows the hand").unwrap().id;
    (dir, b, p)
}

#[test]
fn an_agent_speaks_for_the_owner_only_with_a_quote() {
    let (_d, b, p) = fixture();
    for s in [Section::Fixed, Section::Rejected] {
        assert!(matches!(b.compass_add(&agent(), &p, s, &says("No EEG", "  ")), Err(AbError::ApprovalRequired(_))));
    }
    let idea = b.compass_add(&agent(), &p, Section::Idea, &says("Use radar", "")).unwrap();
    assert!(idea.confirmed_at.is_none());
    assert!(matches!(b.compass_move(&agent(), &idea.id, Section::Fixed, "", ""), Err(AbError::ApprovalRequired(_))));
    let out = b.compass_move(&agent(), &idea.id, Section::Rejected, "too expensive", "radar is out").unwrap();
    assert_eq!((out.section, out.reason.as_str(), out.quote.as_str()), (Section::Rejected, "too expensive", "radar is out"));
    assert!(out.confirmed_at.is_some());
    // nor may it quietly drop what the owner rejected
    assert!(matches!(b.compass_retire(&agent(), &idea.id, "outdated", ""), Err(AbError::ApprovalRequired(_))));
    assert!(matches!(b.compass_move(&agent(), &idea.id, Section::Idea, "", ""), Err(AbError::ApprovalRequired(_))));
    assert!(matches!(b.compass_confirm(&agent(), &idea.id, ""), Err(AbError::ApprovalRequired(_))));
    b.compass_add(&owner(), &p, Section::Fixed, &says("Works without a phone", "")).unwrap();
    assert!(matches!(b.compass_add(&owner(), &p, Section::Fixed, &says("works without a phone", "")), Err(AbError::Conflict(_))));
}

#[test]
fn the_brief_stays_small_and_says_what_it_left_out() {
    let (_d, b, p) = fixture();
    let first = b.compass_brief(&p).unwrap();
    assert!(first.contains("Goal: A lamp that follows the hand") && first.contains("Mode: explore"));
    b.compass_add(&owner(), &p, Section::Rejected, &EntryDraft { text: "Voice only".into(), reason: "boring".into(), ..Default::default() }).unwrap();
    b.set_project_mode(&owner(), &p, Mode::Build, "").unwrap();
    let text = b.compass_brief(&p).unwrap();
    assert!(text.contains("Mode: build") && text.contains("Voice only (why: boring)"));
    for i in 0..60 {
        b.compass_add(&agent(), &p, Section::Idea, &says(&format!("{i} {}", "ä".repeat(200)), "")).unwrap();
    }
    let text = b.compass_brief(&p).unwrap();
    assert!(text.len() <= MAX_BRIEF, "{}", text.len());
    assert!(text.contains("Voice only") && text.contains("did not fit"));
    let gone = b.compass_entries(&p).unwrap().remove(0);
    b.compass_retire(&owner(), &gone.id, "", "").unwrap();
    assert!(!b.compass_brief(&p).unwrap().contains("Voice only"));
}

#[test]
fn a_folder_finds_its_project_also_from_a_worktree() {
    let (d, b, p) = fixture();
    let repo = d.path().join("lamp");
    std::fs::create_dir(&repo).unwrap();
    git::init_with_empty_commit(&repo).unwrap();
    b.add_repository(&owner(), &p, repo.to_str().unwrap(), "", None).unwrap();
    std::fs::create_dir(repo.join("src")).unwrap();
    let tree = d.path().join("elsewhere");
    git::create_worktree(&repo, "side", &tree, "HEAD").unwrap();
    for path in [repo.join("src"), tree] {
        assert_eq!(b.projects_for_path(&path).unwrap().iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), [p.as_str()]);
    }
    assert!(b.projects_for_path(d.path()).unwrap().is_empty());
}
