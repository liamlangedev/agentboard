//! The runner: executes inside the tmux session of a run (`agentboard runner <run-id>`).
//!
//! It starts the agent (omp) interactively (caged unless the run was explicitly
//! started uncaged), keeps the terminal attached to it, records its process identity and
//! its end, and ingests reports/lifecycle events from the run's output
//! directory while it runs. It never retries and never starts the agent twice.

use crate::board::{log_event, Board};
use crate::cage::{self, CagePlan};
use crate::db::with_tx;
use crate::error::{AbError, AbResult};
use crate::model::*;
use crate::procinfo;
use crate::tmux;
use crate::util::now;
use rusqlite::params;
use serde_json::json;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn banner(run: &Run, plan: &CagePlan, task: &Task, run_dir: &std::path::Path) {
    println!("\x1b[1m── AgentBoard run {} ── task {} ──\x1b[0m", run.id, run.task_id);
    println!("task:      {}", crate::util::one_line(&task.title));
    if plan.caged {
        println!("cage:      ACTIVE (bubblewrap)   network: {}", if plan.network { "yes" } else { "no" });
    } else {
        println!("cage:      \x1b[1;31mNONE — UNCAGED RUN (explicitly chosen by the user)\x1b[0m");
    }
    println!("workspace: {}", plan.workdir);
    println!("agent:     {}{}", run.harness.label(), plan.agent.as_ref().and_then(|a| a.binary.as_ref()).map(|b| format!("  {}", b.short())).unwrap_or_default());
    if !plan.device_nodes.is_empty() {
        println!("devices:   {}", plan.devices);
    }
    if let Some(note) = crate::omp::credential_note(run_dir) {
        println!("{note}");
    }
    if let Some(b) = &run.branch {
        println!("branch:    {}  (base {})", b, run.base_commit.clone().unwrap_or_default());
    }
    if let Some(from) = &run.resumed_from {
        println!("resumed:   the conversation and workspace of run {from} continue here; nothing was sent, the agent waits for you");
    }
    println!("closing this window ends {} when it is idle; while it is working it keeps running. Detach with Ctrl-b d.", run.harness.label());
    println!();
}

pub fn run_runner(run_id: &str) -> i32 {
    match runner_inner(run_id) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("\x1b[1;31mrunner error: {e}\x1b[0m");
            // Best effort: record failure if the run is still "starting".
            if let Ok(b) = Board::open_default() {
                let failed = with_tx(&b.conn, |c| {
                    let n = c.execute(
                        "UPDATE runs SET status='failed', status_note=?, ended_at=? WHERE id=? AND status IN ('starting')",
                        params![format!("runner error: {e}"), now(), run_id],
                    )?;
                    Ok(n == 1)
                });
                // A pre-spawn error (for example a changed omp binary) still ends this run's
                // preparation. Do not leave its short-lived login token behind. If this was a
                // duplicate runner for an already active run, the CAS above changes no row and
                // its credential remains available to the actual runner.
                if matches!(failed, Ok(true)) {
                    crate::omp::remove_credential(&b.cfg.run_dir(run_id));
                }
            }
            1
        }
    }
}

fn runner_inner(run_id: &str) -> AbResult<i32> {
    let board = Board::open_default()?;
    let run = board.get_run(run_id)?;
    if run.status != RunStatus::Starting {
        return Err(AbError::Conflict(format!("run {run_id} is {}, not starting; refusing to start {} a second time", run.status, run.harness.label())));
    }
    let task = board.get_task(&run.task_id)?;
    let plan: CagePlan = serde_json::from_value(run.permissions.clone()).map_err(|e| AbError::Other(format!("stored permissions unreadable: {e}")))?;
    if plan.caged != run.caged {
        return Err(AbError::Invalid("stored cage plan does not match the run's caged flag".into()));
    }
    // Register process identity; CAS so a second runner for the same run cannot proceed.
    let me = std::process::id() as i64;
    let my_start = procinfo::starttime(me);
    let boot = procinfo::boot_id();
    let claimed = with_tx(&board.conn, |c| {
        let n = c.execute(
            "UPDATE runs SET runner_pid=?, runner_starttime=?, boot_id=?, status_note='runner started' WHERE id=? AND status='starting' AND runner_pid IS NULL",
            params![me, my_start, boot, run_id],
        )?;
        if n == 1 {
            log_event(c, "runner", Some(&run.project_id), Some(&run.task_id), Some(run_id), "run.runner_started", "", json!({"runner_pid": me}))?;
        }
        Ok(n == 1)
    })?;
    if !claimed {
        return Err(AbError::Conflict(format!("run {run_id} already has a runner")));
    }
    banner(&run, &plan, &task, &board.cfg.run_dir(run_id));

    let who = run.harness.label();
    // omp: the program that runs is the one that was previewed (path, sha256, version).
    if let Some(approved) = plan.agent.as_ref().and_then(|a| a.binary.as_ref()) {
        let (now_id, _) = crate::omp::identity(&board.cfg)?;
        if &now_id != approved {
            return Err(AbError::Environment(format!("the omp program changed after the start was previewed (previewed {}, found {}); {who} was NOT started", approved.short(), now_id.short())));
        }
    }
    let (pi_argv, pi_env) = board.agent_command(&run, &plan)?;
    let mut cmd: Command;
    if plan.caged {
        // Fail-closed: re-run the isolation probe right before the agent starts.
        let args = board.cage_args(&run, &plan)?;
        let probe = cage::preflight(&board.cfg, &args, &plan);
        if !probe.ok {
            return Err(AbError::Environment(format!("cage preflight failed; {who} was NOT started: {}", probe.output)));
        }
        println!("cage preflight: ok");
        cmd = Command::new(&board.cfg.cage.bwrap);
        cmd.args(&args).args(&pi_argv);
    } else {
        cmd = Command::new(&pi_argv[0]);
        cmd.args(&pi_argv[1..]);
        cmd.current_dir(&plan.workdir);
        cmd.env("AGENTBOARD_RUN_ID", &run.id)
            .env("AGENTBOARD_TASK_ID", &task.id)
            .env("AGENTBOARD_MESSAGES", board.cfg.run_dir(run_id).join("input/messages"));
        for (k, v) in &pi_env {
            cmd.env(k, v);
        }
    }
    // The runner ignores Ctrl-C (the agent handles keys itself); it must get default dispositions.
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGQUIT, libc::SIG_IGN);
        cmd.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            libc::signal(libc::SIGQUIT, libc::SIG_DFL);
            Ok(())
        });
    }
    let term_flag = Arc::new(AtomicBool::new(false));
    let hup_flag = Arc::new(AtomicBool::new(false));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&term_flag));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGHUP, Arc::clone(&hup_flag));
    // Only the two project knowledge reads are available on this socket; no board actions.
    let stop = Arc::new(AtomicBool::new(false));
    let bridge = crate::bridge::serve_worker(
        board.cfg.clone(), run.project_id.clone(), board.cfg.run_dir(run_id).join("input/k.sock"),
        Arc::clone(&stop), run.id.clone(),
    )?;
    let mut child = cmd.spawn().map_err(|e| AbError::Environment(format!("cannot start {who}: {e}")))?;
    let child_pid = child.id() as i64;
    let child_start = procinfo::starttime(child_pid);
    with_tx(&board.conn, |c| {
        c.execute(
            "UPDATE runs SET status='running', status_note='', pi_pid=?, pi_starttime=?, started_at=? WHERE id=? AND status='starting'",
            params![child_pid, child_start, now(), run_id],
        )?;
        log_event(c, "runner", Some(&run.project_id), Some(&run.task_id), Some(run_id), "run.started", &format!("{who} process started"), json!({"pid": child_pid, "caged": plan.caged, "harness": run.harness.as_str()}))
    })?;

    let mut forwarded = false;
    // Closing the last terminal window of an IDLE run ends it (a working agent keeps going).
    // Only after a window was attached at least once, so headless runs are left alone.
    let mut had_client = false;
    let mut idle_unattended: Option<Instant> = None;
    let mut auto_closed = false;
    let mut last_ingest = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {}
            Err(e) => return Err(AbError::Other(format!("wait failed: {e}"))),
        }
        if (term_flag.load(Ordering::Relaxed) || hup_flag.load(Ordering::Relaxed)) && !forwarded {
            forwarded = true;
            unsafe { libc::kill(child_pid as i32, libc::SIGTERM) };
        }
        if last_ingest.elapsed() >= Duration::from_millis(1000) {
            last_ingest = Instant::now();
            if let Ok(r) = board.get_run(run_id) {
                let _ = board.ingest_run_output(&r);
            }
            let attached = tmux::client_count(&board.cfg, &run.tmux_session);
            if attached.map(|n| n > 0).unwrap_or(false) {
                had_client = true;
                idle_unattended = None;
            } else if had_client && attached == Some(0) && !forwarded {
                let idle = board.get_run(run_id).map(|r| r.status == RunStatus::WaitingForUser).unwrap_or(false);
                if idle {
                    let since = *idle_unattended.get_or_insert_with(Instant::now);
                    if since.elapsed() >= Duration::from_secs(3) {
                        auto_closed = true;
                        forwarded = true;
                        unsafe { libc::kill(child_pid as i32, libc::SIGTERM) };
                    }
                } else {
                    idle_unattended = None;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    stop.store(true, Ordering::Relaxed);
    let _ = bridge.join();
    // The login token of the run is only needed while the agent runs.
    crate::omp::remove_credential(&board.cfg.run_dir(run_id));
    // Final ingest, then record the end.
    if let Ok(r) = board.get_run(run_id) {
        let _ = board.ingest_run_output(&r);
    }
    let (new_status, note) = match (status.code(), status.signal()) {
        _ if auto_closed => (RunStatus::Exited, "closed together with its window while idle (nothing was running)".to_string()),
        (Some(0), _) => (RunStatus::Exited, format!("{who} exited with code 0 (process success only; says nothing about task completion)")),
        (Some(c), _) => (RunStatus::Failed, format!("{who} exited with code {c}")),
        (None, Some(s)) if forwarded => {
            let marker = board.cfg.run_dir(run_id).join("state/stop-requested").exists();
            let src = if marker {
                "stop requested from AgentBoard".to_string()
            } else if hup_flag.load(Ordering::Relaxed) {
                "the terminal/tmux session went away (SIGHUP), not requested via AgentBoard".to_string()
            } else {
                "SIGTERM from outside AgentBoard (e.g. tmux server or session killed)".to_string()
            };
            (RunStatus::Interrupted, format!("{who} ended by signal {s}: {src}"))
        }
        (None, Some(s)) => (RunStatus::Failed, format!("{who} was killed by signal {s}")),
        _ => (RunStatus::Unknown, "unknown exit state".into()),
    };
    let has_final = board
        .list_reports_for_run(run_id)?
        .iter()
        .any(|r| r.valid && r.body.as_ref().map(|b| b.report_type == ReportType::Final).unwrap_or(false));
    with_tx(&board.conn, |c| {
        c.execute("UPDATE runs SET exit_code=?, ended_at=COALESCE(ended_at, ?) WHERE id=?", params![status.code(), now(), run_id])?;
        let n = c.execute(
            "UPDATE runs SET status=?, status_note=? WHERE id=? AND status IN ('starting','running','waiting_for_user','unknown')",
            params![new_status.as_str(), note, run_id],
        )?;
        log_event(
            c, "runner", Some(&run.project_id), Some(&run.task_id), Some(run_id), "run.ended",
            &format!("{new_status}: {note}"),
            json!({"status": new_status.as_str(), "exit_code": status.code(), "final_report": has_final, "status_applied": n > 0}),
        )
    })?;
    // what the work looked like when the run ended: the candidate a review is bound to
    board.seal_run_candidate(run_id, "run_end");
    // a private GitHub copy of the run's commits; never fails the run (see github.rs)
    if let Ok(r) = board.get_run(run_id) {
        crate::github::auto_after_run(&crate::github::Github::from_config(&board.cfg), &board, &r);
    }
    if auto_closed {
        // nobody is looking: remove the session instead of leaving a dead window behind
        let _ = tmux::kill_session(&board.cfg, &run.tmux_session);
        return Ok(0);
    }
    println!();
    println!("\x1b[1m── run ended: {new_status} ──\x1b[0m {note}");
    if has_final {
        println!("final report: received (the task still needs your review)");
    } else {
        println!("\x1b[1;33mfinal report: MISSING\x1b[0m — the task is not considered finished.");
    }
    println!("This tmux window stays open so you can read the output. Close it with Ctrl-b & or from the board.");
    Ok(0)
}
