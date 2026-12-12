//! Messages from the orchestrator to a running worker.
//!
//! The board keeps the record (`run_messages`). The host makes a message visible to the run as a
//! small read-only file below the run's `input/messages/` directory; the AgentBoard extension of the
//! worker (omp) polls that directory and hands each message to omp (steered into the running turn, or for the next turn when idle), labelled
//! as coming from the orchestrator, and writes a receipt into the run's `events.jsonl`. The host never
//! types into the terminal and never resends: a message without a receipt stays `queued` while the run
//! lives and reads `delivery unknown` once it has ended.

use crate::board::{log_event, Board};
use crate::db::with_tx;
use crate::error::{AbError, AbResult};
use crate::ids::{check_id, new_id, IdKind};
use crate::model::*;
use crate::util::{now, write_atomic};
use crate::{conflict, invalid};
use rusqlite::{params, OptionalExtension, Row};
use serde_json::json;

/// File transport limit (the extension reads each message file whole).
pub const MAX_MESSAGE_BYTES: usize = 128 * 1024;

pub const STATE_QUEUED: &str = "queued";
pub const STATE_DELIVERED: &str = "delivered";
pub const STATE_UNKNOWN: &str = "delivery unknown";

fn row_message(r: &Row) -> rusqlite::Result<RunMessage> {
    Ok(RunMessage {
        id: r.get("id")?,
        run_id: r.get("run_id")?,
        project_id: r.get("project_id")?,
        seq: r.get("seq")?,
        sender: r.get("sender")?,
        text: r.get("text")?,
        created_at: r.get("created_at")?,
        delivered_at: r.get("delivered_at")?,
        acknowledged_at: r.get("acknowledged_at")?,
        state: String::new(),
    })
}

impl Board {
    /// Where the host places the message files of a run (read-only inside the cage).
    pub fn message_dir(&self, run_id: &str) -> std::path::PathBuf {
        self.cfg.run_dir(run_id).join("input/messages")
    }

    /// Queue a message for a running omp worker. Not a confirmation of anything: the text reaches the
    /// worker as data, labelled with its sender.
    pub fn send_run_message(&self, actor: &Actor, run_id: &str, text: &str) -> AbResult<RunMessage> {
        let run = self.get_run(run_id)?;
        if run.harness != Harness::Omp {
            return Err(invalid!("messages are delivered by the omp extension; run {run_id} is a {} run", run.harness.label()));
        }
        if !matches!(run.status, RunStatus::Starting | RunStatus::Running | RunStatus::WaitingForUser) {
            return Err(conflict!("run {run_id} is {}; a message can only be queued for a live run", run.status));
        }
        if text.trim().is_empty() {
            return Err(invalid!("the message is empty"));
        }
        if text.len() > MAX_MESSAGE_BYTES {
            return Err(invalid!("the message is {} bytes; the file transport takes at most {MAX_MESSAGE_BYTES}", text.len()));
        }
        if text.contains('\0') {
            return Err(invalid!("the message contains NUL characters"));
        }
        let id = new_id(IdKind::Message);
        let sender = actor.kind.clone();
        let created = now();
        with_tx(&self.conn, |c| {
            // the run may have ended while we prepared
            let status: String = c.query_row("SELECT status FROM runs WHERE id=?", [run_id], |r| r.get(0))?;
            if !matches!(status.as_str(), "starting" | "running" | "waiting_for_user") {
                return Err(conflict!("run {run_id} is {status}; a message can only be queued for a live run"));
            }
            let seq: i64 = c.query_row("SELECT COALESCE(MAX(seq),0)+1 FROM run_messages WHERE run_id=?", [run_id], |r| r.get(0))?;
            c.execute(
                "INSERT INTO run_messages (id,run_id,project_id,seq,sender,text,created_at) VALUES (?,?,?,?,?,?,?)",
                params![id, run_id, run.project_id, seq, sender, text, created],
            )?;
            let body = json!({"schema": "agentboard.message.v1", "id": id, "run_id": run_id, "seq": seq, "sender": sender, "created_at": created, "text": text});
            write_atomic(&self.message_dir(run_id).join(format!("{seq:06}-{id}.json")), serde_json::to_string_pretty(&body)?.as_bytes())?;
            log_event(c, &actor.label(), Some(&run.project_id), Some(&run.task_id), Some(run_id), "run.message_queued", &crate::util::clip(text, 200), json!({"message_id": id, "seq": seq}))
        })?;
        self.get_message(&id)
    }

    pub fn get_message(&self, id: &str) -> AbResult<RunMessage> {
        check_id(IdKind::Message, id)?;
        let m = self.conn.query_row("SELECT * FROM run_messages WHERE id=?", [id], row_message).optional()?.ok_or_else(|| AbError::NotFound(format!("message {id}")))?;
        self.with_state(m)
    }

    /// Messages of one run, oldest first, with their derived state.
    pub fn list_run_messages(&self, run_id: &str) -> AbResult<Vec<RunMessage>> {
        let mut st = self.conn.prepare("SELECT * FROM run_messages WHERE run_id=? ORDER BY seq")?;
        let v = st.query_map([run_id], row_message)?.collect::<Result<Vec<_>, _>>()?;
        v.into_iter().map(|m| self.with_state(m)).collect()
    }

    /// `queued` until the extension reports a hand-over; `delivered` after; `delivery unknown` when the
    /// run is over and no receipt ever came. Never inferred from silence while the run lives.
    fn with_state(&self, mut m: RunMessage) -> AbResult<RunMessage> {
        m.state = if m.delivered_at.is_some() {
            STATE_DELIVERED
        } else if self.get_run(&m.run_id).map(|r| r.status.is_active()).unwrap_or(false) {
            STATE_QUEUED
        } else {
            STATE_UNKNOWN
        }
        .into();
        Ok(m)
    }
}
