//! The brief reaches agent programs through `hook session-start`, and `connect` installs the adapters in
//! a temporary home. `claude` is a stand-in; the omp test runs the real omp without network and model.

mod common;

use common::*;
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// A command of the scratch board that only finds the stand-ins, never the owner's programs.
fn command(s: &Scratch, args: &[&str]) -> Command {
    let mut c = s.command(args);
    c.env("PATH", format!("{}:/usr/bin:/bin", s.path().join("bin").display()))
        .env_remove("AGENTBOARD_BIN").env_remove("CLAUDE_PROJECT_DIR").current_dir(s.path());
    c
}

fn owner(s: &Scratch, args: &[&str]) -> String {
    let out = command(s, &["--actor", "user"]).args(args).stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn hook(s: &Scratch, format: &str, cwd: &Path, input: &str) -> Output {
    let mut child = command(s, &["hook", "session-start", "--format", format]).current_dir(cwd)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

fn silent(out: Output) {
    assert!(out.status.success() && out.stdout.is_empty() && out.stderr.is_empty(), "{out:?}");
}

/// A project with the folder `work` and one rejected point.
fn lamp(s: &Scratch) -> String {
    let p = s.create(&["project", "create", "Lamp", "--goal", "Follows the hand"])["id"].as_str().unwrap().to_owned();
    s.register_folder(&p, &s.path().join("work"));
    owner(s, &["compass", "add", &p, "rejected", "Voice control", "--reason", "boring"]);
    p
}

#[test]
fn the_hook_hands_the_brief_to_new_and_compacted_sessions() {
    let s = Scratch::new("hook", "");
    let p = lamp(&s);
    std::fs::create_dir(s.path().join("work/src")).unwrap();
    for source in ["startup", "compact"] {
        // the folder comes from the input, not from where the program runs the hook
        let input = json!({"cwd": s.path().join("work/src"), "source": source, "hook_event_name": "SessionStart"}).to_string();
        let out = hook(&s, "claude", s.path(), &input);
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SessionStart");
        let text = v["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
        assert!(text.contains("Voice control (why: boring)") && text.contains(&p), "{text}");
        assert_eq!(text.starts_with("Your context was just compacted"), source == "compact", "{text}");
    }
    let plain = String::from_utf8(hook(&s, "text", &s.path().join("work"), "").stdout).unwrap();
    assert!(plain.starts_with("# Compass · Lamp"), "{plain}");

    let second = s.create(&["project", "create", "Desk"])["id"].as_str().unwrap().to_owned();
    s.register_folder(&second, &s.path().join("work"));
    let both = String::from_utf8(hook(&s, "text", &s.path().join("work"), "").stdout).unwrap();
    assert!(both.contains(&p) && both.contains(&second) && !both.contains("Voice control") && both.trim().lines().count() == 2, "{both}");
}

#[test]
fn the_hook_is_silent_when_it_cannot_help() {
    let s = Scratch::new("hooksilent", "");
    let work = s.path().join("work");
    let db = s.path().join("data/board.sqlite3");
    silent(hook(&s, "claude", &work, "{}"));
    assert!(!db.exists(), "a hook never creates a board");
    lamp(&s);
    silent(hook(&s, "claude", s.path(), &json!({"cwd": s.path().join("gone"), "source": "startup"}).to_string()));
    silent(hook(&s, "claude", s.path(), "not json"));
    assert!(!hook(&s, "claude", &work, "not json").stdout.is_empty(), "the working directory still counts");
    s.board().conn.pragma_update(None, "user_version", 1).unwrap();
    silent(hook(&s, "claude", &work, "{}"));
}

#[test]
fn connecting_claude_keeps_other_settings_and_removing_restores_them() {
    let s = Scratch::new("connclaude", "");
    lamp(&s);
    s.create(&["project", "create", "Nofolder"]);
    let home = s.path();
    make_executable(&home.join("bin/claude"), &format!("#!/bin/sh\necho \"$@\" >> '{}/claude-calls'\n", home.display()));
    std::fs::write(home.join(".claude.json"), json!({"mcpServers": {"nora": {"command": "agentboard", "args": ["mcp", "--project", "p-x"]}}}).to_string()).unwrap();
    let path = home.join(".claude/settings.json");
    std::fs::create_dir(home.join(".claude")).unwrap();
    let before = "{\n  \"zeta\": {\"b\": 1,   \"a\": 1.50},\n  \"hooks\": {\n    \"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"true\"}]}],\n    \"SessionStart\": [\n      {\"matcher\": \"startup\", \"hooks\": [{\"type\": \"command\", \"command\": \"date\"}]}\n    ]\n  },\n  \"alpha\": null\n}\n";
    std::fs::write(&path, before).unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
    let read = || std::fs::read_to_string(&path).unwrap();

    let refused = command(&s, &["--actor", "agent", "connect", "claude", "--yes"]).output().unwrap();
    assert_eq!(refused.status.code(), Some(5));
    let shown = owner(&s, &["connect", "claude"]);
    assert!(shown.contains("hook session-start --format claude") && shown.contains("claude mcp add --scope user") && shown.contains("Nofolder"), "{shown}");
    assert!(shown.contains("claude mcp remove --scope user nora"), "the pinned server is named: {shown}");
    assert!(read() == before && !home.join("claude-calls").exists(), "only shown");

    owner(&s, &["connect", "claude", "--yes"]);
    let after = read();
    owner(&s, &["connect", "claude", "--yes"]);
    assert_eq!(read(), after, "a second time changes nothing");
    assert_eq!(after.matches("hook session-start").count(), 1);
    assert!(after.contains("\"zeta\": {\"b\": 1,   \"a\": 1.50}") && after.find("zeta") < after.find("alpha"), "{after}");
    let v: Value = serde_json::from_str(&after).unwrap();
    assert_eq!(v["hooks"]["SessionStart"][0]["hooks"][0]["command"], "date");
    assert!(v["hooks"]["SessionStart"][1].get("matcher").is_none(), "also after compaction: {after}");
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&path).unwrap().permissions()) & 0o777, 0o600);
    let backup = std::fs::read_dir(home.join(".claude")).unwrap().flatten().find(|e| e.file_name().to_string_lossy().ends_with(".bak")).unwrap();
    assert_eq!(std::fs::read_to_string(backup.path()).unwrap(), before);
    let calls = std::fs::read_to_string(home.join("claude-calls")).unwrap();
    assert!(calls.contains("mcp add --scope user --transport stdio agentboard -- ") && !calls.contains("--project"), "{calls}");

    // what was written is a command that works
    let line = v["hooks"]["SessionStart"][1]["hooks"][0]["command"].as_str().unwrap().to_owned();
    let out = command(&s, &[]).get_envs().fold(Command::new("/bin/sh"), |mut c, (k, v)| { if let Some(v) = v { c.env(k, v); } c })
        .args(["-c", &line]).current_dir(home.join("work")).stdin(Stdio::null()).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("Voice control"), "{out:?}");

    owner(&s, &["connect", "claude", "--remove", "--yes"]);
    assert_eq!(read(), before);

    std::fs::write(&path, "{ \"hooks\": ").unwrap();
    assert!(!command(&s, &["--actor", "user", "connect", "claude", "--yes"]).output().unwrap().status.success());
    assert_eq!(read(), "{ \"hooks\": ", "invalid settings are left alone");
}

#[test]
fn the_agents_md_block_is_replaced_in_place_and_removed_without_a_trace() {
    let s = Scratch::new("connmd", "");
    let p = lamp(&s);
    let file = s.path().join("work/AGENTS.md");
    let args = ["connect", "agents-md", "--path", "work", "--yes"];
    owner(&s, &args);
    assert!(!std::fs::read_to_string(&file).unwrap().contains(&p), "static text only");
    owner(&s, &["connect", "agents-md", "--path", "work", "--remove", "--yes"]);
    assert!(!file.exists());

    std::fs::write(&file, "# Rules\n\nBe kind.\n").unwrap();
    owner(&s, &args);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.starts_with("# Rules\n\nBe kind.\n\n<!-- agentboard:start -->") && text.contains("compass brief"), "{text}");
    std::fs::write(&file, text.replace("As soon as", "OLD") + "\nAfter.\n").unwrap();
    owner(&s, &args);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text.clone() + "\nAfter.\n");
    std::fs::write(&file, &text).unwrap();
    owner(&s, &["connect", "agents-md", "--path", "work", "--remove", "--yes"]);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Rules\n\nBe kind.\n");
}

const FAKE_MODEL: &str = r#"
import { createMockModel } from "@oh-my-pi/pi-ai/providers/mock";
import * as fs from "node:fs";
export default function (pi: any) {
  const mock = createMockModel({ id: "scripted", provider: "agentboard-fake", handler: (ctx: any) => {
    fs.appendFileSync(process.env.PROBE!, JSON.stringify(ctx.systemPrompt) + "\n");
    return { content: ["ok"] };
  } });
  pi.registerProvider("agentboard-fake", {
    baseUrl: "https://fake.invalid/", apiKey: "unused", api: "agentboard-fake-api",
    streamSimple: (model: any, context: any, options: any) => mock.stream(model, context, options),
    models: [{ id: "scripted", name: "Scripted", reasoning: false, input: ["text"], cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 }, contextWindow: 100000, maxTokens: 8000 }],
  });
}
"#;

#[test]
fn a_connected_real_omp_has_the_brief_in_its_system_prompt() {
    let Some(bin) = real::real_omp() else {
        eprintln!("SKIPPED: omp is not installed");
        return;
    };
    let s = Scratch::new("connomp", "");
    lamp(&s);
    let d = s.path();
    let extension = d.join(".omp/agent/extensions/agentboard-brief.ts");
    owner(&s, &["connect", "omp", "--yes"]);
    assert!(owner(&s, &["connect", "omp", "--yes"]).contains("already connected"));
    std::fs::write(d.join("fake.ts"), FAKE_MODEL).unwrap();
    std::fs::create_dir(d.join("tmp")).unwrap();
    // read-only system, no network, and only this temporary home
    let out = Command::new("bwrap").args(["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--unshare-net", "--die-with-parent", "--bind"])
        .args([d, d]).arg("--chdir").arg(d.join("work")).arg(&bin)
        .args(["-p", "hello", "--model", "agentboard-fake/scripted", "--no-title", "-e"]).arg(d.join("fake.ts"))
        .env_clear().envs([("PATH", "/usr/bin:/bin".into()), ("HOME", d.as_os_str().to_owned()), ("TMPDIR", d.join("tmp").into()), ("PROBE", d.join("probe").into()),
            ("AGENTBOARD_CONFIG", d.join("config.toml").into()), ("AGENTBOARD_DATA_DIR", d.join("data").into())])
        .stdin(Stdio::null()).output().unwrap();
    let seen = std::fs::read_to_string(d.join("probe")).unwrap_or_else(|_| panic!("omp never asked the model: {out:?}"));
    assert!(seen.contains("Voice control (why: boring)"), "{seen}");
    owner(&s, &["connect", "omp", "--remove", "--yes"]);
    assert!(!extension.exists());
}
