//! "Plan with Hermes": opens an interactive Hermes session in a terminal window,
//! preloaded with the agentboard skill and a context-specific first message.
//! The session runs with `AGENTBOARD_ACTOR=hermes`, so the board's own rules (no
//! approving, deciding, forcing, uncaged starts) apply no matter what the skill says.

use crate::board::{missing_for_ready, Board};
use crate::error::{AbError, AbResult};
use crate::ids::{check_id, IdKind};
use crate::overview;
use crate::util::{now, write_atomic};

#[derive(Clone, Debug)]
pub enum HermesMode {
    /// Start a new project from a rough idea.
    NewProject,
    /// Continue planning/reviewing an existing project.
    Project(String),
    /// Help define one task (usually an idea) so it can become ready.
    Task(String),
}

const PREFACE: &str = "You are Hermes, the planner of the user's local AgentBoard. The `agentboard` skill is loaded: follow it. \
Your commands already run as actor `hermes`; you cannot approve, decide, force or start uncaged, and you must not try. \
Work WITH the user in this conversation: ask one or two questions at a time, propose, wait for their OK before you create or change things on the board, \
and say what you did after each step. Keep answers short. Ideas first, then well-defined tasks (description + acceptance criteria), then ask for runs. \
Never mark anything done, merge or push.\n\n";

pub fn build_prompt(board: &Board, mode: &HermesMode) -> AbResult<String> {
    let mut p = String::from(PREFACE);
    match mode {
        HermesMode::NewProject => {
            p.push_str(
"## Task: kick off a NEW project with the user\n\
The user has a rough idea and wants to turn it into a plan and then into work for coding agents. Do this in order, one step at a time:\n\
1. Interview: what is the goal / problem, who is it for, what exists already (folder, repo, code), constraints (tech, time, things that must not change), and what a good first version looks like. Do not invent answers.\n\
2. Propose a short concept: goal in 2-3 sentences, architecture overview (a few bullets), and the main risks / open decisions. Iterate until the user is happy.\n\
3. Propose a task breakdown: small tasks (each doable by one coding agent in one sitting), with dependencies, and which can run in parallel. For code tasks note which files/areas they touch so overlaps are visible.\n\
4. After the user agrees: `agentboard project create ...`, tell the user which repo or folder to register (`project add-repo` / `add-folder` ask for the user's own confirmation on their terminal, you cannot do it; for a brand-new folder ask first before creating it or running `git init`; new folders go in the projects dir shown by `agentboard config` (\"new projects\", default ~/Agentboard/<short-name>), never directly in the home folder; a repo needs an initial commit), write goal and architecture into the project, record open questions as decisions, create all tasks as ideas with dependencies.\n\
5. Define the first few tasks together with the user (description, acceptance criteria, proof you expect), mark them ready, and request runs for the ones that can start now (`agentboard run request`). Tell the user these wait for their approval in the AgentBoard window (Agents view).\n\
6. Finish with a 5-line summary: what exists, what is ready, what waits for the user.\n\n\
Start now by greeting the user in one sentence and asking the first question.\n");
        }
        HermesMode::Project(id) => {
            check_id(IdKind::Project, id)?;
            let _ = board.reconcile();
            let o = overview::project_overview(board, id, 0, 25)?;
            p.push_str("## Task: continue with an existing project\n");
            p.push_str("Here is the current compact overview (read details per task only when needed):\n\n```\n");
            p.push_str(&overview::render_overview(&o));
            p.push_str("```\n\nStart by summarizing in 3-5 lines where the project stands and what you suggest as the next step (defining ideas, starting ready tasks, reviewing finished work, resolving open decisions, or planning more). Then ask the user what they want to do.\n");
        }
        HermesMode::Task(id) => {
            let t = board.get_task(id)?;
            let missing = missing_for_ready(&t.description, &t.goal, &t.acceptance_criteria);
            p.push_str(&format!("## Task: define this task together with the user\nProject {}, task {} (status {}).\n\n", t.project_id, t.id, t.status));
            p.push_str(&format!("Title: {}\nDescription: {}\nGoal: {}\nAcceptance criteria: {}\nInputs: {}\nConstraints: {}\nProof expected: {}\n\n", t.title, or_none(&t.description), or_none(&t.goal), or_none(&t.acceptance_criteria), or_none(&t.inputs), or_none(&t.constraints), or_none(&t.required_evidence)));
            if missing.is_empty() {
                p.push_str("It already has a description and acceptance criteria. Check with the user whether it is really clear, then offer to mark it ready and request a run.\n");
            } else {
                p.push_str(&format!("Still missing for \"ready\": {}.\n", missing.join("; ")));
            }
            p.push_str("Look at the repository if the task is about code (read-only: you may read files), ask the user the few questions that are needed, then update the task (`agentboard task update ...`), and once the user agrees mark it ready (`agentboard task move <id> ready`) and request a run. Start by saying in one sentence what you understood and ask your first question.\n");
        }
    }
    Ok(p)
}

fn or_none(s: &str) -> String {
    if s.trim().is_empty() { "(empty)".into() } else { crate::util::clip(s.trim(), 600) }
}

/// Open a terminal window with an interactive Hermes session. Returns a short description.
pub fn launch(board: &Board, mode: &HermesMode) -> AbResult<String> {
    let prompt = build_prompt(board, mode)?;
    let dir = board.cfg.data_dir().join("hermes");
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    let stamp = now().replace([':', '.'], "-");
    let file = dir.join(format!("start-{stamp}.md"));
    write_atomic(&file, prompt.as_bytes())?;
    let h = &board.cfg.hermes;
    let mut argv = vec![h.binary.clone(), "chat".into(), "-s".into(), "agentboard".into()];
    argv.extend(h.args.iter().cloned());
    argv.push("--query-file".into());
    argv.push(file.display().to_string());
    let mut env = vec![("AGENTBOARD_ACTOR".to_string(), "hermes".to_string())];
    for k in ["AGENTBOARD_CONFIG", "AGENTBOARD_DATA_DIR"] {
        if let Ok(v) = std::env::var(k) {
            env.push((k.to_string(), v));
        }
    }
    if let Ok(bin) = crate::runs::locate_cli() {
        if let Some(dir) = bin.parent() {
            let path = std::env::var("PATH").unwrap_or_default();
            env.push(("PATH".to_string(), format!("{}:{path}", dir.display())));
        }
    }
    let title = match mode {
        HermesMode::NewProject => "Hermes - new project".to_string(),
        HermesMode::Project(_) => "Hermes - project planning".to_string(),
        HermesMode::Task(id) => format!("Hermes - define {id}"),
    };
    crate::terminal::spawn_in_terminal(&board.cfg, "ab-hermes", &title, &argv, &env).map_err(|e| match e {
        AbError::Environment(m) => AbError::Environment(format!("{m} (is `{}` installed and in PATH?)", h.binary)),
        e => e,
    })?;
    Ok(format!("Hermes session opened ({}). Its first message is in {}", title, file.display()))
}
