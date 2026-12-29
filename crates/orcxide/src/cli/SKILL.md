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
orcxide worktree set --comment "Tests pass" --force    # replaces the comment that is there
```

A comment or a name that there is already is replaced only with `--force`, and the refusal says what it was. Replace
your own; one that the user wrote is theirs to give up.

## Worktrees

```sh
orcxide worktree list --json
orcxide worktree create --name NAME --repo name:REPOSITORY --base-branch main --json
orcxide worktree rm --worktree path:DIRECTORY --force # ask the user first: it is refused without --force
```

## Another agent

```sh
id=$(orcxide agent start claude --cwd DIRECTORY)
orcxide agent send "$id" "Fix the failing test in src/parse.rs" --enter
orcxide agent wait "$id" --timeout 600    # done, waiting (it asks something) or failed
orcxide agent read "$id"                  # what its screen shows
```

Do not answer a permission question of another agent for the user. `waiting` means that a person may be wanted.

## Coordinate several agents

The guide is `orcxide skills get orchestration`.

```sh
orcxide orchestration run-create --objective "Parser"
orcxide orchestration task-create --spec "Write src/parse.rs and its tests" --json    # its id is task_…
orcxide orchestration worker-start --task task_ID --agent claude          # or codex; --worktree new-child --name N
orcxide orchestration check --wait                                                     # reports and questions
orcxide orchestration reply --id msg_ID --body "Use the existing error type"
orcxide orchestration worker-list
```

`orcxide help orchestration` lists every command. When you are a worker, your task says how to report and to ask.
A decision that is the user's is not yours to answer: ask the user.

## Google for your owner

Setting up Google from scratch (a setup card asked for it, or `orcxide bot connectors --offer google` found no
Google on this computer): read `orcxide skills get orcxide-cli --reference google-setup` first, then
`orcxide bot google-setup show`.

## Terminals

```sh
id=$(orcxide terminal create --cwd DIRECTORY -- cargo test)
orcxide terminal wait "$id" --for "test result" --timeout 600
orcxide terminal close "$id" --force   # stops what runs in it, so ask the user when it is not yours
orcxide terminal list --json                          # handles as term_1
orcxide terminal send --terminal term_1 --text "npm test" --enter
orcxide terminal read --terminal term_1 --limit 200
orcxide browser goto --url http://localhost:3000      # then snapshot, and click --element @e3
```
