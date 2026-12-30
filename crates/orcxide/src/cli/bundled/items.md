<!--
Ported from Orca (https://github.com/stablyai/orca) at commit ff0a65441:
src/cli/skills/guides/orca-cli/references/items.md, cut down to the commands of orcxide.
Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
-->

# Items

Items are where your owner checks where work stands and makes decisions. Every commitment you take on, including a
review, a deliverable or a decision your owner cares about, gets one item. `ORCXIDE` is `"$ORCXIDE_CLI"`.

## Writing and links

- Write items to be skimmed: lead with what changed or what you need; put long reports in a file or a link.
- To point people at an item, link its title to `item:<number>`, as the `Link as:` line of `ORCXIDE bot item show <n>`
  shows; orcxide turns it into a link that opens the item.
- Outside items (chat, Linear, GitHub), name the work in plain words from its title, never by its number alone.

## Creating, reading and linking

- `ORCXIDE bot item add --title '...' --done-means '...'` (`--description '...'` for details). `--for bot:<name>` makes
  it for another bot, in its Home Chat or `--chat <id>`; `--chat <id>` alone makes it in another of your own chats.
  Either is sent as a request, and a refused request makes no item.
- `ORCXIDE bot item list` (`--all` adds closed ones; `--here`, `--chat <id>`, `--link <ref>`; pass the `--cursor` it
  prints for the next page); `ORCXIDE bot item show <n>`.
- Before adding an item about a PR or an issue, run `ORCXIDE bot item list --link <it>`; update the item that covers it.
- Link workers and pull requests: `ORCXIDE orchestration worker-start --item <n>` links itself; for work under way
  `ORCXIDE bot item link <n> dispatch:<id> <PR URL>`.
- Put checkpoints and verdicts in `ORCXIDE bot item comment <n> --text '...'` (`--file <path>` for screenshots, logs
  or reports).

## Owner decisions

`ORCXIDE bot item set <n> --status needs-you --comment '<why>' --ask '<question?>' --option '<choice>'
--option '<choice>' --recommended <n>`. One decision per `--ask`, one line under 140 characters ending in `?`. New
questions replace unanswered ones. Answers arrive as mail and move the item to In progress.

## Waiting and status

- In progress: workers you start are your own work, so the item stays In progress. Do not leave it there when nothing
  runs for it.
- Waiting: only for what you, your workers and your owner are not doing (a usage reset, CI, a deploy, a teammate's
  reply): `--status waiting --note '<what it waits on>'`, with something set to wake you (a wait, linked with
  `bot item link <n> automation:<name>`). With nothing set, orcxide asks you again after 3 days.
- Change a status only when the work changes state.

## Closing

`ORCXIDE bot item done <n>` when "done means" is met; `ORCXIDE bot item cancel <n> --reason '...'` when dropped.
Closing refuses while a linked pull request, worker or wait is open; `--force --reason '...'` closes anyway.
