// Managed by orcxide: changes are written over. Tells orcxide what the agent does.
// The events follow Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/main/pi/managed-extensions/agent-status/agent-status-handler-source.ts
// and its subagents, at commit 9e2ada721b08:
//   src/main/pi/managed-extensions/agent-status/agent-status-subagent-roster-source.ts
//   src/main/pi/managed-extensions/agent-status/agent-status-subagent-timers-source.ts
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
  const tell = (event: string, payload: object) => {
    try {
      execFileSync(process.env.ORCXIDE_CLI!, ["hook", "from", "__AGENT__", event], {
        input: JSON.stringify(payload),
        stdio: ["pipe", "ignore", "ignore"],
        timeout: 5000,
      });
    } catch {
      // The agent goes on when orcxide cannot be told.
    }
  };

  // The subagents that run, and whether the turn of the agent ended and waits for them.
  const running = new Set<string>();
  let held = false;
  const text = (value: unknown) => (typeof value === "string" && value.trim() ? value : undefined);
  const forget = (id: string) => {
    if (!running.delete(id)) return;
    tell("SubagentStop", { agent_id: id });
    if (held && running.size === 0) {
      held = false;
      tell("agent_end", {});
    }
  };
  const heard = (record: any, forced?: string) => {
    if (!record || typeof record !== "object") return;
    const id = text(record.id) ?? text(record.runId);
    const status = forced ?? record.status;
    if (!id) return;
    if (status === "completed" || status === "failed" || status === "aborted") return forget(id);
    if (status !== "started") return;
    running.add(id);
    // One that only holds others has no row of its own.
    if (record.mode !== "workflow") {
      tell("SubagentStart", {
        agent_id: id,
        agent_type: text(record.agent),
        description: text(record.description) ?? text(record.workflowKey),
      });
    }
    // A child that begins on its own after the turn keeps the agent at work.
    if (idle) {
      held = true;
      tell("agent_start", {});
    }
  };
  let idle = false;
  const bus = (pi as { events?: { on?: (name: string, handler: (event: any) => void) => void } }).events;
  bus?.on?.("task:subagent:lifecycle", (event) => heard(event));
  bus?.on?.("subagent:async-started", (event) => heard(event, "started"));
  bus?.on?.("subagent:async-complete", (event) => heard(event, "completed"));
  // A runner may exit a moment before the run says that it is complete.
  bus?.on?.("subagent:process-terminal", (event) => {
    const id = text(event?.runId);
    if (id && running.has(id)) setTimeout(() => forget(id), 2000).unref?.();
  });

  for (const event of events) {
    pi.on(event, (payload: any) => {
      if (event === "session_start") {
        running.clear();
        held = false;
        idle = false;
      } else if (event === "before_agent_start" || event === "agent_start") {
        held = false;
        idle = false;
      } else if (event === "agent_end") {
        idle = true;
        if (running.size > 0) {
          held = true;
          return;
        }
      }
      tell(event, { tool_name: payload?.toolName });
    });
  }
}
