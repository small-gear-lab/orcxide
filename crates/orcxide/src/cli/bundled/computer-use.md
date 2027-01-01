---
name: orcxide-computer-use
description: >-
  Drives the GUI of a local app window through `orcxide computer`: a picture of the screen, clicks, typing and keys
  in native apps and external browser windows on Wayland. Prefer a programmatic path (shell, filesystem, git, HTTP,
  existing CLIs) whenever it can complete the task. Use only when an app window needs GUI control those cannot reach.
  Do not use for orcxide's built-in browser (`orcxide-cli`).
---
<!-- Ported from Orca (src/cli/skills/guides/orca-computer-use.md, commit f1b33602821c). Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt. -->

# orcxide Computer Use

Use this skill to drive an app window through `orcxide computer`. Prefer a programmatic path (shell, filesystem,
git, HTTP, existing CLIs) whenever it can complete the task; use this skill only when an app window needs GUI control
those cannot reach. Do not use it for orcxide's built-in browser (`orcxide-cli`).

## Preconditions

- `"$ORCXIDE_CLI"` is the program when you were started by orcxide; otherwise it is `orcxide`.
- Computer use is off until the user turns "Computer use" on in the settings (`enabled = true` under `[computer]`).
  Do not turn it on yourself: ask.
- Prefer `--json`.
- Do not push, submit forms, send messages, buy items, delete data, change account settings, or expose secrets unless
  the user explicitly asked for that action.
- If an app contains sensitive content, read only what the user requested.

```text
"$ORCXIDE_CLI" computer capabilities --json
```

## Core Loop

There is no accessibility tree: what a window holds is read from a picture of the screen, and points are given in it.

```text
"$ORCXIDE_CLI" computer list-apps --json
"$ORCXIDE_CLI" computer list-windows --app <app> --json
"$ORCXIDE_CLI" computer screenshot screen.png
"$ORCXIDE_CLI" computer click --app <app> --x 100 --y 100 --json
```

Take a new picture after every action before choosing the next point.

## App Selectors

Take the name from `list-apps`; use `pid:<number>` only when the name is ambiguous. For an app with several windows,
run `list-windows` first and pass `--window-index <n>`. Where the desktop gives no list of its windows (other than
sway, Hyprland and COSMIC), the commands that take `--app` cannot be used.

## Commands

```text
"$ORCXIDE_CLI" computer capabilities --json
"$ORCXIDE_CLI" computer list-apps --json
"$ORCXIDE_CLI" computer list-windows --app <app> --json
"$ORCXIDE_CLI" computer screenshot <file>
"$ORCXIDE_CLI" computer click --app <app> --x 100 --y 100 [--mouse-button right|middle] [--click-count 2] --json
"$ORCXIDE_CLI" computer scroll --app <app> --x 100 --y 100 --direction down [--pages 2] --json
"$ORCXIDE_CLI" computer drag --app <app> --from-x 100 --from-y 100 --to-x 300 --to-y 300 --json
"$ORCXIDE_CLI" computer type-text --app <app> --text "text" --json
"$ORCXIDE_CLI" computer paste-text --app <app> --text "text" --json
"$ORCXIDE_CLI" computer press-key --app <app> --key Return --json
"$ORCXIDE_CLI" computer hotkey --app <app> --key CmdOrCtrl+A --json
```

Use `--text-stdin` for sensitive text so that it does not land in the shell history.

## Action Rules

- Every action is sent as synthetic input and nothing says what it did. Never report it as success before a new
  picture shows it. If it could have sent, submitted, bought, or deleted something, say the effect is unproven.
- Use `type-text` only after a click gave a field the focus, and check the picture before assuming the text landed.
  Do not type it again blindly, or it may land twice.
- Use `press-key` for single keys such as Return, Escape, Tab and the arrows, and `hotkey` for one chord such as
  `CmdOrCtrl+A`.
- Chords that act on the desktop itself are refused; add `--allow-system-shortcut` only when the user asked for that
  exact shortcut.

## Focus

Wayland sends input to whatever has the focus, so an action is refused with `window_not_focused` unless a window of
`--app` has it. **Never add `--restore-window` on your own.** It brings the window forward and takes over the user's
screen, keyboard and pointer. Say which action needs it and why, and pass it only after they agree. It works on sway
and Hyprland.

## Screenshots

`screenshot` writes a picture of the whole screen into the file. `--x` and `--y` of `click`, `scroll` and `drag` are
within the window: subtract the window's `x` and `y` of `list-windows`. On a scaled screen the picture has more
pixels than the layout; divide the pixels of the picture by the scale first.

## Errors

- `computer_use_disabled`: ask the user to turn "Computer use" on.
- `window_not_found`: run `list-windows` and choose a current window.
- `window_not_focused`: ask the user to bring the window forward, or ask before `--restore-window`.
- `unsupported`: the desktop cannot do that; reach the goal another way.
- `invalid_argument`: fix the flags; do not retry the same command unchanged.
