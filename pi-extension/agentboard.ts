// AgentBoard Pi extension.
//
// Loaded ONLY in AgentBoard runs (`pi -ne -e <this file>`). It does two things:
//
// 1. Registers the `agentboard_report` tool. Pi uses it to submit structured
//    progress / question / final reports. Each report is written atomically
//    (tmp file + rename) into this run's dedicated output directory. The host
//    side runner validates it and stores it in the board database. Reports are
//    untrusted agent statements, never commands.
//
// 2. Appends explicit lifecycle signals (agent_start, agent_settled,
//    ui_prompt_start, ...) to `events.jsonl` in the same directory, so the board
//    can show "agent working" vs. "idle, awaiting input" from real signals
//    instead of guessing from terminal silence.
//
// The extension never talks to the network, the database or any other run.

import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { StringEnum } from "@earendil-works/pi-ai";
import { Type } from "typebox";
import * as fs from "node:fs";
import * as path from "node:path";
import * as crypto from "node:crypto";

const MAX_REPORT_BYTES = 256 * 1024;
const MAX_EVENTS_BYTES = 4 * 1024 * 1024;

const outDir = process.env.AGENTBOARD_OUT ?? "";
const runId = process.env.AGENTBOARD_RUN_ID ?? "";
const taskId = process.env.AGENTBOARD_TASK_ID ?? "";

function enabled(): boolean {
  return outDir !== "" && runId !== "" && taskId !== "";
}

function writeEvent(kind: string, detail: Record<string, unknown> = {}): void {
  if (!enabled()) return;
  try {
    const file = path.join(outDir, "events.jsonl");
    let size = 0;
    try {
      size = fs.statSync(file).size;
    } catch {
      size = 0;
    }
    if (size > MAX_EVENTS_BYTES) return; // host reports the cap; never grow unbounded
    const line = JSON.stringify({ ts: new Date().toISOString(), run_id: runId, kind, ...detail }) + "\n";
    fs.appendFileSync(file, line, { encoding: "utf8" });
  } catch {
    // Status signals are best effort; the host shows "unknown" when they are missing.
  }
}

const TestSchema = Type.Object({
  command_or_description: Type.String({ description: "Exact command run, or description of the check" }),
  result: StringEnum(["passed", "failed", "not_run", "unknown"] as const, {
    description: "passed/failed only if you actually ran it and saw the result; otherwise not_run or unknown",
  }),
  evidence_reference: Type.Optional(
    Type.String({ description: "Where the evidence is, e.g. a file path in the workspace or output dir" }),
  ),
});

const ProposalSchema = Type.Object({
  title: Type.String({ description: "A short name for the idea" }),
  observation: Type.String({ description: "What you saw that makes this worth doing (facts)" }),
  proposed_experiment: Type.String({ description: "The concrete experiment or change you propose" }),
  expected_benefit: Type.Optional(Type.String()),
  cost_or_downside: Type.Optional(Type.String()),
  evidence_ref: Type.Optional(Type.String()),
  scope: Type.Optional(Type.String()),
});

const ReportSchema = Type.Object({
  report_type: StringEnum(["progress", "question", "final"] as const),
  summary: Type.String({ description: "Short factual summary (a few sentences)" }),
  changes: Type.Optional(Type.Array(Type.String(), { description: "What you changed (files, behaviour)" })),
  open_items: Type.Optional(Type.Array(Type.String())),
  decisions_needed: Type.Optional(
    Type.Array(Type.String(), { description: "Decisions the user must take before work can continue or finish" }),
  ),
  tests: Type.Optional(Type.Array(TestSchema)),
  risks: Type.Optional(Type.Array(Type.String())),
  architecture_impact: Type.Optional(StringEnum(["none", "proposed", "unknown"] as const)),
  proposals: Type.Optional(
    Type.Array(ProposalSchema, {
      description: "Follow-up ideas that are NOT part of this task; they go to the owner, who decides",
    }),
  ),
});

export default function (pi: ExtensionAPI) {
  pi.registerTool({
    name: "agentboard_report",
    label: "AgentBoard report",
    description:
      "Submit a structured report about the current AgentBoard task to the user's board. " +
      "Use report_type=progress for meaningful intermediate state, question when you need a user decision, " +
      "and final when you consider your part done (the user still reviews; you cannot mark tasks done). " +
      "List every test or check honestly: use not_run for anything you did not actually execute.",
    promptSnippet: "Submit progress/question/final reports to the AgentBoard task board",
    promptGuidelines: [
      "Before you stop working on the AgentBoard task, call agentboard_report with report_type=final.",
      "Never claim a test passed unless you ran it in this session and saw it pass.",
    ],
    parameters: ReportSchema,
    async execute(_toolCallId, params) {
      if (!enabled()) {
        throw new Error("AgentBoard environment not configured (AGENTBOARD_OUT/RUN_ID/TASK_ID missing)");
      }
      const report = {
        schema: "agentboard.report.v2",
        schema_version: 2,
        run_id: runId,
        task_id: taskId,
        ...params,
        timestamp: new Date().toISOString(),
      };
      const body = JSON.stringify(report, null, 2);
      if (Buffer.byteLength(body, "utf8") > MAX_REPORT_BYTES) {
        throw new Error(`Report too large (> ${MAX_REPORT_BYTES} bytes). Shorten it and reference files instead.`);
      }
      const dir = path.join(outDir, "reports");
      fs.mkdirSync(dir, { recursive: true });
      const name = `${Date.now()}-${crypto.randomBytes(4).toString("hex")}`;
      const tmp = path.join(dir, `.${name}.tmp`);
      const fin = path.join(dir, `${name}.json`);
      fs.writeFileSync(tmp, body, { encoding: "utf8", flag: "wx" });
      fs.renameSync(tmp, fin);
      writeEvent("report_written", { report_type: params.report_type, file: `${name}.json` });
      return {
        content: [
          {
            type: "text",
            text:
              `Report (${params.report_type}) submitted to AgentBoard as ${name}.json. ` +
              "It will be validated by the host; the user decides about review and completion.",
          },
        ],
        details: undefined,
      };
    },
  });

  pi.on("session_start", async (event) => {
    writeEvent("session_start", { reason: (event as { reason?: string }).reason ?? "unknown" });
  });
  pi.on("agent_start", async () => writeEvent("agent_start"));
  pi.on("agent_settled", async (event) => {
    writeEvent("agent_settled", { aborted: Boolean((event as { aborted?: boolean }).aborted) });
  });
  pi.on("ui_prompt_start", async (event) => {
    writeEvent("ui_prompt_start", { prompt_kind: (event as { kind?: string }).kind ?? "unknown" });
  });
  pi.on("ui_prompt_end", async () => writeEvent("ui_prompt_end"));
  pi.on("session_shutdown", async (event) => {
    writeEvent("session_shutdown", { reason: (event as { reason?: string }).reason ?? "unknown" });
  });
}
