mod common;

use common::Scratch;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdout, Command, Stdio};

fn id(record: Value) -> String {
    record["id"].as_str().unwrap().to_owned()
}

fn demo_task(s: &Scratch, project: &str) -> String {
    id(s.create(&["task", "create", project, "Calibrate sensor", "--description", "Measure drift", "--inputs", "Thermal log"]))
}

#[test]
fn task_views_keep_the_classic_default_and_offer_individual_fields() {
    let s = Scratch::new("external-views", "");
    let p = id(s.create(&["project", "create", "Lab"]));
    let t = demo_task(&s, &p);
    let view = |name| s.create(&["task", "show", &t, "--view", name]);
    let brief = view("brief");
    assert_eq!(brief["task"]["id"], t);
    assert!(brief["preview"]["description"].to_string().contains("Measure drift"));
    assert_eq!(view("description")["description"], "Measure drift");
    assert_eq!(view("inputs")["inputs"], "Thermal log");
    assert_eq!(view("full"), s.create(&["task", "show", &t]));
}

struct Mcp {
    child: Child,
    stdout: BufReader<ChildStdout>,
    seq: u64,
}

impl Mcp {
    fn start(s: &Scratch, project: &str, flags: &[&str]) -> Self {
        Self::spawn(s.command(&["--actor", "user", "mcp", "--project", project]).args(flags))
    }

    fn spawn(command: &mut Command) -> Self {
        let mut child = command.env_remove("CLAUDE_PROJECT_DIR")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut server = Self { child, stdout, seq: 0 };
        let init = server.request("initialize", json!({
            "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name":"demo", "version":"1"}
        }));
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18", "{init}");
        server.send(json!({"jsonrpc":"2.0", "method":"notifications/initialized"}));
        server
    }

    fn send(&mut self, message: Value) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{message}").unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.seq += 1;
        self.send(json!({"jsonrpc":"2.0", "id":self.seq, "method":method, "params":params}));
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{method}: {e}: {line}"));
        assert_eq!(reply["id"], self.seq, "{reply}");
        reply
    }

    fn call(&mut self, name: &str, args: Value) -> Value {
        self.request("tools/call", json!({"name":name, "arguments":args}))
    }

    fn ok(&mut self, name: &str, args: Value) -> String {
        let reply = self.call(name, args);
        assert!(reply["error"].is_null() && reply["result"]["isError"] != true, "{name}: {reply}");
        reply["result"]["content"].to_string()
    }

    fn denied(&mut self, name: &str, args: Value) {
        let reply = self.call(name, args);
        assert!(reply["error"].is_object() || reply["result"]["isError"] == true, "{name}: {reply}");
    }

    fn tools(&mut self) -> String {
        self.request("tools/list", json!({}))["result"].to_string()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        self.child.wait().unwrap();
    }
}

fn finding(s: &Scratch, project: &str, title: &str, task: Option<&str>) -> String {
    let mut args = vec!["--json", "--actor", "user", "knowledge", "create", project, "finding", title, "--body", title, "--status", "accepted"];
    if let Some(t) = task {
        args.extend(["--task", t]);
    }
    let out = s.detached(&args);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    id(serde_json::from_slice(&out.stdout).unwrap())
}

#[test]
fn task_scope_filters_reads_including_dependencies_and_knowledge_edges() {
    let s = Scratch::new("external-scope", "");
    let p = id(s.create(&["project", "create", "Lab"]));
    let other = id(s.create(&["project", "create", "ForeignLab"]));
    let t = demo_task(&s, &p);
    let second = id(s.create(&["task", "create", &p, "Check probe"]));
    let sibling = id(s.create(&["task", "create", &p, "HiddenSibling"]));
    let foreign = id(s.create(&["task", "create", &other, "HiddenForeign"]));
    let visible = finding(&s, &p, "Sample visible", Some(&t));
    let hidden = finding(&s, &p, "Sample HiddenSibling", Some(&sibling));
    let global = finding(&s, &p, "Sample HiddenGlobal", None);
    let remote = finding(&s, &other, "Sample HiddenForeign", Some(&foreign));
    for args in [vec!["task", "dep", "add", &t, &sibling], vec!["knowledge", "link", &p, &visible, "relates_to", &hidden]] {
        assert!(s.command(&["--actor", "user"]).args(args).output().unwrap().status.success());
    }

    assert!(!s.detached(&["--actor", "user", "mcp", "--project", &p, "--task", &t, "--task", &foreign]).status.success());
    let mut m = Mcp::start(&s, &p, &["--task", &t, "--task", &second]);
    let tools = m.tools();
    assert!(tools.contains("get_task") && !tools.contains("audit_research"), "{tools}");
    let scoped = |text: String, expected: &str| {
        assert!(text.contains(expected), "missing {expected}: {text}");
        for secret in ["Hidden", "ForeignLab", &sibling, &foreign, &hidden, &global, &remote] {
            assert!(!text.contains(secret), "leaked {secret}: {text}");
        }
    };
    scoped(m.ok("list_projects", json!({})), "Lab");
    scoped(m.ok("get_project_overview", json!({})), "Calibrate sensor");
    scoped(m.ok("get_task", json!({"task_id":second})), "Check probe");
    scoped(m.ok("get_task", json!({"task_id":t})), "Measure drift");
    scoped(m.ok("get_task", json!({"task_id":t,"view":"full"})), "Measure drift");
    scoped(m.ok("get_knowledge", json!({"id":visible})), "Sample visible");
    scoped(m.ok("search_knowledge", json!({"query":"Sample"})), "Sample visible");
    scoped(m.ok("get_context", json!({"task_id":t})), "Sample visible");
    scoped(m.ok("get_context", json!({})), "Sample visible");
    m.denied("get_project_overview", json!({"project_id":other}));
    for (view, wanted, omitted) in [("inputs", "Thermal log", "Measure drift"), ("description", "Measure drift", "Thermal log")] {
        let text = m.ok("get_task", json!({"task_id":t,"view":view}));
        assert!(!text.contains(omitted), "{text}");
        scoped(text, wanted);
    }
    for task in [&sibling, &foreign] {
        for tool in ["get_task", "get_context", "search_knowledge"] {
            m.denied(tool, json!({"task_id":task}));
        }
    }
    for node in [&hidden, &global, &remote] {
        m.denied("get_knowledge", json!({"id":node}));
    }
    m.denied("audit_research", json!({}));
    m.denied("get_context", json!({"role":"orchestrator"}));
    m.denied("get_task", json!({"task_id":t,"view":"other"}));
    m.denied("get_task", json!({"task_id":t,"project_id":other}));
}

#[test]
fn project_scope_is_read_only_by_default_and_survives_unknown_methods() {
    let s = Scratch::new("external-read", "");
    let p = id(s.create(&["project", "create", "Lab"]));
    let other = id(s.create(&["project", "create", "ForeignLab"]));
    let foreign = demo_task(&s, &other);
    finding(&s, &p, "Sample local", None);
    let remote = finding(&s, &other, "Sample foreign", Some(&foreign));
    let mut m = Mcp::start(&s, &p, &[]);
    assert_eq!(m.request("demo/unknown", json!({}))["error"]["code"], -32601);
    let tools = m.tools();
    assert!(tools.contains("audit_research") && !tools.contains("create_task") && !tools.contains("propose_knowledge"), "{tools}");
    let projects = m.ok("list_projects", json!({}));
    assert!(projects.contains("Lab") && !projects.contains("ForeignLab"), "{projects}");
    m.denied("get_task", json!({"task_id":foreign}));
    m.denied("get_knowledge", json!({"id":remote}));
    let audit = m.ok("audit_research", json!({}));
    assert!(audit.contains("issues_total") && !audit.contains("Sample foreign"));
    let context = m.ok("get_context", json!({"role":"reviewer"}));
    assert!(context.contains("reviewer") && !context.contains("Sample foreign"));
    let results = m.ok("search_knowledge", json!({"query":"Sample"}));
    assert!(results.contains("Sample local") && !results.contains("Sample foreign"), "{results}");
    m.denied("create_task", json!({"title":"Forbidden"}));
    m.denied("propose_knowledge", json!({"kind":"finding","title":"Forbidden"}));
}

#[test]
fn enabling_proposals_never_grants_owner_rights_or_promotes_status() {
    let s = Scratch::new("external-write", "");
    let p = id(s.create(&["project", "create", "Lab"]));
    let t = demo_task(&s, &p);
    let sibling = id(s.create(&["task", "create", &p, "Other probe"]));
    {
        let mut m = Mcp::start(&s, &p, &["--allow-proposals", "--task", &t]);
        let tools = m.tools();
        assert!(tools.contains("propose_knowledge") && !tools.contains("create_task"), "{tools}");
        m.denied("create_task", json!({"title":"Forbidden"}));
        m.denied("propose_knowledge", json!({"kind":"finding","title":"Unbound"}));
        m.denied("propose_knowledge", json!({"kind":"finding","title":"Outside","task_id":sibling}));
        m.denied("propose_knowledge", json!({"kind":"finding","title":"Promoted","task_id":t,"status":"accepted"}));
        m.ok("propose_knowledge", json!({"kind":"finding","title":"Drift observed","task_id":t}));
        assert!(!m.ok("get_context", json!({})).contains("Drift observed"));
        assert!(m.ok("search_knowledge", json!({})).contains("Drift observed"));
    }
    let review = s.create(&["knowledge", "review", &p]).to_string();
    assert!(review.contains("Drift observed") && review.contains(&t) && review.contains("proposed"), "{review}");
    assert!(!s.create(&["knowledge", "list", &p]).to_string().contains("Promoted"));
    let mut m = Mcp::start(&s, &p, &["--allow-proposals"]);
    let tools = m.tools();
    assert!(tools.contains("create_task"), "{tools}");
    for (name, args) in [
        ("move_task", json!({"task_id":t,"status":"ready"})),
        ("start_run", json!({"task_id":t})),
        ("approve_review", json!({"task_id":t})),
        ("archive_project", json!({"project_id":p})),
    ] {
        assert!(!tools.contains(name), "{tools}");
        m.denied(name, args);
    }
    m.denied("create_task", json!({"title":"Promoted","status":"ready"}));
    m.denied("create_task", json!({"title":"Forbidden","ready":true}));
    m.ok("create_task", json!({"title":"Repeat measurements"}));
    let backlog = s.create(&["task", "list", &p, "--status", "backlog"]).to_string();
    assert!(backlog.contains("Repeat measurements") && backlog.contains(&t), "{backlog}");
    let tasks = s.create(&["task", "list", &p]).to_string();
    assert!(!tasks.contains("Promoted") && !tasks.contains("Forbidden"), "{tasks}");
}

#[test]
fn an_unpinned_server_takes_the_project_of_its_folder_and_stays_usable_without_one() {
    let s = Scratch::new("external-folder", "");
    let p = id(s.create(&["project", "create", "Lab", "--goal", "Map the drift"]));
    s.create(&["project", "create", "ForeignLab"]);
    let work = s.path().join("work");
    s.register_folder(&p, &work);
    let start = |dir: &std::path::Path| Mcp::spawn(s.command(&["mcp", "--allow-proposals"]).current_dir(dir));
    let mut m = start(&work);
    assert!(m.ok("list_projects", json!({})).contains(&p));
    assert!(m.ok("get_compass", json!({})).contains("Map the drift"));

    // the quote rule holds here too, and the record is not the owner's
    for section in ["fixed", "rejected"] {
        m.denied("record_compass", json!({"section":section,"text":"No radar"}));
    }
    m.denied("record_compass", json!({"section":"idea","text":"x","actor":"user"}));
    m.ok("record_compass", json!({"section":"idea","text":"Try lidar"}));
    m.ok("record_compass", json!({"section":"rejected","text":"No radar","quote":"radar is out"}));
    assert!(m.ok("get_compass", json!({})).contains("No radar") && m.ok("get_compass", json!({"full":true})).contains("radar is out"));
    m.ok("record_block", json!({"direction":"Wristband","part":"Signal","title":"IMU"}));
    assert!(m.ok("list_blocks", json!({})).contains("IMU"));
    let entries = s.create(&["compass", "show", &p])["entries"].clone();
    assert!(entries.as_array().unwrap().iter().all(|e| e["created_by"] == "orchestrator@mcp"), "{entries}");

    let mut outside = start(s.path());
    assert!(outside.tools().contains("get_compass"));
    let answer = outside.call("get_compass", json!({}));
    assert!(answer["result"]["isError"] == true && answer.to_string().contains("add-folder") && !answer.to_string().contains("Lab"), "{answer}");

    let second = id(s.create(&["project", "create", "Bench"]));
    s.register_folder(&second, &work);
    let answer = start(&work).call("get_project_overview", json!({}));
    assert!(answer["result"]["isError"] == true && answer.to_string().contains(&p) && answer.to_string().contains(&second), "{answer}");
}

#[test]
fn card_limited_access_sees_only_compass_points_of_its_cards() {
    let s = Scratch::new("external-compass", "");
    let p = id(s.create(&["project", "create", "Lab", "--goal", "HiddenGoal"]));
    let t = demo_task(&s, &p);
    s.create(&["compass", "add", &p, "next", "Repeat at 40 degrees", "--ref", &t]);
    s.create(&["compass", "add", &p, "next", "HiddenPlan"]);
    let mut m = Mcp::start(&s, &p, &["--allow-proposals", "--task", &t]);
    let text = m.ok("get_compass", json!({}));
    assert!(text.contains("Repeat at 40 degrees") && text.contains("may have others") && !text.contains("Hidden"), "{text}");
    m.denied("record_compass", json!({"section":"idea","text":"x"}));
}
