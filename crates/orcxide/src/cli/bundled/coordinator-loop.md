<!-- Ported from Orca (src/cli/skills/guides/orchestration/references/coordinator-loop.md, commit f1b33602821c). Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt. -->

# Coordinator loop

## Task DAGs

A Task needs a Run, so create one first. Workers editing the same files at once
need separate workspaces.

```text
"$ORCXIDE_CLI" orchestration run-create --objective "<goal>"
"$ORCXIDE_CLI" orchestration task-create --spec "<dependent work>" --deps <json_array>
"$ORCXIDE_CLI" orchestration task-list --ready --brief
"$ORCXIDE_CLI" orchestration worker-start --task <task_id> --worktree current --agent <agent>
```

On every wake, start the Tasks `task-list --ready` shows.

## Several Runs

A later `run-create` keeps your earlier Runs: their mail still wakes you, but
commands without `--run` use the newest Run, so pass `--run <id>` for an earlier
one. `run-use` keeps only the Run it names.
