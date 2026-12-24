//! Project knowledge. Nodes retain their public ID across revisions. The current
//! revision, full-text index, review flags and audit entry change atomically.

use crate::board::{check_text, log_event, require_user, Board, MAX_TEXT, MAX_TITLE};
use crate::db::with_tx;
use crate::error::{AbError, AbResult};
use crate::ids::{check_id, new_id, IdKind};
use crate::model::Actor;
use crate::util::now;
use crate::{conflict, invalid};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;

pub const KINDS: &[&str] = &[
    "vision", "objective", "requirement", "constraint", "question", "technology", "hypothesis",
    "observation", "experiment", "dataset", "finding", "decision", "alternative", "failure", "source",
    "person", "component", "artifact", "risk", "unknown", "summary",
];
pub const STATUSES: &[&str] = &[
    "proposed", "open", "planned", "active", "unverified", "hypothesis", "supported", "observed",
    "reproduced", "disputed", "refuted", "superseded", "closed", "accepted",
];
pub const RELATIONS: &[&str] = &[
    "relates_to", "depends_on", "supports", "contradicts", "tests", "produces", "informs", "supersedes",
    "derived_from", "affects", "answers",
];

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KnowledgeDraft {
    pub kind: String,
    pub title: String,
    pub body: String,
    pub status: String,
    pub source: String,
    pub task_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KnowledgeNode {
    pub id: String,
    pub project_id: String,
    pub revision: i64,
    pub author: String,
    pub updated_at: String,
    #[serde(default)]
    pub stale: bool,
    #[serde(flatten)]
    pub data: KnowledgeDraft,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KnowledgeSummary {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub status: String,
    pub task_id: Option<String>,
    pub stale: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KnowledgeEdge {
    pub from_id: String,
    pub relation: String,
    pub to_id: String,
}

pub(crate) fn row_node(r: &Row) -> rusqlite::Result<KnowledgeNode> {
    Ok(KnowledgeNode {
        id: r.get("id")?,
        project_id: r.get("project_id")?,
        revision: r.get("revision")?,
        author: r.get("author")?,
        updated_at: r.get("updated_at")?,
        stale: r.get("stale")?,
        data: KnowledgeDraft {
            kind: r.get("kind")?,
            title: r.get("title")?,
            body: r.get("body")?,
            status: r.get("status")?,
            source: r.get("source")?,
            task_id: r.get("task_id")?,
        },
    })
}

fn row_edge(r: &Row) -> rusqlite::Result<KnowledgeEdge> {
    Ok(KnowledgeEdge { from_id: r.get("from_id")?, relation: r.get("relation")?, to_id: r.get("to_id")? })
}

fn check_choice(field: &str, value: &str, allowed: &[&str]) -> AbResult<()> {
    if !allowed.contains(&value) {
        return Err(invalid!("unknown knowledge {field} (allowed: {})", allowed.join(", ")));
    }
    Ok(())
}

fn check_project(c: &Connection, project: &str) -> AbResult<()> {
    check_id(IdKind::Project, project)?;
    c.query_row("SELECT 1 FROM projects WHERE id=?", [project], |_| Ok(()))
        .optional()?
        .ok_or_else(|| AbError::NotFound(format!("project {project}")))
}

fn node_revision(c: &Connection, project: &str, id: &str) -> AbResult<i64> {
    check_id(IdKind::Knowledge, id)?;
    c.query_row("SELECT revision FROM knowledge_nodes WHERE project_id=? AND id=?", [project, id], |r| r.get(0))
        .optional()?
        .ok_or_else(|| AbError::NotFound(format!("knowledge node {id}")))
}

fn validate(c: &Connection, project: &str, draft: &mut KnowledgeDraft) -> AbResult<()> {
    check_choice("kind", &draft.kind, KINDS)?;
    if draft.status.is_empty() {
        draft.status = "proposed".into();
    }
    check_choice("status", &draft.status, STATUSES)?;
    let title = draft.title.trim();
    if title.is_empty() {
        return Err(invalid!("knowledge title must not be empty"));
    }
    check_text("title", title, MAX_TITLE)?;
    if title.len() != draft.title.len() {
        draft.title = title.into();
    }
    check_text("body", &draft.body, MAX_TEXT)?;
    check_text("source", &draft.source, MAX_TEXT)?;
    if let Some(task) = &draft.task_id {
        check_id(IdKind::Task, task)?;
        c.query_row("SELECT 1 FROM tasks WHERE project_id=? AND id=?", [project, task], |_| Ok(()))
            .optional()?
            .ok_or_else(|| AbError::NotFound(format!("task {task} in project {project}")))?;
    }
    Ok(())
}

fn log_revision(c: &Connection, node: &KnowledgeNode) -> AbResult<()> {
    log_event(
        c, &node.author, Some(&node.project_id), node.data.task_id.as_deref(), None,
        if node.revision == 1 { "knowledge.created" } else { "knowledge.updated" },
        &node.data.title,
        json!({"knowledge_id": node.id, "revision": node.revision, "kind": node.data.kind, "status": node.data.status}),
    )
}

fn insert_node(c: &Connection, actor: &Actor, project: &str, mut draft: KnowledgeDraft) -> AbResult<KnowledgeNode> {
    validate(c, project, &mut draft)?;
    if draft.status != "proposed" {
        require_user(actor, "publishing non-proposed knowledge")?;
    }
    let node = KnowledgeNode {
        id: new_id(IdKind::Knowledge), project_id: project.into(), revision: 1,
        author: actor.label(), updated_at: now(), stale: false, data: draft,
    };
    let d = &node.data;
    c.prepare_cached(
        "INSERT INTO knowledge_nodes(id, project_id, revision, kind, title, body, status, source, task_id, author, updated_at)
         VALUES (?,?,1,?,?,?,?,?,?,?,?)",
    )?.execute(params![node.id, project, d.kind, d.title, d.body, d.status, d.source, d.task_id, node.author, node.updated_at])?;
    log_revision(c, &node)?;
    Ok(node)
}

/// Construct literal prefix terms, not user-supplied FTS syntax. Search requires
/// all words; context ranking can instead ask for any of the task keywords.
pub(crate) fn fts_query(query: &str, any: bool) -> Option<String> {
    let mut expr = String::new();
    for word in query.split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty()) {
        if !expr.is_empty() {
            expr.push_str(if any { " OR " } else { " AND " });
        }
        expr.push('"');
        expr.push_str(word);
        expr.push_str("\"*");
    }
    (!expr.is_empty()).then_some(expr)
}

struct Search<'a> {
    project: &'a str,
    tasks: Option<&'a [String]>,
    context_only: bool,
    query: &'a str,
    kind: Option<&'a str>,
    status: Option<&'a str>,
    limit: i64,
    offset: i64,
}

impl Search<'_> {
    fn select<T>(&self, c: &Connection, columns: &str, map: fn(&Row) -> rusqlite::Result<T>) -> AbResult<Vec<T>> {
        check_project(c, self.project)?;
        check_text("knowledge query", self.query, 500)?;
        if let Some(kind) = self.kind {
            check_choice("kind", kind, KINDS)?;
        }
        if let Some(status) = self.status {
            check_choice("status", status, STATUSES)?;
        }
        // Restrict before ranking and pagination, including an explicitly empty selection.
        let tasks = self.tasks.map(serde_json::to_string).transpose()?;
        let filter = "n.project_id=?1 AND (?2 IS NULL OR n.kind=?2) AND (?3 IS NULL OR n.status=?3)
                      AND (?6 IS NULL OR n.task_id IN (SELECT value FROM json_each(?6)))";
        let page = "LIMIT ?4 OFFSET ?5";
        let eligibility = if self.context_only { "AND n.status NOT IN ('proposed','superseded')" } else { "" };
        let result = if self.query.trim().is_empty() {
            let mut st = c.prepare_cached(&format!(
                "SELECT {columns} FROM knowledge_nodes n WHERE {filter} {eligibility} ORDER BY n.seq DESC {page}"
            ))?;
            let rows = st.query_map(params![self.project, self.kind, self.status, self.limit, self.offset, tasks], map)?;
            rows.collect::<Result<_, _>>()?
        } else {
            let Some(expr) = fts_query(self.query, false) else { return Ok(Vec::new()) };
            let mut st = c.prepare_cached(&format!(
                "SELECT {columns} FROM knowledge_fts JOIN knowledge_nodes n ON n.seq=knowledge_fts.rowid
                 WHERE knowledge_fts MATCH ?7 AND {filter} {eligibility} ORDER BY bm25(knowledge_fts,5,1,2), n.seq DESC {page}"
            ))?;
            let rows = st.query_map(params![self.project, self.kind, self.status, self.limit, self.offset, tasks, expr], map)?;
            rows.collect::<Result<_, _>>()?
        };
        Ok(result)
    }
}

impl Board {
    pub fn knowledge_create(&self, actor: &Actor, project: &str, draft: KnowledgeDraft) -> AbResult<KnowledgeNode> {
        if actor.kind != "orchestrator" {
            require_user(actor, "creating knowledge")?;
        }
        with_tx(&self.conn, |_| self.knowledge_create_in_tx(actor, project, draft))
    }

    /// Only the host's validated report ingestion may submit worker proposals.
    /// Call inside the same transaction that stores the report.
    pub(crate) fn knowledge_create_in_tx(&self, actor: &Actor, project: &str, draft: KnowledgeDraft) -> AbResult<KnowledgeNode> {
        if !matches!(actor.kind.as_str(), "worker" | "orchestrator") {
            require_user(actor, "creating knowledge")?;
        }
        check_project(&self.conn, project)?;
        insert_node(&self.conn, actor, project, draft)
    }

    pub fn knowledge_create_many(&self, actor: &Actor, project: &str, drafts: Vec<KnowledgeDraft>) -> AbResult<Vec<KnowledgeNode>> {
        require_user(actor, "importing knowledge")?;
        with_tx(&self.conn, |c| {
            check_project(c, project)?;
            drafts.into_iter().map(|d| insert_node(c, actor, project, d)).collect()
        })
    }

    pub fn knowledge_update(&self, actor: &Actor, project: &str, id: &str, expected: i64, mut draft: KnowledgeDraft) -> AbResult<KnowledgeNode> {
        require_user(actor, "revising knowledge")?;
        check_id(IdKind::Project, project)?;
        with_tx(&self.conn, |c| {
            // BEGIN IMMEDIATE holds the write lock across the check and update.
            let current = node_revision(c, project, id)?;
            if expected != current {
                return Err(conflict!("knowledge node {id} was modified concurrently (revision {current} != expected {expected})"));
            }
            validate(c, project, &mut draft)?;
            let node = KnowledgeNode {
                id: id.into(), project_id: project.into(), revision: current + 1,
                author: actor.label(), updated_at: now(), stale: false, data: draft,
            };
            let d = &node.data;
            let updated = c.execute(
                "UPDATE knowledge_nodes SET seq=(SELECT max(seq)+1 FROM knowledge_nodes), revision=revision+1,
                 kind=?, title=?, body=?, status=?, source=?, task_id=?, author=?, updated_at=?, stale=0
                 WHERE project_id=? AND id=?
                   AND (kind!='decision' OR ?1='decision' OR NOT EXISTS (
                     SELECT 1 FROM decision_knowledge WHERE knowledge_id=knowledge_nodes.id))",
                params![d.kind, d.title, d.body, d.status, d.source, d.task_id, node.author, node.updated_at, project, id],
            )?;
            if updated == 0 {
                return Err(conflict!("unlink the board decision before changing the kind of {id}"));
            }
            log_revision(c, &node)?;
            Ok(node)
        })
    }

    pub fn knowledge_get(&self, project: &str, id: &str) -> AbResult<KnowledgeNode> {
        check_id(IdKind::Project, project)?;
        check_id(IdKind::Knowledge, id)?;
        self.conn.query_row("SELECT * FROM knowledge_nodes WHERE project_id=? AND id=?", [project, id], row_node)
            .optional()?
            .ok_or_else(|| AbError::NotFound(format!("knowledge node {id}")))
    }

    pub fn knowledge_search(&self, project: &str, query: &str, kind: Option<&str>, status: Option<&str>, limit: usize, offset: usize) -> AbResult<Vec<KnowledgeNode>> {
        if !(1..=200).contains(&limit) {
            return Err(invalid!("knowledge search limit must be between 1 and 200"));
        }
        let offset = i64::try_from(offset).map_err(|_| invalid!("knowledge search offset is too large"))?;
        Search { project, tasks: None, context_only: false, query, kind, status, limit: limit as i64, offset }.select(&self.conn, "n.*", row_node)
    }

    /// Search only knowledge directly attributed to the selected tasks. No graph expansion.
    pub fn task_knowledge(&self, project: &str, tasks: &[String], query: &str, offset: usize, context_only: bool) -> AbResult<Vec<KnowledgeNode>> {
        let offset = i64::try_from(offset).map_err(|_| invalid!("knowledge search offset is too large"))?;
        Search { project, tasks: Some(tasks), context_only, query, kind: None, status: None, limit: 13, offset }
            .select(&self.conn, "n.*", row_node)
    }

    /// Compact collection and graph labels without loading every body or source.
    pub fn knowledge_index(&self, project: &str, query: &str) -> AbResult<Vec<KnowledgeSummary>> {
        Search { project, tasks: None, context_only: false, query, kind: None, status: None, limit: -1, offset: 0 }.select(
            &self.conn, "n.id, n.kind, n.title, n.status, n.task_id, n.stale", |r| {
                Ok(KnowledgeSummary {
                    id: r.get("id")?, kind: r.get("kind")?, title: r.get("title")?,
                    status: r.get("status")?, task_id: r.get("task_id")?, stale: r.get("stale")?,
                })
            },
        )
    }

    pub(crate) fn knowledge_revision(&self, project: &str, id: &str, revision: i64) -> AbResult<KnowledgeNode> {
        check_id(IdKind::Project, project)?;
        check_id(IdKind::Knowledge, id)?;
        self.conn.query_row(
            "SELECT * FROM knowledge_history WHERE project_id=? AND id=? AND revision=?",
            params![project, id, revision], row_node,
        ).optional()?.ok_or_else(|| AbError::NotFound(format!("knowledge node {id} revision {revision}")))
    }

    pub fn knowledge_history(&self, project: &str, id: &str) -> AbResult<Vec<KnowledgeNode>> {
        self.knowledge_history_page(project, id, -1, 0)
    }

    pub(crate) fn knowledge_history_page(&self, project: &str, id: &str, limit: i64, offset: i64) -> AbResult<Vec<KnowledgeNode>> {
        check_id(IdKind::Project, project)?;
        node_revision(&self.conn, project, id)?;
        let mut st = self.conn.prepare(
            "SELECT * FROM knowledge_history WHERE project_id=? AND id=? ORDER BY revision DESC LIMIT ? OFFSET ?",
        )?;
        let rows = st.query_map(params![project, id, limit, offset], row_node)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn knowledge_link(&self, actor: &Actor, project: &str, from: &str, relation: &str, to: &str) -> AbResult<KnowledgeEdge> {
        self.change_link(actor, project, from, relation, to, true)?;
        Ok(KnowledgeEdge { from_id: from.into(), relation: relation.into(), to_id: to.into() })
    }

    pub fn knowledge_unlink(&self, actor: &Actor, project: &str, from: &str, relation: &str, to: &str) -> AbResult<()> {
        self.change_link(actor, project, from, relation, to, false)
    }

    fn change_link(&self, actor: &Actor, project: &str, from: &str, relation: &str, to: &str, add: bool) -> AbResult<()> {
        require_user(actor, "changing knowledge links")?;
        check_id(IdKind::Project, project)?;
        check_choice("relation", relation, RELATIONS)?;
        if from == to {
            return Err(invalid!("a knowledge node cannot link to itself"));
        }
        with_tx(&self.conn, |c| {
            node_revision(c, project, from)?;
            node_revision(c, project, to)?;
            let edge = [project, from, relation, to];
            if add {
                if c.execute("INSERT INTO knowledge_edges(project_id, from_id, relation, to_id) VALUES (?,?,?,?) ON CONFLICT DO NOTHING", edge)? == 0 {
                    return Err(conflict!("knowledge link already exists"));
                }
            } else if c.execute("DELETE FROM knowledge_edges WHERE project_id=? AND from_id=? AND relation=? AND to_id=?", edge)? == 0 {
                return Err(AbError::NotFound("knowledge link".into()));
            }
            log_event(
                c, &actor.label(), Some(project), None, None,
                if add { "knowledge.linked" } else { "knowledge.unlinked" },
                &format!("{from} {relation} {to}"),
                json!({"from_id": from, "relation": relation, "to_id": to}),
            )
        })
    }

    pub fn knowledge_edges(&self, project: &str, id: &str) -> AbResult<Vec<KnowledgeEdge>> {
        self.knowledge_edges_page(project, id, -1, 0)
    }

    pub(crate) fn knowledge_edges_page(&self, project: &str, id: &str, limit: i64, offset: i64) -> AbResult<Vec<KnowledgeEdge>> {
        check_id(IdKind::Project, project)?;
        node_revision(&self.conn, project, id)?;
        let mut st = self.conn.prepare(
            "SELECT * FROM knowledge_edges WHERE project_id=?1 AND from_id=?2
             UNION ALL SELECT * FROM knowledge_edges WHERE project_id=?1 AND to_id=?2
             ORDER BY from_id, relation, to_id LIMIT ?3 OFFSET ?4",
        )?;
        let rows = st.query_map(params![project, id, limit, offset], row_edge)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub(crate) fn knowledge_contradictions_page(&self, project: &str, limit: i64, offset: i64) -> AbResult<Vec<KnowledgeEdge>> {
        check_project(&self.conn, project)?;
        let mut st = self.conn.prepare(
            "SELECT * FROM knowledge_edges WHERE project_id=? AND relation='contradicts'
             ORDER BY from_id, to_id LIMIT ? OFFSET ?",
        )?;
        let rows = st.query_map(params![project, limit, offset], row_edge)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// All directed links in one project, once each, without fetching node bodies.
    pub fn knowledge_project_edges(&self, project: &str) -> AbResult<Vec<KnowledgeEdge>> {
        check_project(&self.conn, project)?;
        let mut st = self.conn.prepare("SELECT * FROM knowledge_edges WHERE project_id=? ORDER BY from_id, relation, to_id")?;
        let rows = st.query_map([project], row_edge)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn knowledge_review(&self, project: &str) -> AbResult<Vec<KnowledgeNode>> {
        self.knowledge_review_page(project, -1, 0)
    }

    pub(crate) fn knowledge_review_page(&self, project: &str, limit: i64, offset: i64) -> AbResult<Vec<KnowledgeNode>> {
        check_project(&self.conn, project)?;
        let mut st = self.conn.prepare(
            "SELECT * FROM knowledge_nodes WHERE project_id=? AND (stale=1 OR status IN ('proposed','disputed'))
             ORDER BY seq DESC LIMIT ? OFFSET ?",
        )?;
        let rows = st.query_map(params![project, limit, offset], row_node)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;

    #[test]
    fn project_edges_keep_parallel_and_reverse_links_without_foreign_edges() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.paths.data_dir = Some(dir.path().join("data"));
        let board = Board::open(cfg).unwrap();
        let actor = Actor::user("test");
        let populate = |name| {
            let project = board.create_project(&actor, name, "", "").unwrap().id;
            let add = |title: &str| board.knowledge_create(&actor, &project, KnowledgeDraft {
                title: title.into(), kind: "finding".into(), ..Default::default()
            }).unwrap().id;
            let (a, b) = (add("First"), add("Second"));
            board.knowledge_link(&actor, &project, &a, "supports", &b).unwrap();
            board.knowledge_link(&actor, &project, &a, "informs", &b).unwrap();
            board.knowledge_link(&actor, &project, &b, "contradicts", &a).unwrap();
            (project, a, b)
        };
        let projects = [populate("One"), populate("Two")];
        for (project, a, b) in projects {
            let links = board.knowledge_project_edges(&project).unwrap();
            let mut actual: Vec<_> = links.iter().map(|e| (&e.from_id, e.relation.as_str(), &e.to_id)).collect();
            actual.sort_unstable();
            let mut expected = [(&a, "supports", &b), (&a, "informs", &b), (&b, "contradicts", &a)];
            expected.sort_unstable();
            assert_eq!(actual, expected);
        }
    }
}
