//! The combined preview of several starts at once. Informational: what the owner reads in the GUI dialog
//! and on the terminal before the runs start. Nothing here authorizes anything.
use crate::{AbResult, Board};

/// Lines for the owner and the notes about overlap between the selected tasks.
#[derive(Clone, Debug)]
pub struct BatchPreview {
    pub lines: Vec<String>,
    /// At least one of the starts asks to run without the cage. A combined start refuses those: start them alone.
    pub any_uncaged: bool,
}

impl Board {
    /// Preview the combined start of the given items (one line per run, deduplicated warnings, overlaps).
    pub fn batch_preview(&self, items: &[crate::runs::BatchItem]) -> AbResult<BatchPreview> {
        let mut starts = vec![];
        for it in items {
            starts.push(self.start_preview(&it.task_id, &it.opts)?);
        }
        let clip = |s: String| crate::util::clip(s.trim(), 160);
        let mut lines = vec![format!("Start runs: {} runs", items.len())];
        let mut any_uncaged = false;
        for (n, (it, st)) in items.iter().zip(&starts).enumerate() {
            any_uncaged |= !st.caged;
            let swap = |s: &str| s.replace("r-0000000000", "<new run>");
            let agent = match st.binary.as_ref() {
                Some(b) if !b.version.is_empty() => format!("{} {}, sha256 {}", st.harness.as_str(), b.version, b.sha256.chars().take(16).collect::<String>()),
                _ => st.harness.as_str().to_string(),
            };
            lines.push(clip(swap(&format!(
                "Run {}: {} ({}) | {} | model {} | {} | base {} {} | {}",
                n + 1, st.task_title, it.task_id, agent, st.model.clone().unwrap_or_default(), if st.caged { "caged" } else { "UNCAGED" },
                st.base_ref.clone().unwrap_or_default(), st.base_commit.clone().unwrap_or_default().chars().take(10).collect::<String>(), st.workdir
            ))));
        }
        // deduplicated and sorted: the order of warnings inside one start preview is not stable between calls
        let warnings: std::collections::BTreeSet<&String> = starts.iter().flat_map(|st| st.warnings.iter()).collect();
        for w in warnings {
            lines.push(clip(format!("Warning: {w}")));
        }
        for n in self.batch_notes(items) {
            lines.push(clip(format!("Overlap: {n}")));
        }
        Ok(BatchPreview { lines, any_uncaged })
    }

    /// Lines about same-file overlap for a combined start: tasks that share a checkout or folder, and the
    /// existing same-file findings of their earlier runs. Informational only.
    fn batch_notes(&self, items: &[crate::runs::BatchItem]) -> Vec<String> {
        let tasks: Vec<crate::model::Task> = items.iter().filter_map(|i| self.get_task(&i.task_id).ok()).collect();
        let mut notes = vec![];
        for (i, a) in tasks.iter().enumerate() {
            for b in &tasks[i + 1..] {
                match (&a.repository_id, &b.repository_id) {
                    (Some(x), Some(y)) if x == y => notes.push(format!("{} and {} both work in repository {x}, each in its own worktree: the board can compare their files only once they have changes, so they may touch the same files", a.id, b.id)),
                    (None, None) if a.workdir.is_some() && a.workdir == b.workdir => notes.push(format!("{} and {} both work DIRECTLY in the same folder {} (no worktree isolation): they will overwrite each other", a.id, b.id, a.workdir.clone().unwrap_or_default())),
                    _ => {}
                }
            }
        }
        let mut projects: Vec<String> = tasks.iter().map(|t| t.project_id.clone()).collect();
        projects.sort();
        projects.dedup();
        let ids: std::collections::HashSet<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
        for p in projects {
            for o in crate::review::overlaps(self, &p).unwrap_or_default() {
                if ids.contains(o.task_a.as_str()) || ids.contains(o.task_b.as_str()) {
                    notes.push(format!("{} and {} both changed: {} ({})", o.task_a, o.task_b, o.files.iter().take(4).cloned().collect::<Vec<_>>().join(", "), o.note));
                }
            }
        }
        notes
    }
}

