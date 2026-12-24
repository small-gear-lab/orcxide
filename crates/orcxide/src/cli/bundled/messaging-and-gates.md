<!-- Ported from Orca (src/cli/skills/guides/orchestration/references/messaging-and-gates.md, commit f1b33602821c). Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt. -->

# Messaging and gates

Handle a whole `check` batch before the next `check`.

Groups (`@all`, `@idle`, `@codex`, ...) reach the live workers of your Run;
`@worktree:<id>` also reaches coordinators in that workspace. Use groups only
for deliberate fan-out.

A decision gate blocks a Task until it is resolved:
`"$ORCXIDE_CLI" orchestration gate-create --task <task_id> --question '<question>'`, then
`"$ORCXIDE_CLI" orchestration gate-resolve --id <gate_id> --resolution '<answer>'`.
