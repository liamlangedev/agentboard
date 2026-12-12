//! Review binding: which run, which final report and which exact state of the work a review (and an
//! approval) refers to.
//!
//! - The *selected final* is the latest valid final report of the latest run by default (plus a final
//!   the owner submitted after that run started). The owner may pick another valid final of the task.
//!   A final of an earlier run never satisfies review of a later run by itself.
//! - The *candidate* is captured live from the work folder of the selected final's run. A review is
//!   *bound* when that run has a candidate sealed at its end; history older than this feature has none
//!   and reads as *unbound* (it can still be approved, with an explicit marker in the history).
//! - The evidence-issue list is computed for the selected final.

use crate::board::Board;
use crate::candidate::{self, Candidate, Capture};
use crate::error::{AbError, AbResult};
use crate::model::*;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct FinalChoice {
    pub report_id: String,
    pub run_id: Option<String>,
    pub source: String,
    pub received_at: String,
    /// The default selection.
    pub default: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReviewBinding {
    pub task_id: String,
    pub final_id: Option<String>,
    pub run_id: Option<String>,
    /// The owner picked this final (it may differ from the default).
    pub explicit: bool,
    pub finals: Vec<FinalChoice>,
    /// Live capture of the work of the selected final's run (provisional while that run lives).
    pub candidate: Option<Capture>,
    pub candidate_provisional: bool,
    /// The candidate sealed when the run ended, if the run has one.
    pub sealed: Option<Candidate>,
    pub bound: bool,
    /// Why the review is unbound, when it is.
    pub unbound_reason: Option<String>,
    /// Evidence issues of the selected final plus the candidate checks.
    pub issues: Vec<String>,
}

/// What a review looked at, as plain data: the selected final, the candidate digest and the issue list.
/// An approval that was prepared against one stamp is refused ("review is stale") when the live review
/// produces another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReviewStamp {
    pub final_id: Option<String>,
    pub candidate_digest: Option<String>,
    pub issues: Vec<String>,
}

impl ReviewBinding {
    pub fn stamp(&self) -> ReviewStamp {
        ReviewStamp { final_id: self.final_id.clone(), candidate_digest: self.candidate_digest().map(str::to_string), issues: self.issues.clone() }
    }

    pub fn candidate_digest(&self) -> Option<&str> {
        self.candidate.as_ref().map(|c| c.digest.as_str())
    }
}

fn is_valid_final(r: &Report) -> bool {
    r.valid && r.body.as_ref().is_some_and(|b| b.report_type == ReportType::Final)
}

impl Board {
    /// All valid final reports of a task, oldest first.
    pub fn finals_of(&self, task_id: &str) -> AbResult<Vec<Report>> {
        Ok(self.list_reports(task_id)?.into_iter().filter(is_valid_final).collect())
    }

    /// Latest valid final of the latest run; a final the owner submitted after the latest run
    /// started also counts. Without any run: the latest valid final.
    pub fn default_final(&self, task_id: &str) -> AbResult<Option<Report>> {
        let finals = self.finals_of(task_id)?;
        let runs = self.list_runs_for_task(task_id)?;
        Ok(match runs.last() {
            Some(latest) => finals.into_iter().rev().find(|f| f.run_id.as_deref() == Some(latest.id.as_str()) || (f.run_id.is_none() && f.received_at >= latest.created_at)),
            None => finals.into_iter().next_back(),
        })
    }

    /// The final a review refers to: the requested one (must be a valid final of this task) or the default.
    pub fn selected_final(&self, task_id: &str, requested: Option<&str>) -> AbResult<Option<Report>> {
        match requested {
            None => self.default_final(task_id),
            Some(id) => {
                let r = self.get_report(id)?;
                if r.task_id != task_id || !is_valid_final(&r) {
                    return Err(AbError::Invalid(format!("{id} is not a valid final report of task {task_id}")));
                }
                Ok(Some(r))
            }
        }
    }

    /// Evidence issues for a chosen final (`None` = default selection). Cheap: no work folder is read.
    pub fn evidence_issues_for(&self, t: &Task, requested: Option<&str>) -> AbResult<Vec<String>> {
        let mut issues = vec![];
        let reports = self.list_reports(&t.id)?;
        let invalid = reports.iter().filter(|r| !r.valid).count();
        if invalid > 0 {
            issues.push(format!("{invalid} rejected/invalid report(s)"));
        }
        let runs = self.list_runs_for_task(&t.id)?;
        for r in &runs {
            if !r.status.is_active() && !reports.iter().any(|rep| is_valid_final(rep) && rep.run_id.as_deref() == Some(&r.id)) {
                issues.push(format!("run {} ended ({}) without a final report", r.id, r.status));
            }
            if r.status.is_active() {
                issues.push(format!("run {} is still {}", r.id, r.status));
            }
            if !r.caged {
                issues.push(format!("run {} ran WITHOUT cage", r.id));
            }
        }
        let default = self.default_final(&t.id)?;
        let selected = self.selected_final(&t.id, requested)?;
        match &selected {
            None => {
                if self.finals_of(&t.id)?.is_empty() {
                    issues.push("no final report".into());
                } else if let Some(latest) = runs.last() {
                    issues.push(format!("no final report from the latest run {} (final reports of earlier runs do not count for it)", latest.id));
                } else {
                    issues.push("no final report".into());
                }
            }
            Some(f) => {
                if requested.is_some() && default.as_ref().map(|d| d.id.as_str()) != Some(f.id.as_str()) {
                    issues.push(format!(
                        "selected final {} {} is not the default (latest run{})",
                        f.id,
                        f.run_id.as_deref().map(|r| format!("of run {r}")).unwrap_or_else(|| "written by the user".into()),
                        default.as_ref().map(|d| format!(": final {}", d.id)).unwrap_or_else(|| ", which has no final".into())
                    ));
                }
                let b = f.body.as_ref().unwrap();
                if b.tests.is_empty() {
                    issues.push("selected final report lists no tests/checks".into());
                }
                for test in &b.tests {
                    match test.result {
                        TestResult::Passed => {}
                        other => issues.push(format!("test {}: {}", other, crate::util::clip(&test.command_or_description, 120))),
                    }
                }
                if !b.decisions_needed.is_empty() {
                    issues.push(format!("{} decision(s) requested in final report", b.decisions_needed.len()));
                }
                if !b.open_items.is_empty() {
                    issues.push(format!("{} open item(s) in final report", b.open_items.len()));
                }
            }
        }
        let open_dec = self.list_decisions(&t.project_id, Some(DecisionStatus::Open))?.into_iter().filter(|d| d.task_id.as_deref() == Some(&t.id)).count();
        if open_dec > 0 {
            issues.push(format!("{open_dec} open decision(s) linked to this task"));
        }
        if !t.required_evidence.trim().is_empty() && selected.is_none() {
            issues.push("required evidence defined but nothing reported".into());
        }
        Ok(issues)
    }

    /// The full binding of a review: selection, live candidate, sealed candidate, issues. Reads the
    /// work folder of the selected final's run (not stored; see `capture_run_candidate` for that).
    pub fn review_binding(&self, t: &Task, requested: Option<&str>) -> AbResult<ReviewBinding> {
        let default = self.default_final(&t.id)?;
        let selected = self.selected_final(&t.id, requested)?;
        let finals = self
            .finals_of(&t.id)?
            .into_iter()
            .map(|f| FinalChoice { default: default.as_ref().map(|d| d.id == f.id).unwrap_or(false), report_id: f.id, run_id: f.run_id, source: f.source, received_at: f.received_at })
            .collect();
        let mut issues = self.evidence_issues_for(t, requested)?;
        let run_id = selected.as_ref().and_then(|f| f.run_id.clone());
        let mut candidate = None;
        let mut provisional = false;
        let mut sealed = None;
        let mut unbound = None;
        match (&selected, &run_id) {
            (None, _) => unbound = Some("no final report is selected".to_string()),
            (Some(_), None) => unbound = Some("the selected final was written by the user, not by a run: there is no work state to bind to".to_string()),
            (Some(_), Some(rid)) => {
                let run = self.get_run(rid)?;
                provisional = run.status.is_active();
                match candidate::capture_dir(&candidate::run_root(&run), &candidate::Limits::default()) {
                    Ok(c) => candidate = Some(c),
                    Err(e) => unbound = Some(format!("the work of run {rid} cannot be read: {e}")),
                }
                sealed = self.sealed_candidate(rid)?;
                if unbound.is_none() && sealed.is_none() {
                    unbound = Some(format!("run {rid} has no candidate sealed at its end (it ended before candidates existed, or its end was never observed)"));
                }
            }
        }
        if let Some(c) = &candidate {
            for r in &c.rejected {
                issues.push(format!("unsafe path left unread in the work: {r}"));
            }
            if c.truncated {
                issues.push("the work has more files than the candidate limit; the capture is incomplete".into());
            }
            if let Some(s) = &sealed {
                if s.capture.digest != c.digest {
                    issues.push(format!("the work changed after run {} ended (sealed candidate {} differs from the work now)", s.run_id, &s.capture.digest[..12]));
                }
            }
        }
        let bound = unbound.is_none();
        Ok(ReviewBinding {
            task_id: t.id.clone(),
            final_id: selected.as_ref().map(|f| f.id.clone()),
            run_id,
            explicit: requested.is_some(),
            finals,
            candidate,
            candidate_provisional: provisional,
            sealed,
            bound,
            unbound_reason: unbound,
            issues,
        })
    }
}
