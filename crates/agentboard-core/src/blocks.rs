//! Blocks: what an open-ended task delivers instead of one finished, literal solution.
//!
//! The owner names a direction ("a wristband"). Agents split it into parts (signal, feedback, processing,
//! form) and collect several options per part. The owner picks and combines. What a block gives and needs
//! is plain text in comma-separated words, so a missing connection is found without a model.

use crate::board::{check_text, log_event, Board};
use crate::compass::{require_quote, Reader, MAX_ENTRY, MAX_QUOTE};
use crate::db::with_tx;
use crate::error::{AbError, AbResult};
use crate::ids::{check_id, new_id, IdKind};
use crate::model::Actor;
use crate::util::{clip, now, one_line};
use crate::{conflict, invalid};
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeSet;

pub const STAGES: [&str; 4] = ["idea", "researched", "tried", "works"];
const MAX_WHAT: usize = 1_500;
/// Options per part. More than this is a pile again, not a choice.
pub const MAX_OPTIONS: usize = 6;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Block {
    pub id: String,
    pub project_id: String,
    pub direction: String,
    pub part: String,
    #[serde(flatten)]
    pub data: BlockData,
    /// "" (undecided), "picked" or "out".
    pub choice: String,
    pub choice_reason: String,
    pub created_by: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BlockData {
    pub title: String,
    pub what: String,
    /// What it offers to other blocks, comma separated ("hand motion, 100 Hz stream").
    pub gives: String,
    /// What it takes from other blocks, in the same words.
    pub needs: String,
    pub effort: String,
    /// Source, measurement or "none".
    pub evidence: String,
    /// Folder or branch once something was built.
    pub location: String,
    pub stage: String,
}

/// A block as an agent hands it in (MCP, orchestrator bridge, worker report). No choice field: picking is the owner's.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockDraft {
    pub direction: String,
    pub part: String,
    pub title: String,
    #[serde(default)]
    pub what: String,
    #[serde(default)]
    pub gives: String,
    #[serde(default)]
    pub needs: String,
    #[serde(default)]
    pub effort: String,
    #[serde(default)]
    pub evidence: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub stage: String,
}

impl BlockDraft {
    fn split(self) -> AbResult<(String, String, BlockData)> {
        let (direction, part) = (one_line(self.direction.trim()), one_line(self.part.trim()));
        if direction.is_empty() || part.is_empty() {
            return Err(invalid!("a block needs a direction (what the owner wants) and a part (the place it fits in)"));
        }
        check_text("direction", &direction, MAX_ENTRY)?;
        check_text("part", &part, MAX_ENTRY)?;
        let mut d = BlockData { title: self.title, what: self.what, gives: self.gives, needs: self.needs, effort: self.effort, evidence: self.evidence, location: self.location, stage: self.stage };
        check(&mut d)?;
        Ok((direction, part, d))
    }
}

pub const MAX_BLOCKS_PER_REPORT: usize = 24;

pub(crate) fn validate_drafts(v: &[BlockDraft]) -> AbResult<()> {
    if v.len() > MAX_BLOCKS_PER_REPORT {
        return Err(invalid!("blocks: more than {MAX_BLOCKS_PER_REPORT} entries"));
    }
    v.iter().enumerate().try_for_each(|(i, d)| d.clone().split().map(|_| ()).map_err(|e| invalid!("block {}: {e}", i + 1)))
}

/// Result of putting the picked blocks of a direction together.
#[derive(Clone, Debug, Serialize)]
pub struct Kit {
    pub direction: String,
    pub picked: Vec<Block>,
    /// (block title, need) pairs no picked block gives.
    pub missing: Vec<(String, String)>,
    /// Parts with options but without a pick.
    pub open_parts: Vec<String>,
}

fn row_block(r: &Row) -> rusqlite::Result<Block> {
    Ok(Block {
        id: r.get("id")?, project_id: r.get("project_id")?, direction: r.get("direction")?, part: r.get("part")?,
        data: BlockData {
            title: r.get("title")?, what: r.get("what")?, gives: r.get("gives")?, needs: r.get("needs")?, effort: r.get("effort")?,
            evidence: r.get("evidence")?, location: r.get("location")?, stage: r.get("stage")?,
        },
        choice: r.get("choice")?, choice_reason: r.get("choice_reason")?, created_by: r.get("created_by")?,
        created_at: r.get("created_at")?, updated_at: r.get("updated_at")?,
    })
}

fn words(s: &str) -> BTreeSet<String> {
    s.split(',').map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect()
}

impl Block {
    /// Does it give `need`? Same comparison as the kits.
    pub fn offers(&self, need: &str) -> bool {
        words(&self.data.gives).contains(&need.trim().to_lowercase())
    }
}

fn check(d: &mut BlockData) -> AbResult<()> {
    d.title = one_line(d.title.trim());
    if d.title.is_empty() {
        return Err(invalid!("a block needs a title"));
    }
    if d.stage.is_empty() { d.stage = "idea".into(); }
    if !STAGES.contains(&d.stage.as_str()) {
        return Err(invalid!("unknown stage '{}' (allowed: {})", d.stage, STAGES.join(", ")));
    }
    if d.stage != "idea" && d.evidence.trim().is_empty() {
        return Err(invalid!("stage '{}' needs evidence: a source, a measurement or the test that ran", d.stage));
    }
    for (f, s, max) in [("title", &d.title, MAX_ENTRY), ("what", &d.what, MAX_WHAT), ("gives", &d.gives, MAX_ENTRY), ("needs", &d.needs, MAX_ENTRY),
        ("effort", &d.effort, MAX_ENTRY), ("evidence", &d.evidence, MAX_WHAT), ("location", &d.location, MAX_ENTRY)] {
        check_text(f, s, max)?;
    }
    Ok(())
}

fn same_block(c: &Connection, project: &str, direction: &str, part: &str, title: &str) -> AbResult<Option<String>> {
    Ok(c.query_row("SELECT id FROM blocks WHERE project_id=? AND direction=? AND part=? AND title=? COLLATE NOCASE", [project, direction, part, title], |r| r.get(0)).optional()?)
}

fn insert_block(c: &Connection, actor: &Actor, project: &str, direction: &str, part: &str, d: &BlockData) -> AbResult<String> {
    let live: usize = c.query_row("SELECT count(*) FROM blocks WHERE project_id=? AND direction=? AND part=? AND choice!='out'", [project, direction, part], |r| r.get(0))?;
    if live >= MAX_OPTIONS && !actor.is_user() {
        return Err(conflict!("{part} already has {live} options. Improve one of them, or open another part"));
    }
    let (id, ts) = (new_id(IdKind::Block), now());
    c.execute(
        "INSERT INTO blocks (id,project_id,direction,part,title,what,gives,needs,effort,evidence,location,stage,created_by,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![id, project, direction, part, d.title, d.what, d.gives, d.needs, d.effort, d.evidence, d.location, d.stage, actor.label(), ts, ts])?;
    log_event(c, &actor.label(), Some(project), None, None, "block.added", &format!("{part}: {}", d.title), json!({"block_id": id, "direction": direction}))?;
    Ok(id)
}

fn write_block(c: &Connection, actor: &Actor, project: &str, id: &str, d: &BlockData) -> AbResult<()> {
    c.execute("UPDATE blocks SET title=?,what=?,gives=?,needs=?,effort=?,evidence=?,location=?,stage=?,updated_at=? WHERE id=?",
        params![d.title, d.what, d.gives, d.needs, d.effort, d.evidence, d.location, d.stage, now(), id])?;
    log_event(c, &actor.label(), Some(project), None, None, "block.updated", &d.title, json!({"block_id": id, "stage": d.stage}))
}

impl Board {
    pub fn get_block(&self, id: &str) -> AbResult<Block> {
        check_id(IdKind::Block, id)?;
        self.conn.query_row("SELECT * FROM blocks WHERE id=?", [id], row_block).optional()?
            .ok_or_else(|| AbError::NotFound(format!("block {id}")))
    }

    /// Blocks grouped by direction and part, in the order the parts were found.
    pub fn list_blocks(&self, project: &str) -> AbResult<Vec<Block>> {
        self.get_project(project)?;
        let mut st = self.conn.prepare(
            // rowid is the order they were added in; several blocks of one report share a timestamp
            "SELECT b.* FROM blocks b WHERE project_id=?1 ORDER BY
             (SELECT min(rowid) FROM blocks d WHERE d.project_id=?1 AND d.direction=b.direction),
             (SELECT min(rowid) FROM blocks p WHERE p.project_id=?1 AND p.direction=b.direction AND p.part=b.part),
             choice='out', b.rowid")?;
        let v = st.query_map([project], row_block)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn add_block(&self, actor: &Actor, project: &str, draft: BlockDraft) -> AbResult<Block> {
        self.get_project(project)?;
        let (direction, part, d) = draft.split()?;
        let id = with_tx(&self.conn, |c| {
            if let Some(same) = same_block(c, project, &direction, &part, &d.title)? {
                return Err(conflict!("'{}' is already an option for {part} ({same}); update it instead", d.title));
            }
            insert_block(c, actor, project, &direction, &part, &d)
        })?;
        self.get_block(&id)
    }

    /// Blocks of a worker report, inside the transaction that stores it. A later report of the same
    /// work refines a block instead of adding it twice. A full part is noted, it does not reject the report.
    pub(crate) fn blocks_from_report_in_tx(&self, actor: &Actor, project: &str, task: &str, drafts: &[BlockDraft]) -> AbResult<()> {
        for draft in drafts {
            let (direction, part, mut d) = draft.clone().split()?;
            let result = match same_block(&self.conn, project, &direction, &part, &d.title)? {
                Some(id) => {
                    // what the later report leaves out stays as it was
                    let old = self.get_block(&id)?.data;
                    for (new, old) in [(&mut d.what, old.what), (&mut d.gives, old.gives), (&mut d.needs, old.needs), (&mut d.effort, old.effort), (&mut d.evidence, old.evidence), (&mut d.location, old.location)] {
                        if new.trim().is_empty() { *new = old; }
                    }
                    if draft.stage.is_empty() { d.stage = old.stage; }
                    write_block(&self.conn, actor, project, &id, &d)
                }
                None => insert_block(&self.conn, actor, project, &direction, &part, &d).map(|_| ()),
            };
            match result {
                Err(AbError::Conflict(why)) => log_event(&self.conn, &actor.label(), Some(project), Some(task), None, "block.skipped", &format!("{}: {why}", d.title), json!({}))?,
                other => other?,
            }
        }
        Ok(())
    }

    pub fn update_block(&self, actor: &Actor, id: &str, mut d: BlockData) -> AbResult<Block> {
        let old = self.get_block(id)?;
        check(&mut d)?;
        with_tx(&self.conn, |c| {
            if same_block(c, &old.project_id, &old.direction, &old.part, &d.title)?.is_some_and(|x| x != id) {
                return Err(conflict!("another option for {} is already called '{}'", old.part, d.title));
            }
            write_block(c, actor, &old.project_id, id, &d)
        })?;
        self.get_block(id)
    }

    /// Picking is the owner's choice. Several picks per part are fine: sensors can be combined.
    pub fn choose_block(&self, actor: &Actor, id: &str, choice: &str, reason: &str, quote: &str) -> AbResult<Block> {
        let b = self.get_block(id)?;
        if !matches!(choice, "" | "picked" | "out") {
            return Err(invalid!("unknown choice '{choice}'"));
        }
        require_quote(actor, quote, "choosing a block")?;
        check_text("reason", reason, MAX_ENTRY)?;
        check_text("quote", quote, MAX_QUOTE)?;
        with_tx(&self.conn, |c| {
            c.execute("UPDATE blocks SET choice=?, choice_reason=?, updated_at=? WHERE id=?", params![choice, reason.trim(), now(), id])?;
            log_event(c, &actor.label(), Some(&b.project_id), None, None, "block.chosen", &format!("{}: {}", b.data.title, if choice.is_empty() { "undecided" } else { choice }), json!({"block_id": id, "choice": choice, "reason": reason, "quote": quote}))
        })?;
        self.get_block(id)
    }

    /// Put the picked blocks together and say what does not connect yet.
    pub fn block_kits(&self, project: &str) -> AbResult<Vec<Kit>> {
        let mut kits: Vec<Kit> = vec![];
        let all = self.list_blocks(project)?;
        for b in &all {
            if kits.last().is_none_or(|k| k.direction != b.direction) {
                kits.push(Kit { direction: b.direction.clone(), picked: vec![], missing: vec![], open_parts: vec![] });
            }
            let k = kits.last_mut().expect("just pushed");
            if b.choice == "picked" {
                k.picked.push(b.clone());
            } else if b.choice.is_empty() && !k.open_parts.contains(&b.part) && !all.iter().any(|x| x.direction == b.direction && x.part == b.part && x.choice == "picked") {
                k.open_parts.push(b.part.clone());
            }
        }
        for k in &mut kits {
            let given: BTreeSet<String> = k.picked.iter().flat_map(|b| words(&b.data.gives)).collect();
            k.missing = k.picked.iter().flat_map(|b| words(&b.data.needs).into_iter().filter(|n| !given.contains(n)).map(|n| (b.data.title.clone(), n)).collect::<Vec<_>>()).collect();
        }
        Ok(kits)
    }

    /// Lines for the compass brief: the working rule for open-ended tasks and what the owner picked.
    pub(crate) fn blocks_brief(&self, project: &str, reader: Reader) -> AbResult<String> {
        let record = match reader {
            Reader::Cli => format!("`agentboard --actor agent block add {project} \"<direction>\" \"<part>\" \"<option>\" --what .. --gives .. --needs ..`"),
            Reader::Mcp { write: true } => "record_block".into(),
            Reader::Mcp { write: false } => "a list in your answer (this connection is read-only)".into(),
            Reader::Orchestrator => "board_block_add".into(),
            Reader::Worker => "`blocks` in agentboard_report".into(),
        };
        let mut s = format!("\n## Open-ended work\nAn example the owner names is a direction, not an order for exactly that. When asked to just move things forward: split the direction into parts, collect 2-4 real options per part (also unexpected ones, also combinations) and record each as a block with {record}. Go wide and cheap first. Go deep only on picked blocks or where the card asks for it. A built block runs on its own, says what it gives and needs, and can be swapped. Stop and report when the parts are covered; do not turn one option into a finished product.\n");
        for k in self.block_kits(project)?.iter().take(4) {
            let picked = k.picked.iter().map(|b| format!("{}: {}", b.part, b.data.title)).collect::<Vec<_>>().join("; ");
            let open = if k.open_parts.is_empty() { String::new() } else { format!(" | no pick yet: {}", k.open_parts.join(", ")) };
            s.push_str(&clip(&format!("- {}: {}{open}", k.direction, if picked.is_empty() { "nothing picked".into() } else { format!("picked {picked}") }), 280));
            s.push('\n');
        }
        Ok(s)
    }
}
