use agentboard_core::blocks::{BlockData, BlockDraft, MAX_OPTIONS};
use agentboard_core::model::Actor;
use agentboard_core::{AbError, Board, Config};

fn option(title: &str, gives: &str, needs: &str) -> BlockDraft {
    BlockDraft { title: title.into(), gives: gives.into(), needs: needs.into(), ..Default::default() }
}

#[test]
fn a_direction_becomes_swappable_parts_and_the_owner_combines_them() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(dir.path().join("data"));
    let b = Board::open(cfg).unwrap();
    let (me, agent) = (Actor::user("test"), Actor { kind: "agent".into(), via: "cli".into() });
    let p = b.create_project(&me, "Gestures", "", "").unwrap().id;
    let add = |part: &str, d: BlockDraft| b.add_block(&agent, &p, BlockDraft { direction: "Wristband".into(), part: part.into(), ..d });

    let imu = add("Signal", option("IMU", "hand motion", "")).unwrap();
    let emg = add("Signal", option("EMG", "muscle signal", "")).unwrap();
    let net = add("Processing", option("Small network", "gesture", "Hand motion, muscle signal")).unwrap();
    add("Feedback", option("Small display", "", "gesture")).unwrap();
    assert!(matches!(add("Signal", option("imu", "", "")), Err(AbError::Conflict(_))));

    // agents collect, the owner chooses; a claim beyond an idea needs evidence
    assert!(matches!(b.choose_block(&agent, &imu.id, "picked", "", ""), Err(AbError::ApprovalRequired(_))));
    assert!(matches!(b.update_block(&agent, &imu.id, BlockData { stage: "works".into(), ..imu.data.clone() }), Err(AbError::Invalid(_))));
    b.choose_block(&agent, &imu.id, "picked", "", "take the IMU").unwrap();
    b.choose_block(&me, &net.id, "picked", "", "").unwrap();

    let kit = b.block_kits(&p).unwrap().remove(0);
    assert_eq!(kit.missing, [("Small network".to_string(), "muscle signal".to_string())]);
    assert_eq!(kit.open_parts, ["Feedback"]);
    b.choose_block(&me, &emg.id, "picked", "", "").unwrap(); // two picks for one part: combined sensors
    assert!(b.block_kits(&p).unwrap()[0].missing.is_empty());

    let brief = b.compass_brief(&p).unwrap();
    assert!(brief.contains("Signal: IMU; Signal: EMG; Processing: Small network | no pick yet: Feedback"), "{brief}");
    b.compass_add(&me, &p, agentboard_core::compass::Section::Rejected, &agentboard_core::compass::EntryDraft { text: "Radar".into(), reason: "too expensive".into(), ..Default::default() }).unwrap();
    let j = agentboard_core::export::export_json(&b, &p).unwrap();
    assert_eq!((j["blocks"].as_array().unwrap().len(), j["compass"]["entries"][0]["text"].as_str()), (b.list_blocks(&p).unwrap().len(), Some("Radar")));
    let md = agentboard_core::export::export_markdown(&b, &p).unwrap();
    assert!(md.contains("why: too expensive") && md.contains("Wristband / Signal: **IMU**"), "{md}");
    for i in 0..MAX_OPTIONS { add("Form", option(&format!("Form {i}"), "", "")).unwrap(); }
    assert!(matches!(add("Form", option("one more", "", "")), Err(AbError::Conflict(_))));
}
