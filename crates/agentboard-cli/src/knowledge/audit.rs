//! Text rendering of the read-only knowledge audit and research overview.

use crate::{emit, Ctx};
use agentboard_core::maintenance::{KnowledgeAudit, NodeRef, Suggestion};
use agentboard_core::util::one_line;
use agentboard_core::AbResult;
use std::fmt::Write;

pub(super) fn audit(ctx: &Ctx, project: &str) -> AbResult<()> {
    let audit = ctx.board.knowledge_audit(project)?;
    emit(ctx, &audit, || render_audit(&audit));
    Ok(())
}

pub(super) fn overview(ctx: &Ctx, project: &str, since: Option<&str>) -> AbResult<()> {
    let o = ctx.board.research_overview(project, since)?;
    emit(ctx, &o, || {
        let mut out = String::new();
        if let Some(c) = &o.changes {
            writeln!(out, "Since {}: {} new, {} updated, {} new proposals, {} links added, {} removed",
                c.since, c.new_total, c.updated_total, c.proposals_total, c.links_added, c.links_removed).unwrap();
            nodes(&mut out, "New", &c.new_nodes, c.new_total);
            nodes(&mut out, "Updated", &c.updated_nodes, c.updated_total);
        }
        writeln!(out, "Current research  /  {}", o.project_id).unwrap();
        if o.board_decisions_total > 0 {
            heading(&mut out, "Open board decisions", o.board_decisions.len(), o.board_decisions_total);
            for d in &o.board_decisions {
                write!(out, "  {}  {}  {}", d.id, d.task_id.as_deref().unwrap_or("project"), one_line(&d.title)).unwrap();
                if let Some(id) = &d.knowledge_id { write!(out, "  [linked: {id}]").unwrap(); }
                out.push('\n');
            }
        }
        nodes(&mut out, "Open decisions (technical knowledge)", &o.open_decisions, o.open_decisions_total);
        nodes(&mut out, "Uncertain", &o.uncertain, o.uncertain_total);
        nodes(&mut out, "Pending proposals", &o.pending_proposals, o.audit.proposals.count);
        if !o.experiments.is_empty() {
            heading(&mut out, "Experiment records", o.experiments.len(), o.audit.experiment_progress.total());
            for row in &o.experiments {
                writeln!(out, "  {}  {}  {}", row.experiment.id, row.stage.label(), one_line(&row.experiment.title)).unwrap();
            }
        }
        suggestions(&mut out, "Next experiments", &o.next_experiments, o.next_experiments_total);
        out.push('\n');
        out + &render_audit(&o.audit)
    });
    Ok(())
}

fn render_audit(a: &KnowledgeAudit) -> String {
    let mut out = format!("Nodes: {}  /  Links: {}  /  Issues: {}", a.node_count, a.edge_count, a.issues_total);
    if a.proposals.count > 0 {
        let age = a.proposals.oldest_age_days.map(|d| format!(", oldest {d}d")).unwrap_or_default();
        write!(out, ", {} pending proposals{age}", a.proposals.count).unwrap();
    }
    out.push('\n');
    let e = &a.experiment_progress;
    if e.total() > 0 {
        writeln!(out, "Experiments: {} planned, {} active, {} results reported, {} need review", e.planned, e.active, e.reported, e.needs_review).unwrap();
    }
    if a.issues.is_empty() {
        out.push_str("no issues found\n");
    } else if a.issues.len() < a.issues_total {
        heading(&mut out, "Issues", a.issues.len(), a.issues_total);
        for (kind, total) in &a.counts {
            writeln!(out, "  {}: {total}", kind.label()).unwrap();
        }
    }
    if a.duplicate_search_limited {
        out.push_str("Duplicate search limited: common title terms or excess candidate pairs skipped.\n");
    }
    for i in &a.issues {
        writeln!(out, "{:<6}  {:<21}  {}  [{}]", format!("{:?}", i.severity).to_lowercase(), i.kind.label(), one_line(&i.explanation), i.node_ids.join(", ")).unwrap();
    }
    suggestions(&mut out, "Suggested next steps (nothing was changed)", &a.suggestions, a.suggestions_total);
    out
}

fn heading(out: &mut String, title: &str, shown: usize, total: usize) {
    if shown < total { writeln!(out, "{title} (showing {shown} of {total}):").unwrap(); }
    else { writeln!(out, "{title}:").unwrap(); }
}

fn nodes(out: &mut String, title: &str, list: &[NodeRef], total: usize) {
    if list.is_empty() {
        return;
    }
    heading(out, title, list.len(), total);
    for n in list {
        let task = n.task_id.as_ref().map(|t| format!(" [{t}]")).unwrap_or_default();
        writeln!(out, "  {}  {} [{}]{}{task}  {}", n.id, n.kind, n.status, if n.stale { " [stale]" } else { "" }, one_line(&n.title)).unwrap();
    }
}

fn suggestions(out: &mut String, title: &str, list: &[Suggestion], total: usize) {
    if list.is_empty() {
        return;
    }
    heading(out, title, list.len(), total);
    for s in list {
        writeln!(out, "  {:>2}. {}  [{}]", s.rank, one_line(&s.text), s.node_ids.join(", ")).unwrap();
    }
}
