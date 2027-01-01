//! What an agent program calls when a session starts. A hook must never disturb that session: whatever
//! goes wrong (no board, older database, unknown folder, strange input) it prints nothing and exits 0.

use agentboard_core::{db, AbResult, Board, Config};
use clap::{Subcommand, ValueEnum};
use serde_json::{json, Value};
use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Subcommand)]
pub(super) enum HookCmd {
    /// The compass brief for a new, resumed or just compacted session.
    SessionStart {
        /// claude: reads Claude Code's JSON from stdin and answers in its hook format.
        #[arg(long, value_enum, default_value = "text")]
        format: Format,
    },
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
pub(super) enum Format {
    Claude,
    Text,
}

/// Where a session belongs, most precise first. CLAUDE_PROJECT_DIR helps when Claude moved to an
/// unregistered folder, and for MCP servers, whose working directory Claude Code does not document.
pub(super) fn start_folders(cwd: Option<PathBuf>) -> Vec<PathBuf> {
    cwd.or_else(|| std::env::current_dir().ok()).into_iter()
        .chain(std::env::var_os("CLAUDE_PROJECT_DIR").map(PathBuf::from)).collect()
}

/// The one project of these folders, or what to tell the agent instead.
pub(super) fn folder_scope(b: &Board, folders: &[PathBuf]) -> AbResult<Result<String, String>> {
    let found = b.projects_for_any(folders)?;
    Ok(match found.as_slice() {
        [one] => Ok(one.id.clone()),
        [] => Err("a project for this folder. The owner can register it with `agentboard project add-folder <project> <path>` or `add-repo`, or start the server with --project".into()),
        many => Err(format!("a single project for this folder; it belongs to several: {}. The owner can start the server with --project",
            many.iter().map(|p| format!("{} ({})", p.id, agentboard_core::util::one_line(&p.name))).collect::<Vec<_>>().join(", "))),
    })
}

pub(super) fn run(HookCmd::SessionStart { format }: HookCmd) {
    let mut input = Value::Null;
    if format == Format::Claude && !std::io::stdin().is_terminal() {
        let mut text = String::new();
        let _ = std::io::stdin().take(1024 * 1024).read_to_string(&mut text);
        input = serde_json::from_str(&text).unwrap_or_default();
    }
    let folders = start_folders(input["cwd"].as_str().map(PathBuf::from));
    let Ok(Some(mut text)) = brief(&folders) else { return };
    if input["source"] == "compact" {
        text.insert_str(0, "Your context was just compacted. What follows is current and still holds, also where the summary does not mention it.\n\n");
    }
    if format == Format::Claude {
        text = json!({"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": text}}).to_string();
    }
    let _ = writeln!(std::io::stdout(), "{}", text.trim_end());
}

fn brief(folders: &[PathBuf]) -> AbResult<Option<String>> {
    let cfg = Config::load()?;
    let conn = db::open_read_only(&cfg.db_path())?;
    conn.busy_timeout(Duration::from_secs(1))?; // the session waits for this answer
    let b = Board { conn, cfg };
    let found = b.projects_for_any(folders)?;
    Ok(match found.as_slice() {
        [] => None,
        [one] => Some(b.compass_brief(&one.id)?),
        many => Some(format!(
            "This folder belongs to several AgentBoard projects: {}.\nBefore proposing anything, read the page of the one this session is about with `agentboard --actor agent compass brief <id>`; ask the owner if it is unclear.\n",
            many.iter().map(|p| format!("{} ({})", p.id, agentboard_core::util::one_line(&p.name))).collect::<Vec<_>>().join(", ")
        )),
    })
}
