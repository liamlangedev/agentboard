//! Knowledge audit and research overview: one test per issue class, isolation, determinism and the
//! since-filter. The audit is read-only, so every test also checks that nothing was written.
use agentboard_core::board::NewTask;
use agentboard_core::knowledge::{KnowledgeDraft, KnowledgeNode};
use agentboard_core::maintenance::{IssueKind, KnowledgeAudit, Severity};
use agentboard_core::model::Actor;
use agentboard_core::{Board, Config};

fn fixture() -> (tempfile::TempDir, Board, String) {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::default();
    cfg.paths.data_dir = Some(dir.path().join("data"));
    cfg.paths.projects_dir = Some(dir.path().join("projects"));
    let b = Board::open(cfg).unwrap();
    let project = b.create_project(&owner(), "Lab", "", "").unwrap();
    (dir, b, project.id)
}

fn owner() -> Actor {
    Actor::user("test")
}

fn node(b: &Board, project: &str, kind: &str, title: &str, status: &str) -> KnowledgeNode {
    node_with(b, project, KnowledgeDraft { kind: kind.into(), title: title.into(), status: status.into(), ..Default::default() })
}

fn node_with(b: &Board, project: &str, draft: KnowledgeDraft) -> KnowledgeNode {
    b.knowledge_create(&owner(), project, draft).unwrap()
}

fn link(b: &Board, project: &str, from: &KnowledgeNode, relation: &str, to: &KnowledgeNode) {
    b.knowledge_link(&owner(), project, &from.id, relation, &to.id).unwrap();
}

fn issues<'a>(audit: &'a KnowledgeAudit, kind: IssueKind) -> Vec<&'a agentboard_core::maintenance::AuditIssue> {
    audit.issues.iter().filter(|i| i.kind == kind).collect()
}

fn involves(audit: &KnowledgeAudit, kind: IssueKind, id: &str) -> bool {
    issues(audit, kind).iter().any(|i| i.node_ids.iter().any(|n| n == id))
}

fn event_count(b: &Board) -> i64 {
    b.conn.query_row("SELECT count(*) FROM events", [], |r| r.get(0)).unwrap()
}

#[test]
fn likely_duplicates_are_paired_within_a_kind_but_not_across_kinds_or_after_superseding() {
    let (_d, b, p) = fixture();
    let a = node(&b, &p, "finding", "Battery voltage drops under load", "observed");
    let dup = node(&b, &p, "finding", "Battery voltage drops under loads", "observed");
    let other_kind = node(&b, &p, "hypothesis", "Battery voltage drops under load", "hypothesis");
    let unrelated = node(&b, &p, "finding", "Motor stalls in cold weather", "observed");
    let opposite = node(&b, &p, "finding", "Battery voltage does not drop under load", "observed");
    let measured = node(&b, &p, "finding", "Battery voltage drops under load to 9 V", "observed");
    node(&b, &p, "finding", "Battery voltage drops under load to 12 V", "observed");
    let body = "Measured across forty cycles with the bench supply the cell sag exceeds tolerance at peak current draw";
    let t1 = node_with(&b, &p, KnowledgeDraft { kind: "observation".into(), title: "Cell sag at peak current".into(), body: body.into(), status: "observed".into(), ..Default::default() });
    let t2 = node_with(&b, &p, KnowledgeDraft { kind: "observation".into(), title: "Cell sag at peak load".into(), body: format!("{body} again"), status: "observed".into(), ..Default::default() });
    let audit = b.knowledge_audit(&p).unwrap();
    let dups = issues(&audit, IssueKind::Duplicate);
    assert!(dups.iter().any(|i| i.node_ids.contains(&a.id) && i.node_ids.contains(&dup.id)), "{dups:?}");
    assert!(dups.iter().any(|i| i.node_ids.contains(&t1.id) && i.node_ids.contains(&t2.id)), "body overlap: {dups:?}");
    assert!(!involves(&audit, IssueKind::Duplicate, &other_kind.id));
    assert!(!involves(&audit, IssueKind::Duplicate, &unrelated.id));
    assert!(!involves(&audit, IssueKind::Duplicate, &opposite.id));
    assert!(!involves(&audit, IssueKind::Duplicate, &measured.id));
    assert!(audit.suggestions.iter().any(|s| s.action == "merge_duplicates"));
    link(&b, &p, &a, "supersedes", &dup);
    let dup = b.knowledge_get(&p, &dup.id).unwrap();
    b.knowledge_update(&owner(), &p, &dup.id, dup.revision, KnowledgeDraft { status: "superseded".into(), ..dup.data.clone() }).unwrap();
    assert!(!involves(&b.knowledge_audit(&p).unwrap(), IssueKind::Duplicate, &a.id));
}

#[test]
fn contradictions_and_disputes_are_high_priority_until_one_side_is_superseded() {
    let (_d, b, p) = fixture();
    let x = node(&b, &p, "finding", "Sensor drift is thermal", "supported");
    let y = node(&b, &p, "finding", "Sensor drift is mechanical", "supported");
    let disputed = node(&b, &p, "observation", "Noise floor at 3 mV", "disputed");
    link(&b, &p, &x, "contradicts", &y);
    let audit = b.knowledge_audit(&p).unwrap();
    let c = issues(&audit, IssueKind::Contradiction);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].severity, Severity::High);
    assert_eq!(c[0].node_ids, vec![x.id.clone(), y.id.clone()]);
    assert!(involves(&audit, IssueKind::Disputed, &disputed.id));
    assert!(audit.suggestions.iter().any(|s| s.action == "resolve_contradiction" && s.experiment));
    assert!(audit.suggestions.iter().any(|s| s.action == "resolve_dispute" && s.node_ids == [disputed.id.clone()]));
    assert_eq!(audit.issues[0].kind, IssueKind::Contradiction, "most severe first");
    let y = b.knowledge_get(&p, &y.id).unwrap();
    b.knowledge_update(&owner(), &p, &y.id, y.revision, KnowledgeDraft { status: "superseded".into(), ..y.data.clone() }).unwrap();
    assert!(issues(&b.knowledge_audit(&p).unwrap(), IssueKind::Contradiction).is_empty());
}

#[test]
fn established_claims_need_evidence_and_hypotheses_need_an_experiment() {
    let (_d, b, p) = fixture();
    let bare = node(&b, &p, "finding", "Latency is 4 ms", "supported");
    let decision = node(&b, &p, "decision", "Use CAN bus", "accepted");
    let sourced = node_with(&b, &p, KnowledgeDraft { kind: "finding".into(), title: "Throughput 1 Gbit".into(), status: "reproduced".into(), source: "Bench log 7".into(), ..Default::default() });
    let backed = node(&b, &p, "finding", "Jitter below 1 us", "supported");
    let evidence = node_with(&b, &p, KnowledgeDraft { kind: "source".into(), title: "Scope capture".into(), status: "observed".into(), source: "scope.csv".into(), ..Default::default() });
    link(&b, &p, &evidence, "supports", &backed);
    let derived = node(&b, &p, "finding", "Derived budget", "accepted");
    link(&b, &p, &derived, "derived_from", &evidence);
    let open = node(&b, &p, "finding", "Unchecked idea", "unverified");
    let untested = node(&b, &p, "hypothesis", "Shielding removes noise", "hypothesis");
    let tested = node(&b, &p, "hypothesis", "Ferrite removes noise", "hypothesis");
    let exp = node(&b, &p, "experiment", "Ferrite A/B run", "planned");
    link(&b, &p, &exp, "tests", &tested);
    let audit = b.knowledge_audit(&p).unwrap();
    for n in [&bare, &decision] {
        assert!(involves(&audit, IssueKind::MissingEvidence, &n.id), "{}", n.data.title);
    }
    let decision_issue = issues(&audit, IssueKind::MissingEvidence).into_iter().find(|i| i.node_ids[0] == decision.id).unwrap();
    assert_eq!(decision_issue.severity, Severity::High);
    for n in [&sourced, &backed, &derived, &open] {
        assert!(!involves(&audit, IssueKind::MissingEvidence, &n.id), "{}", n.data.title);
    }
    assert!(involves(&audit, IssueKind::UntestedHypothesis, &untested.id));
    assert!(!involves(&audit, IssueKind::UntestedHypothesis, &tested.id));
    assert!(involves(&audit, IssueKind::AwaitingResult, &tested.id));
    assert_eq!(audit.experiment_progress.planned, 1);
    let s = audit.suggestions.iter().find(|s| s.action == "test_hypothesis").unwrap();
    assert!(s.experiment && s.text.contains("Shielding removes noise"), "{s:?}");
}

#[test]
fn plans_do_not_answer_questions_and_negative_results_survive_a_planned_replication() {
    use agentboard_core::maintenance::{ExperimentProgress, ExperimentStage};
    let (_d, b, p) = fixture();
    let h = node(&b, &p, "hypothesis", "Shielding helps", "hypothesis");
    let q = node(&b, &p, "question", "Is shielding enough?", "open");
    let plan = node(&b, &p, "experiment", "Follow-up", "planned");
    let active = node(&b, &p, "experiment", "Paired measurements", "active");
    let disputed = node(&b, &p, "experiment", "Inconclusive", "disputed");
    for test in [&plan, &active, &disputed] { link(&b, &p, test, "tests", &h); }
    for status in ["proposed", "superseded", "refuted", "closed"] {
        node(&b, &p, "experiment", status, status);
    }
    link(&b, &p, &active, "answers", &q);
    let unrelated = node(&b, &p, "source", "Review article", "accepted");
    link(&b, &p, &active, "produces", &unrelated);
    let invalid = node(&b, &p, "observation", "Provisional reading", "proposed");
    link(&b, &p, &active, "produces", &invalid);
    let outcome = node(&b, &p, "failure", "Interference increased", "observed");
    link(&b, &p, &outcome, "produces", &active);
    let a = b.knowledge_audit(&p).unwrap();
    assert_eq!(a.experiment_progress, ExperimentProgress { planned: 1, active: 1, reported: 0, needs_review: 1 });
    assert!(involves(&a, IssueKind::UnansweredQuestion, &q.id));
    assert_eq!(issues(&a, IssueKind::AwaitingResult)[0].node_ids, [h.id.clone(), active.id.clone()]);
    assert!(!a.suggestions.iter().any(|s| s.action == "test_hypothesis"));
    assert!(a.suggestions.iter().any(|s| s.action == "record_result" && s.node_ids.contains(&active.id)));
    b.knowledge_unlink(&owner(), &p, &outcome.id, "produces", &active.id).unwrap();
    link(&b, &p, &active, "produces", &outcome);
    let o = b.research_overview(&p, None).unwrap();
    assert_eq!(o.audit.experiment_progress, ExperimentProgress { planned: 1, active: 0, reported: 1, needs_review: 1 });
    assert!(o.experiments.iter().any(|r| r.stage == ExperimentStage::Reported && r.experiment.id == active.id));
    assert!(!involves(&o.audit, IssueKind::AwaitingResult, &h.id));
    assert!(o.uncertain.iter().any(|row| row.id == h.id), "reporting a result does not settle a hypothesis");
    let upstream = node(&b, &p, "source", "Calibration", "observed");
    link(&b, &p, &outcome, "derived_from", &upstream);
    b.knowledge_update(&owner(), &p, &upstream.id, 1, KnowledgeDraft { body: "Correction".into(), ..upstream.data }).unwrap();
    let a = b.knowledge_audit(&p).unwrap();
    assert!(involves(&a, IssueKind::AwaitingResult, &h.id), "a stale outcome no longer counts");
    assert_eq!(a.experiment_progress.reported, 0);
}

#[test]
fn a_planned_experiment_cannot_be_its_own_findings_only_source() {
    let (_d, b, p) = fixture();
    let plan = node(&b, &p, "experiment", "Benchmark", "planned");
    let result = node(&b, &p, "finding", "Latency decreased", "accepted");
    link(&b, &p, &plan, "produces", &result);
    let audit = b.knowledge_audit(&p).unwrap();
    assert_eq!(audit.experiment_progress.reported, 1, "there is a result record");
    assert!(involves(&audit, IssueKind::MissingEvidence, &result.id), "it still needs a source");
}

#[test]
fn linked_decisions_survive_renames_and_require_unlinking_before_reclassification() {
    let (_d, b, p) = fixture();
    let decision = b.add_decision(&owner(), &p, None, "Purchase?", "", None).unwrap();
    let entry = node(&b, &p, "decision", "Supplier", "open");
    b.link_decision(&owner(), &decision.id, &entry.id).unwrap();
    let edited = b.knowledge_update(&owner(), &p, &entry.id, 1, KnowledgeDraft {
        title: "Long-term supplier".into(), ..entry.data
    }).unwrap();
    let change = KnowledgeDraft { kind: "question".into(), ..edited.data };
    assert_eq!(b.knowledge_update(&owner(), &p, &entry.id, 2, change.clone()).unwrap_err().kind(), "conflict");
    let snapshot = b.research_overview(&p, None).unwrap();
    assert_eq!(snapshot.board_decisions[0].knowledge_id.as_ref(), Some(&entry.id));
    assert_eq!(snapshot.open_decisions[0].title, "Long-term supplier");
    b.unlink_decision(&owner(), &decision.id).unwrap();
    b.knowledge_update(&owner(), &p, &entry.id, 2, change).unwrap();
    assert!(b.research_overview(&p, None).unwrap().board_decisions[0].knowledge_id.is_none());
}

#[test]
fn questions_blocking_open_decisions_rank_first_and_risks_need_an_experiment_or_task() {
    let (_d, b, p) = fixture();
    let task = b.create_task(&owner(), &NewTask { project_id: p.clone(), title: "Thermal test".into(), ..Default::default() }).unwrap();
    // Created first so that id order alone would not put it first.
    let loose = node(&b, &p, "question", "Which logo colour?", "open");
    let blocking = node(&b, &p, "question", "Is the motor torque sufficient?", "open");
    let decision = node(&b, &p, "decision", "Choose motor supplier", "open");
    link(&b, &p, &decision, "depends_on", &blocking);
    let answered = node(&b, &p, "question", "What voltage?", "open");
    let answer = node(&b, &p, "finding", "24 V rail", "observed");
    link(&b, &p, &answer, "answers", &answered);
    let risk = node(&b, &p, "risk", "Overheating in enclosure", "open");
    let unknown_with_task = node_with(&b, &p, KnowledgeDraft { kind: "unknown".into(), title: "Ambient range".into(), status: "open".into(), task_id: Some(task.id.clone()), ..Default::default() });
    let covered = node(&b, &p, "risk", "Connector wear", "open");
    let exp = node(&b, &p, "experiment", "Plug cycle test", "planned");
    link(&b, &p, &exp, "affects", &covered);
    let audit = b.knowledge_audit(&p).unwrap();
    let q = issues(&audit, IssueKind::UnansweredQuestion);
    let top = q.iter().find(|i| i.node_ids[0] == blocking.id).unwrap();
    assert_eq!(top.severity, Severity::High);
    assert_eq!(top.node_ids, vec![blocking.id.clone(), decision.id.clone()]);
    assert!(q.iter().any(|i| i.node_ids == [loose.id.clone()] && i.severity == Severity::Low));
    assert!(!q.iter().any(|i| i.node_ids.contains(&answered.id)));
    assert_eq!(audit.suggestions[0].action, "answer_question");
    assert_eq!(audit.suggestions[0].node_ids, vec![blocking.id.clone(), decision.id.clone()]);
    assert_eq!(audit.suggestions[0].rank, 1);
    assert!(involves(&audit, IssueKind::UnaddressedRisk, &risk.id));
    assert!(!involves(&audit, IssueKind::UnaddressedRisk, &unknown_with_task.id));
    assert!(!involves(&audit, IssueKind::UnaddressedRisk, &covered.id));
}

#[test]
fn stale_records_superseded_dependencies_proposals_and_orphans() {
    let (_d, b, p) = fixture();
    let vision = node(&b, &p, "vision", "Autonomous greenhouse", "accepted");
    let base = node_with(&b, &p, KnowledgeDraft { kind: "source".into(), title: "Datasheet rev A".into(), status: "observed".into(), source: "vendor".into(), ..Default::default() });
    let summary = node(&b, &p, "summary", "Power summary", "accepted");
    link(&b, &p, &summary, "derived_from", &base);
    // A substantive change of the source marks the summary stale.
    b.knowledge_update(&owner(), &p, &base.id, base.revision, KnowledgeDraft { body: "rev B numbers".into(), ..base.data.clone() }).unwrap();
    let old = node(&b, &p, "component", "Pump v1", "superseded");
    let user = node(&b, &p, "component", "Irrigation loop", "active");
    link(&b, &p, &user, "depends_on", &old);
    let newer = node(&b, &p, "component", "Pump v2", "active");
    link(&b, &p, &newer, "supersedes", &old);
    let agent = Actor { kind: "orchestrator".into(), via: "test".into() };
    let proposal = b.knowledge_create(&agent, &p, KnowledgeDraft { kind: "finding".into(), title: "Agent idea".into(), ..Default::default() }).unwrap();
    let orphan = node(&b, &p, "requirement", "IP65 housing", "accepted");
    let audit = b.knowledge_audit(&p).unwrap();
    let stale = issues(&audit, IssueKind::Stale);
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0].node_ids, vec![summary.id.clone()]);
    assert_eq!(stale[0].severity, Severity::Medium);
    let sup = issues(&audit, IssueKind::SupersededDependency);
    assert_eq!(sup.len(), 1);
    assert_eq!(sup[0].node_ids, vec![user.id.clone(), old.id.clone()]);
    assert!(audit.suggestions.iter().any(|s| s.action == "update_dependency" && s.text.contains("Pump v2")));
    assert_eq!(audit.proposals.count, 1);
    assert_eq!(audit.proposals.oldest_age_days, Some(0));
    assert!(involves(&audit, IssueKind::PendingProposal, &proposal.id));
    assert!(audit.suggestions.iter().any(|s| s.action == "review_proposals" && s.node_ids == [proposal.id.clone()]));
    assert!(involves(&audit, IssueKind::Orphan, &orphan.id));
    assert!(!involves(&audit, IssueKind::Orphan, &vision.id));
    assert!(!involves(&audit, IssueKind::Orphan, &old.id));
    assert_eq!(audit.counts[&IssueKind::Orphan], issues(&audit, IssueKind::Orphan).len());
}

#[test]
fn audit_is_deterministic_read_only_and_isolated_per_project() {
    let (_d, b, p) = fixture();
    let other = b.create_project(&owner(), "Other", "", "").unwrap().id;
    let secret = node(&b, &other, "question", "Private question", "open");
    let twin = node(&b, &other, "finding", "Battery voltage drops under load", "supported");
    let mine = node(&b, &p, "finding", "Battery voltage drops under load", "supported");
    node(&b, &p, "hypothesis", "Cooling helps", "hypothesis");
    let q = node(&b, &p, "question", "Which cell?", "open");
    link(&b, &p, &mine, "relates_to", &q);
    let events = event_count(&b);
    let first = b.knowledge_audit(&p).unwrap();
    let second = b.knowledge_audit(&p).unwrap();
    assert_eq!(first, second);
    assert_eq!(serde_json::to_string(&first).unwrap(), serde_json::to_string(&second).unwrap());
    assert_eq!(event_count(&b), events, "the audit writes nothing");
    let text = serde_json::to_string(&b.research_overview(&p, Some("1d")).unwrap()).unwrap();
    for leaked in [secret.id.as_str(), twin.id.as_str(), "Private question"] {
        assert!(!text.contains(leaked), "{leaked} leaked into {text}");
    }
    assert_eq!(first.node_count, 3);
    assert_eq!(first.edge_count, 1);
    assert!(b.knowledge_audit("p-doesnotexist").is_err());
    for bad in ["not a time", "-3h", "9223372036854775807d"] {
        assert_eq!(b.research_overview(&p, Some(bad)).unwrap_err().kind(), "invalid");
    }
}

#[test]
fn overview_reports_changes_since_a_time_open_decisions_uncertain_items_and_experiments() {
    let (_d, b, p) = fixture();
    let before = node(&b, &p, "finding", "Old result", "supported");
    let edited = node(&b, &p, "decision", "Pick sensor", "open");
    node(&b, &p, "decision", "Ship v1", "accepted");
    // Pin the original revisions before the window, without relying on clock resolution.
    b.conn.execute("UPDATE knowledge_nodes SET updated_at='2001-01-01T00:00:00.000Z' WHERE project_id=?", [&p]).unwrap();
    let since = "2002-01-01T00:00:00Z";
    let fresh = node(&b, &p, "hypothesis", "Humidity matters", "hypothesis");
    b.knowledge_update(&owner(), &p, &edited.id, edited.revision, KnowledgeDraft { body: "now with criteria".into(), ..edited.data.clone() }).unwrap();
    let agent = Actor { kind: "orchestrator".into(), via: "test".into() };
    let proposal = b.knowledge_create(&agent, &p, KnowledgeDraft { kind: "finding".into(), title: "Agent finding".into(), ..Default::default() }).unwrap();
    link(&b, &p, &fresh, "informs", &edited);
    let o = b.research_overview(&p, Some(since)).unwrap();
    let c = o.changes.as_ref().unwrap();
    let ids = |v: &[agentboard_core::maintenance::NodeRef]| v.iter().map(|n| n.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&c.new_nodes), vec![proposal.id.clone(), fresh.id.clone()]);
    assert_eq!(ids(&c.updated_nodes), vec![edited.id.clone()]);
    assert_eq!(ids(&c.new_proposals), vec![proposal.id.clone()]);
    assert_eq!((c.new_total, c.updated_total, c.proposals_total, c.links_added), (2, 1, 1, 1));
    assert!(!ids(&c.new_nodes).contains(&before.id));
    assert_eq!(ids(&o.open_decisions), vec![edited.id.clone()]);
    assert_eq!(ids(&o.uncertain), vec![fresh.id.clone()]);
    assert!(o.next_experiments.iter().all(|s| s.experiment));
    let first = &o.next_experiments[0];
    assert_eq!(first.action, "test_hypothesis");
    assert!(first.text.contains("Pick sensor"), "names the decision it bears on: {first:?}");
    assert!(b.research_overview(&p, None).unwrap().changes.is_none());
    // A date in the future reports nothing new.
    let later = b.research_overview(&p, Some("2999-01-01")).unwrap().changes.unwrap();
    assert_eq!((later.new_total, later.updated_total), (0, 0));
}

#[test]
fn bridge_audit_is_paginated_read_only_and_refuses_foreign_arguments() {
    use agentboard_core::bridge;
    use serde_json::json;
    let (_d, b, p) = fixture();
    let other = b.create_project(&owner(), "Other", "", "").unwrap().id;
    node(&b, &other, "question", "Hidden question", "open");
    for i in 0..30 {
        node(&b, &p, "requirement", &format!("Requirement number {i} unique{i}"), "accepted");
    }
    let q = node(&b, &p, "question", "Which gearbox?", "open");
    let d = node(&b, &p, "decision", "Gearbox vendor", "open");
    link(&b, &p, &d, "depends_on", &q);
    let call = |args: serde_json::Value| bridge::handle(&b, &p, &json!({"op": "knowledge_audit", "args": args}));
    let events = event_count(&b);
    let first = call(json!({"since": "1d"}));
    assert_eq!(first["ok"], true, "{first}");
    let r = &first["result"];
    assert_eq!(r["issues"].as_array().unwrap().len(), 20);
    assert_eq!(r["next_offset"], 20);
    assert_eq!(r["suggestions"][0]["action"], "answer_question");
    assert_eq!(r["open_decisions"][0]["id"], d.id.as_str());
    assert_eq!(r["changes"]["new_total"], 32);
    assert!(!first.to_string().contains("Hidden question"));
    let second = call(json!({"offset": 20}));
    let r2 = &second["result"];
    assert!(!r2["issues"].as_array().unwrap().is_empty());
    assert!(r2.get("suggestions").is_none(), "ranked lists come with the first page only");
    assert_eq!(r2["next_offset"], serde_json::Value::Null);
    assert_eq!(event_count(&b), events);
    for bad in [json!({"project_id": other}), json!({"fix": true}), json!({"since": "bad"}), json!({"offset": -1}), json!({"offset": u64::MAX})] {
        let r = call(bad);
        assert_eq!(r["ok"], false, "{r}");
    }
    assert!(bridge::OPERATIONS.contains(&"knowledge_audit"));
}

#[test]
fn evidence_must_point_the_right_way_and_be_current_not_merely_proposed() {
    let (_d, b, p) = fixture();
    let q = node(&b, &p, "question", "Is thermal drift acceptable?", "open");
    let h = node(&b, &p, "hypothesis", "Thermal drift is negligible", "hypothesis");
    let claim = node_with(&b, &p, KnowledgeDraft {
        kind: "finding".into(), title: "Drift is 1 mV".into(), source: " \n\t ".into(), status: "accepted".into(), ..Default::default()
    });
    let producer = node(&b, &p, "experiment", "Drift measurement", "observed");
    for (rel, to) in [("supports", &claim), ("produces", &claim), ("answers", &q), ("tests", &h)] {
        link(&b, &p, to, rel, &producer);
    }
    link(&b, &p, &producer, "derived_from", &claim);
    for status in ["proposed", "superseded", "closed", "refuted", "disputed", "unverified"] {
        let source = node(&b, &p, "experiment", status, status);
        for (rel, to) in [("supports", &claim), ("produces", &claim), ("answers", &q), ("tests", &h)] {
            link(&b, &p, &source, rel, to);
        }
        link(&b, &p, &claim, "derived_from", &source);
    }
    let gaps = [(IssueKind::MissingEvidence, &claim.id), (IssueKind::UnansweredQuestion, &q.id), (IssueKind::UntestedHypothesis, &h.id)];
    let audit = b.knowledge_audit(&p).unwrap();
    for (kind, id) in gaps { assert!(involves(&audit, kind, id), "{kind:?}"); }
    link(&b, &p, &producer, "produces", &claim);
    link(&b, &p, &producer, "answers", &q);
    link(&b, &p, &producer, "tests", &h);
    let audit = b.knowledge_audit(&p).unwrap();
    for (kind, id) in gaps { assert!(!involves(&audit, kind, id), "{kind:?}"); }
}

#[test]
fn promoted_extractions_need_more_than_host_generated_provenance() {
    let (_d, b, p) = fixture();
    let session = "o-aaaaaaaaaa";
    b.conn.execute(
        "INSERT INTO advisory_runs(id,project_id,kind,status,tmux_session,dir,created_by,created_at)
         VALUES (?,?,'orchestrator','running','ab-test','/tmp','test','now')",
        [session, p.as_str()],
    ).unwrap();
    let batch = serde_json::from_value(serde_json::json!({"items": [
        {"kind":"finding", "title":"No citation", "basis":"inferred"},
        {"kind":"finding", "title":"With primary source", "source":"Bench log 19"},
        {"kind":"observation", "title":"With evidence", "evidence":"Measured 20 mA under load"}
    ]})).unwrap();
    let proposals = b.knowledge_propose_batch(&agentboard_core::bridge::actor(), &p, Some(session), batch).unwrap();
    for proposal in &proposals {
        let n = b.knowledge_get(&p, &proposal.id).unwrap();
        assert!(!n.data.source.is_empty());
        b.knowledge_update(&owner(), &p, &n.id, n.revision, KnowledgeDraft { status: "accepted".into(), ..n.data }).unwrap();
    }
    let audit = b.knowledge_audit(&p).unwrap();
    assert!(involves(&audit, IssueKind::MissingEvidence, &proposals[0].id));
    for cited in &proposals[1..] { assert!(!involves(&audit, IssueKind::MissingEvidence, &cited.id)); }
    let n = b.knowledge_get(&p, &proposals[0].id).unwrap();
    b.knowledge_update(&owner(), &p, &n.id, n.revision, KnowledgeDraft { source: "Owner's lab notebook".into(), ..n.data }).unwrap();
    assert!(issues(&b.knowledge_audit(&p).unwrap(), IssueKind::MissingEvidence).is_empty());
}

#[test]
fn a_later_revision_at_the_since_boundary_is_not_a_new_entry_or_a_new_proposal() {
    let (_d, b, p) = fixture();
    let original = node(&b, &p, "finding", "Initial proposal", "proposed");
    b.conn.execute("UPDATE knowledge_nodes SET updated_at='2000-01-01T00:00:00.000Z' WHERE id=?", [&original.id]).unwrap();
    let edited = b.knowledge_update(&owner(), &p, &original.id, 1, KnowledgeDraft {
        title: "Revised proposal".into(), ..original.data
    }).unwrap();
    let c = b.research_overview(&p, Some(&edited.updated_at)).unwrap().changes.unwrap();
    assert_eq!((c.new_total, c.updated_total, c.proposals_total), (0, 1, 0));
    assert_eq!(c.updated_nodes[0].revision, 2);
    let earlier = b.research_overview(&p, Some("2000-01-01T01:00:00+01:00")).unwrap().changes.unwrap();
    assert_eq!((earlier.new_total, earlier.updated_total, earlier.proposals_total), (1, 0, 1));
}

#[test]
fn changed_upstream_support_cannot_back_a_claim_until_revalidated() {
    let (_d, b, p) = fixture();
    let upstream = node(&b, &p, "source", "Calibration file", "observed");
    let proof = node(&b, &p, "observation", "Bench readings", "observed");
    let claim = node(&b, &p, "finding", "Within tolerance", "supported");
    link(&b, &p, &proof, "derived_from", &upstream);
    link(&b, &p, &proof, "supports", &claim);
    assert!(!involves(&b.knowledge_audit(&p).unwrap(), IssueKind::MissingEvidence, &claim.id));
    b.knowledge_update(&owner(), &p, &upstream.id, 1, KnowledgeDraft { body: "Corrected data".into(), ..upstream.data }).unwrap();
    let audit = b.knowledge_audit(&p).unwrap();
    assert!(involves(&audit, IssueKind::MissingEvidence, &claim.id));
    assert!(involves(&audit, IssueKind::Stale, &proof.id));
    b.knowledge_update(&owner(), &p, &proof.id, 1, proof.data).unwrap();
    assert!(!involves(&b.knowledge_audit(&p).unwrap(), IssueKind::MissingEvidence, &claim.id));
}

#[test]
fn project_watermark_excludes_seen_revisions_and_keeps_owner_decisions_separate() {
    let (_d, b, p) = fixture();
    let q = node(&b, &p, "question", "Which case?", "open");
    let d = node(&b, &p, "decision", "Select material", "open");
    let task = b.create_task(&owner(), &NewTask { project_id: p.clone(), title: "Compare materials".into(), ..Default::default() }).unwrap();
    let board = b.add_decision(&owner(), &p, Some(&task.id), "Approve purchase?", "", None).unwrap();
    b.add_decision(&owner(), &p, None, "Finish", "", Some("Gloss")).unwrap();
    let other = b.create_project(&owner(), "Other", "", "").unwrap().id;
    b.add_decision(&owner(), &other, None, "Not in Lab", "", None).unwrap();
    let (first, cursor) = b.research_since_event(&p, 0).unwrap();
    assert_eq!(first.changes.unwrap().new_total, 2);
    assert_eq!(first.open_decisions[0].id, d.id);
    assert_eq!(first.board_decisions_total, 1);
    assert_eq!(first.board_decisions[0].id, board.id);
    assert_eq!(first.board_decisions[0].task_id.as_ref(), Some(&task.id));
    link(&b, &p, &q, "informs", &d);
    b.knowledge_unlink(&owner(), &p, &q.id, "informs", &d.id).unwrap();
    let revision = b.knowledge_update(&owner(), &p, &q.id, q.revision, KnowledgeDraft {
        status: "proposed".into(), ..q.data.clone()
    }).unwrap();
    let (second, after) = b.research_since_event(&p, cursor).unwrap();
    let c = second.changes.unwrap();
    assert_eq!((c.new_total, c.updated_total, c.proposals_total, c.links_added, c.links_removed), (0, 1, 1, 1, 1));
    assert_eq!(c.new_proposals[0].id, q.id);
    assert_eq!(second.audit.proposals.oldest_at.as_ref(), Some(&revision.updated_at));
    b.knowledge_update(&owner(), &p, &q.id, revision.revision, revision.data).unwrap();
    let (third, last) = b.research_since_event(&p, after).unwrap();
    let c = third.changes.unwrap();
    assert_eq!((c.updated_total, c.proposals_total, c.links_added, c.links_removed), (1, 0, 0, 0));
    node(&b, &other, "finding", "Private", "accepted");
    let (unchanged, next) = b.research_since_event(&p, last).unwrap();
    assert_eq!(last, next);
    assert_eq!(unchanged.changes.unwrap().updated_total, 0);
}

#[test]
fn truncated_summaries_keep_exact_counts_and_bridge_pages_reach_every_issue() {
    use agentboard_core::maintenance::LIST_CAP;
    use serde_json::json;
    let (_d, b, p) = fixture();
    let total = LIST_CAP + 7;
    let nodes = b.knowledge_create_many(&owner(), &p, (0..total).map(|i| KnowledgeDraft {
        kind: "hypothesis".into(), title: format!("Prediction{i}"), status: "hypothesis".into(), ..Default::default()
    }).collect()).unwrap();
    b.conn.execute_batch("PRAGMA query_only=ON").unwrap();
    let o = b.research_overview(&p, Some("2000-01-01")).unwrap();
    let c = o.changes.unwrap();
    assert_eq!((c.new_nodes.len(), c.new_total), (LIST_CAP, total));
    assert_eq!((o.uncertain.len(), o.uncertain_total), (LIST_CAP, total));
    assert_eq!(o.next_experiments_total, total);
    assert_eq!(o.audit.suggestions_total, 2 * total);
    assert_eq!((o.audit.issues.len(), o.audit.issues_total), (2 * LIST_CAP, 2 * total));
    assert_eq!(o.audit.counts[&IssueKind::Orphan], total);
    assert_eq!(o.audit.suggestions.len(), LIST_CAP);
    assert_eq!(o.next_experiments.len(), LIST_CAP);
    let (visit, _) = b.research_since_event(&p, 0).unwrap();
    assert_eq!(visit.changes.unwrap().new_nodes.len(), total);
    assert_eq!(visit.uncertain.len(), total);
    assert_eq!(visit.next_experiments.len(), total);
    assert_eq!(visit.audit.suggestions.len(), 2 * total);
    assert_eq!(visit.audit.issues.len(), 2 * total);
    for (n, suggestion) in visit.audit.suggestions.iter().enumerate() {
        assert_eq!(suggestion.rank, n + 1);
        assert!(visit.node_titles[&suggestion.node_ids[0]].starts_with("Prediction"));
    }
    let mut offset = 0;
    let mut seen = std::collections::BTreeSet::new();
    loop {
        let value = agentboard_core::bridge::handle(&b, &p, &json!({"op":"knowledge_audit", "args":{"offset":offset}}));
        assert_eq!(value["ok"], true, "{value}");
        let page = &value["result"];
        assert_eq!(page["issues_total"], 2 * total);
        if offset == 0 {
            assert_eq!(page["uncertain_total"], total);
            assert_eq!(page["next_experiments_total"], total);
            assert_eq!(page["next_experiments"].as_array().unwrap().len(), 12);
            assert_eq!(page["suggestions"].as_array().unwrap().len(), 12);
        }
        let issues = page["issues"].as_array().unwrap();
        for issue in issues {
            assert!(seen.insert((issue["kind"].as_str().unwrap().to_owned(), issue["node_ids"][0].as_str().unwrap().to_owned())));
        }
        let Some(next) = page["next_offset"].as_u64() else { break };
        assert_eq!(next, offset + issues.len() as u64);
        offset = next;
    }
    for n in nodes {
        for kind in ["orphan", "untested_hypothesis"] { assert!(seen.contains(&(kind.into(), n.id.clone()))); }
    }
}

#[test]
fn research_visit_keeps_both_decision_sources_and_revised_proposals_beyond_the_summary_limit() {
    use agentboard_core::maintenance::LIST_CAP;
    let (_d, b, p) = fixture();
    let total = LIST_CAP + 1;
    let other = b.create_project(&owner(), "Other", "", "").unwrap().id;
    let private = node(&b, &other, "decision", "Foreign decision", "open");
    let task = b.create_task(&owner(), &NewTask { project_id: p.clone(), title: "Test rig".into(), ..Default::default() }).unwrap();
    let drafts = |kind: &str| (0..total).map(|i| KnowledgeDraft {
        kind: kind.into(), title: format!("{kind}{i}"), status: "open".into(),
        task_id: Some(task.id.clone()), ..Default::default()
    }).collect();
    let findings = b.knowledge_create_many(&owner(), &p, drafts("finding")).unwrap();
    let (_, after) = b.research_since_event(&p, 0).unwrap();
    let decisions = b.knowledge_create_many(&owner(), &p, drafts("decision")).unwrap();
    for (finding, decision) in findings.iter().zip(&decisions) {
        b.add_decision(&owner(), &p, Some(&task.id), &decision.data.title, "", None).unwrap();
        b.knowledge_update(&owner(), &p, &finding.id, finding.revision, KnowledgeDraft {
            status: "proposed".into(), title: format!("Revised {}", finding.data.title), ..finding.data.clone()
        }).unwrap();
    }
    b.conn.execute_batch("PRAGMA query_only=ON").unwrap();
    let (visit, cursor) = b.research_since_event(&p, after).unwrap();
    assert_eq!(visit.board_decisions.len(), total);
    assert_eq!(visit.open_decisions.len(), total);
    assert_eq!(visit.pending_proposals.len(), total);
    assert!(!visit.node_titles.contains_key(&private.id));
    let changes = visit.changes.unwrap();
    assert_eq!(changes.new_nodes.len(), total);
    assert_eq!(changes.updated_nodes.len(), total);
    assert_eq!(changes.new_proposals, changes.updated_nodes);
    assert_eq!(changes.new_nodes, visit.open_decisions);
    assert_eq!(changes.new_proposals[LIST_CAP].id, findings[0].id);
    assert_eq!(visit.node_titles[&findings[0].id], "Revised finding0");
    let (next, _) = b.research_since_event(&p, cursor).unwrap();
    assert!(next.changes.unwrap().new_proposals.is_empty());
    assert_eq!(next.pending_proposals.len(), total);
    let summary = b.research_overview(&p, None).unwrap();
    assert_eq!((summary.board_decisions.len(), summary.board_decisions_total), (LIST_CAP, total));
    assert_eq!((summary.open_decisions.len(), summary.open_decisions_total), (LIST_CAP, total));
    assert_eq!((summary.pending_proposals.len(), summary.audit.proposals.count), (LIST_CAP, total));
}

#[test]
fn only_explicit_dependencies_block_and_only_live_conflicts_count() {
    let (_d, b, p) = fixture();
    let soft = node(&b, &p, "question", "Does it vibrate?", "open");
    let hard = node(&b, &p, "question", "Will it fit?", "open");
    let decision = node(&b, &p, "decision", "Choose motor", "open");
    link(&b, &p, &soft, "informs", &decision);
    link(&b, &p, &decision, "depends_on", &hard);
    let a = node(&b, &p, "finding", "Bench fits", "observed");
    let z = node(&b, &p, "finding", "Bench does not fit", "observed");
    let old = node(&b, &p, "finding", "Old test", "refuted");
    link(&b, &p, &a, "contradicts", &z);
    link(&b, &p, &z, "contradicts", &a);
    link(&b, &p, &a, "contradicts", &old);
    link(&b, &p, &decision, "depends_on", &old);
    let audit = b.knowledge_audit(&p).unwrap();
    assert_eq!(audit.counts[&IssueKind::Contradiction], 1);
    assert!(involves(&audit, IssueKind::StaleDependency, &old.id));
    assert_eq!(audit.suggestions[0].node_ids, vec![hard.id, decision.id]);
    assert!(audit.suggestions[0].experiment_reason.unwrap().contains("depends on"));
    let context = audit.suggestions.iter().find(|s| s.node_ids[0] == soft.id).unwrap();
    assert!(!context.experiment_reason.unwrap().contains("depends on"));
    let related = issues(&audit, IssueKind::UnansweredQuestion).into_iter().find(|i| i.node_ids[0] == soft.id).unwrap();
    assert_eq!(related.severity, Severity::Medium);
    assert!(!related.explanation.contains("depends on"));
}
