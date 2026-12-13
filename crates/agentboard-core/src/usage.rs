//! Usage display (read only): what the model providers say about capacity, and what a run used.
//!
//! Nothing here limits, blocks or warns. Every number is shown with where it comes from, and
//! `unknown` (with the reason) whenever the data is missing or not understood.
//!
//! - Provider windows: the host's `omp usage --json` (a command of omp itself; AgentBoard adds no
//!   network access and passes no credential). The answer is cached for about a minute; the cache
//!   keeps the time it was fetched so the display can show its age. A failed fetch is `unknown` with
//!   the reason, never the previous numbers.
//! - Per-run tokens: summed from the omp session journal in the run's `sessions` directory.
//! - Cost: only from `[prices.<model>]` in the configuration. There is no built-in price table.

use crate::config::{Config, ModelPrice};
use crate::omp;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long one answer of `omp usage` is reused.
pub const CACHE_SECS: u64 = 60;
const FETCH_TIMEOUT: Duration = Duration::from_secs(20);

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// ------------------------------------------------------------------ provider windows

/// One window of one account, as reported by the provider through omp.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProviderWindow {
    pub provider: String,
    /// 1-based position among the accounts of this provider in the output (no account identifier is kept).
    pub account: usize,
    /// "5 hours", "7 days", ...
    pub window: String,
    /// None when the output has no usable number.
    pub used_percent: Option<f64>,
    /// Epoch milliseconds of the reset, when reported.
    pub resets_at_ms: Option<i64>,
    /// The provider's own status word ("ok", ...), when reported.
    pub status: Option<String>,
}

/// The result of one call of `omp usage`: windows, or the reason there are none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProviderUsage {
    /// Epoch milliseconds when AgentBoard got this answer (our clock).
    pub fetched_at_ms: i64,
    pub windows: Vec<ProviderWindow>,
    /// Some(reason) = unknown: the command is missing, failed, timed out or its output is not recognised.
    pub unknown: Option<String>,
}

impl ProviderUsage {
    pub fn unknown(reason: impl Into<String>) -> ProviderUsage {
        ProviderUsage { fetched_at_ms: now_ms(), windows: vec![], unknown: Some(reason.into()) }
    }
    pub fn age_secs(&self) -> i64 {
        ((now_ms() - self.fetched_at_ms) / 1000).max(0)
    }
}

/// Parse the output of `omp usage --json`. Defensive: any structure that is not recognised is an
/// error with a reason, and a window without a number keeps `used_percent: None`. Account emails and
/// ids in the output are never read.
pub fn parse_omp_usage(text: &str) -> Result<Vec<ProviderWindow>, String> {
    let v: Value = serde_json::from_str(text.trim()).map_err(|e| format!("output is not JSON ({e})"))?;
    let reports = v.get("reports").and_then(|r| r.as_array()).ok_or("no \"reports\" list in the output")?;
    let mut out = vec![];
    let mut per_provider: HashMap<String, usize> = HashMap::new();
    let mut any_limit_list = false;
    for rep in reports {
        let provider = rep.get("provider").and_then(|p| p.as_str()).unwrap_or("unknown provider").to_string();
        let n = per_provider.entry(provider.clone()).or_insert(0);
        *n += 1;
        let account = *n;
        let Some(limits) = rep.get("limits").and_then(|l| l.as_array()) else { continue };
        any_limit_list = true;
        for l in limits {
            let window = l.get("window");
            let dur_ms = window.and_then(|w| w.get("durationMs")).and_then(|d| d.as_i64());
            let label = window
                .and_then(|w| w.get("label"))
                .and_then(|x| x.as_str())
                .map(str::to_string)
                .or_else(|| l.get("label").and_then(|x| x.as_str()).map(str::to_string))
                .or_else(|| dur_ms.map(duration_label))
                .unwrap_or_else(|| "window".into());
            let amount = l.get("amount");
            let frac = amount.and_then(|a| a.get("usedFraction")).and_then(|x| x.as_f64()).or_else(|| {
                let used = amount?.get("used")?.as_f64()?;
                let limit = amount?.get("limit")?.as_f64()?;
                (limit > 0.0).then(|| used / limit)
            });
            let used_percent = frac.filter(|f| f.is_finite() && *f >= 0.0).map(|f| f * 100.0);
            out.push(ProviderWindow {
                provider: provider.clone(),
                account,
                window: label,
                used_percent,
                resets_at_ms: window.and_then(|w| w.get("resetsAt")).and_then(|x| x.as_i64()),
                status: l.get("status").and_then(|s| s.as_str()).map(str::to_string),
            });
        }
    }
    if !any_limit_list && !reports.is_empty() {
        return Err("the reports have no \"limits\" lists (format not recognised)".into());
    }
    Ok(out)
}

fn duration_label(ms: i64) -> String {
    let h = ms / 3_600_000;
    if h >= 48 && h % 24 == 0 { format!("{} days", h / 24) } else if h >= 1 { format!("{h} hours") } else { format!("{} minutes", ms / 60_000) }
}

/// Call `omp usage --json` on the host, now (no cache).
pub fn fetch_provider_usage(cfg: &Config) -> ProviderUsage {
    fetch_provider_usage_within(cfg, FETCH_TIMEOUT)
}

/// Same with another time limit (tests).
pub fn fetch_provider_usage_within(cfg: &Config, timeout: Duration) -> ProviderUsage {
    let bin = match omp::resolve_binary(cfg) {
        Ok(b) => b,
        Err(e) => return ProviderUsage::unknown(format!("omp is not available: {e}")),
    };
    let mut cmd = std::process::Command::new(&bin);
    cmd.args(["usage", "--json"]);
    let o = match crate::util::output_with_timeout(&mut cmd, timeout) {
        Ok(o) => o,
        Err(e) => return ProviderUsage::unknown(format!("`omp usage` did not answer: {e}")),
    };
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        let first = err.lines().next().unwrap_or("").trim();
        return ProviderUsage::unknown(format!("`omp usage` failed ({}){}", o.status, if first.is_empty() { String::new() } else { format!(": {}", crate::util::clip(first, 160)) }));
    }
    match parse_omp_usage(&String::from_utf8_lossy(&o.stdout)) {
        Ok(w) if w.is_empty() => ProviderUsage::unknown("`omp usage` reports no authenticated account with limits"),
        Ok(windows) => ProviderUsage { fetched_at_ms: now_ms(), windows, unknown: None },
        Err(e) => ProviderUsage::unknown(format!("`omp usage` output not recognised: {e}")),
    }
}

struct CacheEntry {
    value: Option<ProviderUsage>,
    fetched: Option<Instant>,
    in_flight: bool,
}

static CACHE: Mutex<Option<HashMap<PathBuf, CacheEntry>>> = Mutex::new(None);

fn cache_key(cfg: &Config) -> PathBuf {
    cfg.omp.binary.clone().unwrap_or_else(|| PathBuf::from("omp"))
}

fn with_entry<R>(cfg: &Config, f: impl FnOnce(&mut CacheEntry) -> R) -> R {
    let mut g = CACHE.lock().unwrap_or_else(|p| p.into_inner());
    let m = g.get_or_insert_with(HashMap::new);
    f(m.entry(cache_key(cfg)).or_insert(CacheEntry { value: None, fetched: None, in_flight: false }))
}

fn fresh(e: &CacheEntry) -> bool {
    e.fetched.map(|t| t.elapsed() < Duration::from_secs(CACHE_SECS)).unwrap_or(false)
}

fn store(cfg: &Config, v: ProviderUsage) {
    with_entry(cfg, |e| {
        e.value = Some(v);
        e.fetched = Some(Instant::now());
        e.in_flight = false;
    });
}

/// Blocking: the cached answer when it is under a minute old, else a new call. `force` skips the cache.
pub fn provider_usage(cfg: &Config, force: bool) -> ProviderUsage {
    if !force {
        if let Some(v) = with_entry(cfg, |e| if fresh(e) { e.value.clone() } else { None }) {
            return v;
        }
    }
    let v = fetch_provider_usage(cfg);
    store(cfg, v.clone());
    v
}

/// For the GUI: return the last answer and refresh it in the background at most every 15 minutes.
/// Call `on_complete` after a refresh so the caller can update its display without polling.
pub fn provider_usage_cached(cfg: &Config, on_complete: impl FnOnce() + Send + 'static) -> (Option<ProviderUsage>, bool) {
    let start = with_entry(cfg, |e| {
        if e.fetched.is_none_or(|t| t.elapsed() >= Duration::from_secs(15 * 60)) && !e.in_flight {
            e.in_flight = true;
            true
        } else {
            false
        }
    });
    if start {
        let cfg = cfg.clone();
        std::thread::spawn(move || {
            let v = fetch_provider_usage(&cfg);
            store(&cfg, v);
            on_complete();
        });
    }
    with_entry(cfg, |e| (e.value.clone(), e.in_flight))
}

// ------------------------------------------------------------------ per-run tokens

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tokens {
    pub calls: u64,
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
}

impl Tokens {
    fn add(&mut self, o: &Tokens) {
        self.calls += o.calls;
        self.input += o.input;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
        self.output += o.output;
    }
}

/// What the session journal of one run says. `unknown` is Some(reason) when there is nothing to read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunUsage {
    pub unknown: Option<String>,
    pub total: Tokens,
    /// By model name as the journal gives it (`provider/model`).
    pub by_model: BTreeMap<String, Tokens>,
    pub journal_files: usize,
    /// Lines that could not be read (not JSON); the totals do not include them.
    pub unreadable_lines: usize,
    /// Cost estimate from configured prices; None when no price is configured for any model used.
    pub cost: Option<CostEstimate>,
    /// Latest recorded tool start, not a claim that the tool is still running. Never retain arguments.
    #[serde(skip)]
    pub last_tool: Option<(chrono::DateTime<chrono::FixedOffset>, String)>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CostEstimate {
    pub amount: f64,
    /// Models that were used but have no configured price (their tokens are not in `amount`).
    pub unpriced_models: Vec<String>,
}

fn collect_journals(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() && depth < 6 {
            collect_journals(&p, out, depth + 1);
        } else if ft.is_file() && p.extension().map(|x| x == "jsonl").unwrap_or(false) {
            out.push(p);
        }
    }
}

/// Sum the assistant messages of all `*.jsonl` files below `sessions_dir`. Pure (no cache, no prices).
pub fn read_journals(sessions_dir: &Path) -> RunUsage {
    let mut files = vec![];
    collect_journals(sessions_dir, &mut files, 0);
    files.sort();
    let mut u = RunUsage::default();
    if files.is_empty() {
        u.unknown = Some(if sessions_dir.is_dir() { "no session log in this run's sessions directory".into() } else { "this run has no session log".into() });
        return u;
    }
    let mut unreadable_files = 0;
    for f in &files {
        let Ok(text) = std::fs::read(f) else {
            unreadable_files += 1;
            continue;
        };
        u.journal_files += 1;
        for line in String::from_utf8_lossy(&text).lines() {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(j) = serde_json::from_str::<Value>(line) else {
                u.unreadable_lines += 1;
                continue;
            };
            if j.get("customType").and_then(Value::as_str) == Some("tool_execution_start") {
                let at = j.get("timestamp").and_then(Value::as_str).and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok());
                let name = j.pointer("/data/toolName").and_then(Value::as_str);
                if let (Some(at), Some(name)) = (at, name) {
                    if u.last_tool.as_ref().is_none_or(|(prev, _)| at >= *prev) {
                        u.last_tool = Some((at, crate::util::clip(&crate::util::one_line(name), 48)));
                    }
                }
                continue;
            }
            let Some(m) = j.get("message").filter(|m| m.is_object()) else { continue };
            if m.get("role").and_then(|r| r.as_str()) != Some("assistant") {
                continue;
            }
            let Some(us) = m.get("usage").filter(|x| x.is_object()) else { continue };
            let n = |k: &str| us.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
            let t = Tokens { calls: 1, input: n("input"), cache_read: n("cacheRead"), cache_write: n("cacheWrite"), output: n("output") };
            let model = match (m.get("provider").and_then(|x| x.as_str()), m.get("model").and_then(|x| x.as_str())) {
                (Some(p), Some(mo)) => format!("{p}/{mo}"),
                (None, Some(mo)) => mo.to_string(),
                _ => "unknown model".to_string(),
            };
            u.total.add(&t);
            u.by_model.entry(model).or_default().add(&t);
        }
    }
    if u.journal_files == 0 {
        u.unknown = Some(format!("the session log cannot be read ({unreadable_files} file(s))"));
    }
    u
}

type Stamp = Vec<(PathBuf, u64, Option<std::time::SystemTime>)>;
static JOURNAL_CACHE: Mutex<Option<HashMap<PathBuf, (Stamp, RunUsage)>>> = Mutex::new(None);

fn stamp(dir: &Path) -> Stamp {
    let mut files = vec![];
    collect_journals(dir, &mut files, 0);
    files.sort();
    files.into_iter().map(|f| { let md = std::fs::metadata(&f).ok(); (f, md.as_ref().map(|m| m.len()).unwrap_or(0), md.and_then(|m| m.modified().ok())) }).collect()
}

/// Price of `model` (`provider/model` first, then the bare model name).
pub fn price_for<'a>(cfg: &'a Config, model: &str) -> Option<&'a ModelPrice> {
    cfg.prices.get(model).or_else(|| model.rsplit_once('/').and_then(|(_, m)| cfg.prices.get(m)))
}

fn estimate(cfg: &Config, u: &RunUsage) -> Option<CostEstimate> {
    let mut c = CostEstimate::default();
    let mut any = false;
    for (model, t) in &u.by_model {
        match price_for(cfg, model) {
            Some(p) => {
                any = true;
                c.amount += (t.input as f64 * p.input + t.cache_read as f64 * p.cache_read + t.output as f64 * p.output) / 1_000_000.0;
            }
            None => c.unpriced_models.push(model.clone()),
        }
    }
    any.then_some(c)
}

/// Token totals (and the cost estimate when prices are configured) of one run, from its run directory.
/// Re-read only when a journal file changed.
pub fn run_usage(cfg: &Config, run_id: &str) -> RunUsage {
    let dir = cfg.run_dir(run_id).join("sessions");
    let st = stamp(&dir);
    let mut base = {
        let mut g = JOURNAL_CACHE.lock().unwrap_or_else(|p| p.into_inner());
        let m = g.get_or_insert_with(HashMap::new);
        match m.get(&dir) {
            Some((s, u)) if *s == st => u.clone(),
            _ => {
                let u = read_journals(&dir);
                m.insert(dir.clone(), (st, u.clone()));
                u
            }
        }
    };
    if base.unknown.is_none() {
        base.cost = estimate(cfg, &base);
    }
    base
}

/// All runs of a project: summed tokens and cost. Runs whose log is unknown are counted separately,
/// never as zero.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectUsage {
    pub runs: usize,
    pub runs_with_unknown_usage: usize,
    pub total: Tokens,
    pub cost: Option<CostEstimate>,
}

pub fn project_usage(cfg: &Config, run_ids: &[String]) -> ProjectUsage {
    let mut p = ProjectUsage { runs: run_ids.len(), ..Default::default() };
    let mut cost: Option<CostEstimate> = None;
    for id in run_ids {
        let u = run_usage(cfg, id);
        if u.unknown.is_some() {
            p.runs_with_unknown_usage += 1;
            continue;
        }
        p.total.add(&u.total);
        if let Some(c) = u.cost {
            let t = cost.get_or_insert_with(CostEstimate::default);
            t.amount += c.amount;
            for m in c.unpriced_models {
                if !t.unpriced_models.contains(&m) {
                    t.unpriced_models.push(m);
                }
            }
        } else if !u.by_model.is_empty() {
            // used models, none priced: note them so the display says the estimate is incomplete
            let t = cost.get_or_insert_with(CostEstimate::default);
            for m in u.by_model.keys() {
                if !t.unpriced_models.contains(m) {
                    t.unpriced_models.push(m.clone());
                }
            }
        }
    }
    p.cost = if cfg.prices.is_empty() { None } else { cost };
    p
}

// ------------------------------------------------------------------ text for CLI and GUI

pub fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn age_text(secs: i64) -> String {
    if secs < 90 { format!("{secs}s") } else if secs < 5400 { format!("{}m", secs / 60) } else { format!("{}h", secs / 3600) }
}

pub fn reset_text(resets_at_ms: i64, now_ms: i64) -> String {
    let secs = (resets_at_ms - now_ms) / 1000;
    if secs <= 0 {
        return "reset time has passed (numbers are older than that)".into();
    }
    let (d, h, m) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60);
    if d > 0 { format!("resets in {d}d{h}h") } else if h > 0 { format!("resets in {h}h{m:02}m") } else { format!("resets in {m}m") }
}

pub fn window_line(w: &ProviderWindow, multi_account: bool, now: i64) -> String {
    let acct = if multi_account { format!(" (account {})", w.account) } else { String::new() };
    let pct = w.used_percent.map(|p| format!("{p:.1}% used")).unwrap_or_else(|| "unknown".into());
    let reset = w.resets_at_ms.map(|r| format!(", {}", reset_text(r, now))).unwrap_or_default();
    format!("{}{} {}: {}{}", w.provider, acct, w.window, pct, reset)
}

/// Lines for `agentboard usage` and the GUI header (the header joins them).
pub fn provider_lines(u: &ProviderUsage) -> Vec<String> {
    let now = now_ms();
    let mut v = vec![];
    match &u.unknown {
        Some(r) => v.push(format!("provider windows: unknown ({r})")),
        None => {
            for w in &u.windows {
                let multi = u.windows.iter().any(|o| o.provider == w.provider && o.account != w.account);
                v.push(window_line(w, multi, now));
            }
            v.push(format!("from `omp usage`, fetched {} ago", age_text(u.age_secs())));
        }
    }
    v
}

pub fn tokens_text(t: &Tokens) -> String {
    format!("{} model calls, input {}, cache read {}, output {}", count(t.calls), count(t.input), count(t.cache_read), count(t.output))
}

pub fn cost_text(c: &CostEstimate) -> String {
    let mut s = format!("cost {:.4} (estimate from configured prices)", c.amount);
    if !c.unpriced_models.is_empty() {
        s.push_str(&format!("; no price configured for {}, those tokens are not counted", c.unpriced_models.join(", ")));
    }
    s
}

/// One text block for a run (CLI `run show`, GUI task view).
pub fn run_usage_text(u: &RunUsage) -> String {
    match &u.unknown {
        Some(r) => format!("usage: unknown ({r})"),
        None => {
            let mut s = format!("usage (from the session log): {}", tokens_text(&u.total));
            if u.unreadable_lines > 0 {
                s.push_str(&format!("; {} unreadable log line(s) not counted", u.unreadable_lines));
            }
            if let Some(c) = &u.cost {
                s.push_str(&format!("\n{}", cost_text(c)));
            }
            s
        }
    }
}
