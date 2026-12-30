<!--
Ported from Orca (https://github.com/stablyai/orca) at commit ff0a65441:
src/cli/skills/guides/orca-cli/references/automations.md, cut down to the commands of orcxide.
Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
-->

# Automations

Use orcxide automations for anything that repeats or has to wake you later, never a native scheduler or a polling
loop. One request is one automation. `ORCXIDE` is `"$ORCXIDE_CLI"`.

## Repeating work

- On a schedule: `ORCXIDE automation add <name> --schedule "M H D M W" --prompt '...'` (`--timezone <zone>` when the
  owner means a zone other than this computer's).
- On an event: `ORCXIDE automation add <name> --on <event> --prompt '...'`, with `--cwd <dir>` for the repository.
  `ORCXIDE automations trigger-options --bot <name>` says which events can start it here; offer the closest event or a
  schedule when none fits, and confirm the trigger with your owner before you make it.
- Filters follow the event inside one argument: `--on "github:issue from=octocat"`; the keys are `contains=`,
  `subject=`, `from=`, `except=`, `label=`, `in=`, `project=`, `to=`, `minutes=` and `where=` (webhooks).
- The events that others cause leave out what your owner did; `--anyone` takes those too.
- `--precheck '<command>'` runs first; a failing command skips the run without spending a turn.

## Waits: "tell me when X", "remind me at Y"

A wait runs once, in your Home Chat: `ORCXIDE automation add '<name>' --once --by <time with its offset>
--prompt '...'`, with `--on <event>` to wake on that too. No `--on` for a plain reminder. Without `--by` it waits 7
days. `ORCXIDE automation watch-pr <owner/repo#n> [--for 2h]` wakes you on a pull request's checks, review, merge or
close. Promise a later update only when a worker or a wait will wake you.

## Where results go

`--results-to chat|thread|owner|none|channel:<name>|linear:<issue>`; `thread` answers on the issue or pull request of
the event that started it.

## Webhooks

`--on webhook` makes an address on this computer and prints how to call it once. `ORCXIDE webhooks list --bot <name>`
lists them, `webhooks show <name>` and `webhooks calls <name>` say what arrived.

## Looking after them

`ORCXIDE automation list|show|runs|pause|resume|remove <name>`; `automation edit <name> ...` changes one, and wants
`--force` where something would be written over.
