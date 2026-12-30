---
name: orcxide-computer-use
description: >-
  Drives the GUI of a local app window through `orcxide computer`: a picture of the screen, clicks, typing and keys
  in native apps and external browser windows on Wayland. Prefer a programmatic path (shell, filesystem, git, HTTP,
  existing CLIs) whenever it can complete the task. Use only when an app window needs GUI control those cannot reach.
  Do not use for orcxide's built-in browser (`orcxide-cli`).
---
<!-- Ported from Orca (src/cli/skills/stubs/orca-computer-use.md, commit f1b33602821c). Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt. -->

# orcxide Computer Use

This discovery stub loads the version-matched guide from the orcxide executable used for this session.

`"$ORCXIDE_CLI"` is the program when you were started by orcxide; otherwise it is `orcxide`. Before running other
commands, read the guide:

```text
"$ORCXIDE_CLI" skills get orcxide-computer-use
```
