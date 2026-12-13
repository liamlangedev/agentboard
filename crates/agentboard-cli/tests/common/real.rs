//! Helpers for tests that run the REAL omp (scripted by omp's own mock provider, no model call, fake
//! login, no network) through AgentBoard's production start. Skipped when omp is not installed.
#![allow(dead_code)]

use super::Scratch;
use agentboard_core::cage::CagePlan;
use agentboard_core::{omp, Board, Config};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const FAKE_TOKEN: &str = "fake-token-for-test-only-0123456789";

pub fn real_omp() -> Option<PathBuf> {
    omp::resolve_binary(&Config::default()).ok()
}

/// A scratch board that uses the real omp with a fake login and no network.
pub fn scratch(tag: &str, bin: &Path) -> Scratch {
    scratch_autostart(tag, bin, false)
}

/// Like [`scratch`], with the configured autostart message switched on or off.
pub fn scratch_autostart(tag: &str, bin: &Path, autostart: bool) -> Scratch {
    let s = Scratch::new(tag, "");
    let d = s.path();
    std::fs::write(
        d.join("config.toml"),
        format!(
            "{}[omp]\nbinary = \"{}\"\nmodel = \"openai-codex/gpt-6-luna\"\ncredential_command = [\"/bin/sh\", \"-c\", \"echo {FAKE_TOKEN}\"]\nautostart = {autostart}\n[cage]\nnetwork = false\n",
            std::fs::read_to_string(d.join("config.toml")).unwrap(),
            bin.display()
        ),
    )
    .unwrap();
    s
}

/// Kills the tmux server of that socket name when dropped.
pub struct Kill(pub String);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = Command::new("tmux").args(["-L", &self.0, "kill-server"]).output();
    }
}

pub fn events_of(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("output/events.jsonl")).unwrap_or_default()
}

pub fn count(text: &str, kind: &str) -> usize {
    text.lines().filter(|l| l.contains(&format!("\"kind\":\"{kind}\""))).count()
}

pub fn wait_until(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    for _ in 0..secs * 4 {
        if f() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    false
}

/// Everything omp has written to the session logs below `dir` so far.
pub fn session_text(dir: &Path) -> String {
    let mut out = String::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            out.push_str(&session_text(&p));
        } else if p.extension().is_some_and(|x| x == "jsonl") {
            out.push_str(&std::fs::read_to_string(&p).unwrap_or_default());
        }
    }
    out
}

/// The standard scripted provider: a handler body (`ctx` is the model request) returning the next
/// assistant message. `LOGGED` makes it also write each request to /agentboard/artifacts/probe.jsonl.
pub fn scripted_provider(handler_body: &str) -> String {
    format!(
        r#"
import {{ createMockModel }} from "@oh-my-pi/pi-ai/providers/mock";
import * as fs from "node:fs";
const log = (o: any) => {{ try {{ fs.appendFileSync("/agentboard/artifacts/probe.jsonl", JSON.stringify(o) + "\n"); }} catch {{}} }};
export default function (pi: any) {{
  const mock = createMockModel({{
    id: "scripted", provider: "agentboard-fake",
    handler: (ctx: any) => {{
      const all = JSON.stringify(ctx.messages);
      let lastUser = -1;
      ctx.messages.forEach((m: any, i: number) => {{ if (m.role === "user") lastUser = i; }});
      const lastText = JSON.stringify(ctx.messages[lastUser] ?? "");
      const step = ctx.messages.slice(lastUser + 1).filter((m: any) => m.role === "toolResult").length;
      {handler_body}
    }},
  }});
  pi.registerProvider("agentboard-fake", {{
    baseUrl: "https://fake.invalid/", apiKey: "unused", api: "agentboard-fake-api",
    streamSimple: (model: any, context: any, options: any) => mock.stream(model, context, options),
    models: [{{ id: "scripted", name: "Scripted", reasoning: false, input: ["text"], cost: {{ input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }}, contextWindow: 100000, maxTokens: 8000 }}],
  }});
}}
"#
    )
}

/// Start a real omp inside the cage of `run` (same bwrap arguments and command line as the production
/// start, but with the scripted provider and without the login launcher), in a tmux session of its own
/// on `socket`. `argv` is the omp command line without the launcher.
pub fn launch_scripted(s: &Scratch, b: &Board, run: &str, fake: &str, socket: &str, argv: Vec<String>) {
    let run_row = b.get_run(run).unwrap();
    let plan: CagePlan = serde_json::from_value(run_row.permissions.clone()).unwrap();
    let fixture = s.path().join(format!("fixture-{socket}"));
    std::fs::create_dir_all(&fixture).unwrap();
    std::fs::write(fixture.join("fake.ts"), fake).unwrap();
    let mut argv = argv;
    let m = argv.iter().position(|a| a == "--model").unwrap();
    argv[m + 1] = "agentboard-fake/scripted".into();
    let e = argv.iter().position(|a| a == "-e").unwrap();
    argv.splice(e + 2..e + 2, ["-e".to_string(), "/opt/fixture/fake.ts".to_string()]);
    let mut cmd: Vec<String> = vec![b.cfg.cage.bwrap.display().to_string()];
    cmd.extend(b.cage_args(&run_row, &plan).unwrap().iter().map(|a| a.to_string_lossy().to_string()));
    cmd.extend(["--ro-bind".into(), fixture.display().to_string(), "/opt/fixture".into()]);
    cmd.extend(argv);
    let quoted: Vec<String> = cmd.iter().map(|a| format!("'{}'", a.replace('\'', "'\\''"))).collect();
    let started = Command::new("tmux").args(["-L", socket, "new-session", "-d", "-x", "120", "-y", "40", "-s", "turn", &quoted.join(" ")]).output().unwrap();
    assert!(started.status.success(), "{}", String::from_utf8_lossy(&started.stderr));
}

/// A production start (cage, extension, command line) that is ended before the scripted run; then the real
/// omp runs inside the same cage with the scripted provider added. The run counts as live again (the
/// scripted omp is its worker; nobody ingests its output but the test). Returns the board, the run, its
/// event file, the guard that kills the tmux server of the scripted run, and the socket name.
pub fn start_scripted_worker(s: &Scratch, fake: &str) -> (Board, String, PathBuf, Kill, String) {
    let task = s.ready_task();
    let start = ["--json", "--actor", "user", "run", "start", &task, "--harness", "omp", "--no-terminal"];
    assert!(s.detached(&start).status.success());
    let run = s.runs()[0]["id"].as_str().unwrap().to_owned();
    assert!(s.wait_status(&run, &["waiting_for_user"], 150), "status {}", s.run_status(&run));
    let stop = ["--json", "--actor", "user", "run", "stop", &run];
    assert!(s.detached(&stop).status.success());
    assert!(s.wait_status(&run, &["exited", "failed", "interrupted"], 30));
    let b = s.board();
    let run_row = b.get_run(&run).unwrap();
    let plan: CagePlan = serde_json::from_value(run_row.permissions.clone()).unwrap();
    let (mut argv, _) = b.agent_command(&run_row, &plan).unwrap();
    argv.drain(..6); // the login launcher
    let socket = format!("{}-turn", s.socket);
    let kill = Kill(socket.clone());
    b.conn.execute("UPDATE runs SET status='running' WHERE id=?", [&run]).unwrap();
    let events = s.run_dir(&run).join("output/events.jsonl");
    let before = std::fs::read_to_string(&events).map(|t| count(&t, "session_start")).unwrap_or(0);
    launch_scripted(s, &b, &run, fake, &socket, argv);
    assert!(wait_until(150, || std::fs::read_to_string(&events).map(|t| count(&t, "session_start") > before).unwrap_or(false)), "the real omp did not start");
    (b, run, events, kill, socket)
}

/// Type `text` into the scripted omp until its next turn really begins (the first keys can be lost while
/// omp is still drawing its screen).
pub fn type_until_turn(socket: &str, events: &Path, text: &str) {
    let before = std::fs::read_to_string(events).map(|t| count(&t, "agent_start")).unwrap_or(0);
    for _ in 0..4 {
        Command::new("tmux").args(["-L", socket, "send-keys", "-t", "turn", text, "Enter"]).output().unwrap();
        if wait_until(10, || std::fs::read_to_string(events).map(|t| count(&t, "agent_start") > before).unwrap_or(false)) {
            return;
        }
    }
    panic!("omp never started a turn for {text:?}: {}", std::fs::read_to_string(events).unwrap_or_default());
}

pub fn press(socket: &str, key: &str) {
    Command::new("tmux").args(["-L", socket, "send-keys", "-t", "turn", key]).output().unwrap();
}
