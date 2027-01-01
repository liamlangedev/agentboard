// AgentBoard brief for your own omp sessions (written by `agentboard connect omp`, removed with --remove).
// Sessions that AgentBoard starts itself do not load this file (`--no-extensions`).
//
// The brief is part of the system prompt, so it survives compaction. It is read again for every prompt, but
// its text only changes when the compass changes, so the provider's prompt cache stays valid. If a long
// turn is compacted after the compass changed, the new brief is handed in right away. No board, no project
// for this folder, an error: nothing happens.

import type { ExtensionAPI } from "@oh-my-pi/pi-coding-agent";
import { execFile } from "node:child_process";

const AGENTBOARD = "agentboard";

function brief(cwd: string): Promise<string> {
  return new Promise((resolve) => {
    try {
      execFile(AGENTBOARD, ["hook", "session-start"], { cwd, timeout: 5000, encoding: "utf8" }, (error, stdout) => resolve(error ? "" : stdout.trim()));
    } catch {
      resolve("");
    }
  });
}

const isMain = (ctx: any) => ctx?.agent?.kind === "main";

export default function (pi: ExtensionAPI) {
  let inPrompt = ""; // what the system prompt of the current turn says

  pi.on("before_agent_start", async (event: any, ctx: any) => {
    if (!isMain(ctx)) return;
    inPrompt = await brief(ctx.cwd);
    if (inPrompt) return { systemPrompt: [...event.systemPrompt, inPrompt] };
  });

  pi.on("session_compact", async (_event: unknown, ctx: any) => {
    if (!isMain(ctx) || ctx.isIdle?.()) return; // idle: the next prompt reads it anyway
    const text = await brief(ctx.cwd);
    if (!text || text === inPrompt) return;
    // again after every compaction of this turn: the last one may have summarized the message away
    pi.sendMessage({ customType: "agentboard-brief", content: `The compass changed during this turn. It now says:\n\n${text}`, display: false, attribution: "agent" } as any, { deliverAs: "steer" } as any);
  });
}
