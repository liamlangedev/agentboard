//! Plain-text rendering for humans. All untrusted text goes through `one_line`
//! / `sanitize_display` so terminal escape sequences cannot be injected.

use agentboard_core::doctor::Check;
use agentboard_core::model::*;
use agentboard_core::overview::ReportState;
use agentboard_core::runs::StartPreview;
use agentboard_core::review::ReviewInfo;
use agentboard_core::util::{ago, clip, one_line, sanitize_display};
use agentboard_core::Board;

pub fn checks(v: &[Check]) -> String {
    let mut s = String::new();
    for c in v {
        let mark = match c.status {
            "ok" => "ok  ",
            "warn" => "WARN",
            _ => "FAIL",
        };
        s.push_str(&format!("[{mark}] {:<28} {}\n", c.name, one_line(&c.detail)));
    }
    s
}

pub fn projects(b: &Board, ps: &[Project]) -> String {
    if ps.is_empty() {
        return "no projects yet (agentboard project create <name>)\n".into();
    }
    let mut s = String::new();
    for p in ps {
        let tasks = b.list_tasks(&p.id, None).unwrap_or_default();
        let open = b.list_decisions(&p.id, Some(DecisionStatus::Open)).map(|d| d.len()).unwrap_or(0);
        let active = b.list_runs(Some(&p.id), true).map(|r| r.len()).unwrap_or(0);
        s.push_str(&format!("{}  {}  ({} tasks, {} active runs, {} open decisions)\n", p.id, one_line(&p.name), tasks.len(), active, open));
    }
    s
}

pub fn project(p: &Project, repos: &[Repository], folders: &[WorkFolder], decisions: &[Decision]) -> String {
    let mut s = format!("{} [{}] version {}\n", one_line(&p.name), p.id, p.version);
    if !p.description.is_empty() {
        s.push_str(&format!("{}\n", sanitize_display(&p.description)));
    }
    s.push_str(&format!("\nGoal:\n{}\n\nArchitecture:\n{}\n", sanitize_display(&p.goal), sanitize_display(&p.architecture)));
    s.push_str("\nRepositories:\n");
    for r in repos {
        s.push_str(&format!("  {}  {}  {}\n", r.id, r.label, r.path));
    }
    s.push_str("Folders:\n");
    for f in folders {
        s.push_str(&format!("  {}\n", f.path));
    }
    s.push_str(&decisions_block(decisions));
    s
}

/// The marker for something an agent created or changed that you have not opened yet.
pub fn chip(from: Option<String>) -> String {
    from.map(|_| "  [new]".to_string()).unwrap_or_default()
}

fn decisions_block(d: &[Decision]) -> String {
    let mut s = String::from("\nDecisions:\n");
    if d.is_empty() {
        s.push_str("  (none)\n");
    }
    for x in d {
        s.push_str(&format!("  [{}] {} {}{}{}\n", x.status, x.id, one_line(&x.title), if x.outcome.is_empty() { String::new() } else { format!(" -> {}", clip(&one_line(&x.outcome), 120)) }, chip(x.unseen_from())));
    }
    s
}

pub fn decisions(d: &[Decision]) -> String {
    decisions_block(d)
}

pub fn tasks(v: &[Task], total: usize, offset: usize) -> String {
    let mut s = String::new();
    for t in v {
        s.push_str(&format!("{}  {:<12} {:<8} {}{}{}\n", t.id, t.status.as_str(), t.task_type.as_str(), clip(&one_line(&t.title), 70), if t.status == TaskStatus::Blocked { format!("  [blocked: {}]", clip(&one_line(&t.blocked_reason), 50)) } else { String::new() }, chip(t.unseen_from())));
    }
    s.push_str(&format!("({} of {} shown, offset {})\n", v.len(), total, offset));
    s
}

pub fn task_detail(t: &Task, rs: ReportState, runs: &[Run], reports: &[Report], issues: &[String], integration: Option<&str>, decisions: &[Decision]) -> String {
    let mut s = format!("{} [{}]\n", one_line(&t.title), t.id);
    if let Some(f) = t.unseen_from() {
        s.push_str(&format!("[new]  (new from {f}; shown until you open it; created by {})\n", t.created_by));
    } else if !t.created_by.starts_with("user@") && !t.created_by.is_empty() {
        s.push_str(&format!("created by {}\n", t.created_by));
    }
    s.push_str(&format!("type: {}   status: {}   (last status change {}, version {})\n", t.task_type, t.status, ago(&t.status_changed_at), t.version));
    if t.status == TaskStatus::Blocked {
        s.push_str(&format!("blocked: {}\n", one_line(&t.blocked_reason)));
    }
    if !t.dependencies.is_empty() {
        s.push_str(&format!("depends on: {}\n", t.dependencies.join(", ")));
    }
    for (k, v) in [("Description", &t.description), ("Goal", &t.goal), ("Inputs", &t.inputs), ("Constraints", &t.constraints), ("Interface contract", &t.interface_contract), ("Acceptance criteria", &t.acceptance_criteria), ("Required evidence", &t.required_evidence)] {
        if !v.trim().is_empty() {
            s.push_str(&format!("\n{k}:\n{}\n", sanitize_display(v.trim())));
        }
    }
    s.push_str(&format!("\nReport state: {}\n", rs.label()));
    s.push_str("Runs:\n");
    if runs.is_empty() {
        s.push_str("  (none)\n");
    }
    for r in runs {
        s.push_str(&format!("  {} {:<17} {}{} {}\n", r.id, r.status.as_str(), if r.caged { "caged" } else { "UNCAGED" }, r.branch.as_ref().map(|b| format!(" branch {b}")).unwrap_or_default(), if r.status_note.is_empty() { String::new() } else { format!("— {}", one_line(&r.status_note)) }));
    }
    s.push_str(&format!("Reports: {} (use `agentboard report show <id>`)\n", reports.len()));
    for r in reports.iter().rev().take(5) {
        match &r.body {
            Some(b) if r.valid => s.push_str(&format!("  {} {} {}: {}\n", r.id, b.report_type, ago(&r.received_at), clip(&one_line(&b.summary), 100))),
            _ => s.push_str(&format!("  {} REJECTED: {}\n", r.id, clip(&one_line(r.rejection_reason.as_deref().unwrap_or("")), 100))),
        }
    }
    if let Some(i) = integration {
        s.push_str(&format!("\n{i}\n"));
    }
    if !issues.is_empty() {
        s.push_str("\nOpen evidence issues:\n");
        for i in issues {
            s.push_str(&format!("  - {i}\n"));
        }
    }
    if !decisions.is_empty() {
        s.push_str(&decisions_block(decisions));
    }
    s
}

pub fn reports(v: &[Report], full: bool) -> String {
    let mut s = String::new();
    if v.is_empty() {
        return "no reports\n".into();
    }
    for r in v {
        match (&r.body, r.valid) {
            (Some(b), true) => {
                s.push_str(&format!("{} [{}] {} from {}{} — agent statement, not proof\n  {}\n", r.id, b.report_type, ago(&r.received_at), r.source, r.run_id.as_ref().map(|x| format!(" run {x}")).unwrap_or_default(), if full { sanitize_display(&b.summary) } else { clip(&one_line(&b.summary), 140) }));
                let lists = [("changes", &b.changes), ("open items", &b.open_items), ("decisions needed", &b.decisions_needed), ("risks", &b.risks)];
                for (k, l) in lists {
                    if !l.is_empty() {
                        if full {
                            s.push_str(&format!("  {k}:\n"));
                            for x in l {
                                s.push_str(&format!("    - {}\n", one_line(x)));
                            }
                        } else {
                            s.push_str(&format!("  {k}: {}\n", l.len()));
                        }
                    }
                }
                if b.tests.is_empty() {
                    s.push_str("  tests: NONE LISTED\n");
                }
                for t in &b.tests {
                    s.push_str(&format!("  test [{}] {}{}\n", t.result, clip(&one_line(&t.command_or_description), 100), t.evidence_reference.as_ref().map(|e| format!(" (evidence: {})", one_line(e))).unwrap_or_default()));
                }
                if full {
                    s.push_str(&format!("  architecture impact: {}\n", b.architecture_impact));
                    for (n, p) in b.proposals.iter().enumerate() {
                        s.push_str(&format!("  proposal {}: {}\n    observation: {}\n    experiment: {}\n", n + 1, sanitize_display(&p.title), sanitize_display(&p.observation), sanitize_display(&p.proposed_experiment)));
                    }
                } else if !b.proposals.is_empty() {
                    s.push_str(&format!("  proposals: {} (agentboard proposal list --report {})\n", b.proposals.len(), r.id));
                }
            }
            _ => s.push_str(&format!("{} REJECTED ({}): {}\n", r.id, r.source_file.clone().unwrap_or_default(), one_line(r.rejection_reason.as_deref().unwrap_or("")))),
        }
    }
    s
}

pub fn events(v: &[Event]) -> String {
    let mut s = String::new();
    for e in v.iter().rev() {
        s.push_str(&format!("{} {:<14} {:<22} {}\n", e.ts, e.actor, e.kind, clip(&one_line(&e.message), 110)));
    }
    s
}

pub fn preview(p: &StartPreview) -> String {
    let mut s = format!("── start preview: task {} \"{}\" ──\n", p.task_id, clip(&one_line(&p.task_title), 60));
    s.push_str(&format!("agent:      {}\n", p.harness.label()));
    if let Some(b) = &p.binary {
        s.push_str(&format!("program:    {}\n            {}\n", b.path, b.short()));
    }
    s.push_str(&format!("cage:       {}\n", if p.caged { "ACTIVE (bubblewrap)" } else { "NONE — UNCAGED" }));
    s.push_str(&format!("network:    {}\n", if p.plan.network { "yes" } else { "no" }));
    s.push_str(&format!("workspace:  {}\n", p.workdir));
    if let Some(b) = &p.branch {
        s.push_str(&format!("branch:     {}\nbase:       {} = {}\n", b, p.base_ref.clone().unwrap_or_default(), p.base_commit.clone().unwrap_or_default()));
    }
    s.push_str(&format!("model:      {}\n", p.model.clone().unwrap_or_else(|| format!("{} default", p.harness.label()))));
    s.push_str(&format!("git:        {}\n", p.plan.git_metadata));
    s.push_str(&format!("devices:    {}\n", p.plan.devices));
    for (class, nodes) in agentboard_core::devices::listing(&p.plan.device_nodes) {
        s.push_str(&format!("  {class:<7} {}\n", nodes.join(" ")));
    }
    s.push_str(&format!("processes:  {}\n", p.plan.processes));
    if p.caged {
        s.push_str("mounts:\n");
        for m in &p.plan.mounts {
            s.push_str(&format!("  {} {}{}  ({})\n", if m.writable { "rw" } else { "ro" }, m.inside, if m.credential { "  [CREDENTIALS]" } else { "" }, m.why));
        }
    }
    s.push_str("needs your approval: ");
    s.push_str(&p.plan.needs_user_approval.join("; "));
    s.push('\n');
    for w in &p.warnings {
        s.push_str(&format!("warning: {w}\n"));
    }
    for b in &p.blockers {
        s.push_str(&format!("BLOCKED: {b}\n"));
    }
    s.replace("r-0000000000", "r-<assigned at start>")
}

pub fn requests(v: &[StartRequest]) -> String {
    if v.is_empty() {
        return "no start requests\n".into();
    }
    v.iter().map(|r| format!("{}  task {}  {}  by {}  {}\n", r.id, r.task_id, r.status, r.requested_by, ago(&r.requested_at))).collect()
}

pub fn runs(v: &[Run]) -> String {
    if v.is_empty() {
        return "no runs\n".into();
    }
    let mut s = String::new();
    for r in v {
        s.push_str(&format!("{}  task {}  {:<4} {:<17} {:<7} last event: {}{}\n", r.id, r.task_id, r.harness.as_str(), r.status.as_str(), if r.caged { "caged" } else { "UNCAGED" }, r.last_event_at.as_deref().map(ago).unwrap_or_else(|| "none recorded".into()), if r.status_note.is_empty() { String::new() } else { format!("  — {}", clip(&one_line(&r.status_note), 80)) }));
    }
    s
}

pub fn run_detail(r: &Run, session: bool, has_final: bool, n_reports: usize) -> String {
    let mut s = format!("run {} for task {} [{}]\n", r.id, r.task_id, r.status);
    if !r.status_note.is_empty() {
        s.push_str(&format!("note: {}\n", one_line(&r.status_note)));
    }
    s.push_str(&format!("agent: {}   cage: {}   model: {}\n", r.harness.label(), if r.caged { "active" } else { "NONE (uncaged run)" }, r.model.clone().unwrap_or_else(|| format!("{} default", r.harness.label()))));
    s.push_str(&format!("tmux session: {} ({})\n", r.tmux_session, if session { "exists" } else { "not found" }));
    s.push_str(&format!("created {}  started {}  ended {}\n", ago(&r.created_at), r.started_at.as_deref().map(ago).unwrap_or("-".into()), r.ended_at.as_deref().map(ago).unwrap_or("-".into())));
    s.push_str(&format!("last recorded event: {}   explicit activity signal: {}{}\n", r.last_event_at.as_deref().map(ago).unwrap_or_else(|| "none".into()), r.activity, r.activity_at.as_deref().map(|t| format!(" ({})", ago(t))).unwrap_or_default()));
    if let Some(c) = r.exit_code {
        s.push_str(&format!("exit code: {c} (process result only)\n"));
    }
    if let Some(b) = &r.branch {
        s.push_str(&format!("branch {}  base {}\nworktree {}\n", b, r.base_commit.clone().unwrap_or_default(), r.worktree_path.clone().unwrap_or_default()));
    }
    s.push_str(&format!("reports: {} · final report: {}\n", n_reports, if has_final { "received" } else if r.status.is_active() { "pending" } else { "MISSING" }));
    s
}

pub fn review(i: &ReviewInfo) -> String {
    let mut s = format!("review of task {} [{}]\n", i.task_id, i.status);
    if let Some(n) = &i.integration {
        s.push_str(&format!("{n}\n"));
    }
    for r in &i.runs {
        s.push_str(&format!("\nrun {} [{}] {}\n", r.run_id, r.run_status, if r.caged { "caged" } else { "UNCAGED" }));
        if let (Some(b), Some(w)) = (&r.branch, &r.worktree) {
            s.push_str(&format!("  branch {b}\n  worktree {w}{}\n  base {}\n", if r.worktree_exists { "" } else { " (MISSING)" }, r.base_commit.clone().unwrap_or_default()));
        }
        if let Some(c) = &r.changes {
            s.push_str(&format!("  changed files ({}): {}\n", c.files.len(), c.files.iter().take(15).cloned().collect::<Vec<_>>().join(", ")));
            if !c.uncommitted.is_empty() {
                s.push_str(&format!("  uncommitted entries: {}\n", c.uncommitted.len()));
            }
            if !c.commits_ahead.is_empty() {
                s.push_str(&format!("  commits ahead of base: {}\n", c.commits_ahead.len()));
            }
        }
        if let (Some(t), Some(m)) = (&r.target, &r.merge_check) {
            s.push_str(&format!("  merge into {t}: {} ({})\n", match m.clean { Some(true) => "no conflicts (committed state)", Some(false) => "CONFLICTS", None => "unknown" }, m.message));
            if !m.conflicting_files.is_empty() {
                s.push_str(&format!("  conflicting files: {}\n", m.conflicting_files.join(", ")));
            }
        }
        if !r.note.is_empty() {
            s.push_str(&format!("  note: {}\n", r.note));
        }
    }
    if !i.overlaps.is_empty() {
        s.push_str("\nOverlaps with other tasks (hint, no guarantee):\n");
        for o in &i.overlaps {
            s.push_str(&format!("  {} vs {}: {}\n    {}\n", o.task_a, o.task_b, o.files.join(", "), o.note));
        }
    }
    let bd = &i.binding;
    s.push_str("\nReview is bound to:\n");
    s.push_str(&format!("  selected final: {}{}\n", bd.final_id.clone().unwrap_or_else(|| "none".into()), if bd.explicit { " (picked by you)" } else { " (default: latest valid final of the latest run)" }));
    s.push_str(&format!("  run: {}\n", bd.run_id.clone().unwrap_or_else(|| "none".into())));
    match &bd.candidate {
        Some(c) => s.push_str(&format!("  candidate: {} {} head {} digest {}{}\n", c.kind, c.branch.clone().map(|b| format!("branch {b}")).unwrap_or_default(), c.head.clone().unwrap_or_else(|| "-".into()), c.digest, if bd.candidate_provisional { "  (PROVISIONAL: the run is still live)" } else { "" })),
        None => s.push_str("  candidate: none\n"),
    }
    if let Some(sealed) = &bd.sealed {
        s.push_str(&format!("  sealed at run end ({}): {}\n", sealed.captured_at, sealed.capture.digest));
    }
    if let Some(why) = &bd.unbound_reason {
        s.push_str(&format!("  UNBOUND: {why}\n"));
    }
    if bd.finals.len() > 1 {
        s.push_str("  final reports to choose from (--final <id>):\n");
        for f in &bd.finals {
            s.push_str(&format!("    {} {} {}{}\n", f.report_id, f.run_id.clone().unwrap_or_else(|| format!("({})", f.source)), ago(&f.received_at), if f.default { "  [default]" } else { "" }));
        }
    }
    if let Some(c) = &bd.candidate {
        if !c.entries.is_empty() {
            s.push_str(&format!("\nChanged / new files in the work ({}):\n", c.entries.len()));
            for e in c.entries.iter().take(200) {
                s.push_str(&format!("  {:<2} {}  {}{}\n", e.state, e.path, e.size.map(|n| format!("{n} bytes")).unwrap_or_else(|| e.kind.clone()), e.note.as_ref().map(|n| format!("  ({n})")).unwrap_or_default()));
            }
        }
    }
    if !i.artifacts.is_empty() {
        s.push_str("\nArtifacts of the run:\n");
        for a in &i.artifacts {
            s.push_str(&format!("  {}  {} bytes{}\n", a.path, a.bytes, if a.is_image { "  (image)" } else { "" }));
        }
    }
    if !i.tests.is_empty() {
        s.push_str("\nTests as reported:\n");
        for t in &i.tests {
            let ev = match (&t.evidence_reference, t.evidence_present) {
                (Some(e), Some(true)) => format!(" evidence {} (file present in the run's artifacts)", one_line(e)),
                (Some(e), Some(false)) => format!(" evidence {} (NOT found in the run's artifacts)", one_line(e)),
                (Some(e), None) => format!(" evidence {} (not checked)", one_line(e)),
                (None, _) => String::new(),
            };
            s.push_str(&format!("  #{} reported [{}] {}{ev}\n", t.index, t.result, clip(&one_line(&t.command_or_description), 120)));
            match &t.link {
                Some(l) => {
                    let a = i.attempts.iter().find(|a| a.brief.id == l.attempt_id);
                    let indep = match a {
                        Some(a) => format!("{} attempt {} {} ({}){}", a.brief.recipe_name, a.brief.id, a.brief.status, a.brief.counts.line(), if a.current { "" } else { "; measured an OLDER state of the work" }),
                        None => format!("attempt {}", l.attempt_id),
                    };
                    s.push_str(&format!("      independent result: {indep}\n      owner disposition: {} (linked by {} {})\n", l.disposition, l.linked_by, ago(&l.linked_at)));
                }
                None => s.push_str("      independent result: none linked (agentboard recipe link <report> <n> <attempt>)\n"),
            }
        }
    }
    if !i.attempts.is_empty() {
        s.push_str("\nRecipe attempts (independent recomputations, no model):\n");
        for a in &i.attempts {
            let b = &a.brief;
            s.push_str(&format!("  {} {} {} {}{}  {}  candidate {}{}\n", b.id, b.recipe_name, b.recipe_version, b.status, if b.reason.is_empty() { String::new() } else { format!(" ({})", clip(&one_line(&b.reason), 100)) }, b.counts.line(), &b.candidate_digest[..12], if a.current { "" } else { "  [older state of the work]" }));
        }
    }
    if !i.sources.is_empty() {
        s.push_str("\nSource claims:\n");
        s.push_str(&sources(&i.sources));
    }
    s.push_str("\nEvidence issues:\n");
    if i.evidence_issues.is_empty() {
        s.push_str("  (none recorded; reports are agent statements, review the diff yourself)\n");
    }
    for x in &i.evidence_issues {
        s.push_str(&format!("  - {x}\n"));
    }
    s.push_str("\nReports:\n");
    s.push_str(&reports(&i.reports, false));
    if !i.proposals.is_empty() {
        s.push_str("\nOpen proposals (agentboard proposal keep|dismiss <report> <n>):\n");
        s.push_str(&proposals(&i.proposals));
    }
    s.push_str(&notes(&i.notes));
    s
}

/// The binding of a review in a few lines (also printed before an approval runs).
pub fn binding_lines(bd: &agentboard_core::binding::ReviewBinding) -> String {
    let mut s = format!("Final report: {} (run {})\n", bd.final_id.clone().unwrap_or_else(|| "none".into()), bd.run_id.clone().unwrap_or_else(|| "none".into()));
    match &bd.unbound_reason {
        Some(why) => s.push_str(&format!("UNBOUND: not tied to a state of the work: {why}\n")),
        None => s.push_str(&format!("Work state (candidate): {}\n", bd.candidate_digest().unwrap_or(""))),
    }
    for i in &bd.issues {
        s.push_str(&format!("Open issue: {i}\n"));
    }
    s
}

pub fn proposals(v: &[agentboard_core::proposals::ProposalRow]) -> String {
    if v.is_empty() {
        return "no proposals\n".into();
    }
    let mut s = String::new();
    for p in v {
        let state = match &p.decision {
            Some(d) if d.decision == "kept" => format!("kept as {}", d.task_id.clone().unwrap_or_default()),
            Some(d) => d.decision.clone(),
            None => "open".into(),
        };
        s.push_str(&format!("{} #{}  task {}  [{state}]  {}\n", p.report_id, p.index, p.task_id, sanitize_display(&p.proposal.title)));
        for (label, v) in [("observation", &p.proposal.observation), ("experiment", &p.proposal.proposed_experiment), ("benefit", &p.proposal.expected_benefit), ("downside", &p.proposal.cost_or_downside), ("evidence", &p.proposal.evidence_ref), ("scope", &p.proposal.scope)] {
            if !v.trim().is_empty() {
                s.push_str(&format!("    {label}: {}\n", sanitize_display(v.trim())));
            }
        }
    }
    s
}

pub fn needs_you(v: &[agentboard_core::needsyou::NeedsItem]) -> String {
    if v.is_empty() {
        return "nothing waits for you\n".into();
    }
    v.iter().map(|i| format!("{} [{}]  {}\n", i.priority, i.ref_id, sanitize_display(&i.line()))).collect()
}

pub fn messages(v: &[RunMessage]) -> String {
    if v.is_empty() {
        return String::new();
    }
    let mut s = String::from("Messages sent to this run:\n");
    for m in v {
        s.push_str(&format!("  #{} {} from {} [{}]{}: {}\n", m.seq, ago(&m.created_at), m.sender, m.state, m.acknowledged_at.as_deref().map(|t| format!(" (a turn started {})", ago(t))).unwrap_or_default(), clip(&one_line(&m.text), 160)));
    }
    s
}

pub fn notes(v: &[TaskNote]) -> String {
    let mut s = String::new();
    for n in v {
        s.push_str(&format!("\n{}\n{}\n", sanitize_display(&n.label), sanitize_display(n.body.trim())));
    }
    s
}

pub fn chat_preview(p: &agentboard_core::advisory::AdvisoryPreview) -> String {
    let mut s = format!("── chat preview: project {} ──\n", p.project_name);
    if let Some(b) = &p.binary {
        s.push_str(&format!("program:    {}\n            {}\n", b.path, b.short()));
    }
    s.push_str(&format!("model:      {}\n", p.model.clone().unwrap_or_else(|| "omp default".into())));
    s.push_str(&format!("workspace:  {}\n", p.workspace));
    s.push_str(&format!("access:     {}\n", p.access));
    s.push_str("mounts:\n");
    for m in &p.plan.mounts {
        s.push_str(&format!("  {} {}{}  ({})\n", if m.writable { "rw" } else { "ro" }, m.inside, if m.credential { "  [CREDENTIALS]" } else { "" }, m.why));
    }
    for w in &p.warnings {
        s.push_str(&format!("warning: {w}\n"));
    }
    for b in &p.blockers {
        s.push_str(&format!("BLOCKED: {b}\n"));
    }
    s
}

pub fn chats(v: &[AdvisoryRun]) -> String {
    if v.is_empty() {
        return String::new();
    }
    let mut s = String::from("chats reopened:\n");
    for c in v {
        s.push_str(&format!("  {}  {:<17} opened {}{}  workspace: {}{}\n", c.id, c.status.as_str(), c.created_at, c.ended_at.as_ref().map(|e| format!(", ended {e}")).unwrap_or_default(), if c.workspace.is_empty() { "none".to_string() } else { c.workspace.clone() }, if c.status_note.is_empty() { String::new() } else { format!("  — {}", one_line(&c.status_note)) }));
    }
    s
}

pub fn advisory(v: &[AdvisoryRun]) -> String {
    if v.is_empty() {
        return "none\n".into();
    }
    v.iter().map(|a| format!("{}  {:<12} {:<17} project {}{}  {}{}\n", a.id, a.kind.as_str(), a.status.as_str(), a.project_id, a.task_id.as_ref().map(|t| format!(" task {t}")).unwrap_or_default(), ago(&a.created_at), if a.claim.is_empty() { String::new() } else { format!("  claim: {}", clip(&one_line(&a.claim), 80)) })).collect()
}

pub fn sources(v: &[agentboard_core::sources::SourceClaim]) -> String {
    let mut s = String::new();
    for x in v {
        s.push_str(&format!("  {} [{}] {} (by {}{})\n", x.id, x.state, clip(&one_line(&x.claim), 160), x.created_by, x.state_by.as_ref().map(|b| format!("; state set by {b}")).unwrap_or_default()));
        for (label, val) in [("source", &x.source_type), ("url/doi", &x.locator), ("revision/date", &x.revision), ("page/table", &x.location), ("passage", &x.passage), ("conditions", &x.conditions), ("conflicting evidence", &x.conflicting)] {
            if !val.is_empty() {
                s.push_str(&format!("      {label}: {}\n", clip(&one_line(val), 300)));
            }
        }
    }
    s
}

pub fn recipe_info(i: &agentboard_core::recipe_run::RecipeInfo) -> String {
    let mut s = format!("recipe {} version {}\n  directory {}\n  entry (no shell): {}\n  sha256 of the files: {}  ({} files)\n", i.name, i.version, i.path, i.entry.join(" "), i.digest, i.files);
    s.push_str(&format!("  cases expected: {}\n  limits: {}\n", i.cases, i.limits.line()));
    for p in &i.params {
        s.push_str(&format!("  parameter {} ({}{}{}{}) default {}\n", p.name, p.ptype, if p.unit.is_empty() { String::new() } else { format!(", unit {}", p.unit) }, p.min.map(|m| format!(", min {m}")).unwrap_or_default(), p.max.map(|m| format!(", max {m}")).unwrap_or_default(), p.default));
    }
    if !i.inputs.is_empty() {
        s.push_str(&format!("  inputs (relative to the candidate): {}\n", i.inputs.join(", ")));
    }
    s.push_str(&match (&i.approved_by, &i.approved_at) {
        (Some(by), Some(at)) => format!("  TRUSTED: pinned by {by} {}\n", ago(at)),
        _ => "  UNTRUSTED: these exact files were never approved (agentboard recipe approve)\n".into(),
    });
    s
}

pub fn recipe_preview(p: &agentboard_core::recipe_run::RecipePreview) -> String {
    let mut s = recipe_info(&p.recipe);
    let c = &p.candidate;
    s.push_str(&format!("candidate {} ({}) digest {}\n  run {} task {}\n  folder {}{}\n", c.id, c.kind, c.digest, c.run_id, c.task_id, c.root, c.branch.as_ref().map(|b| format!("  branch {b}")).unwrap_or_default()));
    s.push_str(&format!("parameters: {}\n", serde_json::to_string(&p.params).unwrap_or_default()));
    s.push_str(&format!("inputs: {} file(s), digest {}\n", p.inputs.len(), p.inputs_digest));
    for f in &p.inputs {
        s.push_str(&format!("  {}  {} bytes  {}\n", f.path, f.size, &f.sha256[..16]));
    }
    s.push_str(&format!("cases: {} expected (inventory digest {})\nlimits: {}\n", p.cases, &p.inventory_digest[..16], p.limits.line()));
    s.push_str(&format!("cage: network {}, devices {}, credentials {}, board database {}, agent program {}\n", p.cage.network, p.cage.devices, p.cage.credentials, p.cage.database, p.cage.agent));
    for w in &p.warnings {
        s.push_str(&format!("warning: {w}\n"));
    }
    for b in &p.blockers {
        s.push_str(&format!("BLOCKED: {b}\n"));
    }
    s
}

pub fn usage(prov: &agentboard_core::usage::ProviderUsage, per: &[(Project, agentboard_core::usage::ProjectUsage)]) -> String {
    use agentboard_core::usage as u;
    let mut s = String::from("Provider windows (display only, nothing is limited or blocked)\n");
    for l in u::provider_lines(prov) {
        s.push_str(&format!("  {l}\n"));
    }
    s.push_str("\nRuns (from the session logs)\n");
    if per.is_empty() {
        s.push_str("  no projects\n");
    }
    for (p, x) in per {
        s.push_str(&format!("  {} {}: {} run(s); {}", p.id, one_line(&p.name), x.runs, u::tokens_text(&x.total)));
        if x.runs_with_unknown_usage > 0 {
            s.push_str(&format!("; {} run(s) with unknown usage (no readable log) not included", x.runs_with_unknown_usage));
        }
        s.push('\n');
        if let Some(c) = &x.cost {
            s.push_str(&format!("    {}\n", u::cost_text(c)));
        }
    }
    s
}
