# orcxide

A replacement for [Orca](https://github.com/stablyai/orca) written in Rust with GPUI, aiming at the same features.
Linux with Wayland is the first-class platform.

**Status:** little to use yet. `cargo run` opens a window of terminals in tabs and splits.

Building needs the development files of fontconfig, FreeType, Wayland and xkbcommon (on Ubuntu: `libfontconfig-dev`,
`libfreetype-dev`, `libwayland-dev`, `libxkbcommon-dev`,
`libxkbcommon-x11-dev`, `libxcb1-dev`, `libxcb-xkb-dev`).
Sound and video need GStreamer: its development files (`libgstreamer1.0-dev`, `libgstreamer-plugins-base1.0-dev`) to
build, and to play, its plugins (`gstreamer1.0-plugins-base`, `gstreamer1.0-plugins-good`; for H.264 and AAC, as in
most `.mp4` files, also `gstreamer1.0-libav`).
It also needs CMake and a C++ compiler (`cmake`, `g++`), which build the speech engine of voice dictation.

orcxide is an independent project and is not affiliated with or endorsed by the authors of Orca.

## Before anything is published

Run `scripts/check-publishable.sh` (it needs `gitleaks`, `ripgrep` and `python3`). To run it at every commit:

```sh
git config core.hooksPath .githooks
```

Names that must never appear in this repository go in a local file; see `scripts/check-publishable.patterns.example`.

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Unless you state otherwise, any contribution you intentionally submit for inclusion in this project is licensed as above, without additional terms or conditions.

## The daemon

The programs run in a background process, `orcxide daemon`, which the window starts when none runs. Closing the window
leaves them running, and the next window brings back the tabs, panes and screens. `orcxide daemon stop` ends it and
every program in it. After rebuilding orcxide, stop the daemon to run the new one. Its log is `daemon.log` in
`$XDG_RUNTIME_DIR/orcxide`.

## Keys and mouse

| | |
| --- | --- |
| Drag, double click, triple click | select characters, words, lines (also sets the primary selection) |
| Shift+click | extend the selection |
| Ctrl+C or Ctrl+Shift+C | copy the selection; without one Ctrl+C interrupts the program |
| Ctrl+V, Ctrl+Shift+V, Shift+Insert | paste |
| Middle click | paste the primary selection; on a tab, close it |
| Drag the line over a pane | move the pane beside another, into a tab, or to a tab of its own |
| Ctrl+click | open a link |
| Shift+PageUp, Shift+PageDown, Shift+Home, Shift+End | move through the history |
| Wheel | the history; arrow keys for a full-screen program that asks for that |
| Shift with any of the mouse | keeps it for the terminal when a program asks for the mouse |
| Ctrl+F | search: Enter for older matches, Shift+Enter for newer ones, Escape to close |

Files dropped onto a terminal, from a file manager or from the tree of the window, are typed as quoted paths; pictures
among them are pasted, so that an agent attaches them. Pasting a picture saves it in the temporary directory and pastes
its path. A folder dropped on the sidebar becomes a project.

Where pasted pictures (up to 18 MiB) are kept follows Orca, and orcxide removes none of them, as something sent or
written may still name it: those of a terminal in the temporary directory, which the system clears; those of a chat in
`native-chat-pastes` in orcxide's data directory; and those pasted into the source field of a Markdown preview beside the
document, which links them.

Tabs and panes. The keys are Orca's on Linux; a shortcut wins over the terminal unless Settings, Shortcuts says
terminal first (then only those for moving between panes and tabs, the workspace board, chat, copy and paste stay):

| | |
| --- | --- |
| Ctrl+T | new tab, in the directory of the current pane |
| Ctrl+W | close the pane (the tab with its last pane) |
| Ctrl+Shift+T | reopen the closed tab |
| Ctrl+Shift+] / [ | next or previous tab |
| Ctrl+Alt+] / [ | next or previous tab of the same kind: terminal or file |
| Ctrl+PageDown / PageUp | next or previous terminal tab |
| Ctrl+Tab | the tab used before; hold Ctrl and press Tab again to go further back |
| Alt+1 to Alt+9 | the tab at that place |
| Ctrl+Shift+Down / Up | next or previous workspace of the sidebar |
| Ctrl+1 to Ctrl+9 | the workspace at that place among the projects |
| Ctrl+Alt+Left / Right (or - / =) | back or forward among the workspaces that were shown |
| Ctrl+Shift+D, Alt+Shift+D | split to the right, split downward |
| Ctrl+] / [ | next or previous pane |
| Ctrl+Shift+Enter | show only the current pane, or all of them again |

## Repositories and worktrees

The sidebar (Ctrl+B) lists the repositories you added with their worktrees. Each checkout has its own tabs and
splits. **+** beside a repository makes a worktree under `~/orcxide/workspaces/<repository>/`, on a new branch from the
default branch of `origin` (type `name: docs src` to check out only those directories); an agent can be chosen to start in it, with a first prompt and one of its models; **×** removes one, with its branch when that is merged; **−** takes a
repository off the list once its terminals are closed. A folder without git can be added too: it is one workspace,
without worktrees, and that is asked about first. A folder with repositories under it offers to add the chosen ones at once. The list is kept in
`~/.local/share/orcxide/registry.json`.

A workspace or a tab opens in a window of its own from its menu (**Open in New Window**, **Move to New Window**), with
its programs running; closing that window gives the tabs back.

With `[dashboard] enabled`, or the switch in the settings, the sidebar has an Agent Dashboard: the agents of every
workspace in columns by their state, over the panes or in a window of its own. A card shows the screen of the agent's
terminal and goes to it.

A right click on a workspace offers to put it to sleep (its terminals close, and the conversations of its agents can be
continued), to mark it read or unread, mute it, delete it, edit, pin or move it to a status, open it elsewhere and copy
its path or name. A right click on a repository offers to make a workspace, open or copy its path, and remove it from
the list, which is asked about first.

A repository can say what its worktrees need, in the files Orca reads:

- `orca.yaml`: `scripts.setup` runs in a tab of each new worktree and `scripts.archive` before one is removed;
  `defaultTabs` opens tabs; `worktree.sharedDirectories` links ignored directories of the primary checkout.
- `.worktreeinclude`: ignored files that each new worktree gets a copy of (literal paths, one per line).

Commands run only after you have seen and accepted them, and again when they change. Scripts get `ORCA_ROOT_PATH`,
`ORCA_WORKTREE_PATH` and `ORCA_WORKSPACE_NAME`.

Under each workspace the list shows the ports its programs listen on, their number, memory and processor use, and its
size on disk. A process counts for the workspace its working directory is in.

**⋯** gives a workspace a name, a comment, a status (Todo, In progress, In review, Done) and a pin. **Filter** keeps the
workspaces that have the typed words in their name, branch, comment or status; **Sort** orders them by name or status.
Pinned ones stay first. "Toggle Workspace Board" (no key unless one is set) shows
the board: a column for each status, with the workspaces as cards that **‹** and **›** move.

**Clean up…** lists the worktrees with how long they were idle, their size, and what they hold that is not committed or
merged. Removing the chosen ones asks first and names what goes with each of them, ignored files included; one with
uncommitted changes cannot be chosen, and commits that are not merged keep their branch.

Rules can do this unasked; they are off unless the settings turn them on. They remove only worktrees without
uncommitted changes or unmerged commits, that are not pinned, have no terminals or programs running and
no unsaved file, and were idle for `idle_days`. Ignored files, as `.env` or build output, are deleted with a worktree;
with `delete_ignored = false` the rules leave such a worktree. What they remove is written to `~/.local/share/orcxide/cleanup.log`.
"Choose what the rules match" shows it beforehand.

## Agents

"Start an agent" (in the search of everything, Ctrl+K) lists the installed CLI agents (Claude, Codex and the others of Orca's catalog) and starts one in a new
tab of the workspace. A shell stays when it ends. As in Orca, an agent has full access by default: it runs commands and changes files without
asking.

```toml
[agents]
permissions = "full-access"   # or "auto", "ask", "accept-edits", "own"

[agents.settings.codex]
permissions = "full-access"
args = []
env = {}

[[agents.custom]]
name = "My agent"
command = ["my-agent", "--flag"]
# All optional: id = "my-agent", env = { KEY = "value" }, prompt = "paste" | "argument" | "flag", prompt_flag = "-p",
# detect = "my-agent", process = "my-agent", status = "none" | "osc-7501" | "claude-hooks" | "pi-extension"
```

**Add agent** in Settings → Agents writes those, as Orca's "Custom CLI · Terminal" does, with its presets (a Claude
Code or Codex profile, a Pi-compatible CLI, OpenHands). Such an agent is offered while the program it is detected by
is installed, and is recognised by its process when it is typed into a shell. Orca's HTTP status webhook is not there:
orcxide opens no port.

A program that speaks the Agent Client Protocol on its input and output is added there as "Chat UI (ACP)", and has a
chat:

```toml
[[agents.acp]]
name = "Mistral Vibe"
command = ["vibe-acp"]
# All optional: id = "mistral-vibe", env = { MISTRAL_API_KEY = "..." }, full_access_args = ["--always-approve"],
# login = "vibe login"
```

**Official ACP Registry** under **Settings → Agents** installs such an agent from the registry of the protocol and
writes its entry; removing it there deletes what was installed. It needs `curl`, and `tar`, `unzip`, `npm` or `uv`
as the entry does.

A tab and its workspace show what the agent does: ○ running, ● working, ? asking, ✓ done, ✗ failed. Every agent
reports how it ended. The rest is told by hooks: orcxide gives Claude Code and Codex theirs for the run, and adds
them to the settings of the other agents installed here (and of Claude Code and Codex, for those typed into a shell).
`status_hooks = false` under `[agents]`, or **Agent status hooks** in the settings, takes them out again. An agent that is typed into a shell is
recognised by its process and shown in the same way.

When an agent you are not looking at asks or ends, a notification says so (`notify-send`) and its tab and workspace
are bold until you look. Clicking the notification shows that tab. The machine does not sleep while an agent works (`systemd-inhibit`). A workspace can be muted
with **⋯**. Settings:

```toml
[notifications]
enabled = true
keep_awake = true
# sound = "/path/to/sound.oga"
```

Ctrl+Shift+H lists the past sessions of Claude Code, Codex, Gemini, GitHub Copilot, Droid, Pi, Qoder, CodeBuddy,
OpenCode (1 and 2), Cursor, Grok, Cline, Kimi, Kiro, Devin, Antigravity, DeepSeek Harness, Hermes, jcode, Muse, OMP,
OpenClaw, Prime Agent, Rovo Dev and ZCode on this machine, finds them by title, directory or what was said, and resumes
one where it was held. The compressed logs of DeepSeek Harness need the `zstd` program. The right sidebar has the same
sessions as a list, each with how long ago it was, what was said last, a filter, and a choice of this workspace or all
and of the agent.

With "Put idle agents to sleep" under Settings, Experimental (`hibernate = true` under `[agents]`), the tab of an agent
that was done and unseen for "Sleep after" (30 minutes) is closed to free memory; `zz` in the tab bar continues the
conversation. A tab is left alone when something was typed that may not have been sent, when subagents run, or when
others wait for the agent.

Further accounts of Claude Code and Codex are kept apart, each in a configuration directory of its own, and offered
beside the usual one; the agent signs in there itself:

```toml
[[agents.accounts]]
agent = "claude"
name = "work"
directory = "/home/me/.claude-work"
```

Settings → Accounts adds one (in a directory under `~/.local/share/orcxide/accounts`, with the sign-in of the agent in
a tab), chooses the one new sessions use, renames and removes.

The activity button of the status bar lists what every agent is doing, those that want you first; a click goes to it.

The same list updates Claude Code and Codex, and installs a known agent that is missing with its maker's command,
which is shown before it is chosen and runs in a tab.

The same list shows how much of the limits of an account is used and when they start again, as far as the agents left
it on this machine: Codex in its sessions, Claude Code in what it gives its status line (yours is still shown). No
credential is read.

Claude Code says when it works, asks and is done. Codex, started from the list, says only when a turn ended: orcxide
puts its own `notify` command in front of yours for that run.

The **+** of the tab bar offers a terminal and the installed agents, the clock of the right sidebar the history of sessions,
and a button over the agent's terminal, or the menu of its tab, switches between terminal and chat.

Ctrl+Shift+J (or Ctrl+Shift+F11) shows the agent of a tab as a chat (Claude Code, Codex, Grok, Muse, OMP, OpenCode, ZCode, OpenClaude): what was said, read from its session, and a field that
types into its terminal. A Codex conversation appears after its first turn. When new agents open as chats, Grok,
OpenCode, Gemini, Copilot and the other agents that speak the Agent Client Protocol are started as chats over that
protocol.

In that field Enter sends and Shift+Enter starts a new line. `@` completes the files of the agent's directory, `/` its
commands and skills (`$` also, for Codex). Files are attached with the paperclip, by dropping them (from a file manager or the file tree) on the chat or by
pasting them, pictures included. Permissions are allowed or denied there, and a question with choices is answered
there; other questions are answered in the terminal.

## Command line

`orcxide help` lists the commands: repositories and worktrees, ports, text search, and the terminals of the daemon
(create, send, read, wait, close), for scripts and agents. `list`, `ports` and `search` take `--json`.

## Skills

`ctrl-shift-l` lists the skills of Claude Code, Codex and `.agents/skills`, yours and those of the repository that is
shown, with a button to read one and, for yours, to remove it. `orcxide skill list|add|remove` does the same from the
command line, and `orcxide skill install-cli` writes a skill that teaches the agents the commands of orcxide (a copy that you changed by hand is replaced only when you agree, or with `--force`).

## MCP servers

Servers listed in the configuration are handed to Claude Code and Codex when orcxide starts them; their own files are
not changed. `agents` and `directories` choose who gets one.

```toml
[[agents.mcp_servers]]
name = "docs"
url = "https://example.com/mcp"

[[agents.mcp_servers]]
name = "tracker"
command = "tracker-mcp"
env_vars = ["TRACKER_TOKEN"]   # names only; the values stay in the environment
agents = ["claude"]
directories = ["/home/me/work/app"]
```

`orcxide mcp list` shows these and what the agents have configured; `orcxide mcp import NAME` prints one of theirs
in this form.

## Automations

`orcxide automation add` gives a prompt to an agent on a schedule written as the five fields of cron, in a
workspace, with an optional command that has to succeed first. The daemon runs them while it lives; a run that could
not start within the grace time is written down as missed. `orcxide automation runs NAME` shows what happened. The
terminals of the runs are read with `orcxide terminal read`; they are not tabs of the window yet.

Instead of a schedule, `--on github:issue`, `github:pr` or `github:checks-failed` starts it for what is new in the
repository, asked every three minutes with `gh`. The agent is given the address, not the title or text. Events of
people who cannot write to the repository are ignored unless `--anyone` is given; think twice before giving it, as
whatever they wrote is then read by an agent on your machine.

`--on webhook` prints a `curl` command that starts it. The daemon listens on `127.0.0.1` only (port 47815, or
`ORCXIDE_WEBHOOK_PORT`) and asks for the secret; what a request carries is read only to check the sender's signature
and `where=`, and is not kept or given to the agent. How to reach it from elsewhere is up to you. The webhooks of a bot
are listed on its page, where their URL and key are copied, a signature is set, the key is rotated and they are
paused or deleted.

## Orchestration

`orcxide orchestration` has Orca's commands: an agent that coordinates creates a Run and its tasks, dispatches them to
agents in terminals once the tasks they depend on are completed, and gets their reports and questions as mail, which
it is told of when it is idle. `worker-start` opens an agent for a task, also in a new worktree; its terminal is closed
two minutes after it reports unless it is kept open. Decision gates block a task until they are resolved. `orcxide help orchestration` lists
the commands.

`orcxide skills get orchestration` prints the guide for agents. `orcxide skills install --all`, or the button on the
Skills page, puts the skills of orchestration, Linear, Jira and the command line where the agents look; one that was
changed by hand is only replaced when that is asked for.

A coordinator is told when a worker of Claude Code asks for permission, and can refuse with `deny`; with
`orchestration.coordinator_approvals` on it can also `approve`. The nesting limit (`orchestration.max_depth`, 4) and the
closing of finished workers (`orchestration.auto_release`, on) are settings too.

## GitHub

`ctrl-shift-u` lists the open pull requests, with the state of their checks, and the open issues of the repository that
is shown, asked with your `gh`. Each can be opened in the browser or be given a workspace; that of a pull request
starts from its commits. "Send feedback" writes the failed checks and review comments to a file and puts a line about
it into the input of the agent in the tab, for you to send. Comments of people without write access are left out.
"Show" reads an issue or pull request in the window: its text, the conversation and, of a pull request, the checks
and the changes. There you can comment, reply to a comment on a line, close and reopen, mark ready or draft, approve,
request changes and merge; "New issue" and "New pull request" make one. As in Orca, merging, closing or reopening a
pull request, and replacing or removing something are shown as they will be sent, with the `gh` command, and asked
about first; the rest is sent at once. A text stays in its field until it is sent. Runs of Actions are listed too. The list is filtered by kind, state, whose
they are and a search of GitHub, and paged.
`orcxide github list|feedback|approve|merge` does the same from the command line.

For a repository whose `origin` is on a host with `gitlab` in its name, the list shows its merge requests and issues,
asked with your `glab` and filtered and paged as those of GitHub, and "My Todos" lists your pending to-dos. "Show"
reads a merge request or issue in the window: its description, the conversation, the changed files and the pipeline,
with the log of a job and "Retry". There you can comment, reply, resolve a conversation, edit the title, description
and labels, close and reopen, mark ready, approve or take the approval back, and merge; "New issue" and "New merge
request" make one. Each of these is shown with its `glab` command and sent only when you agree.

On GitLab, Bitbucket, Gitea and Azure DevOps too, a card shows the merge or pull request of its branch with a mark of
its checks, and the Checks panel shows it with its checks, or makes one after you agree to what is shown. GitLab is
asked with your `glab`, the others with the tokens below.

## Repositories on SSH hosts

```toml
[[remotes]]
host = "box"
repository = "/srv/app"
forward = [3000]
```

"Start an agent" then offers a shell in that repository on the host, with its port 3000 reachable here while the shell is
open. `orcxide remote worktrees box` lists its worktrees, without asking for a password, so a key or an agent of SSH is
needed for that. The host needs a POSIX shell and git.

A terminal opened on a host lives in `orcxide-relay` there, so it goes on when the connection drops or the window is
closed, and is joined again. The relay is built beside orcxide and copied to `~/.orcxide-remote` on the host when a
terminal is opened; that one runs on Linux hosts of the same processor with a C library as new (`ORCXIDE_RELAY` names
a relay built otherwise). `scripts/build-relays.sh [TARGET...]` builds relays that are linked statically or are for
other systems, named `orcxide-relay-<system>-<processor>` beside orcxide, and each host is given the one for it.
The terminal button of a host lists what runs there and ends it, after asking.

A passphrase or password that `ssh` needs for *Connect*, *Test connection* or a clone is asked for in the window and
kept nowhere. The connections are shared and listed from the status bar, with connect and disconnect, and made again
when the window starts. A project is added by typing its path or by browsing the directories of the host.

The view of a workspace on a host edits and saves its files, stages, commits, discards and pushes; Ctrl+P and the search
work there as well. Nothing on the host is overwritten or discarded without asking.
A new workspace of a host starts from a branch of the host and can be a sparse checkout; what the `orca.yaml` of the
repository runs there is asked about first, and what it shares or copies is linked or copied.
A file or picture dropped or pasted into a terminal of a host is copied there, and its path on the host is typed.

`orcxide remote mount box` puts the repository under `~/orcxide/remotes/box/` with `sshfs` (to be installed, with a key or
an agent of SSH) and lists it, so that the files, diffs and search of the window work on it; `unmount` takes it away.
"Start an agent" also offers Claude Code and Codex of the host, run in the repository there.

Agents on a host say what they do, as agents here do: those that are started from the list and those typed into a shell
there. For that, orcxide puts a small command in `~/.orcxide-remote` and, unless the status hooks are turned off in the
settings, its hooks into the files of the agents of the host, as it does here.

The built-in browser of a workspace on a host goes through that host, so `localhost` and the names there are those of
the host; the sign beside the address says so. "SSH workspaces" in the Browser settings, or "Browse locally" where the
host does not allow forwarding, uses this computer instead.

## Proxy

`[network]` `proxy = "http://proxy.example:3128"`, with `no_proxy = [...]` for hosts reached directly, is given to the
window, to its terminals and to the programs it starts. A daemon that already runs keeps what it had until
`orcxide daemon restart`.

## SSH

The hosts of `~/.ssh/config` are offered with the agents (`ctrl-shift-a`); choosing one opens `ssh` to it in a new tab.
Workspaces and agents on other hosts are not there yet.

With `autosave = true` in the configuration, a file that is edited is saved a moment after the typing stops, without
running its formatter.

## Bots

A bot is an agent with files of its own that stay: `orcxide bot create triage` makes a home for it under
`~/.local/share/orcxide/bots/triage`, with `bot.toml` (which agent and model), `SOUL.md` (who it is) and `MEMORY.md`
(what it remembers). Edit them with any editor. Every chat that starts in the home is told both;
`orcxide bot start triage "Sort the new issues"` starts one. `orcxide bot remove triage` takes the bot off the list and
leaves its folder.

The window lists them above the projects, under Bots. A click opens the home of a bot and its chat; `+` makes one. A right click renames it, changes its
agent and model, or deletes it, which keeps its folder. An automation
made with `--cwd` set to the home of a bot runs as that bot.

## First start

The first window says which of git, Claude Code, Codex and `gh` are found, and the first keys.

## Profiles

`ORCXIDE_PROFILE=work orcxide` has a configuration, a list of repositories, a daemon and terminals of its own, apart from
those without a profile. The variable also chooses the profile of the commands.

## Install

After `cargo build --release`, `target/release/orcxide app install` puts the program in `~/.local/bin` and adds it to the
application menu. Running it from a newer build updates it, and `orcxide app uninstall` removes both.

## Settings

The Settings page lists the settings that can be changed in the window; typing finds one, and a press gives it the next value. It is
written to the configuration file, whose comments stay. The rest is edited in the file from there.

## Bitbucket, Gitea and Azure DevOps

`orcxide github list` and the Tasks page also list the open pull requests of a repository whose `origin` is on one of
these. A token is read from the environment (of the window, or of the shell) and stored nowhere; `curl` is needed.
The same tokens are used to read and make the pull request of a branch.

| Forge | Variables |
| --- | --- |
| Bitbucket | `ORCXIDE_BITBUCKET_ACCESS_TOKEN`, or `ORCXIDE_BITBUCKET_EMAIL` and `ORCXIDE_BITBUCKET_API_TOKEN` |
| Gitea | `ORCXIDE_GITEA_URL` (the address of the server) and `ORCXIDE_GITEA_TOKEN` |
| Azure DevOps | `ORCXIDE_AZURE_DEVOPS_TOKEN` (or `..._ACCESS_TOKEN`); `ORCXIDE_AZURE_DEVOPS_URL` for a server of your own |

## Linear and Jira

`orcxide tracker list` and the Tasks page show the open issues assigned to you. The window can move one to another
state and make a workspace for it; `orcxide tracker comment` and `title` change the rest; `curl` is needed.

Settings, Integrations says which services are connected and how much of the API budgets of GitHub and GitLab is
left. Linear and Jira can be connected there: the token is checked with the service and kept in `integrations.json` in
the data directory, readable by you only, and "Disconnect" removes it. A token in the environment comes first and is
not stored. Settings, Tasks chooses which of GitHub, GitLab, Linear and Jira the Tasks view lists.

| Tracker | Variables |
| --- | --- |
| Linear | `ORCXIDE_LINEAR_API_KEY` |
| Jira | `ORCXIDE_JIRA_URL` (as `https://you.atlassian.net`), `ORCXIDE_JIRA_EMAIL` and `ORCXIDE_JIRA_API_TOKEN` |

## Language

`language = "ja"` shows the text of the window in Japanese; `"en"` is the default. What programs, git and the hosts say
stays as they say it, and so do the commands.

## Theme

`theme = "dark"` (the default), `"light"` or `"system"`, which follows the desktop. The terminal follows the theme;
colors that a program asks for by number or value stay.

## Keybindings

Settings, Shortcuts lists every shortcut that can be changed, by name or key. Click the keys of one and press the new
ones (Esc cancels); a key that another action has is refused and named. A second key can be added, and each can be
removed, disabled or put back. The changes work at once and are written to the settings file, which can be edited too:
a key, several of them, or an empty text for none.

```toml
[keybindings]
NewTab = "ctrl-alt-t"
HistoryBack = ["ctrl-alt-left", "alt-left"]
ShowTasks = ""
```

The names are OpenFile, ShowSettings, JumpTo, PreviousWorkspace, NextWorkspace, SelectWorkspace, HistoryBack,
HistoryForward, ToggleSidebar, ToggleBoard, ToggleDashboard (no key unless set), ShowTasks, ShowFiles, SearchText, ShowDiff, StartAgent, ResumeSession,
ShowActivity, ShowAutomations, ShowBrowser, ShowSkills, OpenExternally, NewTab, ReopenClosedTab, NextTabSameType,
PreviousTabSameType, NextTab, PreviousTab, PreviousRecentTab, NextTerminalTab, PreviousTerminalTab, SelectTab, Save,
ExplorerCopyPath, ExplorerCopyRelativePath, ExplorerDelete, CopyTerminalSelection, PasteIntoTerminal, SearchTerminal,
NextPane, PreviousPane, ZoomPane, ClosePane, SplitRight, SplitDown and ToggleChat. SelectWorkspace and SelectTab are
written with the first digit and take the nine. `shortcut_priority = "terminal-first"` leaves the other keys to the
program of a terminal.

## Checkpoints

`orcxide reference add <url>... --worktree active` links issues and reviews to a workspace, several of them; its card
shows each, and `reference list`, `remove` and `find` read and change them.

In a workspace, `orcxide worktree set --comment "tests pass" --status in-review` writes what the window shows about it.
Agents started from the list find the program in `$ORCXIDE_CLI`.

## Files

Ctrl+Shift+E shows the files of the workspace and gives them the keys. A right click, or Shift+F10 on the chosen one,
opens a menu: new file, new folder, copy path, duplicate, rename, delete. Enter renames, Delete deletes after asking
(to the trash of the desktop), the arrows move and fold, Space opens, Alt+Shift+C copies the path and
Ctrl+Alt+Shift+C the relative one. Nothing that is there is overwritten.

## Changes

Ctrl+Shift+G shows the changed files of the workspace and the diff of each: against the last commit, or against the
point where its branch left the one it was made from. A click on a line writes a note on it, on several lines when
they are selected or with Shift+click on another line; Shift+Enter starts a new line of the note and Enter keeps it.
Notes stay, in `~/.local/share/orcxide/review-notes.json`, until they are sent to the agent of the workspace in one
message, deleted (✕, or "Clear notes…", which asks first) or their worktree is removed, which the question names.
The cleanup rules leave a worktree with notes. ✎ changes one and "Copy notes" copies them as they would be sent.

A diff has syntax colors and marks the words that changed in a line. It is shown in one column or side by side (the
button above it, or `side_by_side_diff = true` in the settings), and "View all" shows those of all changed files one
after the other. Text is selected by dragging and copied with Ctrl+C; a click on a line starts a note on it.

The same view stages files, commits or amends, pulls (only when no merge is needed), pushes (never forced) and switches
or creates branches. The changes of a file, or of all files, are discarded after a question that names what is lost.

"Draft message" and "Draft PR" ask an agent once (`claude -p`, or else `codex exec`) to write from what is staged or
what the branch has committed. The draft is yours to edit; nothing is committed or opened by it.

```toml
[drafts]
# command = ["claude", "-p", "--model", "haiku"]
# attribution = "Drafted with an agent"   # nothing is added unless set
recipes = { commit = "Write a commit message in Japanese for the change below." }
# repositories."/home/me/project".pull_request = "…"
```

Ctrl+Shift+F searches the text of the files of the workspace; a click opens the match in the editor of the window at
its line.

Ctrl+Shift+E shows the files of the workspace as a tree, marked with their git status; a click opens a file in the
window: text in an editor (Ctrl+S saves, Ctrl+F searches), images as images, and Markdown, HTML and notebooks also as a
preview; Blame shows who wrote each line.

"Table of Contents" over a Markdown preview lists its headings (levels 1 to 5) beside it: a click scrolls to one, ▾
folds what is under it, and H1 to H5 fold down to a level.
A double click on a part of the preview edits its source in a field under it, and a check box of a task list is
ticked there; Ctrl+S saves, as in the source.

Each file has a tab beside those of the terminals, with • while it has changes that are not saved. A click in the tree
opens a preview, whose tab (in italics) the next preview takes over; typing into it or a double click keeps it. Closing
a tab (×, Ctrl+W, or its menu: Close, Close Others, Close All) asks first when there are unsaved changes, and so
does closing the window, one file after the other. A formatter runs on each save when one is set for the extension:

```toml
[formatters]
rs = ["rustfmt", "--edition", "2024"]
```

"Open in external editor" opens the workspace, and ↗ in the tree a file or directory, in the editor outside:

```toml
external_editor = ["code"]
```

## Jump and open

Ctrl+K lists the workspaces (the last used first) and the tabs, and can make a worktree from what you typed.
Ctrl+P finds a file of the workspace and opens it in the editor of the window; `name:line` or
`name:line:column` puts the cursor there. "Open in $EDITOR" over a file opens it in a terminal tab instead.

## Managed configuration

An administrator of a machine can put settings in `/etc/orcxide/managed.toml`, in the format of the configuration below.
What is set there stands over what a user sets; the rest stays with the user. It is not a boundary against a user who
builds or runs another program.

## Settings

`$XDG_CONFIG_HOME/orcxide/config.toml` (`~/.config/orcxide/config.toml`), all optional:

```toml
[font]
family = "DejaVu Sans Mono"   # the monospace font of the theme when absent
fallbacks = ["Symbols Nerd Font Mono", "Noto Color Emoji"]
size = 14
line_height = 1.35
```

The window looks for a newer release on start and once a day, and says which version is there; it downloads and
installs nothing. To stop it, or to check only when asked in the settings:

```toml
[updates]
check_automatically = false
```

```toml
[cleanup]
enabled = false
idle_days = 30
delete_ignored = true    # whether the rules may delete ignored files, as `.env` or build output

# For one repository only.
[cleanup.repositories."/path/to/repository"]
enabled = true
idle_days = 7
```
