//! Project export (JSON + Markdown) and database backup.
//!
//! Not included: credentials, terminal histories, binary data, git
//! repositories. Artifacts and worktrees are exported as references with an
//! `exists` flag so missing files are visible.

use crate::board::Board;
use crate::error::{AbError, AbResult};
use crate::model::*;
use crate::util::{now, one_line};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn path_ref(p: &str) -> Value {
    json!({"path": p, "exists": Path::new(p).exists()})
}

fn list_artifacts(dir: &Path) -> Vec<Value> {
    let mut v = vec![];
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if let Ok(m) = e.metadata() {
                if m.is_file() {
                    v.push(json!({"name": e.file_name().to_string_lossy(), "bytes": m.len()}));
                }
            }
        }
    }
    v
}

pub fn export_json(board: &Board, project_id: &str) -> AbResult<Value> {
    let project = board.get_project(project_id)?;
    let tasks = board.list_all_tasks(project_id)?;
    let mut task_vals = vec![];
    for t in &tasks {
        let runs = board.list_runs_for_task(&t.id)?;
        let reports = board.list_reports(&t.id)?;
        let run_vals: Vec<Value> = runs
            .iter()
            .map(|r| {
                json!({
                    "id": r.id, "status": r.status, "status_note": r.status_note, "caged": r.caged,
                    "permissions": r.permissions,
                    "created_at": r.created_at, "started_at": r.started_at, "ended_at": r.ended_at, "exit_code": r.exit_code,
                    "last_event_at": r.last_event_at, "activity": r.activity,
                    "harness": r.harness, "model": r.model, "created_by": r.created_by,
                    "branch": r.branch, "base_ref": r.base_ref, "base_commit": r.base_commit,
                    "worktree": r.worktree_path.as_deref().map(path_ref),
                    "workdir": path_ref(&r.workdir),
                    "artifacts": list_artifacts(&board.cfg.run_dir(&r.id).join("artifacts")),
                    "messages_from_the_orchestrator": board.list_run_messages(&r.id).unwrap_or_default(),
                })
            })
            .collect();
        let events = board.list_events(None, Some(&t.id), None, 10_000, 0)?;
        let mut tv = serde_json::to_value(t)?;
        tv["runs"] = json!(run_vals);
        tv["reports"] = serde_json::to_value(&reports)?;
        tv["notes"] = serde_json::to_value(board.list_task_notes(&t.id)?)?;
        tv["history"] = serde_json::to_value(events.into_iter().rev().collect::<Vec<_>>())?;
        tv["evidence_issues"] = json!(if t.status == TaskStatus::Done { vec![] } else { board.evidence_issues(t)? });
        task_vals.push(tv);
    }
    let repos = board.list_repositories(project_id)?;
    let folders = board.list_work_folders(project_id)?;
    Ok(json!({
        "format": "agentboard.export.v1",
        "exported_at": now(),
        "note": "No credentials, terminal histories, binaries or git repositories are included. Paths are references; check the `exists` flags.",
        "project": project,
        "repositories": repos.iter().map(|r| json!({"id": r.id, "label": r.label, "default_base": r.default_base, "location": path_ref(&r.path)})).collect::<Vec<_>>(),
        "work_folders": folders.iter().map(|f| json!({"label": f.label, "location": path_ref(&f.path)})).collect::<Vec<_>>(),
        "compass": {"mode": board.project_mode(project_id)?, "entries": board.compass_entries(project_id)?},
        "blocks": board.list_blocks(project_id)?,
        "decisions": board.list_decisions(project_id, None)?,
        "advisory_sessions": board.list_advisory(Some(project_id), None)?.iter().map(|a| json!({"id": a.id, "kind": a.kind, "status": a.status, "task_id": a.task_id, "report_id": a.report_id, "claim": a.claim, "requested_by": a.requested_by, "model": a.model, "created_at": a.created_at, "ended_at": a.ended_at})).collect::<Vec<_>>(),
        "tasks": task_vals,
        "project_history": board.list_events(Some(project_id), None, None, 10_000, 0)?.into_iter().rev().collect::<Vec<_>>(),
    }))
}

fn md_list(s: &mut String, title: &str, v: &[String]) {
    if !v.is_empty() {
        s.push_str(&format!("**{title}**\n"));
        for x in v {
            s.push_str(&format!("- {}\n", x.replace('\n', " ")));
        }
        s.push('\n');
    }
}

pub fn export_markdown(board: &Board, project_id: &str) -> AbResult<String> {
    let j = export_json(board, project_id)?;
    let p = board.get_project(project_id)?;
    let mut s = String::new();
    s.push_str(&format!("# {}\n\n", p.name));
    s.push_str(&format!("_Project id `{}` · exported {}_\n\n", p.id, j["exported_at"].as_str().unwrap_or("")));
    if !p.description.trim().is_empty() {
        s.push_str(&format!("{}\n\n", p.description.trim()));
    }
    s.push_str(&format!("## Goal\n\n{}\n\n", if p.goal.trim().is_empty() { "_not set_" } else { p.goal.trim() }));
    s.push_str(&format!("## Architecture\n\n{}\n\n", if p.architecture.trim().is_empty() { "_not set_" } else { p.architecture.trim() }));
    s.push_str("## Repositories and folders\n\n");
    for r in j["repositories"].as_array().into_iter().flatten() {
        s.push_str(&format!("- repo `{}` {} — `{}`{}\n", r["id"].as_str().unwrap_or(""), r["label"].as_str().unwrap_or(""), r["location"]["path"].as_str().unwrap_or(""), if r["location"]["exists"] == json!(false) { " **(MISSING)**" } else { "" }));
    }
    for f in j["work_folders"].as_array().into_iter().flatten() {
        s.push_str(&format!("- folder {} — `{}`{}\n", f["label"].as_str().unwrap_or(""), f["location"]["path"].as_str().unwrap_or(""), if f["location"]["exists"] == json!(false) { " **(MISSING)**" } else { "" }));
    }
    let entries = board.compass_entries(project_id)?;
    if !entries.is_empty() {
        s.push_str("\n## Compass\n\n");
        for e in &entries {
            s.push_str(&format!("- **{}** {} `{}`", e.section.label(), one_line(&e.text), e.id));
            if !e.reason.is_empty() { s.push_str(&format!(" — why: {}", one_line(&e.reason))); }
            if !e.quote.is_empty() { s.push_str(&format!(" — owner: \"{}\"", one_line(&e.quote))); }
            s.push('\n');
        }
    }
    let blocks = board.list_blocks(project_id)?;
    if !blocks.is_empty() {
        s.push_str("\n## Blocks\n\n");
        for b in &blocks {
            let d = &b.data;
            s.push_str(&format!("- {} / {}: **{}** [{}{}] `{}` {}\n", b.direction, b.part, d.title, d.stage, if b.choice.is_empty() { String::new() } else { format!(", {}", b.choice) }, b.id, one_line(&d.what)));
            for (name, v) in [("gives", &d.gives), ("needs", &d.needs), ("effort", &d.effort), ("evidence", &d.evidence), ("where", &d.location)] {
                if !v.trim().is_empty() { s.push_str(&format!("  - {name}: {}\n", one_line(v))); }
            }
        }
    }
    s.push_str("\n## Decisions\n\n");
    let decisions = board.list_decisions(project_id, None)?;
    if decisions.is_empty() {
        s.push_str("_none_\n\n");
    }
    for d in &decisions {
        s.push_str(&format!("- **{}** [{}] `{}`{}\n", d.title, d.status, d.id, d.task_id.as_ref().map(|t| format!(" (task `{t}`)")).unwrap_or_default()));
        if let Some(id) = &d.knowledge_id { s.push_str(&format!("  - technical decision: `{id}`\n")); }
        if !d.body.trim().is_empty() {
            s.push_str(&format!("  - question: {}\n", d.body.trim().replace('\n', " ")));
        }
        if !d.outcome.trim().is_empty() {
            s.push_str(&format!("  - outcome: {} (by {} at {})\n", d.outcome.trim().replace('\n', " "), d.decided_by.clone().unwrap_or_default(), d.decided_at.clone().unwrap_or_default()));
        }
    }
    s.push_str("\n## Tasks\n\n");
    for t in board.list_all_tasks(project_id)? {
        s.push_str(&format!("### {} `{}`\n\n", t.title, t.id));
        s.push_str(&format!("- type: {} · status: **{}** (since {}){}\n", t.task_type, t.status, t.status_changed_at, if t.blocked_reason.is_empty() { String::new() } else { format!(" · blocked: {}", t.blocked_reason) }));
        if let Some(d) = &t.dropped {
            s.push_str(&format!("- **DROPPED** by {} at {}: {}\n", d.dropped_by, d.dropped_at, d.reason.trim()));
        }
        if !t.dependencies.is_empty() {
            s.push_str(&format!("- depends on: {}\n", t.dependencies.iter().map(|d| format!("`{d}`")).collect::<Vec<_>>().join(", ")));
        }
        s.push('\n');
        for (title, v) in [("Description", &t.description), ("Goal", &t.goal), ("Inputs", &t.inputs), ("Constraints", &t.constraints), ("Interface contract", &t.interface_contract), ("Acceptance criteria", &t.acceptance_criteria), ("Required evidence", &t.required_evidence)] {
            if !v.trim().is_empty() {
                s.push_str(&format!("**{title}:** {}\n\n", v.trim()));
            }
        }
        for r in board.list_runs_for_task(&t.id)? {
            s.push_str(&format!(
                "- run `{}`: {} {}{} · branch {} · base {}\n",
                r.id, r.status, if r.caged { "caged" } else { "**UNCAGED**" },
                r.exit_code.map(|c| format!(" (exit {c})")).unwrap_or_default(),
                r.branch.clone().unwrap_or_else(|| "-".into()),
                r.base_commit.clone().unwrap_or_else(|| "-".into())
            ));
        }
        s.push('\n');
        for rep in board.list_reports(&t.id)? {
            match (&rep.valid, &rep.body) {
                (true, Some(b)) => {
                    s.push_str(&format!("#### Report `{}` ({}, {}, from {}) — agent statement, not proof\n\n{}\n\n", rep.id, b.report_type, rep.received_at, rep.source, b.summary.trim()));
                    md_list(&mut s, "Changes", &b.changes);
                    md_list(&mut s, "Open items", &b.open_items);
                    md_list(&mut s, "Decisions needed", &b.decisions_needed);
                    md_list(&mut s, "Risks", &b.risks);
                    if !b.tests.is_empty() {
                        s.push_str("**Tests**\n");
                        for t in &b.tests {
                            s.push_str(&format!("- [{}] {}{}\n", t.result, t.command_or_description.replace('\n', " "), t.evidence_reference.as_ref().map(|e| format!(" — evidence: {e}")).unwrap_or_default()));
                        }
                        s.push('\n');
                    }
                }
                _ => s.push_str(&format!("#### Report `{}` REJECTED: {}\n\n", rep.id, rep.rejection_reason.clone().unwrap_or_default())),
            }
        }
        s.push_str("**History**\n");
        for e in board.list_events(None, Some(&t.id), None, 10_000, 0)?.into_iter().rev() {
            if matches!(e.kind.as_str(), "task.created" | "task.moved" | "task.review_requested" | "task.approved_done" | "run.created" | "run.ended" | "run.marked" | "run.reconciled" | "report.received" | "report.rejected" | "report.submitted" | "decision.decided" | "task.updated") {
                s.push_str(&format!("- {} {} `{}` {}\n", e.ts, e.actor, e.kind, e.message.replace('\n', " ")));
            }
        }
        s.push('\n');
    }
    Ok(s)
}

/// Write both formats into the exports directory (or `dir`). Never overwrites.
pub fn write_export(board: &Board, project_id: &str, dir: Option<&Path>) -> AbResult<(PathBuf, PathBuf)> {
    let dir = dir.map(|d| d.to_path_buf()).unwrap_or_else(|| board.cfg.exports_dir());
    std::fs::create_dir_all(&dir)?;
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    let base = format!("{project_id}-{stamp}");
    let (jp, mp) = (dir.join(format!("{base}.json")), dir.join(format!("{base}.md")));
    if jp.exists() || mp.exists() {
        return Err(AbError::Conflict(format!("export files {base}.* already exist")));
    }
    crate::util::write_atomic(&jp, serde_json::to_string_pretty(&export_json(board, project_id)?)?.as_bytes())?;
    crate::util::write_atomic(&mp, export_markdown(board, project_id)?.as_bytes())?;
    Ok((jp, mp))
}

/// Consistent online backup of the database (VACUUM INTO). Never overwrites.
pub fn backup_database(board: &Board, dest: Option<&Path>) -> AbResult<PathBuf> {
    let dest = match dest {
        Some(d) => d.to_path_buf(),
        None => board.cfg.data_dir().join("backups").join(format!("board-{}.sqlite3", chrono::Utc::now().format("%Y%m%dT%H%M%SZ"))),
    };
    if dest.exists() {
        return Err(AbError::Conflict(format!("{} already exists", dest.display())));
    }
    if let Some(p) = dest.parent() {
        std::fs::create_dir_all(p)?;
    }
    board.conn.execute("VACUUM INTO ?1", [dest.to_string_lossy().as_ref()])?;
    Ok(dest)
}
