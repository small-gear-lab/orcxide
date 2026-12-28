// Tells orcxide what OpenCode 2 is doing. Loaded for the runs that orcxide starts, with a server of their own.
import { execFileSync } from "node:child_process";

// Sessions of subagents, whose turns end while the turn of the user goes on.
const children = new Set();

const STATES = {
  "session.execution.started": "working",
  "session.execution.succeeded": "done",
  "session.execution.failed": "done:failed",
  "session.execution.interrupted": "done:cancelled",
  "permission.asked": "waiting",
  "permission.replied": "working",
  "form.created": "waiting",
  "form.replied": "working",
  "form.cancelled": "working",
};

function report(event) {
  const data = event.data ?? {};
  const session = data.sessionID ?? data.form?.sessionID;
  if (event.type === "session.created") {
    if (data.parentID ?? data.info?.parentID) children.add(session);
    return;
  }
  const state = STATES[event.type];
  // A subagent can ask the user too; only its turns are not those of the user.
  if (!state || (event.type.startsWith("session.execution.") && children.has(session))) return;
  try {
    execFileSync(process.env.ORCXIDE_CLI, ["hook", ...state.split(":")], { stdio: "ignore", timeout: 5000 });
  } catch {
    // The agent goes on when orcxide cannot be told.
  }
}

export default {
  id: "orcxide.status",
  setup(ctx) {
    if (!process.env.ORCXIDE_CLI || !process.env.ORCXIDE_STATUS) return;
    const controller = new AbortController();
    (async () => {
      for await (const event of ctx.event.subscribe({ signal: controller.signal })) report(event);
    })().catch(() => {});
    return () => controller.abort();
  },
};
