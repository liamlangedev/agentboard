//! Blocks: what an open-ended task delivers instead of one finished, literal solution.
//!
//! The owner names a direction ("a wristband"). Agents split it into parts (signal, feedback, processing,
//! form) and collect several options per part. The owner picks and combines. What a block gives and needs
//! is plain text in comma-separated words, so a missing connection is found without a model.

use crate::board::{check_text, log_event, Board};
use crate::compass::{require_quote, MAX_ENTRY, MAX_QUOTE};
use crate::db::with_tx;
use crate::error::{AbError, AbResult};
use crate::ids::{check_id, new_id, IdKind};
use crate::model::Actor;
use crate::util::{clip, now, one_line};
use crate::{conflict, invalid};
use rusqlite::{params, OptionalExtension, Row};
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
            "SELECT b.* FROM blocks b WHERE project_id=?1 ORDER BY
             (SELECT min(created_at) FROM blocks d WHERE d.project_id=?1 AND d.direction=b.direction), direction,
             (SELECT min(created_at) FROM blocks p WHERE p.project_id=?1 AND p.direction=b.direction AND p.part=b.part), part,
             choice='out', created_at, id")?;
        let v = st.query_map([project], row_block)?.collect::<Result<Vec<_>, _>>()?;
        Ok(v)
    }

    pub fn add_block(&self, actor: &Actor, project: &str, direction: &str, part: &str, mut d: BlockData) -> AbResult<Block> {
        self.get_project(project)?;
        let (direction, part) = (one_line(direction.trim()), one_line(part.trim()));
        if direction.is_empty() || part.is_empty() {
            return Err(invalid!("a block needs a direction (what the owner wants) and a part (the place it fits in)"));
        }
        check_text("direction", &direction, MAX_ENTRY)?;
        check_text("part", &part, MAX_ENTRY)?;
        check(&mut d)?;
        let (id, ts) = (new_id(IdKind::Block), now());
        with_tx(&self.conn, |c| {
            let (live, same): (usize, usize) = c.query_row(
                "SELECT COALESCE(sum(choice!='out'),0), COALESCE(sum(title=?4 COLLATE NOCASE),0) FROM blocks WHERE project_id=?1 AND direction=?2 AND part=?3",
                params![project, direction, part, d.title], |r| Ok((r.get(0)?, r.get(1)?)))?;
            if same > 0 {
                return Err(conflict!("'{}' is already an option for {part}", d.title));
            }
            if live >= MAX_OPTIONS && !actor.is_user() {
                return Err(conflict!("{part} already has {live} options. Improve one of them, or open another part"));
            }
            c.execute(
                "INSERT INTO blocks (id,project_id,direction,part,title,what,gives,needs,effort,evidence,location,stage,created_by,created_at,updated_at) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![id, project, direction, part, d.title, d.what, d.gives, d.needs, d.effort, d.evidence, d.location, d.stage, actor.label(), ts, ts])?;
            log_event(c, &actor.label(), Some(project), None, None, "block.added", &format!("{part}: {}", d.title), json!({"block_id": id, "direction": direction}))
        })?;
        self.get_block(&id)
    }

    pub fn update_block(&self, actor: &Actor, id: &str, mut d: BlockData) -> AbResult<Block> {
        let old = self.get_block(id)?;
        check(&mut d)?;
        with_tx(&self.conn, |c| {
            c.execute("UPDATE blocks SET title=?,what=?,gives=?,needs=?,effort=?,evidence=?,location=?,stage=?,updated_at=? WHERE id=?",
                params![d.title, d.what, d.gives, d.needs, d.effort, d.evidence, d.location, d.stage, now(), id])?;
            log_event(c, &actor.label(), Some(&old.project_id), None, None, "block.updated", &d.title, json!({"block_id": id, "stage": d.stage}))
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
    pub(crate) fn blocks_brief(&self, project: &str) -> AbResult<String> {
        let mut s = String::from("\n## Open-ended work\nAn example the owner names is a direction, not an order for exactly that. When asked to just move things forward: split the direction into parts, collect 2-4 real options per part (also unexpected ones, also combinations) and record each as a block. Go wide and cheap first. Go deep only on picked blocks or a card. A built block runs on its own, says what it gives and needs, and can be swapped. Stop and report when the parts are covered; do not turn one option into a finished product.\n");
        for k in self.block_kits(project)?.iter().take(4) {
            let picked = k.picked.iter().map(|b| format!("{}: {}", b.part, b.data.title)).collect::<Vec<_>>().join("; ");
            let open = if k.open_parts.is_empty() { String::new() } else { format!(" | no pick yet: {}", k.open_parts.join(", ")) };
            s.push_str(&clip(&format!("- {}: {}{open}", k.direction, if picked.is_empty() { "nothing picked".into() } else { format!("picked {picked}") }), 280));
            s.push('\n');
        }
        Ok(s)
    }
}
