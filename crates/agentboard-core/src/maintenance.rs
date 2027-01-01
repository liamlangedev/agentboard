//! Knowledge maintenance: a deterministic, read-only audit of one project's knowledge graph and a
//! founder-oriented research overview built on it. Nothing here creates, links or changes records;
//! every result is a suggestion for the owner. Everything is computed from the existing knowledge
//! revisions, edges, events and board decisions in one read transaction.

use crate::util::clip;
use crate::visibility::parse_since;
use crate::{invalid, AbResult, Board};
use rusqlite::params;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Statuses that take a record out of active use.
const RETIRED: &[&str] = &["superseded", "refuted", "closed"];
/// Statuses that claim evidence.
const ESTABLISHED: &[&str] = &["supported", "accepted", "observed", "reproduced"];
/// Kinds whose established status needs backing evidence.
const CLAIMS: &[&str] = &["finding", "observation", "decision", "hypothesis"];
/// Decisions in these statuses are still to be made.
const UNDECIDED: &[&str] = &["open", "planned", "active", "unverified", "hypothesis", "disputed"];
/// Questions in these statuses no longer need an answer.
const SETTLED_QUESTION: &[&str] = &["superseded", "refuted", "closed", "accepted", "supported", "reproduced"];

/// Bounds of the duplicate search: candidate pairs share a title term that is not too common.
const DUP_POSTING_CAP: usize = 64;
const DUP_PAIR_BUDGET: usize = 50_000;
const DUP_BODY_CHARS: i64 = 2_000;
const RELATED_CAP: usize = 5;
/// Maximum rows per list (per issue kind for audits) in CLI summaries. Totals are exact.
pub const LIST_CAP: usize = 100;
const TITLE_CLIP: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    High,
    Medium,
    Low,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueKind {
    Contradiction,
    Disputed,
    SupersededDependency,
    StaleDependency,
    MissingEvidence,
    UntestedHypothesis,
    AwaitingResult,
    UnansweredQuestion,
    UnaddressedRisk,
    Duplicate,
    Stale,
    PendingProposal,
    Orphan,
}

impl IssueKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Contradiction => "contradiction",
            Self::Disputed => "disputed",
            Self::SupersededDependency => "superseded dependency",
            Self::StaleDependency => "stale dependency",
            Self::MissingEvidence => "missing evidence",
            Self::UntestedHypothesis => "untested hypothesis",
            Self::AwaitingResult => "awaiting result",
            Self::UnansweredQuestion => "unanswered question",
            Self::UnaddressedRisk => "unaddressed risk",
            Self::Duplicate => "likely duplicate",
            Self::Stale => "stale",
            Self::PendingProposal => "pending proposal",
            Self::Orphan => "orphan",
        }
    }

    /// Issues that describe missing evidence or missing tests.
    pub fn is_gap(self) -> bool {
        matches!(self, Self::MissingEvidence | Self::UntestedHypothesis | Self::AwaitingResult | Self::UnansweredQuestion | Self::UnaddressedRisk)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AuditIssue {
    pub kind: IssueKind,
    pub severity: Severity,
    pub node_ids: Vec<String>,
    pub explanation: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Suggestion {
    pub rank: usize,
    /// answer_question, resolve_contradiction, resolve_dispute, test_hypothesis, record_result, investigate_risk,
    /// add_evidence, review_proposals, update_dependency, merge_duplicates, revalidate, connect_record.
    pub action: &'static str,
    /// Whether the next step is an experiment or investigation rather than bookkeeping.
    pub experiment: bool,
    /// Briefing rationale from the same evidence and dependency check that sets the rank.
    #[serde(skip)]
    pub experiment_reason: Option<&'static str>,
    pub node_ids: Vec<String>,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ProposalQueue {
    pub count: usize,
    /// When the oldest pending proposal was submitted.
    pub oldest_at: Option<String>,
    pub oldest_age_days: Option<i64>,
}

/// A reported result is not a verdict about the hypothesis it tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExperimentStage {
    Planned,
    Active,
    Reported,
    NeedsReview,
}

impl ExperimentStage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Planned => "Planned",
            Self::Active => "In progress",
            Self::Reported => "Result reported",
            Self::NeedsReview => "Needs review",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ExperimentProgress {
    pub planned: usize,
    pub active: usize,
    pub reported: usize,
    pub needs_review: usize,
}

impl ExperimentProgress {
    pub fn total(&self) -> usize {
        self.planned + self.active + self.reported + self.needs_review
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ExperimentRow {
    pub experiment: NodeRef,
    pub stage: ExperimentStage,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct KnowledgeAudit {
    pub project_id: String,
    pub node_count: usize,
    pub edge_count: usize,
    /// Number of issues per kind, including issues beyond the list cap.
    pub counts: BTreeMap<IssueKind, usize>,
    pub proposals: ProposalQueue,
    pub experiment_progress: ExperimentProgress,
    /// True when common terms or the pair budget limited the title similarity search.
    pub duplicate_search_limited: bool,
    pub issues_total: usize,
    pub suggestions_total: usize,
    /// Most severe first; CLI summaries keep at most LIST_CAP per kind.
    pub issues: Vec<AuditIssue>,
    /// Knowledge gaps and suggested next steps, best first.
    pub suggestions: Vec<Suggestion>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NodeRef {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub status: String,
    pub stale: bool,
    pub task_id: Option<String>,
    pub revision: i64,
    pub updated_at: String,
}

/// An ordinary owner decision, not a technical node in the knowledge graph.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BoardDecision {
    pub id: String,
    pub title: String,
    pub task_id: Option<String>,
    pub knowledge_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct KnowledgeChanges {
    pub since: String,
    pub new_total: usize,
    pub updated_total: usize,
    pub proposals_total: usize,
    pub links_added: usize,
    pub links_removed: usize,
    /// Newest first.
    pub new_nodes: Vec<NodeRef>,
    pub updated_nodes: Vec<NodeRef>,
    pub new_proposals: Vec<NodeRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ResearchOverview {
    pub project_id: String,
    pub changes: Option<KnowledgeChanges>,
    pub open_decisions_total: usize,
    pub open_decisions: Vec<NodeRef>,
    pub board_decisions_total: usize,
    pub board_decisions: Vec<BoardDecision>,
    pub pending_proposals: Vec<NodeRef>,
    pub uncertain_total: usize,
    pub uncertain: Vec<NodeRef>,
    pub next_experiments_total: usize,
    pub next_experiments: Vec<Suggestion>,
    /// Actual experiment records, distinct from ranked suggestions.
    pub experiments: Vec<ExperimentRow>,
    pub audit: KnowledgeAudit,
    /// Event snapshots only. Shared dependencies are indexed once, not copied per decision.
    #[serde(skip)]
    pub decision_trails: HashMap<String, Vec<ReviewLink>>,
    /// Event snapshots only: labels for audit links from the very same project revision.
    #[serde(skip)]
    pub node_titles: HashMap<String, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewRelation {
    Dependency,
    Conflict,
    Support,
    Answer,
    Test,
    Context,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReviewLink {
    pub relation: ReviewRelation,
    pub node_id: String,
    pub status: String,
    pub needs_review: bool,
}

struct Node {
    r: NodeRef,
    has_source: bool,
    has_result: bool,
    seq: i64,
    author: String,
    created_at: String,
    pending_since: String,
    body: String,
}

impl Node {
    fn retired(&self) -> bool {
        RETIRED.contains(&self.r.status.as_str())
    }

    fn current(&self) -> bool {
        !self.retired() && self.r.status != "proposed"
    }

    fn evidence(&self) -> bool {
        // A plan must not become the evidence for its own finding via `produces`.
        if self.r.kind == "experiment" {
            return !self.r.stale && matches!(self.r.status.as_str(), "observed" | "reproduced");
        }
        !self.r.stale && (ESTABLISHED.contains(&self.r.status.as_str()) || self.r.status == "active")
    }

    fn experiment(&self) -> Option<ExperimentStage> {
        if self.r.kind != "experiment" || !self.current() { return None; }
        Some(match self.r.status.as_str() {
            _ if self.r.stale => ExperimentStage::NeedsReview,
            "disputed" | "unverified" | "hypothesis" => ExperimentStage::NeedsReview,
            "observed" | "reproduced" => ExperimentStage::Reported,
            _ if self.has_result => ExperimentStage::Reported,
            "active" => ExperimentStage::Active,
            _ => ExperimentStage::Planned,
        })
    }
}

struct Graph {
    nodes: Vec<Node>,
    /// (from, relation, to) as node indices, sorted by id.
    edges: Vec<(usize, String, usize)>,
    out: Vec<Vec<usize>>,
    inc: Vec<Vec<usize>>,
}

impl Graph {
    fn load(b: &Board, project: &str) -> AbResult<Self> {
        let mut st = b.conn.prepare(
            "SELECT n.id, n.kind, n.title, n.status, n.stale, n.revision, n.updated_at,
                    -- Generated provenance and proposed links alone are not a citation. If
                    -- the owner rewrote the source field, evaluate the new text instead.
                    CASE WHEN x.node_id IS NOT NULL AND n.source=coalesce(initial.source,n.source)
                         THEN coalesce(x.source_ref,'') || coalesce(x.evidence,'') ELSE n.source END,
                    t.id, n.author, substr(n.body,1,?2),
                    coalesce(initial.updated_at,n.updated_at), n.seq,
                    CASE WHEN n.status='proposed' THEN coalesce((
                        SELECT h.updated_at FROM knowledge_revisions h
                        WHERE h.id=n.id AND h.project_id=n.project_id AND h.revision > coalesce((
                            SELECT max(x.revision) FROM knowledge_revisions x
                            WHERE x.id=n.id AND x.project_id=n.project_id AND x.status!='proposed'
                        ),0) ORDER BY h.revision LIMIT 1
                    ),n.updated_at) ELSE '' END
             FROM knowledge_nodes n
             LEFT JOIN knowledge_revisions initial ON initial.id=n.id AND initial.project_id=n.project_id AND initial.revision=1
             LEFT JOIN knowledge_extractions x ON x.project_id=n.project_id AND x.node_id=n.id
             LEFT JOIN tasks t ON t.id=n.task_id AND t.project_id=n.project_id
             WHERE n.project_id=?1 ORDER BY n.id",
        )?;
        let mut nodes: Vec<Node> = st.query_map(params![project, DUP_BODY_CHARS], |r| {
            Ok(Node {
                r: NodeRef {
                    id: r.get(0)?, kind: r.get(1)?, title: r.get(2)?, status: r.get(3)?, stale: r.get(4)?,
                    revision: r.get(5)?, updated_at: r.get(6)?, task_id: r.get(8)?,
                },
                has_source: !r.get_ref(7)?.as_str().map_err(|e| rusqlite::Error::FromSqlConversionFailure(
                    7, rusqlite::types::Type::Text, Box::new(e),
                ))?.trim().is_empty(),
                has_result: false,
                author: r.get(9)?, body: r.get(10)?,
                created_at: r.get(11)?, seq: r.get(12)?, pending_since: r.get(13)?,
            })
        })?.collect::<Result<_, _>>()?;
        let by_id: HashMap<&str, usize> = nodes.iter().enumerate().map(|(i, n)| (n.r.id.as_str(), i)).collect();
        let mut st = b.conn.prepare(
            "SELECT from_id, relation, to_id FROM knowledge_edges WHERE project_id=? ORDER BY from_id, relation, to_id",
        )?;
        let mut edges = Vec::new();
        for row in st.query_map([project], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))? {
            let (a, rel, z) = row?;
            if let (Some(&a), Some(&z)) = (by_id.get(a.as_str()), by_id.get(z.as_str())) {
                edges.push((a, rel, z));
            }
        }
        let mut out = vec![Vec::new(); nodes.len()];
        let mut inc = vec![Vec::new(); nodes.len()];
        for (e, (a, rel, z)) in edges.iter().enumerate() {
            out[*a].push(e);
            inc[*z].push(e);
            let result = &nodes[*z].r;
            if rel == "produces" && matches!(result.kind.as_str(), "finding" | "observation" | "failure")
                && !result.stale && ESTABLISHED.contains(&result.status.as_str())
            {
                nodes[*a].has_result = true;
            }
        }
        Ok(Self { nodes, edges, out, inc })
    }

    fn incoming<'a>(&'a self, i: usize, rel: &'a str) -> impl Iterator<Item = usize> + 'a {
        self.inc[i].iter().map(|&e| &self.edges[e]).filter(move |(_, r, _)| r == rel).map(|(a, _, _)| *a)
    }

    fn outgoing<'a>(&'a self, i: usize, rel: &'a str) -> impl Iterator<Item = usize> + 'a {
        self.out[i].iter().map(|&e| &self.edges[e]).filter(move |(_, r, _)| r == rel).map(|(_, _, z)| *z)
    }

    fn neighbors(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        self.out[i].iter().map(|&e| self.edges[e].2).chain(self.inc[i].iter().map(|&e| self.edges[e].0))
    }

    fn degree(&self, i: usize) -> usize {
        self.out[i].len() + self.inc[i].len()
    }

    fn name(&self, i: usize) -> String {
        format!("\"{}\"", clip(&self.nodes[i].r.title, TITLE_CLIP))
    }

    fn open_decision(&self, i: usize) -> bool {
        let n = &self.nodes[i].r;
        n.kind == "decision" && UNDECIDED.contains(&n.status.as_str())
    }

    fn unanswered(&self, i: usize) -> bool {
        let n = &self.nodes[i].r;
        n.kind == "question" && !SETTLED_QUESTION.contains(&n.status.as_str())
            && !self.incoming(i, "answers").any(|a| self.nodes[a].evidence())
    }

    fn current_test(&self, hypothesis: usize) -> Option<(usize, ExperimentStage)> {
        let mut pending = None;
        for i in self.incoming(hypothesis, "tests") {
            match self.nodes[i].experiment() {
                Some(ExperimentStage::Reported) => return Some((i, ExperimentStage::Reported)),
                Some(ExperimentStage::Active) => pending = Some((i, ExperimentStage::Active)),
                Some(ExperimentStage::Planned) if pending.is_none() => pending = Some((i, ExperimentStage::Planned)),
                _ => {}
            }
        }
        pending
    }

    fn review_link(&self, i: usize, relation: ReviewRelation) -> ReviewLink {
        let n = &self.nodes[i];
        let (label, needs_review) = match n.r.kind.as_str() {
            _ if n.r.stale => ("stale", true),
            _ if !n.current() || n.r.status == "disputed" => (n.r.status.as_str(), true),
            "question" if self.unanswered(i) => ("unanswered", true),
            "question" => ("answered", false),
            "hypothesis" if !ESTABLISHED.contains(&n.r.status.as_str()) => match self.current_test(i) {
                None => ("no test", true),
                Some((_, ExperimentStage::Reported)) => ("interpret result", true),
                Some(_) => ("awaiting result", true),
            },
            "experiment" => {
                let stage = n.experiment().unwrap();
                (stage.label(), stage != ExperimentStage::Reported)
            }
            _ => (n.r.status.as_str(), !ESTABLISHED.contains(&n.r.status.as_str())),
        };
        ReviewLink { relation, node_id: n.r.id.clone(), status: label.into(), needs_review }
    }

    /// Keep a link's actual target. Support for a prerequisite is not support for a decision.
    fn decision_trails(&self) -> HashMap<String, Vec<ReviewLink>> {
        use ReviewRelation::*;
        let mut trails = HashMap::new();
        let decisions = (0..self.nodes.len()).filter(|&i| self.open_decision(i));
        for d in decisions {
            let dependencies = self.outgoing(d, "depends_on").filter(|&j| self.nodes[j].current());
            for i in std::iter::once(d).chain(dependencies) {
                if trails.contains_key(&self.nodes[i].r.id) { continue; }
                let mut links = Vec::new();
                if self.open_decision(i) {
                    links.extend(self.outgoing(i, "depends_on").map(|j| self.review_link(j, Dependency)));
                }
                let conflicts: BTreeSet<_> = self.incoming(i, "contradicts").chain(self.outgoing(i, "contradicts"))
                    .filter(|&j| self.nodes[j].current()).collect();
                links.extend(conflicts.into_iter().map(|j| self.review_link(j, Conflict)));
                for (edge, relation) in [("supports", Support), ("answers", Answer), ("tests", Test), ("informs", Context)] {
                    for j in self.incoming(i, edge) {
                        let n = &self.nodes[j];
                        let usable = match relation {
                            Support | Answer => n.evidence(),
                            Test => n.experiment().is_some(),
                            _ => n.current(),
                        };
                        if usable { links.push(self.review_link(j, relation)); }
                    }
                }
                trails.insert(self.nodes[i].r.id.clone(), links);
            }
        }
        trails
    }

    /// Only explicit dependencies are blockers. Keep softer links as context, after blockers.
    fn decisions(&self, i: usize) -> (bool, Vec<usize>) {
        let mut decisions: Vec<_> = self.incoming(i, "depends_on").filter(|&d| self.open_decision(d)).take(RELATED_CAP).collect();
        let blocking = !decisions.is_empty();
        for rel in ["informs", "affects"] {
            for d in self.outgoing(i, rel).filter(|&d| self.open_decision(d)) {
                if decisions.len() >= RELATED_CAP { break; }
                if !decisions.contains(&d) { decisions.push(d); }
            }
        }
        (blocking, decisions)
    }
}

pub(crate) fn tokens(text: &str) -> BTreeSet<String> {
    const STOP: &[&str] = &[
        "the", "for", "with", "and", "are", "was", "were", "is", "be", "to", "of", "in", "on", "at", "by", "an", "or",
        "it", "its", "as", "from", "that", "this", "does", "do", "can", "we", "our", "how", "what", "which", "whether",
        "und", "der", "die", "das", "mit", "von", "den", "ein", "eine", "ist", "für",
    ];
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .filter(|s| !STOP.contains(&s.as_str()))
        .map(|s| if s.len() > 4 && s.ends_with('s') && !s.ends_with("ss") { s[..s.len() - 1].to_string() } else { s })
        .collect()
}

pub(crate) fn jaccard(a: &BTreeSet<String>, b: &BTreeSet<String>) -> f64 {
    let shared = a.intersection(b).count();
    let union = a.len() + b.len() - shared;
    if union == 0 { 0.0 } else { shared as f64 / union as f64 }
}

// A changed quantity or a negation can invert the claim despite a nearly identical title.
pub(crate) fn significant_difference(a: &BTreeSet<String>, b: &BTreeSet<String>) -> bool {
    a.symmetric_difference(b).any(|s| s.chars().any(|c| c.is_numeric())
        || matches!(s.as_str(), "no" | "not" | "never" | "without" | "nicht" | "kein" | "keine" | "ohne"))
}

struct Collector {
    issues: Vec<AuditIssue>,
}

impl Collector {
    fn push(&mut self, kind: IssueKind, severity: Severity, node_ids: Vec<String>, explanation: String) {
        self.issues.push(AuditIssue { kind, severity, node_ids, explanation });
    }
}

fn days_since(ts: &str) -> Option<i64> {
    let t = chrono::DateTime::parse_from_rfc3339(ts).ok()?;
    Some((chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_days().max(0))
}

/// The GUI uses a project-local event watermark so same-millisecond edits cannot be missed or repeated.
#[derive(Default)]
struct Visit {
    created: BTreeSet<String>,
    updated: BTreeSet<String>,
    proposed: BTreeSet<String>,
    added: usize,
    removed: usize,
}

impl Visit {
    fn load(b: &Board, project: &str, after: i64) -> AbResult<Self> {
        let mut visit = Self::default();
        let mut st = b.conn.prepare(
            "SELECT e.kind,json_extract(e.data,'$.knowledge_id'),
                    json_extract(e.data,'$.status')='proposed' AND NOT EXISTS (
                        SELECT 1 FROM knowledge_revisions r WHERE r.project_id=e.project_id
                        AND r.id=json_extract(e.data,'$.knowledge_id') AND r.revision=json_extract(e.data,'$.revision')-1
                        AND r.status='proposed')
             FROM events e WHERE e.project_id=? AND e.id>? AND e.kind IN
             ('knowledge.created','knowledge.updated','knowledge.linked','knowledge.unlinked') ORDER BY id",
        )?;
        let mut rows = st.query(params![project, after])?;
        while let Some(row) = rows.next()? {
            match row.get::<_, String>(0)?.as_str() {
                "knowledge.linked" => visit.added += 1,
                "knowledge.unlinked" => visit.removed += 1,
                kind => {
                    let id = row.get::<_, String>(1)?;
                    if row.get::<_, bool>(2)? { visit.proposed.insert(id.clone()); }
                    if kind == "knowledge.created" { visit.created.insert(id); }
                    else { visit.updated.insert(id); }
                }
            }
        }
        Ok(visit)
    }
}

fn cap(audit: &mut KnowledgeAudit) {
    let mut shown = BTreeMap::new();
    audit.issues.retain(|i| {
        let n = shown.entry(i.kind).or_insert(0);
        *n += 1;
        *n <= LIST_CAP
    });
    audit.suggestions.truncate(LIST_CAP);
}

impl Board {
    /// Audit one project's knowledge. Age in days is relative to the time of this read.
    pub fn knowledge_audit(&self, project: &str) -> AbResult<KnowledgeAudit> {
        let tx = self.conn.unchecked_transaction()?;
        self.get_project(project)?;
        let g = Graph::load(self, project)?;
        drop(tx);
        let mut a = audit(project, &g, &g.pending());
        cap(&mut a);
        Ok(a)
    }

    /// `since` (inclusive RFC 3339, UTC date or age) filters only changes, not the current audit.
    pub fn research_overview(&self, project: &str, since: Option<&str>) -> AbResult<ResearchOverview> {
        let (mut o, _) = self.overview_snapshot(project, since, None)?;
        cap(&mut o.audit);
        Ok(o)
    }

    /// Complete, locally pageable GUI snapshot. Changes are strictly after `after`; the cursor,
    /// audit, link labels and all rows come from the same read, including on live refreshes.
    pub fn research_since_event(&self, project: &str, after: i64) -> AbResult<(ResearchOverview, i64)> {
        if after < 0 { return Err(invalid!("negative research event cursor")); }
        self.overview_snapshot(project, None, Some(after))
    }

    fn overview_snapshot(&self, project: &str, since: Option<&str>, after: Option<i64>) -> AbResult<(ResearchOverview, i64)> {
        let since = since.map(parse_since).transpose()?;
        let tx = self.conn.unchecked_transaction()?;
        self.get_project(project)?;
        let g = Graph::load(self, project)?;
        // Event-based visits page the cached result in the GUI. Time-based CLI and bridge
        // summaries retain their bounded lists; the bridge pages the full audit separately.
        let full = after.is_some();
        let limit = if full { usize::MAX } else { LIST_CAP };
        let board_decisions = tx.prepare(
            "SELECT d.id,d.title,t.id,k.id FROM decisions d LEFT JOIN tasks t ON t.id=d.task_id AND t.project_id=d.project_id
             LEFT JOIN decision_knowledge l ON l.decision_id=d.id
             LEFT JOIN knowledge_nodes k ON k.id=l.knowledge_id AND k.project_id=d.project_id
             WHERE d.project_id=? AND d.status='open' ORDER BY d.created_at,d.id LIMIT ?",
        )?.query_map(params![project, if full { -1 } else { LIST_CAP as i64 }], |r| Ok(BoardDecision {
            id: r.get(0)?, title: r.get(1)?, task_id: r.get(2)?, knowledge_id: r.get(3)?,
        }))?.collect::<Result<Vec<_>, _>>()?;
        let board_decisions_total = if board_decisions.len() < limit {
            board_decisions.len()
        } else {
            tx.query_row("SELECT count(*) FROM decisions WHERE project_id=? AND status='open'", [project], |r| r.get::<_, i64>(0))? as usize
        };
        let mut cursor = 0;
        let visit = if let Some(after) = after {
            cursor = tx.query_row("SELECT coalesce(max(id),0) FROM events WHERE project_id=?", [project], |r| r.get(0))?;
            Some(Visit::load(self, project, after)?)
        } else { None };
        let (links_added, links_removed) = if let Some(t) = &since {
            tx.query_row(
                "SELECT count(*) FILTER (WHERE kind='knowledge.linked'),count(*) FILTER (WHERE kind='knowledge.unlinked')
                 FROM events WHERE project_id=? AND ts>=?", params![project, t],
                |r| Ok((r.get::<_, i64>(0)? as usize, r.get::<_, i64>(1)? as usize)),
            )?
        } else { visit.as_ref().map(|v| (v.added, v.removed)).unwrap_or_default() };
        drop(tx);

        let mut order: Vec<_> = (0..g.nodes.len()).collect();
        order.sort_unstable_by_key(|&i| std::cmp::Reverse(g.nodes[i].seq));
        let listed = |pred: &dyn Fn(usize) -> bool| {
            let mut rows = Vec::new();
            let mut total = 0;
            for &i in &order {
                if pred(i) {
                    total += 1;
                    if rows.len() < limit { rows.push(g.nodes[i].r.clone()); }
                }
            }
            (total, rows)
        };
        let changes = since.or_else(|| after.map(|e| format!("event:{e}"))).map(|since| {
            let new = |i: usize| match &visit {
                Some(v) => v.created.contains(&g.nodes[i].r.id),
                None => g.nodes[i].created_at >= since,
            };
            let (new_total, new_nodes) = listed(&new);
            let (updated_total, updated_nodes) = listed(&|i| !new(i) && match &visit {
                Some(v) => v.updated.contains(&g.nodes[i].r.id),
                None => g.nodes[i].r.updated_at >= since,
            });
            let (proposals_total, new_proposals) = listed(&|i| g.nodes[i].r.status == "proposed" && match &visit {
                Some(v) => v.proposed.contains(&g.nodes[i].r.id),
                None => g.nodes[i].pending_since >= since,
            });
            KnowledgeChanges { since, new_total, updated_total, proposals_total, links_added, links_removed, new_nodes, updated_nodes, new_proposals }
        });
        let (open_decisions_total, open_decisions) = listed(&|i| g.open_decision(i));
        let (uncertain_total, uncertain) = listed(&|i| {
            let n = &g.nodes[i];
            n.current() && (matches!(n.r.status.as_str(), "hypothesis" | "unverified" | "disputed")
                || (matches!(n.r.kind.as_str(), "hypothesis" | "risk" | "unknown") && !ESTABLISHED.contains(&n.r.status.as_str()))
                || g.unanswered(i))
        });
        let pending = g.pending();
        let pending_proposals = pending.iter().take(limit).map(|n| n.r.clone()).collect();
        let audit = audit(project, &g, &pending);
        let mut suggestions = audit.suggestions.iter().filter(|s| s.experiment);
        let next_experiments: Vec<_> = suggestions.by_ref().take(limit).cloned().collect();
        let next_experiments_total = next_experiments.len() + suggestions.count();
        let experiments = order.iter().filter_map(|&i| {
            let node = &g.nodes[i];
            Some(ExperimentRow { stage: node.experiment()?, experiment: node.r.clone() })
        }).take(limit).collect();
        let decision_trails = if full { g.decision_trails() } else { HashMap::new() };
        let node_titles = if full {
            g.nodes.into_iter().map(|n| (n.r.id, n.r.title)).collect()
        } else {
            HashMap::new()
        };
        Ok((ResearchOverview {
            project_id: project.into(), changes, open_decisions_total, open_decisions, board_decisions_total, board_decisions,
            pending_proposals, uncertain_total, uncertain, next_experiments_total, next_experiments, experiments, audit,
            decision_trails, node_titles,
        }, cursor))
    }
}

impl Graph {
    fn pending(&self) -> Vec<&Node> {
        let mut pending: Vec<_> = self.nodes.iter().filter(|n| n.r.status == "proposed").collect();
        pending.sort_unstable_by(|a, b| (&a.pending_since, &a.r.id).cmp(&(&b.pending_since, &b.r.id)));
        pending
    }
}

fn audit(project: &str, g: &Graph, pending: &[&Node]) -> KnowledgeAudit {
    let mut c = Collector { issues: Vec::new() };
    let mut experiment_progress = ExperimentProgress::default();
    let mut suggestions: Vec<(u8, std::cmp::Reverse<usize>, Suggestion)> = Vec::new();
    let mut suggest = |tier: u8, weight: usize, action: &'static str, experiment_reason: Option<&'static str>, node_ids: Vec<String>, text: String| {
        suggestions.push((tier, std::cmp::Reverse(weight), Suggestion {
            rank: 0, action, experiment: experiment_reason.is_some(), experiment_reason, node_ids, text,
        }));
    };
    let id = |i: usize| g.nodes[i].r.id.clone();

    // Contradictions between records that are still in force.
    let mut contested = BTreeSet::new();
    let mut conflicts = BTreeSet::new();
    let mut supersedes = BTreeSet::new();
    for &(a, ref rel, z) in &g.edges {
        let key = (a.min(z), a.max(z));
        if rel == "supersedes" { supersedes.insert(key); }
        if rel != "contradicts" || !conflicts.insert(key) || !g.nodes[a].current() || !g.nodes[z].current() {
            continue;
        }
        contested.extend([a, z]);
        let text = format!("{} explicitly contradicts {}.", g.name(a), g.name(z));
        c.push(IssueKind::Contradiction, Severity::High, vec![id(a), id(z)], text);
        suggest(1, g.degree(a) + g.degree(z), "resolve_contradiction",
            Some("Two current entries explicitly contradict each other."), vec![id(a), id(z)],
            format!("Compare {} and {} under the same conditions to resolve their contradiction.", g.name(a), g.name(z)));
    }

    for (i, n) in g.nodes.iter().enumerate() {
        let r = &n.r;
        let status = r.status.as_str();
        match n.experiment() {
            Some(ExperimentStage::Planned) => experiment_progress.planned += 1,
            Some(ExperimentStage::Active) => experiment_progress.active += 1,
            Some(ExperimentStage::Reported) => experiment_progress.reported += 1,
            Some(ExperimentStage::NeedsReview) => experiment_progress.needs_review += 1,
            None => {}
        }
        if status == "disputed" {
            c.push(IssueKind::Disputed, Severity::High, vec![id(i)], format!("{} is disputed.", g.name(i)));
            if !contested.contains(&i) {
                suggest(1, g.degree(i), "resolve_dispute", Some("This claim is still disputed."), vec![id(i)],
                    format!("Gather discriminating evidence to settle the dispute about {}.", g.name(i)));
            }
        }

        // Established claims need a source, supporting evidence or an origin.
        if CLAIMS.contains(&r.kind.as_str()) && ESTABLISHED.contains(&status) && !n.has_source
            && !g.incoming(i, "supports").chain(g.incoming(i, "produces")).chain(g.outgoing(i, "derived_from"))
                .any(|j| g.nodes[j].evidence())
        {
            let severity = if r.kind == "decision" { Severity::High } else { Severity::Medium };
            c.push(IssueKind::MissingEvidence, severity, vec![id(i)],
                format!("{} {} is {status} but has no citation or current support, producer or origin.", r.kind, g.name(i)));
            suggest(if severity == Severity::High { 2 } else { 4 }, g.degree(i), "add_evidence", None, vec![id(i)],
                format!("Cite a source or link supporting evidence for {} {}.", r.kind, g.name(i)));
        }

        if r.kind == "hypothesis" && n.current() && !ESTABLISHED.contains(&status) {
            let test = g.current_test(i);
            if !matches!(test, Some((_, ExperimentStage::Reported))) {
                let (blocking, decisions) = g.decisions(i);
                let severity = if blocking { Severity::High } else { Severity::Medium };
                let mut ids = vec![id(i)];
                if let Some((j, _)) = test { ids.push(id(j)); }
                ids.extend(decisions.iter().copied().map(id));
                let extra = decisions.first().map(|&d| format!(" It bears on the open decision {}.", g.name(d))).unwrap_or_default();
                let (kind, action, problem, step) = if let Some((j, _)) = test {
                    (IssueKind::AwaitingResult, "record_result", "A test is planned or active, but no current result is recorded.",
                        format!("After running {}, link the outcome and its source via produces, even if negative.{extra}", g.name(j)))
                } else {
                    (IssueKind::UntestedHypothesis, "test_hypothesis", "No current experiment is linked via tests.",
                        format!("Compare hypothesis {} with a baseline; define what would refute it.{extra}", g.name(i)))
                };
                c.push(kind, severity, ids.clone(), format!("Hypothesis {}: {problem}", g.name(i)));
                let why = if blocking { "An open technical decision depends on this hypothesis." } else { problem };
                suggest(if blocking { 1 } else { 2 }, g.degree(i), action, Some(why), ids, step);
            }
        }

        if n.current() && g.unanswered(i) {
            let (blocking, decisions) = g.decisions(i);
            let mut ids = vec![id(i)];
            ids.extend(decisions.iter().copied().map(id));
            let (severity, tier, reason) = match decisions.first() {
                Some(&d) if blocking => (Severity::High, 0, format!(" The open decision {} depends on it.", g.name(d))),
                Some(&d) => (Severity::Medium, 2, format!(" It informs or affects the open decision {}.", g.name(d))),
                None => (Severity::Low, 5, String::new()),
            };
            c.push(IssueKind::UnansweredQuestion, severity, ids.clone(),
                format!("Question {} has no current answer linked.{reason}", g.name(i)));
            let why = decisions.first().map(|_| if blocking {
                "An open technical decision depends on this unanswered question."
            } else {
                "This question informs a technical decision but has no current answer."
            });
            suggest(tier, g.degree(i), "answer_question", why, ids,
                format!("Research and link an answer to {}.{reason}", g.name(i)));
        }

        if matches!(r.kind.as_str(), "risk" | "unknown") && n.current() && r.task_id.is_none()
            && !g.neighbors(i).any(|j| matches!(g.nodes[j].experiment(), Some(ExperimentStage::Planned | ExperimentStage::Active | ExperimentStage::Reported))
                || (g.nodes[j].current() && g.nodes[j].r.task_id.is_some()))
        {
            let severity = if r.kind == "risk" { Severity::Medium } else { Severity::Low };
            c.push(IssueKind::UnaddressedRisk, severity, vec![id(i)],
                format!("{} {} has no current experiment or task linked.", if r.kind == "risk" { "Risk" } else { "Unknown" }, g.name(i)));
            suggest(3, g.degree(i), "investigate_risk", Some("No current experiment or task is linked."), vec![id(i)],
                format!("Measure the impact of {} {} and identify a mitigation.", r.kind, g.name(i)));
        }

        if r.stale && n.current() {
            let severity = if matches!(r.kind.as_str(), "summary" | "decision") { Severity::Medium } else { Severity::Low };
            c.push(IssueKind::Stale, severity, vec![id(i)],
                format!("{} {} may be outdated: evidence it relies on changed after its last review.", r.kind, g.name(i)));
            suggest(8, g.degree(i), "revalidate", None, vec![id(i)], format!("Check and revalidate {} {}.", r.kind, g.name(i)));
        }

        if n.retired() || r.stale {
            let kind = if status == "superseded" { IssueKind::SupersededDependency } else { IssueKind::StaleDependency };
            let reason = if n.retired() { status } else { "stale" };
            let users: BTreeSet<_> = g.incoming(i, "depends_on").chain(g.incoming(i, "derived_from"))
                .filter(|&j| g.nodes[j].current()).collect();
            let successor = g.incoming(i, "supersedes").find(|&s| g.nodes[s].current() && !g.nodes[s].r.stale);
            for j in users {
                c.push(kind, Severity::Medium, vec![id(j), id(i)],
                    format!("{} still relies on the {reason} {}.", g.name(j), g.name(i)));
                let mut ids = vec![id(j), id(i)];
                let hint = successor.map(|s| {
                    ids.push(id(s));
                    format!(" (possible successor: {})", g.name(s))
                }).unwrap_or_default();
                suggest(6, g.degree(j), "update_dependency", None, ids,
                    format!("Review {} against the {reason} {}{hint}.", g.name(j), g.name(i)));
            }
        }

        if status == "proposed" {
            c.push(IssueKind::PendingProposal, Severity::Low, vec![id(i)],
                format!("{} {} by {} awaits review since {}.", r.kind, g.name(i), clip(&n.author, 60), n.pending_since.get(..10).unwrap_or(&n.pending_since)));
        }

        if g.degree(i) == 0 && r.task_id.is_none() && !matches!(r.kind.as_str(), "vision" | "objective") && n.current() {
            c.push(IssueKind::Orphan, Severity::Low, vec![id(i)], format!("{} {} has no links or task.", r.kind, g.name(i)));
            suggest(9, 0, "connect_record", None, vec![id(i)],
                format!("Check whether the isolated {} {} belongs with an existing task or knowledge entry.", r.kind, g.name(i)));
        }
    }

    // Likely duplicates: same kind, similar normalized titles, or related titles with overlapping text.
    let live: Vec<usize> = (0..g.nodes.len()).filter(|&i| !g.nodes[i].retired()).collect();
    let titles: HashMap<usize, BTreeSet<String>> = live.iter().map(|&i| (i, tokens(&g.nodes[i].r.title))).collect();
    let mut postings: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
    for &i in &live {
        for t in &titles[&i] {
            postings.entry((g.nodes[i].r.kind.as_str(), t.as_str())).or_default().push(i);
        }
    }
    let mut duplicate_search_limited = postings.values().any(|l| l.len() > DUP_POSTING_CAP);
    let mut pairs = BTreeSet::new();
    let mut budget = DUP_PAIR_BUDGET;
    // Charge for candidate visits (including repeated pairs across terms), not just matches.
    // Even identical titles can have only common terms. Give each repeated title a
    // representative to compare against without enumerating a quadratic clique.
    let mut exact = HashMap::new();
    for &i in &live {
        let n = &g.nodes[i].r;
        let first = *exact.entry((&n.kind, n.title.to_lowercase())).or_insert(i);
        if first != i {
            if budget == 0 { duplicate_search_limited = true; break; }
            pairs.insert((first, i));
            budget -= 1;
        }
    }
    'outer: for list in postings.values().filter(|l| l.len() <= DUP_POSTING_CAP) {
        for (x, &a) in list.iter().enumerate() {
            for &b in &list[x + 1..] {
                if budget == 0 {
                    duplicate_search_limited = true;
                    break 'outer;
                }
                budget -= 1;
                pairs.insert((a.min(b), a.max(b)));
            }
        }
    }
    let mut bodies: HashMap<usize, BTreeSet<String>> = HashMap::new();
    for (a, b) in pairs {
        if conflicts.contains(&(a, b)) || supersedes.contains(&(a, b)) || significant_difference(&titles[&a], &titles[&b]) {
            continue;
        }
        let title = if titles[&a].is_empty() && titles[&b].is_empty() { 1.0 } else { jaccard(&titles[&a], &titles[&b]) };
        let duplicate = title >= 0.75 || (title >= 0.5 && {
            for i in [a, b] {
                bodies.entry(i).or_insert_with(|| tokens(&g.nodes[i].body));
            }
            let (x, y) = (&bodies[&a], &bodies[&b]);
            x.len() >= 8 && y.len() >= 8 && jaccard(x, y) >= 0.6
        });
        if duplicate {
            c.push(IssueKind::Duplicate, Severity::Medium, vec![id(a), id(b)],
                format!("{} and {} look like the same {} ({}% title overlap).", g.name(a), g.name(b), g.nodes[a].r.kind, (title * 100.0).round() as i64));
            suggest(7, 0, "merge_duplicates", None, vec![id(a), id(b)],
                format!("Compare the overlapping titles {} and {}; merge only if the underlying records agree.", g.name(a), g.name(b)));
        }
    }

    // Proposals: one aggregated suggestion, oldest first.
    let proposals = ProposalQueue {
        count: pending.len(),
        oldest_at: pending.first().map(|n| n.pending_since.clone()),
        oldest_age_days: pending.first().and_then(|n| days_since(&n.pending_since)),
    };
    if let Some(oldest) = pending.first() {
        suggest(4, pending.len(), "review_proposals", None, pending.iter().take(RELATED_CAP).map(|n| n.r.id.clone()).collect(),
            format!("Review {} pending proposal{} (oldest since {}).", pending.len(), if pending.len() == 1 { "" } else { "s" },
                oldest.pending_since.get(..10).unwrap_or(&oldest.pending_since)));
    }

    let mut issues = c.issues;
    issues.sort_by(|a, b| (a.severity, a.kind, &a.node_ids).cmp(&(b.severity, b.kind, &b.node_ids)));
    let mut counts: BTreeMap<IssueKind, usize> = BTreeMap::new();
    for i in &issues { *counts.entry(i.kind).or_default() += 1; }
    suggestions.sort_by(|(t1, w1, s1), (t2, w2, s2)| (t1, w1, &s1.node_ids).cmp(&(t2, w2, &s2.node_ids)));
    let suggestions: Vec<_> = suggestions.into_iter().enumerate()
        .map(|(rank, (_, _, s))| Suggestion { rank: rank + 1, ..s }).collect();
    KnowledgeAudit {
        project_id: project.into(), node_count: g.nodes.len(), edge_count: g.edges.len(), counts, proposals, experiment_progress,
        duplicate_search_limited, issues_total: issues.len(), suggestions_total: suggestions.len(), issues, suggestions,
    }
}

/// Arguments of the orchestrator's `board_knowledge_audit` tool.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AuditArgs {
    #[serde(default)]
    offset: usize,
    since: Option<String>,
}

/// Read-only, paginated research overview for external agents.
pub fn audit_page(b: &Board, project: &str, offset: usize, since: Option<String>) -> AbResult<serde_json::Value> {
    bridge_page(b, project, AuditArgs { offset, since })
}

/// One bounded page for the orchestrator bridge: issues are paginated, the ranked suggestions, open
/// decisions, uncertain items and changes come with the first page only.
pub(crate) fn bridge_page(b: &Board, project: &str, a: AuditArgs) -> AbResult<serde_json::Value> {
    const ISSUES: usize = 20;
    const LIST: usize = 12;
    i64::try_from(a.offset).map_err(|_| invalid!("knowledge page offset is too large"))?;
    // Page before applying the CLI's per-kind display cap. Every counted issue is reachable.
    let (o, _) = b.overview_snapshot(project, a.since.as_deref(), None)?;
    let audit = &o.audit;
    let end = audit.issues_total.min(a.offset.saturating_add(ISSUES));
    let page = &audit.issues[a.offset.min(end)..end];
    let next = (end < audit.issues_total).then_some(end);
    let mut out = serde_json::json!({
        "node_count": audit.node_count, "edge_count": audit.edge_count, "counts": audit.counts,
        "issues_total": audit.issues_total, "duplicate_search_limited": audit.duplicate_search_limited,
        "proposals": audit.proposals, "issues": page, "next_offset": next,
        "experiment_progress": audit.experiment_progress,
        "note": "Suggestions only; nothing was changed. The owner reviews proposed corrections.",
    });
    if a.offset == 0 {
        let short = |v: &[NodeRef]| -> Vec<NodeRef> {
            v.iter().take(LIST).map(|n| NodeRef { title: clip(&n.title, TITLE_CLIP), ..n.clone() }).collect()
        };
        out["suggestions_total"] = audit.suggestions_total.into();
        out["suggestions"] = serde_json::to_value(&audit.suggestions[..audit.suggestions.len().min(LIST)])?;
        out["next_experiments_total"] = o.next_experiments_total.into();
        out["next_experiments"] = serde_json::to_value(&o.next_experiments[..o.next_experiments.len().min(LIST)])?;
        out["open_decisions_total"] = o.open_decisions_total.into();
        out["open_decisions"] = serde_json::to_value(short(&o.open_decisions))?;
        out["board_decisions_total"] = o.board_decisions_total.into();
        out["board_decisions"] = serde_json::to_value(o.board_decisions.iter().take(LIST).map(|d| BoardDecision {
            title: clip(&d.title, TITLE_CLIP), ..d.clone()
        }).collect::<Vec<_>>())?;
        out["uncertain_total"] = o.uncertain_total.into();
        out["uncertain"] = serde_json::to_value(short(&o.uncertain))?;
        out["pending_proposals"] = serde_json::to_value(short(&o.pending_proposals))?;
        if let Some(c) = &o.changes {
            out["changes"] = serde_json::json!({
                "since": c.since, "new_total": c.new_total, "updated_total": c.updated_total,
                "proposals_total": c.proposals_total, "links_added": c.links_added, "links_removed": c.links_removed,
                "new_nodes": short(&c.new_nodes), "updated_nodes": short(&c.updated_nodes), "new_proposals": short(&c.new_proposals),
            });
        }
    }
    Ok(out)
}
