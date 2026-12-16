//! Local text extraction and a self-contained Markdown view of the current graph.

use crate::{emit, Ctx};
use agentboard_core::board::MAX_TITLE;
use agentboard_core::knowledge::{KnowledgeDraft, KnowledgeEdge, KnowledgeNode};
use agentboard_core::util::{clip, one_line, output_with_timeout, sanitize_display};
use agentboard_core::{sha256, AbError, AbResult};
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const CHUNK_BYTES: usize = 12_000;

pub(super) fn read(path: &Path, title: Option<&str>, task: Option<&str>, status: &str) -> AbResult<Vec<KnowledgeDraft>> {
    if !fs::metadata(path)?.is_file() {
        return Err(AbError::Invalid("choose a regular text, Markdown or PDF file".into()));
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let title = title.unwrap_or(&name).trim();
    if title.is_empty() || title.chars().count() > MAX_TITLE {
        return Err(AbError::Invalid(format!("specify --title with 1 to {MAX_TITLE} characters")));
    }
    let pdf = path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"));
    let bytes = if pdf {
        // Absolute input so even a filename beginning with '-' cannot pass options.
        let mut cmd = Command::new("pdftotext");
        cmd.args(["-enc", "UTF-8", "-eol", "unix"]).arg(fs::canonicalize(path)?).arg("-");
        let output = output_with_timeout(&mut cmd, Duration::from_secs(60)).map_err(|e| {
            AbError::Environment(format!("could not run pdftotext (install poppler-utils): {e}"))
        })?;
        if !output.status.success() {
            return Err(AbError::Invalid(format!("PDF extraction failed: {}", one_line(&String::from_utf8_lossy(&output.stderr)))));
        }
        output.stdout
    } else {
        fs::read(path)?
    };
    let text = std::str::from_utf8(&bytes).map_err(|_| AbError::Invalid("expected UTF-8 text, Markdown or a .pdf file".into()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.contains('\0') {
        return Err(AbError::Invalid("document contains NUL bytes".into()));
    }
    let parts = chunks(text, pdf);
    if parts.is_empty() {
        return Err(AbError::Invalid("no readable text (scanned PDFs need OCR before import)".into()));
    }
    // Keep the filename, not a private host directory. The digest identifies the extracted
    // document even when two versions have the same name or a file is later moved.
    let provenance = format!("{}; text SHA-256 {}", one_line(&name), sha256::hex_of(text.as_bytes()));
    let total = parts.len();
    let width = total.to_string().len();
    Ok(parts.into_iter().enumerate().map(|(i, (page, body))| {
        let part = i + 1;
        let suffix = if total > 1 { format!(" ({part:0width$}/{total})") } else { String::new() };
        let location = if pdf { format!("; page {page}") } else { String::new() };
        KnowledgeDraft {
            kind: "source".into(),
            title: clip(title, MAX_TITLE - suffix.len()) + &suffix,
            body: body.to_owned(),
            status: status.to_owned(),
            source: format!("{provenance}{location}; part {part}/{total}"),
            task_id: task.map(str::to_owned),
        }
    }).collect())
}

/// Poppler separates pages with form feeds. Keep page numbers through blank pages,
/// and prefer a line or word boundary without losing text or cutting a UTF-8 scalar.
fn chunks(text: &str, pdf: bool) -> Vec<(usize, &str)> {
    let mut parts = Vec::new();
    for (i, mut page) in text.split(|c| pdf && c == '\x0c').enumerate() {
        if page.trim().is_empty() {
            continue;
        }
        while page.len() > CHUNK_BYTES {
            let end = page.floor_char_boundary(CHUNK_BYTES);
            let prefix = &page[..end];
            let cut = prefix.rfind('\n').filter(|n| *n >= CHUNK_BYTES / 2)
                .or_else(|| prefix.rfind([' ', '\t']).filter(|n| *n >= CHUNK_BYTES / 2))
                .map_or(end, |n| n + 1);
            parts.push((i + 1, &page[..cut]));
            page = &page[cut..];
        }
        parts.push((i + 1, page));
    }
    parts
}

pub(super) fn export(ctx: &Ctx, project: &str, output: Option<&Path>) -> AbResult<()> {
    // A single SQLite read snapshot keeps pagination and links consistent during edits.
    let b = &ctx.board;
    let tx = b.conn.unchecked_transaction()?;
    let p = b.get_project(project)?;
    let mut nodes = Vec::new();
    loop {
        let page = b.knowledge_search(project, "", None, None, 200, nodes.len())?;
        let last = page.len() < 200;
        nodes.extend(page);
        if last {
            break;
        }
    }
    let edges = b.knowledge_project_edges(project)?;
    tx.commit()?;
    nodes.sort_unstable_by(|a, b| (&a.data.kind, &a.data.title, &a.id).cmp(&(&b.data.kind, &b.data.title, &b.id)));
    let render = |out: &mut dyn Write| markdown(out, &p.name, project, &nodes, &edges);
    if let Some(path) = output {
        let file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
        let mut writer = BufWriter::new(file);
        render(&mut writer)?;
        writer.flush()?;
        let path = path.to_string_lossy();
        emit(ctx, json!({"path": path, "nodes": nodes.len(), "edges": edges.len()}), || {
            format!("exported {} nodes and {} links to {}\n", nodes.len(), edges.len(), one_line(&path))
        });
    } else if ctx.json {
        let mut bytes = Vec::new();
        render(&mut bytes)?;
        #[derive(serde::Serialize)]
        struct Export { markdown: String }
        let markdown = String::from_utf8(bytes).expect("Markdown is UTF-8");
        let mut out = io::stdout().lock();
        serde_json::to_writer_pretty(&mut out, &Export { markdown })?;
        writeln!(out)?;
    } else {
        render(&mut io::stdout().lock())?;
    }
    Ok(())
}

fn markdown(out: &mut dyn Write, name: &str, project: &str, nodes: &[KnowledgeNode], edges: &[KnowledgeEdge]) -> io::Result<()> {
    writeln!(out, "# Project knowledge: {}\n\n`{project}` · {} nodes · {} links\n", inline(name), nodes.len(), edges.len())?;
    let mut kind = "";
    for node in nodes {
        let d = &node.data;
        if d.kind != kind {
            kind = &d.kind;
            writeln!(out, "## {kind}\n")?;
        }
        let stale = if node.stale { " (stale — review required)" } else { "" };
        writeln!(out, "### {}\n\n**{}** — {}{stale}\n", node.id, inline(&d.title), d.status)?;
        writeln!(out, "Revision {} · {} · {}\n", node.revision, inline(&node.author), node.updated_at)?;
        if let Some(task) = &d.task_id {
            writeln!(out, "Task: `{task}`\n")?;
        }
        // Edges are sorted by source; render each only once, next to its origin.
        let start = edges.partition_point(|edge| edge.from_id < node.id);
        for edge in edges[start..].iter().take_while(|edge| edge.from_id == node.id) {
            writeln!(out, "`{}` → [{}](#{})\n", edge.relation, edge.to_id, edge.to_id)?;
        }
        // Treat sources and agent text as literal data. Imported Markdown/HTML must
        // not load remote images or create links when a reader opens the export.
        for (label, text) in [("Source", &d.source), ("Body", &d.body)] {
            if !text.is_empty() {
                writeln!(out, "{label}:\n")?;
                for line in text.lines() {
                    writeln!(out, "    {}", sanitize_display(line))?;
                }
                writeln!(out)?;
            }
        }
    }
    Ok(())
}

fn inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in one_line(text).chars() {
        if "\\`*_[]<>&~|".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_page_numbers_survive_blank_pages_and_long_unicode_words() {
        let first = format!("a{}", "界".repeat(CHUNK_BYTES / 3));
        let input = format!("{first}\x0c \n\x0cthird\x0c");
        let parts = chunks(&input, true);
        assert_eq!(parts.iter().map(|(page, _)| *page).collect::<Vec<_>>(), [1, 1, 3]);
        assert_eq!(format!("{}{}", parts[0].1, parts[1].1), first);
        assert_eq!(parts[2].1, "third");
    }
}
