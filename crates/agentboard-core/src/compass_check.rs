//! The cheap staleness check of the compass: deterministic, local, no model, no writes.
//! It only reports suspicions with one suggested command. A check that cries wolf gets ignored, so every
//! rule errs on the side of silence, and at most `MAX_FLAGS` come back, the most important first.

use crate::compass::{CompassEntry, Section};
use crate::error::AbResult;
use crate::ids::{check_id, IdKind};
use crate::maintenance::{jaccard, significant_difference, tokens};
use crate::model::{DecisionStatus, TaskStatus};
use crate::util::{clip, one_line};
use crate::Board;
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde::Serialize;
use std::path::Path;

pub const MAX_FLAGS: usize = 10;
const NEXT_DAYS: i64 = 7;
const FIXED_DAYS: i64 = 30;
const DECISION_DAYS: i64 = 14;
const GOAL_DAYS: i64 = 14;
const COLLECT_OVER: usize = 3;

/// Declared in priority order: the derived `Ord` is the sort key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FlagKind {
    RejectedAgain,
    GoalEmpty,
    ReferenceGone,
    ReferenceChanged,
    ReferenceDone,
    PastDate,
    GoalOlder,
    DecisionOld,
    NextStale,
    FixedStale,
}

#[derive(Clone, Debug, Serialize)]
pub struct CompassFlag {
    /// The compass entry the flag is about (clickable in the GUI); none for project-wide flags.
    pub entry_id: Option<String>,
    /// Task or decision id involved, if any.
    pub about: Option<String>,
    pub kind: FlagKind,
    /// One sentence for the owner.
    pub message: String,
    pub command: String,
    /// What the check saw, so a cheap model or the owner can judge without reading the board.
    pub evidence: String,
}

fn flag(e: Option<&CompassEntry>, kind: FlagKind, message: String, command: String, evidence: String) -> CompassFlag {
    CompassFlag { entry_id: e.map(|e| e.id.clone()), about: None, kind, message, command, evidence }
}

// ---------------------------------------------------------------- dates

/// Dates written in `text`: ISO `2026-12-31`, `31.12.2026`, `31.12.26` and `31.12.` (the next such day after
/// `written`). Version numbers (`1.2.3`, `v1.12.26`), decimals and longer digit runs are skipped.
pub fn dates_in(text: &str, written: NaiveDate) -> Vec<NaiveDate> {
    let c: Vec<char> = text.chars().collect();
    let mut out = vec![];
    let mut i = 0;
    let digits = |from: usize, max: usize| -> usize { c[from..].iter().take(max + 1).take_while(|x| x.is_ascii_digit()).count() };
    while i < c.len() {
        if !c[i].is_ascii_digit() || (i > 0 && (c[i - 1].is_alphanumeric() || matches!(c[i - 1], '.' | '-' | '/' | ':' | ','))) {
            i += 1;
            continue;
        }
        let n1 = digits(i, 4);
        let num = |from: usize, len: usize| c[from..from + len].iter().collect::<String>().parse::<u32>().unwrap_or(0);
        let mut used = n1;
        if n1 == 4 && c.get(i + 4) == Some(&'-') {
            let (m, d) = (digits(i + 5, 2), if digits(i + 5, 2) == 2 { digits(i + 8, 2) } else { 0 });
            if m == 2 && c.get(i + 7) == Some(&'-') && d == 2 && !c.get(i + 10).is_some_and(|x| x.is_alphanumeric() || *x == '.' && c.get(i + 11).is_some_and(|y| y.is_ascii_digit())) {
                if let Some(x) = NaiveDate::from_ymd_opt(num(i, 4) as i32, num(i + 5, 2), num(i + 8, 2)) { out.push(x); }
                used = 10;
            }
        } else if (1..=2).contains(&n1) && c.get(i + n1) == Some(&'.') {
            let n2 = digits(i + n1 + 1, 2);
            let p2 = i + n1 + 1 + n2;
            if (1..=2).contains(&n2) && c.get(p2) == Some(&'.') && (i == 0 || c[i - 1] != '.') {
                let (d, m) = (num(i, n1), num(i + n1 + 1, n2));
                let n3 = digits(p2 + 1, 4);
                let after = |len: usize| c.get(p2 + 1 + len).copied();
                let tail_ok = after(n3).is_none_or(|x| !(x.is_alphanumeric() || (x == '.' && c.get(p2 + 2 + n3).is_some_and(|y| y.is_ascii_digit()))));
                if n3 == 4 || n3 == 2 {
                    if tail_ok {
                        let y = if n3 == 4 { num(p2 + 1, 4) as i32 } else { 2000 + num(p2 + 1, 2) as i32 };
                        if let Some(x) = NaiveDate::from_ymd_opt(y, m, d) { out.push(x); }
                    }
                    used = p2 + 1 + n3 - i;
                } else if n3 == 0 && n2 == 2 && m <= 12 && after(0).is_none_or(|x| !x.is_alphanumeric() && x != '.') {
                    // "31.12." without a year; "12.5." is too often a decimal at the end of a sentence, so the month needs two digits
                    let y = written.year();
                    if let Some(x) = NaiveDate::from_ymd_opt(y, m, d).filter(|x| *x >= written).or_else(|| NaiveDate::from_ymd_opt(y + 1, m, d)) { out.push(x); }
                    used = p2 + 1 - i;
                }
            }
        }
        i += used.max(1);
        while i < c.len() && c[i].is_ascii_digit() { i += 1; }
    }
    out
}

fn day(ts: &str) -> Option<NaiveDate> {
    DateTime::parse_from_rfc3339(ts).ok().map(|t| t.with_timezone(&Utc).date_naive())
}

fn age_days(ts: &str, now: DateTime<Utc>) -> Option<i64> {
    DateTime::parse_from_rfc3339(ts).ok().map(|t| (now - t.with_timezone(&Utc)).num_days())
}

/// The latest date in `text` that lay in the future when the text was written and is over now.
fn passed_date(text: &str, written: &str, now: DateTime<Utc>) -> Option<NaiveDate> {
    let (w, today) = (day(written)?, now.date_naive());
    dates_in(text, w).into_iter().filter(|d| *d > w && *d < today).max()
}

// ---------------------------------------------------------------- the check

fn file_changed(path: &Path) -> Option<DateTime<Utc>> {
    let dir = path.parent()?;
    let tracked = std::process::Command::new("git").args(["-c", "core.fsmonitor=false", "-C"]).arg(dir)
        .args(["log", "-1", "--format=%cI", "--"]).arg(path)
        .env("GIT_OPTIONAL_LOCKS", "0").env("GIT_TERMINAL_PROMPT", "0").output().ok()
        .filter(|o| o.status.success())
        .and_then(|o| DateTime::parse_from_rfc3339(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .map(|t| t.with_timezone(&Utc));
    tracked.or_else(|| std::fs::metadata(path).and_then(|m| m.modified()).ok().map(DateTime::<Utc>::from))
}

impl Board {
    /// Suspicions about the compass of `project`. No writes, no model; a few dozen milliseconds at most.
    pub fn compass_check(&self, project: &str) -> AbResult<Vec<CompassFlag>> {
        self.compass_check_at(project, Utc::now())
    }

    pub fn compass_check_at(&self, project: &str, now: DateTime<Utc>) -> AbResult<Vec<CompassFlag>> {
        let p = self.get_project(project)?;
        let entries = self.compass_entries(project)?;
        let decisions = self.list_decisions(project, Some(DecisionStatus::Open))?;
        let mut flags: Vec<CompassFlag> = vec![];
        let touched = |e: &CompassEntry| e.confirmed_at.clone().unwrap_or_else(|| e.updated_at.clone());
        let cmd_confirm = |e: &CompassEntry| format!("agentboard compass confirm {}", e.id);
        let cmd_remove = |e: &CompassEntry| format!("agentboard compass remove {} --reason \"outdated\"", e.id);

        // 1. the same point rejected and alive
        let rejected: Vec<_> = entries.iter().filter(|e| e.section == Section::Rejected).map(|e| (e, tokens(&e.text))).collect();
        for e in entries.iter().filter(|e| matches!(e.section, Section::Next | Section::Idea | Section::Fixed)) {
            let t = tokens(&e.text);
            if let Some((r, _)) = rejected.iter().find(|(r, rt)| r.text.trim().eq_ignore_ascii_case(e.text.trim())
                || (!t.is_empty() && t.len() >= 2 && jaccard(&t, rt) >= 0.75 && !significant_difference(&t, rt))) {
                flags.push(flag(Some(e), FlagKind::RejectedAgain,
                    format!("\"{}\" is in {} and also rejected ({}).", clip(&e.text, 70), e.section.as_str(), r.id),
                    cmd_remove(e), format!("rejected {}: \"{}\"; {} {}: \"{}\"", r.id, r.text, e.section.as_str(), e.id, e.text)));
            }
        }

        // 2. goal
        if p.goal.trim().is_empty() {
            flags.push(flag(None, FlagKind::GoalEmpty, "The project has no goal.".into(),
                format!("agentboard project update {} --goal \"<goal>\"", p.id), String::new()));
        }

        // 3. references
        for e in entries.iter().filter(|e| !e.reference.trim().is_empty()).take(30) {
            let r = e.reference.trim();
            let mut f = None;
            if check_id(IdKind::Task, r).is_ok() {
                if let Ok(t) = self.get_task(r) {
                    if t.status == TaskStatus::Done && e.section == Section::Next {
                        f = Some((FlagKind::ReferenceDone, format!("Task {r} is done, so \"{}\" is probably finished.", clip(&e.text, 60)), cmd_remove(e), format!("task \"{}\" is done", t.title)));
                    }
                }
            } else if check_id(IdKind::Decision, r).is_ok() {
                if let Ok(d) = self.get_decision(r) {
                    if d.status == DecisionStatus::Decided && matches!(e.section, Section::Open | Section::Next) {
                        f = Some((FlagKind::ReferenceDone, format!("Decision {r} was decided, but \"{}\" still waits on it.", clip(&e.text, 60)), cmd_remove(e), format!("decision \"{}\" outcome: {}", d.title, clip(&d.outcome, 200))));
                    }
                }
            } else if r.starts_with('/') {
                let path = Path::new(r);
                if !path.exists() {
                    f = Some((FlagKind::ReferenceGone, format!("The file behind \"{}\" is gone.", clip(&e.text, 60)), cmd_remove(e), format!("missing: {r}")));
                } else if let (Some(ch), Some(since)) = (file_changed(path), DateTime::parse_from_rfc3339(e.confirmed_at.as_deref().unwrap_or(&e.created_at)).ok()) {
                    if ch > since.with_timezone(&Utc) {
                        f = Some((FlagKind::ReferenceChanged, format!("{} changed after \"{}\" was last confirmed.", r, clip(&e.text, 60)), cmd_confirm(e), format!("{r} changed {}; entry confirmed {}", ch.to_rfc3339(), e.confirmed_at.as_deref().unwrap_or(&e.created_at))));
                    }
                }
            }
            if let Some((kind, message, command, evidence)) = f {
                let mut x = flag(Some(e), kind, message, command, evidence);
                x.about = Some(r.to_string());
                flags.push(x);
            }
        }

        // 4. dates that passed (rejected points may keep their dates)
        let mut dated = |text: &str, written: &str, e: Option<&CompassEntry>, what: String, id: Option<String>, cmd: String| {
            if let Some(d) = passed_date(text, written, now) {
                let mut x = flag(e, FlagKind::PastDate, format!("{what} mentions {}, which has passed.", d.format("%Y-%m-%d")), cmd, format!("text: \"{}\"", clip(&one_line(text), 200)));
                x.about = id;
                flags.push(x);
            }
        };
        for e in entries.iter().filter(|e| e.section != Section::Rejected) {
            dated(&e.text, &e.created_at, Some(e), format!("\"{}\"", clip(&e.text, 60)), None, cmd_confirm(e));
        }
        let goal_at = self.goal_changed_at(&p.id, &p.created_at);
        dated(&p.goal, &goal_at, None, "The goal".into(), None, format!("agentboard project update {} --goal \"<goal>\"", p.id));
        for d in &decisions {
            dated(&format!("{} {}", d.title, clip(&d.body, 200)), &d.created_at, None, format!("Open decision \"{}\"", clip(&d.title, 50)), Some(d.id.clone()), format!("agentboard decision list {} --open", p.id));
        }

        // 5. goal older than the newest settled point
        if let Some(newest) = entries.iter().filter(|e| e.section == Section::Fixed).max_by(|a, b| a.created_at.cmp(&b.created_at)) {
            if !p.goal.trim().is_empty() && DateTime::parse_from_rfc3339(&newest.created_at).ok().zip(DateTime::parse_from_rfc3339(&goal_at).ok()).is_some_and(|(n, g)| (n - g).num_days() > GOAL_DAYS) {
                flags.push(flag(Some(newest), FlagKind::GoalOlder, format!("The goal is older than the newest fixed point \"{}\".", clip(&newest.text, 60)),
                    format!("agentboard project update {} --goal \"<goal>\"", p.id), format!("goal changed {goal_at}; fixed point created {}", newest.created_at)));
            }
        }

        // 6. waiting too long
        for d in decisions.iter().filter(|d| age_days(&d.created_at, now).is_some_and(|a| a > DECISION_DAYS)) {
            let mut x = flag(None, FlagKind::DecisionOld, format!("Decision \"{}\" has been open for {} days.", clip(&d.title, 60), age_days(&d.created_at, now).unwrap_or(0)), format!("agentboard decision list {} --open", p.id), clip(&d.body, 200));
            x.about = Some(d.id.clone());
            flags.push(x);
        }
        for (section, days, kind) in [(Section::Next, NEXT_DAYS, FlagKind::NextStale), (Section::Fixed, FIXED_DAYS, FlagKind::FixedStale)] {
            let stale: Vec<_> = entries.iter().filter(|e| e.section == section && age_days(&touched(e), now).is_some_and(|a| a > days)).collect();
            if stale.len() > COLLECT_OVER {
                flags.push(flag(None, kind, format!("{} {} points were not touched for {days} days.", stale.len(), section.as_str()), format!("agentboard compass show {}", p.id),
                    stale.iter().map(|e| format!("{} \"{}\"", e.id, clip(&e.text, 60))).collect::<Vec<_>>().join("; ")));
            } else {
                for e in stale {
                    let msg = if section == Section::Next { format!("\"{}\" has been next for {} days.", clip(&e.text, 60), age_days(&touched(e), now).unwrap_or(0)) }
                        else { format!("The fixed point \"{}\" was not confirmed for {} days.", clip(&e.text, 60), age_days(&touched(e), now).unwrap_or(0)) };
                    flags.push(flag(Some(e), kind, msg, cmd_confirm(e), format!("last touched {}", touched(e))));
                }
            }
        }

        flags.sort_by_key(|f| f.kind); // stable: keeps entry order inside a kind
        flags.truncate(MAX_FLAGS);
        Ok(flags)
    }

    fn goal_changed_at(&self, project: &str, created: &str) -> String {
        self.conn.query_row(
            "SELECT ts FROM events WHERE project_id=?1 AND kind='project.updated' AND data LIKE '%\"goal\"%' ORDER BY id DESC LIMIT 1",
            [project], |r| r.get::<_, String>(0)).unwrap_or_else(|_| created.to_string())
    }

    /// The closing section of the brief. Empty when nothing is suspicious or `room` is too small.
    pub(crate) fn brief_flags(&self, project: &str, room: usize) -> String {
        let flags = self.compass_check(project).unwrap_or_default();
        let mut s = String::new();
        for f in flags.iter().take(3) {
            let line = format!("- {}\n", f.message);
            if s.is_empty() && room < 120 { return s; }
            let head = if s.is_empty() { "\n## Check with the owner when it fits (do not interrupt for this)\n".len() } else { 0 };
            if s.len() + head + line.len() > room { break; }
            if s.is_empty() { s.push_str("\n## Check with the owner when it fits (do not interrupt for this)\n"); }
            s.push_str(&line);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compass::EntryDraft;
    use crate::model::Actor;
    use crate::Config;

    fn ymd(y: i32, m: u32, d: u32) -> NaiveDate { NaiveDate::from_ymd_opt(y, m, d).unwrap() }
    fn owner() -> Actor { Actor::user("test") }
    fn fixture() -> (tempfile::TempDir, Board, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.paths.data_dir = Some(dir.path().join("data"));
        let b = Board::open(cfg).unwrap();
        let p = b.create_project(&owner(), "Lamp", "", "A lamp that follows the hand").unwrap().id;
        (dir, b, p)
    }
    fn add(b: &Board, p: &str, s: Section, text: &str) -> CompassEntry {
        b.compass_add(&owner(), p, s, &EntryDraft { text: text.into(), ..Default::default() }).unwrap()
    }
    fn later(days: i64) -> DateTime<Utc> { Utc::now() + chrono::Duration::days(days) }
    fn kinds(f: &[CompassFlag]) -> Vec<FlagKind> { f.iter().map(|f| f.kind).collect() }

    #[test]
    fn dates_are_found_and_lookalikes_are_not() {
        let w = ymd(2026, 11, 1);
        assert_eq!(dates_in("Abgabe 2026-12-31 und 31.12.2026, 31.12.26 oder 31.12.", w), vec![ymd(2026, 12, 31); 4]);
        assert_eq!(dates_in("bis 5.1.", w), Vec::<NaiveDate>::new()); // could be a decimal
        assert_eq!(dates_in("bis 05.01.", w), vec![ymd(2027, 1, 5)]);
        for no in ["use v1.12.26", "version 1.2.3", "Python 3.12.1 works", "weighs 12.5.", "pi is 3.14159", "id 20261231", "1.2.3.4",
                   "ratio 31.12.5x", "2026-13-40", "at 12:31.12.", "abc1.2.2026", "price 3.50.", "ip 10.12.26.5"] {
            assert!(dates_in(no, w).is_empty(), "{no}: {:?}", dates_in(no, w));
        }
    }

    #[test]
    fn a_date_counts_only_when_it_was_ahead_of_the_text() {
        let (w, now) = ("2026-03-01T10:00:00Z", Utc::now());
        assert!(passed_date("finish by 2026-04-01", w, now).is_some());
        assert!(passed_date("decided on 2026-02-01", w, now).is_none()); // history, not a deadline
        assert!(passed_date("by 2999-01-01", w, now).is_none());
    }

    #[test]
    fn quiet_board_no_flags_and_rejected_keeps_old_dates() {
        let (_d, b, p) = fixture();
        add(&b, &p, Section::Fixed, "Works without a phone");
        add(&b, &p, Section::Next, "Order the LED strip");
        add(&b, &p, Section::Rejected, "Radar until 2020-01-01");
        assert!(b.compass_check(&p).unwrap().is_empty());
    }

    #[test]
    fn rejected_and_alive_comes_first() {
        let (_d, b, p) = fixture();
        add(&b, &p, Section::Rejected, "Use radar sensors for hand tracking");
        let idea = add(&b, &p, Section::Idea, "use radar sensors for hand tracking");
        add(&b, &p, Section::Idea, "Use radars for tracking the shoulder"); // not the same point
        let f = b.compass_check_at(&p, later(40)).unwrap();
        assert_eq!(f[0].kind, FlagKind::RejectedAgain);
        assert_eq!(f[0].entry_id.as_deref(), Some(idea.id.as_str()));
        assert_eq!(kinds(&f).iter().filter(|k| **k == FlagKind::RejectedAgain).count(), 1);
    }

    #[test]
    fn negation_is_not_the_same_point() {
        let (_d, b, p) = fixture();
        add(&b, &p, Section::Rejected, "Lamp needs a cloud account");
        add(&b, &p, Section::Idea, "Lamp needs no cloud account");
        assert!(b.compass_check(&p).unwrap().is_empty());
    }

    #[test]
    fn empty_goal_and_open_decision() {
        let (_d, b, p) = fixture();
        b.update_project(&owner(), &p, &crate::board::ProjectUpdate { goal: Some(String::new()), ..Default::default() }, None).unwrap();
        let d = b.add_decision(&owner(), &p, None, "Which sensor?", "ToF or camera", None).unwrap();
        assert_eq!(kinds(&b.compass_check(&p).unwrap()), vec![FlagKind::GoalEmpty]);
        let f = b.compass_check_at(&p, later(15)).unwrap();
        assert_eq!(kinds(&f), vec![FlagKind::GoalEmpty, FlagKind::DecisionOld]);
        assert_eq!(f[1].about.as_deref(), Some(d.id.as_str()));
    }

    #[test]
    fn past_dates_next_and_fixed_age() {
        let (_d, b, p) = fixture();
        add(&b, &p, Section::Next, "Submit the report by 2027-01-15");
        let f = b.compass_check_at(&p, later(30)).unwrap();
        assert!(kinds(&f).contains(&FlagKind::PastDate) && kinds(&f).contains(&FlagKind::NextStale));
        for i in 0..4 { add(&b, &p, Section::Fixed, &format!("Point {i} is settled")); }
        let f = b.compass_check_at(&p, later(40)).unwrap();
        let fixed: Vec<_> = f.iter().filter(|f| f.kind == FlagKind::FixedStale).collect();
        assert_eq!(fixed.len(), 1, "collected into one flag");
        assert!(fixed[0].entry_id.is_none() && fixed[0].message.starts_with("4 fixed"));
    }

    #[test]
    fn goal_older_than_a_newer_fixed_point() {
        let (_d, b, p) = fixture();
        let e = add(&b, &p, Section::Fixed, "Battery powered");
        b.conn.execute("UPDATE compass_entries SET created_at=?,confirmed_at=? WHERE id=?", rusqlite::params![crate::util::days_ago(0), crate::util::days_ago(0), e.id]).unwrap();
        b.conn.execute("UPDATE projects SET created_at=? WHERE id=?", rusqlite::params![crate::util::days_ago(60), p]).unwrap();
        assert!(kinds(&b.compass_check(&p).unwrap()).contains(&FlagKind::GoalOlder));
    }

    #[test]
    fn references_to_tasks_decisions_and_files() {
        let (d, b, p) = fixture();
        let t = b.create_task(&owner(), &crate::board::NewTask { project_id: p.clone(), title: "Order parts".into(), ..Default::default() }).unwrap();
        b.conn.execute("UPDATE tasks SET status='done' WHERE id=?", [&t.id]).unwrap();
        let dec = b.add_decision(&owner(), &p, None, "Sensor", "", None).unwrap();
        b.decide(&owner(), &dec.id, "ToF").unwrap();
        let file = d.path().join("spec.md");
        std::fs::write(&file, "x").unwrap();
        let with_ref = |s: Section, text: &str, r: &str| b.compass_add(&owner(), &p, s, &EntryDraft { text: text.into(), reference: r.into(), ..Default::default() }).unwrap();
        with_ref(Section::Next, "Order the parts", &t.id);
        with_ref(Section::Open, "Pick the sensor", &dec.id);
        with_ref(Section::Fixed, "Spec holds", file.to_str().unwrap());
        with_ref(Section::Fixed, "Old notes hold", d.path().join("gone.md").to_str().unwrap());
        assert_eq!(kinds(&b.compass_check(&p).unwrap()), vec![FlagKind::ReferenceGone, FlagKind::ReferenceDone, FlagKind::ReferenceDone]);
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(&file, "changed").unwrap();
        assert!(kinds(&b.compass_check(&p).unwrap()).contains(&FlagKind::ReferenceChanged));
    }

    #[test]
    fn the_brief_gets_at_most_three_and_stays_inside_the_limit() {
        let (_d, b, p) = fixture();
        for i in 0..6 { add(&b, &p, Section::Next, &format!("Step {i} by 2020-01-0{}", i + 1)); }
        b.conn.execute("UPDATE compass_entries SET created_at='2019-01-01T00:00:00.000Z'", []).unwrap();
        let text = b.compass_brief(&p).unwrap();
        assert!(text.contains("Check with the owner when it fits") && text.matches("which has passed").count() == 3);
        assert!(text.len() <= crate::compass::MAX_BRIEF);
    }

    #[test]
    fn fast_on_a_big_board() {
        let (_d, b, p) = fixture();
        for i in 0..400 { add(&b, &p, [Section::Idea, Section::Next, Section::Fixed][i % 3], &format!("entry number {i} about topic {}", i * 7)); }
        let t = std::time::Instant::now();
        b.compass_check(&p).unwrap();
        assert!(t.elapsed().as_millis() < 100, "{:?}", t.elapsed());
    }
}
