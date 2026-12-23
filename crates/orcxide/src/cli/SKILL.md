---
name: orcxide-cli
description: >
  Use the `orcxide` command to work with git worktrees, terminals and other agents when running inside orcxide,
  or when asked to start, follow or talk to another agent, or to say on the workspace what you are doing.
---

# orcxide

`"$ORCXIDE_CLI"` is the program when you were started by orcxide; otherwise it is `orcxide`.
`orcxide help` lists every command. Most lists take `--json`.

## Say what you are doing

```sh
orcxide worktree set --comment "Writing the tests" --status in-progress
orcxide worktree set --status in-review
```

## Worktrees

```sh
orcxide worktree list --json
orcxide worktree create REPOSITORY NAME --from main   # prints the directory
orcxide worktree remove DIRECTORY                     # ask the user before removing work
```

## Another agent

```sh
id=$(orcxide agent start claude --cwd DIRECTORY)
orcxide agent send "$id" "Fix the failing test in src/parse.rs" --enter
orcxide agent wait "$id" --timeout 600    # done, waiting (it asks something) or failed
orcxide agent read "$id"                  # what its screen shows
```

Do not answer a permission question of another agent for the user. `waiting` means that a person may be wanted.

## Terminals

```sh
id=$(orcxide terminal create --cwd DIRECTORY -- cargo test)
orcxide terminal wait "$id" --for "test result" --timeout 600
orcxide terminal close "$id"
```
