//! Source claims: a claim attached to a task with where it comes from. The owner or an agent can write
//! one; only the owner sets what is known about it (reachable, claim supported, contradicted, not checked).
//! The board checks the shape of a record, never whether the claim is true.

use crate::board::{log_event, require_user, Board};
use crate::db::with_tx;
use crate::error::{AbError, AbResult};
use crate::ids::{check_id, new_id, IdKind};
use crate::invalid;
use crate::model::Actor;
use crate::util::now;
use rusqlite::{params, OptionalExtension, Row};
use serde::Serialize;

pub const STATES: &[&str] = &["not_checked", "reachable", "supported", "contradicted"];

#[derive(Clone, Debug, Default)]
pub struct NewSource {
    pub claim: String,
    /// paper, standard, datasheet, web page, dataset, ... (free text)
    pub source_type: String,
    /// URL or DOI
    pub locator: String,
    /// Document revision or date.
    pub revision: String,
    /// Page, table, section.
    pub location: String,
    /// A short supporting passage, quoted.
    pub passage: String,
    /// Test conditions the source states.
    pub conditions: String,
    pub conflicting: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct SourceClaim {
    pub id: String,
    pub project_id: String,
    pub task_id: String,
    pub claim: String,
    pub source_type: String,
    pub locator: String,
    pub revision: String,
    pub location: String,
    pub passage: String,
    pub conditions: String,
    pub conflicting: String,
    /// `not_checked` | `reachable` | `supported` | `contradicted`: set by the owner only. Four different
    /// states: a reachable source says nothing about whether it supports the claim.
    pub state: String,
    pub state_by: Option<String>,
    pub state_at: Option<String>,
    pub created_by: String,
    pub created_at: String,
}

fn row(r: &Row) -> rusqlite::Result<SourceClaim> {
    Ok(SourceClaim {
        id: r.get("id")?,
        project_id: r.get("project_id")?,
        task_id: r.get("task_id")?,
        claim: r.get("claim")?,
        source_type: r.get("source_type")?,
        locator: r.get("locator")?,
        revision: r.get("revision")?,
        location: r.get("location")?,
        passage: r.get("passage")?,
        conditions: r.get("conditions")?,
        conflicting: r.get("conflicting")?,
        state: r.get("state")?,
        state_by: r.get("state_by")?,
        state_at: r.get("state_at")?,
        created_by: r.get("created_by")?,
        created_at: r.get("created_at")?,
    })
}

fn check(field: &str, s: &str, max: usize) -> AbResult<()> {
    if s.chars().count() > max || s.contains('\0') {
        return Err(invalid!("{field} is too long (max {max} characters) or contains NUL"));
    }
    Ok(())
}

impl Board {
    pub fn add_source_claim(&self, actor: &Actor, task_id: &str, n: &NewSource) -> AbResult<SourceClaim> {
        let task = self.get_task(task_id)?;
        if n.claim.trim().is_empty() || n.source_type.trim().is_empty() {
            return Err(invalid!("a source record needs the claim and the source type"));
        }
        check("claim", &n.claim, 2000)?;
        check("source type", &n.source_type, 60)?;
        check("locator", &n.locator, 500)?;
        check("revision", &n.revision, 200)?;
        check("location", &n.location, 200)?;
        check("passage", &n.passage, 1000)?;
        check("conditions", &n.conditions, 1000)?;
        check("conflicting evidence", &n.conflicting, 2000)?;
        let loc = n.locator.trim();
        if !loc.is_empty() && !(loc.starts_with("http://") || loc.starts_with("https://") || loc.starts_with("doi:") || loc.starts_with("10.")) {
            return Err(invalid!("locator must be an http(s) URL or a DOI (doi:10... or 10...)"));
        }
        let id = new_id(IdKind::Source);
        with_tx(&self.conn, |c| {
            c.execute(
                "INSERT INTO source_claims (id,project_id,task_id,claim,source_type,locator,revision,location,passage,conditions,conflicting,created_by,created_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![id, task.project_id, task.id, n.claim.trim(), n.source_type.trim(), loc, n.revision, n.location, n.passage, n.conditions, n.conflicting, actor.label(), now()],
            )?;
            log_event(c, &actor.label(), Some(&task.project_id), Some(&task.id), None, "source.added", &format!("{id}: {}", crate::util::clip(&crate::util::one_line(&n.claim), 120)), serde_json::json!({"source_id": id}))?;
            Ok(())
        })?;
        self.get_source_claim(&id)
    }

    pub fn get_source_claim(&self, id: &str) -> AbResult<SourceClaim> {
        check_id(IdKind::Source, id)?;
        self.conn.query_row("SELECT * FROM source_claims WHERE id=?", [id], row).optional()?.ok_or_else(|| AbError::NotFound(format!("source claim {id}")))
    }

    pub fn list_source_claims(&self, task_id: &str) -> AbResult<Vec<SourceClaim>> {
        let mut st = self.conn.prepare("SELECT * FROM source_claims WHERE task_id=? ORDER BY created_at, rowid")?;
        let v = st.query_map([task_id], row)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    /// The owner's word about a source claim. Nobody else sets it.
    pub fn set_source_state(&self, actor: &Actor, id: &str, state: &str) -> AbResult<SourceClaim> {
        require_user(actor, "setting the state of a source claim")?;
        if !STATES.contains(&state) {
            return Err(invalid!("state must be one of {}", STATES.join(", ")));
        }
        let s = self.get_source_claim(id)?;
        with_tx(&self.conn, |c| {
            c.execute("UPDATE source_claims SET state=?, state_by=?, state_at=? WHERE id=?", params![state, actor.label(), now(), id])?;
            log_event(c, &actor.label(), Some(&s.project_id), Some(&s.task_id), None, "source.state", &format!("{id}: {} -> {state}", s.state), serde_json::json!({"source_id": id, "state": state}))?;
            Ok(())
        })?;
        self.get_source_claim(id)
    }
}
