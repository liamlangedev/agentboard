//! Project-scoped knowledge commands. The core owns permissions and revision checks.

mod audit;
mod documents;

use crate::{emit, ensure_user, Ctx};
use agentboard_core::extraction::Extraction;
use agentboard_core::knowledge::{KnowledgeDraft, KnowledgeEdge, KnowledgeNode};
use agentboard_core::util::{one_line, sanitize_display};
use agentboard_core::AbResult;
use clap::{Args, Subcommand};
use serde_json::json;
use std::fmt::Write;
use std::path::PathBuf;

#[derive(Subcommand)]
pub(super) enum KnowledgeCmd {
    /// Add a node (user) or submit a proposal (orchestrator).
    Create {
        project: String,
        kind: String,
        title: String,
        #[arg(long, default_value = "")]
        body: String,
        #[arg(long, default_value = "proposed")]
        status: String,
        #[arg(long, default_value = "")]
        source: String,
        #[arg(long)]
        task: Option<String>,
    },
    /// Edit or review a node (user only). Omit fields to revalidate, or set --status superseded to retire it.
    Update {
        project: String,
        id: String,
        /// Revision you reviewed, from show or list.
        #[arg(long)]
        version: i64,
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        body: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        source: Option<String>,
        /// Pass an empty string to remove the task association.
        #[arg(long)]
        task: Option<String>,
    },
    /// Latest nodes in a project.
    List(Filters),
    /// Search this project's knowledge by literal prefix terms.
    Search {
        #[command(flatten)]
        filters: Filters,
        query: String,
    },
    /// Full text, provenance and links in both directions.
    Show { project: String, id: String },
    /// Revisions, including the original proposal.
    History { project: String, id: String },
    /// List proposals, disputes and potentially stale knowledge to review.
    Review { project: String },
    /// Read-only audit: duplicates, contradictions, evidence gaps, stale records and ranked next steps.
    Audit { project: String },
    /// Research overview: changes since a time, open decisions, uncertain items and next experiments.
    Overview {
        project: String,
        /// RFC 3339 time, date (YYYY-MM-DD) or age like 3d.
        #[arg(long)]
        since: Option<String>,
    },
    /// Proposals extracted from agent reports or orchestrator batches, with their provenance.
    Proposals {
        project: String,
        #[arg(long, conflicts_with = "advisory")]
        run: Option<String>,
        /// An orchestrator session id.
        #[arg(long)]
        advisory: Option<String>,
    },
    /// Connect two nodes (user only).
    Link(LinkArgs),
    /// Remove one directed link (user only).
    Unlink(LinkArgs),
    /// Show all links to or from a node.
    Edges { project: String, id: String },
    /// Preview role-based knowledge context without starting a session.
    Context {
        project: String,
        #[arg(long)]
        task: Option<String>,
        #[arg(long, default_value = "auto")]
        role: String,
    },
    /// Set a task's context role and optional byte budget; auto clears the override (user only).
    Profile {
        project: String,
        task: String,
        /// engineering, research, hardware, ml, reviewer, architect, orchestrator or auto.
        role: String,
        /// 1024 to 256000 bytes.
        #[arg(long)]
        budget: Option<usize>,
    },
    /// Inspect knowledge actually supplied to a run or advisory session.
    Snapshots { project: String, session: String },
    /// Import local UTF-8 text, Markdown or a PDF (pdftotext) as source nodes (user only).
    Import {
        project: String,
        path: PathBuf,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        task: Option<String>,
        #[arg(long, default_value = "unverified")]
        status: String,
    },
    /// Export current knowledge and links as Markdown, to stdout or a new file.
    Export {
        project: String,
        #[arg(long)]
        output: Option<PathBuf>,
    },
}

#[derive(Args)]
pub(super) struct Filters {
    project: String,
    #[arg(long)]
    kind: Option<String>,
    #[arg(long)]
    status: Option<String>,
    /// Maximum 200.
    #[arg(long, default_value_t = 50)]
    limit: usize,
    #[arg(long, default_value_t = 0)]
    offset: usize,
}

#[derive(Args)]
pub(super) struct LinkArgs {
    project: String,
    from: String,
    relation: String,
    to: String,
}

pub(super) fn run(ctx: &Ctx, cmd: KnowledgeCmd) -> AbResult<()> {
    let b = &ctx.board;
    let actor = &ctx.actor;
    match cmd {
        KnowledgeCmd::Create { project, kind, title, body, status, source, task } => {
            let draft = KnowledgeDraft { kind, title, body, status, source, task_id: task };
            let node = b.knowledge_create(actor, &project, draft)?;
            emit(ctx, &node, || heading(&node));
        }
        KnowledgeCmd::Update { project, id, version, kind, title, body, status, source, task } => {
            ensure_user(ctx, "editing project knowledge")?;
            let old = b.knowledge_get(&project, &id)?.data;
            let draft = KnowledgeDraft {
                kind: kind.unwrap_or(old.kind),
                title: title.unwrap_or(old.title),
                body: body.unwrap_or(old.body),
                status: status.unwrap_or(old.status),
                source: source.unwrap_or(old.source),
                task_id: task.or(old.task_id).filter(|s| !s.is_empty()),
            };
            let node = b.knowledge_update(actor, &project, &id, version, draft)?;
            emit(ctx, &node, || heading(&node));
        }
        KnowledgeCmd::List(filters) => search(ctx, filters, "")?,
        KnowledgeCmd::Search { filters, query } => search(ctx, filters, &query)?,
        KnowledgeCmd::Show { project, id } => {
            let node = b.knowledge_get(&project, &id)?;
            let edges = b.knowledge_edges(&project, &id)?;
            emit(ctx, json!({"node": node, "edges": edges}), || detail(&node) + &links(&edges));
        }
        KnowledgeCmd::History { project, id } => {
            let nodes = b.knowledge_history(&project, &id)?;
            emit(ctx, &nodes, || nodes.iter().map(detail).collect());
        }
        KnowledgeCmd::Review { project } => {
            let nodes = b.knowledge_review(&project)?;
            emit(ctx, &nodes, || list(&nodes, "nothing to review"));
        }
        KnowledgeCmd::Audit { project } => audit::audit(ctx, &project)?,
        KnowledgeCmd::Overview { project, since } => audit::overview(ctx, &project, since.as_deref())?,
        KnowledgeCmd::Proposals { project, run, advisory } => {
            let rows = b.knowledge_extractions(&project, run.as_deref(), advisory.as_deref())?;
            emit(ctx, &rows, || extractions(&rows));
        }
        KnowledgeCmd::Link(LinkArgs { project, from, relation, to }) => {
            let edge = b.knowledge_link(actor, &project, &from, &relation, &to)?;
            emit(ctx, &edge, || links(std::slice::from_ref(&edge)));
        }
        KnowledgeCmd::Unlink(LinkArgs { project, from, relation, to }) => {
            b.knowledge_unlink(actor, &project, &from, &relation, &to)?;
            emit(ctx, json!({"from_id": from, "relation": relation, "to_id": to, "removed": true}), || {
                format!("removed {from} --{relation}--> {to}\n")
            });
        }
        KnowledgeCmd::Edges { project, id } => {
            let edges = b.knowledge_edges(&project, &id)?;
            emit(ctx, &edges, || links(&edges));
        }
        KnowledgeCmd::Context { project, task, role } => {
            if ctx.json {
                let preview = b.context_preview(&project, task.as_deref(), &role)?;
                println!("{}", serde_json::to_string_pretty(&preview)?);
            } else {
                let text = b.knowledge_context(&project, task.as_deref(), &role)?;
                println!("{}", sanitize_display(&text));
            }
        }
        KnowledgeCmd::Profile { project, task, role, budget } => {
            b.set_context_profile(actor, &project, &task, &role, budget)?;
            emit(ctx, json!({"project_id": project, "task_id": task, "role": role, "budget": budget}), || {
                let size = budget.map(|n| format!(" ({n} bytes)")).unwrap_or_default();
                format!("{task}  context: {role}{size}\n")
            });
        }
        KnowledgeCmd::Snapshots { project, session } => {
            let snapshots = b.context_history(&project, &session)?;
            emit(ctx, &snapshots, || {
                if snapshots.is_empty() {
                    return "no recorded context for this session\n".into();
                }
                let mut out = String::new();
                for s in &snapshots {
                    writeln!(out, "{}  {}  {}\n{}", s.created_at, one_line(&s.session), one_line(&s.role), sanitize_display(&s.text)).unwrap();
                }
                out
            });
        }
        KnowledgeCmd::Import { project, path, title, task, status } => {
            ensure_user(ctx, "importing a local document")?;
            b.get_project(&project)?;
            let drafts = documents::read(&path, title.as_deref(), task.as_deref(), &status)?;
            let nodes = b.knowledge_create_many(actor, &project, drafts)?;
            emit(ctx, &nodes, || nodes.iter().map(heading).collect());
        }
        KnowledgeCmd::Export { project, output } => documents::export(ctx, &project, output.as_deref())?,
    }
    Ok(())
}

fn search(ctx: &Ctx, filters: Filters, query: &str) -> AbResult<()> {
    let Filters { project, kind, status, limit, offset } = filters;
    let nodes = ctx.board.knowledge_search(&project, query, kind.as_deref(), status.as_deref(), limit, offset)?;
    emit(ctx, &nodes, || list(&nodes, "no matching knowledge"));
    Ok(())
}

fn list(nodes: &[KnowledgeNode], empty: &str) -> String {
    if nodes.is_empty() {
        return format!("{empty}\n");
    }
    nodes.iter().map(heading).collect()
}

fn heading(node: &KnowledgeNode) -> String {
    let d = &node.data;
    let stale = if node.stale { " [stale]" } else { "" };
    format!("{}  v{}  {} [{}]{stale}  {}  ({})\n", node.id, node.revision, d.kind, d.status, one_line(&d.title), one_line(&node.author))
}

fn detail(node: &KnowledgeNode) -> String {
    let d = &node.data;
    let mut out = heading(node);
    writeln!(out, "Updated: {}", node.updated_at).unwrap();
    if let Some(task) = &d.task_id {
        writeln!(out, "Task: {task}").unwrap();
    }
    if !d.source.is_empty() {
        writeln!(out, "Source: {}", sanitize_display(&d.source)).unwrap();
    }
    writeln!(out, "\n{}\n", sanitize_display(&d.body)).unwrap();
    out
}

fn extractions(rows: &[Extraction]) -> String {
    if rows.is_empty() {
        return "no extracted proposals\n".into();
    }
    let mut out = String::new();
    for e in rows {
        let from = match (&e.run_id, &e.report_id, &e.advisory_id) {
            (Some(run), Some(report), _) => format!("run {run} report {report}"),
            (_, _, Some(session)) => format!("session {session}"),
            _ => e.origin.clone(),
        };
        let kind = e.kind.as_deref().unwrap_or("?");
        let status = e.status.as_deref().unwrap_or("removed");
        let basis = e.basis.as_deref().map(|b| format!(" ({b})")).unwrap_or_default();
        writeln!(out, "{}  {kind} [{status}]{basis}  {}  <- {from} item {}", e.node_id, one_line(e.title.as_deref().unwrap_or("")), e.item_index).unwrap();
        if let Some(task) = &e.task_id {
            writeln!(out, "    task: {}", one_line(task)).unwrap();
        }
        if !e.source_ref.is_empty() {
            writeln!(out, "    source: {}", one_line(&e.source_ref)).unwrap();
        }
        if !e.evidence.is_empty() {
            writeln!(out, "    evidence: {}", one_line(&e.evidence)).unwrap();
        }
        for r in &e.relations {
            writeln!(out, "    proposed: {} {}", r.relation, one_line(r.target_id.as_deref().unwrap_or(&r.target))).unwrap();
        }
    }
    out
}

fn links(edges: &[KnowledgeEdge]) -> String {
    if edges.is_empty() {
        return "no links\n".into();
    }
    let mut out = String::new();
    for e in edges {
        writeln!(out, "{} --{}--> {}", e.from_id, e.relation, e.to_id).unwrap();
    }
    out
}
