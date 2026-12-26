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
<!-- Ported from Orca (src/cli/skills/guides/orchestration.md, commit f1b33602821c). Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt. -->

# orcxide orchestration

If your prompt has a preamble with Task and Dispatch IDs, you are a worker: follow the preamble. To ask your
coordinator, run `ask`, then end your turn; orcxide wakes you with the answer. To hand work off with nothing back, use
`orcxide-cli`.

## Recipe

`"$ORCXIDE_CLI"` is the program when you were started by orcxide; otherwise it is `orcxide`.

Open a bundled reference with `"$ORCXIDE_CLI" skills get orchestration --reference <name>`.

Single-quote `--body`, `--subject`, `--question` and `--note` to keep backticks and `$()` literal. Write multiline text
to a file with your file tool, then pass that file: `--body-file`, `--spec-file`. Never use heredocs; they can hang the
shell.

```text
"$ORCXIDE_CLI" orchestration worker-start --spec "<task>" --worktree current --agent <agent>
```

`<agent>` is `claude` or `codex`, or another of `"$ORCXIDE_CLI" agent installed`: the one the user named, else the agent you
are running as.

- Start independent workers at the same time, up to about 4 at once, and start the rest as those return. Then **end
  your turn**. "Report back" and "tell me when it's done" still mean end your turn; orcxide wakes you and you report
  then.
- `--worktree current` uses your workspace. Use a new Git worktree only when the user asks or sharing would conflict:
  `--worktree new-child --name <short-name>` (add `--repo <selector>` for another repository), or
  `--worktree <selector>` for one that exists.
- Add `--model` only if the user named one.
- If `worker-start` fails, do not rerun it blindly; open the `recovery-and-cleanup` reference.
- To talk to a worker, use
  `"$ORCXIDE_CLI" orchestration send --to dispatch:<dispatch_id> --subject '<clear title>' --body '<message>'`.

Never:

- Poll or run watch scripts: a script's plain `check` takes your mail. orcxide wakes you.
- Steer a worker through its terminal. Use `send` to steer and
  `"$ORCXIDE_CLI" orchestration worker-read --dispatch <dispatch_id>` to read its recent output.
- Make checkouts yourself; let `worker-start` create a worker's workspace.

## When orcxide wakes you

- A wake names a `check` command: run it. Answer a `question` with
  `"$ORCXIDE_CLI" orchestration reply --id <message_id> --body '<answer>'` when the answer follows from the task or the
  user's instructions; otherwise ask the user first.
- An `escalation` with `stopReason` means the worker stopped without `worker_done`: inspect `worker-show` and
  `worker-read`, then retry it or tell the user.
- A `worker_done` settles its Task; never mark a reported failure completed.
- When every worker has settled, report to the user per Task: outcome, evidence, open blockers.
- Lost track? `"$ORCXIDE_CLI" orchestration inbox --run <run_id> --limit 50` shows mail `check` already handled.

Finished workers close on their own two minutes after their report. Start a worker with `--keep-open` when the user
will keep using its terminal, or keep one already started with
`"$ORCXIDE_CLI" orchestration worker-keep-open --dispatch <dispatch_id>`.

## Task spec

Make each spec self-contained: the target, the change, constraints, what the worker may edit, and the evidence that
proves it is done. Say what the deliverable is. A failing command or check the worker runs is a result to report
(succeeded), not a failed Task, unless it keeps the worker from finishing. A Task that succeeds unblocks its dependents
even when its report lists problems.

## Safety

Silence or a timeout alone never proves that a worker stopped, and authorizes no recovery. `worker-stop` and
`worker-release` ask for `--force` and say what would be lost: pass it only when that may be lost, and ask the user
when it is theirs.

## References

| Situation | Reference name |
| --- | --- |
| Task DAGs, several Runs | `coordinator-loop` |
| Group messages, gates | `messaging-and-gates` |
| A failed or unknown worker; retry, stop, reset | `recovery-and-cleanup` |
