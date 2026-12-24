// Managed by orcxide: changes are written over. Tells orcxide what the agent does.
// The events follow Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/main/pi/managed-extensions/agent-status/agent-status-handler-source.ts
// Copyright (c) 2026 Lovecast Inc. MIT License.
import { execFileSync } from "node:child_process";

export default function (pi: any): void {
  if (!process.env.ORCXIDE_CLI || !process.env.ORCXIDE_STATUS) return;
  const events = [
    "session_start",
    "before_agent_start",
    "agent_start",
    "tool_call",
    "tool_execution_end",
    "tool_approval_requested",
    "tool_approval_resolved",
    "agent_end",
  ];
  for (const event of events) {
    pi.on(event, (payload: any) => {
      try {
        execFileSync(process.env.ORCXIDE_CLI!, ["hook", "from", "__AGENT__", event], {
          input: JSON.stringify({ tool_name: payload?.toolName }),
          stdio: ["pipe", "ignore", "ignore"],
          timeout: 5000,
        });
      } catch {
        // The agent goes on when orcxide cannot be told.
      }
    });
  }
}
