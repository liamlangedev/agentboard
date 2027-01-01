//! Dropped tasks: cards the owner decided not to pursue. Stored in a side table, so the task keeps its
//! status and a restore puts it back exactly where it was. Live listings leave dropped tasks out.

use crate::board::{check_text, log_event, Board};
use crate::compass::{require_quote, MAX_QUOTE};
use crate::db::with_tx;
use crate::error::AbResult;
use crate::model::{Actor, DroppedInfo, Task, TaskStatus};
use crate::util::{clip, now, one_line};
use crate::{conflict, invalid};
use rusqlite::{params, OptionalExtension};
use serde_json::json;

const MAX_REASON: usize = 300;
/// How many dropped cards the agents' board text names.
pub const BRIEF_LIMIT: usize = 15;

impl Task {
    /// Why this task cannot be worked on, or moved, when it is dropped.
    pub fn require_live(&self) -> AbResult<()> {
        match &self.dropped {
            None => Ok(()),
            Some(d) => Err(conflict!(
                "task {} was dropped ({}). Restore it first: `agentboard task restore {}`",
                self.id, one_line(&d.reason), self.id
            )),
        }
    }
}

impl Board {
    pub(crate) fn dropped_info(&self, id: &str) -> AbResult<Option<DroppedInfo>> {
        Ok(self.conn.query_row(
            "SELECT reason, quote, dropped_by, dropped_at FROM dropped_tasks WHERE task_id=?", [id],
            |r| Ok(DroppedInfo { reason: r.get(0)?, quote: r.get(1)?, dropped_by: r.get(2)?, dropped_at: r.get(3)? }),
        ).optional()?)
    }

    /// Mark a task as dropped. The owner can always; anyone else needs the owner's words.
    pub fn drop_task(&self, actor: &Actor, id: &str, reason: &str, quote: &str) -> AbResult<Task> {
        let t = self.get_task(id)?;
        if t.dropped.is_some() {
            return Err(conflict!("task {id} is already dropped"));
        }
        let reason = one_line(reason.trim());
        if reason.is_empty() {
            return Err(invalid!("dropping a task needs a reason (--reason \"why is it not pursued?\")"));
        }
        check_text("reason", &reason, MAX_REASON)?;
        check_text("quote", quote, MAX_QUOTE)?;
        require_quote(actor, quote, &format!("dropping task {id}"))?;
        if t.status == TaskStatus::Done {
            return Err(conflict!("task {id} is done; finished work is not dropped"));
        }
        if let Some(r) = self.active_run_for_task(id)? {
            return Err(conflict!("run {} is still {} on task {id}; stop it before dropping the task", r.id, r.status));
        }
        with_tx(&self.conn, |c| {
            c.execute("INSERT INTO dropped_tasks(task_id,reason,quote,dropped_by,dropped_at) VALUES(?,?,?,?,?)",
                params![id, reason, quote.trim(), actor.label(), now()])?;
            c.execute("UPDATE tasks SET version=version+1, updated_at=? WHERE id=?", params![now(), id])?;
            log_event(c, &actor.label(), Some(&t.project_id), Some(id), None, "task.dropped", &reason, json!({"reason": reason, "quote": quote.trim(), "status": t.status.as_str()}))
        })?;
        self.get_task(id)
    }

    /// Bring a dropped task back, in the status it had.
    pub fn restore_task(&self, actor: &Actor, id: &str, quote: &str) -> AbResult<Task> {
        let t = self.get_task(id)?;
        if t.dropped.is_none() {
            return Err(conflict!("task {id} is not dropped"));
        }
        check_text("quote", quote, MAX_QUOTE)?;
        require_quote(actor, quote, &format!("restoring task {id}"))?;
        with_tx(&self.conn, |c| {
            c.execute("DELETE FROM dropped_tasks WHERE task_id=?", [id])?;
            c.execute("UPDATE tasks SET version=version+1, updated_at=? WHERE id=?", params![now(), id])?;
            log_event(c, &actor.label(), Some(&t.project_id), Some(id), None, "task.restored", &t.title, json!({"quote": quote.trim(), "status": t.status.as_str()}))
        })?;
        self.get_task(id)
    }

    /// Dropped tasks of a project, newest drop first, with their reason in `dropped`.
    pub fn dropped_tasks(&self, project_id: &str) -> AbResult<Vec<Task>> {
        self.get_project(project_id)?;
        let mut st = self.conn.prepare(
            "SELECT t.id FROM tasks t JOIN dropped_tasks d ON d.task_id=t.id WHERE t.project_id=? ORDER BY d.dropped_at DESC, t.id")?;
        let ids = st.query_map([project_id], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
        ids.iter().map(|i| self.get_task(i)).collect()
    }

    /// Live and dropped tasks in queue order (export keeps everything).
    pub fn list_all_tasks(&self, project_id: &str) -> AbResult<Vec<Task>> {
        let mut v = self.list_tasks(project_id, None)?;
        v.extend(self.dropped_tasks(project_id)?);
        v.sort_by(|a, b| (a.position, &a.created_at).cmp(&(b.position, &b.created_at)));
        Ok(v)
    }

    /// A dependency that was dropped does not block: it is shown as a warning and the owner decides.
    pub(crate) fn dropped_dependency_warnings(&self, t: &Task) -> AbResult<Vec<String>> {
        let mut out = vec![];
        for d in &t.dependencies {
            if self.dropped_info(d)?.is_some() {
                out.push(format!("dependency {d} was dropped (it does not block this task; remove the dependency if it no longer applies)"));
            }
        }
        Ok(out)
    }

    /// Short list for agents: what the owner dropped, so it is not proposed again.
    pub(crate) fn dropped_lines(&self, project_id: &str, s: &mut String, budget: usize) -> AbResult<()> {
        let list = self.dropped_tasks(project_id)?;
        if list.is_empty() { return Ok(()); }
        s.push_str("\n## Dropped (do not propose again)\n");
        for t in list.iter().take(BRIEF_LIMIT) {
            let why = t.dropped.as_ref().map(|d| one_line(&d.reason)).unwrap_or_default();
            let line = format!("- {} [{}]: {}\n", clip(&one_line(&t.title), 100), t.id, clip(&why, 160));
            if s.len() + line.len() > budget { break; }
            s.push_str(&line);
        }
        if list.len() > BRIEF_LIMIT {
            s.push_str(&format!("- {} older dropped cards: `agentboard task list {project_id} --dropped`\n", list.len() - BRIEF_LIMIT));
        }
        Ok(())
    }
}
