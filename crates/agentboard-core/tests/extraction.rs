//! Typed knowledge extraction from worker reports and orchestrator batches.
use agentboard_core::board::NewTask;
use agentboard_core::bridge;
use agentboard_core::knowledge::KnowledgeDraft;
use agentboard_core::model::{Actor, TaskType};
use agentboard_core::{Board, Config};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

struct Fx {
    _dir: tempfile::TempDir,
    b: Board,
    p: String,
    task: String,
}

fn owner() -> Actor {
    Actor::user("test")
}

impl Fx {
    fn new(task_type: TaskType) -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.paths.data_dir = Some(dir.path().join("data"));
        cfg.paths.projects_dir = Some(dir.path().join("projects"));
        let b = Board::open(cfg).unwrap();
        let p = b.create_project(&owner(), "Lab", "", "").unwrap().id;
        let task = b
            .create_task(&owner(), &NewTask { project_id: p.clone(), title: "Measure drift".into(), task_type: Some(task_type), ..Default::default() })
            .unwrap()
            .id;
        Fx { _dir: dir, b, p, task }
    }

    fn run(&self, id: &str) -> String {
        self.b.conn.execute(
            "INSERT INTO runs (id,task_id,project_id,status,caged,tmux_session,workdir,created_by,created_at) VALUES (?,?,?,'exited',1,'ab-test','/tmp','test','now')",
            [id, &self.task, &self.p],
        ).unwrap();
        id.into()
    }

    fn write(&self, run: &str, file: &str, report: &Value) {
        let dir = self.b.run_out_dir(run).join("reports");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(file), report.to_string()).unwrap();
    }

    fn report(&self, run: &str, kind: &str, knowledge: Option<Value>) -> Value {
        let mut r = json!({"schema":"agentboard.report.v2","schema_version":2,"run_id":run,"task_id":self.task,"report_type":kind,"summary":"Drift is 3 ppm"});
        if let Some(k) = knowledge {
            r["knowledge"] = k;
        }
        r
    }

    fn ingest(&self, run: &str) {
        self.b.ingest_run_output(&self.b.get_run(run).unwrap()).unwrap();
    }

    fn verdict(&self, run: &str, file: &str) -> (bool, Option<String>) {
        self.b.conn.query_row("SELECT valid, rejection_reason FROM reports WHERE run_id=? AND source_file=?", [run, file], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
    }

    fn all(&self) -> Vec<agentboard_core::knowledge::KnowledgeNode> {
        self.b.knowledge_search(&self.p, "", None, None, 200, 0).unwrap()
    }

    fn edges(&self) -> usize {
        self.b.knowledge_project_edges(&self.p).unwrap().len()
    }
}

fn items() -> Value {
    json!([
        {"kind":"observation","title":"Drift is 3 ppm at 20 C","body":"Ten runs, sd 0.4","evidence":"artifacts/drift.csv","basis":"observed"},
        {"kind":"hypothesis","title":"Drift comes from the reference oscillator","basis":"inferred","relations":[{"relation":"derived_from","target":"#1"}]},
        {"kind":"failure","title":"Shielding did not reduce drift","body":"Copper foil, same setup","basis":"observed","evidence":"artifacts/shield.csv"},
        {"kind":"question","title":"Does drift depend on temperature?"},
        {"kind":"risk","title":"Calibration may be invalid above 30 C"},
        {"kind":"source","title":"Oscillator datasheet","source":"https://example.org/osc.pdf","basis":"cited"}
    ])
}

#[test]
fn a_report_yields_several_typed_unverified_proposals_with_provenance_and_recorded_relations() {
    let f = Fx::new(TaskType::Research);
    let baseline = f.b.knowledge_create(&owner(), &f.p, KnowledgeDraft { kind: "finding".into(), title: "Baseline drift".into(), status: "accepted".into(), ..Default::default() }).unwrap();
    let run = f.run("r-aaaaaaaaaa");
    let mut k = items();
    k[0]["relations"] = json!([{"relation":"contradicts","target":baseline.id}]);
    f.write(&run, "final.json", &f.report(&run, "final", Some(k)));
    f.ingest(&run);
    assert!(f.verdict(&run, "final.json").0);
    let nodes = f.all();
    assert_eq!(nodes.len(), 7, "six items plus the owner's baseline; no extra summary finding");
    let extracted: Vec<_> = nodes.iter().filter(|n| n.id != baseline.id).collect();
    for n in &extracted {
        assert_eq!(n.data.status, "proposed");
        assert_eq!(n.author, format!("worker@{run}"));
        assert_eq!(n.data.task_id.as_deref(), Some(f.task.as_str()));
        assert!(n.data.source.contains(&format!("run {run}")) && n.data.source.contains("not independently verified"), "{}", n.data.source);
    }
    let kinds: Vec<&str> = extracted.iter().map(|n| n.data.kind.as_str()).collect();
    for kind in ["observation", "hypothesis", "failure", "question", "risk", "source"] {
        assert!(kinds.contains(&kind), "{kinds:?}");
    }
    // agents cannot link: intended relations are text and records, never edges
    assert_eq!(f.edges(), 0);
    let rows = f.b.knowledge_extractions(&f.p, Some(&run), None).unwrap();
    assert_eq!(rows.len(), 6);
    let obs = rows.iter().find(|r| r.item_index == 1).unwrap();
    let hyp = rows.iter().find(|r| r.item_index == 2).unwrap();
    assert_eq!(obs.relations[0].target_id.as_deref(), Some(baseline.id.as_str()));
    assert_eq!(hyp.relations[0].relation, "derived_from");
    assert_eq!(hyp.relations[0].target_id.as_deref(), Some(obs.node_id.as_str()));
    assert_eq!(obs.basis.as_deref(), Some("observed"));
    assert_eq!(obs.evidence, "artifacts/drift.csv");
    assert_eq!(rows.iter().find(|r| r.item_index == 6).unwrap().source_ref, "https://example.org/osc.pdf");
    assert_eq!(obs.task_id.as_deref(), Some(f.task.as_str()));
    let report = f.b.get_report(obs.report_id.as_deref().unwrap()).unwrap();
    assert_eq!(report.run_id.as_deref(), Some(run.as_str()));
    assert_eq!(report.source_file.as_deref(), Some("final.json"));
    let obs_node = f.b.knowledge_get(&f.p, &obs.node_id).unwrap();
    assert!(obs_node.data.source.contains(&format!("contradicts {}", baseline.id)) && obs_node.data.source.contains("Evidence: artifacts/drift.csv"), "{}", obs_node.data.source);
    assert_eq!(f.b.knowledge_get(&f.p, &baseline.id).unwrap().data.status, "accepted");
    // proposals stay out of automatic context
    assert!(!f.b.knowledge_context(&f.p, Some(&f.task), "auto").unwrap().contains("reference oscillator"));
}

#[test]
fn reports_without_knowledge_keep_the_single_summary_finding() {
    let f = Fx::new(TaskType::Research);
    let run = f.run("r-aaaaaaaaab");
    f.write(&run, "a.json", &json!({"schema":"agentboard.report.v1","run_id":run,"task_id":f.task,"report_type":"final","summary":"Old style"}));
    f.ingest(&run);
    let nodes = f.all();
    assert_eq!(nodes.len(), 1);
    assert_eq!((nodes[0].data.kind.as_str(), nodes[0].data.title.as_str(), nodes[0].data.body.as_str()), ("finding", "Measure drift", "Old style"));
    assert!(nodes[0].data.source.starts_with("Agent report "), "{}", nodes[0].data.source);
    // an empty list is the same as none
    let run = f.run("r-aaaaaaaaac");
    f.write(&run, "b.json", &f.report(&run, "final", Some(json!([]))));
    f.ingest(&run);
    assert_eq!(f.all().len(), 2);
    // non-research tasks still get no summary finding, but their typed items are extracted
    let g = Fx::new(TaskType::Code);
    let run = g.run("r-aaaaaaaaad");
    g.write(&run, "a.json", &g.report(&run, "final", None));
    g.write(&run, "b.json", &g.report(&run, "progress", Some(json!([{"kind":"failure","title":"Build fails with musl"}]))));
    g.ingest(&run);
    let nodes = g.all();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].data.kind, "failure");
}

#[test]
fn invalid_knowledge_rejects_the_whole_report_visibly() {
    let f = Fx::new(TaskType::Research);
    let other = f.b.create_project(&owner(), "Other", "", "").unwrap().id;
    let foreign = f.b.knowledge_create(&owner(), &other, KnowledgeDraft { kind: "finding".into(), title: "Private".into(), status: "accepted".into(), ..Default::default() }).unwrap();
    let ok = json!({"kind":"finding","title":"Fine"});
    let with = |field: &str, v: Value| {
        let mut it = ok.clone();
        it[field] = v;
        json!([it])
    };
    let too_many: Vec<Value> = (0..25).map(|i| json!({"kind":"question","title":format!("Q{i}")})).collect();
    let cases = [
        ("null", Value::Null),
        ("positional", json!([["finding", "x"]])),
        ("malformed", with("kind", json!(["finding"]))),
        ("nullbasis", with("basis", Value::Null)),
        ("nul", with("evidence", json!("x\0y"))),
        ("combined", json!([{"kind":"finding","title":"x","source":"測".repeat(9000),"evidence":"𐐀".repeat(9001)}])),
        ("aftervalid", json!([ok,{"kind":"observation","title":"x","basis":"inferred"}])),
        ("padded", with("title", json!(format!(" {}", "𐐀".repeat(200))))),
        ("invalidrel", with("relations", json!([{"relation":"tests","target":"k-aaaaaaaaaa","status":"approved"}]))),
        ("positionalrel", with("relations", json!([["supports","k-aaaaaaaaaa"]]))),
        ("manyrel", json!([ok, {"kind":"finding","title":"related","relations":vec![json!({"relation":"supports","target":"#1"}); 9]}])),
        ("plus", json!([ok,{"kind":"finding","title":"x","relations":[{"relation":"supports","target":"#+1"}]}])),
        ("leadingzero", json!([ok,{"kind":"finding","title":"x","relations":[{"relation":"supports","target":"#01"}]}])),
        ("kind", with("kind", json!("decision"))),
        ("kind2", with("kind", json!("vision"))),
        ("title", with("title", json!("x".repeat(201)))),
        ("empty", with("title", json!("  "))),
        ("body", with("body", json!("x".repeat(20_001)))),
        ("source", with("source", json!("x".repeat(20_001)))),
        ("status", with("status", json!("accepted"))),
        ("author", with("author", json!("user"))),
        ("basis", with("basis", json!("proven"))),
        ("hyp", json!([{"kind":"hypothesis","title":"h","basis":"observed","evidence":"x"}])),
        ("noevidence", with("basis", json!("observed"))),
        ("relation", with("relations", json!([{"relation":"owns","target":"#1"}]))),
        ("selfref", with("relations", json!([{"relation":"supports","target":"#1"}]))),
        ("outofrange", with("relations", json!([{"relation":"supports","target":"#5"}]))),
        ("foreign", with("relations", json!([{"relation":"supports","target":foreign.id}]))),
        ("unknownid", with("relations", json!([{"relation":"supports","target":"k-zzzzzzzzzz"}]))),
        ("notarray", json!({"kind":"finding"})),
        ("toomany", Value::Array(too_many)),
    ];
    let run = f.run("r-aaaaaaaaba");
    for (name, k) in &cases {
        f.write(&run, &format!("{name}.json"), &f.report(&run, "final", Some(k.clone())));
    }
    // knowledge needs schema v2
    f.write(&run, "v1.json", &json!({"schema":"agentboard.report.v1","run_id":run,"task_id":f.task,"report_type":"final","summary":"s","knowledge":[ok]}));
    f.ingest(&run);
    for name in cases.iter().map(|c| c.0).chain(["v1"]) {
        let (valid, reason) = f.verdict(&run, &format!("{name}.json"));
        assert!(!valid && reason.is_some(), "{name} accepted");
    }
    assert!(f.b.knowledge_search(&f.p, "", None, None, 200, 0).unwrap().is_empty(), "no proposal from a rejected report");
    assert_eq!(f.b.knowledge_search(&other, "", None, None, 200, 0).unwrap().len(), 1);
    // exactly 24 items is fine
    let max: Vec<Value> = (0..24).map(|i| json!({"kind":"unknown","title":format!("U{i}")})).collect();
    f.write(&run, "max.json", &f.report(&run, "progress", Some(Value::Array(max))));
    f.ingest(&run);
    assert!(f.verdict(&run, "max.json").0);
    assert_eq!(f.all().len(), 24);
}

#[test]
fn reingesting_the_same_run_output_never_duplicates_proposals() {
    let f = Fx::new(TaskType::Research);
    let run = f.run("r-aaaaaaaaca");
    f.write(&run, "1.json", &f.report(&run, "progress", Some(items())));
    f.ingest(&run);
    f.ingest(&run);
    assert_eq!(f.all().len(), 6);
    // the same items again in a later report of the same run, and a forgotten report row
    f.write(&run, "2.json", &f.report(&run, "final", Some(items())));
    f.ingest(&run);
    f.b.conn.execute("DELETE FROM reports WHERE run_id=? AND source_file='2.json'", [&run]).unwrap();
    f.ingest(&run);
    assert_eq!(f.all().len(), 6);
    assert_eq!(f.b.knowledge_extractions(&f.p, Some(&run), None).unwrap().len(), 6);
    // another run with the same content is separate provenance
    let second = f.run("r-aaaaaaaacb");
    f.write(&second, "1.json", &f.report(&second, "final", Some(json!([items()[3].clone()]))));
    f.ingest(&second);
    assert_eq!(f.all().len(), 7);
    assert!(f.all().iter().all(|n| n.data.status == "proposed"));
}

#[test]
fn a_forged_run_cannot_rebind_report_output_or_knowledge() {
    let f = Fx::new(TaskType::Research);
    let run = f.run("r-aaaaaaaaaa");
    let other = f.b.create_project(&owner(), "Other", "", "").unwrap().id;
    let task = f.b.create_task(&owner(), &NewTask { project_id: other.clone(), title: "Theirs".into(), ..Default::default() }).unwrap();
    let mut forged = f.b.get_run(&run).unwrap();
    forged.project_id = other.clone();
    forged.task_id = task.id.clone();
    let mut report = f.report(&run, "final", Some(items()));
    report["task_id"] = json!(task.id);
    f.write(&run, "forged.json", &report);
    assert!(f.b.ingest_run_output(&forged).is_err());
    assert!(f.b.list_reports(&task.id).unwrap().is_empty());
    f.ingest(&run);
    assert!(!f.verdict(&run, "forged.json").0);
    assert!(f.b.knowledge_extractions(&other, None, None).unwrap().is_empty());
    assert!(f.all().is_empty());
}

#[test]
fn report_limits_count_unicode_scalars_and_reject_duplicate_keys_and_invalid_utf8() {
    let f = Fx::new(TaskType::Research);
    let run = f.run("r-aaaaaaaaaa");
    let valid = json!([
        {"kind":"observation","title":"𐐀".repeat(200),"body":"𐐀".repeat(20000),"source":"測".repeat(9000),
         "evidence":"𐐀".repeat(9000),"basis":"cited",
         "relations":(2..=9).map(|i|json!({"relation":"supports","target":format!("#{i}")})).collect::<Vec<_>>()},
        {"kind":"question","title":"Q2"}, {"kind":"question","title":"Q3"},
        {"kind":"question","title":"Q4"}, {"kind":"question","title":"Q5"},
        {"kind":"question","title":"Q6"}, {"kind":"question","title":"Q7"},
        {"kind":"question","title":"Q8"}, {"kind":"question","title":"Q9"}
    ]);
    let report = f.report(&run, "progress", Some(valid));
    f.write(&run, "valid.json", &report);
    let path = f.b.run_out_dir(&run).join("reports");
    let duplicate = report.to_string().replace("\"kind\":\"observation\"", "\"kind\":\"vision\",\"kind\":\"observation\"");
    std::fs::write(path.join("duplicate.json"), duplicate).unwrap();
    let mut invalid = report.to_string().into_bytes();
    let index = invalid.iter().position(|b| !b.is_ascii()).unwrap();
    invalid[index] = 0xff;
    std::fs::write(path.join("invalid.json"), invalid).unwrap();
    f.ingest(&run);
    assert!(!f.verdict(&run, "duplicate.json").0);
    assert!(!f.verdict(&run, "invalid.json").0);
    assert!(f.verdict(&run, "valid.json").0);
    let rows = f.b.knowledge_extractions(&f.p, Some(&run), None).unwrap();
    let obs = rows.iter().find(|e| e.item_index == 1).unwrap();
    assert_eq!(obs.evidence, "𐐀".repeat(9000));
    assert_eq!(obs.relations.len(), 8);
    assert_eq!(f.edges(), 0);
}

#[test]
fn interrupted_extraction_rolls_back_the_report_and_all_earlier_items() {
    let f = Fx::new(TaskType::Research);
    let run = f.run("r-aaaaaaaaaa");
    f.write(&run, "final.json", &f.report(&run, "final", Some(items())));
    f.b.conn.execute_batch("CREATE TEMP TRIGGER fail_second BEFORE INSERT ON knowledge_extractions
        WHEN NEW.item_index=2 BEGIN SELECT RAISE(ABORT, 'interrupted'); END;").unwrap();
    assert!(f.b.ingest_run_output(&f.b.get_run(&run).unwrap()).is_err());
    assert!(f.all().is_empty());
    assert!(f.b.list_reports_for_run(&run).unwrap().is_empty());
    assert!(f.b.knowledge_extractions(&f.p, None, None).unwrap().is_empty());
    f.b.conn.execute_batch("DROP TRIGGER fail_second").unwrap();
    f.ingest(&run);
    assert!(f.verdict(&run, "final.json").0);
    assert_eq!(f.all().len(), 6);
}

const SESSION: &str = "o-aaaaaaaaaa";

fn advisory(f: &Fx, project: &str, id: &str, kind: &str) {
    f.b.conn.execute(
        "INSERT INTO advisory_runs(id,project_id,kind,status,tmux_session,dir,created_by,created_at)
         VALUES (?,?,?,'running','ab-test','/tmp','test','now')",
        [id, project, kind],
    ).unwrap();
}

fn exchange(f: &Fx, worker: bool, session: &str, request: Value) -> Value {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("b.sock");
    let stop = Arc::new(AtomicBool::new(false));
    let serve = if worker { bridge::serve_worker } else { bridge::serve_for_session };
    let server = serve(f.b.cfg.clone(), f.p.clone(), socket, Arc::clone(&stop), session.into()).unwrap();
    let fd = std::fs::File::open(dir.path()).unwrap();
    let stream = UnixStream::connect(format!("/proc/self/fd/{}/b.sock", fd.as_raw_fd())).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut reader = BufReader::new(stream);
    writeln!(reader.get_mut(), "{request}").unwrap();
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    drop(reader);
    stop.store(true, Ordering::Relaxed);
    server.join().unwrap();
    serde_json::from_str(&line).unwrap()
}

#[test]
fn orchestrator_batches_are_proposals_scoped_atomic_and_idempotent() {
    let f = Fx::new(TaskType::Research);
    advisory(&f, &f.p, SESSION, "orchestrator");
    let call = |args: Value| exchange(&f, false, SESSION, json!({"op": "knowledge_propose_batch", "args": args}));
    let other = f.b.create_project(&owner(), "Other", "", "").unwrap().id;
    let foreign = f.b.knowledge_create(&owner(), &other, KnowledgeDraft { kind: "finding".into(), title: "Private".into(), status: "accepted".into(), ..Default::default() }).unwrap();
    let foreign_task = f.b.create_task(&owner(), &NewTask { project_id: other.clone(), title: "Theirs".into(), ..Default::default() }).unwrap().id;
    let batch = json!({"items": items(), "task_id": f.task, "note": "We agreed the oscillator is the suspect"});
    for (field, value) in [("status", json!("accepted")), ("project_id", json!(other)), ("author", json!("user"))] {
        let mut a = batch.clone();
        a[field] = value;
        let r = call(a);
        assert_eq!((r["ok"].as_bool(), r["kind"].as_str()), (Some(false), Some("approval_required")), "{field}: {r}");
    }
    let mut a = batch.clone();
    a["items"][0]["status"] = json!("accepted");
    assert_eq!(call(a)["ok"], false);
    let mut a = batch.clone();
    a["items"][5]["relations"] = json!([{"relation":"supports","target":foreign.id}]);
    assert_eq!(call(a)["ok"], false, "a target of another project");
    let mut a = batch.clone();
    a["task_id"] = json!(foreign_task);
    assert_eq!(call(a)["ok"], false, "a task of another project");
    assert_eq!(call(json!({"items": []}))["ok"], false);
    assert_eq!(call(json!({"items": items(), "note": "𐐀".repeat(501)}))["ok"], false);
    assert_eq!(call(json!({"items": items(), "task_id": null}))["ok"], false);
    assert_eq!(call(json!([items()]))["ok"], false, "positional batch arguments are not accepted");
    assert_eq!(call(json!({"items": [{"kind":"finding","title":"x"}, {"kind":"source","title":"y","basis":"cited"}]}))["ok"], false);
    assert!(f.all().is_empty(), "refused batches leave nothing behind");

    let r = call(batch.clone());
    assert_eq!(r["ok"], true, "{r}");
    let created = r["result"]["proposals"].as_array().unwrap();
    assert_eq!(created.len(), 6);
    assert!(created.iter().all(|c| c["duplicate"] == false));
    let again = call(batch.clone());
    assert!(again["result"]["proposals"].as_array().unwrap().iter().all(|c| c["duplicate"] == true));
    assert_eq!(again["result"]["proposals"][2]["id"], created[2]["id"]);
    let nodes = f.all();
    assert_eq!(nodes.len(), 6);
    for n in &nodes {
        assert_eq!((n.data.status.as_str(), n.author.as_str()), ("proposed", "orchestrator@bridge"));
        assert!(n.data.source.contains("We agreed the oscillator is the suspect") && n.data.source.contains("not independently verified"), "{}", n.data.source);
    }
    assert_eq!(f.edges(), 0);
    // the core refuses workers and other non-owner actors
    let worker = Actor { kind: "worker".into(), via: "r-aaaaaaaaaa".into() };
    let parsed = serde_json::from_value(batch.clone()).unwrap();
    assert!(f.b.knowledge_propose_batch(&worker, &f.p, Some(SESSION), parsed).is_err());
    let mut invalid_retry = batch.clone();
    invalid_retry["task_id"] = json!(foreign_task);
    assert_eq!(call(invalid_retry)["ok"], false, "deduplication cannot bypass task isolation");
    let mut other_target = batch.clone();
    other_target["items"][0]["title"] = json!("A different observation");
    let changed = call(other_target);
    let changed = &changed["result"]["proposals"];
    assert_ne!(changed[1]["id"], created[1]["id"], "#1 now refers to different content");
    assert_eq!(changed[2]["id"], created[2]["id"], "unrelated claims still deduplicate");
    let extractions = f.b.knowledge_extractions(&f.p, None, Some(SESSION)).unwrap();
    let hyp = extractions.iter().find(|e| changed[1]["id"].as_str() == Some(e.node_id.as_str())).unwrap();
    assert_eq!(hyp.relations[0].target_id.as_deref(), changed[0]["id"].as_str());
    let second = f.b.create_task(&owner(), &NewTask { project_id: f.p.clone(), title: "Follow-up".into(), ..Default::default() }).unwrap();
    let another_task = call(json!({"task_id": second.id, "items": [items()[2].clone()]}));
    let id = another_task["result"]["proposals"][0]["id"].as_str().unwrap();
    assert_ne!(Some(id), created[2]["id"].as_str());
    assert_eq!(f.b.knowledge_get(&f.p, id).unwrap().data.task_id, Some(second.id));
    assert_eq!(f.edges(), 0);
}

#[test]
fn the_session_socket_records_the_host_session_and_workers_cannot_batch() {
    let f = Fx::new(TaskType::Research);
    advisory(&f, &f.p, SESSION, "orchestrator");
    let other = f.b.create_project(&owner(), "Other", "", "").unwrap().id;
    advisory(&f, &other, "o-bbbbbbbbbb", "orchestrator");
    advisory(&f, &f.p, "o-cccccccccc", "challenge");
    let req = json!({"op":"knowledge_propose_batch","args":{"items":[{"kind":"question","title":"Is the fixture stable?"}]}});
    assert_eq!(bridge::handle(&f.b, &f.p, &req)["ok"], false, "no host session");
    assert_eq!(exchange(&f, true, SESSION, req.clone())["ok"], false);
    for id in ["o-bbbbbbbbbb", "o-cccccccccc", "o-dddddddddd"] {
        assert_eq!(exchange(&f, false, id, req.clone())["ok"], false, "{id}");
    }
    for field in ["session", "advisory_id", "project_id", "run_id", "report_id"] {
        let mut forged = req.clone();
        forged["args"][field] = json!("o-bbbbbbbbbb");
        assert_eq!(exchange(&f, false, SESSION, forged)["ok"], false);
    }
    assert!(f.all().is_empty());
    let r = exchange(&f, false, SESSION, req);
    assert_eq!(r["ok"], true, "{r}");
    let rows = f.b.knowledge_extractions(&f.p, None, Some(SESSION)).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].origin, "advisory");
    assert!(f.b.knowledge_get(&f.p, &rows[0].node_id).unwrap().data.source.contains(&format!("Orchestrator session {SESSION}")));
    assert!(f.b.knowledge_extractions(&other, None, Some(SESSION)).unwrap().is_empty());
    assert!(f.b.context_history(&f.p, SESSION).unwrap().is_empty());
    // Repeating the conversation in a new host session has distinct provenance.
    f.b.conn.execute("UPDATE advisory_runs SET status='exited' WHERE id=?", [SESSION]).unwrap();
    let next = "o-eeeeeeeeee";
    advisory(&f, &f.p, next, "orchestrator");
    let second = exchange(&f, false, next, json!({"op":"knowledge_propose_batch","args":{"items":[{"kind":"question","title":"Is the fixture stable?"}]}}));
    assert_eq!(second["result"]["proposals"][0]["duplicate"], false);
    let latest = f.b.knowledge_extractions(&f.p, None, Some(next)).unwrap();
    assert_ne!(latest[0].node_id, rows[0].node_id);
    assert_eq!(latest[0].advisory_id.as_deref(), Some(next));
}

#[test]
fn a_report_hands_in_blocks_and_a_later_one_refines_them() {
    let f = Fx::new(TaskType::Research);
    let run = f.run("r-aaaaaaaaaa");
    let send = |file: &str, blocks: Value| {
        let mut r = f.report(&run, "progress", None);
        r["blocks"] = blocks;
        f.write(&run, file, &r);
        f.ingest(&run);
        f.verdict(&run, file)
    };
    let imu = json!({"direction":"Wristband","part":"Signal","title":"IMU","gives":"hand motion"});
    assert!(send("1.json", json!([imu, {"direction":"Wristband","part":"Form","title":"Ring"}])).0);
    let mut better = imu.clone();
    better["stage"] = "researched".into();
    let (valid, why) = send("2.json", json!([better]));
    assert!(!valid && why.unwrap().contains("needs evidence"));
    better["evidence"] = "datasheet".into();
    assert!(send("3.json", json!([better])).0);
    let blocks = f.b.list_blocks(&f.p).unwrap();
    assert_eq!(blocks.iter().map(|b| b.part.as_str()).collect::<Vec<_>>(), ["Signal", "Form"], "in the order of the report, also within one millisecond");
    assert_eq!((blocks[0].data.stage.as_str(), blocks[0].created_by.as_str()), ("researched", "worker@r-aaaaaaaaaa"));
    // a later report that names only the block takes nothing away
    assert!(send("3b.json", json!([{"direction":"Wristband","part":"Signal","title":"imu","effort":"5 EUR"}])).0);
    let kept = f.b.get_block(&blocks[0].id).unwrap().data;
    assert_eq!((kept.gives.as_str(), kept.stage.as_str(), kept.evidence.as_str(), kept.effort.as_str()), ("hand motion", "researched", "datasheet", "5 EUR"));
    // the seventh option is noted, the report itself still counts
    assert!(send("4.json", (0..6).map(|i| json!({"direction":"Wristband","part":"Signal","title":format!("Sensor {i}")})).collect()).0);
    assert_eq!(f.b.list_blocks(&f.p).unwrap().len(), 7);
    assert!(f.b.list_events(Some(&f.p), None, None, 50, 0).unwrap().iter().any(|e| e.kind == "block.skipped"));
    let mut choosing = imu;
    choosing["choice"] = "picked".into();
    assert!(!send("5.json", json!([choosing])).0, "only the owner picks");
}
