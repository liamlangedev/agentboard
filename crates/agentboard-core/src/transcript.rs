//! Read-only transcript of an omp session log: the messages in order, as they were written. Needs no model,
//! no cage and no omp: it only reads the JSONL files in a `sessions` directory. Raw material, no summary:
//! user, assistant and tool messages are shown whole; only long tool output and tool arguments are clipped
//! (with a visible marker saying how much is hidden) unless the full text is asked for.

use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Tool output longer than this many characters is clipped in the default view.
pub const CLIP_CHARS: usize = 2000;

#[derive(Clone, Debug, Serialize)]
pub struct TranscriptItem {
    /// Which session file (1-based) the item is from.
    pub file: usize,
    pub ts: Option<String>,
    /// `user`, `assistant`, `thinking`, `tool call`, `tool result`, `note` or the raw role name.
    pub kind: String,
    /// Tool name for tool calls and results.
    pub tool: Option<String>,
    pub text: String,
    /// The text was clipped: `full_chars` is its real length.
    pub clipped: bool,
    pub full_chars: usize,
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct Transcript {
    pub files: Vec<String>,
    pub items: Vec<TranscriptItem>,
    pub unreadable_lines: usize,
    /// Set when nothing can be shown: no log, or a format that is not omp-style JSONL.
    pub unreadable: Option<String>,
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() && depth < 4 {
            collect(&p, out, depth + 1);
        } else if ft.is_file() && p.extension().is_some_and(|x| x == "jsonl") {
            out.push(p);
        }
    }
}

fn clip(text: &str, full: bool, always_full: bool) -> (String, bool) {
    let n = text.chars().count();
    if full || always_full || n <= CLIP_CHARS {
        return (text.to_string(), false);
    }
    let head: String = text.chars().take(CLIP_CHARS).collect();
    (format!("{head}\n[... clipped: {CLIP_CHARS} of {n} characters shown; the full text is available with --full]"), true)
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| match p {
                Value::String(s) => Some(s.clone()),
                Value::Object(_) => p.get("text").and_then(Value::as_str).map(str::to_string),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn push(items: &mut Vec<TranscriptItem>, file: usize, ts: Option<String>, kind: &str, tool: Option<String>, text: String, full: bool, always_full: bool) {
    let full_chars = text.chars().count();
    let (text, clipped) = clip(&text, full, always_full);
    items.push(TranscriptItem { file, ts, kind: kind.into(), tool, text, clipped, full_chars });
}

/// Read every `*.jsonl` below `sessions_dir` (oldest file name first). `full` turns clipping off.
pub fn read_transcript(sessions_dir: &Path, full: bool) -> Transcript {
    let mut files = vec![];
    collect(sessions_dir, &mut files, 0);
    files.sort();
    let mut t = Transcript::default();
    if files.is_empty() {
        t.unreadable = Some(if sessions_dir.is_dir() { "no session log in the sessions directory".into() } else { "this run has no session log".into() });
        return t;
    }
    let mut recognised = 0usize;
    for (fi, f) in files.iter().enumerate() {
        let name = f.strip_prefix(sessions_dir).unwrap_or(f).display().to_string();
        t.files.push(name);
        let Ok(bytes) = std::fs::read(f) else {
            t.unreadable_lines += 1;
            continue;
        };
        for line in String::from_utf8_lossy(&bytes).lines().filter(|l| !l.trim().is_empty()) {
            let Ok(v) = serde_json::from_str::<Value>(line) else {
                t.unreadable_lines += 1;
                continue;
            };
            let Some(obj) = v.as_object() else {
                t.unreadable_lines += 1;
                continue;
            };
            let ts = obj.get("timestamp").and_then(Value::as_str).map(str::to_string);
            let file = fi + 1;
            match obj.get("type").and_then(Value::as_str) {
                Some("session") => {
                    recognised += 1;
                    let cwd = obj.get("cwd").and_then(Value::as_str).unwrap_or("");
                    push(&mut t.items, file, ts, "note", None, format!("session started{}", if cwd.is_empty() { String::new() } else { format!(" in {cwd}") }), true, true);
                }
                Some("model_change") => {
                    recognised += 1;
                    let m = obj.get("model").and_then(Value::as_str).unwrap_or("?");
                    push(&mut t.items, file, ts, "note", None, format!("model: {m}"), true, true);
                }
                Some("compaction") | Some("branch_summary") => {
                    recognised += 1;
                    let kind = obj.get("type").and_then(Value::as_str).unwrap_or("");
                    let s = obj.get("summary").and_then(Value::as_str).unwrap_or("");
                    push(&mut t.items, file, ts, "note", None, format!("{kind}: {s}"), full, false);
                }
                Some("custom") if obj.get("customType").and_then(Value::as_str) == Some("session_exit") => {
                    recognised += 1;
                    push(&mut t.items, file, ts, "note", None, "session ended".into(), true, true);
                }
                Some("message") => {
                    let Some(m) = obj.get("message").filter(|m| m.is_object()) else { continue };
                    recognised += 1;
                    let role = m.get("role").and_then(Value::as_str).unwrap_or("?");
                    match role {
                        "user" | "developer" => push(&mut t.items, file, ts, role, None, text_of(&m["content"]), full, true),
                        "assistant" => {
                            let parts = m.get("content").and_then(Value::as_array).cloned().unwrap_or_default();
                            if parts.is_empty() {
                                push(&mut t.items, file, ts.clone(), "assistant", None, text_of(&m["content"]), full, true);
                            }
                            for p in parts {
                                match p.get("type").and_then(Value::as_str) {
                                    Some("text") => push(&mut t.items, file, ts.clone(), "assistant", None, p.get("text").and_then(Value::as_str).unwrap_or("").to_string(), full, true),
                                    Some("thinking") => push(&mut t.items, file, ts.clone(), "thinking", None, p.get("thinking").and_then(Value::as_str).or_else(|| p.get("text").and_then(Value::as_str)).unwrap_or("").to_string(), full, true),
                                    Some("toolCall") => {
                                        let args = serde_json::to_string_pretty(p.get("arguments").unwrap_or(&Value::Null)).unwrap_or_default();
                                        push(&mut t.items, file, ts.clone(), "tool call", p.get("name").and_then(Value::as_str).map(str::to_string), args, full, false);
                                    }
                                    _ => push(&mut t.items, file, ts.clone(), "assistant", None, p.to_string(), full, false),
                                }
                            }
                        }
                        "toolResult" => push(&mut t.items, file, ts, "tool result", m.get("toolName").and_then(Value::as_str).map(str::to_string), text_of(&m["content"]), full, false),
                        other => push(&mut t.items, file, ts, other, m.get("toolName").and_then(Value::as_str).map(str::to_string), { let c = text_of(&m["content"]); if c.is_empty() { m.to_string() } else { c } }, full, false),
                    }
                }
                _ => {}
            }
        }
    }
    if recognised == 0 {
        t.items.clear();
        t.unreadable = Some("format not readable: the session log is not omp-style JSONL (no message entries found)".into());
    }
    t
}

/// Plain text for the CLI.
pub fn render_text(t: &Transcript) -> String {
    if let Some(why) = &t.unreadable {
        return format!("{why}\n");
    }
    let mut s = String::new();
    let mut last_file = 0;
    for it in &t.items {
        if it.file != last_file {
            last_file = it.file;
            s.push_str(&format!("===== session file {}: {} =====\n", it.file, t.files.get(it.file - 1).cloned().unwrap_or_default()));
        }
        let who = match &it.tool {
            Some(tool) => format!("{} {}", it.kind, tool),
            None => it.kind.clone(),
        };
        if it.kind == "note" {
            s.push_str(&format!("-- {} {}\n", it.ts.as_deref().unwrap_or(""), it.text));
        } else {
            s.push_str(&format!("[{}] {}\n{}\n\n", it.ts.as_deref().unwrap_or(""), who, it.text));
        }
    }
    if t.unreadable_lines > 0 {
        s.push_str(&format!("({} line(s) of the log could not be read)\n", t.unreadable_lines));
    }
    s
}
