<!-- Ported from Orca (src/cli/skills/guides/orchestration/references/recovery-and-cleanup.md, commit f1b33602821c). Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt. -->

# Recovery and cleanup

Act only on proof. `"$ORCXIDE_CLI" orchestration worker-list` lists the attempts.

Retry a failed or stopped attempt on the same Task; `--spec` would create a new one:

```text
"$ORCXIDE_CLI" orchestration worker-start --task <task_id> --retry-of <dispatch_id>
```

It reuses the workspace and agent of that attempt. Retry only after the cause changes.

After three failed attempts the Dispatch circuit-breaks and the Task fails. Report the failure and stop automatic
retries. Only when the user explicitly asks, reopen the same Task with
`"$ORCXIDE_CLI" orchestration task-update --id <task_id> --status ready` and start it again.

For explicit user cancellation, `"$ORCXIDE_CLI" orchestration worker-stop --dispatch <dispatch_id>` says what would be
lost, and does it with `--force`. `worker-abandon` fences the assignment and stops nothing: never substitute it for
cancellation.

`"$ORCXIDE_CLI" orchestration reset` deletes coordination state; run it only when the user gives that state up.
