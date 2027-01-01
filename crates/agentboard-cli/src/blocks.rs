//! Block commands: options per part of a direction, and what the owner picked.

use crate::{emit, Ctx};
use agentboard_core::blocks::{Block, BlockData, BlockDraft};
use agentboard_core::util::{clip, sanitize_display};
use agentboard_core::AbResult;
use clap::{Args, Subcommand};
use serde_json::json;

#[derive(Args)]
pub(super) struct Fields {
    /// What it is and does, in a few sentences.
    #[arg(long)]
    what: Option<String>,
    /// What it offers to other blocks, comma separated.
    #[arg(long)]
    gives: Option<String>,
    /// What it takes from other blocks, comma separated, in the same words.
    #[arg(long)]
    needs: Option<String>,
    /// Cost, parts or time.
    #[arg(long)]
    effort: Option<String>,
    /// Source, measurement or test. Required from stage `researched` on.
    #[arg(long)]
    evidence: Option<String>,
    /// Folder or branch, once something was built.
    #[arg(long)]
    location: Option<String>,
    /// idea | researched | tried | works
    #[arg(long)]
    stage: Option<String>,
}

#[derive(Subcommand)]
pub(super) enum BlockCmd {
    /// All directions with their parts, options and picks, and what does not connect yet.
    List { project: String },
    Show { id: String },
    /// Add an option: `block add <project> "wristband" "signal" "IMU" --gives "hand motion"`.
    Add { project: String, direction: String, part: String, title: String, #[command(flatten)] f: Fields },
    Update { id: String, #[arg(long)] title: Option<String>, #[command(flatten)] f: Fields },
    /// Use this block. Agents need --quote.
    Pick { id: String, #[arg(long, default_value = "")] reason: String, #[arg(long, default_value = "")] quote: String },
    /// Rule this block out.
    Out { id: String, #[arg(long, default_value = "")] reason: String, #[arg(long, default_value = "")] quote: String },
    /// Back to undecided.
    Reset { id: String, #[arg(long, default_value = "")] quote: String },
}

fn apply(mut d: BlockData, f: Fields) -> BlockData {
    for (to, from) in [(&mut d.what, f.what), (&mut d.gives, f.gives), (&mut d.needs, f.needs), (&mut d.effort, f.effort), (&mut d.evidence, f.evidence), (&mut d.location, f.location), (&mut d.stage, f.stage)] {
        if let Some(v) = from { *to = v; }
    }
    d
}

fn detail(b: &Block) -> String {
    let d = &b.data;
    let mut s = format!("{} [{}]\n{} > {} | {}{}\n", d.title, b.id, b.direction, b.part, d.stage, if b.choice.is_empty() { String::new() } else { format!(" | {}", b.choice) });
    for (k, v) in [("what", &d.what), ("gives", &d.gives), ("needs", &d.needs), ("effort", &d.effort), ("evidence", &d.evidence), ("location", &d.location), ("reason", &b.choice_reason)] {
        if !v.is_empty() { s.push_str(&format!("{k}: {v}\n")); }
    }
    sanitize_display(&s)
}

pub(super) fn run(ctx: &Ctx, c: BlockCmd) -> AbResult<()> {
    let b = &ctx.board;
    let done = |x: Block| emit(ctx, &x, || detail(&x));
    match c {
        BlockCmd::List { project } => {
            let (rows, kits) = (b.list_blocks(&project)?, b.block_kits(&project)?);
            emit(ctx, json!({"blocks": rows, "kits": kits}), || {
                let mut s = String::new();
                for k in &kits {
                    s.push_str(&format!("{}\n", k.direction));
                    let mut part = "";
                    for x in rows.iter().filter(|x| x.direction == k.direction) {
                        if x.part != part { part = &x.part; s.push_str(&format!("  {part}\n")); }
                        let mark = match x.choice.as_str() { "picked" => "[x]", "out" => "[-]", _ => "[ ]" };
                        s.push_str(&format!("    {mark} {}  {} ({})  {}\n", x.id, x.data.title, x.data.stage, clip(&x.data.what.replace('\n', " "), 80)));
                    }
                    for (title, need) in &k.missing { s.push_str(&format!("  missing: {title} needs {need}\n")); }
                }
                if s.is_empty() { s.push_str("no blocks yet\n"); }
                sanitize_display(&s)
            });
        }
        BlockCmd::Show { id } => done(b.get_block(&id)?),
        BlockCmd::Add { project, direction, part, title, f } => {
            let d = apply(BlockData { title, ..Default::default() }, f);
            done(b.add_block(&ctx.actor, &project, BlockDraft { direction, part, title: d.title, what: d.what, gives: d.gives, needs: d.needs, effort: d.effort, evidence: d.evidence, location: d.location, stage: d.stage })?)
        }
        BlockCmd::Update { id, title, f } => {
            let mut d = b.get_block(&id)?.data;
            if let Some(t) = title { d.title = t; }
            done(b.update_block(&ctx.actor, &id, apply(d, f))?)
        }
        BlockCmd::Pick { id, reason, quote } => done(b.choose_block(&ctx.actor, &id, "picked", &reason, &quote)?),
        BlockCmd::Out { id, reason, quote } => done(b.choose_block(&ctx.actor, &id, "out", &reason, &quote)?),
        BlockCmd::Reset { id, quote } => done(b.choose_block(&ctx.actor, &id, "", "", &quote)?),
    }
    Ok(())
}
