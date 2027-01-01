//! End to end: omp as worker in the real cage, with real tmux, and the owner played by
//! `--actor user` without a terminal, but a stand-in script instead of the agent, so no model is ever called.
//!
//! The stand-in answers `--version`, `--help`, `config list` and `token` like omp would, and as the
//! "agent" it records what it can see from inside the cage (arguments, environment, /dev, a plot).

mod common;

use agentboard_core::omp;
use common::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const TOKEN: &str = "standin-token-0123456789abcdef";

/// Device nodes that exist on this machine, from a fixed list of hardware classes.
fn host_hardware() -> Vec<String> {
    ["/dev/ttyS0", "/dev/hidraw0", "/dev/i2c-0", "/dev/gpiochip0", "/dev/video0", "/dev/bus/usb", "/dev/snd"].iter().filter(|p| Path::new(p).exists()).map(|p| p.to_string()).collect()
}

fn settings_json() -> String {
    let mut m = serde_json::Map::new();
    for (k, v) in omp::required_settings() {
        m.insert(k.to_string(), json!({"value": v}));
    }
    Value::Object(m).to_string()
}

/// What the stand-in does as the agent: look around from inside the cage and write down what it sees.
fn agent_part(candidates: &[String]) -> String {
    format!(
        r#"OUT=/agentboard/out
printf '%s\n' "$@" > $OUT/argv.txt
env | sort > $OUT/env.txt
ls -A /dev > $OUT/dev-listing.txt 2>&1
find /dev -type b > $OUT/dev-blocks.txt 2>&1
ls -A /dev/pts > $OUT/pts.txt 2>&1
ls -A /dev/shm > $OUT/shm.txt 2>&1
for p in {cands}; do if [ -c "$p" ]; then echo "char $p"; elif [ -d "$p" ]; then echo "dir $p"; elif [ -e "$p" ]; then echo "other $p"; fi; done > $OUT/visible.txt
python3 -c 'import matplotlib.pyplot as p; p.plot([1,2]); p.savefig("/agentboard/artifacts/x.png"); print("plot ok")' > $OUT/plot.txt 2>&1
python3 - <<'PY' > "$OUT/knowledge.json"
import json,socket
with socket.socket(socket.AF_UNIX) as s:
    s.connect('/agentboard/in/k.sock')
    f = s.makefile('r')
    results = []
    for op in ['knowledge_search','task_create']:
        s.sendall((json.dumps(dict(op=op,args=dict()))+'\n').encode())
        results.append(json.loads(f.readline()))
    print(json.dumps(results))
PY
echo done > $OUT/diag-done
exec sleep 300
"#,
        cands = candidates.join(" ")
    )
}

fn standin_omp(path: &Path, candidates: &[String]) {
    let flags: String = omp::REQUIRED_FLAGS.iter().map(|f| format!("      {f}=<value>  stand-in\n")).collect();
    make_executable(
        path,
        &format!(
            "#!/bin/sh\ncase \"$1\" in\n--version) echo 'omp/19.8.6'; exit 0;;\n--help) cat <<'EOT'\nUSAGE\nFLAGS\n{flags}EOT\nexit 0;;\nconfig) cat <<'EOT'\n{settings}\nEOT\nexit 0;;\ntoken) echo '{TOKEN}'; exit 0;;\nesac\n{agent}",
            settings = settings_json(),
            agent = agent_part(candidates)
        ),
    );
}

fn env_names(text: &str) -> Vec<String> {
    text.lines().filter_map(|l| l.split_once('=').map(|(k, _)| k.to_string())).collect()
}

#[test]
fn an_omp_start_is_caged_identified_and_keeps_the_login_off_the_command_line() {
    let s = Scratch::new("omptest", "");
    let d = s.path().to_path_buf();
    let hw = host_hardware();
    let omp_bin = d.join("bin/omp");
    standin_omp(&omp_bin, &hw);
    std::fs::write(
        d.join("config.toml"),
        format!(
            "{}[omp]\nbinary = \"{}\"\nmodel = \"stand/model\"\ncredential_provider = \"standin\"\ncredential_env = \"STANDIN_TOKEN\"\n",
            std::fs::read_to_string(d.join("config.toml")).unwrap(),
            omp_bin.display()
        ),
    )
    .unwrap();
    // a harmless pty and shm file of the host that the cage must not show
    let (mut m, mut sl) = (-1, -1);
    for _ in 0..6 {
        assert_eq!(unsafe { libc::openpty(&mut m, &mut sl, std::ptr::null_mut(), std::ptr::null(), std::ptr::null()) }, 0);
    }
    let shm_marker = PathBuf::from(format!("/dev/shm/ab-omptest-{}", std::process::id()));
    std::fs::write(&shm_marker, "host").unwrap();

    let task = s.ready_task();
    let b = s.board();
    let project = b.get_task(&task).unwrap().project_id;
    b.knowledge_create(&agentboard_core::model::Actor::user("test"), &project, agentboard_core::knowledge::KnowledgeDraft {
        kind: "vision".into(), status: "accepted".into(), title: "Shared project background".into(), ..Default::default()
    }).unwrap();
    b.compass_add(&agentboard_core::model::Actor::user("test"), &project, agentboard_core::compass::Section::Rejected, &agentboard_core::compass::EntryDraft {
        text: "Radar".into(), reason: "too expensive".into(), ..Default::default()
    }).unwrap();
    // omp is the default and the only agent program.
    let default_preview: Value = serde_json::from_slice(&s.detached(&["--json", "--actor", "script", "run", "preview", &task]).stdout).unwrap();
    assert_eq!(default_preview["harness"], "omp");
    let preview: Value = serde_json::from_slice(&s.detached(&["--json", "--actor", "script", "run", "preview", &task, "--harness", "omp"]).stdout).unwrap();
    assert_eq!(preview["blockers"], json!([]), "{preview}");
    assert_eq!(preview["harness"], "omp");
    let canonical = std::fs::canonicalize(&omp_bin).unwrap();
    assert_eq!(preview["binary"]["path"], canonical.display().to_string());
    assert_eq!(preview["binary"]["sha256"], sha256(&canonical));
    assert_eq!(preview["binary"]["version"], "omp/19.8.6");
    assert_eq!(preview["model"], "stand/model");
    let mounts = preview["plan"]["mounts"].as_array().unwrap();
    let creds: Vec<&Value> = mounts.iter().filter(|m| m["credential"] == true).collect();
    assert_eq!(creds.len(), 1, "exactly one credential mount: {creds:?}");
    assert_eq!(creds[0]["inside"], "/agentboard/cred/token");
    assert!(mounts.iter().any(|m| m["inside"] == "/opt/omp/omp" && m["writable"] == false), "omp program mounted read-only");
    assert!(!mounts.iter().any(|m| m["inside"].as_str().unwrap_or("").contains(".omp/agent") || m["inside"].as_str().unwrap_or("").contains(".pi")), "no login store of the user is mounted");
    let nodes: Vec<String> = preview["plan"]["device_nodes"].as_array().unwrap().iter().map(|n| n["path"].as_str().unwrap().to_owned()).collect();
    for p in &hw {
        assert!(nodes.contains(p), "{p} must be listed in the preview of a devices=all run: {nodes:?}");
    }
    assert!(preview["plan"]["devices"].as_str().unwrap().starts_with("all hardware"), "{}", preview["plan"]["devices"]);
    let text = String::from_utf8_lossy(&s.detached(&["--actor", "script", "run", "preview", &task, "--harness", "omp"]).stdout).to_string();
    assert!(text.contains("[CREDENTIALS]") && text.contains("devices:    all hardware") && text.contains("agent:      omp"), "{text}");

    let start = ["--json", "--actor", "user", "run", "start", &task, "--harness", "omp", "--no-terminal"];
    // An agent's label cannot start it.
    assert!(!s.detached(&["--json", "--actor", "script", "run", "start", &task, "--harness", "omp", "--no-terminal"]).status.success());
    assert!(s.runs().is_empty(), "a start by another actor must not create a run");

    // What the owner reads before starting: the harness, the program identity, the login and the devices.
    let preview = s.json(&["run", "preview", &task, "--harness", "omp"]);
    assert_eq!(preview["harness"], "omp");
    assert_eq!(preview["binary"]["version"], "omp/19.8.6");
    assert_eq!(preview["binary"]["sha256"], sha256(&canonical));
    assert_eq!(preview["model"], "stand/model");
    assert_eq!(preview["plan"]["agent"]["credential_provider"], "standin");
    assert!(preview["plan"]["devices"].as_str().unwrap().starts_with("all"), "{}", preview["plan"]["devices"]);
    // One command, no terminal, no prompt.
    let out = s.detached(&start);
    assert!(out.status.success(), "start failed: {}", String::from_utf8_lossy(&out.stderr));
    let runs = s.runs();
    assert_eq!(runs.len(), 1, "{runs:?}");
    let run = runs[0]["id"].as_str().unwrap().to_owned();
    assert_eq!(runs[0]["harness"], "omp", "the run row says which agent it is");
    assert_eq!(runs[0]["caged"], true);
    assert!(s.tmux(&["ls"]).stdout.starts_with(format!("ab-{run}").as_bytes()) || String::from_utf8_lossy(&s.tmux(&["ls"]).stdout).contains(&run), "tmux session missing");
    let brief = std::fs::read_to_string(s.run_dir(&run).join("input/brief.md")).unwrap();
    assert!(brief.starts_with("# Compass") && brief.contains("Radar (why: too expensive)"), "{brief}");
    assert!(!brief.contains("agentboard --actor") && !brief.contains("Mode:"), "the cage has no CLI and the card decides: {brief}");
    let out_dir = s.run_dir(&run).join("output");
    assert!(s.wait_file(&out_dir.join("diag-done"), 30), "the stand-in never ran inside the cage; status {}", s.run_status(&run));
    assert!(matches!(s.run_status(&run).as_str(), "running" | "waiting_for_user"));
    let reads: Value = serde_json::from_slice(&std::fs::read(out_dir.join("knowledge.json")).unwrap()).unwrap();
    assert!(reads[0]["result"].to_string().contains("Shared project background"), "{reads}");
    assert_eq!(reads[1]["ok"], false, "the worker socket cannot act as the orchestrator");
    let snapshots = b.context_history(&project, &run).unwrap();
    assert!(snapshots[0].text.contains("Shared project background"));
    assert!(snapshots[1].text.contains("Shared project background"));

    // A second start of the same task is refused: one active run per task.
    assert!(!s.detached(&start).status.success(), "a second active run for one task must be refused");
    assert_eq!(s.runs().len(), 1);

    // --- what the agent saw from inside the cage
    let read = |f: &str| std::fs::read_to_string(out_dir.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
    let argv = read("argv.txt");
    for want in ["-e", "/agentboard/ext/agentboard-omp.ts", "--no-extensions", "--no-context-files", "--no-rules", "--no-skills", "--no-spotlight", "--no-judge", "--no-title", "--session-dir", "/agentboard/sessions", "--append-system-prompt", "/agentboard/in/brief.md", "--model", "stand/model"] {
        assert!(argv.lines().any(|l| l == want), "argv lacks {want}:\n{argv}");
    }
    for never in ["--api-key", "--tools", "--no-tools", "--offline"] {
        assert!(!argv.lines().any(|l| l == never), "argv must not contain {never}");
    }
    assert!(!argv.contains(TOKEN), "the login must never be on a command line");
    let env = read("env.txt");
    assert!(env.lines().any(|l| l == format!("STANDIN_TOKEN={TOKEN}")), "the launcher must put the token into the agent's environment");
    let allowed = [
        "PATH", "HOME", "TERM", "COLORTERM", "LANG", "PI_CODING_AGENT_DIR", "PI_BUILD_URL", "AGENTBOARD_OUT", "AGENTBOARD_RUN_ID", "AGENTBOARD_TASK_ID", "AGENTBOARD_CAGED", "AGENTBOARD_HARNESS", "MATPLOTLIBRC", "MPLBACKEND",
        "MPLCONFIGDIR", "GIT_AUTHOR_NAME", "GIT_AUTHOR_EMAIL", "GIT_COMMITTER_NAME", "GIT_COMMITTER_EMAIL", "STANDIN_TOKEN", "PWD", "OLDPWD", "SHLVL", "_",
    ];
    for n in env_names(&env) {
        assert!(allowed.contains(&n.as_str()), "unexpected environment variable inside the cage: {n}");
    }
    assert!(!env.contains("canary-value-that-must-stay-outside"), "a host secret reached the cage");
    assert!(env.lines().any(|l| l == "AGENTBOARD_HARNESS=omp") && env.lines().any(|l| l == "PI_CODING_AGENT_DIR=/agentboard/omp-agent"));
    // devices=all: every hardware node of the host (that exists here) is visible as the right kind of node
    let visible = read("visible.txt");
    for p in &hw {
        let kind = if Path::new(p).is_dir() { "dir" } else { "char" };
        assert!(visible.lines().any(|l| l == format!("{kind} {p}")), "{p} must be visible inside the cage as a {kind}:\n{visible}");
    }
    // ... while the cage keeps its own pts and shm, and never shows a block device
    assert!(read("pts.txt").lines().all(|l| l == "ptmx"), "the host's /dev/pts must not be visible: {}", read("pts.txt"));
    assert_eq!(read("shm.txt").trim(), "", "the host's /dev/shm must not be visible");
    assert_eq!(read("dev-blocks.txt").trim(), "", "no block device may be visible");
    let listing = read("dev-listing.txt");
    for blocky in ["nvme0n1", "sda", "loop0", "mapper", "disk", "input", "dri", "fb0", "kmsg", "mem"] {
        assert!(!listing.lines().any(|l| l == blocky), "{blocky} must not be passed:\n{listing}");
    }
    // `cage-inspect` shows the cage of an omp run as it is: the login file, no block device, own pts
    let inspect = String::from_utf8_lossy(&s.detached(&["--actor", "script", "cage-inspect", &run, "--canary", "/home/nobody/.omp/agent/agent.db"]).stdout).to_string();
    assert!(inspect.contains("/agentboard/cred: token") && inspect.contains("/agentboard/omp-agent:") && inspect.contains("block devices: 0"), "{inspect}");
    assert!(inspect.contains("hidden    /home/nobody/.omp/agent/agent.db"), "{inspect}");
    // a plot can be saved without any setup by the agent
    assert!(read("plot.txt").contains("plot ok"), "{}", read("plot.txt"));
    let png = std::fs::read(s.run_dir(&run).join("artifacts/x.png")).unwrap();
    assert_eq!(&png[..4], b"\x89PNG");

    // the login file exists while the run lives, with owner-only rights, and is gone when it ends
    let token_file = s.run_dir(&run).join("credentials/token");
    assert_eq!(std::fs::read_to_string(&token_file).unwrap(), TOKEN);
    assert_eq!(std::os::unix::fs::MetadataExt::mode(&std::fs::metadata(&token_file).unwrap()) & 0o777, 0o600);

    // Stopping is the user's, and ends the run.
    let stop = ["--json", "--actor", "user", "run", "stop", &run];
    assert!(!s.detached(&["--json", "--actor", "script", "run", "stop", &run]).status.success());
    assert!(s.detached(&stop).status.success());
    assert!(s.wait_status(&run, &["exited", "failed", "interrupted"], 20), "run did not end after the stop (status {})", s.run_status(&run));
    assert!(!token_file.exists(), "the login token must be deleted when the run ends");

    // The secret is nowhere in what AgentBoard keeps.
    let db = std::fs::read(d.join("data/board.sqlite3")).unwrap();
    assert!(!db.windows(TOKEN.len()).any(|w| w == TOKEN.as_bytes()), "token found in the database");
    let wal = std::fs::read(d.join("data/board.sqlite3-wal")).unwrap_or_default();
    assert!(!wal.windows(TOKEN.len()).any(|w| w == TOKEN.as_bytes()), "token found in the database log");
    let log = String::from_utf8_lossy(&s.detached(&["--json", "--actor", "script", "log", "--run", &run, "--limit", "200"]).stdout).to_string();
    assert!(!log.contains(TOKEN), "the token is in the audit log");
    let events: Value = serde_json::from_str(&log).unwrap();
    let created = events.as_array().unwrap().iter().find(|e| e["kind"] == "run.created").expect("run.created event");
    assert_eq!(created["data"]["harness"], "omp");
    assert_eq!(created["data"]["binary"]["sha256"], sha256(&canonical), "the approved program is recorded with the run");
    assert!(events.as_array().unwrap().iter().any(|e| e["kind"] == "run.credential" && !e["message"].as_str().unwrap().contains(TOKEN)));
    let meta = std::fs::read_to_string(s.run_dir(&run).join("credentials/meta.json")).unwrap();
    assert!(!meta.contains(TOKEN));
    let _ = std::fs::remove_file(shm_marker);
}

/// A runner is a fresh process, so it must recompute the binary identity after the owner starts it.
/// The test credential command mutates only this scratch stand-in after preparation.
#[test]
fn the_runner_rehashes_the_previewed_omp_and_cleans_up_if_it_changed() {
    let s = Scratch::new("omprehash", "");
    let d = s.path().to_path_buf();
    let omp_bin = d.join("bin/omp");
    standin_omp(&omp_bin, &[]);
    let fetch = d.join("bin/fetch-token");
    make_executable(
        &fetch,
        &format!(
            "#!/bin/sh\nprintf '\\n# swapped after the start\\n' >> '{}'\nprintf '%s\\n' '{}'\n",
            omp_bin.display(), TOKEN
        ),
    );
    std::fs::write(
        d.join("config.toml"),
        format!(
            "{}[omp]\nbinary = \"{}\"\nmodel = \"stand/model\"\ncredential_provider = \"standin\"\ncredential_env = \"STANDIN_TOKEN\"\ncredential_command = [\"{}\"]\n",
            std::fs::read_to_string(d.join("config.toml")).unwrap(),
            omp_bin.display(),
            fetch.display(),
        ),
    )
    .unwrap();

    let task = s.ready_task();
    let start = ["--json", "--actor", "user", "run", "start", &task, "--harness", "omp", "--no-terminal"];
    let out = s.detached(&start);
    assert!(out.status.success(), "start failed before the runner could check the program: {}", String::from_utf8_lossy(&out.stderr));

    let run = s.runs()[0]["id"].as_str().unwrap().to_owned();
    assert!(s.wait_status(&run, &["failed"], 30), "changed omp must not start; status {}", s.run_status(&run));
    assert!(!s.run_dir(&run).join("output/diag-done").exists(), "the changed program must not run");
    assert!(!s.run_dir(&run).join("credentials/token").exists(), "a pre-spawn runner failure must remove its short-lived login token");
}

/// Explicitly uncaged omp gets host paths and the small set of AgentBoard variables. This uses a
/// scratch binary that records only non-secret diagnostics; no provider/model is contacted.
#[test]
fn an_explicitly_uncaged_omp_uses_host_paths_and_is_flagged() {
    let s = Scratch::new("ompun", "");
    let d = s.path().to_path_buf();
    let omp_bin = d.join("bin/omp");
    let flags: String = omp::REQUIRED_FLAGS.iter().map(|f| format!("      {f}=<value>  stand-in\n")).collect();
    make_executable(
        &omp_bin,
        &format!(
            "#!/bin/sh\ncase \"$1\" in\n--version) echo 'omp/19.8.6'; exit 0;;\n--help) cat <<'EOT'\nUSAGE\nFLAGS\n{flags}EOT\nexit 0;;\nconfig) cat <<'EOT'\n{settings}\nEOT\nexit 0;;\ntoken) echo '{TOKEN}'; exit 0;;\nesac\nOUT=\"${{AGENTBOARD_OUT:?}}\"\nprintf '%s\\n' \"$0\" \"$@\" > \"$OUT/argv.txt\"\n{{ printf 'caged=%s\\nharness=%s\\nagent_dir=%s\\n' \"$AGENTBOARD_CAGED\" \"$AGENTBOARD_HARNESS\" \"$PI_CODING_AGENT_DIR\"; if [ -n \"${{STANDIN_TOKEN:-}}\" ]; then echo login-present; fi; }} > \"$OUT/env-safe.txt\"\necho started > \"$OUT/started\"\nexec sleep 300\n",
            settings = settings_json(),
        ),
    );
    std::fs::write(
        d.join("config.toml"),
        format!(
            "{}[omp]\nbinary = \"{}\"\nmodel = \"stand/model\"\ncredential_provider = \"standin\"\ncredential_env = \"STANDIN_TOKEN\"\n",
            std::fs::read_to_string(d.join("config.toml")).unwrap(),
            omp_bin.display(),
        ),
    )
    .unwrap();

    let task = s.ready_task();
    let start = ["--json", "--actor", "user", "run", "start", &task, "--harness", "omp", "--uncaged", "--no-terminal"];
    assert!(!s.detached(&["--json", "--actor", "script", "run", "start", &task, "--harness", "omp", "--uncaged", "--no-terminal"]).status.success(), "an uncaged start is the owner's");
    assert!(s.runs().is_empty());
    let preview = s.json(&["run", "preview", &task, "--harness", "omp", "--uncaged"]);
    assert_eq!(preview["caged"], false, "the preview says UNCAGED");
    let out = s.detached(&start);
    assert!(out.status.success(), "start failed: {}", String::from_utf8_lossy(&out.stderr));

    let run = s.runs()[0]["id"].as_str().unwrap().to_owned();
    assert!(s.wait_file(&s.run_dir(&run).join("output/started"), 30), "uncaged omp did not start; status {}", s.run_status(&run));
    let row = &s.runs()[0];
    assert_eq!(row["caged"], false);
    assert_eq!(row["harness"], "omp");
    let argv = std::fs::read_to_string(s.run_dir(&run).join("output/argv.txt")).unwrap();
    let canonical = std::fs::canonicalize(&omp_bin).unwrap();
    for path in [
        canonical.display().to_string(),
        s.run_dir(&run).join("sessions").display().to_string(),
        s.run_dir(&run).join("input/brief.md").display().to_string(),
        s.path().join("data/assets/pi-extension/agentboard-omp.ts").display().to_string(),
    ] {
        assert!(argv.lines().any(|arg| arg == path), "uncaged argv must use host path {path}: {argv}");
    }
    assert!(!argv.contains(TOKEN), "the login must stay off argv");
    let env = std::fs::read_to_string(s.run_dir(&run).join("output/env-safe.txt")).unwrap();
    assert!(env.contains("caged=0") && env.contains("harness=omp") && env.contains("login-present"), "{env}");
    assert!(env.contains(&format!("agent_dir={}", s.run_dir(&run).join("omp-agent").display())), "{env}");

    let stop = ["--json", "--actor", "user", "run", "stop", &run];
    assert!(s.detached(&stop).status.success());
    assert!(s.wait_status(&run, &["exited", "failed", "interrupted"], 20));
    assert!(!s.run_dir(&run).join("credentials/token").exists());
}

/// `cage.devices = "none"` hides all hardware, and the plot fix applies: the stand-in omp looks around
/// from inside the cage and writes down what it sees.
#[test]
fn an_omp_run_with_devices_none_hides_all_hardware_and_plots_work() {
    let s = Scratch::new("ompnone", "");
    let d = s.path().to_path_buf();
    let hw = host_hardware();
    let omp_bin = d.join("bin/omp");
    standin_omp(&omp_bin, &hw);
    std::fs::write(
        d.join("config.toml"),
        format!(
            "{}[omp]\nbinary = \"{}\"\nmodel = \"stand/model\"\ncredential_provider = \"standin\"\ncredential_env = \"STANDIN_TOKEN\"\n[cage]\ndevices = \"none\"\n",
            std::fs::read_to_string(d.join("config.toml")).unwrap(),
            omp_bin.display()
        ),
    )
    .unwrap();
    let task = s.ready_task();
    let preview: Value = serde_json::from_slice(&s.detached(&["--json", "--actor", "script", "run", "preview", &task]).stdout).unwrap();
    assert_eq!(preview["harness"], "omp");
    assert_eq!(preview["blockers"], json!([]), "{preview}");
    assert_eq!(preview["plan"]["device_nodes"], json!([]));
    assert!(preview["plan"]["devices"].as_str().unwrap().starts_with("none"), "{}", preview["plan"]["devices"]);

    let start = ["--json", "--actor", "user", "run", "start", &task, "--no-terminal"];
    assert!(s.detached(&start).status.success());
    let runs = s.runs();
    assert_eq!(runs.len(), 1);
    let run = runs[0]["id"].as_str().unwrap().to_owned();
    assert_eq!(runs[0]["harness"], "omp");
    let out_dir = s.run_dir(&run).join("output");
    assert!(s.wait_file(&out_dir.join("diag-done"), 30), "the stand-in never ran inside the cage; status {}", s.run_status(&run));
    let read = |f: &str| std::fs::read_to_string(out_dir.join(f)).unwrap();
    // nothing but the cage's own entries in /dev
    for n in read("dev-listing.txt").lines() {
        assert!(agentboard_core::devices::CAGE_OWN_DEV.contains(&n), "devices = none, yet /dev shows {n}");
    }
    assert!(read("dev-listing.txt").lines().any(|l| l == "null"), "the cage keeps its minimal /dev");
    assert_eq!(read("visible.txt").trim(), "", "no hardware node may be visible with devices = none");
    assert!(read("plot.txt").contains("plot ok"), "{}", read("plot.txt"));
    let env = read("env.txt");
    assert!(env.lines().any(|l| l == "PI_CODING_AGENT_DIR=/agentboard/omp-agent") && env.lines().any(|l| l == "AGENTBOARD_HARNESS=omp"), "{env}");
    assert!(env.lines().any(|l| l == "MPLBACKEND=Agg") && env.lines().any(|l| l == "MATPLOTLIBRC=/agentboard/in"));
    // stop
    let stop = ["--json", "--actor", "user", "run", "stop", &run];
    assert!(s.detached(&stop).status.success());
    assert!(s.wait_status(&run, &["exited", "failed", "interrupted"], 20));
}

/// The removed Pi harness is refused with a clear message, by preview, start and request, and nothing is created.
#[test]
fn the_pi_harness_is_refused_with_a_clear_message() {
    let s = Scratch::new("pirefused", "");
    let d = s.path().to_path_buf();
    let omp_bin = d.join("bin/omp");
    standin_omp(&omp_bin, &[]);
    std::fs::write(d.join("config.toml"), format!("{}[omp]\nbinary = \"{}\"\nmodel = \"stand/model\"\ncredential_provider = \"standin\"\ncredential_env = \"STANDIN_TOKEN\"\n", std::fs::read_to_string(d.join("config.toml")).unwrap(), omp_bin.display())).unwrap();
    let task = s.ready_task();
    for args in [vec!["run", "preview", &task, "--harness", "pi"], vec!["run", "start", &task, "--harness", "pi", "--no-terminal"], vec!["run", "request", &task, "--harness", "pi"]] {
        let mut full = vec!["--actor", "user"];
        full.extend(args.iter().copied());
        let o = s.detached(&full);
        assert!(!o.status.success(), "{args:?}");
        let err = String::from_utf8_lossy(&o.stderr).to_string();
        assert!(err.contains("'pi' was removed") && err.contains("omp is the only one"), "{args:?}: {err}");
    }
    let o = s.detached(&["--actor", "user", "run", "preview", &task, "--harness", "claude"]);
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("the only one is omp"));
    assert!(s.runs().is_empty());
    assert_eq!(s.detached(&["--actor", "user", "run", "preview", &task, "--harness", "omp"]).status.code(), Some(0));
}

/// Lifecycle parity: after a crash of the runner nothing is restarted, `reconcile` records what is true,
/// and the login token that was handed over is deleted.
#[test]
fn a_crashed_omp_run_is_reconciled_and_its_login_token_is_swept() {
    let s = Scratch::new("ompcrash", "");
    let d = s.path().to_path_buf();
    let omp_bin = d.join("bin/omp");
    standin_omp(&omp_bin, &[]);
    std::fs::write(
        d.join("config.toml"),
        format!("{}[omp]\nbinary = \"{}\"\nmodel = \"stand/model\"\ncredential_provider = \"standin\"\ncredential_env = \"STANDIN_TOKEN\"\n", std::fs::read_to_string(d.join("config.toml")).unwrap(), omp_bin.display()),
    )
    .unwrap();
    let task = s.ready_task();
    let start = ["--json", "--actor", "user", "run", "start", &task, "--harness", "omp", "--no-terminal"];
    assert!(s.detached(&start).status.success());
    let run_row = s.runs()[0].clone();
    let run = run_row["id"].as_str().unwrap().to_owned();
    assert!(s.wait_file(&s.run_dir(&run).join("output/diag-done"), 30));
    let token_file = s.run_dir(&run).join("credentials/token");
    assert!(token_file.exists());
    // the runner dies without a trace (kill -9): no exit is recorded
    let runner = s.runs()[0]["runner_pid"].as_i64().expect("the runner registered itself");
    assert_eq!(unsafe { libc::kill(runner as i32, libc::SIGKILL) }, 0);
    assert!(s.wait_status(&run, &["interrupted"], 30), "reconcile must notice the dead runner; status {}", s.run_status(&run));
    // nothing was restarted, and the token is gone
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(s.run_status(&run), "interrupted");
    assert!(!token_file.exists(), "a crash must not leave the login token behind");
    // the task can get a new run only through a new start by the owner (the old one is not active any more)
    assert!(s.detached(&start).status.success(), "a new start is possible after a crash");
    assert_eq!(s.runs().len(), 2);
}
