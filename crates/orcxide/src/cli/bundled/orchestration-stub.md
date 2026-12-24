---
name: orchestration
description: >-
  Run work in separate orcxide worker agents and get their results back. Use when
  the user invokes /orchestration, asks for orcxide workers or supervision
  (monitor, task DAGs, ask/reply, decision gates), or asks to split,
  parallelize or fan out code changes across agents, worktrees or branches;
  use orcxide workers for those. Also use when the work needs a different agent
  (such as Codex from Claude) or its own orcxide workspace: "Have Codex (or
  Claude) review this and report back" means an orcxide worker of that agent.
  Also use when you are a dispatched worker (a prompt with Task and Dispatch
  IDs: ask, worker_done). Unless the user asks for orcxide workers or a named
  agent, searches, reads and research in your workspace stay with your own
  subagents, even in parallel. Use `orcxide-cli` to hand work off
  with nothing expected back ("hand off", "handover", "give this to another
  agent", "another worktree"), and for terminal control, shell commands,
  worktree management, and reading or waiting on terminals.
---
<!-- Ported from Orca (src/cli/skills/stubs/orchestration.md, commit f1b33602821c). Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt. -->

# orcxide orchestration

This discovery stub loads the version-matched guide from the orcxide executable used for this session.

Never substitute another subagent tool when the user asked for orcxide orchestration.

`"$ORCXIDE_CLI"` is the program when you were started by orcxide; otherwise it is `orcxide`. Before running other
commands, read the guide:

```text
"$ORCXIDE_CLI" skills get orchestration
```
