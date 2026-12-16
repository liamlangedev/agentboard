//! Structured knowledge extraction from agent output.
//!
//! A worker report (schema v2) may carry an optional `knowledge` array of typed items: findings,
//! observations, hypotheses, failures (negative results), open questions and unknowns, risks and
//! source references. The orchestrator can submit the same items as one batch from a conversation
//! (`board_knowledge_propose_batch`). Both routes end here, on the host:
//!
//! - every item is validated strictly (allowed kinds, sizes, at most [`MAX_KNOWLEDGE_ITEMS`]); an
//!   invalid item rejects the whole report or batch instead of being dropped silently;
//! - every node is created with status `proposed` and the agent as author. Nothing becomes accepted
//!   without the owner;
//! - relations an agent intends (`supports k-…`, `contradicts #2`) are NOT knowledge links: agents
//!   cannot link. They are written into the proposal's source text and recorded in
//!   `knowledge_extractions` for the owner, who may link the nodes after review. Targets must be
//!   nodes of the same project;
//! - `knowledge_extractions` keeps the provenance (run, report, task or advisory session) and a
//!   content key per run or session, so re-ingesting the same output never duplicates a proposal.
//!
//! A report without `knowledge` keeps the previous behaviour: a final report of a research task
//! yields one `finding` proposal with the summary.

use crate::board::{Board, MAX_TEXT, MAX_TITLE};
use crate::db::with_tx;
use crate::error::{AbError, AbResult};
use crate::ids::{check_id, IdKind};
use crate::invalid;
use crate::knowledge::{KnowledgeDraft, RELATIONS};
use crate::model::{Actor, ReportBody, ReportType, Run, Task, TaskType};
use crate::util::{clip, now, one_line};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Kinds an agent may extract. Everything else (decisions, requirements, vision, …) is the owner's.
pub const EXTRACT_KINDS: &[&str] = &["finding", "observation", "hypothesis", "failure", "question", "unknown", "risk", "source"];
/// How the agent arrived at an item.
pub const BASES: &[&str] = &["observed", "inferred", "cited", "speculated"];
pub const MAX_KNOWLEDGE_ITEMS: usize = 24;
pub const MAX_ITEM_RELATIONS: usize = 8;
/// Room in the 20,000-character source field for the host's provenance and relation lines.
const PROVENANCE_RESERVE: usize = 2_000;

// A derived struct also accepts positional JSON arrays. Route these wire types through
// deserialize_map so omitted names, duplicate fields and unknown fields are all errors.
macro_rules! object_only {
    ($ty:ident) => {
        impl Serialize for $ty {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                $ty::serialize(self, serializer)
            }
        }
        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct Object;
                impl<'de> serde::de::Visitor<'de> for Object {
                    type Value = $ty;
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str(concat!(stringify!($ty), " object"))
                    }
                    fn visit_map<M: serde::de::MapAccess<'de>>(self, map: M) -> Result<$ty, M::Error> {
                        $ty::deserialize(serde::de::value::MapAccessDeserializer::new(map))
                    }
                }
                d.deserialize_map(Object)
            }
        }
    };
}

// Optional means omitted. Explicit null is a malformed field.
fn present_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

object_only!(ItemRelation);
object_only!(KnowledgeItem);
object_only!(KnowledgeBatch);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct ItemRelation {
    /// One of the knowledge relations (supports, contradicts, …), from this item to the target.
    pub relation: String,
    /// `k-…` (an existing node of the same project) or `#N` (item N of the same report or batch, 1-based).
    pub target: String,
}

/// One typed item of a report's `knowledge` array or an orchestrator batch. There is deliberately no
/// status, author or project field: the host sets them.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct KnowledgeItem {
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    /// Primary source reference (paper, URL, dataset, file).
    #[serde(default)]
    pub source: String,
    /// Where the supporting evidence is (artifact path, measurement, command output).
    #[serde(default)]
    pub evidence: String,
    /// observed | inferred | cited | speculated.
    #[serde(default, deserialize_with = "present_string", skip_serializing_if = "Option::is_none")]
    pub basis: Option<String>,
    #[serde(default)]
    pub relations: Vec<ItemRelation>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordedRelation {
    pub relation: String,
    pub target: String,
    /// The node the target resolved to (an item of the same batch resolves after creation).
    pub target_id: Option<String>,
}

/// An extracted proposal with its provenance, joined with the node's current state.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Extraction {
    pub node_id: String,
    pub kind: Option<String>,
    pub title: Option<String>,
    pub status: Option<String>,
    pub origin: String,
    pub run_id: Option<String>,
    pub report_id: Option<String>,
    pub task_id: Option<String>,
    pub advisory_id: Option<String>,
    pub item_index: i64,
    pub basis: Option<String>,
    #[serde(default)]
    pub source_ref: String,
    #[serde(default)]
    pub evidence: String,
    pub relations: Vec<RecordedRelation>,
    pub created_at: String,
}

fn no_nul(field: &str, n: usize, s: &str) -> Result<(), String> {
    if s.contains('\0') {
        return Err(format!("knowledge item {n}: {field} contains NUL characters"));
    }
    Ok(())
}

/// Validate items without the database (shape, kinds, sizes, relation syntax).
pub fn validate_items(items: &[KnowledgeItem]) -> Result<(), String> {
    if items.len() > MAX_KNOWLEDGE_ITEMS {
        return Err(format!("knowledge: more than {MAX_KNOWLEDGE_ITEMS} items"));
    }
    for (i, it) in items.iter().enumerate() {
        let n = i + 1;
        if !EXTRACT_KINDS.contains(&it.kind.as_str()) {
            return Err(format!("knowledge item {n}: kind '{}' not one of {}", clip(&it.kind, 40), EXTRACT_KINDS.join("|")));
        }
        if it.title.trim().is_empty() || it.title.chars().count() > MAX_TITLE {
            return Err(format!("knowledge item {n}: title empty or longer than {MAX_TITLE} characters"));
        }
        for (field, v) in [("body", &it.body), ("source", &it.source), ("evidence", &it.evidence)] {
            if v.chars().count() > MAX_TEXT {
                return Err(format!("knowledge item {n}: {field} longer than {MAX_TEXT} characters"));
            }
            no_nul(field, n, v)?;
        }
        no_nul("title", n, &it.title)?;
        if it.source.chars().count() + it.evidence.chars().count() > MAX_TEXT - PROVENANCE_RESERVE {
            return Err(format!("knowledge item {n}: source and evidence together longer than {} characters", MAX_TEXT - PROVENANCE_RESERVE));
        }
        if let Some(basis) = &it.basis {
            if !BASES.contains(&basis.as_str()) {
                return Err(format!("knowledge item {n}: basis '{}' not one of {}", clip(basis, 40), BASES.join("|")));
            }
            match (it.kind.as_str(), basis.as_str()) {
                ("hypothesis", "observed") => return Err(format!("knowledge item {n}: a hypothesis is not observed; use kind observation or finding for what you saw")),
                ("observation", "speculated" | "inferred") => return Err(format!("knowledge item {n}: an observation must be observed or cited; use kind hypothesis for an interpretation")),
                _ => {}
            }
            if matches!(basis.as_str(), "observed" | "cited") && it.source.trim().is_empty() && it.evidence.trim().is_empty() {
                return Err(format!("knowledge item {n}: basis {basis} needs a source or evidence reference"));
            }
        }
        if it.relations.len() > MAX_ITEM_RELATIONS {
            return Err(format!("knowledge item {n}: more than {MAX_ITEM_RELATIONS} relations"));
        }
        for r in &it.relations {
            if !RELATIONS.contains(&r.relation.as_str()) {
                return Err(format!("knowledge item {n}: relation '{}' not one of {}", clip(&r.relation, 40), RELATIONS.join("|")));
            }
            if let Some(idx) = r.target.strip_prefix('#') {
                match idx.parse::<usize>() {
                    Ok(t) if !idx.starts_with(['+', '0']) && (1..=items.len()).contains(&t) && t != n => {}
                    _ => return Err(format!("knowledge item {n}: relation target '{}' is not another item of this list", clip(&r.target, 40))),
                }
            } else if check_id(IdKind::Knowledge, &r.target).is_err() {
                return Err(format!("knowledge item {n}: relation target '{}' is neither a k-… id nor #N", clip(&r.target, 40)));
            }
        }
    }
    Ok(())
}

/// Every `k-…` target must be a node of this project; another project's id is reported as unknown.
pub(crate) fn check_targets(c: &Connection, project: &str, items: &[KnowledgeItem]) -> AbResult<()> {
    for (i, it) in items.iter().enumerate() {
        for r in it.relations.iter().filter(|r| !r.target.starts_with('#')) {
            let found = c
                .query_row("SELECT 1 FROM knowledge_nodes WHERE project_id=? AND id=?", [project, &r.target], |_| Ok(()))
                .optional()?;
            if found.is_none() {
                return Err(AbError::NotFound(format!("knowledge item {}: relation target {} in this project", i + 1, r.target)));
            }
        }
    }
    Ok(())
}

// Include the content behind each local reference. The same '#2' may mean a different
// claim at the next milestone. Traverse each reachable item once, even for cycles.
fn item_keys(items: &[KnowledgeItem], advisory_task: Option<&str>) -> AbResult<Vec<String>> {
    let mut base = Vec::with_capacity(items.len());
    for item in items {
        // Preserve the v14 wire digest for worker items without local references.
        let mut hash = crate::sha256::Sha256::new();
        for field in [item.kind.as_str(), item.title.trim(), &item.body, &item.source, &item.evidence, item.basis.as_deref().unwrap_or_default()] {
            hash.update(field.as_bytes());
            hash.update(&[0]);
        }
        hash.update(&serde_json::to_vec(&item.relations)?);
        base.push(hash.finish_hex());
    }
    let mut keys = Vec::with_capacity(items.len());
    for root in 0..items.len() {
        if advisory_task.is_none() && items[root].relations.iter().all(|r| !r.target.starts_with('#')) {
            keys.push(base[root].clone());
            continue;
        }
        let mut pending = vec![root];
        let mut seen = [false; MAX_KNOWLEDGE_ITEMS];
        let mut hash = crate::sha256::Sha256::new();
        if let Some(task) = advisory_task {
            // The advisory's optional task may change between milestones.
            hash.update(task.as_bytes());
        }
        while let Some(i) = pending.pop() {
            if seen[i] { continue; }
            seen[i] = true;
            hash.update(base[i].as_bytes());
            for r in &items[i].relations {
                if let Some(n) = r.target.strip_prefix('#') {
                    pending.push(n.parse::<usize>().expect("validated local target") - 1);
                }
            }
        }
        keys.push(hash.finish_hex());
    }
    Ok(keys)
}

fn compose_source(items: &[KnowledgeItem], i: usize, provenance: &str) -> String {
    let it = &items[i];
    let mut lines = Vec::new();
    if !it.source.trim().is_empty() {
        lines.push(it.source.trim().to_string());
    }
    if !it.evidence.trim().is_empty() {
        lines.push(format!("Evidence: {}", it.evidence.trim()));
    }
    if let Some(b) = &it.basis {
        lines.push(format!("Basis (stated by the agent): {b}"));
    }
    if !it.relations.is_empty() {
        let rels: Vec<String> = it.relations.iter().map(|r| match r.target.strip_prefix('#').and_then(|n| n.parse::<usize>().ok()) {
            Some(n) => format!("{} item #{n} ({})", r.relation, clip(&one_line(&items[n - 1].title), 80)),
            None => format!("{} {}", r.relation, r.target),
        }).collect();
        lines.push(format!("Proposed relations (not linked; for the owner to review): {}", rels.join("; ")));
    }
    lines.push(provenance.to_string());
    lines.join("\n")
}

struct Origin<'a> {
    kind: &'static str,
    id: &'a str,
    run_id: Option<&'a str>,
    report_id: Option<&'a str>,
    advisory_id: Option<&'a str>,
}

#[derive(Debug, Serialize)]
pub struct Created {
    pub index: usize,
    pub id: String,
    pub kind: String,
    pub title: String,
    pub duplicate: bool,
}

impl Board {
    /// Create proposals for `items` (already validated) inside the caller's transaction.
    fn extract_in_tx(&self, actor: &Actor, project: &str, task_id: Option<&str>, origin: &Origin, items: &[KnowledgeItem], provenance: &dyn Fn(usize) -> String) -> AbResult<Vec<Created>> {
        let mut out: Vec<Created> = Vec::with_capacity(items.len());
        let keys = item_keys(items, origin.advisory_id.and(task_id))?;
        for (i, it) in items.iter().enumerate() {
            let key = &keys[i];
            let existing: Option<String> = self.conn.query_row(
                "SELECT node_id FROM knowledge_extractions WHERE project_id=? AND origin=? AND origin_id=? AND item_key=? AND task_id IS ?",
                params![project, origin.kind, origin.id, key, task_id], |r| r.get(0),
            ).optional()?;
            if let Some(id) = existing {
                out.push(Created { index: i + 1, id, kind: it.kind.clone(), title: it.title.trim().into(), duplicate: true });
                continue;
            }
            let node = self.knowledge_create_in_tx(actor, project, KnowledgeDraft {
                kind: it.kind.clone(),
                title: it.title.clone(),
                body: it.body.clone(),
                status: "proposed".into(),
                source: compose_source(items, i, &provenance(i + 1)),
                task_id: task_id.map(Into::into),
            })?;
            self.conn.execute(
                "INSERT INTO knowledge_extractions(node_id, project_id, origin, origin_id, item_key, item_index, run_id, report_id, task_id, advisory_id, basis, source_ref, evidence, created_at)
                 VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![node.id, project, origin.kind, origin.id, key, (i + 1) as i64, origin.run_id, origin.report_id, task_id, origin.advisory_id, it.basis, it.source, it.evidence, now()],
            )?;
            out.push(Created { index: i + 1, id: node.id, kind: it.kind.clone(), title: node.data.title, duplicate: false });
        }
        // Record intended relations once targets inside the list have node ids. Never edges.
        for (i, it) in items.iter().enumerate() {
            if it.relations.is_empty() || out[i].duplicate {
                continue;
            }
            let rels: Vec<RecordedRelation> = it.relations.iter().map(|r| RecordedRelation {
                relation: r.relation.clone(),
                target: r.target.clone(),
                target_id: match r.target.strip_prefix('#').and_then(|n| n.parse::<usize>().ok()) {
                    Some(n) => Some(out[n - 1].id.clone()),
                    None => Some(r.target.clone()),
                },
            }).collect();
            self.conn.execute(
                "UPDATE knowledge_extractions SET relations=? WHERE node_id=?",
                params![serde_json::to_string(&rels)?, out[i].id],
            )?;
        }
        Ok(out)
    }

    /// Called by report ingestion inside the transaction that stores the (new, valid) report.
    pub(crate) fn extract_report_in_tx(&self, run: &Run, report_id: &str, report: &ReportBody, items: &[KnowledgeItem]) -> AbResult<()> {
        let task: Task = self.get_task(&run.task_id)?;
        let actor = Actor { kind: "worker".into(), via: run.id.clone() };
        let origin = Origin { kind: "report", id: &run.id, run_id: Some(&run.id), report_id: Some(report_id), advisory_id: None };
        if items.is_empty() {
            if report.report_type != ReportType::Final || task.task_type != TaskType::Research {
                return Ok(());
            }
            // Previous behaviour: one finding with the summary. The owner still has to review the claim.
            let summary = vec![KnowledgeItem {
                kind: "finding".into(), title: task.title.clone(), body: report.summary.replace('\0', "\u{FFFD}"),
                source: String::new(), evidence: String::new(), basis: None, relations: vec![],
            }];
            let source = format!("Agent report {report_id} · run {} · not independently verified", run.id);
            self.extract_in_tx(&actor, &run.project_id, Some(&task.id), &origin, &summary, &|_| source.clone())?;
            return Ok(());
        }
        let total = items.len();
        self.extract_in_tx(&actor, &run.project_id, Some(&task.id), &origin, items, &|n| {
            format!("Agent report {report_id} · run {} · task {} · item {n}/{total} · not independently verified", run.id, task.id)
        })?;
        Ok(())
    }

    /// Orchestrator batch: several typed proposals from one conversation, atomically.
    pub fn knowledge_propose_batch(&self, actor: &Actor, project: &str, session: Option<&str>, batch: KnowledgeBatch) -> AbResult<Vec<Created>> {
        if actor.kind != "orchestrator" || actor.via != "bridge" {
            return Err(AbError::ApprovalRequired("knowledge batches require the orchestrator bridge".into()));
        }
        let session = session.ok_or_else(|| AbError::ApprovalRequired("knowledge batches require a host advisory session".into()))?;
        check_id(IdKind::Advisory, session)?;
        check_id(IdKind::Project, project)?;
        if batch.items.is_empty() {
            return Err(invalid!("knowledge batch has no items"));
        }
        validate_items(&batch.items).map_err(AbError::Invalid)?;
        let note = batch.note.unwrap_or_default();
        if note.chars().count() > 500 || note.contains('\0') {
            return Err(invalid!("note longer than 500 characters or contains NUL"));
        }
        let origin = Origin { kind: "advisory", id: session, run_id: None, report_id: None, advisory_id: Some(session) };
        let total = batch.items.len();
        let note_line = if note.trim().is_empty() { String::new() } else { format!(" · {}", one_line(note.trim())) };
        with_tx(&self.conn, |c| {
            c.query_row("SELECT 1 FROM advisory_runs WHERE project_id=? AND id=? AND kind='orchestrator'", [project, session], |_| Ok(()))
                .optional()?.ok_or_else(|| AbError::NotFound("orchestrator session in this project".into()))?;
            if let Some(task) = batch.task_id.as_deref() {
                check_id(IdKind::Task, task)?;
                c.query_row("SELECT 1 FROM tasks WHERE project_id=? AND id=?", [project, task], |_| Ok(()))
                    .optional()?.ok_or_else(|| AbError::NotFound("task in this project".into()))?;
            }
            check_targets(c, project, &batch.items)?;
            self.extract_in_tx(actor, project, batch.task_id.as_deref(), &origin, &batch.items, &|n| {
                format!("Orchestrator session {session} · item {n}/{total}{note_line} · interpretation from a conversation, not independently verified")
            })
        })
    }

    /// Extracted proposals of a project with their provenance, newest first.
    pub fn knowledge_extractions(&self, project: &str, run: Option<&str>, advisory: Option<&str>) -> AbResult<Vec<Extraction>> {
        self.get_project(project)?;
        if let Some(id) = run { check_id(IdKind::Run, id)?; }
        if let Some(id) = advisory { check_id(IdKind::Advisory, id)?; }
        let mut st = self.conn.prepare(
            "SELECT e.*, n.kind, n.title, n.status FROM knowledge_extractions e
             LEFT JOIN knowledge_nodes n ON n.project_id=e.project_id AND n.id=e.node_id
             WHERE e.project_id=?1 AND (?2 IS NULL OR e.run_id=?2) AND (?3 IS NULL OR e.advisory_id=?3)
             ORDER BY e.rowid DESC",
        )?;
        let rows = st.query_map(params![project, run, advisory], |r| {
            let column = r.as_ref().column_index("relations")?;
            let rel: String = r.get(column)?;
            Ok(Extraction {
                node_id: r.get("node_id")?, kind: r.get("kind")?, title: r.get("title")?, status: r.get("status")?,
                origin: r.get("origin")?, run_id: r.get("run_id")?, report_id: r.get("report_id")?,
                task_id: r.get("task_id")?, advisory_id: r.get("advisory_id")?, item_index: r.get("item_index")?,
                basis: r.get("basis")?, source_ref: r.get("source_ref")?, evidence: r.get("evidence")?, created_at: r.get("created_at")?,
                relations: serde_json::from_str(&rel).map_err(|e| rusqlite::Error::FromSqlConversionFailure(
                    column, rusqlite::types::Type::Text, Box::new(e),
                ))?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

/// Arguments of `board_knowledge_propose_batch`. Unknown fields (status, author, project) are refused.
#[derive(Debug, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct KnowledgeBatch {
    pub items: Vec<KnowledgeItem>,
    #[serde(default, deserialize_with = "present_string", skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// What the conversation concluded, recorded in each proposal's provenance (≤ 500 characters).
    #[serde(default, deserialize_with = "present_string", skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

pub(crate) fn batch_receipt(created: &[Created]) -> Value {
    json!({
        "proposals": created,
        "note": "Unverified proposals awaiting owner review. Intended relations are recorded for the owner, not linked. Repeating the same items in this session returns the existing ids.",
    })
}
