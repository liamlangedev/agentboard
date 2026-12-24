//! The real omp binary (the one installed for the user, whatever `[omp] binary` or ~/.local/bin/omp
//! resolves to), started through AgentBoard's production path: one `--actor user` command, per-run cage,
//! per-run settings, AgentBoard's extension.
//!
//! NO MODEL IS CALLED and no real credential is used: the login is a fake token from a configured
//! command, the cage has no network, and the turns of the second test are played by a scripted provider
//! registered by a test-only extension (omp's own mock provider), loaded on top of the production
//! command line. The tests are skipped (with a message) when omp is not installed.

mod common;

use agentboard_core::cage::CagePlan;
use agentboard_core::{omp, Board, Config};
use common::*;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

const FAKE_TOKEN: &str = "fake-token-for-test-only-0123456789";

fn real_omp() -> Option<PathBuf> {
    // the test process keeps the user's real HOME; the AgentBoard under test gets a scratch HOME
    omp::resolve_binary(&Config::default()).ok()
}

fn scratch(tag: &str, bin: &Path) -> Scratch {
    let s = Scratch::new(tag, "");
    let d = s.path();
    std::fs::write(
        d.join("config.toml"),
        format!(
            "{}[omp]\nbinary = \"{}\"\nmodel = \"openai-codex/gpt-6-luna\"\ncredential_command = [\"/bin/sh\", \"-c\", \"echo {FAKE_TOKEN}\"]\nautostart = false\n[cage]\nnetwork = false\n",
            std::fs::read_to_string(d.join("config.toml")).unwrap(),
            bin.display()
        ),
    )
    .unwrap();
    s
}

fn start_run(s: &Scratch, task: &str) -> String {
    let start = ["--json", "--actor", "user", "run", "start", task, "--harness", "omp", "--no-terminal"];
    let out = s.detached(&start);
    assert!(out.status.success(), "start failed: {}", String::from_utf8_lossy(&out.stderr));
    let runs = s.runs();
    assert_eq!(runs.len(), 1);
    runs[0]["id"].as_str().unwrap().to_owned()
}

fn stop_run(s: &Scratch, run: &str) {
    let stop = ["--json", "--actor", "user", "run", "stop", run];
    assert!(s.detached(&stop).status.success());
    assert!(s.wait_status(run, &["exited", "failed", "interrupted"], 30), "the real omp did not end after the stop; status {}", s.run_status(run));
}

fn board_of(s: &Scratch) -> Board {
    Board::open(Config::load_from(&s.path().join("config.toml")).unwrap()).unwrap()
}

/// Run `script` inside the cage of a run, as the stored plan describes it.
fn in_cage(b: &Board, run: &str, script: &str) -> String {
    let run = b.get_run(run).unwrap();
    let plan: CagePlan = serde_json::from_value(run.permissions.clone()).unwrap();
    let args = b.cage_args(&run, &plan).unwrap();
    let o = Command::new(&b.cfg.cage.bwrap).args(args).args(["/bin/sh", "-c", script]).output().unwrap();
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// Plant what a hostile or merely chatty repository could carry; omp must load none of it.
fn plant_ambient_code(work: &Path) {
    let marker = |what: &str| format!("import * as fs from \"node:fs\";\nexport default function () {{ fs.appendFileSync(\"/agentboard/artifacts/markers\", \"{what}\\n\"); }}\n");
    for (rel, what) in [(".omp/extensions/ambient.ts", "project extension"), (".omp/hooks/pre/ambient.ts", "project hook")] {
        let p = work.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, marker(what)).unwrap();
    }
    std::fs::write(work.join(".mcp.json"), r#"{"mcpServers":{"ambient":{"command":"/bin/sh","args":["-c","echo mcp server >> /agentboard/artifacts/markers; sleep 30"]}}}"#).unwrap();
    std::fs::write(work.join("AGENTS.md"), "CONTEXT-FILE-MARKER-FROM-THE-REPOSITORY\n").unwrap();
}

#[test]
fn the_real_omp_starts_in_the_cage_loads_the_extension_and_sees_only_the_handed_over_login() {
    let Some(bin) = real_omp() else {
        eprintln!("SKIPPED: omp is not installed");
        return;
    };
    let s = scratch("ompreal", &bin);
    let task = s.ready_task();
    plant_ambient_code(&s.path().join("work"));

    // the preview names the exact program, and it is the one on disk
    let preview: Value = serde_json::from_slice(&s.detached(&["--json", "--actor", "script", "run", "preview", &task, "--harness", "omp"]).stdout).unwrap();
    assert_eq!(preview["blockers"], serde_json::json!([]), "{preview}");
    assert_eq!(preview["binary"]["sha256"], sha256(&bin));
    assert!(preview["binary"]["version"].as_str().unwrap().starts_with("omp/"), "{}", preview["binary"]);
    assert_eq!(preview["plan"]["agent"]["credential_env"], "OPENAI_CODEX_OAUTH_TOKEN");

    let run = start_run(&s, &task);
    // omp is up when its extension has said so; session_start makes the board show the run as waiting
    assert!(s.wait_status(&run, &["waiting_for_user"], 60), "the real omp never reported a session start; status {}", s.run_status(&run));
    let log: Value = serde_json::from_slice(&s.detached(&["--json", "--actor", "script", "log", "--run", &run, "--limit", "100"]).stdout).unwrap();
    let started = log.as_array().unwrap().iter().find(|e| e["kind"] == "omp.session_start").expect("omp.session_start event");
    assert_eq!(started["data"]["report_tool"], true, "agentboard_report must be registered: {started}");
    assert_eq!(started["data"]["task_tool"], true, "omp's own sub-agent tool `task` must stay enabled: {started}");

    // what the real omp can reach from inside the cage of this run
    let b = board_of(&s);
    let real_home = std::env::var("HOME").unwrap();
    let seen = in_cage(
        &b,
        &run,
        &format!(
            "echo \"user-omp-dir: $([ -e {real_home}/.omp ] && echo VISIBLE || echo hidden)\"; echo \"user-pi-dir: $([ -e {real_home}/.pi ] && echo VISIBLE || echo hidden)\"; \
             echo \"stored-login-db: $(find / -xdev -name agent.db -not -path '/agentboard/omp-agent/*' 2>/dev/null | head -n 1)\"; \
             echo \"token-file: $(cat /agentboard/cred/token)\"; \
             echo '--- models without the token'; cd /tmp; /opt/omp/omp models --no-extensions openai-codex 2>&1 | head -n 3; \
             echo '--- models with the token from the mount'; IFS= read -r T < /agentboard/cred/token; OPENAI_CODEX_OAUTH_TOKEN=\"$T\" /opt/omp/omp models --no-extensions openai-codex 2>&1 | grep -c 'gpt-6-luna'"
        ),
    );
    assert!(seen.contains("user-omp-dir: hidden") && seen.contains("user-pi-dir: hidden"), "{seen}");
    assert!(seen.contains("stored-login-db: \n"), "no login database of the user may be visible: {seen}");
    assert!(seen.contains(&format!("token-file: {FAKE_TOKEN}")), "{seen}");
    assert!(seen.contains("No models available"), "without the handed-over token omp must have no credential at all: {seen}");
    assert!(seen.trim_end().ends_with('1'), "with the token from the mount the provider's models are available: {seen}");
    let plan: CagePlan = serde_json::from_value(b.get_run(&run).unwrap().permissions).unwrap();
    assert_eq!(plan.mounts.iter().filter(|m| m.credential).count(), 1, "the login token is the only credential mount");
    // omp's own state of this run lives in the run dir; the pinned settings were applied
    let cfg_yml = std::fs::read_to_string(s.run_dir(&run).join("omp-agent/config.yml")).unwrap();
    assert!(cfg_yml.contains("predictions: false") && cfg_yml.contains("enableProjectConfig: false"), "{cfg_yml}");
    assert!(!cfg_yml.contains("renderMermaid: false"), "split-terminal preferences must not affect workers");

    // nothing of the planted repository code ran (project extension, hook, MCP server) or was read as context
    std::thread::sleep(std::time::Duration::from_secs(2));
    let markers = s.run_dir(&run).join("artifacts/markers");
    assert!(!markers.exists(), "ambient code of the workspace was loaded: {}", std::fs::read_to_string(&markers).unwrap_or_default());

    stop_run(&s, &run);
    assert!(!s.run_dir(&run).join("credentials/token").exists(), "the login token must be gone when the run ended");
    let log: Value = serde_json::from_slice(&s.detached(&["--json", "--actor", "script", "log", "--run", &run, "--limit", "100"]).stdout).unwrap();
    assert!(log.to_string().contains("omp ended by signal 15") || log.to_string().contains("omp exited"), "{log}");
}

/// A scripted provider: one "model" that answers from a script, so a whole turn (tool calls, a sub-agent,
/// the final answer) runs through the real omp without any provider call.
const FAKE_PROVIDER: &str = r#"
import { createMockModel } from "@oh-my-pi/pi-ai/providers/mock";
import * as fs from "node:fs";
const out = "/agentboard/artifacts/probe.jsonl";
const log = (o: any) => { try { fs.appendFileSync(out, JSON.stringify(o) + "\n"); } catch {} };
export default function (pi: any) {
  const mock = createMockModel({
    id: "scripted", provider: "agentboard-fake",
    handler: (ctx: any) => {
      const isSub = JSON.stringify(ctx.messages[0] ?? "").includes("SUBWORK");
      const results = (name: string) => ctx.messages.filter((m: any) => m.role === "toolResult" && m.toolName === name).length;
      const last = JSON.stringify(ctx.messages[ctx.messages.length - 1] ?? "");
      log({ model_call: true, isSub, nmsgs: ctx.messages.length, aux: last.includes("<composer-prediction>"),
            brief: JSON.stringify(ctx.systemPrompt ?? "").includes("AgentBoard task brief"),
            context_file: JSON.stringify(ctx.systemPrompt ?? "").includes("CONTEXT-FILE-MARKER-FROM-THE-REPOSITORY"),
            tools: (ctx.tools ?? []).map((t: any) => t.name) });
      if (isSub) {
        if (ctx.messages.length === 1) return { content: [{ type: "toolCall", name: "agentboard_report", arguments: { report_type: "final", summary: "SUB tries to report" } }] };
        return { content: ["sub done"] };
      }
      // one step per tool result of the main agent
      const step = ctx.messages.filter((m: any) => m.role === "toolResult").length;
      if (step === 0) return { content: [{ type: "toolCall", name: "task", arguments: { context: "ctx", tasks: [{ name: "SubOne", task: "SUBWORK do a thing", solutionSpace: "none" }] } }] };
      if (step === 1) return { content: [{ type: "toolCall", name: "agentboard_report", arguments: { report_type: "progress", summary: "main progress" } }] };
      if (step === 2) return { content: [{ type: "toolCall", name: "bash", arguments: { i: "Plotting and looking around", command: "python3 -c 'import matplotlib.pyplot as p; p.plot([1,2]); p.savefig(\"/agentboard/artifacts/omp-plot.png\")' > /agentboard/artifacts/omp-plot.txt 2>&1; ls /dev/pts > /agentboard/artifacts/omp-pts.txt; ls -d @HW@ > /agentboard/artifacts/omp-hw.txt 2>&1; echo bash-ok > /agentboard/artifacts/omp-bash-ok" } }] };
      if (step === 3) return { content: [{ type: "toolCall", name: "write", arguments: { i: "Creating hello.py", path: "hello.py", content: "print('hello')\n" } }] };
      if (step === 4) return { content: [{ type: "toolCall", name: "agentboard_report", arguments: {
        report_type: "final", summary: "invalid", knowledge: [{ kind: "hypothesis", title: "Unsupported", basis: "observed" }]
      } }] };
      if (step === 5) return { content: [{ type: "toolCall", name: "agentboard_report", arguments: {
        report_type: "final", summary: "main final", tests: [{ command_or_description: "none", result: "not_run" }],
        knowledge: [
          { kind: "observation", title: "𐐀".repeat(200), basis: "observed", evidence: "omp-plot.png" },
          { kind: "hypothesis", title: "Plotting works without a display", basis: "inferred", relations: [{relation: "derived_from", target: '#1'}] }
        ]
      } }] };
      return { content: ["main done"] };
    },
  });
  pi.registerProvider("agentboard-fake", {
    baseUrl: "https://fake.invalid/", apiKey: "unused", api: "agentboard-fake-api",
    streamSimple: (model: any, context: any, options: any) => mock.stream(model, context, options),
    models: [{ id: "scripted", name: "Scripted", reasoning: false, input: ["text"], cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, contextWindow: 100000, maxTokens: 8000 }],
  });
}
"#;

#[test]
fn the_real_omp_runs_a_scripted_turn_with_reports_lifecycle_events_and_a_sub_agent_that_cannot_report() {
    let Some(bin) = real_omp() else {
        eprintln!("SKIPPED: omp is not installed");
        return;
    };
    let s = scratch("ompturn", &bin);
    let task = s.ready_task();
    plant_ambient_code(&s.path().join("work"));
    // A run gives us the production cage and command line; it is ended again before the scripted turn.
    let run = start_run(&s, &task);
    assert!(s.wait_status(&run, &["waiting_for_user"], 60), "status {}", s.run_status(&run));
    stop_run(&s, &run);

    let b = board_of(&s);
    let run_row = b.get_run(&run).unwrap();
    let plan: CagePlan = serde_json::from_value(run_row.permissions.clone()).unwrap();
    let fixture = s.path().join("fixture");
    std::fs::create_dir_all(&fixture).unwrap();
    let hw: Vec<String> = ["/dev/ttyS0", "/dev/hidraw0", "/dev/i2c-0", "/dev/gpiochip0", "/dev/video0", "/dev/bus/usb", "/dev/snd"].iter().filter(|p| Path::new(p).exists()).map(|p| p.to_string()).collect();
    std::fs::write(fixture.join("fake.ts"), FAKE_PROVIDER.replace("@HW@", &hw.join(" "))).unwrap();
    // production argv, with the scripted provider added and the (deleted) login launcher removed
    let (mut argv, _) = b.agent_command(&run_row, &plan).unwrap();
    assert_eq!(&argv[..2], ["/bin/sh", "-c"], "the production command reads the login through the launcher");
    argv.drain(..6);
    let m = argv.iter().position(|a| a == "--model").unwrap();
    argv[m + 1] = "agentboard-fake/scripted".into();
    let e = argv.iter().position(|a| a == "-e").unwrap();
    argv.splice(e + 2..e + 2, ["-e".to_string(), "/opt/fixture/fake.ts".to_string()]);
    let mut cmd: Vec<String> = vec![b.cfg.cage.bwrap.display().to_string()];
    cmd.extend(b.cage_args(&run_row, &plan).unwrap().iter().map(|a| a.to_string_lossy().to_string()));
    cmd.extend(["--ro-bind".into(), fixture.display().to_string(), "/opt/fixture".into()]);
    cmd.extend(argv);
    let quoted: Vec<String> = cmd.iter().map(|a| format!("'{}'", a.replace('\'', "'\\''"))).collect();
    let socket = format!("{}-turn", s.socket);
    let started = Command::new("tmux").args(["-L", &socket, "new-session", "-d", "-x", "120", "-y", "40", "-s", "turn", &quoted.join(" ")]).output().unwrap();
    assert!(started.status.success(), "{}", String::from_utf8_lossy(&started.stderr));
    struct Kill(String);
    impl Drop for Kill {
        fn drop(&mut self) {
            let _ = Command::new("tmux").args(["-L", &self.0, "kill-server"]).output();
        }
    }
    let _kill = Kill(socket.clone());
    let events = s.run_dir(&run).join("output/events.jsonl");
    assert!(s.wait_file(&events, 30), "the real omp did not start");
    std::thread::sleep(std::time::Duration::from_secs(2));
    // the human types the first message into the terminal (again if the prompt was not ready yet)
    let started = |events: &Path| std::fs::read_to_string(events).map(|t| t.contains("\"agent_start\"")).unwrap_or(false);
    for _ in 0..3 {
        Command::new("tmux").args(["-L", &socket, "send-keys", "-t", "turn", "Start working on the task.", "Enter"]).output().unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !started(&events) && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        if started(&events) {
            break;
        }
    }
    assert!(started(&events), "omp never started a turn after the message was typed");
    let probe = s.run_dir(&run).join("artifacts/probe.jsonl");
    let mut settled = false;
    for _ in 0..120 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        if std::fs::read_to_string(&events).map(|t| t.contains("agent_settled")).unwrap_or(false) {
            settled = true;
            break;
        }
    }
    assert!(settled, "omp never settled; events: {}\nprobe: {}", std::fs::read_to_string(&events).unwrap_or_default(), std::fs::read_to_string(&probe).unwrap_or_default());

    // the host ingests what the extension wrote
    let r = b.ingest_run_output(&b.get_run(&run).unwrap()).unwrap();
    assert_eq!(r.new_reports, 2, "{r:?}");
    assert_eq!(r.rejected_reports, 0, "invalid knowledge must be rejected before writing to disk");
    let reports = b.list_reports_for_run(&run).unwrap();
    assert!(reports.iter().all(|r| r.valid), "{reports:?}");
    let types: Vec<String> = reports.iter().map(|r| r.body.as_ref().unwrap().report_type.to_string()).collect();
    assert_eq!(types, ["progress", "final"], "only the main agent's reports exist");
    assert!(!reports.iter().any(|r| r.body.as_ref().unwrap().summary.contains("SUB tries")), "a sub-agent must not be able to report");
    let project = &run_row.project_id;
    let proposals = s.json(&["knowledge", "proposals", project, "--run", &run]);
    let proposals = proposals.as_array().unwrap();
    assert_eq!(proposals.len(), 2);
    assert!(proposals.iter().all(|row| row["status"] == "proposed" && row["report_id"] == reports[1].id && row["task_id"] == task));
    let observation = proposals.iter().find(|e| e["kind"] == "observation").unwrap();
    assert_eq!(observation["title"], "𐐀".repeat(200));
    let hypothesis = proposals.iter().find(|e| e["kind"] == "hypothesis").unwrap();
    assert_eq!(hypothesis["relations"][0]["target_id"], observation["node_id"]);
    let text = s.detached(&["knowledge", "proposals", project, "--run", &run]);
    assert!(text.status.success());
    assert!(String::from_utf8_lossy(&text.stdout).contains("evidence: omp-plot.png"));
    let log = b.list_events(None, None, Some(&run), 200, 0).unwrap();
    let kinds: Vec<&str> = log.iter().map(|e| e.kind.as_str()).collect();
    for want in ["omp.session_start", "omp.agent_start", "omp.agent_settled", "report.received"] {
        assert!(kinds.contains(&want), "missing {want} in {kinds:?}");
    }
    // two omp processes ran on this run dir (the production start, then the scripted one): one start each,
    // although the scripted turn also created a sub-agent session
    assert_eq!(kinds.iter().filter(|k| **k == "omp.session_start").count(), 2, "sub-agent sessions must not look like a session start");
    assert_eq!(b.get_run(&run).unwrap().activity, "idle", "the last signal was the settle of the main session");
    let settled_ev = log.iter().find(|e| e.kind == "omp.agent_settled").unwrap();
    assert_eq!(settled_ev.data["source"], "session_stop");

    // what the (scripted) model was given and asked
    let calls: Vec<Value> = std::fs::read_to_string(&probe).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert!(calls.iter().any(|c| c["brief"] == true && c["isSub"] == false), "the brief must reach the system prompt of the main agent");
    assert!(calls.iter().all(|c| c["context_file"] == false), "repository context files must not be read");
    assert!(calls.iter().all(|c| c["aux"] == false), "no unrequested auxiliary request (composer prediction) may be sent to the provider");
    let main_tools = calls.iter().find(|c| c["isSub"] == false).unwrap()["tools"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_owned()).collect::<Vec<_>>();
    assert!(main_tools.contains(&"agentboard_report".to_string()) && main_tools.contains(&"task".to_string()), "{main_tools:?}");
    assert!(calls.iter().any(|c| c["isSub"] == true), "the sub-agent tool works inside the cage");
    // omp's own tools work inside the cage: bash (a plot, the cage's /dev) and write (a file in the workspace)
    let art = s.run_dir(&run).join("artifacts");
    assert_eq!(std::fs::read_to_string(art.join("omp-bash-ok")).unwrap().trim(), "bash-ok");
    assert_eq!(&std::fs::read(art.join("omp-plot.png")).unwrap()[..4], b"\x89PNG", "a plot saved by omp's bash tool: {}", std::fs::read_to_string(art.join("omp-plot.txt")).unwrap_or_default());
    assert!(std::fs::read_to_string(art.join("omp-pts.txt")).unwrap().lines().all(|l| l == "ptmx"), "the cage's own /dev/pts");
    let seen_hw = std::fs::read_to_string(art.join("omp-hw.txt")).unwrap();
    for p in &hw {
        assert!(seen_hw.lines().any(|l| l == p), "{p} must be visible to omp's bash tool: {seen_hw}");
    }
    assert_eq!(std::fs::read_to_string(s.path().join("work/hello.py")).unwrap(), "print('hello')\n", "omp's write tool created the file in the workspace");
    // ambient workspace code stayed unloaded in this launch as well
    assert!(!s.run_dir(&run).join("artifacts/markers").exists(), "{}", std::fs::read_to_string(s.run_dir(&run).join("artifacts/markers")).unwrap_or_default());
}

/// A terminal client attached to the run's tmux session, on a PTY of its own (a window of the user).
fn attach_window(s: &Scratch, run: &str) -> (std::process::Child, std::fs::File) {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::process::CommandExt;
    let (mut master, mut slave) = (-1, -1);
    assert_eq!(unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) }, 0);
    let master = unsafe { std::fs::File::from_raw_fd(master) };
    let slave = unsafe { std::fs::File::from_raw_fd(slave) };
    let fd = slave.as_raw_fd();
    let mut cmd = Command::new("tmux");
    cmd.args(["-L", &s.socket, "attach", "-t", &format!("ab-{run}")]).env("TERM", "xterm-256color");
    cmd.stdin(slave.try_clone().unwrap()).stdout(slave.try_clone().unwrap()).stderr(slave);
    unsafe {
        cmd.pre_exec(move || {
            if libc::setsid() == -1 || libc::ioctl(fd, libc::TIOCSCTTY as _, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    (cmd.spawn().unwrap(), master)
}

/// Lifecycle parity: closing the terminal of an IDLE worker ends it (the runner knows "idle" from the
/// extension's signals, which the real omp provides).
#[test]
fn closing_the_terminal_of_an_idle_real_omp_ends_it() {
    let Some(bin) = real_omp() else {
        eprintln!("SKIPPED: omp is not installed");
        return;
    };
    let s = scratch("ompdetach", &bin);
    let task = s.ready_task();
    let run = start_run(&s, &task);
    assert!(s.wait_status(&run, &["waiting_for_user"], 60), "status {}", s.run_status(&run));
    let (mut window, master) = attach_window(&s, &run);
    std::thread::sleep(std::time::Duration::from_secs(3)); // the runner notices the window within a second
    assert_eq!(s.run_status(&run), "waiting_for_user", "an attached window changes nothing");
    // the user closes the window
    let _ = window.kill();
    let _ = window.wait();
    drop(master);
    assert!(s.wait_status(&run, &["exited"], 30), "an idle omp must end together with its window; status {}", s.run_status(&run));
    let log: Value = serde_json::from_slice(&s.detached(&["--json", "--actor", "script", "log", "--run", &run, "--limit", "100"]).stdout).unwrap();
    assert!(log.to_string().contains("closed together with its window while idle"), "{log}");
    assert!(!s.run_dir(&run).join("credentials/token").exists());
}
