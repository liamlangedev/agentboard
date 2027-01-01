//! Compass commands. The core owns the quote rule.

use crate::{emit, Ctx};
use agentboard_core::compass::{CompassEntry, EntryDraft, Mode, Section};
use agentboard_core::util::{ago, sanitize_display};
use agentboard_core::{conflict, AbResult};
use clap::Subcommand;
use serde_json::json;
use std::path::PathBuf;

#[derive(Subcommand)]
pub(super) enum CompassCmd {
    /// The short page an agent session starts with. Without a project it is found from the current folder.
    Brief {
        project: Option<String>,
        /// Find the project from this folder instead of the current one.
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// Cheap staleness check, no model: dates that passed, points rejected and alive, missing files, old decisions.
    Check { project: String },
    /// All current entries with their quotes and ages.
    Show { project: String },
    /// Add a point. Sections: fixed, rejected, next, open, idea. Agents need --quote for fixed and rejected.
    Add {
        project: String,
        section: String,
        text: String,
        #[arg(long, default_value = "")]
        reason: String,
        /// The owner's own words.
        #[arg(long, default_value = "")]
        quote: String,
        /// Task id, decision id or file path the point depends on.
        #[arg(long = "ref", default_value = "")]
        reference: String,
    },
    /// Move a point to another section.
    Move {
        id: String,
        section: String,
        #[arg(long, default_value = "")]
        reason: String,
        #[arg(long, default_value = "")]
        quote: String,
    },
    /// The point still holds.
    Confirm {
        id: String,
        #[arg(long, default_value = "")]
        quote: String,
    },
    /// Take a point off the page (it stays in the history).
    Remove {
        id: String,
        #[arg(long, default_value = "")]
        reason: String,
        #[arg(long, default_value = "")]
        quote: String,
    },
    /// Show or set the mode: explore (collect and sort) or build (work on cards).
    Mode {
        project: String,
        mode: Option<String>,
        #[arg(long, default_value = "")]
        quote: String,
    },
}

fn line(e: &CompassEntry) -> String {
    let mut s = format!("  {}  {}", e.id, sanitize_display(&e.text));
    if !e.reason.is_empty() { s.push_str(&format!("\n      why: {}", sanitize_display(&e.reason))); }
    if !e.quote.is_empty() { s.push_str(&format!("\n      owner: \"{}\"", sanitize_display(&e.quote))); }
    s.push_str(&format!("\n      {} by {}", ago(&e.updated_at), e.created_by));
    if let Some(c) = &e.confirmed_at { s.push_str(&format!(", confirmed {}", ago(c))); }
    s.push('\n');
    s
}

pub(super) fn run(ctx: &Ctx, c: CompassCmd) -> AbResult<()> {
    let b = &ctx.board;
    let done = |e: CompassEntry| emit(ctx, &e, || format!("{}: {} [{}]\n", e.section.as_str(), sanitize_display(&e.text), e.id));
    match c {
        CompassCmd::Brief { project, path } => {
            let id = match project {
                Some(p) => p,
                None => {
                    let path = match path { Some(p) => p, None => std::env::current_dir()? };
                    let found = b.projects_for_path(&path)?;
                    match found.as_slice() {
                        [one] => one.id.clone(),
                        [] => return Err(agentboard_core::AbError::NotFound(format!("a project for {} (register the folder with `agentboard project add-folder` or `add-repo`)", path.display()))),
                        many => return Err(conflict!("{} belongs to several projects: {}", path.display(), many.iter().map(|p| format!("{} {}", p.id, p.name)).collect::<Vec<_>>().join(", "))),
                    }
                }
            };
            let text = b.compass_brief(&id)?;
            emit(ctx, json!({"project_id": id, "text": text}), || text.clone());
        }
        CompassCmd::Check { project } => {
            let flags = b.compass_check(&project)?;
            emit(ctx, json!({"project_id": project, "flags": flags}), || {
                if flags.is_empty() { return "Nothing suspicious.\n".into(); }
                flags.iter().map(|f| format!("- {}\n    {}{}\n", sanitize_display(&f.message), f.command, f.entry_id.as_ref().map_or(String::new(), |e| format!("   [{e}]"))))
                    .collect()
            });
        }
        CompassCmd::Show { project } => {
            let p = b.get_project(&project)?;
            let (entries, mode) = (b.compass_entries(&project)?, b.project_mode(&project)?);
            emit(ctx, json!({"project_id": p.id, "goal": p.goal, "mode": mode, "entries": entries}), || {
                let mut s = format!("{} [{}], mode {}\nGoal: {}\n", sanitize_display(&p.name), p.id, mode.as_str(), if p.goal.is_empty() { "-".into() } else { sanitize_display(&p.goal) });
                for section in Section::ALL {
                    let rows: Vec<_> = entries.iter().filter(|e| e.section == section).collect();
                    if rows.is_empty() { continue; }
                    s.push_str(&format!("\n{}\n", section.label()));
                    rows.iter().for_each(|e| s.push_str(&line(e)));
                }
                s
            });
        }
        CompassCmd::Add { project, section, text, reason, quote, reference } =>
            done(b.compass_add(&ctx.actor, &project, Section::parse(&section)?, &EntryDraft { text, reason, quote, reference })?),
        CompassCmd::Move { id, section, reason, quote } => done(b.compass_move(&ctx.actor, &id, Section::parse(&section)?, &reason, &quote)?),
        CompassCmd::Confirm { id, quote } => done(b.compass_confirm(&ctx.actor, &id, &quote)?),
        CompassCmd::Remove { id, reason, quote } => done(b.compass_retire(&ctx.actor, &id, &reason, &quote)?),
        CompassCmd::Mode { project, mode, quote } => {
            if let Some(m) = mode { b.set_project_mode(&ctx.actor, &project, Mode::parse(&m)?, &quote)?; }
            else { b.get_project(&project)?; }
            let mode = b.project_mode(&project)?;
            emit(ctx, json!({"project_id": project, "mode": mode}), || format!("mode: {}\n", mode.as_str()));
        }
    }
    Ok(())
}
