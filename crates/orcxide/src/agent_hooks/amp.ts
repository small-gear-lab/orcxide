// Managed by orcxide: changes are written over. Tells orcxide what Amp does.
// The events follow Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/main/amp/agent-status-plugin-source.ts
// Copyright (c) 2026 Lovecast Inc. MIT License.
import { execFileSync } from "node:child_process";
import type { PluginAPI } from "@ampcode/plugin";

function say(event: string) {
  try {
    execFileSync(process.env.ORCXIDE_CLI!, ["hook", "from", "amp", event], { stdio: "ignore", timeout: 5000 });
  } catch {
    // The agent goes on when orcxide cannot be told.
  }
}

export default function (amp: PluginAPI) {
  if (!process.env.ORCXIDE_CLI || !process.env.ORCXIDE_STATUS) return;
  // `tool.call` is not listened to: a plugin that does must decide whether the tool may run.
  for (const event of ["session.start", "agent.start", "tool.result", "agent.end"] as const) {
    amp.on(event, () => say(event));
  }
}
