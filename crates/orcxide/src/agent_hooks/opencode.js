// Managed by orcxide: changes are written over. Tells orcxide what the agent does.
// The events follow Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/main/opencode/status-hooks/plugin-source/status-plugin-factory-source.ts
// Copyright (c) 2026 Lovecast Inc. MIT License.
import { execFileSync } from "node:child_process";

// Sessions of subagents, whose turns end while the turn of the user goes on; those of them at work, and whether the
// turn of the user ended and waits for them.
const children = new Set();
const busy = new Set();
let held = false;

function state(type, properties) {
  if (type === "session.status") return properties.status?.type === "idle" ? "done" : "working";
  if (type === "session.idle" || type === "session.error") return "done";
  if (type === "permission.asked" || type === "permission.updated" || type === "question.asked") return "waiting";
  if (type === "permission.replied" || type === "question.replied" || type === "question.rejected") return "working";
}

export const OrcxideStatus = async () => {
  if (!process.env.ORCXIDE_CLI || !process.env.ORCXIDE_STATUS) return {};
  return {
    event: async ({ event }) => {
      const properties = event.properties ?? {};
      if (event.type === "session.created" && properties.info?.parentID) children.add(properties.info.id);
      let told = state(event.type, properties);
      // A subagent can ask the user too; only its turns are not those of the user. The turn of the user is not over
      // while one of them works.
      if (event.type.startsWith("session.") && children.has(properties.sessionID)) {
        if (told === "working") busy.add(properties.sessionID);
        if (told !== "done" || !busy.delete(properties.sessionID) || busy.size > 0 || !held) return;
        held = false;
      } else if (event.type.startsWith("session.") && told) {
        held = told === "done" && busy.size > 0;
        if (held) return;
      }
      if (!told) return;
      try {
        // Said before the end itself, which keeps it.
        if (event.type === "session.error") {
          const ending = properties.error?.name === "MessageAbortedError" ? "cancelled" : "failed";
          execFileSync(process.env.ORCXIDE_CLI, ["hook", "done", ending], { stdio: "ignore", timeout: 5000 });
        }
        execFileSync(process.env.ORCXIDE_CLI, ["hook", "from", "__AGENT__", told], { stdio: "ignore", timeout: 5000 });
      } catch {
        // The agent goes on when orcxide cannot be told.
      }
    },
  };
};
