# Decisions

## D1: GPUI through `gpui-kit`, Wayland only for now

- The one dependency is [`gpui-kit`](https://crates.io/crates/gpui-kit) 1.1.0, which pins matching versions of `gpui`
  (0.3.0), `gpui_platform` and the component library `gpui-component`. The components (text input, later the dock layout
  and lists) are what we would otherwise write ourselves.
- Its default features are off, to leave out `x11`: Wayland is the first-class platform, and X11 comes with the
  milestone for other platforms.

## D2: Japanese input works with the standard text input

Checked on 2026-12-22 with COSMIC (cosmic-comp 1.0.0), fcitx5 and Mozc, over `zwp_text_input_v3`, in a
`gpui-component` text input:

- The preedit text is shown, underlined, in the field.
- The candidate window opens at the cursor.
- The chosen candidate is committed into the field.

To keep in mind:

- The value of the input includes the preedit text while it is being composed.
- **Not checked:** moving between clauses, other compositors and input methods, scaled outputs.
- **Not checked, and the main remaining risk:** an element of our own, such as the terminal, has to implement GPUI's input
  handler itself. This result covers the component's text input only.

## D3: `alacritty_terminal` is the terminal emulation core

Compared on 2026-12-23, from what the crates and their documents say; no candidate was benchmarked.

- **`alacritty_terminal` 0.26.0** (chosen): a Rust library that includes the PTY and its event loop, so it needs nothing
  outside Cargo to build.
- **`libghostty-vt`** (through `libghostty-rs` 0.2.2): the core of Ghostty. It needs an installed `libghostty-vt`, or
  Zig to build the vendored sources, and it has no PTY. Both make building and packaging harder.
- **GPUI terminal components** (`gpui-terminal`, `gpui-libghostty` and others): each brings its own widget. We want the
  sessions apart from the user interface, so that they can later run in a background process. Not evaluated in depth.

The types of `alacritty_terminal` do not appear in the public interface of `orcxide-terminal`, so the core can be
replaced behind it.

## D4: views are tested in GPUI's window without a display

The `test-support` feature of GPUI opens a window that is never shown, and simulates keys and text. The tests of the
terminal pane run a real program in a real PTY behind it. They cover what our code does with keys and with the calls of
an input method. They do not cover what the compositor and the input method really send, nor how the screen looks:
those need a person at a screen.

## D5: tab and pane keys

Orca's defaults on Linux (#346): Ctrl+T, Ctrl+W, Ctrl+B, Ctrl+K and Ctrl+P too, which shells and editors use. A
shortcut wins over the terminal, and the setting "Terminal shortcuts" turns that round (`shortcut_priority`), as in
Orca; it replaces the earlier choice of asking for Shift. A key that the settings file already gives to another action
stays with it. Since #631 the search of files is on Ctrl+Shift+F, the search in a terminal on Ctrl+F, the chat on
Ctrl+Shift+J or Ctrl+Shift+F11, a new browser tab on Ctrl+Shift+B, a new and an opened Markdown tab on Ctrl+Shift+M
and Ctrl+Shift+O, and F11 fills the screen; Ctrl+Shift+A selects all of a terminal. As in Orca, the settings, the
tasks, starting an agent, resuming a session, the skills, the external editor, the board, the activity and the
automations have no key. Where no terminal or page
is in front, Ctrl+=, Ctrl+- and Ctrl+0 zoom the window. Showing the status bar has no key, as in Orca: it is in the
Appearance settings.
Pane focus is on Ctrl+brackets as in Orca (Ctrl+Alt+brackets are Orca's tabs of
the same kind, #346); with one pane the terminal keeps them, so Ctrl+[ stays its Escape there. Editable keys come with the settings (M10). The layout of the panes is our own tree; the dragging of their borders is
`gpui-component`'s resizable group.

## D6: the daemon owns the repositories

Windows come and go; the daemon is one for each user, so it keeps the list of repositories and runs `git`. Without a
daemon the window does the same itself, through the same crate (`orcxide-core`). `git` is run as a program, not linked
as a library: it is what the user has configured, with their credentials and hooks. Branches are only deleted with
`git branch -d`, so that commits are never thrown away without the user doing it.

## D7: commands of a repository need the user's consent

`orca.yaml` arrives with a clone, so its commands are shown first and run only once accepted; the accepted text is
remembered for each repository, and changed commands are asked about again. YAML is read with `serde-saphyr`
(MIT OR Apache-2.0), because `serde_yaml` is deprecated.

## D8: jump and quick open

The keys are Orca's Ctrl+K and Ctrl+P (D5). A file that is found opens in the
editor of the window (#295; before, in `$VISUAL` or `$EDITOR`). The ranking is our own few lines; a fuzzy matching library can
replace it if large repositories show that it is needed.

As in Orca, quick open lists first the files of the workspace that were shown, the last first, of those that fit what
is typed. 100 are kept for each of the 64 workspaces used last, per SSH host, in `quick-open-history.json` beside the
registry. Orca also asks the host about recent files that a capped listing left out; the listing here is not capped.

## D9: agents have full access unless told otherwise

The catalog, the choices of the permission and their flags are ported from Orca, and so is the default (#645): every
agent is started with full access, unless `agents.permissions` or its own `permissions` says `auto`, `ask`,
`accept-edits` or `own` (no flag: what the agent's own settings say; `manual` and `yolo` of older files are `own` and
`full-access`). An agent without a flag for the choice is started without one. Where the command or the arguments that
the user gave already set the permission, those are used and none is added. As in Orca's catalog, Command Code and Muse
are started with the flag that skips their trust prompt (`--trust`, `--trust-workspace`), and Claude Code on an SSH
host that signs in as root is started without `--dangerously-skip-permissions`, which it refuses there. The same is done on this computer when orcxide runs as root, as in Orca.

## D10: the files of the agents are written only for their status hooks

MCP servers are handed to an agent on its command line, and what its own files hold is only listed or printed as
configuration of orcxide. A tool that edits those files can break them for every other use of the agent. Skills are
directories of their own, added and removed only when asked, and never written over.

The other exception is the hooks that report what an agent does. An agent typed into a shell gets no command line from
orcxide, and many agents take hooks from their files alone, so orcxide does as Orca does: at the start of the window
it adds hooks to the files of the agents found on `PATH`. `[agents] status_hooks`, on unless said otherwise, turns it
off, which takes them out again.

- Every hook runs one script, which does nothing without `ORCXIDE_STATUS` and never fails or decides anything.
- Only entries that run that script are changed. A file that cannot be read or parsed, or has something else where the
  hooks belong, is left as it is, and so is a plugin of the same name that does not say orcxide manages it.
- A file is replaced in one step, keeps its permissions and symbolic link, and its old content is kept in `<file>.bak`.
  It is not written when nothing changes, or when it changed since it was read.
- YAML is edited as text and checked to say nothing else than before.
- As in Orca, orcxide trusts its own hooks of `hooks.json` when it starts Codex, so that `/hooks` is not needed.
- A Claude Code started from orcxide has its hooks on the command line and sets `ORCXIDE_HOOKS_GIVEN`, so that the
  installed ones are silent. `ORCXIDE_AGENT` keeps an agent that another one runs as a tool from reporting.

## D11: automations run in the daemon, and take only little from outside

The daemon keeps the time, so that nothing depends on a window. A webhook listens on 127.0.0.1 only and asks for a
token. The body of a call is read, up to a limit, only to check its signature and "Only when"; it is not kept and never
reaches a prompt. From GitHub only the address of what happened goes into the prompt, and only what owners,
members and collaborators did counts, unless the automation says `--anyone`: text of a stranger must not become the
instructions of an agent.

## D12: no credentials are kept

GitHub and GitLab are asked through `gh` and `glab`, which keep their own logins. Review comments handed to an agent are
those of trusted people, and they are pasted without being sent.

## D13: what an administrator sets is laid over what the user sets

`/etc/orcxide/managed.toml` is merged over the configuration of the user, table by table. A mistake in the file of the
user does not drop it. It is a setting, not a boundary: a user can run another program.

## D14: X11 is built in, Wayland stays first

The `x11` feature of `gpui-kit` is on since M10. GPUI takes Wayland when the session has it. Only Wayland is tried out;
this replaces the "Wayland only" of D1.

## D15: remote repositories are mounted, their programs run over SSH

A repository on a host is put on this machine with `sshfs`, so that the parts that read files and run git work on it
without a second implementation; shells and agents run on the host with `ssh`. Nothing of orcxide is installed there.
git over the mount is slow for large repositories, and worktrees made on the host are not listed from the mount.

## D16: tokens of hosts come from the environment

For services with no command line client to borrow a sign-in from, orcxide reads a token from an environment variable
and stores nothing: no file of its own, no keyring. HTTP requests are made with `curl`, which gets the token on its
standard input, and a token is sent only to the official host or to the host whose address the user put in the
environment, never to one found in a repository alone.

## D17: the look is Orca's, the typeface is shipped

The window takes its colors, corner radius and terminal colors from Orca, so that someone who knows it feels at home;
its name and logo are not used. Geist is compiled into the program (about 500 kB), so that the window looks the same
whatever is installed. The terminal keeps the font of the configuration.

## Hooks of Codex

As in Orca, the hooks of orcxide are put into `hooks.json` of the Codex home that a start uses (that of an account
too) and their hashes into `hooks.state` of its `config.toml`, computed as Codex computes them; hooks of others are
not trusted. A start gets its hooks on the command line instead, like its `notify` command, when that cannot be done:
they are then heard only once the user has trusted them with `/hooks`. Not checked with a real Codex.

## Hooks of OpenCode

OpenCode 2 is heard through a small plugin, named in `OPENCODE_CONFIG_CONTENT` for one run and added to what the
user has there. Its windows share a server in the background, which does not have the environment of the terminal,
so orcxide starts it with `--standalone`. Which version is installed is asked with `--version` at every start.
OpenCode 1 has another form of plugin and is not heard.

## Asking the open window

The window listens on `window.sock` in the runtime directory, and looks at it once a second. `orcxide file open` is
what uses it.

One window runs for a profile, as in Orca (`acquireSingleInstanceLock`): it holds `window.lock` beside the socket.
Another `orcxide` tells it of itself and ends with success; the window comes to the front, also from the tray, and a
program given to the second launch (`orcxide PROGRAM ARGS...`) runs in a new tab of it. Its environment is not passed,
as Electron passes none. A window that holds the lock and does not answer is not replaced.

## The size of the window

As in Orca, `window.json` beside the registry keeps the size of the main window and whether it was maximized or full
screen; a first launch fills the display, and 600 by 400 is the smallest size. Wayland gives a window no say in where
it is, so only X11 gets the place back.

## Colors of tabs

"Tab Color" of the menu of a terminal tab offers Orca's ten choices; the dot beside the title is kept with the tab,
comes back with a closed one, and `defaultTabs` of `orca.yaml` may give one (`color: "#rgb"` or `"#rrggbb"`, as Orca
reads it). Orca's row scrolls inside the menu; all swatches fit here.

## Vim keys

`vim = true` turns them on in the built-in editor. What a key does to the text is in `vim.rs`, apart from the window;
the window hears the keys before the editor does. Only what #214 names is there, with `a`, `A`, `o` and `u`: no
counts, no visual mode, no other commands after `:` than `:w`. A file is closed as without them.

## Linear and Jira

As for the other forges, a token is read from the environment (`ORCXIDE_LINEAR_API_KEY`; `ORCXIDE_JIRA_URL`,
`ORCXIDE_JIRA_EMAIL`, `ORCXIDE_JIRA_API_TOKEN`) and stored nowhere, or typed under Integrations (#552). Only the open issues assigned to the user are
listed, 50 of each. The window lists them, moves them, makes a workspace, and changes them on the page of an issue.

## The list of the issues of Jira

- As in Orca: "Assigned", "Reported", "All Open", "Done" and "Has Workspace"; a search by key, text or JQL, which
  shows the issues that have the words when Jira refuses it as JQL; a project; "Current sprint"; the statuses of the
  view; saved filters of the user's own; and the favourite filters of Jira.
- The views and the search stand in the list that also holds the issues of Linear and GitHub, not on a tab of Jira.
  What is searched for, the narrowing and the saved filters are kept in the file of the view of the tasks. Deleting a
  saved filter asks first.
- Orca keeps which Jira issue a workspace was made for; this does not, so "Has Workspace" takes the keys that the
  names of the branches of the workspaces begin with.
- The list of the projects and of the statuses are dropdown menus without a search field.
- "Board" puts the issues of Jira in the columns of the board of their project, when it has exactly one board and the
  issues shown are of one project; else in a column for each status. A card dragged into a column is moved by the
  change of status that leads there; with several, or when fields are required, it is asked. A column is dragged by
  its title to another place, or moved with the left and right arrows while the title has the focus, which is kept
  for the project. A person that a change
  of status requires is not collected, as in Orca: the dialog names the field, and the issue is changed in Jira.
- As in Orca, a menu chooses the columns of the list, and a press on a heading sorts by it. The key and the title are
  always shown. The sprint and the story points are fields that each site has under its own name: the fields of the
  site are asked for them only while one of the two is shown.

## The list of the issues of Linear

- As in Orca: "Issues" with the presets, "Projects" with a search, "Views" (the custom views of issues and of
  projects) and "Has Workspace". A project or a view that is opened lists what is in it, and "Back" leaves it. What
  was chosen of the four is kept.
- As in Orca, the issues are shown 36 to a page, and a page that was not read yet is read when it is asked for, up to
  216 issues. Of projects and views the first 36 are read, and the list says so when there are more. "Has Workspace"
  takes the identifiers that the names of the branches begin with, and reads 100 of them.
- A project opens on its overview: the text, the progress, the milestones, resources and latest update, and the
  status, health, priority, lead, dates, teams, members and labels. "Issues" lists its issues, from where "Back"
  returns to the overview. A new issue made while a project is open starts in it and in its first team. The dates
  are shown as Linear says them (Orca writes them as the language does), and the text as plain text, as in Orca.

## Viewers of #105

What another program can turn into pictures is shown as pictures, when the program is installed; none of it is linked
or shipped:

- a PDF: its pages, by `pdftoppm` of poppler-utils;
- a video that is not played in the window: a still of every five seconds of its first minute, by `ffmpeg`;
- a Mermaid diagram: the file as saved, in the Preview look, by `mmdc` of mermaid-cli.

Sound and video that are played in the window are in "The editor of files: audio and video".

## The frame of #202

The arrows are over the sidebar, not in a title row of their own. The age beside a workspace is when it was last
shown (`now` under a minute), kept with the layout of the window. The cup in the status bar shows only while the
machine is kept awake. A pane has a line with its title, split and close.

## Every setting in the window (#189)

What no switch or choice gives has a field in "All values", holding the value as the file would (inline TOML;
a bare text needs no quotes). Enter writes it, an empty field takes the key out, and a file that would not be
read is not written. One control for each kind of value, rather than a form for each table.

## SSH hosts in the window (#188)

A hook of an agent on a host writes its state to `$SSH_TTY` as a terminal title starting with
`orcxide-status:`, which the window takes instead of showing: nothing is installed on the host and no second
connection is made. `ssh` runs in a local loop that offers to connect again when it ends with 255; the agent or
shell on the host is started anew, and a conversation is continued with the resume of the agent. Worktrees are
asked of each host once a minute.

## Minimap and JSON schemas (#104)

The minimap is drawn by us beside the editor component, which has none: one short bar for a line, several lines to
a bar in a long file, a press puts the cursor there. A JSON file is checked against the schema its `$schema` names
when that is a file on this machine; nothing is fetched from the network.
## Histories in databases (#187)

OpenCode, OpenCode 2 and ZCode keep their sessions in SQLite (Devin, Hermes and Antigravity too). They are read with
`rusqlite` 0.44 (MIT), without its default features and with `bundled`: SQLite's own source is compiled in, so that
building and running need no `libsqlite3` of the system. The `sqlite3` program was the other way: many systems do not
have it, and it takes no bound values.

- A database is opened read-only and never made. A busy one is waited for 1.5 s; what could not be read is not
  remembered, so the next list reads it again.
- A session is known to the cache as `<database>#<id>`, with the time its row says and the number of its messages.
  Rows that are gone are removed from the cache.
- The compressed logs of DeepSeek Harness are unpacked with the `zstd` program. Without it they are not listed.

## Environments of workspaces (#142)

An environment is made by commands of the repository, not by providers that orcxide knows: the `orca.yaml` scripts
`setup` (made with the workspace), `suspend` and `resume` (from the workspace, or `orcxide worktree suspend|resume`)
and `archive` (removed with it). They are run only once the user accepted them. A provider that costs money is then
something the user writes into a script.

## Environments of workspaces (#142)

An environment is made by commands of the repository, not by providers that orcxide knows: the `orca.yaml` scripts
`setup` (made with the workspace), `suspend` and `resume` (from the workspace, or `orcxide worktree suspend|resume`)
and `archive` (removed with it). They are run only once the user accepted them. A provider that costs money is then
something the user writes into a script.

## Computer use (#164)

`orcxide computer` gives an agent the windows, a picture of the screen, keys and the pointer through the programs of
the compositor (`swaymsg` or `hyprctl`, `grim`, `wtype`, `wlrctl`), on sway and Hyprland only. It is off until the
user sets `[computer] enabled = true`: it is the whole desktop. There is no accessibility tree as in Orca; what a
window holds is read from the picture.

## Languages (#233)

The window is translated; the command line and the daemon stay English, as agents and scripts read them. What the
core says to a person is listed in `words.rs` of `orcxide-core`: the window puts it in its language when the core
makes it in the window, and reads an English message of the daemon back into its text and parts to do the same. Text
of `git`, of the system and of other programs stays as they said it. A test reads
the sources of the window and asks for a translation of everything in them that reads as words, also what is not
passed to `tr` at that place. A text of one word is not found by it. The language is one for the process, as texts
are also made away from the thread that draws.

The language is that of the system (`LC_ALL`, `LC_MESSAGES`, `LANG`) unless set. Chinese, Japanese and Korean are
given the Noto Sans CJK faces as fallbacks, the one of the locale first (#235).

`locales/<code>.json` holds one language each, with the English text as the key. Where Orca has the same English text,
its translation is taken; the others were written by a coding agent and no speaker of the language has read them
(#234). Texts with a count do not have plural forms.

## Browser control (#163)

`orcxide browser` drives a Chromium that it starts with a profile of its own, over the DevTools protocol on a port
that only this machine reaches; the browser and profile of the user are not touched. What can be pressed or filled
is numbered by a script in the page, and `click` and `fill` take that number.

A Chromium that orcxide starts, with a window or without, is the child of `orcxide __browser-guard`, which closes it
once nobody holds it (#641): Orca's browser ends with its app. A window holds it while it runs. Orca's commands need
its app; `orcxide browser` needs none, and terminals outlive the window, so a command holds the browser too: for the
leader of the terminal session it came from, found by walking up the processes to the first with a terminal, so that the
browser stays between the commands of an agent and ends with the terminal. A command with no terminal above it holds it
for ten minutes after the last one. The guard is told apart by `/proc`, so it is for Linux.

## Remote server (#141, #143)

orcxide opens no port. Other machines are reached over SSH. A server that devices pair with, and a web client, wait
for the permission to listen (#240).

## Browser view (#162)

GPUI has no web view. The browser view (`Ctrl+Shift+B`) shows the page of the Chromium that `orcxide browser`
drives, as a stream of its frames: a press on the picture presses on the page, a field types into it, and a picked
element hands its address, selector and markup to the agent of the workspace. An address without a scheme is completed by the rules of
Orca (`localhost:8000` is `http://`, a public name `https://`). What is typed into the address bar and is no address
is searched for with `[browser] search_engine` (Google unless set, as in Orca); `orcxide browser open` does not
search. A new tab opens `[browser] home_page`, and a site without a zoom of its own has `[browser] default_zoom`.
Profiles are directories of the browser, chosen with `[browser] profile`.

They are in `browser/` of the data directory, which only the user can read, so that logins outlast the session of the
desktop as Orca's do. A profile that an earlier orcxide left in the runtime directory is moved there at its first use,
once its browser has ended; it is removed there only when all of it has been copied. With `ORCXIDE_DATA_DIR` set and
`ORCXIDE_RUNTIME_DIR` not, it is only copied, as the other instances of that runtime directory use it too.

A snap Chromium writes under no hidden directory of the home directory, so for one (a command of `/snap/bin`, a link to
it, or a script that runs it) the profiles are under `~/snap/<name>/common/orcxide/`, apart for each data directory. A
profile found in the data or the runtime directory is moved there when it is first used. A profile stays with the snap:
after a change to a browser that is no snap, the data directory starts with profiles of its own.

A profile of the browser is a directory with its own cookies, logins, history and storage. Settings, Browser, lists them
under "Session & cookies": one is used by the whole window and `orcxide browser` (`browser.profile`), new ones are
called what was typed, and the default one cannot be removed. Orca chooses a profile for each tab; here a tab would need
a browser of its own, so that is not built. Removing a profile and clearing its cookies ask first and say what is lost.
"Import from your browser" (the ⋯ menu of a page, and "Import" on a profile) is Orca's dialog: the browsers and their
profiles that are found, the cookies of every site, of the site of the page or of chosen ones, and the browsing
history. "Exported file…" in it takes a CSV of passwords or a JSON file of cookies.

- Chrome, Edge, Brave, Chromium and Vivaldi are found where their packages, Flatpaks and snaps keep their data;
  Firefox profiles by `profiles.ini`. A browser and its profile are those Orca finds, without its macOS and Windows
  ones.
- A Chromium cookie is decrypted with the password that its browser keeps in the keyring (Secret Service, or KWallet),
  or with the secret of the desktop's portal. The keyring is asked over D-Bus, only once there is something to decrypt,
  and may ask the person to unlock it. What is read from it is held in memory, and neither written nor logged.
- A database is read from a copy, made in the directory of the profiles (which only the user can read) and removed.
- Cookies are written with `Storage.setCookies`, so the browser of the profile is started for it. Firefox's containers,
  partitions and the cookies of its running session are left out.
- The history of the other browser is merged into the one history of the address bar, without user names in addresses
  and without the Kagi token.
- Nothing is imported into the browser of an SSH host.
- Tried only with made-up browser data and a stand-in keyring. No real browser's data was read.

"Clear Google cookies…" takes out the cookies of `google.com` and below, partitioned ones too, by setting each again as
expired, and then asks the browser whether any is left. It asks first, as Orca's does. An import leaves out the cookies
that Google binds to a device, as Orca's does. The settings' search shows the profiles for Orca's words for them and
for the name of a profile. The clearing was tried on a real Chromium in a container with made-up cookies (the ignored
test `a_real_browser_loses_the_google_cookies_and_keeps_the_others`).

On a sign-in page (by Orca's rules of the address; where only the host says so, only with a field to sign in with),
the import of that site's cookies is offered from the browser profile of this computer that wrote them last, with
"Don’t ask" and "Not now". "Suggest importing logins on sign-in pages" turns it off. What was declined and when each
site was imported is in `browser-sign-in-import.json` of the data directory; clearing cookies forgets the imports and
removing a profile forgets both. Nothing is offered in the browser of an SSH host, nor on a page that `orcxide browser`
spoke to after the person last did something in the view. Finding out whether to offer reads the names and times of
cookies, never their values, and does not ask the keyring. The banner has no icon of the browser's brand. Tried with
made-up browser data; an import from the banner that succeeds was not tried against a real browser.

Orca's other settings of the browser are not built (#566):
- Passwords: the vault, the offer to save and the filling are not built.
- Extensions: see "Browser extensions".
- Site permissions: see "Site permissions".
- Browser identity: Orca takes the names of its own shell out of the user agent; an installed Chromium has none.
- Memory saver: not built; a tab that is closed to free memory would have to stay in the list without a page.

### Site permissions

The browser without a window refuses a site that asks for the camera, and the protocol tells nobody that it asked. So
a script that is put in every page has `getUserMedia`, the location, notifications, reading the clipboard, MIDI, window
management and idle detection wait for an answer: from what was remembered for the site, or else from a bar over the
page with "Block", "Allow" and a cross that declines this time, with Orca's words. The answer is told to the browser
(`Browser.setPermission`) before the page goes on, and kept in `orcxide-site-permissions.json` of the profile. As in
Orca, only a site that nobody on the way can pass for (HTTPS, this machine, local files) is asked about. Settings →
Browser → "Site permissions" lists them with the applications a site may open, each to be changed or asked again.

Not as in Orca: a page that keeps the browser's own function from before the script ran, or asks from a frame of
another site, is refused as before; the local network is not asked about; and the question is a bar that takes no key,
not a dialog.

A search of Kagi goes through its private session link when one is set ("Kagi private session link", shown while Kagi is
the search engine, typed masked). It is kept in the settings file as it is. Its token is taken out of every address of
Kagi that is shown or kept: the address bar, the history, the pages of a restart and what `orcxide browser` lists.

The page is given the size of the room of the view, so that nothing of the picture has to be scrolled by the window:
the wheel is the page's. What is asked while the browser works waits in order, and turns of the wheel that wait are
one turn (#312).

**The view is live**, as Orca's web view is: what a dev server reloads, what loads, moves or plays is seen as it
happens, and so are the address and the title of a page that changes them itself, and a tab that it opens or closes.

- The tab that is seen has a connection that streams its frames (`Page.startScreencast`), as JPEG of quality 90, at
  most thirty a second. Half a second after the last one, a picture without loss replaces it.
- The window asks for the next frame only once it has drawn the last: a window of which nothing is on a screen, and a
  view that is not shown, cost nothing more than the three frames that the browser sends unasked. A page that changes
  nothing sends none.
- Another connection that gave the page a size, as each command does, takes the size with it when it closes. The
  stream sees that in the size of the frames and gives its own again.
- Sound is not heard: it is the browser's, and a browser without a window plays none.
- **The browser has no window** (`--headless=new`), where before it had one on a desktop. A window of its own is not
  as Orca, and one of Wayland draws nothing while it is not on a screen, so its pages stood still. It says it is
  Chrome, not "HeadlessChrome". Each tab is a window of its own to the browser, so that all of them draw.
  `browser.window = true` in the configuration gives the browser its window back, for a sign-in that wants one; the view
  then stands still while that window is hidden.
- Measured in a container without a GPU, a debug build, a page of about 600×560, in percent of one core: a page that
  moves all the time, window 122 and browser 13; the same with a terminal in front, window 8 and browser 3; with the
  window on another workspace, window 2 and browser 5. A page that rests sends nothing: browser 0.1, and the window
  draws only what it draws anyway (the blinking of a cursor), 30 to 50 here, where software draws the picture each
  time. On a GPU and in a release build these are expected to be far lower; that was not measured.

While the page has the keyboard (after a press on it), keys are sent to it as key events, Tab among them; the
shortcuts of the window still come first. Alt with the arrows goes back and forward, Ctrl+L goes to the address, and
Ctrl+V inserts the clipboard of the desktop, Ctrl+T and Ctrl+W open and close a tab. An input method does not compose over the picture: what needs one is
written in the field over the page. Dragging selects, and Ctrl+C and Ctrl+X put what is selected on the clipboard of
the desktop, by the script of Orca, run in the page.

The tabs of the view are tabs of the browser, and each is of a workspace, as in Orca: the view and `orcxide browser`
see those of their own workspace, a tab that a page opens is of the workspace of that page, and closing the last tab of
a workspace leaves it an empty one. One browser holds them all, so that what is signed in to is so everywhere. Which
is whose is kept in `orcxide-tabs.json` of the profile and, for a restart, with the pages in the layout; the tabs of a
workspace whose directory is gone are taken by the one that looks next. A command takes the workspace it is given in,
or `--worktree <selector>`; `tab list --worktree all` lists the tabs of all of them.

`alert()`, `confirm()`, `prompt()` and the question before a page is left are shown over the picture (Enter accepts,
Escape refuses). Only a connection that listened when such a dialog opened can answer it, so each tab that is looked
at keeps one. A page whose dialog opened while nothing listened answers nothing until it is loaded again with Reload.
`orcxide browser` does not answer dialogs.

A field for files of a page opens the chooser of the desktop, as Orca's web view does, for files, several files or a
folder as the field asks; the person picks, and nothing is chosen for them. The connection that listens for dialogs
takes the chooser (`Page.setInterceptFileChooserDialog`), also that of frames of other sites. Only the page that is
looked at gets one: a press of `orcxide browser` on a field of a hidden tab does nothing, `upload` is its way. The
chooser does not filter by what the field accepts, as GPUI's has no filter, and pages that ask with
`showOpenFilePicker` are not served.

## Computer use on other desktops (#249)

Where the compositor is not sway or Hyprland, `orcxide computer` goes through `xdg-desktop-portal`: the Screenshot
portal for the picture, a RemoteDesktop session with a screen cast for keys and the pointer. A click names a point of
the picture; it is turned into a point of one stream with the layout of the outputs that Wayland gives. The portal
is spoken to with `zbus` directly: each command is a process of its own and needs no async runtime. The session
asks to persist, and the restore token, which serves once, is kept under `~/.local/state/orcxide` (mode 600) so that
the person is asked once (#250).

GNOME presses a key of the keyboard layout for each keysym, and drops one that no key has. The keymap of the seat is
read first, and `type` fails without typing anything when a character has no key. Typing any character there would need
the clipboard and the paste key of each application, which is not done.

## The title bar (#253)

GNOME draws no title bar for a Wayland window. Where the compositor grants no decorations of its own, the window draws
the title bar of `gpui-component`, which moves it and has its buttons.

## Plugins (#170)

A plugin of orcxide is a directory in `~/.config/orcxide/plugins` with a `plugin.toml`: commands that run in a
terminal, panels that show what a command prints as Markdown, and colors for the light or the dark theme
(`plugin_theme = "plugin/theme"`, read at start). Commands and panels are in the jump palette. `orcxide plugin enable`
shows the file and records it; a changed file counts as not enabled. As in Orca, a plugin can also name kinds of new
files (`[[new_files]]` with `title`, `extension` and an optional `template` of at most 256 KiB inside the plugin),
which the list to jump with and the button for a new tab make as `untitled<extension>`. There is no code that runs inside orcxide, and
plugins of Orca are not run: they are web pages, which need a web view.

## Asking before a workspace is removed (#263)

One dialog asks before something is thrown away. It names what goes, Escape and a button cancel it, and Cancel is the
button that Return presses until another one is chosen, but in the questions about discarding changes and closing a
pinned tab, whose button has the focus as in Orca. While it is open, the shortcuts of the window do nothing.

Removing a workspace lists, from `git status` and the window: uncommitted, untracked and ignored files, commits that
no branch holds (a detached `HEAD`; they are not lost: as in Orca they are put on a new branch,
`detached-<folder>-<commit>`, and a card says so), and the terminals and agents that are closed. The
button that removes waits until `git` has answered. As in Orca, agreeing also covers the uncommitted and untracked
files that were named, so `git worktree remove` is given `--force` then. It is `Removal::changes`, not
`Removal::force`, so that a failing archive script still stops the removal. A daemon from before this ignores the
field and refuses, after which "Remove anyway" asks again.

A workspace with a file that is not saved, in this window or another, is not removed at all: "Save or close N unsaved
files in {name} first", as in Orca, for one workspace, several, a parent with its children and the cleanup list, and
again just before `git` runs.

"Don't ask again" turns the question off, and the settings turn it on again. Every question of this kind asks until the
user says otherwise, and what would lose work that only orcxide holds is asked even then. Deleting a thread has the same
box and switch (`confirmations.threads`), on by default, as Orca's `skipDeleteThreadConfirm`.

## The cleanup list and its rules (#270)

Removing the chosen workspaces from the cleanup list asks first, with the same dialog, and names for each what a removal
from the sidebar names. The list still removes nothing with uncommitted or untracked changes: one that has got some since
the list was read is said to be kept, and `git worktree remove` is never given `--force` from here.

The rules run unasked, so they leave every workspace from which something would be lost: uncommitted or untracked files
(also those that `status.showUntrackedFiles=no` hides from git's own check), commits on no branch, open or sleeping
terminals and agents, running programs, an unsaved file of the editor.

Ignored files are the exception, as by Orca's default (`keepWhen: 'uncommitted'`): the rules delete them with the workspace, because builds leave ignored directories in
most repositories and the rules would otherwise find little to remove. A file that exists only there, as an `.env` or
local data, is lost with them. `cleanup.delete_ignored = false`, also per repository, keeps such workspaces, except
finished workspaces of bots, which go with their ignored files as in Orca; `cleanup.bot_workspaces = false` keeps those.
The list
names ignored files before it removes anything.

## Asking before a running terminal is closed (#264)

The × of a tab or a pane and Ctrl+W ask first when something runs there, and name it; an agent is named by the
name it was started with, whether it works or waits, as in Orca. A shell that only waits for a command closes at once.
A program that ends by itself closes its pane as before.

What runs is read from `/proc` by the window: the job in front of the terminal, as Orca's daemon judges by the
foreground process. Jobs in the background are not counted, so that helpers a shell keeps there (prompts, agents for
keys) do not make every terminal ask. For this the daemon now says which process it started (`process` in `Spawned`
and `Attached`). The field is optional, so the protocol version stays: with a daemon from before, what runs cannot be
told, and every close asks. "Don't ask again" (`confirmations.running`) is as Orca's.

## The window and unsaved changes (#265)

When the compositor or the title bar asks the window to close while the editor holds changes that are not saved, the
window stays and asks: Cancel, Don't Save or Save, as Orca does. Closing the last tab leaves the window on its landing
page (see "The landing page"), so it asks nothing. Save writes the file as autosave does, without the
formatter, and when that fails (the file changed on disk) the window stays and says why.

The window does not ask about running programs when it closes: the daemon keeps them.

## Files of the explorer (#278)

The menu, the keys (Enter renames, Delete deletes, Alt+Shift+C and Ctrl+Alt+Shift+C copy the path) and the names of
copies (`name copy.ext`, `name copy 2.ext`; files only) are those of Orca. New files, new folders and Duplicate have no
keys of their own; Shift+F10 or the Menu key opens the menu of the chosen row. A press on a row leaves the keys in the
explorer, so that they act on it; before, the editor took them.

- Unlike Orca, which moves local files to the trash at once, deleting always asks first and names the files of a
  folder. It goes to the trash of the desktop (the `trash` crate, MIT: the FreeDesktop one on Linux, and those of
  Windows and macOS later). When that fails, a second question offers to remove it for good. The question stays although
  Orca has none: nothing is deleted or overwritten in orcxide on a single press.
- Every name is taken relative to the workspace. `..`, absolute names, `.git`, and a link on the way that leads out are
  refused; a link itself is renamed, copied or deleted as a link.
- Nothing is overwritten: a taken name is an error, except where a drop offers to replace (see below). Renaming uses `renameat2` with
  `RENAME_NOREPLACE` (`rustix`), so that this holds against another program too; a file system without it is looked at
  first.
- Folders without a file are listed, so that a new folder is seen. They are found by walking the workspace, without
  `.git`, `node_modules`, `target` and `.venv`.
- Choosing several rows, undo and drag and drop came later: see "Dropping, moving and undoing in the explorer". Not
  built: revealing in a file manager.

## Discarding changes (#279)

The changes of orcxide are one list against the last commit, not Orca's lists of staged, unstaged and untracked files.
So discarding a file brings it back to the last commit, staged changes too, and deletes it when it is new, whether git
knows it or not. "Discard all" does that for every file. It is offered only for uncommitted changes, not in the
comparison of a branch.

- The question is made from `git status`, and exactly what it names is thrown away; a file that appears afterwards
  stays. Cancel is chosen first, unlike in Orca.
- Left as they are, and said so: conflicts, submodules whose changes a restore would not bring back (see
  "Submodules in the source control list") and repositories inside the workspace. A restore that would replace a
  directory or a file that is not named is refused.
- Deleted files are not moved to the trash: they are deleted by `git clean` and `git rm`, as in Orca. Ignored files
  are not touched.

## Submodules in the source control list (ported from Orca)

- A submodule that changed is a row of the uncommitted changes that unfolds to what is changed inside it: from the
  commit the workspace records to what is in the submodule. Under "Staged Changes" it is what the staged commit brings.
- What is inside is only looked at, as in Orca: nothing there can be staged or discarded from the workspace. An
  unstaged diff of a file inside can be edited.
- One row for each path, compared with the working tree, as the workspace's own list is. Orca lists what is staged and
  what is not inside a submodule as separate rows.
- A submodule that is not checked out is said to be so. It is not read: git would answer for the workspace around it.
- A submodule with only changes inside it has no "Stage": there is nothing git can take from outside. The row says
  to stage inside the submodule.
- "Discard" restores a submodule only when that brings something back: its directory was removed, or
  `submodule.recurse` is set and its work tree differs. The question names the changes inside that are lost.
- Not built: unfolding a submodule in the lists of commits and branches, and in the viewer of SSH hosts.

## The base, the branch and the first prompt of a new workspace (#280)

The dialog has "New branch" and "Existing branch". A new one starts from the base that is typed, else from the default
branch. An existing one is checked out as it is; one that only a remote has is made here and follows it, as Orca does.
The offered branches to check out leave aside those that a worktree already holds. A typed base is refused when the
name of the work is a branch that exists, as that branch would be checked out and the base left aside. Orca's one field
that searches branches, pull requests and issues at once is not built. The branches are read by the window itself, so
that the protocol of the daemon stays as it is.

The prompt goes to the agent as Orca gives it: on its command line where the agent takes it there, else pasted into it.
It is pasted once the program in front has asked for marked pastes and its screen has stayed the same for a while, and
never into the shell that is left when the agent ends; after half a minute the window says that it was not sent. Orca
reads signs of each agent's input box for this, which is not built. A prompt that starts with `-` is pasted to the
agents that would read it as an option. Ctrl+Enter in the prompt creates the workspace; Enter starts a new line.

## Cloning a URL and creating a repository (#281)

The dialog that adds a project also clones a URL or creates a repository, in `~/orcxide/projects` unless another folder
is chosen. As in Orca, a clone is made beside its place and moved there when complete, a folder that holds anything is
never written into, and a new repository gets an empty first commit, without which no worktree can be made. A URL that
starts with `-` is refused, and `git clone` is given `--`. Nobody can answer a question of the clone: `git` does not ask,
and `ssh` is run with `BatchMode=yes` unless the user says how it is run (`GIT_SSH_COMMAND`, `GIT_SSH`,
`core.sshCommand`). Closing the dialog stops the clone, with what it started. The window does both itself and then asks
for the repository to be added, so the protocol of the daemon stays as it is. The phase and percent that
`git clone --progress` says are shown with a bar, as in Orca.

## Links of the terminal and its menu (#276)

A link is underlined under the pointer and opened with Ctrl+click, as in Orca, also when the program takes the
mouse. A word is a link to a file only when that file is there: relative names are seen from the directory of the
process that was started in the terminal, or from the root of its repository for the `a/` and `b/` of a diff.
Absolute and `~/` names are opened too, as Orca does. The reading is a small part of Orca's: a name with spaces is
found only between quotes, a path wrapped by the program itself (rather than by the terminal) is not put together,
and a folder is not a link. The names of a host behind SSH are not asked there.

A right click opens the menu unless the program asked for the mouse; with Shift it opens all the same, and Shift+F10
opens it from the keyboard. It has what the issue names (copy, paste, split, close), not the rest of Orca's.

## Tabs (#277)

A tab is moved by dragging it, renamed with a double click or from its menu, and the row scrolls with the wheel when
the tabs do not fit, keeping the one that is chosen in view. A name that the user gave is kept beside the name an
agent was started with, which is still the one the questions about closing use; an empty name gives it back.

As in Orca, a tab that is reopened is a new shell where the old one was, with the name the user gave and at its old
place: not its process, its screen, its splits or its agent, which the list of past sessions continues. Ten are kept
for each workspace while the window lives, and only those the user closed. The key is Orca's Ctrl+Shift+T (D5).

## Issues and pull requests in the window (#298)

"Show" opens one in place of the list: its text, the conversation with the comments on lines, and of a pull request the
checks and the changed files, read with `gh` as Orca reads them. Which repository is meant is read from the address of
the item and given to `gh` with `--repo`, so that what is shown is what is later written to. Merge requests of GitLab
and the other forges are still only listed.

Titles and texts are written by whoever can write on GitHub. Control characters and the marks that turn the direction
of text are taken out. Markdown is drawn, and only addresses of the web are opened. Pictures are as in "Pictures and
avatars of what others wrote". Every page of the comments on lines is read. A comment on a range of lines is shown with both of its ends, as
`path:10-12`.

Writing: comments, replies to a thread on a line, closing and reopening (an issue as completed or not planned),
ready and draft, approving, requesting changes, merging, and new issues and pull requests. As in Orca, merging and
closing or reopening a pull request are asked about first, and so is what replaces or removes something (a new title or
description, a label, assignee or reviewer taken away); the question shows the repository, the number, the whole text
and the `gh` command that would run, and Cancel is chosen at the start. Everything else is sent at once. A merge is held to the commit that was shown
(`--match-head-commit`), with the method the repository has as its default unless another is chosen. One thing is sent
at a time, and the field a text was typed in keeps it until it was sent, also over another item or another page, but not
over closing the window. A new pull request is of the branch of the workspace, which is pushed first, without force,
when it has not been (#642); the question says so. Its description starts with the template of the repository, unless
that is a link that leads out of it. A thread is resolved
on the Checks panel, as in Orca, not on this page. A pull request is opened in the repository of `origin`, with the
branch as its head, which is what Orca does: neither opens one from a fork in the repository it was forked from.

The page of an item also changes it (#642): the title and the description, its labels, assignees and reviewers, the
reactions to the description, comments and reviews, a comment on a line of the change, and the way it is merged (one
the repository allows). What is replaced is shown whole in its question. Labels,
assignees and reviewers are chosen from menus and given one at a time with `gh pr edit` or `gh issue edit`; reactions
and comments on lines go through `gh api`. A menu offers only what GitHub told: the labels (at most 200) and those who
can be assigned (the first 100), who are also offered as reviewers; teams cannot be asked. A comment is on the line
that is clicked, or with the "+" of the gutter on the lines that are selected. A comment under a line has its reactions
like any other.

Filtering: pull requests and issues or one of them; open, closed, merged or any state; anyone's, created by or
assigned to the user, or waiting for their review; and a text for the search of GitHub, sent with Enter. `gh` is asked
as Orca asks it, with `--search` and newest first. A page holds 36 of each kind, as in Orca. There is Previous and
Next, not Orca's numbered pages, which take counting all that match. Runs of Actions come with the unfiltered first
page only. The filter is kept while the window lives. Lists of GitLab and the other forges, and of Linear and Jira,
are not filtered. Not built: filters by label and author as menus (their qualifiers can be typed), a default view that
is saved, and a list over several repositories.

The list is also narrowed by author and labels (#642): `author:` and `label:` of the search of GitHub,
`author_username` and `labels` of GitLab. The menus offer the labels of the repository (at most 200), those who can be
assigned, who opened what is listed and `@me`. "Set as default view" keeps kind, state, whose, author and labels, and
the chosen repositories are kept as they are chosen, both in `tasks-view.json` in the data directory. As in Orca, the
list starts with all repositories. Several repositories are listed one after the
other, a page of each, with the name of the repository on each row; what is not about one item (new issue, to-dos) is
done for the first. Where a list of GitHub has more than one page, GitHub is asked to count what matches (the search
gives at most 1000) and the pages are numbered; with several repositories the longest counts. GitLab keeps Previous
and Next. Linear and Jira are listed by the presets of Orca: assigned, reported, all open and done; their searches and
the filters of status, team and project are not built.

## Buttons for agents and the notification that leads to its tab (#292)

As in Orca, the button for a new tab opens a menu: a terminal, the installed agents, and the list that also updates
and installs them. Past sessions have their button among the views of the right sidebar. The chat is entered from the
pane of the agent (the first one of its tab) or the menu of its tab, and left with "Show terminal".

A notification is shown with `notify-send --action=default=Show`, which waits and prints the name of the action when
the notification is clicked; a thread of its own waits for each. A `notify-send` without actions shows the
notification as before. Bringing the window itself to the front is asked of the compositor, which on Wayland may only
mark it as wanting attention.

## The field of the chat and the questions of an agent (#293)

As in Orca, the chat only writes into the terminal of the agent. A message is pasted and the return follows half a
second later, so that it is not taken as part of the paste. A pasted path of a picture is how a terminal agent gets
the picture, so each is pasted by itself before the text; other files are named in the message, with `@` where the
path needs no quoting. A picture from the clipboard is kept in the runtime directory until the machine shuts down. A
command of Codex is typed key by key, since a paste of it is read as words; a command that opens a screen of the
terminal brings the terminal back.

The commands are those Orca writes down, for Claude Code and Codex, with its translations, and for Claude Code the
custom commands of `.claude/commands` and of the plugins that are on.

A question of Claude Code is read from the input of its `PreToolUse` hook, which also reports it as waiting; that of
Codex (`request_user_input`) from its session. The answer is given with the keys that its selector takes, a second
apart. Which keys those are depends on the version of the agent; they are Orca's.

As in Orca, hidden characters (Unicode tags, characters of no width, controls of the direction, stray variation
selectors, control characters) are taken out of what is pasted or typed into the field of the chat and into the
field of an answer, of what is put there by the program (a quote, a card, a prompt that was not sent) and nothing else
of the draft, and a line says how many of which were taken. A message that waits and is edited was cleaned when it was
typed.

## The history of sessions (#294)

The clock of the right sidebar shows the past sessions as Orca's history does: only those of the directory of the
workspace at first, "All" for the others, a filter by agent, and a field whose words must each be in the title, the
directory or what was said. A row says how long ago the session was (the date and time on hover) and the last thing
that was said; clicking it resumes it. Ctrl+Shift+H keeps the list in the middle, with the same two. The preview is
kept in the cache of sessions, which is therefore read anew once. Not built from Orca: its grouping by project and
sort orders, the details of a row with several turns, `repo:` and `path:` in the filter, and deleting a session.

## Files in tabs (#295)

As in Orca, each open file has a tab in the row of the workspace it was opened in, a click in the explorer opens a
preview that the next one replaces, and what closes a file with unsaved changes asks about one file at a time, where
Cancel keeps it and all that follow. One file has one tab: opening it from another workspace moves the tab there, so
that two editors never hold different texts of it. A tab that is shown again reads its file again when nothing was
typed and the disk has changed.

Other than in Orca, the file tabs come after the terminal tabs and are not dragged among them: terminal tabs are what
the daemon keeps, and file tabs are of the window only. They are not brought back by the next window, and "Reopen Closed
Tab" is of terminals. While files are open, closing the last terminal leaves the window.

## Files and pictures given to a terminal (#296)

As Orca: a dropped path is quoted for a POSIX shell, a picture among them is pasted with backslashes instead (what
Claude Code and Codex read), a pasted picture becomes a file in the temporary directory whose path is pasted, and one
folder at a time is dropped on the sidebar. Other than Orca, a paste is marked as one only when the program asked for
that, as for text; the file is only its owner's; and a folder is added without the dialog of Orca. A clipboard with
text in it is pasted as text, also when it holds a picture too: GPUI reads one of them.

## The diff view (#297)

The view is the `Diff` of gpui-component, which has both layouts, the colors of syntax and of changed words, one
virtual list for many files, and selecting and copying; orcxide only gives it the patches of git. As in Orca, one column
is the default, and the choice is kept in the settings. All of a file is in its patch, so that unchanged lines can be
unfolded; a file of more than 5000 lines has three lines around each change, and "View all" stops at 40000 lines of
patches and says how many files it left out. Other than Orca, whose diffs can be edited, these are only read, and there
is no switch for wrapping long lines.

## Agents typed into a shell (#311)

Every terminal of the window gets a file to report in (`ORCXIDE_STATUS`), so the hooks of an agent reach the tab
also when it was typed into a shell. Once a second the program that leads the job in front of each such terminal is
read from `/proc`, and recognised by its command line, as Orca does: by the name of the program, or for `node`,
`python` and shells by the script they run. A recognised agent gives the tab its name and a status until it leaves
the foreground. The daemon passes the variables on; one from before this leaves them out, and nothing is heard from
its terminals until it is restarted. Terminals made with `orcxide terminal create` get no file.

An agent for which Orca has no hooks (such as Aider, Goose or Crush) is heard through the title of its terminal, when
it gives one a sign: a spinner or one of Gemini CLI's glyphs, or "action required", "working" or "ready" beside its
name. Its turn is done when the title is at rest after that. An agent with hooks is never judged by its title.

## Menus of the sidebar (#310)

The entries of a right click and their order are Orca's, for what orcxide has. "Sleep" closes the terminals of the workspace, asking first as closing
them does when something runs in them, and keeps each agent's session to continue it from the list of agents. "Remove
Project" is asked about with Orca's wording (#633). As in Orca, its terminals are closed with it; the question names each
terminal and agent and each file with unsaved changes, and one that was opened after the question was asked brings the
question up again. The files of the project stay on disk.

A right click on the row of an agent offers Orca's "Open", "Mark Read" or "Mark Unread" once a turn is over or asks
something, "Copy ID", "Dismiss agent" and, one step further, the menu of the workspace without what removes it (#633).
"Copy ID" copies the handle that the command line names the terminal by (`term_N`), not Orca's block of tab and kind; a
subagent has none. A dismissed row comes back when the state of its agent changes; the dashboard and the activity page
still show the agent. The row of a subagent or a worker has no "Dismiss agent".

Several workspaces are picked as in Orca (#633): Ctrl adds or takes one, Shift takes all from the last one, a plain click
picks and shows one, and a press outside the sidebar lets go. A right click on one of several offers "Sleep N
Workspaces", "Delete N Workspaces", "Move to Status" and the entries for windows; dragging one of them in the manual order
takes all. "Delete" asks once, naming for each worktree its changed, untracked and ignored files, terminals, unsaved files,
review notes and chats, and those that stay (primary checkouts and folders). Only changes that the question names are
thrown away, branches are deleted only when merged, and with a terminal or unsaved file since the question it is asked
again. Nothing is forced, and an archive script that was not accepted yet keeps its worktree and is reported: removing
that one alone asks to accept it. There is no rectangle of selection.

"Hide popped-out workspaces" is among the filters of the main window. "Reveal current" is on the rail, above the board's
button, while the list of workspaces is in front, as in Orca with its rail on (#633); a page such as Tasks or Settings
takes it away with the list. It
unfolds the group of the shown workspace and scrolls to it; when filters leave it out, it asks first ("Adjust &
reveal" or "Keep filters", as Orca), and lifts only the filters that hide it. A workspace row can be dragged in any
order: a drop while sorted otherwise makes the order manual, starting from what was seen, and a card offers "Back to"
the former sort for eight seconds. For the home of a bot
it only unfolds the section of the bots, without scrolling in it or lighting the row, and for a workspace of a hidden
project it opens "Hidden projects" rather than showing the project unasked. Orca's button also
says why it is off in cases that do not arise here.

## Nested workspaces (#634)

As in Orca, a workspace can be nested under another, also one of another repository: "Parent & Children" in its menu has
"New Child Worktree...", "Set Parent Worktree..." (a searchable list of those that would not make a loop), "Open Parent
Worktree" and "Remove from Parent". A child is listed under its parent, in the group (project, status, pull request or
Pinned) of the one at the top; a mark on the parent folds its children away. A parent that is hidden or filtered out
leaves its children as top ones. The link is kept with what the user says about the child (`parent` in the registry),
by path: Orca also keeps an id of each instance of a worktree, orcxide drops the links instead when a worktree is
removed or another is made at its path. A worktree that was removed and made again by other programs, both while
nothing of orcxide was watching, keeps them.

Removing a workspace with others nested under it always asks, also where confirmations are off, and names for each what
is lost. "Delete all" removes them deepest first, and leaves what holds one that could not be removed. "Keep children"
removes only the one asked about; those right under it become top ones. It is not offered when a child's folder lies
inside the parent's. Orca has a checkbox for this, and lets one review each row folded; here both are buttons and the
rows are all listed. "Sleep" of a parent offers "This Workspace" and "With Descendants (N)".

The command line has Orca's `--parent-worktree` and `--no-parent`, of `worktree create` and `worktree set`, and
reports `parentWorktreeId` and `childWorktreeIds`. A worktree made inside another is nested under it, so `worker-start
--worktree new-child` makes a child and `new-top-level` does not. Orca also infers the parent from its environment
variables, the calling terminal and the task of an orchestration; orcxide goes by the directory alone.

A row dropped onto the middle of another is nested under it, with the other picked rows, where that makes no loop;
at its edges the drop stays a reorder.

Not ported: parents on other machines, the "Nest under" picker of the dialog of
a new workspace (the menu entry names the parent, and the dialog can only take it back), and a toggle by key.

## Groups of projects (#634)

As in Orca, "Project Group" in the menu of a project or workspace makes a group of it, moves it to another or takes it
out. Grouped by project, the sidebar lists the projects of a group together under its name, which folds them away and
has "Rename group" and "Delete group"; deleting asks first, and the projects stay unless the question is told otherwise. A group is kept as what its projects
say (`group` in their settings in the registry), so one without projects is gone. With the projects ordered by hand,
the heading of a group is dragged to move it with its projects; a project is not dragged into a group, as in Orca.
Missing: groups within groups, and groups for projects of hosts. An older daemon reads a change without the group, or
without the parent of a workspace, and says it made it: the list is read back, and the user is told to end that daemon.

## Projects with several repositories (#897)

As in Orca, a project can have more repositories and folders than the one it is, and a new workspace of it is then a
task folder: `<workspaces>/<project>/<name>` with a worktree of each repository, all on one branch name. The members
are kept in the `settings` of the project, by their paths, and each made task folder is recorded in the registry; that
record, not the `.orca-task-folder.json` written at the root, is what orcxide goes by. A project that is a repository
keeps its own checkout inside the folder as the workspace; for a project that is a folder, the root is the workspace,
and the loose files of the folder are linked into it. Terminals, agents, the file explorer and past sessions start at
the root. The dialog of a new workspace has "Repos", to leave repositories out and to name where each starts.

Removing is blocked while any repository has uncommitted or untracked files, unless it is forced after a refusal; the
question names the files of each, ignored ones included, and cannot be turned off. Commits on a detached HEAD are first
kept on a `detached-<folder>-<commit>` branch, a branch is only deleted where `git branch -d` agrees, a checkout that
was replaced by another one is left, links are removed and never what they lead to, and files that the user put at the
root keep the root. An older daemon reads settings without the members and says it kept them: the list is read back,
and the user is told to end that daemon.

The changes in the right sidebar are those of one repository of the task folder, picked over them, the one the
workspace is named by at first; everything that is done there is done in that checkout. In the folder of a folder
project they are "Original checkouts": how each repository of it stands, read only, with "Create workspace". Checks and
the marks of changes in the file explorer do not follow the pick.

"Repositories & folders" in the settings of a project adds and removes members and sets the remote and base branch of
each repository, saved as they are changed. "Connect GitHub repository…" is left out: it needs Orca's cloud. A group
that the import of a folder made remembers the folder, and "Upgrade to Multi-Repo Project" turns it into one project;
groups made before that was kept cannot be told from hand-made ones and are not offered. Orca shows the banner of the
upgrade in the settings of the group; orcxide has no such page and shows it over the projects in the settings. What
the upgrade did is said in a toast that goes by itself, as in Orca.

On the command line, `worktree create --member` takes the repositories by name, path or `id:<path>`, and a wrong one
is answered with `knownMembers`. `--project` is another way to say `--repo`: a project of orcxide is one repository or
folder, and has no id of its own nor a setup on another host. A directory anywhere under a task folder is in its
workspace, `worktree list` names its members, `file diff` opens the changes of the repository that holds the file, and
`worktree rm` names what each repository would lose.

The question about several workspaces (deleting a selection, a parent with its children, the cleanup page and
`worktree cleanup`) has one list for each workspace, so what the other repositories of a task folder would lose is named
there by their folders in it, ignored files included.

As in Orca, a setup script of another repository that was not accepted before is asked about before the workspace is
made, as its checkout in that repository has it; one whose branch brings another script is asked about again.
Missing: projects of SSH hosts, which Orca refuses too.

## Sections of the sidebar (#634)

As in Orca, "Hide this section" on a right click of a heading and "Customize sidebar" in the menus of the sections hide
or show Projects, Bots and Threads; the only one listed cannot be hidden, and Projects is listed when neither of the
others can be. The choice is kept with the arrangement of the window, and a window beside the main one ignores it.
Other than Orca, the workspaces of bots are not listed under Projects while Bots is hidden (orcxide keeps their homes
apart from projects), and there are no "Sidebar settings", no order of the sections and no dragging of them (Threads is
last, which is Orca's default order).

## Threads in the sidebar (#634)

The section is Orca's: off until it is turned on ("Experimental"), at most 35% of the height until it is dragged, with
"New thread" (in Home, a folder of its own beside the arrangement of the window), "New thread in…", "Thread display",
"Done" at the bottom, and a thread that was quiet for a week moved there. The history is in `threads.json` beside
`view.json` and is written only while the section is shown, as Orca's lives in the mounted section; a file that cannot be
read is not written over. A thread is a conversation in a terminal that is no bot's and no worker's. Deleting asks
first and keeps the saved session and the files.

Other than Orca, the agent icon of a row is the letters of the agent (Orca's icons are not ours to ship), there is no
moving through the list with the arrow keys, and a closed thread of a workspace on an SSH host is not listed.

## Adding a folder (#310)

A folder that was typed, chosen or dropped is looked at first, as Orca does: a repository is added at once; repositories
under it (three directories deep, at most 100, with what `.gitignore` and the usual build directories leave out) are
offered; any other folder is added after it was said that it has no Git features. "Create Multi-Repo Project" adds
the folder as one project with the chosen repositories as its members, which are not projects of their own; "Import
separately" adds each, in a group of the projects when "Group in sidebar when importing separately" is checked.
Several folders can be chosen at once: as in Orca, the repositories among them are added and the others are skipped,
with a word to add those one at a time. The `.gitignore` files are read by the `ignore` crate, which was already in the
build.

## The model of a new agent (#310)

A workspace that is made with an agent offers the models that Orca knows beforehand for it, and leaves the agent's own
choice as the default, which adds nothing to the command line. Nothing is offered when the arguments from the settings
already name a model. Orca's lists that are asked of the agent on the machine, and its choices of effort and speed, are
missing. The model is given when the agent is started first; a conversation that is continued later is started
without it.

## Files of the explorer on the chat (#310)

A file that is dragged from the explorer onto the chat is attached to the message, as a file dropped from the desktop
is. The explorer shows the workspace of the chat, so Orca's refusal of files of another workspace has nothing to do
here. Showing or hiding the right sidebar therefore no longer closes the chat.

## The patched Wayland platform layer (#284)

`vendor/gpui_platform_linux` is the 0.3.0 release of the crate from crates.io with five changes, one in
`src/linux/wayland/client.rs`, one that hides windows (see "Keeping the window in the tray"), one that offers copied
files to file managers (`src/linux/wayland/clipboard.rs`, #639), one that offers a drag out of the window as a copy and
not also as a move (in `client.rs` too) and one that activates a window with the `XDG_ACTIVATION_TOKEN` of a second
launch (`src/linux.rs`, `src/linux/wayland/window.rs`), and `[patch.crates-io]` puts it in place of the release.

A seat can have the keyboard capability and no current keyboard: in wlroots, when a virtual keyboard (that of `wtype`,
for one) typed last and is gone. A client then gets no `wl_keyboard.keymap`, but still `enter` and `modifiers` when
its window is focused. The release unwraps the keymap on `modifiers`, so a window that was opened then crashed. The
change ignores `modifiers` until there is a keymap; the compositor sends both once a keyboard is used.

- There was no release to move to: 0.3.0 was the newest on 2026-12-24, and `main` of the repository of GPUI still
  unwrapped there.
- The alternative was to leave the crash, since orcxide cannot catch it from outside of the crate.
- The crate keeps its license (Apache-2.0, `LICENSE-APACHE` in its directory), and the changed file says that it was
  changed.
- **To do:** drop the copy when a release of `gpui-kit` brings a platform layer without the unwrap. An update of
  `gpui-kit` that asks for another version of the crate leaves the patch unused, which Cargo warns about: check then.

## SSH hosts added in the window (#319)

A host is an `[[ssh_hosts]]` table of the settings with Orca's fields of a manual target (label, host, port, username,
identity file, jump host, proxy command); `host` of a `[[remotes]]` table may name it by its label, or be what `ssh`
takes, as before. The window writes only these two lists into the file of the user and leaves the rest as it was; it
writes neither when an administrator sets them. A host, a user and a jump host take only the characters that such
names have, as `ssh` hands some of them to a shell. `~/.ssh/config` is only read. Removing a host asks first, takes its
repositories off the list and closes its terminals; nothing on the host is touched. Not of Orca: testing a connection,
passphrase prompts, connection reuse, reconnecting at launch.

## Worktrees on an SSH host (#319)

The window runs the `git` of the host over `ssh` (`BatchMode`, every word quoted) through the same code as for local
worktrees; the mount of D15 is not needed for them. As Orca does for SSH, a worktree is put beside the repository, as
`<repository>-<name>`. Before one is removed, the host is asked what would be lost and that is named; without an answer
only Cancel is offered. It is asked again at the removal, and if something else is there by then the question is put
again. A branch is deleted with `-d` only. Setup, shared files, sparse checkouts
and base branches are in "What a repository on an SSH host asks of its worktrees".

## Files and changes of a workspace on an SSH host (#319)

Each worktree row of a host opens a view in the middle of the window with its files (as a tree) and its changes
(uncommitted or of the branch), read with the host's `git` and `cat` over `ssh`.
A link, a file that is not text and one over 1 MiB are not shown. The lines
of files git does not know yet are not counted in the list, as each would be another call to the host. Each file that
is opened is one or more `ssh` calls; D15's mount stays what lets local tools work on the files.

As in Orca, the keys of the explorer work in that tree: the arrows, Space to open, Return to rename, Delete (asked
first) and the two to copy a path. Not there: undo, choosing several rows, and the menu key.

A row of the files has Orca's menu to make a file or folder, rename, duplicate and delete (after asking, as it is gone
for good), and to copy its path. A folder that git knows nothing in is listed too. Files that git ignores are not listed,
where Orca lists them; there is no menu below the last row, no key for these, and no undo.

## Bots: what one is and what it is told (#167)

A bot is a folder under the data directory, `orcxide/bots/<folder>`, with the names and contents of Orca's bot home:
`SOUL.md`, `MEMORY.md`, `memory/`, `AGENTS.md` and `CLAUDE.md`. What Orca keeps in its own store is in `bot.toml` of
the folder. The folder is named from the bot once and stays when the bot is renamed, names are unique in any case, and
a bot without a name is "New bot". As in Orca, deleting a bot takes it off the list and keeps the folder; a new bot of
the same name gets a folder of its own. Of the guides, only those orcxide wrote are written again.

Orca gives a chat its preamble through the structured session of the agent. orcxide writes the preamble to
`.preamble.md` in the home at each start. The structured chat of Codex is given its text over the app server; else the
agent is pointed at the file: Claude Code with `--append-system-prompt-file`, Pi with `--append-system-prompt`, Codex
in a terminal with a `developer_instructions` that names the
file (which takes the place of one in the user's settings), and any other agent with a first prompt that names it. The
text is not put on the command line, which others on the machine can read. The preamble is Orca's without the rules
about the `orca` command, its connectors, items and automations; at most 200 lines of `MEMORY.md` are loaded, as in
Orca, and at most 64 KiB of either file.

The command line keeps its names of letters, digits, `-` and `_`, and its `--cwd`, which Orca does not have.

## Bots: the section of the sidebar and the home (#167)

As in Orca, the Bots section is above Projects, is shown unless `[bots] enabled = false`, takes at most 40% of the
height, and shows a card while there is no bot; Skip on it turns bots off, the switch of the settings. The home of a
bot is a workspace: its terminals are the bot's chats, its files are in the right sidebar, and every agent that is
started there, from the section, the list of agents or the history, is told the preamble. A click on a bot shows its
home and starts a chat only when it has none. A new bot is made with a name, an agent of the catalog and a model, and
its first chat starts Orca's first run: it greets, asks, and writes `SOUL.md` from the answer. Orca sends the rules of
the first run with every turn until the first answer; orcxide gives them once, in the first prompt.

As in Orca, a button of the heading searches the bots by name and by what the first paragraph of their soul says
(every word has to be in one of the two; Orca also marks what matched and counts paused bots apart), Return opens the
first and Escape closes it. The seam under the section drags its height, at least 88 pixels, and a double click goes
back to 40%; the height is kept as the fold is. The keys of the previous and next workspace go through the bots (#346).
The New bot dialog of Orca also takes a picture and a project, which orcxide sets afterwards, in the settings.

Whether the section is folded is kept as a file beside the homes of the bots, so it lasts over a restart.

## Bots: the menu of a row (#167)

As in Orca, a right click on a bot offers Rename, Mark Read or Unread, Bot settings…, Copy Path and Delete bot.
Renaming and settings change `bot.toml`; the folder keeps its name.

Delete asks first, says where the folder stays and names what runs in the bot's chats, which is stopped. It removes
only `bot.toml`, so the soul, the memory and the files stay. It is refused while a file of the home has unsaved changes.
A chat that the command line started outside the window is not stopped by it.

## Bots: their automations (#167, #326)

An automation whose directory is the home of a bot is that bot's: it is started with the bot's agent, model and
preamble, whatever `--agent` says, so that changing the bot changes what its automations run. An automation that
reuses a finished chat gives it the prompt, as before.

As in Orca, the page of a bot lists them with their next time, the failed first and then the soonest, five of them
before "All N automations"; each can be run at once or deleted, which asks first. "+" makes one with a name, a prompt
and a cadence (hourly, daily, weekdays at 09:00 unless changed, weekly, custom cron). Delete bot names them and removes
them; when they cannot be read, the bot is not deleted. `orcxide bot remove` leaves them, and they then run in its
folder without the bot.

A row is paused or resumed by its button and changed by clicking it; pausing keeps "run now" working, and what was due
or happened meanwhile is not run later. The form starts one by schedule, by an issue, a pull request or failed checks
of the repository of the bot's project (#327; a bot's home is no repository), or by a webhook on 127.0.0.1 whose command
with its token is shown once, when it is made (D11). Orca has these made and changed by talking to the bot ("Edit in
chat"), with many more events; orcxide has no tool for the bot to do that, so there is a form.

Which automations are a bot's is still told by their directory, so those of a bot that works elsewhere are the same as
any other. Missing: making one from the chat, Orca's other events and their filters, Look around, Tidy memory, waits,
and Orca's automation record that names the bot.

## The scrollbar and the search of the terminal (#337)

The scrollbar is 7 pixels wide, in a strip of its own, and its thumb is the color of the text, as Orca's is. It shows
while the pointer is over the pane, while the view is above the newest line, and while it is held; the fading of
xterm.js is not copied.

The search follows Orca's panel: case and regular expressions are chosen with buttons, Enter goes to the next match and
Shift+Enter to the one before, and no more than 1000 matches are counted. The matches are found by the `regex` crate in
each line as it was written, without the blanks at its end, so that `^` and `$` work; the search of
`alacritty_terminal`, which was used before, runs over the cells and knows no such ends. Expressions are those of Rust,
which differ from JavaScript's in places (no look-around or back-references). The count is taken again 200 ms after the
output changes.

## Cursor, history and text size of the terminal (#337)

The settings have the names, the defaults and the ranges of Orca's: a block cursor that blinks, fully opaque, and
5 000 rows of history, from 1 000 to 50 000. They are under `[terminal]` in the file, and apply to open panes at once.
`font.size`, which was there before, is the text size of the terminal; the window offers 10 to 24, and the file keeps
taking 4 to 200. The daemon keeps the output of a session up to a fixed number of bytes, so after orcxide was closed
and opened again the history can be shorter than the setting.

## Zoom of a terminal (#337)

Ctrl+=, Ctrl+- and Ctrl+0 step and reset the text size of the terminal that has the focus, between 8 and 32, as in
Orca, and can be bound otherwise (`ZoomIn`, `ZoomOut`, `ResetSize`). The programs in a terminal therefore do not get
these keys. The zoom is not kept when orcxide is closed. Orca's zoom of the whole window is not part of this.

## Themes and colors of the terminal (#337)

The 31 built-in themes are Orca's, ported into `crates/orcxide-terminal/src/themes.rs`, with one theme for the dark mode
and one for the light mode (`theme_dark`, `theme_light`, `match_dark_theme` under `[terminal]`), and single colors in
place of a theme's under `[terminal.colors]` and `[terminal.colors_light]`. As in Orca, choosing a theme drops the
colors that were changed for that mode. The pane takes the background, the text, the cursor, the text under a block
cursor, the selection and the 16 ANSI colors from them; what a program sets for itself wins.

Left out of Orca's terminal appearance: themes of plugins, the live preview of a theme, the color of the line between
panes and the minimum contrast.

Themes are imported as in Orca's dialog: "Import from Warp" looks in the folders of its installations, "Import from
YAML" asks for files; what is found is listed with its eight colors, mode and what its file has that is not shown, each
selected or not, with what was passed over and why. Up to 200 are kept in `[[terminal.custom_themes]]` and chosen as
`custom:<id>`. The dialog is a panel under the row. Unlike Orca, replacing an imported theme by another of its name asks
first, and so does deleting one (Orca deletes at once and offers "Undo"): orcxide has no toast with an undo here.

## Switching tabs and workspaces (#346)

The actions and their default keys on Linux are Orca's. A tab's kind is terminal or file; Ctrl+1 to 9 count the rows
of the projects only, while previous and next workspace go through the bots and the projects, as Orca's sidebar does.
While Ctrl is held, Ctrl+Tab lists the tabs by when they were shown, and letting it go takes one. A default that came
later than the others gives way to a key the user already chose for another action, so that a settings file that was
right before still is.

Missing: tabs of the built-in browser are not stepped through by these keys; moving a tab by keys and focusing the list
of workspaces have no action yet.

## Changing shortcuts in the window (#346)

The list, its groups, names, filters and buttons are Orca's. The settings file keeps orcxide's own names of the actions,
so that files written before still work; a value is one key or a list. The window refuses a key that another action has
where both can be pressed (the same place, or one of them everywhere in the window), and writes nothing then. While a
key is recorded, the press reaches nothing else. A change binds all shortcuts again at once. Copy, paste and search of
a terminal and the keys of the file explorer for paths and deleting can be changed too; the keys of lists, menus and
fields cannot.

Missing: double presses of a modifier, and the actions of Orca that orcxide does not have.

## Bots: the page of a bot and its chats (#325)

As in Orca, the home of a bot names the bot above its terminals; a click there opens its page in the right sidebar.
The page has two tabs beside the files and the changes, shown only in a home: Home, with the name, the agent and model,
what the first paragraph of `SOUL.md` says, the settings, Copy Path, and `SOUL.md` and `MEMORY.md`; and Chats, with the
past chats of the bot, a search and eight more at a step. The + menu of a home offers its side chats, one for each
agent; the bot's model is given only to its own agent.

Orca keeps a record of each chat of a bot. orcxide lists the sessions that the agents recorded in the home, and the
open tabs that have no record yet. A chat that is open is shown, one that is not goes on in a new tab, told the
preamble again. So an agent whose sessions orcxide does not read lists nothing, the chats of a bot that was made with
`--cwd` are not listed once they are closed, and Orca's home chat and its workers under a chat are missing.

A right click on a recorded chat offers Open, Rename and Delete chat; Orca has Open and Delete chat there and takes a
chat's name from its tab. As in Orca, Delete chat is for good: the chat leaves the bot, the session history and the
search of past conversations, and nothing lists or continues it again, while the agent's own record stays on disk. The
ids are in `chats.toml` of the home, and reading the sessions leaves out those of a conversation that ran there. The
question names what goes, closes its terminal after naming what runs there, and can be turned off. The Home Chat in use
is not offered, and the chat of a group room is refused, both as in Orca. Names and closed chats are in the same file.
An open chat whose agent wanted the user unseen is marked; a closed one is not, as nothing says what was seen of it.

## Bots: memory in the window (#328)

As in Orca, the page of a bot lists the facts of `MEMORY.md` with their dates and sources, the newest first as the file
has them, with a field for a new one, a button to correct and one to forget, and how many of the 200 lines that a chat
loads are used. Every line with words in it is a fact, but headings, table rows, rules, comments and code. A change
writes its own line and keeps every other byte, line ends included; it is written only when the file still says what was
read, and not while the file has unsaved changes in the editor. Forget asks first and shows the fact; Orca forgets at
once, and can undo it.

The history with Undo came with "Bots: the history of the memory"; the tidy-up and saving what was typed when the page
is left with "Bots: the tidy-up and the editor of the soul".

## Bots: identity and permissions (#324)

As in Orca's New bot dialog, an identity of at most 1000 characters can be given: `SOUL.md` then starts with it in one
line and, as Orca writes for a bot with a purpose, with a "Never" section that keeps the bot read-only until its owner
says otherwise. The dialog and Bot settings also say what the bot may do without asking: as the settings say for its
agent ("Default"), or one of the choices of D9 that its agent has. It is kept as `permissions` in `bot.toml` and takes the place of what the
settings allow in every chat of the bot, its automations included.

## Bots: the history of the memory (#328)

Below the facts, the memory page lists the files of `memory/` with their line counts (the archive last) and every change
to `MEMORY.md`, newest first under its day, as Orca's page does. A bot writes the file with its own tools, so a change is
found by comparing it with what it said when last looked at: when the page is read, when a chat in the home comes to
rest, and around a change of the page itself. Two writes between two looks are one row, and lines that only moved are
none. A row says whether the page, an undo, or "a chat, or the file" made it; Orca names the chat and who spoke there.
Undo takes the added lines out, asking first with them named, and puts the removed ones back below the line they
followed; it refuses when an added line is no longer there. The record holds lines of the memory, so it is beside the
homes, not in one, readable by the owner only, kept 90 days and at most 1000 rows, and removed with the bot. As in Orca what
looks like a secret is redacted before it is kept (the patterns of Orca's `redactSecretLike`, with `fancy-regex`, MIT),
and such a change cannot be undone. See "Bots: secrets in the history of the memory".

## Bots: the settings of a bot (#323)

As in Orca's panel, the settings of a bot are a view of their own in the right sidebar of its home, opened from the
menu of its row and the gear of its page; Orca's second place, Settings → Bots, is not copied. Every change is written
at once. It has the picture and the name, the agent and model (another agent is asked about first), permissions, the
Active switch, the project, soul and memory, the notifications and Delete bot.

A bot that is not active runs no automation, by time, by event or by hand; a run is noted as skipped. "Mute
notifications" and the three switches, on for a new bot, are about the desktop notifications of the agents in its home;
marks of what was not seen stay. The bound project is one of the projects of the sidebar, and every chat is told its
name and folder, with Orca's words; Orca also gives such a bot the project's instructions file and secrets, which
orcxide projects do not have. The picture is a PNG or JPEG of at most 10 MB, copied into the home; replacing or
removing it asks first, as the copy is deleted.

Missing: Orca's generated faces, its rows for the computer, sharing, Look around, memory upkeep, items, connectors,
who can ask, tools and skills, the Soul editor, and its templates.

## The languages that color a file (#352)

A file's language is told by its name and first line as Orca tells it (`editor-language-detect.ts`), and colored by
syntect with the syntaxes of `two-face`, the collection of `bat`, through gpui-component's `syntect` feature. That
replaces the tree-sitter grammars. gpui-component has tree-sitter for about 35 languages at the cost of tens of
megabytes, without Dockerfile, INI, Dart, Haskell, Terraform and many more that Orca colors; syntect has about two
hundred in a few megabytes. Both new crates are MIT or Apache-2.0, `two-face` MIT or Apache-2.0 with each syntax under
its own permissive license. What is given up is a syntax tree: folding is by braces.

Missing: colors for PowerShell, Astro, Liquid, Typst, Apex and some rarer languages of Monaco (ABAP, Bicep, Pug,
CameLIGO and others), which the collection has no syntax for.

## The second view of a file (#352)

As in Orca, Markdown, SVG, CSV, TSV, notebooks and Mermaid open in their rendered view, with the source one press
away, and a line that is asked for opens the source. A file that is read again stays in the view it was in. The
pictures that a Markdown file names are looked for beside it.

Missing: Orca's rich editor (the rendered view here is only read), the setting for the view that Markdown opens in,
search within the preview (Ctrl-F shows the source), and diagrams without mermaid-cli.

- A `mermaid` block of the preview is drawn as a Mermaid file is, by `mmdc` of mermaid-cli, where Orca draws it with a
  renderer of its own inside the page. Its source is shown until it is drawn; a source that cannot be drawn is shown
  below "Diagram error:" and what `mmdc` says. A press, or "Expand diagram", shows it large. Two are drawn at once.
  The diagrams are pictures with the colours `mmdc` gives them, whatever the theme. Those of a chat are not drawn.

## Pictures and PDFs are zoomed (#352)

A picture is fitted to its tab and shown with its name, width, height and size, and buttons to make it smaller or
larger, to fit it and to give it its own size; control and the wheel zoom too. The pages of a PDF are fitted to the
width. The `image` crate, already part of GPUI (MIT or Apache-2.0), is named as a dependency to read the size of a
picture before it is drawn. The pages of a PDF are made at 144 dots per inch so that they stay sharp a step larger.

A picture that is larger than its place is moved by dragging it, and "Copy Image" in its menu copies it as a PNG, as
in Orca. Every page of a PDF is there: `pdfinfo` says how large each is, a page is drawn by `pdftoppm` when it comes
near the view, and the picture of a page that left is dropped from memory. An SVG made much larger than itself is not
redrawn, so its edges soften.

## Forms of a PDF

- As in Orca, the fields of a PDF in a tab are filled in on its pages, the tab is unsaved until Ctrl+S or autosave
  writes the file, and Reload discards. A PDF in a diff is only looked at.
- Orca does this with pdf.js. Here `lopdf` (MIT) reads the fields and writes them, as an incremental update: the file
  as it was stays in front, byte for byte. The controls are those of orcxide, over the pictures of the pages.
- pdf.js writes how a filled field looks. Here `NeedAppearances` is set and the reader that opens the file draws the
  text; a reader that does not honour it shows the field empty.
- A file that another program wrote since it was read is not written over: the tab says so and stays unsaved.
- Not filled in: read-only and hidden fields, push buttons (and so a button that resets the form), lists with more than
  one choice at once, signatures, and encrypted files. Scripts of a form are not run.

## Search and replace in a file (#352)

A file and the draft of an untitled one have a find bar of their own over the editor, as Orca's editor (Monaco) has:
Ctrl-F and Ctrl-H, match case (Alt-C), whole word (Alt-W), regular expression (Alt-R), find in selection (Alt-L),
Alt-Enter for a cursor on every match, and Ctrl-Alt-Enter to replace all as one step to undo. The panel of
gpui-component only searches literally, so it is off in these editors. How text is searched and how a replacement
reads its groups follows monaco-editor (`orcxide-core/src/find_text.rs`). In a view other than the source the same
keys search there or show the source, as before. A replacement is only an edit, so saving it is refused like any
other when the file changed on disk.

Not as Orca: expressions are those of fancy-regex, which differs from JavaScript in places (`\d` and `\w` take any
Unicode digit and letter); there is no "preserve case" toggle; the find field holds one line; F3 works while the bar
is open. The editors of a diff and of the hosts of SSH keep the panel of the component, without regular expressions
or find in selection.

Missing: search inside the rendered views.

## Keeping the source control view true (#356)

Orca reads git status when the file watcher or an agent reports a change, at the earliest 3 s after the last read,
when the window comes back, and every 60 s as a safety net. orcxide has no watcher: it reads again every 3 s while the
view is shown in the focused window, and when the window comes back. A watcher would need a watch for every directory
of a checkout, `node_modules` and `target` included.

- A read that takes long makes the next one wait ten times as long, at most 5 minutes.
- `git status` and `git diff` run with `--no-optional-locks`, so that reading never takes the lock of the index away
  from whoever else works in the repository.

## The history in the source control view (#356)

As in Orca the history is in the menu of what is compared: under the fixed comparisons come the commits, at most 50,
those of the branch where the base leaves some out, else the latest ones. Choosing one shows what it changed against
its first parent. A commit that a whole list no longer holds (rewritten, or reset away) is left for the uncommitted
changes.

Not built: Orca's "All changes" (the uncommitted and the committed changes of a branch in one list), its Git Graph tab
for older history, and the menu of a commit.

## The commands of Orca on the command line (#366)

A command that Orca has takes Orca's name, flags, help and output, with `--json` in Orca's envelope (`id`, `ok`,
`result`, `_meta`). These live in `crates/orcxide/src/cli/orca/`. The forms that orcxide had before, with words where
Orca wants flags (`worktree remove DIRECTORY`), still work and answer as before, except that they ask as the newer
forms do before something is lost (#383); `worktree list --json` now answers in
the envelope. Only what a command does is in its help: a flag of Orca that is not built yet is refused as unknown.

orcxide knows a repository by its directory, so the id that Orca's selectors take is a hash of it. The base ref set with
`repo set-base-ref` is kept in the configuration of the repository itself (`orcxide.baseRef`), where the window and a
daemon read it without being told. `worktree rm` names the files that are lost with the worktree, the ignored ones too,
which `git` deletes without a word.

Unlike Orca, whatever deletes or writes over something asks for `--force` and says what would be lost: `worktree rm`
always (Orca's `--force` is only for a changed worktree), `worktree set` when there is a comment or a display name
already, `repo set-base-ref` when a base ref was chosen before. These stay although Orca has none of them. The workspace status is one of a few choices and is
changed without asking; the answer says what it was.

`repo set` also takes Orca's `--browser-profile <id>|inherit`, the choice of the project's settings page.

Missing: `repo set --upstream`, and the `project setup-*` commands ("`--host` of the CLI", below).

## The terminal commands of Orca (#366)

A handle is `term_` and the number the daemon gave the terminal; a terminal is told its own in
`ORCXIDE_TERMINAL_HANDLE`. The daemon says of each terminal where its program is now and what it calls itself.
`terminal read` without a cursor gives the retained lines from the daemon's screen. As in Orca, the daemon also keeps
the lines that each program wrote, numbered since its start (2000 lines and 256 KiB), with carriage returns, backspaces
and erasing within a line applied; a read with `--cursor` pages through those, and `nextCursor`, `oldestCursor` and
`latestCursor` say where they are. A line counts once it has ended. Unlike Orca, text drawn over other lines by moving
up the screen is not followed, so the lines of a full-screen program are as they were written. A daemon that was started
before this has no numbers to give, and says so when asked with a cursor. `wait --for tui-idle` works for the agents that `orcxide agent start` started, which have
hooks that say what they do.

`create --command` and `split --command` type into a new shell only once it takes it, as a quick command does: what is
typed earlier is echoed ahead of the prompt and shown a second time behind it. The command returns after that, within
15 seconds at the latest, where Orca's returns at once and its daemon holds the text back.

Missing: `switch`, `rename`, `split`, `set-pane-title` (the window is not told yet), `create --title`
and `--focus`, `close --tab`.

Unlike Orca, `terminal close` is refused without `--force`, and the refusal says which terminals would be closed and
what they show: their processes are stopped and their output is gone.

## The browser commands of Orca (#366)

`orcxide browser` has Orca's commands for the page: navigating, the snapshot and the actions on its elements, waiting,
pictures, PDF and tabs. They drive the Chromium of orcxide, over the DevTools port that it opens on the loopback address
as before: there is one browser, whose tabs are each of a worktree (see "Browser view"). The refs of the snapshot are
its numbers: `[3]` is `@e3`. Pictures go into the runtime directory, which only the user can read.

Missing: Orca's `open-url`, `browser exec`, cookies, storage, network, console and viewport commands, the
mouse commands, `snapshot`'s filters and `wait`'s globs for `--url`. `tab annotations` asks the window, which holds
the notes.

Unlike Orca, what would be deleted or written over asks for `--force` and is named in the refusal: `tab close`, `fill`
and `clear` on a field that holds something (a password is not shown), and `goto`, `back` and `reload` on a page where
something was typed. `check`, `select` and `upload` change a choice and do not ask; what `eval`, `click` and `keypress`
do on a page is the page's own, and is not looked into.

## The Linear and Jira commands of Orca (#366)

`orcxide linear` and `orcxide jira` have Orca's commands for issues. As for `orcxide tracker`, the key and the token
are read from the environment (`ORCXIDE_LINEAR_API_KEY`, `ORCXIDE_JIRA_URL`, `ORCXIDE_JIRA_EMAIL`,
`ORCXIDE_JIRA_API_TOKEN`), else taken from what Integrations keeps (#552), so there is one workspace and one site, `--workspace` and `--site` are not
taken, and there is no `linear connect`. They are asked with `curl`, which is given the secret on its standard input.
Jira's documents are read and written as plain text. A Jira Server is one with
`ORCXIDE_JIRA_AUTH_TYPE=server`, where no email means a personal access token. These are tested against stand-ins on the loopback address only; no real service has answered them.

Missing: `--current` (orcxide keeps no linked issue of a worktree), `--write-id` retries, `linear issue`'s
`--children`, `--attachments`, `--relations` and `--activity`, the custom views, relations, `save-issue` and
`list-issues` of Orca, `linear create --project` and `--parent-current`, and `jira create --user-field`.

Unlike Orca, what deletes or writes over something asks for `--force` and names it in the refusal: `linear comment
delete` (it prints the comment) and `edit`, the `clear` commands of both, and `label remove` and `label set` where a
label would go. Setting a status, an assignee, a priority, an estimate or a due date is choosing another value: it does
not ask, and says what was there before.

## The computer commands of Orca (#366)

`orcxide computer` takes Orca's `capabilities`, `list-apps`, `list-windows`, `click`, `scroll`, `drag`, `type-text`,
`press-key` and `hotkey` beside its own forms. Wayland gives a program no way to send input to one window, so these
send it only while a window of `--app` has the focus, and refuse otherwise; `--restore-window` gives it the focus on
sway and Hyprland. `--x` and `--y` are within the window. `scroll` and, on sway, `drag` need `wlrctl`: sway turns no
press of a wheel button into a scroll and tells a window of no motion when its cursor is set. Drag is refused on Hyprland. Through the desktop portal,
scroll and drag have not been tried on a real desktop.

`get-app-state`, `wait`, `perform-secondary-action`, `set-value` and `--element-index` (of `click`, `scroll` and
`type-text`) read and act through the accessibility bus (AT-SPI), which orcxide speaks itself. A plain click of an
element is done through accessibility and needs no focus; other clicks and scrolls go to the middle of the element with
the pointer. Password managers are refused and what password fields hold is not told, as in Orca. The picture of a
window is taken only while it has the focus, on sway and Hyprland, as `grim` would show what lies over it. **Not as
Orca:** the many tabs of a browser are not folded, `drag` takes no element, `type-text` gives the element the focus and
types, and an action is not followed by a new state. Verified against a stand-in on a bus of two ends only, not against
applications of a real desktop.

Missing: screenshots of a window without the focus. `launch-app` is for macOS and Windows in Orca.
`paste-text` goes through `wl-copy` and Ctrl+V, and puts back what the clipboard held in one of its forms.
`--modifiers` holds the keys with `wtype` while the pointer clicks; whether every compositor joins the two has not been
tried. `--window-id` is the number that sway or Hyprland gives a window; the portal names none.
`permissions` says which programs are missing: there is no grant to open on Linux.

## The usage limits are asked for as Orca asks (#372)

Claude: the token in `.credentials.json` of the account's folder is sent to
`https://api.anthropic.com/api/oauth/usage` and nowhere else, through the proxy of Claude's own settings if they name
one. It is handed to `curl` on its input, as the tokens of the forges are, so no HTTP library is added and the token is
in no list of processes. It is never renewed. Codex: `codex app-server` is asked for `account/rateLimits/read`, and
only when the account has an `auth.json`. When it fails, and for what it leaves out (the windows of a seat with only a
spending cap, when resets lapse), `chatgpt.com/backend-api/wham` is asked with the token of that file, as Orca does;
this replaces the earlier rule that orcxide reads no token of Codex. The requests name orcxide, not Orca. `jiff`,
already a dependency of the window, reads the dates.

A reset of a Codex limit can be used from the card. It asks first unless "Don't ask again" was ticked
(`confirmations.codex_reset`), and an attempt that did not finish is retried under the same key, so that no second
credit is spent. The app server spends it, or the service for a Codex that cannot.

Orca no longer reads `/usage` in a terminal of Claude Code, and no longer uses the reset grants of Claude ("Claude
resets are used on Claude's own page"), so orcxide has neither.

As Orca, `/usage` in a chat of Claude Code or Codex shows the account that the chat uses, with the reset of Codex; the
command is not typed into the agent. A chat of a host, whose account is not of this machine, still types it.

## The usage limits in the status bar (#372)

As in Orca, Claude and Codex each have a place at the left of the status bar (a bar, a figure for each window with the
time until it starts again) and a card over it with every window, the credits, the failure if there is one, a refresh
and the choice between used and left. The usual account is read every fifteen minutes while the window is looked at;
accounts that were added are read when the card opens. A failure is retried after half a minute, then longer, and
keeps the last figures for a while. Settings: `usage.claude`, `usage.codex`, `usage.percentage` and
`usage.claude_checks`, Orca's "Check Claude usage". The added accounts are listed in the card instead of Orca's
switcher of accounts, as orcxide has no selected account.

As in Orca the status bar is compact by default: the number and length of one window of each provider, the most used
(a window of one model stands behind the others). "Detailed" in the card or `usage.mode` shows every window. The
notice Orca shows once to those who had the detailed form before is not there, and a provider whose figures are only
pools or a balance says the same in both forms.

Missing: Orca's own format of the text, the icons of the providers (their names
are written), the list of all providers in one card, and the offer to set one up when there is none.

## The history of usage and its cost (#372)

Read as Orca reads it: every transcript under `projects` and `transcripts` of a Claude home and under `sessions` and
`archived_sessions` of a Codex home, those of added accounts too. An answer that is in several transcripts counts
once; Codex's running totals are turned into what each record adds. The cost is what the tokens would cost through the
API, with Orca's table of prices; a model that is not in it is left unpriced and said so. Nothing is stored: a file
is read again only when it changed while orcxide runs.

- Compressed rollouts (`.jsonl.zst`) are unpacked with the `zstd` of the machine, as the logs of DeepSeek Harness are;
  without it they are not counted. A plain rollout goes before its compressed twin.
- As in Orca, a turn of Codex's fast tier and what it wrote to the cache cost more. Forked and resumed sessions count
  their copied records once; Orca's bridge of copied sessions is about its own Codex home, which orcxide does not have.

Missing: the history of Grok.

## "Stats & Usage" is a section of the settings (#372)

As in Orca: an overview and a page for Claude and for Codex, each off until it is turned on (`usage_history.claude`,
`usage_history.codex`), with the scope (orcxide's worktrees or everything on this computer) and the range, the
figures, the last ten days, the models, the projects and the latest twelve sessions. The transcripts are read when the
page is opened or asked to refresh. The scope and the range are not kept between starts.

Missing: the tooltips and the hiding of series in the chart; choosing another host.

## Bots: secrets in the history of the memory (#328)

Orca redacts the lines of a row; its copy of the file to compare with is held in memory. orcxide finds changes across
restarts, so the file as last looked at is in the record too, and is redacted like the rows. A change of nothing but
the value of a secret therefore makes no row, where Orca shows one. Every line of a private key that has its end is
hidden. After a change on the memory page, the `.preamble.md` of the home is written again, so that a forgotten line
does not stay in it (Orca keeps its preamble in no file).

## Bots: events that are looked at anew (#327)

Orca is sent events as they happen; orcxide asks `gh` what is open and runs what it has not seen. So what is open at the
first look is past, and it is so again when something else is asked: another repository (the bot was bound to another
project), another kind of event, or a changed "anyone", and when an automation is removed and another one is made under
its name. Without this, all that is open would start a run each. `from` and `except from` are in "Bots: GitHub as a place
to ask a bot".

## Bots: items and what needs you (#330)

As in Orca, a bot keeps items (`"$ORCXIDE_CLI" bot item add|set|comment|done|cancel|link|list|show`, Orca's flags), asks
its owner with `--status needs-you --ask ... --option ...`, the row of the bot says how many need an answer, and its
page lists the open items with those first. The list is one file beside the homes, `bots.items.json`, written under a
lock, so numbers are unique and no daemon is needed. Which bot writes is told by `ORCXIDE_BOT`, which every agent of a
bot gets, else by the home it is in.

Orca mails an answer to the item's chat. orcxide types it into the pane of the chat that wrote last (told apart by its
status file) and enters it; while that agent asks to be allowed something it waits, and when the chat is gone a new
chat of the bot gets it once its home is shown. Each question of one `--ask` set is answered on its own, and the bot is
told once all are; a comment in the owner's own words closes what is still asked. The workers on the page are the
orchestration tasks the bot dispatched. Deleting a bot cancels its open items, and the question names them.

Missing: `--expected-version` and notifications for what needs you. The rest that was left out here is in "Bots: more
about items" below.

## Bots: tools, skills and linked projects (#332)

A bot's own MCP servers are in `.orcxide/bot-tools.json` of its home and are handed to each of its chats on the command
line, beside the servers of the settings (one of the same name takes its place), so nothing is written to the
configuration of the agents. As with the settings' servers, only the names of variables are kept; Orca keeps the values
and puts headers in a store behind a relay. A tool is added in the settings of the bot, or with
`orcxide bot tools add --source`, from a URL or a start command; a URL gets another name when Codex starts a server of
that name by a command, which would stop every conversation (the command line does not look at this).

A bot's own skills are the folders of `skills/` of its home: `.claude/skills` and `.agents/skills` link to it, as in
Orca. The projects it links are named in `.orcxide/skill-projects.json`; their skills (`.agents/skills`, else
`.claude/skills`) are linked into a folder beside the homes that Claude Code gets with `--add-dir`, and the preamble
lists them with their files for the other agents. Removing a tool, a skill or a link asks first.

Below the bot's own tools are the names of those it gets from the owner's configuration of its agent (Claude Code's and
Codex's; other agents' are not read). "Check" starts or reaches each of the bot's own tools as a chat would and says
in its row what came of it. As with the settings' servers, nothing is started before it is asked; Orca checks when the
page is shown.

Headers, signing in and other agents came later (#655, below). Codex reads
linked skills from the preamble's list only, as `--add-dir` is the only live loading of them.

## Bots: templates (#331)

Orca's 24 templates and their skills are generated into `bot_templates/catalog.rs`. The New bot dialog and
`orcxide bot create NAME --template ID` make a bot with Orca's `SOUL.md` shape, the skills in `skills/`, the schedules
as automations of its home that are turned off, and `import/shared-setup.json`, which the first words to it point at.
A bot whose furnishing fails is removed again. Names and one-line descriptions are translated; what goes into the bot
stays English, as in Orca. Unlike Orca, the schedules are named after the bot, as automation names are unique here.

A template has Orca's mascot, which its row and its page show and a bot made from it starts with. Missing: generated
faces of the templates. Their pages, importing a bot and a copy to give away have
sections of their own below.

## The widths of the sidebars (#390)

- Both sidebars are resized by dragging their inner edge, within Orca's limits: 220 to 500 pixels at the left (280
  unless dragged), from 220 at the right (350 unless dragged). The right one leaves 320 pixels of the window to
  what is between them.
- How the window is arranged is not a setting, so it is not in `config.toml`: it is kept in `view.json` beside the
  registry, as Orca keeps it apart from its settings.

## Grouping, sorting and filtering the workspaces (#390)

- As in Orca, "Workspace options" at the head of the list groups it (none, status, project; project unless told),
  sorts it (name, agent activity, recent, project, manual; recent unless told), orders the projects and filters. The
  text filter that was under "Search" is gone: "Search" opens the list to jump with, as in Orca. The groups fold,
  pinned workspaces have a group of their own at the top, and what is arranged by hand is dragged.
- "Recent" is when something last happened in a workspace: a terminal was opened by the user or an agent said
  something. Looking at a workspace does not move it.
- A workspace is sleeping while no terminal is open in it. "Hide automation-created" leaves out
  the workspaces that a run of an automation made (`from_automation`, kept since it is there: earlier ones are not
  marked). The filters for hosts and other devices are not there: the workspaces on SSH hosts are listed apart.

## What a workspace card says (#390)

- "Card layout" (detailed, compact) and "Show properties" are in "Workspace options", as in Orca. Compact comes with
  nothing but the name until properties are asked for.
- The issue or the pull request that a workspace was made for is kept with what the user says about it. The pull
  request of a branch is asked of `gh`, at most every two minutes for a repository with a remote, and only while the
  cards show it or the list is grouped by it; without `gh` the cards say nothing. The primary checkout has none.
- "Host" is not under "Show properties": the workspaces on SSH hosts are listed apart. "Automation" marks a
  workspace that a run made. The notes are shown as their text, and the line of processes and size, which Orca has
  elsewhere, stays on the detailed card.

## The list to jump with (#390)

- As in Orca, "Jump to..." searches workspaces (name, branch, repository, notes, pull request, issue, ports), those
  on SSH hosts, open tabs, bots (name and purpose), projects (from two letters) and actions and settings, in
  sections; a row found by something else than its title says by what. Before anything is typed it lists up to six
  recent tabs, five recent workspaces (ten together) and three bots.
- As in Orca, the button "Filter", or Tab, narrows the list to hosts and projects, which are shown as chips until
  the list is closed. It is there only with more than one host or project. What is of no project, as the settings and
  the bots, stays listed. The list does not group the projects across hosts.
- What is typed also lists up to three visited pages of the browser, from two letters on, and, 600 ms after the last
  letter, open issues: of the repositories of this computer with `gh` or `glab`, and of one's own in Linear and Jira,
  where Orca searches all of those two. Nothing is listed of the history before something is typed. Orca offers
  visited pages in the field for a new tab rather than here.
- A pasted address of an issue, a pull request or a merge request offers a workspace for it. It is made in the project
  whose `origin` is that repository and in no other, so that a number is never fetched from the wrong one.
- Orca's simulator results are not there.
- The actions are offered only where they can be done, as in Orca. "Split Right" and "Split Down" are there while a
  chat is in front, and split its pane, as in Orca. "Reload File from Disk" never drops what was typed: with unsaved text, a change on disk
  is said above the text, as Orca shows its conflict.
- "Go to …" is offered for what Orca takes for a website. Which endings names can be registered at comes from the
  Public Suffix List (the `psl` crate; Orca uses `tldts`).

## Quick commands (#384)

Orca keeps quick commands in its settings with an id each. orcxide keeps them as `[[quick_commands]]` of
`config.toml`, where they can be written by hand, and has no id: an entry that is edited is found by what it holds, so
a file that changed meanwhile is not written over. Their scope is every project or one, named by the path of its
primary checkout. The menu of the tab bar has Orca's search when there is more than one command,
and the settings its filter by scope. A command for a new tab waits until the shell asks for marked pastes, or its
screen stays for a second, or fifteen seconds passed; Orca waits for a marker that its shell integration prints, which
orcxide does not inject. The settings have no search field of their own beside the one of all settings, and no command
is edited or deleted from the menu.

## Settings of a repository (#384)

The name, the base of new worktrees, their place and the setup and archive scripts of this computer are kept with the
repository in the registry of the daemon, so that the window, the command line and automations make worktrees alike.
This is protocol version 8. A script of `orca.yaml` is used in place of the one of the settings, as is Orca's default;
only what the repository brings has to be accepted. Not there: Orca's icon and color, the policy of the command
source, when setup runs, sparse presets, and the overrides that orcxide already has in `config.toml`
(`cleanup.repositories`, `drafts.repositories`), which have no form here.

## The Skills screen (#384)

The screen searches, filters by the agent that reads a skill, shows the details and deletes after a question that
names what goes. Not there of Orca's screen: sharing and installing from links, updates, and the date and the usage
examples. Where the skills are found is described under "Where skills are found".

## The MCP screen (#384)

The servers of the screen are `[[agents.mcp_servers]]`, handed to Claude Code and Codex on their command line (D10).
What the agents have configured, and what is done with it, is described further on, as are editing a server, the
catalog, sign-in, saved keys, the check of a connection, the servers of plugins and one process for a server that
several agents use.

## Accounts (#384)

An account is a directory of its own for the sign-in of Claude Code or Codex (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`).
The window makes it in `$XDG_DATA_HOME/orcxide/accounts/<agent>/<name>`, readable by the user alone, and runs the
sign-in of the agent in a tab; orcxide never reads what the agent keeps there. `agents.selected` names the account
of new sessions of an agent; a conversation that goes on keeps the sign-in of the launch it is resumed with, and a
session on another host takes none. Removing an account deletes its directory only when it is the one the window
made, after asking; a directory named by hand stays.

Not as in Orca: the account is named by the user (Orca shows the email address it reads from the sign-in), the
directory is a whole configuration of the agent (Orca shares settings and history between accounts and swaps the
credentials), there is no automatic switching, and no accounts of other agents or per host.

## Review notes (#400)

Notes on a diff follow Orca: several lines of text (Shift+Enter; Enter keeps them), on one line or a range, changed or
deleted one at a time without a question, all cleared after one, and removed once they are sent. A prompt gets them in
Orca's `File:` / `Line:` / `User comment:` form. A range is made with the lines selected in the diff or with
Shift+click, where Orca drags in the margin.

They are kept in `review-notes.json` beside the registry, by the directory whose changes they are on, readable by
its owner only. Every change reads the file again and writes it beside and renames it, so that one window does not undo
another; a file that cannot be read is left as it is. Removing a worktree removes its notes, as in Orca, and the
question before it says how many. Unlike Orca, which has no such rules, the cleanup rules leave a worktree with notes.

Notes on a Markdown preview ("Markdown review notes", on by default) are made with "Add note" in the menu of a block,
where Orca shows a button beside it. They are listed under the preview, where those of that file are sent, copied or
cleared, and they are among the notes of the workspace under its diffs. A prompt gets them by file with `Source:
markdown` and the lines quoted, as they were when the note was made. Off, the preview has no notes and those there are
kept but not listed or sent.

Missing: choosing the agent the notes go to, the note cards inside the diff and the preview, a note on selected words,
and Orca's jump to the first note.

## Markdown: the table of contents (#400)

As in Orca, the preview of a Markdown file has a table of contents that is hidden until it is asked for, lists the
headings of levels 1 to 5 as they are rendered, and folds by heading or by level. The headings are read with the
`markdown` crate, which GPUI's component renders with, so that they are those of the preview: the preview lists one row
for each block, and a heading is gone to by its block. The preview keeps a state of its own for that and scrolls itself.

Missing: the panel cannot be made wider (Orca's is dragged between 200 and 600 pixels), headings of raw HTML are not
listed, and a notebook has no table of contents.

## Markdown: editing in the preview (#400)

Orca edits Markdown in a rich text editor (ProseMirror) that writes the whole document out again as Markdown. GPUI has
no such editor, and one that writes the document again can change parts that nobody touched. So the preview edits the
source: a double click opens a multi-line field with the text of that block (a paragraph, a list, a table, a heading),
and what is typed replaces exactly that range in the file's editor, so that the preview follows, the tab is marked as
unsaved and Ctrl+S saves as in the source view. When the file no longer says there what the field started with, nothing
is written over. Check boxes of task lists are ticked in the preview, as in Orca.

Over the field is the toolbar of Orca's rich editor. Its buttons change the source: a mark goes around what is selected
or away, a line takes or loses the mark of a heading, list or quote, and a block is put on lines of its own. In a table,
what a cell cannot hold is off. "Link" writes `[text]()` with the cursor where the address goes (Orca asks for it in a
bubble), and takes away the link the cursor is in. "Image" copies the picked file beside the document, over nothing.

A "/" that starts a line, also after the mark of a list, heading or quote, opens Orca's slash menu under the field: what
is typed filters it by the name and by Orca's other words, Up and Down choose, Enter or Tab take, Escape puts it away.

In a table the toolbar also has "Row actions" and "Column actions", with the actions of Orca's table controls, on the
row and the column the cursor is in, and Tab and Shift+Tab go from cell to cell, with a row added after the last. Only
the lines and cells concerned change in the source; columns are not realigned. As in Orca nothing is asked before a row,
a column or the table is deleted: it is an edit, which Ctrl+Z in the source takes back and which is not in the file
before a save.

Missing, against Orca's rich editor: typing into the rendered text, the toggle headings of its slash menu, editing of
one table cell in place (the field has the source of the whole table), and the row and column handles over the rendered
table.

## Pasted pictures (#400)

As in Orca, the place of a pasted picture depends on what it was pasted into, and nothing removes it:

| Pasted into | Saved in | Removed |
|---|---|---|
| a terminal | the temporary directory, read by its owner only | never by orcxide; the system clears that directory |
| a chat | `native-chat-pastes` beside `projects.json`, so that it is there after a restart | never: a message that was sent may name it |
| the source field of a Markdown preview | beside the document, never over another file | never: the document links it |

Orca removes only the attachments of its structured agent sessions, which orcxide does not have. A picture over 18 MiB
is refused, as in Orca.

Missing: pasting a picture into the source view of a Markdown file (Orca does so only in its rich editor), and a draft
of a chat that is kept over a restart with its attachments.

## Bots: folders, the order by hand and group chats (#329)

As in Orca, the + of the section makes a bot, a group chat or a folder. A folder has a name of at most 55 characters,
an icon and a color; bots and group chats are moved into it from their menu, by dragging or from the folder's "Add
bots or group chats", and it is moved up, down or by dragging. Deleting one asks first; what was in it returns to the
top level. The section is sorted by hand unless Agent Activity, Recent or Name is chosen in its options; by hand new
bots are on top, and dropping a row beside another goes back to sorting by hand. Folders and order are one file beside
the homes, `bots.folders.json`. Besides one of the icons, a folder can show up to two letters or an emoji, or a PNG or
JPEG kept inside `bots.folders.json` at 64 px at most; the dialog says when saving deletes the picture it has (the file
it came from stays). A color of one's own can be picked. Orca also has an emoji picker, suggests letters from the name,
takes WebP and offers more icons, and filters that hide paused or sleeping bots.

As in Orca, a bot, a group chat or a folder can be pinned from its menu. Pins stand above the rest under "Pinned",
which folds, keep their own order (moved from the menu or by dragging one onto another) and are kept in
`bots.folders.json`; a pinned folder brings its members. Unlike Orca, a pin is not moved with Alt and an arrow.

A group chat has at least two bots, a name ("A & B" when none is typed) and who replies to a post without a mention:
all bots, only who is mentioned, or one of them. `@Name` and `@everyone` are read as Orca reads them; code and quotes
address no one. The room, its members and what was said are `bots.groups.json` beside the homes, readable by the owner
only, at most 2000 messages a group. Deleting a group asks first, says how many messages go and keeps the bots;
deleting a bot takes it out of its groups.

As in Orca, a member whose chat is structured (Claude Code and Codex on this machine) is given its turn through the
session, and the last message of the turn is its reply; a turn that is stopped or fails posts nothing. Each member has a
chat of the group in its home, started without leaving the room when there is none. The turn, with what was said since
the member's last one quoted as data, is written to `.groups/ID-POST.md` of the home, and the window hands the client
that file, so that what others wrote is on no command line. The client keeps which turn runs, so that the reply is
posted also when no window is open or the chat was gone on with. Members of other agents, and chats that are in a
terminal, are typed one line that names the file and reply with `"$ORCXIDE_CLI" bot group reply ID --body TEXT`; an
agent that is not allowed to run that asks its owner, and one that does not run it has not replied. `@Name` in a reply asks that member, with no limit
on such hand-offs, as in Orca: two bots that keep naming each other go on until the owner stops them. A group that an
older build paused says so until the owner replies. With two windows open each may give a member a turn in a chat of its own.

As in Orca, a group has threads: further rooms with the same bots, each on a new chat of its own, named after their
first post (80 characters) until renamed by a second click on their button. A member's reply names its thread
(`bot group reply ID --thread N`). As in Orca a thread cannot be deleted; asking for a new one while one is empty
shows that one.

Pictures and files are posted by dropping them on the room, pasting them or "Attach", up to Orca's 20 pictures and
the limits of an item's comment. They are copied beside the groups, readable by the owner only, and each turn names
the copies. Deleting a group says how many copies go. Not as Orca: a bot posts no files back.

A permission request of a member's chat is shown in the room with the card of the chat, and answered with the same
keys. "Stop" beside who was asked, as in Orca, gives nothing that is still owed, presses Escape in a chat that works
or asks, and refuses what a stopped member still posts until it is asked again. Questions with choices are answered
in the member's chat.

"Show work" under a reply, and beside a member that is still at it, lists what the member said and called in that
turn, read from the conversation of its chat (the last 1000 messages of it). It is a plain list, not Orca's rows of
tools, and a turn of an agent whose conversation cannot be read shows nothing.

"Items" opens the open items of the members beside the room: those written in chats of this group, or everywhere,
"Needs you only", and those of one member. A row leads to the item on its bot's page; Orca opens it inside the panel.

As in Orca, a group opens in a window of its own. The room and the chats stay with the main window, which gives the
turns; the other window shows the room, and what needs a dialog (members, renaming, deleting) is done in the main
one. It does not come back after a restart.

Missing: bots of other computers. Messages between bots are in "Bots: naming a bot in a message" below.

## Bots: the tidy-up and the editor of the soul (#328)

As in Orca, a tidy-up is on unless it is turned off, each night after 3:00 local time or once a week, at a time that can
be chosen, and it turns itself off after ten failures in a row. It asks the agent of the bot once, without a terminal:
`claude -p` with no tools and no session kept, or `codex exec` in a read-only sandbox (Codex cannot be given no tools).
Other agents are told that tidy-up is not available to them. The answer is checked as Orca checks it before anything is
written: lines leave `MEMORY.md` only into `memory/`, lines without a date stay, too many lines out or in refuse the
whole answer, and what looks like a secret is neither shown to the agent nor written. The change of `MEMORY.md` is one
row of the history, and undoing it asks first.

Where orcxide differs:

- It runs while the window is open; a night that was missed is caught up once, as after Orca's host slept.
- A transcript has no time for each line here, so a chat that changed since the last tidy-up is read as a whole, cut to
  its latest lines. What orcxide or one of the bot's automations typed into a chat is left out with the replies to it,
  so that only the owner's words become facts.
- A chat of a bot is a terminal, so no line "Tidied memory" is written into it; the settings say what was done.
- Orca's trial of a tidy-up by operations on numbered lines is not ported: it is not what a bot gets by default.

The soul is read or edited in the settings. What is typed is saved when the field or the page is left; when the file
changed meanwhile, neither text is written until the user chooses one. The memory page saves what was typed when it is
left.

Missing: Orca's line in the chat about a tidy-up.

## Bots: GitHub as a place to ask a bot (#333, rest of #327)

Orca is told of comments by its cloud and its GitHub app. Here the daemon asks `gh`, every few minutes, for the new
comments of the repositories that a bot was told to watch. A comment asks a bot with a line `/orcxide NAME ...`. It is
not `@orcxide`: GitHub would take that for an account and notify it, and there is no app of orcxide to be mentioned.

Only whoever `gh` is signed in as and the people on the bot's list may ask; a comment of anyone else starts nothing and
nothing is posted for it. Lines in quotes or code ask nothing, and comments from before the watching are past. The
comment is given to the bot as fenced content. The bot answers with `orcxide bot github reply`, which posts once, only
for an ask that was recorded, only while its author may still ask, with secrets redacted and an unseen mark so that an
answer never asks a bot. A bot cannot change who may ask it: the command refuses that in a bot's chat. The answer is
posted with the owner's `gh`; a bot's own agent can run `gh` by itself, as far as its permissions let it.

As Orca's `bot reply --note`, `bot github reply --note path:line:text` (up to 30) posts, on a pull request, a review
with the answer as its words and each note on its line of the new version; elsewhere the notes follow the answer as
`path:line` lines. Orca's `--card-file` posts into Slack threads only, which go through Orca's cloud, and is not here.

Event automations of a bot take `--from` and `--except-from` (two fields in the window). With `from`, only those logins
start a run, whether or not they can write to the repository; `except from` wins. Changing the lists looks anew.

Missing: asking by a label. More places that ask are in "Bots: more places of GitHub that ask" below.

## Bots: a copy to give away (#334)

Orca publishes a bot as a link in its cloud, and can share a running bot with teammates. orcxide has no cloud: a copy
is one JSON file (`orcxide bot share`, "Send a copy…" in the settings), and a bot is made from it (`orcxide bot import`,
"From a file…" in the dialog of a new bot) after a review of what it holds.

As in Orca, the copy has the soul, the bot's own skills (documents only, a `SKILL.md` with its name and description
alone), tools reached at a URL (without query or sign-in part), and its automations; memory only when chosen. A tool
that runs a command, a webhook and a precheck are not shared. A line that looks like it holds a secret keeps the copy
from being written; a file that is received is flagged in its review, as in Orca. The scan is stricter than Orca's: what
the logs would hide counts too. Risky commands and hidden characters are warnings.

As in Orca, the bot made from a copy has the permission of the settings unless the taker chooses another. Its
automations are off, its paths are checked, and no variable of the environment is given to its tools (Orca has the
recipient type the values; here the one who shared would choose which variable goes to their server).

Who may ask a bot is the list on its GitHub page ("Bots: GitHub as a place to ask a bot").

Missing: links and updates to a copy, sharing a running bot with others (`team-share/`, `shared-with-me/`), and
pictures in a copy.

## Bots: what can be pasted as a tool (#332)

As in Orca, the field of a bot's tools takes a URL, a start command (with `NAME=value` before it), an `mcpServers`
block of JSON, and `claude mcp add`, `claude mcp add-json` and `codex mcp add` lines. Values of variables are dropped
and their names told. Headers are kept by the window (see
"Bots: the headers of a tool"), and one entry that
cannot be carried refuses the whole paste rather than being left out without a word. A name that the paste chose and
that is taken is refused; nothing is replaced. JSON with comments is not read.

## The page of an issue of Linear or Jira (#408)

"Show" on a row of Linear or Jira opens the issue in place of the list: what it says at the left, what it is at the
right, with Orca's words. These are tested against stand-ins only.

- **Linear**, as Orca's page of an issue: the title and the description are edited (kept when the field is left, the
  title also with Enter and the description with Ctrl+Enter; Escape gives the typing up); status, priority, assignee,
  labels, the points (1, 2, 3, 5, 8 or a number) and the project (searched by name) are chosen; the due day is shown,
  "Overdue" when it has passed for an open issue; the sub-issues are listed, opened and added; comments are written;
  "Workspace" names the workspace the issue is linked to, which "Open workspace" goes to; "Copy URL", "Copy
  identifier", "Copy suggested branch name" and "Copy prompt" (Orca's snapshot of the issue, marked as untrusted).
- **Jira**, as Orca's: title and labels with "Save" or Enter, status, priority, the assignee (searched by name, with
  "Assign to me"), the description and comments, "Open in Jira", "Copy URL", "Copy key", the branch name and the
  prompt. Labels are sent as what was put on and taken off, so those that others added meanwhile stay.
- As in Orca a change is sent when it is chosen, without a question. **Unlike Orca**, the description is read again
  before it is written: where someone else changed it since the typing began, and where it would be emptied, it is
  asked first, with the first lines of what would be lost. Orca writes over it.
- Orca's page has no relations, attachments or history of changes (its "Activity" is the comments), and changes neither
  the due day nor, in Jira, the description; so neither does this. `orcxide linear` has some of those for agents.
- The description is Markdown that is typed as it is, not Orca's editor that shows it formatted while typing. A comment
  is sent to Jira as paragraphs, and what is read of a Jira document is its words, line by line, with each attached
  picture on a line of its own where its media are.
- The list of the two trackers is also shown when no workspace of a repository is chosen.

## Creating an issue of Linear or Jira (#408)

The list has "New Linear issue" and "New Jira issue" for the trackers that are set up. The form is a page, like that of
a new issue of GitHub, and not Orca's dialog. It has Orca's choices: in Linear the team, status, priority, assignee,
project and labels; in Jira the project, issue type, the assignee where the create screen takes one, and the fields that
screen requires. Ctrl and Enter submits, and the new issue is opened. What was typed stays until it is created; the
choices do not.

The list of Linear's projects has "New Linear project", with the fields of Orca's dialog: name, summary, team,
priority, lead, members, labels, start and target day and the long description. What was typed is there again after
the form was left; the choices start anew. The created project is opened, whose "Open in Linear" stands for the "View"
of Orca's notice. The days are typed as `YYYY-MM-DD`, and one that is none is not sent. The labels offered are those
of the team, as Orca offers them. A sub-issue is created on the page of its issue, as in Orca, whose form of a new
issue has no parent.

A row of Jira has "Copy": the key, the address, the prompt, and "Copy prompt from template" with Orca's four templates
and one of one's own, which is kept with the view of the tasks.

Jira's form has "Generate title from description": the agent of the branch-name action of Source Control AI is asked,
as Orca does, in the home folder. A title typed meanwhile stays; changing the description, the project or the type,
leaving the form or "Stop generating title" kills the agent. The assignee ("Automatic", "Assign to me") and a required
field of one person are searched for among those of the project, and a field also takes an id that is typed.

Orca has no picker of several people: a field that takes many users is typed, parted by commas, there too. Unlike Orca,
a required field that takes several of listed values is chosen from a menu rather than typed.

## The pictures of design mode (#408)

Picking an element no longer types it into the agent at once: a menu over the page shows the element and its picture,
with Orca's "Copy Contents" (C) and "Copy Screenshot" (S), and "Send to agent" and "Cancel". The element is described
by Orca's own script of the page (`design/grab.js`, ported), with its limits and redaction of secrets; frames and
shadow roots are not reached into, and the picker does not highlight what is under the pointer. The picture is what the
page shows of the element, PNG up to 2 MB. It is sent to an agent as a file only the user can read, in the status
directory of orcxide.

The vendored Wayland clipboard offered text only. It now also offers a picture as its own type, so that "Copy
Screenshot" can be pasted elsewhere.

## Annotations of a page (#408)

"Annotate" next to "Pick an element" keeps the page in that mode: a press on an element opens a card for the comment,
with Orca's intents "Change" and "Question", and "Add" (Ctrl and Enter). The notes of the tab, at most 20, are listed
over the page to be edited, deleted, cleared after a question, copied or sent to the agent, as Orca's Markdown, with the
page details when asked for. What was sent is dropped. Pictures pasted into a card are sent as files.

The notes are kept in the window only and are gone when it closes.

As in Orca while elements are picked or annotated:

- The element under the pointer is outlined and named. The arrows go to its parent, its child (the one come from
  first) and its siblings; Enter picks it. Open shadow roots and frames of the same origin are reached into with
  Orca's own `pickerFrameDom`. The page is asked what is there each time: nothing of the picker stays in it between
  asks but what is drawn.
- Shift or Ctrl and a press add elements, at most 32, or take them out. They can be copied, cut (copied and no longer
  chosen) and, when annotating, given one comment together.
- The annotated and chosen elements are numbered on the page.
- "Send to agent" asks which: an agent of the workspace, or a new one. The notes are dropped only once an agent has
  them; one that asks something is not offered.

Where it differs: the outlines and numbers are boxes drawn into the page at the place the element had, so one that is
moved by scrolling a box inside the page, or by a change of the page, is not followed; the arrows work while the page
has the keyboard (turning a picker on gives it that), not from anywhere in the window.

"Draw on screenshot" freezes the page as a picture to draw on with Orca's tools, colors and sizes (pen, highlighter,
arrow, rectangle, ellipse, text, eraser; undo, redo, clear) and "Copy Markup" puts the result on the clipboard. What
is shown and what is copied are drawn by one renderer (`resvg`, which GPUI brings anyway), as Orca draws both with one.
A drawing that is left without being copied can be had back.

Where it differs: the tools are written out rather than shown as icons with popovers; a text is typed into a field of
the window's own look rather than in place as it will appear; the hint that offers the tool once is not shown.

## Dragging cards on the workspace board (#420)

- As in Orca, a card is dragged to a column, which gives the workspace that status, or to the "Pinned" target above
  the columns, which pins it and leaves the status as it is.
- Orca also sets the order of the cards within a column by where a card is dropped. Workspaces have no order of their
  own here yet, so a column keeps the order of the sidebar.
- The arrows on a card stay, for moving it without a pointer.

## The ways into the workspace board

- As in Orca with its app rail on, which is its default, the board has a button on the rail while the list of
  workspaces is shown ("Workspace board", "Close workspace board" while it is open). "Toggle Workspace Board" has no key
  unless one is bound. Orca has no entry for it in a menu or in the command palette, and neither is there one here.
- **A workspace that is dragged** from the list opens the board, which closes again unless it is let go on it. So the
  rows can be dragged also while the list is not sorted by hand.
- **A new profile has no board**, as in Orca, which has retired it: no button, no drag, no key, and no line for it
  among the shortcuts. A profile that was used before keeps it, and so does a further profile of a user who has it. It
  is noted once, in `workspace-board` beside `config.toml`, and `board.available` there stands over the note; no screen
  changes it.
- **Not built from Orca:** the button at the foot of the sidebar that it shows with the rail off, as the rail here
  cannot be turned off; with it the one-time note that the button moved to the bottom bar; and the pulse of the button
  while a drag holds the board open.

## Find in a PDF (#421)

- The bar, its wording and its keys are those of Orca: Ctrl+F or the button opens it, Enter and Shift+Enter step
  through the matches, Escape closes it, and case does not matter.
- Orca searches with pdf.js. Here the pages are pictures made by `pdftoppm`, so the words and their places come from
  `pdftotext -bbox`, of the same poppler, and the matches are marked over the pictures.
- A match inside a word is marked as if the characters of the word were equally wide, so the mark can be off by a
  little. A match that goes on to another page is not found, and neither is what was filled into a form and not
  drawn in the page.

## Looking for a newer version (#422)

- As Orca, the window asks on start, once a day after that, and an hour after a failure; "Check for Updates" asks at
  once. Only a check that was asked for says why it failed.
- What is installed, and how, is under "Installing an update of the app"; what a release of orcxide is (#151) is
  decided there only as far as the window needs it.
- The releases of GitHub are asked with `curl`, which is already used for the usage limits.
  `ORCXIDE_RELEASE_FEED` names another address, to try the check without the real one.
- A newer version brings a card once; which version's card was closed is kept beside the list of repositories.

## The icon in the system tray (#423)

- As in Orca on Linux, the menu has "Open" and "Quit", and the icon is marked when an agent wants the user while the
  window is not the active one; looking at the window takes the mark away.
- The icon is a `StatusNotifierItem` with a `com.canonical.dbusmenu`, spoken with `zbus`, which is already used. A
  desktop without a tray shows nothing (GNOME needs an extension for one).
- "Open" asks the compositor to activate the window. Wayland leaves it to the compositor whether the window comes to
  the front.
- Not done: keeping the program in the tray when the window is closed, which Orca can be set to. The terminals are
  already kept by the daemon, but automations, bots and notifications run in the window and would stop with it.
  Done since: see "Keeping the window in the tray".

## GitHub Projects in the tasks (#424)

The tasks have a second view, "Projects", beside the pull requests and issues, as in Orca. It asks GitHub's GraphQL
API through `gh api graphql`, so it needs nothing but the `project` scope of the account that `gh` is signed in as.

- A view is drawn in its layout, as in Orca: a table, a board or a roadmap. A board takes its columns from the field
  the view names for them, else from Status; a card that is dragged to another column is given its value, and when that replaces one the card has, it is asked
  about first, naming it (Orca gives it at once). A
  roadmap places items by the start and target dates of the view, else by its iteration, and is zoomed to months,
  quarters or years; the zoom is kept beside the columns. A board or roadmap that has no field to be drawn from lists
  the items in the table. Differences from Orca: cards name their assignees in words instead of pictures, dates are
  written in the style of the other dates of orcxide, and the names beside the time line have no header of their own
  that stays while it is scrolled.
- The columns, the grouping and the order are those of the view; the order is applied here, because the API gives the
  items in the order of the project. At most 500 items are read, and the view says when there are more.
- Fields that the project itself keeps (single select, iteration, text, number, date) are changed by pressing them.
  Title, assignees and labels belong to the issue or pull request, and are changed in its page, which the title opens.
- The view that was shown last is kept in one file beside the registry of projects, and opened again.
- Projects can be pinned, the ten opened last are offered again, and columns are hidden from a menu and resized by
  dragging their edge (#642). This is kept in a second file beside that of the last view. The title cannot be hidden.
- A column of issue types shows and changes the type of an issue, and one of parent issues opens the parent. Where
  GitHub knows neither, the rows are listed without them.
- "Add item" adds the issue or pull request of an address, or a draft of a title. Orca does not add items; this is
  ours. It and a change of type are asked about first; the other fields are still changed without a question, as in
  Orca.

## Bots: the pages of the templates (#331)

As in Orca, the + of the section offers Browse templates: a search over names, lines, kinds, apps, skills and
schedules, one kind or all, and the page of the picked template with its two example lines, what it does first and what
it comes with. The dialog of a new bot links there instead of having a menu of templates, and shows what the chosen
template comes with as one chip for each kind of part, where a skill can be left out. The words of the templates are
translated with Orca's translations; what goes into the bot stays English.

A typed query of the jump palette finds the templates, by their words in the language of the window or in English; one
that is picked opens the list of templates on it. Missing: Orca's link "From a link" (a copy is a file here, taken from
the dialog of a new bot).

## Bots: taking one over from another app (#331)

As in Orca, "Import from another app…" in the + of the section lists the bots that OpenClaw, Hermes and OpenBot keep on
this computer (by folder names and the name line of an `IDENTITY.md`; no configuration or database is opened), or takes
an export that the old bot made after a message that the dialog copies. Nothing is copied by orcxide: the new bot's
first chat reads Orca's guide, written to `import/bot-import.md` of its home, reads the old files with
`orcxide bot import read` (key and login files are refused, lines that look like secrets left out), shows a plan, and
after a yes writes its soul, memory, skills, automations (added with `--disabled`) and tools. The folder of the old bot
is only read. A bot that was already brought over is offered "Update", which types the request into its chat and leaves
sending it to the owner.

Orca shows the plan and the summary as cards in its chat; a chat is a terminal here, so the two commands print the
lines and the bot repeats them. Orca saves what the old bot wrote back as it is; orcxide leaves out the lines that look
like secrets. Missing: the nudge before the first bot, and connecting the old bot's channels (there are no connectors).

## Bots: editing a tool and the values of its variables (#332)

This replaces "only the names of variables are kept" above, for a tool of a bot.

A tool of a bot can be changed in the settings: its name, its address or start command, and its variables. Saving a
change that loses a kept value (typed over, or its variable taken out) and removing a tool with kept values ask first
and name the variables. A kept value is never shown again.

Values typed or pasted in the window are kept as Orca keeps them, in the tools file of the bot, which only its owner
can read (mode 0600). The bot's own agent runs as the same user and can read it, as in Orca. An agent is not handed a
value and none is put on a command line: a tool with kept values is configured as `orcxide bot tools serve <home>
<name>`, which reads the file, sets the variables and becomes the server. A variable without a value is still taken
from the environment. `orcxide bot tools add`, which a bot types, keeps no values, and neither does a shared copy of a
bot.

Headers and signing in came later (#655, below).

## Bots: more places of GitHub that ask (#333)

A `/orcxide` line also asks from a comment on a line of a pull request's change, which is answered in its thread, and
from the description of an issue or a pull request made after the watching began. Each of the three is looked for and
remembered on its own.

As in Orca, one bot can take the owner's requests that name no bot ("Default bot for my requests", `orcxide bot github
default NAME`): a `/orcxide` line whose first word is no bot's name. Only the owner's: a listed person has to name the
bot.

Missing: asking by a label. Orca's source for the desktop shows mentions only; what its cloud does with labels cannot
be read, so nothing was made up.

## Following what changes on disk (#436)

- The files of the tabs are looked at once a second by their time, length and number, not watched: there are few of
  them, and it works whatever replaces a file.
- The explorer is read again every three seconds while it is shown, more seldom when that takes long, as the changes
  are. A watch on every directory of a large tree costs more than the reading.
- As in Orca, a tab without changes takes the new text by itself, and one with changes keeps them and offers Compare,
  Reload from Disk, Overwrite and Keep My Edits; autosave waits for the answer. Undo brings back what a reload gave up.
- A removed file keeps its tab and its text, its name struck through. Only saving it on purpose makes it again.

## Sync, force push, rebase from the base (#437)

- Pull takes what Orca takes: what the settings of git say, and a merge where they say nothing. Where `pull.ff` is
  `only` and the branches have parted, it fails as git says, as in Orca.
- Force Push is `--force-with-lease` against the commit that was named in the question, after a fetch: what arrives
  meanwhile is not overwritten.
- Rebase is offered where the base is a branch of a remote. It does not start with changes that are not committed,
  and does not move other branches along (`--no-update-refs`).
- Amend now asks too, naming the commit it replaces.
- The actions are buttons beside the ones there were, shown where they can do something, not a menu on the commit
  button as in Orca.

## Options of the project search (#438)

- `git grep` does the searching, as in the fallback of Orca; no ripgrep is bundled. Expressions are Perl's where git
  has them, else the extended ones. The match is marked with our own expression; where the two differ, the line is
  shown unmarked.
- `{a,b}` in a pattern to include or exclude is spread out, as git does not read it.
- The search stays in the middle of the window, not in the right sidebar as in Orca. It runs when the typing rests
  for 300 ms, or at Return, and a match is opened with the cursor where it starts.

## The list of changes (#439)

- Ctrl adds a row to the chosen ones and Shift takes the rows between, as in Orca. Only chosen files that are listed
  are staged, unstaged or discarded: what the filter hides is left alone. Discarding names them and asks first.
- The list and the tree are switched for the window that is open; unlike Orca the choice is not kept.
- The groups came later: see "Explorer and source control: what was missing".

## What the explorer hides and opens (#440)

- Dotfiles and ignored files are shown at first, the ignored ones faded. What is chosen to be hidden holds for every
  workspace while the program runs; it is not kept. Ctrl+Shift+. in the explorer shows and hides the dotfiles.
- The name filter lists the matching files flat, those whose name matches first.
- The ignored files under `.git`, `node_modules`, `target` and `.venv` are still not listed at all.
- "Open with Default App" and "Open Containing Folder" hand the path to the desktop.

## Notifications as Orca says them (#445)

- The title names the project, the workspace, the agent and what happened; the text is the beginning of its reply, its
  question or the tool it asks for. The hook of the agent keeps that beside its status, so nothing but the hook has to
  read what the agent says. Claude Code and Codex give the reply to their hooks; for Claude Code the conversation is
  read when they do not. An agent that tells neither is told as "agent finished.".
- The sounds of Orca come inside the program and are written into the runtime directory, for `pw-play` to play them.
  They are MP3, which `pw-play` reads with libsndfile 1.1 or newer. A file named in `notifications.sound` before
  there was a choice is still played.
- The unread badge is the `LauncherEntry` signal of Unity, for `orcxide.desktop`. Docks of GNOME and Plasma show it
  once a desktop file of that name is installed. It is off by default, as in Orca.
- Orca can also mute single hosts and hidden workspaces. Neither is taken over yet: orcxide has no notifications of
  other hosts.

## Stopping an agent from its chat (#446)

- Stop writes Escape into the terminal of the agent, as Orca does, and Escape in the field does the same while the
  agent works.
- Claude Code runs no hook when its turn is interrupted. The window reads the note of the interruption from the end of
  the conversation, when the conversation was written after the status. Codex tells it with its `Interrupt` hook.

## Naming a workspace after its first request (#447)

- As in Orca, a new workspace may be left without a name. It gets that of a creature of the sea, and is noted to wait
  for its name; the first request an agent in it is given names it. A name that was typed is never changed.
- The name is asked of the program that writes the drafts of commit messages (`drafts.command`), as Orca asks its
  agent for generated text. `drafts.auto_rename_branch` turns it off; it is on, as in Orca.
- The branch is renamed only while it still has the name it was made with and no remote has it. The directory keeps its
  first name: an agent is running in it. Orca moves it.
- The request is what the hook of the agent is given. An agent whose hooks do not tell it leaves the name as it is.
- A failure is said once and not tried again while the window is open. Workspaces on SSH hosts are left alone.

## The shortcuts that were missing (#448)

- New workspace (Ctrl+N), delete the workspace that is shown (Ctrl+Shift+Backspace, which asks first), the right
  sidebar (Ctrl+L), word wrap (Alt+Z), Markdown preview (Ctrl+Shift+V), close all editor tabs (Ctrl+Alt+W), next and
  previous change (F7, Shift+F7) and collapsing all projects (Ctrl+Shift+H) have the keys of Orca, and can be changed
  in the settings.
- "Resume a session" has no default key, as Orca has none for it.
- As in Orca, the keys of the window are taken before the program of a terminal gets them (Ctrl+N, Ctrl+L), unless the
  setting says terminal first.
- F7, Shift+F7 and the preview key work only where the changes or a file are shown, so that terminal programs keep
  them. Next and previous change move in the view of the changes; the editor of a file has no marks of changes.
- Word wrap is kept with the window: files are wrapped and changes are not unless told otherwise, as in Orca.

## Add to chat (#449)

- The menu of a selection in a file and in a terminal has "Add to chat", as in Orca. The selection is quoted with the
  file and its lines, or the title of the terminal, into the field of an agent, and is not sent.
- The agent is that of the tab, or else the first one of the workspace. Orca offers a list of the agents and a new one.
- An agent without a chat gets the quote pasted into its terminal, and only while its program marks pastes: else the
  line ends would send it.
- What was not sent from the field of a chat is kept while its terminal or something else is shown.

## The setup guide (#576)

The guide lists Orca's eight steps in its two parts, "Setup" and "Milestones", with its words, its rules for what is
done, the counts and the ring. It opens from the row "Onboarding checklist" of the sidebar and from "Setup guide" in
the help menu of the rail.

- The row is there until every step is done or it is hidden ("Hide", or "Hide from sidebar" of its menu). Hiding asks
  nothing: the help menu still opens the guide.
- What was hidden and whether the browser was opened is kept in `education.json` beside the registry of projects.
- "Task sources" is done with a Linear or Jira sign-in, or with `gh` or `glab` signed in and listed. The row is shown
  once those two have answered, so that it does not appear and then leave.
- "Skills" is done when the skills `orcxide-cli` and `orchestration` are in the shared directory of skills or in that
  of Claude Code, changed by hand or not. Its button is the install of the Skills page, which asks before it replaces.
- "Automate workspace setup" opens the settings of a project, where Orca has a field in the guide itself.
- Not built from Orca: the animations of the steps.

## Feature tips (#576)

When the window opens, one card about a part that was not set up, with Orca's words, order and buttons: the chat view,
bots, the skills of the command line, the list to jump with and dictation. Each is shown once (`tips_seen`), one in a
run, not in the run of the first start, and not while something is asked. It is marked as seen as it opens.

- A tip is left out when its part is there: agents open as a chat, a bot exists or bots are off, the skills are
  installed, dictation is on.
- Not built from Orca: the tip for session search (the search of past sessions needs no turning on), the animated
  pictures of the tips, and the launch cohorts of the chat tip.

## Contextual tours (#576)

A card beside the parts of a surface the first time it is shown, with Orca's words and rules: for those who begin with
the first start (decided once, and kept as `tours_offered`), each tour once, one in a run of the window, not over a
dialog (but for the tour of the new-workspace dialog), and marked as seen as it starts. "✕" skips it.

- Tours: new workspace, floating terminal, board, browser, tasks, automations, and the first agent session.
- A step says where it is by an anchor inside what it is about, measured in each frame; a step without its target is
  passed over, and a tour whose target leaves ends.
- The browser's second step points at its menu, where the import of logins is. That of automations points at the
  heading of the page, which has no button to add one.
- Not built from Orca: the tours of the app rail, of browser extensions and of pages drawn on the client (orcxide has
  none of these), the announcement of collapsing all projects, the split of a chat pane, the switch for naming the
  branch in the new-workspace tour, the pulse of a ring, and Escape (the card does not take the focus).

## The steps of the first start (#425)

The first start leads through Orca's steps: where agents open (chat view or terminal), the default agent and whether
agents ask, the look, GitHub (left out where `gh` is installed) and notifications. "Set up later", the confirmation
before skipping, the progress bars and Ctrl+Enter are Orca's. The guide opens again from the help menu of the rail.

- Each choice is written to the settings file: `agents.default_surface`, `agents.default`, `agents.permissions` and
  `theme`, `notifications.sound`. How far the guide was taken is kept in the mark that was there before (`welcomed`).
- The switch for agents that never ask shows the saved setting, which is on as in Orca. It is written only when it is
  flipped: on is `full-access`, off is `own`.
- The look step has a gallery for the mode the window is in (#576): orcxide's own colors, the themes of enabled
  plugins and Orca's community palettes. A palette colors the terminals only, where Orca makes a whole look of it.
  A look is worn at once, and "Set up later" gives back what was there. Ghostty's config is offered where one is found
  (Orca only on macOS), with the question and preview of the Settings page.
- "Language" is in the head of every step and is not translated; "More task sources" says where the others are.
- Not built from Orca: the previews of the two surfaces and of the looks as windows, "Browse theme plugins", and the
  Windows step.

## Catalogs of plugins (#426)

Settings → Plugins lists catalogs as Orca does: a catalog is a git repository with an `orcxide-marketplace.json` of
the form of Orca's `orca-marketplace.json` (name, owner, and for each plugin its id, git source, description and
categories). The plugins are those of orcxide (#170), not of Orca. A catalog is added by URL and ref, its plugins are
searched with the search of the settings, installed, updated and removed.

- Sources are HTTPS or SSH, as in Orca. A catalog on this machine (`file://`) is allowed too, and only such a catalog
  may name plugins on this machine.
- Only blobs are read, so no hook or filter of a repository runs. A plugin with a link or a submodule, or larger than
  64 MiB or 2,000 files, is refused. Git may use `https`, `ssh` and `file` only.
- Nothing is installed before the user agrees to the `plugin.toml` shown with the question. As in Orca, an update
  from the same repository asks again only for new access, which here is a command or panel that is new or runs another
  line; what such a line runs may have changed.
- Removing a plugin or a catalog asks first. A plugin that was put in the directory by hand is never replaced.
- A plugin of an index may list `releases`, the newest first, as in Orca: `version` (that of `plugin.toml`),
  `commit`, `contentHash`, and optionally `minimumOrcxide` and `images`. Exactly that commit is installed, and only
  when the hash of its files, computed as Orca computes it, and its version are the listed ones. Without releases the
  head of `ref` is installed, as before.
- As in Orca, updates install on their own unless "Update plugins automatically" is turned off: 60 seconds after the
  start and then every 6 hours, only for enabled plugins, only to a release that has been listed for 12 hours. One
  that runs something new or comes from another repository waits and is marked. A notification of the desktop says
  what happened, where Orca shows a toast: the window of orcxide has none.
- Images have the formats, sizes and limits of Orca and are read from their headers before anything decodes them.
  Those of a catalog are files of its repository, pinned by hash; an installed plugin without them shows the `cover`
  and `screenshots` of its `plugin.toml`. They are shown in a dialog where Orca has a page for each plugin.
- No catalog comes with orcxide: there is no official one, so no release skips the wait. Not built from Orca: the list
  of blocked plugins (a service of Orca's) and team catalogs and required plugins (both come from the team settings of
  Orca's cloud).

## Keeping the window in the tray (#423)

"Minimize to tray on close" follows Orca, and is off by default. Closing the window then hides it while the program,
its terminals and its agents go on; "Open" of the icon and a click on a notification bring it back, and the first
time a notification says that it still runs. Where no tray shows the icon (the watcher says whether a host is
registered), the window is minimized instead, as in Orca on Linux. X11 minimizes too.

- GPUI has no hidden window on Linux, and the state of the workbench lives as long as its window, so closing it and
  opening another would end what runs in it. The vendored platform layer (see "The patched Wayland platform layer")
  now implements `Platform::hide`: each toplevel is given no buffer, which unmaps it, and `activate` commits it anew
  and draws at the next configure.

## Voice dictation (#172)

Settings → Voice and `Ctrl+E` follow Orca: off by default; when on, the shortcut listens, and what was said is put
into the terminal that had the keys or into the message of the chat view, and into the clipboard elsewhere. In the
mode "Auto" a press starts and another ends it, or the keys are held. While voice dictation is off the key goes to
the program of the terminal.

- The engine is [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp) (MIT) through the crate
  `transcribe-cpp`, which is what Orca runs its local models with. It is built from source with CMake and a C++
  compiler and linked into the program. `.cargo/config.toml` turns `GGML_NATIVE` off, so that a build does not need the
  processor of the machine that made it. `sha2` (MIT or Apache-2.0) checks a download.
- The models are those of Orca's catalog that this engine runs, pinned by revision, size and SHA-256. One is fetched
  from Hugging Face only when "Download" is pressed, with `curl` as the update check does, so the proxy applies. Each
  has its own license, shown with it. No test downloads one.
- The microphone is heard through `parec` (PulseAudio and PipeWire) or else `arecord` (ALSA) at 16 kHz mono; there is
  no audio library in the program. The default input of the system is used.
- The model stays loaded after a dictation as long as "Keep model loaded" says, 15 minutes unless chosen otherwise, as
  in Orca. As in Orca, a dictation that a model of this machine recognizes has no limit of its own, and one for a
  service ends after ten minutes, warned of a minute before.
- While a model of this machine listens, the pill shows the text of each phrase as it ends (a pause of 0.6 s, or 30 s
  without one). Orca finds pauses with the Silero model, and streams the words of the models that can; orcxide tells
  pauses by Orca's level meter and shows whole phrases only, so as not to download another model. What is put in the
  end is decoded again from the whole recording, in parts of at most 30 s cut at the quietest places, as Orca cuts them.
- Orca keeps a setting `terminalConfirmBeforeInsert` that nothing of it reads; orcxide has no such setting.
- The GPU is Orca's "Use GPU", through Vulkan. It is an optional part of the build (`cargo build --features
  voice-gpu`), as it needs the Vulkan headers, `glslc` and the SPIR-V headers; the default build and CI run the model
  on the processor and do not show the switch. A card that fails is not tried again until the engine or the system
  changes, as in Orca; as the engine is part of the program and not a worker, the note of it is written before the card
  is tried. Orca also suggests a larger model when there is a card; orcxide suggests none.

"Remove filler words" is on, as in Orca: its lists of sounds per language are applied before the text is put anywhere.
The language is that of an English-only model, else the one of the settings, else unknown, where only the English sounds
that are no word elsewhere go, and only from text in Latin letters.

The vocabulary is that of Orca: personal terms in `voice.dictation_terms` and those of each project with the project's
settings, the project's spelling first, and the project's name as a hint. A near miss ("Superbase" for "Supabase") is
corrected in English text only where the system has a list of words (`/usr/share/dict/words`), which says what is an
ordinary word: Orca ships a filter of such a list, which is left out here as it is made of third-party word lists.
Removing a term asks first.

"Stop after silence" is Orca's, one minute unless chosen otherwise, for dictations that are not held. Speech is told from
silence by Orca's level meter on what the recorder writes.

The microphone is one of the sources that `pactl` lists, and the recorder is told of it by `PULSE_SOURCE`, which
both `parec` and ALSA's way to PulseAudio follow; a chosen one that is not there leaves the system's default. "Test" is
Orca's: up to ten seconds, played back, with what the model heard.

Transcription by OpenAI (`gpt-transcribe`) or by an OpenAI-compatible server is that of Orca, without the models of
OpenAI that close in February 2027. Keys are kept in the keyring and given to `curl` on its input; the recording is
written for the request to a file of the user alone and removed at once. Audio leaves the computer only when such a
model is chosen.

"AI cleanup" is Orca's: off until the user agrees to send dictated text to the agent that would write it (the recipe
"Dictation cleanup" of Source Control AI), asked in an empty folder of its own. After ten seconds the agent is stopped
and the text lands as it was heard, as it does when the agent fails. A change of that agent turns cleanup off until
it is agreed to again.

## Sharing files by a link (#169)

The bar of an HTML or Markdown file has "Share as artifact" as in Orca: after a yes, the file that is on the disk is
published, and its link can then be copied, its content updated and the sharing ended, which asks first.

- orcxide has no hosting service and no account, so nothing can be published until one is named: `artifacts.url`, an
  origin that speaks the protocol of Orca's (`/v1/artifacts`). HTTPS only, or HTTP on this machine. A token, when the
  service wants one, is read from the file `artifacts-token` beside the configuration.
- The tests run against a stand-in on 127.0.0.1. It has not been tried against a real service: what one answers beyond
  what Orca's client reads is not known.
- The edit tokens are kept in `artifact-shares.json` in the data directory, readable by the user only. Requests are
  sent with `curl`, which is given the tokens on its standard input.
- The Artifacts page is on the rail once "Show Artifacts button" is turned on, as in Orca: the list of what the token's
  account published, searched, filtered, sorted, and deleted one by one or together, after a yes. Not as in Orca: the
  details show no preview of the page, which needs a web view inside the window (the link opens in the browser), and a
  service that is not named is said instead of the sign-in.
- Not built from Orca: the sign-in, the retry after a rate limit.

## Bringing tabs back after a restart (#461)

The daemon keeps on disk what it takes to bring its sessions back: the layout of the window, the last session number
and where each program is. They are in `sessions/` beside `projects.json`, in a directory and files of the user alone,
each file written beside its place and renamed, after it reached the disk. What cannot be read, is larger than its
bound or is of a newer version is not written over: the whole directory is renamed `sessions.kept-<time>`.

- It is looked at once a second, and written when it changed. A session that went is remembered five seconds longer:
  when a machine stops, the programs may end before the daemon does. What is closed just before a restart does not come
  back all the same, as the layout no longer names it.
- A daemon that starts does not run anything by itself. It refuses to attach to a session of before as lost, and the
  window starts a new program in its place (`restores` in `Spawn`), which the daemon starts where the old one was, as
  Orca's cold restore does. Both fields are optional, so the protocol version stays; a daemon of another version is
  refused as before.
- `orcxide daemon stop` and `restart` keep what there is, as a restart of the machine does.
- A terminal of an SSH host is opened on the host again, or left out when the host is no longer listed: it must not
  turn into a terminal of this machine.
- File, diff and browser tabs are brought back too; see "Bringing back the tabs that are not terminals", which
  replaces the earlier decision to leave them out.
- What a terminal showed is written out every five seconds when it changed, the newest 5 000 lines in at most 512 KiB,
  as Orca bounds it: the lines with their colors, written anew from the daemon's screen rather than the output as it
  came, so that nothing in it moves the cursor, asks the terminal anything or leaves it in a mode. The new program
  starts below it. While a full-screen program is shown the lines before it cannot be read, and what was last written
  out stays. What a program printed in the seconds before the machine stopped can be missing.
- An agent that was in front in a lost terminal is started again in its conversation, without asking, as Orca does;
  `--- session restored ---` stays over the terminal until it is used. The id is what the agent gives its hooks (the
  same fields Orca reads), kept beside the status file, and the daemon remembers it while that agent is in front, so
  an agent that was quit is not started again. A conversation whose transcript is gone, or an agent that is not
  installed, gives `--- previous session unavailable, started fresh ---`. Only agents that tell their conversation
  through hooks can be resumed; Amp and Command Code tell none.
- The daemon sends what it remembers of a lost session with its refusal, in an optional field, so the protocol version
  stays 8. A daemon that runs on from before keeps working as it did: it loses nothing, having kept nothing.

## Orchestration has Orca's commands (#467)

orcxide had a small orchestration of its own (`create`, `list`, `show`, `dispatch ID`, `wait`, `answer`, `report`,
`ask ID`, `reset ID`). All of them are **replaced** by Orca's commands, flags, states and ids, so that what is written
for Orca works and nothing has two names. None is kept as an alias: the old words are refused with a pointer to the
help. Tasks of the old file `orchestration.json` are not read; the file is left as it is, and the new state is in
`orchestration-state.json` beside it.

Where orcxide differs:

- Orca keeps the state in SQLite inside the app. orcxide keeps one JSON file under the lock of the automations, so the
  commands work without a window, and only typing into terminals needs the daemon.
- As Orca does, the daemon forgets once an hour each Run that has been settled for a day, with its tasks, Dispatches,
  mail and gates: nothing of it is unfinished or pending, and no terminal that is there coordinates it, is a worker of
  it that is not released, or has mail of it to read. Orca's rows of paired computers have no counterpart here.
- `reset` is refused without `--force` and says what would be lost.
- Waking: Orca types into an idle agent; orcxide does so for a terminal whose agent is done with its turn, which it
  knows of the terminals that `agent start` opened and of those that have run an orchestration command. The daemon
  looks every 2 seconds. An agent typed into a shell by hand is not woken before its first command.
- `check` marks what it returns as handled at once, as current Orca does; `--ack` and `--format` are accepted and do
  nothing.
- `--retry-request` answers what the request answered before; receipts are kept until `reset --all`.
- Not there: `--for`, other servers (`--on`), `--dispatch-capability`, legacy Runs (`--takeover-legacy`), `run-show --removed`, the concise and
  `--full` pair of outputs.

## Supervised workers (#468)

`worker-start` to `worker-list` are Orca's. A worker is an agent in a terminal of the daemon, opened as `agent start`
opens one, with the preamble and task as its first prompt. Where orcxide differs:

- `worker-stop`, and `worker-release` of a terminal that is still there, are refused without `--force` and say what
  would be lost; Orca does both at once. A finished worker is still released by itself two minutes after its report,
  when its agent is idle, unless it is kept open: that is what was asked of it by not passing `--keep-open`, and the
  last 2000 lines of its terminal are kept for `worker-read`. Only a terminal that `worker-start` opened is ever closed.
- The daemon looks every 2 seconds for workers whose program has ended or whose terminal is gone, and mails their
  coordinator an `escalation` with `stopReason` `exited` or `lost`.
- There are no chat workers: `worker-read` reads terminals, not transcripts.
- `--timeout-ms` is accepted and does nothing: a start does not wait to see the agent take its task.
- Not there: `--on`, `--setup`, `--item`, `--for`, `worker-read --cursor`, `worker-list --include-remote`, `approve`
  and `deny` (#470). `--model` is for Claude Code and Codex only.

## Bundled skills (#469)

`skills list`, `get` and `install` are Orca's. The skills are those of orchestration (with three of its references),
linear-tickets, jira-tickets and `orcxide-cli`, rewritten to what orcxide has. Where orcxide differs:

- `install` writes copies into the skills of Claude Code and into `.agents/skills`; Orca links one copy into each
  agent's folder. `--agent` takes `claude`, `codex` and `universal`.
- Beside each installed skill is a note of what was written there. A skill that differs from it was changed by hand, or
  not written by orcxide, and is only replaced with `--force`, or once the window's question is answered. A link is
  never written through. As Orca does, the copy that is replaced so is first moved to `~/.agents/.orcxide-skill-backups`,
  and both say where it went; only `SKILL.md` is written over, so only it is kept.
- `orcxide skill install-cli`, which Orca has no counterpart of, asks at a terminal before it replaces a copy changed
  by hand, naming the files and where they go; with nobody to ask it writes nothing and names `--force`.
- There is no `skills update`: `install` brings an unchanged skill up to date. `--dry-run` prints no plan digest.
- The window offers it with a button on the Skills page; nothing asks on its own.

## Settings of orchestration and approvals by coordinators (#470)

The settings are Orca's, with its defaults: `[orchestration] max_depth = 4`, `auto_release = true` and
`coordinator_approvals = false`, also in the window under Orchestration. They are read by every command, so a change
counts at once. A depth of 0 is the default.

Orca holds the permission hook of Claude Code and answers through it, and so does orcxide: the hook of a supervised
worker (`orcxide hook approval`, given with the settings of the run) mails the coordinator an `escalation` with the
approval id and waits up to 2 minutes, while Claude Code shows its own dialog. `approve` and `deny` answer it. Claude
says in its dialog when it will block the request on its own: the waiting hook reads that line from the worker's screen,
and the card in the chat of the coordinator counts it down, as Orca's does. Where orcxide differs:

- The command line is never a person, so `approve` needs the setting. A person answers on the card in the chat of the
  coordinator, or in the worker's terminal.
- Only Claude Code, and only workers that `worker-start` gave their own terminal or `--terminal` of one that orcxide
  started. Questions (`AskUserQuestion`) and plans (`ExitPlanMode`) are left to a person.
- That the dialog was answered is seen from the later hooks and the conversation, not from the screen.
- A worker cannot answer its own prompt. orcxide cannot prove who runs a command, so an agent in another terminal that
  passes `--from` of the coordinator is taken for it.
- A depth or approval setting is the user's; nothing stops an agent from editing the configuration file.

A row of the dock says the model its worker was started with when it is pointed at (Orca: in the card of the row). The
model is the one `--model` named; what an agent picks by itself is not known.

A closed prompt stays in the chat of the coordinator as one line where the worker asked, which opens to what it was for,
as Orca's record does. orcxide does not read the conversation of the worker for it, so an answer given in the worker's
terminal is "closed without a recorded answer" (Orca says whether it was allowed or denied).

Mail that waits can be edited before the agent takes it, as in Orca, in a field where its row was (Orca: in the editor
of the queue). What the agent took meanwhile is not changed, and that is said.

## Tab groups (#483)

The tabs of a workspace stand in groups side by side, as in Orca, each with its own strip and its own tab in front.
"Move Tab to Split" in the menu of a tab makes a group to the right, left, below or above; a tab can be dragged onto
another strip, onto the middle of a group to move it there, or onto the outer fifth of a group to split it on that
side, as in Orca, and the half it would take is marked while it is dragged; "Close split pane" in the menu of a strip
closes the tabs of its group.

- The focused group is the one the window already spoke of: its current terminal, file or chat is what the shortcuts
  act on. The other groups keep showing what they showed. Pressing anywhere in a group focuses it.
- New tabs, opened files and the preview tab belong to the focused group. The keys that go from tab to tab, "Close
  Others" and "Close All" stay within the group, as in Orca.
- The diffs of the changes and the browser are tabs too, one of each in a workspace, so they stand beside terminals
  and files. They are opened as before and closed with their tab or Ctrl+W; the tab of the diffs is named after the
  file it shows. There is one browser in the window, whose own pages are chosen inside its tab, and one view of the
  changes; Orca has a tab for each page and each diff. The chat view stays a view of its terminal tab (see below).
- A group goes with its last tab, and the one before it gets the focus.
- Closing a group first asks about what runs in its terminals, then about each file that is not saved. Cancelling
  stops there, and the terminals stay.
- A tab of terminals can still be split into panes: that is another thing than a group, as in Orca.
- Pages such as the board, the tasks or the settings still take the place of all groups.
- The groups, their sizes, their tabs and the one each showed are written with the layout. The new fields are
  optional, so the layout of before loads as one group.
- Not built from Orca: empty groups with their page of things to start. Orca has no keys for the groups, and neither has orcxide.

## Bringing back the tabs that are not terminals (#483)

This replaces the decision under "Bringing tabs back after a restart" that left the tabs of files and the pages of the
browser out.

- The tabs of files (with the preview tab), of the diffs and of the browser come back in their places. Orca brings back
  files and browser tabs, and treats diffs as passing; here the diffs tab comes back too, as it is one tab that reads
  the changes anew. The chosen file and scope of the diffs are not kept.
- What is typed and not saved is kept and comes back unsaved, with what was on disk when it was typed over, as in
  Orca: a file that was written or removed since is said to be, and saving does not write over it. A draft is written
  within a second of the typing, to `drafts/` beside `projects.json`, for the user alone, one file for each file that
  is edited. It is removed when the file is saved or reloaded, or its tab closed as the user agreed. It is not part of
  the layout, which the daemon bounds and may set aside: a draft opens its tab also when no layout names it. Closing
  the window still asks about unsaved changes, as before. With two windows that edit one file, the draft is that of
  the one that wrote last.
- The addresses of the browser's pages are kept, not their history, scrolling or what was typed into them. A browser
  that still runs keeps its own pages; a new one opens the remembered addresses once its tab is on the screen.

## The rest of the menu of a terminal (#476)

- Clearing and resetting are written as escape sequences (`orcxide-terminal/src/wipe.rs`), so that the daemon can put
  them into what it keeps of the output: a window that attaches later does not get the cleared lines back. Clear keeps
  the line of the cursor, as xterm's `clear()` does. Reset is Orca's "process boundary" sequence.
- The daemon is told through an optional field of `Resize`. A new kind of message would make a daemon from before this
  drop the connection, and a new protocol version would refuse it; with the field it only ignores the request, and its
  replay shows what was cleared again.
- Select all is on Ctrl+Shift+A, as in Orca.
- A pane title is shown over its pane, and is not the title of the tab.

## The settings of the terminal (#477)

Names, ranges, defaults and wording are those of Orca, except where orcxide differs:

- **Text weight** is 500, as in Orca. Bold is 700, or 200 above a heavier weight.
- **Divider.** The line has room of its own before every pane but the first, so a thick one covers no text. Orca's
  default of 3 pixels and its colors are used; the light color also follows "match the dark theme".
- **Copy on select** is for terminals only; the chat has no selection to copy yet.
- **Scroll speed** is three numbers, as in Orca: the history, a further factor with Alt, and programs that take the
  wheel.
- **Hide mouse while typing** is off, as in Orca, and counts while a terminal has the keys. Elsewhere the window hides
  the mouse as it did.
- **Focus follows mouse** moves the keys only from one terminal to another, so it never takes them from a field.
- **Default shell** is Orca's Windows setting made for any system: empty runs the login shell. It is not used on an SSH
  host, whose programs are not those of this machine.
- **Import from Ghostty or Kitty** shows what would change before it changes anything, and names what has no setting
  here. A theme that orcxide has is chosen by name; the colors of another Ghostty theme file are copied. Window opacity
  and key bindings are not imported.

## Pinned tabs (#478)

As in Orca, pinned tabs come first in the bar, the pinned terminals and then the pinned files; closing several tabs
passes them over; and closing one asks first, which `tabs.confirm_close_pinned` turns off. The question takes the
place of the one about what runs in the terminal. A program that ends by itself closes its tab, pinned or not.

With tab groups, the pinned tabs come first in the strip of each group, and closing a split that holds one asks too.
The pins of terminals and files are part of the remembered window.

The pins of terminals are part of the remembered window. Tabs of files were not part of it; the pinned ones now are.

## The keyboard protocol of kitty, and pictures in a terminal (#479)

Orca has both from xterm.js. Here the emulator, `alacritty_terminal`, keeps the modes of the keyboard protocol and
answers the question about them, and orcxide encodes the keys. As in Orca there is no setting for it: a program has to
ask.

The emulator has no pictures, so the output is looked through before it gets it: Sixel, the `File=` sequence of iTerm2
and the graphics protocol of kitty are taken out, decoded, and written back as blank cells with a link that names the
picture and the row of it. So a picture scrolls, is cleared and is written over like text, in the history too, and the
daemon, which replays the output as it was, needs nothing of its own. While pictures are on, the first question about
the device is answered as a terminal with Sixel. The setting "Inline images" (`terminal.inline_images`, on, as in Orca)
reaches a process that is run elsewhere through a variable it is started with.

A file that a sequence names (`t=f`) is read as Orca reads it: a plain file with one name, of at most 2 MiB, in the
workspace of the terminal or a temporary folder, and only for a program of this computer. Temporary files (`t=t`) and
shared memory are refused, as there. Orca reads the file on the host of the terminal; orcxide does not read for a
host.

Every program is told of the protocol in `ORCXIDE_IMAGE_PROTOCOL=kitty`, and a Codex that orcxide starts also gets
`KITTY_WINDOW_ID=0`, without which it shows no pictures. Orca also gives it to a Codex typed into a shell, by a
function it adds to the shell; orcxide adds nothing to shells.

A modifier that is pressed alone is told to a program that asked for every key, always as the one of the left.

The placeholders (`U=1`, cells of `U+10EEEE` with their marks), the stacking order (`z`) and the part of a picture
(`x`, `y`, `w`, `h`, `X`, `Y`) work as in Orca. As there, a picture of kitty's protocol stays where text is written over
its cells or a line is erased, and goes with an erased screen or `a=d`; below a negative `z` the text is read over it.
The link of a cell names all pictures it shows. Not as in Orca: characters that are inserted or deleted move what is in
the cells with them.

Animations are not in Orca either: a picture that is animated shows its first frame.

## The menu of a commit of the history (#492)

A right click on a commit of the history has the four entries of Orca: open it in the browser, copy its hash, copy its
whole message, and have an agent explain its changes.

- The page is found from the address of `origin`, for github.com, gitlab.com and bitbucket.org with their ssh aliases.
  Orca also asks `gh` about GitHub Enterprise; that is not built, and such a remote is said to have no page.
- The default agent explains, or the first one that is installed when none is chosen. It is started in a tab of the
  workspace with Orca's request, which tells it to treat the subject and the diff as data.

## The diff of a picture (#493)

A changed picture is shown as it was and as it is, as in Orca: side by side, or one over the other when the diffs are in
one column. The kinds are those the file viewer shows. A side is read up to 10 MiB, Orca's cap for a diff, and a link
is not followed. An SVG that is text keeps the diff of its lines.

Each side is zoomed on its own, as a picture in a tab is. A changed PDF shows the pages of both sides, made by
`pdftoppm` as for a file, and kept by the hash of the PDF in the runtime directory, so that reading the changes again
makes nothing anew. Among the diffs of all files both sides stand where the diff of lines would, a PDF by its first
page; they are read up to 64 MiB together. "Expand image" there shows that file alone, where it is zoomed; Orca opens
a dialog for it.

A changed PDF is searched as one in a tab is, each side with its own bar: Ctrl+F opens that of the side that was
pressed last. Its pages are made as they come into view, the first one as the diff is read. As in Orca, its forms are
only looked at.

Not built from Orca: pictures kept by Git LFS.

## The runs of an automation (#494)

"Runs" on the page of the automations lists the runs of one, the newest first, and a run opens to its output, as in
Orca: the last answer of its agent, or what its terminal printed where there is none. The newest 100 runs of each are kept, and of each the last 2,000 lines of its terminal in at most 256 KiB, in
files the user alone can read. Removing an automation removes them.

- The daemon keeps what the terminal of a run shows, every 20 seconds, until its agent says it is done or the terminal
  goes away. What was printed in the last seconds before a terminal was closed can be missing, and nothing is read
  while no daemon runs.
- A run is told apart from the terminals of a later daemon, whose numbers start anew: it is "Closed" then.

A run that is over keeps the last message of its agent (from its hook, at most 4,096 bytes) and what it used: the
tokens and the estimated cost of the session that the agent named, with those of its subagents, since the run began.
There is none when the agent names no session or its transcript is not found, and no cost when a model has no price.
"Rerun" runs the automation again with what that run was given (the event is in it) and, as in Orca, a word on the
time it was for; a slash command gets no word. "All runs" lists the runs of all automations with Orca's search and
status filter and how many succeeded and failed in a day and in a week, and "Older run" and "Newer run" lead from one to
the next. The workspace is shown as its directory; there is no button to go there.

The page itself has Orca's search, its filters by status, last run and agent, its order by name and by last run, the
menu of a row in Orca's order, and its templates where there is nothing yet. A wait of a bot is listed with its bot
only. A run that was missed is made up for within 12 hours unless another time is said. Deleting asks first, says that
the run history goes, and can be told not to ask, as on the page of a bot; cancelling a wait is always asked.

## The Checks panel (#495)

The right sidebar has Orca's "Checks" panel: the pull request of the branch of the workspace, its checks, the
conversations on it, and, when there is none, a form that makes one. It asks `gh`, and everything that writes (the new
pull request, a comment, an answer, resolving a conversation and opening it again) is asked about as everywhere else.

- `gh` is asked when the panel is opened, on "Refresh", after something was written from it, and every 30 seconds
  while it is shown in the active window.
- A failed check of GitHub Actions shows its failed steps and the end of the log of its job, cut as Orca cuts it. A
  status that is only a link opens in the browser.
- Every thread is read with all of its comments, page after page, as Orca does; when a later page cannot be read, what
  was read is shown and the panel says so.

The panel also acts on a pull request of GitHub (#642), each time asked first with the commands:

- Merge, with one of the ways the repository allows (the default first), auto-merge, ready or draft, close and reopen.
  A merge is held to the commit the panel shows.
- "Rerun unsuccessful" and "Rerun all checks" start the runs of Actions, and the check runs that belong to none, again,
  as Orca does. These cannot be taken back, so a refusal says how many were already started.
- "Edit title" replaces the title and shows the old one in the question.
- "Link another PR" keeps a pull request of the same repository with the workspace, as `reference add` does, and the
  panel reads it in place of the one of the branch until it is unlinked. Only this computer changes; replacing and
  unlinking are asked about.
- A new pull request of a branch with commits that are not pushed is "Push & Create": the branch is pushed (never
  forced) and then the pull request is made. The same holds for the form of the tasks and of the other forges.

The comments of the panel have their reactions and take new ones, those on the lines and those on the whole, sent at
once as on the page of an item. A comment of GitLab or of another host has none.

Not built from Orca: sending comments to an agent, and these actions for GitLab and the other hosts in the panel (a
merge request of GitLab has them on its page).

As in Orca, a comment that was hidden on GitHub (spam, outdated, off topic and so on) is one line that says by whom it
is and why, and opens to it: on the page of an item, on the lines of its changes and in the Checks panel. It counts as
resolved: it is not put into a prompt for an agent.

## Whether a pull request can be merged (ported from Orca)

The Checks panel says of a pull request of GitHub what Orca says. The button that merges is named after the way the
repository merges by default; where GitHub does not let it, it is disabled and named after what stands in the way
(conflicts, a missing approval, asked changes, behind its base, a merge queue, a draft), or it turns auto-merge on or
off where that is offered. A merged pull request offers to delete its workspace, asked as from the sidebar.

- Auto-merge is asked of GraphQL (`enablePullRequestAutoMerge`), because `gh pr merge --auto` merges at once when
  nothing is in the way; a merge queue is used as Orca uses it. Both, and turning it off, are asked about first.
- With conflicts, the panel names the conflicting files and how far the branch is behind: the base is fetched (at most
  once a minute for a base) and merged with `git merge-tree`, whose objects go to a directory that is thrown away, so
  the work tree and the repository keep what they had. "Resolve" hands the files to the agent of "Conflict resolution".
- A skipped check counts as passed, a stale one as failed and one that waits to be approved as pending.

## Marking the files of a pull request as viewed

The page of a pull request has the tick "Viewed" of Orca on each changed file, and says how many are. GitHub keeps
the marks (`markFileAsViewed`), so they are those of its website. As in Orca, the tick is shown at once, sent without
a question, and taken back when GitHub refuses; the marks of at most three hundred files are read, and a file that
changed since it was marked counts as not viewed. A file beyond those has no tick.

## Stacked pull requests (ported from Orca)

github.com only. The Checks panel shows the stack of a pull request as a map that unfolds, the top first. Its merge
button merges "through" the pull request: it and everything below it, at once, by `merge-async`, which is polled for at
most three minutes. It is held by the lowest of those that is a draft, closed, in conflict, not approved, behind or
blocked, and says which. It asks first and names the pull requests that land. Where the base has a merge queue they are
queued together, without a choice of method. When the base that is typed for a new pull request is a branch other than
the default one and has an open pull request, the new one can be stacked on it: it is made and then put on the stack
(a retry only does the second step).

Not built: merging through a stack from the page of a pull request or the list (Orca's page does not either), and
stacking from the form of the Tasks view.

## Merging a merge request from the panel (ported from Orca)

An open merge request of GitLab has the merge button in the Checks panel. It squashes, and its menu has squash, merge
commit, rebase and Close MR. Where GitLab does not say `mergeable`, the button says what stands in the way instead and
the ways to merge are off. A draft has "Mark ready for review" and a closed one "Reopen MR". All of them ask first and
show the `glab` command; a merge is held to the commit that was read (`--sha`), except a rebase, which replaces it.

## The tabs of the right sidebar (ported from Orca)

The tabs are in Orca's order (Explorer, Agents, Source Control, Checks, Ports; Home and Chats in the home of a bot) and
are dragged, or moved by "Move left/right" (up and down when they are beside the panel) in their menu. The same menu,
also that of the room beside them, has "Activity Bar Position": above the panel or in a column at its right. Both are
kept with the window, the order in the home of a bot apart. Orca's hiding of the tabs of plugins and its "More" menu
have nothing to work on here: there are no such tabs, and these fit the narrowest sidebar.

## Downloading a file of an SSH host (ported from Orca)

A file in the view of a workspace of a host has "Download" in its menu, as in Orca's explorer. It asks where to save it,
`cat`s it over `ssh` into a file beside that place, and moves it there when all of it arrived, unless what was there
changed meanwhile. "Open" then opens it. Folders are not offered, as in Orca.

## Too many changes (ported from Orca)

The uncommitted changes of a workspace are listed up to 1,000: what is staged or in conflict always, then what git
knows, then new files. A banner says so, with "Stage All" (which stages everything, also what is not listed) and
"Retry". Where one of Orca's known folders (`node_modules`, `target`, `vendor`, …) is there and not ignored, it is
offered to be added to `.gitignore`. Orca offers that in a toast once; here it stands under the banner until it is
answered.

## The files of a pull request (ported from Orca)

- The changes of all files stand under each other, with the tree of the files beside them (filter by name, by ending
  and without the viewed ones; it can be put away). The files that are viewed are folded when they are first shown, and
  a file is folded when its mark is taken by GitHub.
- "Unified" or "Split", "Hide whitespace", "Wrap lines", "Expand all" and "Collapse all", as in Orca. "Hide whitespace"
  and "Wrap lines" are the settings of the diffs of the workspace, so they hide what those hide (changes of the amount
  of white space, unless a file has no other).
- The unchanged lines need all of the file: both sides are asked of GitHub when the tab is first looked at, the old one
  from the commit the pull request started from, as Orca does. They are asked for at most 100 files at once and before
  any is shown, where Orca asks for a file when it comes into view; the rest, binary files, links, submodules and files
  over 8 MiB are shown as `gh pr diff` gives them.
- A comment is put on a line by pressing it; only a line that the patch of GitHub has takes one. The comments that are
  on lines stand under them.
- Not built: selecting several lines for one comment, resizing the tree, restoring where the list was scrolled to.

## Whether a pull request can be merged, on its page (ported from Orca)

Under the tabs of the page a strip says where the pull request stands, with the words and colours of the Checks panel,
or how many checks are failing or were cancelled. It holds the one action that moves it on: "Reopen", "Ready for
review", or the merge button with its menu (auto-merge first where that is what can be done), and "Open on GitHub"
where there are conflicts. These buttons are no longer under the conversation. Merging asks first, as before.

Not built from that strip of Orca: "Fix checks", which starts an agent (the Checks panel of the workspace has it), and
its own "Approve" (the one under the conversation stays).

## The activity of an issue (ported from Orca)

The page of an issue puts what happened to it among the comments, each at its time: assigning and unassigning, being
mentioned by another issue or pull request, closing (with the reason and the pull request that did it), reopening and
moving between the columns of a project; "mentioned" is left out, as in Orca. At most 300 events are read, and when
they cannot be read the page is shown without them. A pull request shows no events, as in Orca. The events are without
avatars.

## Pictures and avatars of what others wrote

As in Orca, the pictures of what Orca shows as a document are fetched and shown: the description and the conversation
of an item of GitHub, the output of a check, the description of a merge request, and the description of a Linear issue
and the descriptions and comments of a Jira issue. Where Orca shows only the link (the comments of the Checks panel, of
GitLab and of Linear), so does this. It tells the host of a picture that it was looked at, as with Orca and a browser.

- A picture is asked for with `curl`: http and https only, 10 MB at most, or out of a `data:` address. An SVG that
  names other pictures is not drawn, as it could name files of this machine.
- A token goes only to its own address: the Linear key to `uploads.linear.app`, and the Jira token to the site of Jira,
  and `curl` drops it when the answer sends elsewhere.
- Who wrote a comment is shown with their picture, or with their initials: GitHub's from `<host>/<login>.png` (a bot has
  none), the others as their answers name them.
- The picture of a bot stands on the tabs of its chats, on the card of a workspace that it made and beside a message
  that it sent to another, and the author of an issue or a pull request has theirs in the card of its link.
- Missing: the pictures of a private repository of GitHub that only its page can show, which Orca gets through the
  HTML that GitHub makes of a text; and avatars in the lists, the menus of people and the events of an issue.

## Closing an issue as a duplicate

As in Orca, the page of an open issue closes it as a duplicate of another one of the repository: the number is typed,
or one of the issues that the list has loaded is chosen. It is `gh issue close --duplicate-of`; where `gh` is older than
2.88 and has no such flag, the `closeIssue` mutation is run, as Orca does. It is sent without a question, like the other
ways to close an issue.

## Words that are not understood

A first word that is no command of orcxide, and no program that can be run, is an error with the help, as in Orca's
CLI, and so is a flag that orcxide does not have. Without this a mistyped command opened a window. `orcxide PROGRAM`
still opens one with PROGRAM in its first terminal; `orcxide -- PROGRAM` does when the program has the name of a
command.

## Find in page and zoom of the browser view (#496, #497)

- The DevTools protocol has no find of its own, so a script in the page marks the occurrences with custom highlights,
  which changes nothing of the document. It searches the text that is shown, from one inline element into the next;
  not frames, shadow trees, or what is written in fields, which Chrome's find does.
- A zoomed page is given that much less room and draws each of its pixels that much larger, through the same override
  that gives it the size of the view. The steps are Chrome's, as in Orca, and the zoom is kept for each site (the host,
  whatever the scheme and port; a file for itself) in `orcxide-zoom.json` of the profile. The menu has Orca's one row
  (out, the percentage, in, reset), and the chip beside the address shows only for a site with a zoom of its own.
- "Viewport Size" has Orca's presets, kept for each tab and over restarts, with their touch and, on phones and tablets,
  the identity of a phone. A screen that does not fit the view is moved over by the wheel before the page is scrolled,
  or by its scrollbars, as in Orca.
- "Appearance" and "Fit to Width" are kept for each site (the host, whatever the port; a file for itself) in the
  directory of the profile, as in Orca. A site without an appearance matches the window. A step of the zoom stops
  fitting.
- An agent of Orca acts on the page that is seen. `orcxide browser` speaks to the browser in connections of its own, and
  what a page is told ends with the connection, so the view keeps the size, zoom, "Viewport Size" and appearance it last
  showed in `orcxide-view.json` of the profile, and a command gives them to the page before it acts.
- The menu is in Orca's order. "Open in default browser" takes web pages only, as in Orca: a page of a file stays in
  the browser of orcxide.
- The keys are those of the context `Browser` in the shortcuts, so that they can be changed and do not meet those of
  the terminal. The menu of the toolbar (`…`) holds what Orca's browser menu holds of what there is.

## History of the browser view (#498)

- The visited pages are kept in `browser-history.json` beside `projects.json`: 1 000 at most, the last one first. A
  visit is counted when the view finds a tab at another address than before, so what a page does while nothing is asked
  of it, and what `orcxide browser` does while the view is closed, are not seen.
- The suggestions are ranked as in Orca. Orca's completion of the host inside the bar, its search rows, the previewed
  documents, "Switch to tab", favicons and the Undo of "Clear history" are not there.

## Downloads of the browser view (#499)

- A connection to the browser has it write each download into `.orcxide-downloads` in the Downloads directory, under a
  name that the browser makes. A whole file is then linked under its own name, or one with a number when that is taken,
  so that nothing is ever written over, and nothing is opened or run unless "Open" is pressed. The name a page gives
  keeps no directory and no leading dot.
- The list is under the toolbar, as in Orca, and is not kept after orcxide ends. What is downloaded while the view was
  never opened is not listed, and a part of a file is left in that directory when orcxide ends while it is written.
- Orca's choice of the directory and its copy of a download from another host are not there.

## Context menu and developer tools of the browser view (#500, #501)

- A press of the right button reaches the page first. A page that takes `contextmenu` shows its own menu; otherwise a
  script says what is at the point, and the view shows Orca's items for it. Frames are not looked into. Spelling
  suggestions and the items of extensions are not there. "Paste as Plain Text" does what "Paste" does: what is pasted
  is plain text here already.
- "Save Image" writes what the page loaded and lists it with the downloads.
- The developer tools are the front end that the browser serves itself, which speaks to the browser's port. As in
  Orca they are docked to their tab, under the page or at its right, with the divider dragged between 15% and 85% of
  the pane (40% under, 45% at the right at first). Orca puts the view of Chromium in the pane; the browser here has no
  window, so the tools are a page of their own that no list of tabs has, streamed as the page is, and what is typed and
  pointed at is sent to them. They are closed with their tab, and Ctrl+W in them closes them.
- "Open in separate window" of Orca is "Open in a tab" here, for want of a window. A browser that the settings give a
  window has the tools in a tab, as before: a page behind in a window draws nothing to stream.
- What is copied in the tools stays in the clipboard of the browser, which is not that of the desktop; the pointer
  keeps its shape over them; and the zoom and find keys of the view act on the page.

## Web links of terminals (#502)

- "Link routing" in the settings (`browser.open_links_in_app`, off) has Ctrl+click on a web link open it in the view,
  in a new tab unless the tab shown is empty. Shift as well leads to the system browser, or, with "Hold Shift to open
  in Orcxide" (`browser.open_links_modifier_inverts`), to the other of the two. An address that asks to sign in for a
  program (OAuth) always goes to the system browser. The links elsewhere in the window, Orca's "Open links as" and
  "in the background", and its question at the first link are not there.

## Ports (#521)

The card of a workspace has the plug of Orca for its ports, which lists them under the pointer. Orca lists them in the
hover card that the plug opens with the other details of the workspace; here the card holds the ports alone.

The status bar card and the Ports panel follow Orca, except:

- "Stop Process" acts at once, as in Orca. The process is looked at again behind a `pidfd`, so one that took over its
  number is not signalled, and it gets `SIGTERM` as in Orca.
- A port is opened in the built-in browser. Orca's address as a terminal advertised it, the titles and icons of pages,
  and "Copy Details" are not taken. For the labels on `localhost`, see "Localhost worktree labels".
- **SSH hosts.** What listens on a host is read from its `/proc/net/tcp`, so a port has no program name there and only
  Linux hosts are read. A forward is an `ssh -N -L` of its own, bound to `127.0.0.1`; it is held by the window and
  ends with it. Orca saves forwards and restores them; here the lasting ones are `forward` of a repository in the
  configuration.

## Resource Manager (#522)

- The segment of the status bar says how many terminals run, with those of no tab in brackets, and opens the card.
  The memory of a terminal is that of the processes of its session in the process table; that of a workspace also
  counts what runs in its directory. Linux only.
- A terminal has no tab when the daemon runs it, no tab of this window shows it, and no window or command receives
  its output. So one that a command of the CLI started and left is listed, and one that another window shows is not.
  The daemon is asked again before they are ended. A daemon from before this says neither, so it lists none.
- Ending asks first and names what runs, but for terminals with no tab in which nothing runs, which are ended at once,
  as Orca ends what it knows to hold no agent. "Kill all sessions" leaves the window with one new shell.
- Not taken from Orca: the processor time of each terminal, history graphs, the groups of its own processes,
  remote machines, and choosing several terminals.

## Activity inbox (#524)

- As Orca does, the items of bots that wait for the owner are listed too, with read, unread and clear: cleared until
  someone else moves the item, unread when someone else moved it after the owner's last look. **Not as Orca:** they are
  listed above the agents rather than among them by time, have no popover (a click opens the item on the bot's Home),
  cannot be picked with others, light no dot on the rail, and access requests are not listed.
- The Activity page lists on the left and shows the chosen agent on the right. Choosing reads it. What is read while
  only the unread are listed stays listed until the filter is chosen anew, so rows do not vanish under the pointer.
- The detail is what the hooks of the agent kept: its first request and its last reply, question or requested tool.
  Orca shows the live terminal there; here "Open" goes to the terminal.
- Not taken from Orca: the bots' items and the grouping of threads.

## Subagents and workers in the sidebar (#530)

- Claude Code is now also asked for `SubagentStart` and `SubagentStop`. The subagents are kept beside the status of
  the agent, one line for each event, and are forgotten when the agent is given its next prompt or ends.
- A worker is listed under the terminal that started it, as long as it works or its terminal is kept. Its own tab,
  once opened from that row, gets no row of its own. Workers of workers are listed one level deep, as in Orca.
- The Resource Manager does not count the terminal of a worker that still works among those with no tab.
- Not taken from Orca: the description of a subagent and the roster read from transcripts, subagents of other
  agents, and teammates that idle between turns.

## Space (#532)

- The Space view is the second view of the cleanup of worktrees, and deleting from it goes through the same question
  and the same removal: nothing is forced, so git refuses what changed since. Only the workspace as a whole is
  deleted, as in Orca; a single folder in it is not.
- Sizes are the blocks on disk. A file with several names counts once in each workspace, and a workspace inside
  another counts by itself.
- As in Orca, nothing is scanned until "Scan workspaces" is pressed, a scan can be cancelled, and the last result is
  shown until the next one is done. It is kept in `workspace-space.json`, beside the log of the removals, without the
  folders, which a new scan finds again.
- As in Orca, a chart shows each workspace by its size, the small ones in one box; a box zooms into the folders at the
  top of its workspace. The table is filtered by text, to what can be deleted, and ordered by any column.
- "Deletable" is what the other view can remove: not the main checkout, and git found no changes.
- Not taken from Orca: sizes on a remote host (orcxide has no projects on one), and the hover card of a row with what
  blocks its removal.

## Notebook cells (ported from Orca)

The notebook view of an `.ipynb` edits and runs its cells, in place of the Markdown that was made of it.

- The text of the file, held by the source editor of the tab, is the one truth. What is done to a cell is spliced into
  it at once and leaves every other byte as it was, so that saving, autosave, the question before closing and what
  another program writes work as for any file, and nothing that orcxide does not know is lost.
- A notebook is opened up to 16 MB (Orca: 128 MB), and past 2 MB its source is not colored.
- A cell runs only after "Run Notebook Code?" was answered for the notebook of that tab. The interpreters of a
  `.venv` or `.conda` of the workspace are not run before that either.
- The kernel is Orca's bridge script, given to the chosen Python with `-c`, in the folder of the notebook. It and the
  kernel end with the tab, and with orcxide. Only Python, and only files of this computer.
- The chosen Python is remembered as long as the tab is open (Orca keeps it for good).
- Not built from Orca: moving the cursor from cell to cell by the arrows, the picture of a run in the file explorer,
  and stopping the kernels of a worktree that is removed.

## Handing a conversation to another agent (ported from Orca)

- "Hand off to agent" is in the menu of the pane that an agent runs in and in that of a past session. The new session
  is a conversation of its own; the old one and its transcript are only read.
- The words the new agent gets are Orca's, with the name of this program. It is told where the transcript is, not given
  its text; only without a transcript is the end of the screen handed over, at most 36 000 characters.
- As in Orca, Claude Code gets them unsent, so they can be read and changed first; the other agents start on them.
- Orca's "Fork from this response" belongs to its own chat view and is left to the work on the chat.

## Tools in the chat (ported from Orca)

- A call of a tool is one line, with Orca's words; it opens to its output, and a call that edits files to the changes,
  removed and added lines marked. The changes are read from what the call was asked (`Edit`, `MultiEdit`, `Write`,
  `apply_patch`), not from the files, so they stay as they were said even when the files change later.
- At most 64 000 characters of an output and 400 lines of the changes of a file are kept. The row shows the first
  4 000 and "Show full output" the rest; of a longer output it says how much is shown. Orca reads the whole output from
  its own host; here the conversation is read from the transcript and what is kept is bounded.
- "Copy diff" copies the lines of a card as a patch without its headers, as Orca does.
- Orca also folds a run of calls into one, sums the changes of a turn and highlights the code; not here yet.

## Search in the chat (ported from Orca)

- Ctrl+F in the chat finds messages from the latest on; Enter goes to the earlier one, Shift+Enter to the later.
- The message that is found is marked as a whole; Orca marks the words. The output inside a closed row of a tool is
  not searched.

## Messages that wait in the chat (ported from Orca)

- A message written while the agent works, or while Claude Code asks for permission, waits above the field. One is sent
  each time the agent reports that its turn is done; "Steer" sends it at once, "Edit message" takes it back into the
  field. Commands and messages with files are sent at once, as before.
- Nothing is sent to a pane whose agent ended, and after Stop the queue is paused until "Resume".
- The queue is saved with the layout of the window, by the sessions of the panes, and comes back with it; where a new
  process stands in the place of one that is gone, it comes back paused. Nothing is sent while no window is open: Orca
  sends from its host, orcxide types into the terminal from the window.
- "Send all", with two messages or more, types them as one message, numbered and separated as Orca does. It waits for
  an open permission request.
- Orca's "Interrupt & send" is for agents whose own transport takes nothing in the middle of a turn; a terminal takes
  it, so "Steer" is what there is. Orca also reorders the queue; not built.

## Default agent, workspace directory, branch prefix, interface and "Open in" (#515)

As in Orca. The default agent is "Auto" until one is chosen: the first installed one of Orca's order is preselected
for a new workspace, where before this none was. "Blank Terminal" gives the old behavior. The workspace directory and
the branch prefix go along with the request for a worktree, so the daemon needs no settings; a daemon that was started
before this ignores them until it is restarted. The location of a project stands before the shared directory. The
prefix is the Git username unless changed: `github.user` or `user.username`, the account of `gh` for a repository of
GitHub, else `user.name` when it can be part of a branch; a branch that is asked for by name keeps it.

The zoom is Orca's levels, done by the size of the font that all sizes in `rem` follow: what is sized in pixels does
not grow, and the terminal keeps its own zoom. "Open in" apps are a command and its arguments, split at spaces and run
without a shell. Not built from Orca: the icons of the apps, the list of installed fonts, and the zoom keys outside of
terminals.

## Environment variables and the setup policy of a project (#516)

- Variables follow Orca: names of `A–Z`, `0–9` and `_`, plain text in the registry, given to the terminals, agents
  and scripts of the checkouts of the project. They are passed in the environment of the process, not on its command
  line; what a terminal is asked with itself wins over them. The daemon adds them, so that terminals made by the CLI
  have them too; a daemon from before this gives none until it is restarted.
- Values that must not be in a plain file are secrets; see below.
- "When to run" is "Ask every time", "Run by default" (the usual) or "Skip by default". Skipping leaves out the setup
  script and the default tab commands; default tabs without a command still open. Where there is no dialog (a
  workspace for a task), a project that asks does so before anything runs, also for accepted commands.
- The choice does not replace the trust prompt: commands of `orca.yaml` still run only once accepted.

## Sparse checkout presets (#517)

- Presets follow Orca: a name of at most 80 characters, unique whatever its case, and directories under the root of
  the repository. They are part of the settings of the project in the registry and are saved as they are made.
- The dialog of a new workspace offers "Full checkout" (preset selected) and the presets, and makes or edits one in
  place; the settings of the project do the same and delete. Directories typed with the name (`name: dirs`) win over
  the preset.
- "Add a folder" lists the folders that git follows in the repository, one level at a time, and adds the chosen one as
  a line; typing stays. Differences from Orca: the list has no search field, and a repository on a host has no list.

## Emoji on a workspace (#518)

- As in Orca the emoji is part of the name of the workspace: the name field of a new workspace and of "Edit
  workspace" has an emoji button, turns `:shortcode:` into its emoji and suggests some while one is typed. Return takes
  the first suggestion. A new workspace is shown by the name that was typed; its directory and branch keep no emoji.
- The emoji and shortcodes are those of the `emojis` crate (GitHub's gemoji), where Orca uses those of Emojibase; a few
  shortcodes differ.
- Not built: arrow keys in the suggestions.

## Floating terminal (#519)

- As in Orca it is off until it is turned on. A button over the window (or in the status bar) and Ctrl+Alt+A show and
  hide a panel with terminal tabs of its own, over any workspace; hiding it stops nothing. It is moved by its title
  bar, resized from two corners and maximized. Its tabs, place and size are remembered with the window.
- New tabs start in the home directory or in the one of the settings. While it has the focus, the keys for a new tab
  and for closing are about its tabs.
- Closing the last tab of all workspaces leaves the window on its landing page, under the panel.
- All edges and corners resize it, as in Orca.
- `terminal create`, `list` and `close --all` take Orca's name of the panel, `--worktree global-floating-terminal`. A
  new tab needs an open window, as a split does, and does not show the panel. It is refused while the panel is off,
  as a shell that nobody can see would be left behind.
- The panel opens without a tab and stays when its last one is closed, and then offers a terminal, a new or an existing
  Markdown note, a browser and hiding it, as Orca's. New notes are made in the directory of the panel.
- The window has one editor per file and one browser. A file that is opened as a note leaves the groups of the
  workspaces, and while the panel shows its browser the browser tab of a workspace is empty (Orca has a page for each).
  The pages of the panel are its own, as under Orca's `global-floating-terminal`.

## Secrets of a project (#516)

- As in Orca, a project has named secrets, and each is a typed value or a reference to AWS Secrets Manager or
  1Password. They are resolved when a terminal of the project is opened (waiting 3.5 s at most, as in Orca) and for
  its setup and archive scripts. `projects.json`, now readable by its owner alone, holds the names and references.
- A typed value is in the keyring. Orca seals it with a key from the keyring and refuses to keep it where that key is
  not protected; orcxide gives the value itself to the Secret Service with `secret-tool` (libsecret), on its input.
  Without `secret-tool` or a keyring nothing is saved and the reason is shown. No value is put on a command line or
  in a file or log of orcxide; the output of a failing script has the values replaced before it is shown.
- The programs of a terminal, and whatever runs as the same user, can read what the terminal was given, as in Orca.
  What a program prints into its terminal is kept with the saved screen like any other output.
- `op read` and `aws secretsmanager get-secret-value` are run as they are on the computer; what they give is kept in
  memory for 5 minutes. Orca's names that a secret cannot take are refused, and those starting with `ORCXIDE_`.
- Not built from Orca: the page that connects a provider to a project (account, region and profile are fields of the
  secret instead), the screens that connect a provider for a project ("Secret connectors"), secrets of another host and
  one `op inject` for several references. Orca has no command line for secrets.
- As in Orca, `secrets:` of `orca.yaml` declares names; no value or reference is read from the file. A declared
  secret is listed in the settings as "Not set" and can not be removed there. The Source Control panel says which
  secrets that were added here have no value or can not be had, with "Configure". As Orca's banner, it says nothing
  of the secrets that the file declares, and every secret added here is required, so `required` changes nothing. A secret that cannot
  be had in time is left out of the terminal without a word; "Check" says why.

## Editor operations (#547)

- The keys are those of Orca's editor on Linux (Monaco): Ctrl+G, Ctrl+D, Ctrl+Shift+L, Ctrl+/, Shift+Alt+A, Alt+Up/Down,
  Ctrl+Alt+Shift+Up/Down (copy lines), Ctrl+Shift+K, Ctrl+Enter, Ctrl+Shift+Enter and Ctrl+Shift+\\.
- In the text of a file they come before the keys of the window: Ctrl+Shift+Enter does not zoom the pane there.
- Ctrl+L shows the right sidebar in the text of a file too: Orca takes the key before its editor sees it. Joining
  lines has no key, as Monaco has none on Linux.
- Ctrl+U puts the cursors back where they were, up to 50 places, until the text changes.

## Claude Agent Teams (#548)

- `orcxide claude-teams` works as `orca claude-teams` does: Claude Code is run with Agent Teams and a `tmux` on its PATH
  that is orcxide. Nothing is written into the configuration of Claude Code.
- The team is served by the command itself, not by the window or the daemon: it ends with the leader. The panes are
  terminals of the daemon, and stay when it ends.
- The window is told to show a pane and does not answer. With no window open, the pane is refused; a window that does not
  show the leader leaves the teammate running without a pane.
- A teammate's pane runs its command in `$SHELL -c` without a login shell, so that the PATH stays, and does not report a
  status of its own.
- `kill-server`, `kill-pane -a` and other commands of tmux that Orca does not take are refused.
- Not built: the "Claude Agent Teams" entry of Orca in the list of agents.

## Automations and cleanup rules from the command line (#549)

- `automation edit` changes only what is named. Writing over a value, and marking a run failed with `cancel-run`, need
  `--force`; switching an automation on or off does not.
- `workspace cleanup` has Orca's commands over the rules of orcxide, which are judged as the window does. Turning one
  on and `run` need `--force`, which Orca does not ask.
- `run` judges as the window does, and takes a worktree for used when the saved layout, a terminal of the daemon, a
  running process, review notes or a draft is in it.
- Not built: `automations watch-pr`, which needs a bot to be woken by the events of one pull request.

## The rest of Orca's commands that are built (#549)

- `status`, `open`, `account select`, `agent models`, `agent hooks status|on|off`, `file open-changed` and
  `diagnostics memory` take Orca's words.
- Replacing a selected account and `agent hooks off` need `--force`.
- `file open-changed` opens diffs unless `--mode edit` or `both`, as in Orca; a diff here is of all uncommitted changes,
  not of the staged or the unstaged ones.
- Not built: `mcp connect` and `mcp exec`, which Orca writes into the configurations of agents; orcxide hands an agent
  its servers when it starts it.

## Reviews on GitLab, Bitbucket, Gitea and Azure DevOps (#551)

- The Checks panel and the cards ask the forge that `origin` is on: GitLab (a host with `gitlab` in its name) with
  `glab`, the other three over HTTP with the tokens they are already listed with. GitHub is asked as before.
- Checks are the jobs of the pipeline of a merge request (with the pipeline itself), the build statuses of Bitbucket
  and Gitea, and the statuses of an Azure DevOps pull request, or else of its commit. The log of a GitLab job is read
  in the panel; a check of the others opens its own page.
- A card shows the review of its branch and, when the review is open, the mark of the worst of its checks. Cards of
  GitHub show no checks, as before.
- Creating is done at once. No draft is offered for Bitbucket, as
  Orca asks none of it. Gitea marks a draft with `WIP:` before the title.
- The review of a branch is looked for in the repository of `origin` only; one from a fork is not taken for it.
- As in Orca, the panel shows what was said on a merge request of GitLab and resolves its conversations, at once and
  without a question; answering and commenting are on its page. Orca reads no conversations of Bitbucket, Gitea or
  Azure DevOps, so none are shown.
- A merge request of GitLab can be linked to a workspace by hand, by its number or address, from the panel; it is then
  shown in place of that of the branch. Orca enters it in the dialog of the workspace.
- Not taken from Orca: a second branch name (the one followed) for the lookup, and hiding a merged review by the commits
  it holds.

## The page of a merge request or issue of GitLab (#550)

The page has the tabs, actions and words of Orca's GitLab dialog. It is read with `glab api`, so that a project other
than that of the repository (that of a to-do) can be read too.

- As for GitHub: merging, closing and reopening a merge request, and what replaces or removes something are shown with
  their command and asked first; a retry, a comment, an approval and the rest are sent at once.
- Texts go to `glab api --input -` as JSON on its standard input: none is read as an option or a file, and none is
  seen in the list of processes. Closing, approving and merging use `glab mr` and `glab issue`.
- Merging is `glab mr merge --sha=<the commit that was read>`, so what was pushed in the meantime is not merged.
  `glab` sets it to merge when the pipeline succeeds while one runs.
- The list of GitLab heeds the filter of the Tasks view (kind, state, whose, text, page) instead of Orca's own chips.
- To-dos are listed and opened; as in Orca, they are not marked done from the window.
- The page also changes assignees and reviewers, gives reactions to the item, comments on a line of the change and
  merges as one commit (#642). Assignees and reviewers are sent as the whole list of numbers, as the API takes them,
  so what another changed between reading and sending is replaced; the question names who is added and removed. A
  question about a new title or description shows the text that is replaced.
- As Orca, it gives no reactions to comments, comments on one line rather than a range, and leaves the source branch
  to what the project says. Rebasing before a merge is chosen in the Checks panel.

## Settings: Integrations and Tasks (#552)

- A token of Linear or Jira that is typed into the window is kept in the keyring with `secret-tool`, as the secrets of
  projects are (#516). This replaces "stores nothing" of D16 for these two; the other tokens still come from the
  environment. `integrations.json` in the data directory, mode 0600, holds the rest (the Jira site and email, and
  which tokens are in the keyring). Without a keyring a typed token is not kept and the reason is shown.
- The keyring entry names that file, and for Jira the site, so that two data directories have their own and a token is
  not given to another site.
- A token that an earlier version left in the file is moved when the window starts, and leaves the file only once the
  keyring has given it back. Until then it is used from the file and the card says why it is still there.
- `orcxide linear` and `orcxide jira` ask the keyring for the one token they need, unless the environment has one. On
  a machine without a keyring (or over `ssh` with a locked one) the environment is the way.
- Disconnecting needs the keyring to let go of the token; when it cannot, nothing is removed and the reason is shown.
- A token of the environment comes first. A kept token goes only to the address it was kept with: none of the
  `ORCXIDE_JIRA_*` variables of the environment is used with it.
- A token is checked with the service before it is kept, and is given to `curl` on its standard input.
- `gh` and `glab` are asked with `auth status`; signing in is left to their own commands, which the card names.
- The budgets are `gh api rate_limit` and the `RateLimit-*` headers of `glab api -i user`, asked when the section is
  opened or "Re-check" is pressed.
- A hidden source is not asked. Unlike Orca, its setup steps are not repeated under Tasks: they are under
  Integrations. Linear has one workspace and Jira one site.
- Jira is connected as in Orca: Atlassian Cloud with an email and an API token, or with a scoped token and no email,
  which is asked at Atlassian's gateway; or a Server or Data Center of one's own with a personal access token, or a
  username and a password. A Server is asked in version 2 of the REST API. As in Orca, a JQL is searched with a POST,
  and what is typed is Markdown: it is sent as a document of Atlassian's format to Cloud and as wiki markup to Server,
  where typed wiki markup is kept. Orca's extra rules for emphasis beside CJK characters are not ported, and
  `orcxide jira` still searches with a GET. Tested against stand-ins only.

## Terminals of an SSH host live in a relay there (#555)

- As Orca does, a small server is put on the host: `orcxide-relay`, which is the daemon of orcxide run there, with a
  client that joins the terminal of one `ssh` to a session. This replaces "nothing is installed on the host" of #188.
  It is copied over `ssh` into `~/.orcxide-remote/relay-<hash of the program>/` when a terminal is opened and it is
  not there yet. It listens on a socket under `~/.orcxide-remote` only, and writes no output of a terminal to disk.
- The window gives each terminal of a host a key and keeps it with the layout. A lost connection that is made again,
  and a window that brings the tab back, join the session of that key: the same process, with its recent output.
  Queries, clipboard writes and notifications are taken out of that old output.
- The relay that is copied is the one built beside orcxide, or `$ORCXIDE_RELAY`, for Linux hosts of the processor of
  this machine. As Orca carries a server for each system, a host is given the relay for what its `uname -sm` says:
  `orcxide-relay-{linux-x86_64,linux-aarch64,darwin-arm64,darwin-x86_64}` beside orcxide, which
  `scripts/build-relays.sh` builds (those for Linux statically linked, for hosts with an older C library). Unlike
  Orca, the program carries none itself: a relay for another processor or system needs its toolchain where orcxide is
  built. Where no relay runs, the terminal ends with its connection, as before.
- Closing the tab of such a terminal ends its session on the host, after the same question as for any terminal with
  something running. What is left there (the connection was down then, or the host was closed otherwise) is listed
  by the terminal button of the host, and is ended from there after asking.
- Not taken from Orca: the grace period after which the server of a host gives up. A session lives until its program
  ends or it is ended.

## One connection for each SSH host, and ssh asks in the window (#553)

- The system `ssh` stays the client, as before. The connection is shared with its `ControlMaster`: terminals and
  *Connect* make it, the questions asked in the background (`BatchMode`) only use it. It stays for ten minutes after
  its last use. A terminal that forwards ports keeps a connection of its own.
- `ssh` asks through `SSH_ASKPASS`, which is this program. It hands the question to the window over a socket in the
  runtime directory and prints the answer. The answer is kept nowhere else: not on disk, not in a log, not in an
  argument. Cancelling also declines what the same attempt asks next.
- `ssh` asks this way when it is started by *Connect*, *Test connection* or a clone. A terminal asks in itself.
- The hosts that were connected are remembered in `ssh-connected.json` and connected again when the window starts.
  Orca keeps the passphrases of a session in memory; `ssh-agent` does that here.
- The directories of a host are listed with `cd DIR && pwd && ls -1A`, as Orca does.

## Files and changes of a host are worked on in the window (#554)

- A file of a host is edited in the view of its workspace and written with *Save* or Ctrl+S, never by itself. Before
  it is written it is read again: when the host has something else than what was read, the lines that would be lost are
  shown and it is asked whether to overwrite. It is written beside the file and moved into its place, only when all of
  it arrived; a link is not written through.
- What was typed is kept while the window is open, also when another file is looked at. Closing the window asks. It is
  not kept across a restart, which the drafts of local files are.
- Stage, unstage, commit, discard and push are `git` of the host. Discarding asks first and says what is lost. A branch
  without upstream is pushed to `origin`. Signing and pushing use what the host has; nothing is forwarded.
- Quick Open and the search use `git ls-files` and `git grep` of the host, when the workspace in front is on a host.
  The explorer and the Source Control panel beside terminals do not show a host: its view does.

## Files given to a terminal of an SSH host are copied there (#556)

- A file that is dropped, or a picture that is pasted, is copied over `ssh` to `.orcxide/drops/` in the workspace (to
  `~/.orcxide-remote/drops/` for a shell in no workspace), as Orca does with `.orca/drops`, and the path on the host
  is typed. git does not see that directory. Each copy gets a directory of its own, so nothing is overwritten; the
  copies stay until they are removed there. Folders, and files over 256 MiB, are refused.
- The history and usage of the sessions of hosts are not listed. Orca lists neither: its session history says "Agent
  Session History is not available for this execution host." for an SSH host (`src/main/ipc/ai-vault/ai-vault.ts` at
  ac959917b), and its usage scanners read this computer. It scans only other Orca servers, which need pairing.

## The chat of an agent on an SSH host (#556)

- A hook of the agent says, beside its state, where its conversation is: the `transcript_path` of what the hook is given,
  as a title of the terminal. It is taken only for a tab that was started as an agent of a host, and only when it is an
  absolute path of a `.jsonl` file.
- What is new in that file is fetched over `ssh`, without asking anything, each time the agent says something about
  itself, into a file beside its status that only the user can read. Of a conversation over 8 MiB only the end is
  fetched when it is opened. The copy goes when the pane is closed. Orca has an agent of its own on the host; orcxide
  needs `sh`, `wc`, `tail`, `head` and `sed` there.
- What is attached to a message is copied to the host first, as what is dropped on a terminal is, and Send waits for it.
- Not built for a host: the pictures of the conversation, the skills that are offered and the files that `@`
  completes.

## Permission requests in the chat (ported from Orca)

- The card names the tool and shows the whole command, or the changes as the rows of tools show them. Orca's card for
  an agent in a terminal shows a summary of 200 characters.
- Allow and Deny are the keys of Orca's card (`1` and Escape). The second choice of Claude Code (`2`, as Orca's keys on
  the phone have it) is offered only when the hook suggests what it would allow, and the card says what that is. Orca
  offers it also when the hook says nothing about suggestions.
- For `ExitPlanMode` the digits allow more than once, so the card shows the plan and offers only the terminal and
  "Keep planning".
- A choice is sent only while the request that is shown is still the one the hook told last. Of several requests at
  once only the last one is shown, as in Orca; not checked with a signed-in agent.
- Claude Code tells that it asks by its `PermissionRequest` hook, which now also reports that it waits, without waiting
  for the notification. The requests of Codex are shown too, where its hooks are trusted.

## Trust of new workspaces (ported from Orca)

- As in Orca, the folder is said to be trusted in the file of the agent before it starts there, unless
  "Automatically trust folders for agents" is off or the project says "Let agents ask". Both are on by default, and
  trust that was written stays. Claude Code, Codex, Cursor, Copilot, Qoder, Qwen Code, Antigravity and Kimi are
  told. The root, a home and what contains one are not trusted for the agents that extend trust downwards.
- A conversation that is resumed or restored is not written for.
- Not built from Orca: SSH hosts, and taking the trust of Codex and Antigravity back when its worktree is deleted.

## Keys for what could only be clicked (ported from Orca)

- The names and default keys are Orca's on Linux. Orca has the same key twice for two pairs, and the one of the view
  wins: Ctrl+L is the address bar in the browser and the right sidebar elsewhere; Ctrl+Shift+A adds a review note on
  selected lines of a diff and starts an agent elsewhere (also in a diff with nothing selected).
- Ctrl+C grabs an element only while the page does not have the keyboard: in the page it copies, as in Orca.
- A key that the user gave to another action stays with that one.

## Muted notifications and warnings of the machine (ported from Orca)

- As in Orca, "Notify about hidden workspaces" is off: a worktree that a Hide switch of the list takes out says nothing;
  choosing which projects are listed mutes none. SSH hosts can be muted one by one.
- A disk under 10 GB free (5% on small disks), 10 browser tabs unseen for 4 hours and 5 GB of chat history are each
  said on a card, at most one a day, then by the week (the disk by the day, the history once). Only the disk is said in
  the first 10 minutes. Each can be turned off.
- Not as in Orca: without Memory Saver the card of the tabs closes them; without a list of old chats to delete the card
  of the history, of Claude Code's and Codex's, opens its folder. Unread marks of muted workspaces are kept.

## Completion, hover, diagnostics and places in the editor (#558, ported from Orca)

- Orca's Monaco suggests the words of a file, has the language services of JSON, CSS and HTML in its own workers, and
  completes TypeScript and JavaScript; it turns their diagnostics and hovers off, as its sandbox cannot
  see the project, and so does orcxide. orcxide has no such workers: it speaks the Language Server Protocol to the servers that are already
  installed, found in `PATH`: `typescript-language-server`, `vscode-json-language-server`,
  `vscode-css-language-server` and `vscode-html-language-server` (the last three are in `vscode-langservers-extracted`).
  Nothing is downloaded. A server starts for the workspace when the user opens a file of its language, and ends with
  the last of those files.
- Without a server, and until one answers, the words of the file are suggested; there is then no hover, no problem
  and no definition. The check of JSON against its schema is as before.
- TypeScript does not fetch type declarations (`disableAutomaticTypingAcquisition`), and the JSON server fetches no
  schema from the network. The TypeScript beside the server is used, not the one inside the workspace, so that opening
  a file runs nothing of the repository; plugins of the workspace are not loaded.
- Problems are marked for the file that is shown, within a second.
- A symbol of the workspace is found as Orca finds it, without a server: type `#` and two characters in Go to File,
  or press Ctrl+Shift+S in the editor, as in Orca. Orca parses the files with
  tree-sitter; here declarations are read line by line, so a few are missed and a few are taken for one.
- Alt+Left and Alt+Right go back and forward between places of the editor, with Orca's history for each workspace.
  Places in diffs are not kept.
- Going through code is in "Going through code without a language server (#640)".

## The Git Graph (#640)

- "Graph" beside the scope of the changes opens a tab with the commits of the current branch or of all branches, 50 at a
  time, with Orca's lanes and colors. Clicking a commit shows its message and files; "Open diff" and a file show them in
  the diffs.
- Check out branch, Create branch here, Check out commit, Cherry-pick and Revert each ask first, naming the commit and
  what moves. None of them throws away what is not committed: `git` refuses, and that is said.
- The button of what is shown opens "All branches", "Current branch" and a search of the branches and tags, where
  several can be ticked; they are shown when the list is closed. The choice is kept for each workspace over a restart,
  and names that are gone are dropped from it.
- A branch that another workspace of the repository has checked out has an arrow that goes there. The menu of a name
  copies it, checks it out or goes to its workspace.
- The edge of the column of the graph is dragged to widen it. The next commits are read when the end of the list comes
  into view; "Load more" stays for when that did not help. The tab is back after a restart.
- A search lists at most 100 names. Orca has no abort or continue in this tab, and neither does this.

## All changes (#640)

- "All changes" of the scope menu is what "Branch" was: each file once, compared from where the branch left its base to
  what is in the worktree, and "View all" shows them in one view. The list sets apart what is staged, what else is not
  committed and, under "Committed on Branch", what has nothing uncommitted.
- Unlike Orca, a file that is changed both in commits and since is listed once, with one diff of both; staging and
  discarding stay in "Uncommitted", which also stays the scope that is shown first.

## Going through code without a language server (#640)

- With a server that answers, definitions, references and signatures are what it says. Without one, or when it knows
  none, the text of the files is read, in Orca's order: the file that an import path names, the declarations in the
  file, what its imports say (with re-exports and the `paths` of `tsconfig.json`), the files of the package, and the
  likeliest of the other files of the same language.
- Orca reads the syntax with tree-sitter; here lines are matched against its patterns of declarations and imports, with
  comments and strings blanked first. Imports are followed for TypeScript, JavaScript, Python, Rust, Java, C and C++,
  Ruby and PHP. Of Orca's resolvers, those of Composer autoloading, Go modules, Swift and Kotlin packages and other
  build files are not ported; names of those are found by the search of the workspace.
- Peek Definition (`Ctrl+Shift+F10`) and Go to References (`Shift+F12`) list the places under the editor, beside the
  lines around the chosen one; Monaco draws this inside the text, between two lines, which gpui-component's editor
  cannot. The preview cannot be edited. `F12` on a declaration lists what uses it, as in Orca.
- The signature of a call comes up after `(` or `,`, or with `Ctrl+Shift+Space`, in a bar under the editor, not at the
  cursor. Its overloads are not stepped through.

## Settings of the editor (#559, ported from Orca)

- `[editor]` holds them, with Orca's names, defaults and words. So the minimap is now off unless switched on, and the
  diff of one file shows the whole file unless unchanged lines are collapsed.
- Ligatures "auto" joins letters only in the fonts of Orca's list.
- Without "Show whitespace in diffs", Orca's Monaco ignores white space at the ends of lines. git has no option for
  just that; `--ignore-space-change` is used, which also ignores a change of the amount of space inside a line. A file
  with no other change is shown with them.
- Blame of the line of the cursor is in the status bar, and beside the editor when asked for; Orca writes the latter at
  the end of the line, which the editor component cannot.
- An editor theme apart from that of the window is not built: the editor component takes its colors from the theme of
  the whole window.

## Dropping, moving and undoing in the explorer (#557)

- As in Orca: Ctrl and Shift choose several rows, dragging moves them into the folder they are dropped on (a file row
  stands for its folder; a closed folder unfolds after half a second), files dropped from another program are copied
  in (symbolic links are refused), and Ctrl+Z, Ctrl+Shift+Z or Ctrl+Y undo and redo up to 50 steps. Renaming,
  moving, making and deleting a file can be undone, each entry of a selection as a step of its own. A copy, Duplicate
  and deleting a folder, a link or a file over 5 MiB end the history, so that undo does not step past them. The
  history is of the folder that is shown and is not kept.
- Unlike Orca, which gives a dropped file the name of a copy and refuses a move onto a taken name, both ask: "Keep
  both" (Orca's copy name) or "Replace". Replace moves what is there to the trash, only once the copy is whole, and is
  not offered where it would take what is coming with it. Where the trash refuses, nothing is replaced.
- Not from Orca: with Ctrl held, a drag within the tree copies, and Duplicate takes all chosen files.
- Undo and redo never write over anything and never remove what changed since: they say why instead. Where the step
  would remove a file with unsaved changes, it asks.
- `gpui-pre` does not count a file dragged in from another program as the pointer, so after a key press the drop finds
  nothing under it. The explorer sends the window a move of the pointer then. The drops onto a terminal and the chat
  have the same fault of the library and are not changed here.
- As in Orca, the list moves while something is dragged within 48 points of its top or bottom, faster nearer the
  edge; several chosen rows are dragged together, five of them named beside the pointer, and a terminal or the chat
  takes them all.
- As in Orca, one file (not a folder, not several) can be dragged out of the window to another program; dragged back
  in, it is still a drag of the tree. It is offered as a copy only: a file manager that may move takes the file out of
  the workspace. Orca's way (Chromium's `DownloadURL`) cannot take a name with a colon; here it can. X11 has no
  drag out in `gpui-pre`.

## Editing in the diff, and conflict markers (#560)

- The diff of one file of the working tree has "Edit". It shows the old side, read only, beside the editor of the file
  itself, with the changed lines coloured and blank rows where one side is shorter. It is the same editor as in the
  file's tab, which it gets: saving, autosave, drafts, unsaved marks and the questions about a file that changed on
  disk are those of that tab. Lines do not wrap while it is edited.
- Unlike Orca, whose diff editor (Monaco) takes typing at once, this is a second view: the diff view of
  `gpui-component` is read only. Notes on lines are written in the diff view, not while editing, and the diffs of all
  files are not edited. The old side is read when editing starts: a commit made meanwhile shows after "Stop editing"
  and "Edit" again.
- Conflict markers are read as Orca reads them and their parts coloured in every editor of a file. The bar above it
  counts them and goes to the previous and the next one; as in Orca, it resolves none. Orca's labels after the marker
  lines and the kind of the conflict in the bar are not there.

## Markdown: new files, PDF, search, links and formulas (#561)

- "New Markdown" is in the menu of the button for a new tab, with one "New Markdown: name" for each template of
  `.orca/templates`, where Orca has a dialog that searches them. The file is made at the top of the workspace as
  `untitled.md`, `untitled-2.md` and so on, never over a file that is there, and opens as source.
- Ctrl+F in a Markdown preview searches what is rendered, whatever the case of the letters. It no longer goes to the
  source; Ctrl+H still does.
- `[[document]]`, `[[document#heading]]` and `[[document|words]]` are links in the preview and are completed after
  `[[` in the source. They are written as ordinary links for the preview only; the file is not changed. A name that is
  of no document, or of several, is said and nothing is made.
- Formulas (`$…$` and `$$…$$`) are typeset by RaTeX, in Rust and with no browser, in the preview and in the PDF. One
  that it cannot read is shown as it is written.
- "Export as PDF" prints with an installed Chromium (`browser.program`, or one that is found), without a window and
  with a profile of its own that is removed afterwards; Orca prints with Electron. The page runs no script: HTML that
  is written in the document stays text. A PDF that is there is replaced only when agreed, and only by a whole one.
- Mermaid diagrams are in the PDF as the preview shows them.
- Not built from Orca: the colours of code in the PDF, and the rich editor (#400).

## Usage of the other providers (#372)

The status bar also shows the limits of Kimi Code and Grok, read as Orca reads them: the token that `kimi` or `grok`
keeps, sent to the address that program asks (`config.toml` and the variables of Kimi, the variable of the proxy of
Grok), handed to `curl` on its input and never renewed. They are asked for when the program is installed, and shown
when someone is signed in.

Gemini, Antigravity, OpenCode Go, MiniMax, Cursor, Copilot, ZCode, Muse, DeepSeek and Mistral Vibe are ported from
Orca's readers. Each is asked only when there is something here to ask it with: its program, its sign-in, or a key
entered in the settings. A right click on the status bar chooses which providers it has (`usage.claude`,
`usage.codex`, `usage.others.*`). Keys and cookies are under "Accounts" in the settings and are kept in the keyring of
the desktop, as the tokens of the trackers are; `usage-keys.json` beside the registry only names those that are there.
Without a keyring nothing is kept and the row says why, where Orca would write the value unencrypted. Gemini is asked only
after "Use Gemini CLI credentials" is turned on, and a renewed sign-in is written back to `~/.gemini/oauth_creds.json`
only if the file has not changed in the meantime.

Not as in Orca yet: the encrypted sign-in of the Cursor IDE, the credential database and console sign-in of
OpenCode 2, the credentials of the ZCode 2 CLI, accounts other than the active one and the system proxy for
Antigravity, retrying OpenCode Go, the account status page of Copilot, the history and cost of these providers, the
compact status bar and the format of its items, and renewing a lapsed Grok sign-in through its command.

## The e-mail address of an account (#384)

The list of accounts says whose each sign-in is, as Orca does: `oauthAccount` of `.claude.json` for Claude Code, and
the claims of the identity token in `auth.json` for Codex. This replaces "orcxide never reads what the agent keeps
there" of "Accounts": that much is read, when the list is shown, and it goes nowhere else. An account keeps the name
the user gave it.

Not as in Orca yet: sharing settings and history between accounts, switching when a limit is reached, switching a
running terminal, accounts of other agents and per host, and the usage of the chosen account in the status bar.

## Checking the connection to an MCP server (#384)

A server of orcxide can be checked from its row: its program is started in the shown workspace, or its address is
asked, and it has thirty seconds to answer `initialize`. It is done when the page is opened and when asked. The
address is handed to `curl` on its input. The program and what it started are killed afterwards.

Not as in Orca yet: listing the tools.

## Deleting several skills (#384)

Skills of the user's own directories can be picked in the list and deleted together, after one question that names
each and what goes with it: the folder with its files, or only a link. One that changed since it was looked at is
left. Skills of a repository cannot be picked.

Not as in Orca yet: installing from links and packages, updating the bundled skills, examples of use, the skills of
plugins, and sharing (which needs Orca's service).

## The color of a project, and hiding it (#384)

A project can be given one of Orca's colors, which paints the badge before its name in the sidebar, and can be left out of
the sidebar. Both are kept with its settings. A hidden project and its workspaces are not in the list; it stays in
Settings, where it is shown again, and what runs in it keeps running.

Not as in Orca yet: hiding it from the pickers too, its GitHub account, following a
fork, the command for a GitHub issue, the default Jira project, the trust of agents, and its browser profile.

As in Orca, the menu of a project hides it, a notice at the foot of the sidebar offers to undo that, and the folded list
"Hidden projects" under the sidebar brings each back, also into a filter of projects (#633). There are no toasts, so the
notice stays until it is closed. "Open Project in New Window" moves the workspaces this window has open of the project,
or its primary checkout: a window holds workspaces here, not projects, so a worktree made later stays in the main one.

A project has Orca's icons (#633): letters, a symbol of its twenty, an emoji, or a picture from an uploaded PNG (256KB at
most), the GitHub avatar or the favicon of a website, picked in its settings and kept with them on Save ("Change Project
Icon" of the menu opens them). Orca keeps the address of an avatar or favicon; here it is asked for once with `curl` and
the picture itself is kept, so the sidebar asks nothing of the network. Not as in Orca: the avatar is not taken without
being asked for, only github.com has one, and the letters are not suggested.

## A workspace references several issues and reviews (#578)

- The `reference` commands and the reading of addresses are ported from Orca. The list is `links` in the details of a
  workspace; the one `link` that was kept before is read as a list of one. The first is what the workspace was made for.
- `reference remove` needs `--force` when it would detach something, and names what. Orca does not ask.
- Bare keys are asked of the one Jira site of orcxide; `--reference-site` takes its address, where Orca takes the id of
  one of several sites.
- `find` lists as agents the terminals of the workspace in which an agent that orcxide started runs, all as
  `linked: false`: orcxide records no link between an agent and a reference. No workspace is archived, so
  `--include-archived` changes nothing.

## Orca's `bot set`, `bot chats` and `bot memory forget` (#577)

- A chat of a bot is a record of its agent whose directory is the home of the bot, as the window lists them.
  `bot new-chat` asks the open window for a new chat there.
- `chats close` takes a chat off the list and keeps its name so that `chats open` brings it back; unlike *Delete
  chat* it can be undone. A program in its terminal goes on: the command line cannot tell which tab of the window holds which chat, so
  only the chat it is given in is refused.
- `chats open` asks the open window, which shows the tab of the chat or continues the conversation in one.
- `bot set` replaces or clears a saved model or reasoning effort only with `--force`.
- `memory forget` needs `--force` and names the lines that go.
- Not built yet: `asks` and `work`. `post` and `reply` are those of a group chat and of GitHub; `suggest`,
  `connectors` and `look-around` are there, as their own sections say.

## `agent launch`, `artifacts`, `host` and `window` as in Orca (#579)

- `artifacts share` and `update` publish only with `from_commands = true` under `[artifacts]`, off by default, as an
  agent can run them; Orca has a switch in its settings. `update`, `unshare` and `delete` need `--force`, and `share`
  refuses a file that is shared already. There is no `--api-url`: the token of the configured service is not sent
  elsewhere.
- `agent launch` starts in a terminal of the daemon. There is no chat surface to start in, and no `--focus` or
  `--retry-launch`.
- `host name --name` writes `machine_name` of the configuration, which only `host name` and `host list` read: no client
  lists this machine yet. `host list` has this machine and the SSH hosts of the configuration.
- `window list`, `window focus` and `tab move` ask the open window. orcxide records no kind of window, so it is told by
  what the window holds, and `--tab` takes what *Copy Tab ID* gives.
- `ports` tells the listeners of the workspace, those matched by their command line too. It records no address that a
  terminal printed, and knows no containers.
- `terminal-daemon status` and `restart` have no line about a ceiling of processes: orcxide sets none.
- Not built: `webhooks` (no call of a webhook is recorded), `chat rename` and `speech openai-key` (dictation runs on
  this machine).

## `--setup`, `--item` and `--pending-questions` of orchestration (#580)

- `worker-start --setup` runs the setup script of a new worktree before its agent starts; `inherit`, the default, runs
  it when the project runs it by default. Commands that nobody accepted do not run, with `--setup run` either, and the
  reply says so: the command line is what agents run. A setup that fails is told, and the worker still starts.
- `worker-start --item` links the worker to an item of a bot, from the chat of a bot only, as in Orca.
- `inbox --pending-questions` keeps the questions of workers that are still unanswered.
- Not built: `worker-start --on`, `worker-list --include-remote` and `request-show --on` need paired servers;
  `worker-start --for` needs the asks of bots; `run-use --takeover-legacy` and `--dispatch-capability` belong to
  Orca's own older runs and worker tokens, which orcxide never had.

## More of Orca's `worktree` and `terminal` commands (#366)

- `terminal switch`, `rename`, `split` and `worktree activate` ask the open window. It does not answer, so `switch`
  says `navigated: false`. A window that has no tab of the terminal does nothing.
- `terminal rename` names the tab of the window, not the terminal of the daemon, so `terminal list` keeps the title of
  the program. It needs `--force`, as a title given by hand is lost and the command line cannot see whether there is
  one.
- `worktree ps` has no `--since` and `--agent-wait`: no time of last activity is kept.
- Still not built: `project`, `repo set` and `hide`, the advanced browser commands, the rest of the Linear and Jira
  flags and the accessibility commands of computer use.

## Automatic cleanup rules (#567)

- As in Orca each kind of workspace has its own rule: finished bot workspaces, merged, unchanged (1 day), inactive
  (30 days) and released workers. All are off until turned on; Orca turns the one of bots on. `cleanup.enabled` and
  `cleanup.idle_days` stay the inactive rule.
- "Merged" is a branch with commits whose merge into the base would change nothing (`git merge-tree`), as after a squash
  or a rebase. A branch merged with a merge commit counts as unchanged. The state of a pull request is not asked.
- A worktree is a worker's when `worker-start` made it (`new-child`, `new-top-level`) and every worker that was started in
  it is released. It is a bot's when a bot started one of them. `orchestration reset` forgets this.
- What keeps a workspace is Orca's list. Unmerged commits keep it except under the merged rule, and there the branch
  stays, as git does not take it for merged. The rules of merged and of workers leave what was touched in the last hour.
- A change that can remove more (a rule turned on, fewer days, protection off) is asked about with what would go and what
  each would lose, and removes those when agreed to. "Run rules now" asks in the same way.
- The page shows the next run, the removals of the last one and what a rule looked at and left. The log of removals
  keeps its format.
- A project follows the rules of all, has none, or has its own (`cleanup.repositories`).
- "Matching now" previews every rule, on or off, for the projects that follow the rules of the page, and "Pin & keep"
  pins a workspace, which no rule takes. Orca shows each rule's matches under its own row.
- "Delete finished automation workspaces" is a rule too: the worktrees that runs of automations made for themselves and
  whose runs are over (`automation_runs`).
- Not built: archiving, Orca's "pin and keep" in the question, its setup dialog and its preview under each rule.

## Source control settings (#570)

The settings of the source control page of Orca (commit 482c3f7633df) are a section "Source Control", kept in
`[source_control]`, `workspaces.update_local_base` and `drafts.recipes.branch_name`.

- The local base branch is brought up only when a workspace starts from a branch of `origin`: by `git fetch .`, which
  git refuses for a branch that is checked out or being rebased, or, where it is checked out and nothing is
  uncommitted or untracked, by a fast-forward that does not write over an ignored file.
- What is staged is listed in a group of its own, before or after the rest. A file that is partly staged is listed
  once, among the staged ones; Orca lists it in both.
- "Branch upstream" changes what "Branch" of the changes compares with. Pull requests and rebases keep their base.
- As in Orca, a new pull request does not start with the template of the repository unless that is switched on.
  orcxide used it always before.
- The template of a branch name takes `{basePrompt}` and `{firstPrompt}`. `{assistantMessage}` is left empty: the
  name is asked for before the agent has answered.
- "Change Base Ref" of the menu of what is compared chooses the base of one workspace, and "Use Primary" takes it
  back. It stands before the upstream and before what is worked out, for the changes and for what is drafted. It is kept
  in the configuration of the repository as `branch.<name>.orcxidecomparebase`, so a workspace that switches branches
  keeps one base for each. Orca keeps it in its record of the workspace.
- "Source control AI" of the settings of a project is Orca's: showing the actions, a custom command of its own, a
  recipe of its own for each action, and the defaults of a pull request that is created. Each is kept as soon as it is
  chosen, apart from the "Save" of the other fields, under `source_control_ai.repositories` of the configuration.
  "Use global" asks before a saved command or recipe is removed. The recipes have the same fields as those of all
  repositories, which have no choice of a model.
- As in Orca, a branch whose pull request is open is compared with the branch that the request goes into (kept as
  `branch.<name>.orcxidereviewbase` once the Checks panel has read it), unless a base was chosen for the workspace.
  Difference from Orca: a request that was never read, as when the panel was not opened, is not followed yet.

## Terminal settings (#569)

- The background opacity mixes the background of the terminal with the background of the window. The desktop is not
  seen through it, as in Orca on Linux without a window material.
- Ligatures are made of punctuation only, since each cell is placed by its column. "Automatic" goes by the name of the
  font.
- The contrast moves the color of the text towards white or black until it has the wanted WCAG ratio; lines and blocks
  keep their colors. The automatic floors are those of Orca: 4.5 on a light background, 3 on a dark one.
- The limit of terminals goes with each start, in `ORCXIDE_TERMINAL_LIMIT`, and the daemon counts its sessions. A
  terminal that brings a lost one back is not counted against it.
- The history of a workspace is a `HISTFILE` under the registry directory (`fish_history` for fish). A shell whose
  startup files set `HISTFILE` keeps its own: orcxide does not wrap shells.
- A theme of Warp is one mode: it goes to the light or the dark colors by the luminance of its background.

## General switches (#568)

- "Don't ask again" is a box in the question, as in Orca. The keys are under `[confirmations]`; a pinned tab keeps
  `tabs.confirm_close_pinned`.
- With the question about workspaces off, one that has uncommitted or untracked files, unsaved files or review notes
  is still asked about.
- A worktree is "external" when it is neither under the workspace directory of orcxide, the one of the settings, nor
  the place the project sets. The primary checkout and a workspace with terminals are always listed. External ones are
  hidden by default, as in Orca (#644).
- Each mode has its own theme of a plugin (`plugin_theme_light`, `plugin_theme_dark`); `plugin_theme` still counts for
  its mode where a mode has none. Icon themes of plugins use the file format of Orca, with SVG files of the plugin.
- "Reduce visual effects" turns off animations; orcxide draws no blur.
- There is no name of the machine: nothing in orcxide shows this machine to another one.

## Chat settings (#565)

- As in Orca, a waiting message of the chat is moved by dragging its grip, or with the Up and Down keys once the grip
  is clicked. A drag of one that was sent meanwhile does nothing.
- The page "Chat" holds the send key, whether follow-ups are queued, resuming after a usage limit, the permission of new
  chats, font, size and width, deleting chats with a workspace, and the prompt cache timer, with Orca's defaults.
- The permission is the one of the agents (`agents.permissions`): a chat is an agent in a terminal and has none of its
  own. What an agent or a project says for itself stays under its settings.
- Keys as in Orca: with another send key than Enter, Enter makes a line. Ctrl+Enter (Ctrl+Alt+Enter where Ctrl+Enter
  sends) does the other of queueing and sending for one message; with an empty field it sends the first that waits.
  Orca's Ctrl+Shift+Enter is not built. A message is never sent into a permission prompt.
- A usage limit is seen in the session file at the end of the last turn. Codex says when it resets; for Claude Code the
  usage of the account does, so nothing is resumed while that is not known. A minute after the reset, and at most a day
  after it, Escape, Orca's message and Return are written to the agent, once. Only an agent that still runs in an open
  tab is told. Not seen with a signed-in agent at a real limit.
- Chats are the records of Claude Code and Codex whose every directory is in the workspace; a worktree inside it keeps
  its own. They are deleted only after a removal that was asked for in the window named them, also when questions are
  turned off. The cleanup rules and the command line keep them. Other agents keep theirs.
- The cache timer counts from when a Claude Code was first told to be idle, on the row of its workspace.
- Not built from Orca's chat settings: what belongs to its own chat runtime (artifacts and the like). Compaction of
  idle chats and the other settings of #649 are described further down.

## The Agent Dashboard (#574)

Turned on by `[dashboard] enabled`, as in Orca, it adds an entry to the left sidebar with the number of agents in each
state. It opens over the panes, or in a window of its own (`mode = "popout"`): a column for the agents that need you,
that work, and that are done, and one for the idle ones when `show_idle` is on. A card says what was last asked and
answered; pressing it shows the screen of the terminal, which takes the keys once pressed, and `Open worktree` goes
there. The window of its own goes away with the main window and with the setting. There is no key for it unless one is
set, as in Orca.

Not as in Orca yet:

- The preview leaves out pictures.
- A worker without a tab has no preview: pressing it opens its terminal.
- The board has no settings page of its own: "Board settings" is a menu on the board, and the same switches are in the
  settings.

## Several windows (#575)

A tab, or a workspace with all of its tabs, goes to a new window or to another one from the menu of its row or of the
tab, with its programs running: the windows share the daemon, and the terminal views are moved, not started again. Each
window has its own state, and a tab is in one window only. The first window is the main one:

- A window keeps its size, and under X11 its place; so does the dashboard's own.
- What is done once for the program is done there: restoring, the command line, what bots are owed, the hosts, the
  dashboard and the tidying of workspaces.
- A workspace whose tabs are elsewhere has a mark in its sidebar; choosing it shows that window. Another window lists
  only what is in it.
- Closing another window gives its tabs back. Closing the main one closes all; the daemon remembers the windows and they
  come back with it. No window closes over a file that is not saved.
- What would end terminals or lose a file (removing a workspace or a project, the rules that tidy up, deleting or
  replacing files, leftover sessions) counts what every window holds.

A group goes to another window from the menu of its strip ("Move Group to New Window", "Move Group to Window"), and
arrives as a group of its own at the right of what the workspace has there. The tabs of the diffs, of the commit graph
and of the browser move as other tabs do, and the other window reads them anew. "Move to New Window" is not offered
where it would only change one window for another. Terminals of SSH hosts move too: every window reaches its host
through the connection of the main one, and renaming, disconnecting or removing a host counts and closes what every
window has. `ssh` asks its questions in the main window.

Not as in Orca yet:

- A workspace has one browser tab, in which its pages are chosen, so the pages move together and are not split among
  windows; Orca has a tab for each page. While one window has the tab, asking for the browser elsewhere shows it there.
- A group that goes back is put at the right, not where it came from, and a moved workspace opens in one group.
- `open --new-window --host` with an SSH host is refused.
- The activity list, the count on the launcher and the mark of the tray look at all windows. The list of a window
  beside the main one is redrawn only when that window is, so it can show what another had a moment ago.

## Reasoning and events in the chat (ported from Orca)

- The reasoning of Claude Code (`thinking`) and of Codex (`reasoning`, its text or summary) is a folded "Reasoning"
  row. A record that holds only an encrypted thought shows nothing. A transcript does not say how long it took, so
  Orca's "Thought for …" is not said.
- A compaction and an interruption are lines across the chat; the summary that Claude Code writes after compacting is
  not shown. An error of the API is shown in the colour of an error.
- Only the chat reads these. The list of sessions, the command line and handoffs see what was said and the calls.

## Runs of calls and the changes of a turn (ported from Orca)

- Two or more calls in a row are one line that counts them by kind, in Orca's words; it opens to the calls. Orca also
  folds a whole finished turn's work behind one line; that is not here.
- A turn ends with the files its calls changed, five shown before "Show N more"; a file opens to every edit of it, in
  order. As with the rows, the changes are what was asked of the tools: calls that failed or have not answered are left
  out, and what a command changed is not known. The turn that runs has no card yet.

## Task lists and background work (ported from Orca)

- `TodoWrite` of Claude Code and `update_plan` of Codex are a card where they were called: the whole list the first
  time, then what changed, as in Orca. The list stays above the field while something of it is left.
- Claude Code also keeps its list with `TaskCreate` and `TaskUpdate`, one task at a time; orcxide follows these too.
- What was started with `run_in_background` is listed above the field until a task notification or a stop of it is in
  the conversation. Orca asks a chat of its own transport and can stop one there; an agent in a terminal can not be
  asked, so there is no Stop button, and work that died without a note stays listed. Codex tells nothing of this.

## Context and usage limits in the chat (ported from Orca)

- Orca shows the ring and the card in the chats of its own transport; orcxide reads the same facts from the
  conversation of the terminal agent.
- The context used is what the last request read. Codex says the size of its window. Claude Code does not: it is taken
  to be 200k, or 1M when the model ends with `[1m]` or more than 200k was read, and the ring says so.
- A limit is Claude Code's limit line, or a window of Codex's `rate_limits` at 100 %. The card offers, as Orca's does,
  to go on (Orca's words to the agent), to switch the account and to hand off. As in Orca, a chat goes on by itself at
  the reset unless that is refused; it does so only while the window lives, not when the agent reported since, and never
  into a permission prompt or the shell of an agent that ended.

  into a permission prompt. A limit whose reset had passed when it was first read sends nothing.
- A limit of a pane is noticed while its chat is read; a chat that was never opened does not go on by itself.

## Sub-agents in the chat (ported from Orca)

- A call that started a sub-agent is a row of its own with the agent's description, kind, state and number of tool
  calls; it opens to what the sub-agent was told, did and answered, read from the transcripts Claude Code writes beside
  the conversation (`subagents/agent-*.jsonl` and their `.meta.json`, matched by the call). The last 100 are kept.
- The number of sub-agents at work stands above the field. Orca's dock of them is not built (a sub-agent's own view and
  its Stop are, below); sub-agents of Codex, which are rollouts of their own, are not shown yet.

## Model, effort and permission mode in the chat (ported from Orca)

- The controls send the agent's own commands. Claude Code: `/model`, `/effort` and, for Opus, `/fast`; when it asks
  before it drops what it cached for the model, Enter is pressed once, as Orca does, and only for that question.
- The permission mode of Claude Code is changed with Shift+Tab, and the mode shown is what the foot of its screen says.
  Orca sets a mode by name in its own transport; a terminal has only the cycle.
- Codex lists its choices itself: `/model` and `/permissions` are typed and the terminal is shown.
- The controls work only while the agent waits for words, not while it works or asks a question.
- The models listed are the families of Orca's catalog. Effort is not shown as a current value: the conversation does
  not say it.

A model picked in a structured chat that does not take the chosen effort runs its own default level, or none where
the agent names no default (Claude Code names none), as in Orca. In a chat of a terminal, the effort is not known
after a switch of the model. A step of the effort goes through the levels of the model that runs; Ultracode is not a
level to step to.
A structured chat takes a choice of model, effort, permission mode and the rest while it works, as in Orca; an agent
in a terminal only when it is idle, since the command would go into its turn.


## Rewind and fork in the chat

- Both write a conversation of their own beside the one of Claude Code, with its records up to the chosen point and a
  new session id, and start the agent on it in a new tab (`claude --resume`). The conversation it is made from is only
  read, so it stays in Past Sessions.
- A rewind ends before a message of the user, puts its words back into the field and ends the agent it was, after a
  question that says how many messages leave. A fork takes the whole turn of a response, as
  Orca's does, and leaves the agent running.
- Orca rewinds through its own transport. A terminal agent has `/rewind`, whose list the chat cannot drive, hence the
  copy. It rests on Claude Code resuming a shortened conversation, which was not tried with a signed-in agent.
- A chat of Codex is rewound as Orca does it: an app server of Codex of our own loads the thread and takes its history
  back to before the turn (`thread/revert`), in place; then the agent is started anew on the same thread, in a new tab,
  with the words in the field. It is offered on the first words of each turn, the first turn too; what steered a turn
  has none. While it runs, nothing is sent to the chat. Where the terminal of Orca's chat is one and the same process
  with what rewinds, orcxide's is not, so it refuses while a server shared by Codex's terminals answers for that
  account: that server would go on with the thread as it was. Not on SSH hosts.
- Only threads whose history is kept in pages can be taken back (the default of Codex); of an older one the row says
  so. Codex writes what follows a rewind to a new rollout that names the older one (`history_base`), so orcxide reads a
  thread through them, lists it once, and deletes all of them with it. Tried with Codex 0.167.0 and a stand-in for its
  model; not with a signed-in account.
- Claude Code's records of what sub-agents did are not copied, so their rows in the new conversation have no steps.

- As in Orca, the files of the workspace can go back with the chat. Before a message of the chat is typed (also one
  that waited), the worktree is kept as a commit under `refs/orcxide/rewind/`, made with an index of its own; the
  message waits at most five seconds for it. Ignored files are neither kept nor put back, and submodules are left.
  The newest 100 are kept.
- The question names the files that are deleted, lose their changes or come back, and offers "Rewind chat & files" (in
  place of Orca's ticked box) or "Rewind". Before anything is replaced, the files as they are go to
  `refs/orcxide/rewind-backup/`. It refuses, changing nothing, when the files changed in another way since the question,
  when the index is locked, or while another agent of the window works in the workspace.
- A snapshot belongs to a message by its words and time. A message typed into the terminal, or sent with pictures that
  the record words otherwise, has none, and the question says so.
## Copy and paste keys of a terminal (#630)

Orca's keys on Linux. Ctrl+C copies while something is selected and interrupts otherwise; the selection stays after the
copy and goes with the next thing that is typed. Ctrl+V and Shift+Insert paste like Ctrl+Shift+V, so a program no longer
gets Ctrl+V (Vim's blockwise selection is also on Ctrl+Q there): Orca takes it too, and the key can be changed. Without a
selection, Ctrl+Shift+C is sent only to a program that asked for the keyboard of kitty; in the usual encoding it could
not be told from Ctrl+C.

## A terminal whose program ended at once (#630)

As in Orca, a pane stays with "Restart" and "Close" when its program was started for it, ended, and nothing was ever
typed, pasted or dropped into it, so that what it said can be read. Beside other panes it stays only when it printed
nothing at all. A pane that was brought back closes as before. "Restart" runs the same command again in the same place.
Orca's other two cards (no terminal could be started, its input was closed) are of Windows and are left out.

## The menu of a terminal pane (#630)

"Expand Pane"/"Collapse Pane", "Copy Terminal ID", "Copy Pane ID" and "Continue in chat" are where Orca has them. The
terminal ID is the `term_N` handle that `orcxide terminal` takes, so there is none without the daemon; the pane ID is
`tab:pane`, which names the pane within the running window. "Continue in chat" is offered where the pane header already
has "Switch to chat view".

## Links of a terminal (#630)

A plain click on a link that selects nothing opens a card with the link, a button that copies it, one that opens the
settings of links, and the places it can open in, as in Orca; Ctrl+click still opens at once. A program that takes the
mouse keeps its clicks. A path that names a directory is a link too: one in the workspace is unfolded in the file list,
another one is opened in the file manager. Shift+Ctrl+click on a file opens it with its default application.

The first Ctrl+click (without Shift) on a web link asks which browser the links of terminals open in, unless it was
chosen in the settings before. Orca has the same question and wording, but its terminal panes pass a fixed destination
and seldom reach it; the issue asks for it. Left out: "Open in new tab" and the rows of files on other hosts.

## Pictures on the title of a pane (#630)

As in Orca, the last four pictures that were dropped or pasted into a terminal stand on the title of its pane, with a
preview under the pointer and, on a click, the file view. Orca's buttons in the preview ("Open preview", "Copy path",
the file manager) are in the menu of a right click here, and the preview does not say the dimensions. Pictures sent to
a terminal on an SSH host are not listed, as their files are over there.

## Tray and Help (#631)

The menu of the tray is that of Orca on Linux: it opens and quits; "Settings" and "Check for Updates..." are only in
its menu on macOS. "Quit Completely..." is not built.
Help has Docs, Changelog and GitHub, which lead to the README, the releases and the repository of orcxide, and "Check
for Updates" and "Restart orcxide". Orca's Discord and X links have no counterpart. A restart is refused while a file
has unsaved changes.

## Bots: staying silent and handing work to workers (#653)

- A reply of nothing but `NO_REPLY` (Orca's `bot-quiet-result`: Markdown dressing and a short token glued on are
  still the marker) leaves a bot's chat read, notifies nothing and posts nothing to a group. The terminal still shows
  what the agent printed: orcxide does not rewrite a TUI, so Orca's hiding of the marker in the chat is not ported.
- The preamble carries Orca's delegation and silence rules, with the commands orcxide has: `orchestration
  worker-list` where Orca names `bot work list`, and no paired servers.

## Bots: what a row says, its card and its menu (#653)

- The second line follows Orca's `selectBotRowLine`: paused, else the question of one of its chats, else what
  needs the owner, else what a chat or a worker does, else a usage limit, else what a chat replied last, else the
  automation that runs next, else the first paragraph of its soul. Orca says "Waiting for … · until …" of its
  one-shot waits; orcxide has none, so the same words name the automation that runs next.
- The place a turn is in (a thread, a group) is not named: orcxide's bots have no chat services.
- The card of a row is Orca's: it opens beside the row once the pointer rests on it for 550 ms (120 ms right after
  another), stays while the pointer goes to it, and a press puts it away. It says who the bot is, what it does, its
  line whole after its age, and what needs the owner: at most three asks by name, a count of the others, the number of
  items it flagged, and "Review". The host is always this computer. A usage limit is left to the mark on the row, as in
  Orca.
- A row counts each chat of the bot that waits, not only one.
- The folded section shows every bot as a face, those that need the owner first, then unread, working and the rest, as
  Orca ranks them. The strip scrolls by the wheel and by a button at each end that says how many are hidden there. A
  face has Orca's ring for needing the owner and a spinning one while working, rests to the card above it (the next
  face at once), opens its bot as the row does, and has the row's menu; Rename unfolds the section.
- The row of a group chat is Orca's: the overlapping faces of up to three members or two and a count, the name, how long
  ago something was said or how many chats wait for the owner, the newest post, a mark while a member waits or works,
  and the card with every member. Its menu renames it in the row, marks it read or unread, mutes it and has the window
  entries. A muted group says nothing of what its chats do. A room has a window of its own or none, so there is no
  "Move to Window" of another one.

## Bots: workspaces nested under a worker's (#653)

- Under a worker's line come the workspaces nested under its own, indented, as in the list of workspaces, those that
  wait for the owner first, and they fold by the same setting as there. A worker whose workspace is nested under
  another worker of the bot is listed there only. A nested workspace that is no worker of the bot stays in the list of
  workspaces too.

## Bots: several at once and the filters of the list (#653)

- Ctrl picks a bot or a group chat, Shift a range; the menu of a picked one acts on all, as Orca's: windows, folder,
  read and notifications take both, pausing and deleting only the bots. Deleting asks once and names, under each
  bot, what a single deletion would name. One bot that cannot be deleted now (unsaved files) stops all.
- Dragging one of several picked rows moves all of them, into a folder or to a place in the order by hand. Each
  picked room that is opened in a new window gets one of its own, as a room has no tab.
- The filters are Orca's Hide sleeping, paused and popped-out bots, kept with the folders. A search shows what
  matches whatever the filters are. "Hide sleeping workers", "Worker display" and collapsing all belong to the
  chats and workers under a bot (#651).

## Bots: handing a workspace to a bot (#653)

"Hand to bot…" is in the menu of a git checkout in the list, as in Orca, not in that of a folder or of a bot's home.
The dialog picks the bot, takes an optional goal and offers a new bot named after the work.

- **Who holds it** is kept beside the homes in `bots.handed.json`, one bot to a workspace. Deleting a bot lets go of
  what it held, and the question of the deletion names those workspaces.
- **How the bot is told:** Orca's words for the take-over are said in the bot's Home Chat.
- **Without a goal** the bot is told to run nothing and ask what to do. With one it asks the agents of the workspace
  where things stand and then starts on the goal.
- As in Orca, a Task that another coordinator started keeps its Dispatch when its workspace is handed over: its mail
  still goes to that coordinator, and the bot takes the work over by asking the agent, never by rewriting it.
- **Not as Orca:** the agents of the workspace are named by their tabs, and the bot gets their handles with
  `terminal list`.

## Bots: the runs of a chat that is gone

As in Orca, the orchestration runs of a bot's chat that will not read for them again go to the bot's Home Chat, which
is told so: when the Home Chat is replaced by a new one, when a chat is deleted, and when a side chat is closed.

- **What moves** is a run with something open: a worker that is not finished, a question waiting for its answer, or
  unread mail of a worker or gate. Such mail that the old chat had read and not answered is unread again. A run with
  nothing open is let go of and bound to nobody.
- **Whose a run is** is kept by the terminal and, once the agent has told of it, by its conversation, which also finds
  the runs after a restart of the daemon gave the terminals new numbers.
- **The wait:** a run waits with the home that is to take it until the window finds a terminal of the Home Chat. The
  notice is typed there like anything else the bot is owed, so it starts a Home Chat that is not running.
- **A terminal may coordinate several runs** after a handover: `check`, the waking and the approvals cover all of them,
  and `send` and new Tasks go to the newest one. `run-use` takes a run back.
- A chat that is closed but open a second time keeps its runs, and so does the terminal of an automation's run.
- **Not as Orca:** requests that are still open are not carried over, as orcxide does not keep them.
  `bot chats close` hands nothing over, as it closes the chat in the lists while its terminal goes on. Without the
  daemon there is nothing to hand over, as no command knows a terminal.
- A workspace that sleeps, a window that is closed and a host that is disconnected hand nothing over: their chats
  come back.

## Bots: one Home Chat (#651)

Each bot has one lasting chat, after Orca. Clicking the bot shows it: its tab, else the conversation is continued in a
new terminal, else a new one is started. Which conversation it is, is kept in the bot's home in `.home-chat.toml`.

- A bot whose agent was changed starts a new Home Chat; the old conversation stays an ordinary chat.
- A Home Chat that was deleted from the list of chats is replaced by a new one.
- Answers to items whose chat is gone, and hand-overs, are said in the Home Chat.

## Bots: the results of automation runs (#651)

After Orca, an automation of a bot says where it runs ("A new conversation each time", or the bot's Chat), where its
results go (the bot's Chat, or nowhere) and whether the bot is to react to them. By default a run is a new
conversation, and its last message waits in the Home Chat as a note.

- A note is not typed into the chat, which would start a turn. It is kept in the bot's home
  (`.chat-results.json`), shown in the chat view by its time and, while it is unread, above the terminal, and the agent
  reads it with what it is told next: the hook for `UserPromptSubmit` of the Home Chat prints Orca's preamble, which
  Claude Code and Codex add to what the model reads. A `/clear` before that leaves it unread for good (Claude Code
  only, which says so to a hook).
- Other agents, and Codex before its hooks are trusted with `/hooks`, do not read notes: they stay "hasn't read
  this yet".
- "Let the bot react" types `Result of "name":` and the message into the Home Chat instead. So does an automation
  that runs in the Chat, with its prompt. Both are typed by the window: while it is closed, or while the chat asks to
  be allowed something, they wait. A chat whose terminal is gone is continued without leaving what is shown.
- A run that could not start or ended without finishing is noted also when results go nowhere; a reply of only
  `NO_REPLY` leaves nothing. Which run it is, is told by its terminal's agent; Orca also waits up to 30 minutes for
  what a run left in the background, which is not done here.
- **Not as Orca:** results go to no chat service (Slack, Linear, a thread), and a run cannot continue another chat of
  the bot than the Home Chat.

## Bots: naming a bot in a message, and messages between bots (#654)

After Orca, `@` in the field of a chat offers the bots of this computer besides files, and `orcxide orchestration
send --to bot:<name>` writes to a bot.

- A message names a bot as a post of a group does, with `@Name`; code and quotes name no one. The hook for
  `UserPromptSubmit` of Claude Code and Codex then prints what the bot is for and how to ask it, which the model
  reads with the message. **Not as Orca:** no link with the bot's id is put into the message, so a bot that is
  renamed is no longer meant, and the block is not part of what is sent. It also works for what is typed into the
  terminal.
- Other agents are not told, so `@` offers them no bots. Chats on a host offer none either.
- A message to a bot waits with what else is owed to its Home Chat and is typed there by the window, which starts
  or continues the chat. It says who sent it, quotes what was written, and how to answer. A paused bot takes none.
- The chats of a bot are under its name in that list, as Orca's are: `→` at the end of the `@` text, or "Chats ›" on
  the row, opens them; the chat's own bot is listed first and Enter or Tab on it opens its other chats. What is typed
  after that filters them; Esc, or `←` and Backspace with nothing typed, goes back. Offered are the chats that take
  mail: not closed, not this one, not those of a group. Another bot's Home Chat gives the plain `@Name`.
- A picked chat stands in the text as Orca's token, `[Bot: <name>](bot-chat:<folder>/<chat>)`, and the hook tells the
  agent its address with `--chat`, or that the chat takes no mail and that it is not to be sent elsewhere. **Not as
  Orca:** the field shows the token as it is written, not as a chip, and a pick cannot be changed from the text. The
  title that the agent is told is the one the owner gave the chat, if any.
- **Not as Orca:** `orchestration send` cannot ask for a new chat of a bot, carries no record of whom the sending
  turn is for, and is not mailed to a bot on another computer. Nothing limits bots that answer each other without end
  but what their preamble says.

## Bots: more about items (#654)

After Orca. In the window the items of a bot are grouped (Needs you, In progress, Waiting, Planned, Snoozed, Stale,
Closed; the last four folded at first), searched, filtered to what needs the owner, picked with their boxes (Shift
picks a range) and moved together. Canceling asks first and names the items; so does marking done what still has open
work. An item says what it waits on, can carry files (copied beside the items, readable by the owner only), shows its
activity and its linked pull requests and issues with their checks (read with `gh`, at most every two minutes), can
be snoozed until a chosen time, and can be given to the owner or to another bot. `bot item done` and `cancel` are
refused while a linked worker runs, a linked pull request is open or a linked wait is active, unless
`--force --reason` says why. After how many days an item is stale is a setting of each bot (3, 5, 7, 14 days, never).

- **Not as Orca:** moving items by hand still tells the bot (Orca says nothing for a move to waiting); the search does
  not ignore accents; "needs you only" is one switch; a picture cannot be pasted into a comment (it is attached or
  dropped); another snooze time is picked with a calendar and steps of 15 minutes and an hour.
- Not verified: the chips against GitHub itself; the tests read a stand-in's answer.

## Bots: waits (#654)

After Orca, a wait is an automation of a bot that runs at most once and is then deleted: `orcxide automation add
NAME --once` with `--by TIME`, `--on EVENT` or both, and `orcxide automation watch-pr OWNER/REPO#N`. It wakes the
bot in its Home Chat. Without `--by`, one that waits for an event ends after seven days. The bot's page lists its
waits with "Until …", and cancels one after asking; the row of the bot says what it waits for.

- The events are those orcxide has: a webhook, the GitHub triggers, and for one pull request the end of its checks, a
  conflict, its merge or closing, and each review and comment, read with `gh pr view` every few minutes. Which of them
  is already so when the wait is made does not wake it: the deadline does.
- **Not as Orca:** a wait always runs in the Home Chat, not in the chat that made it, and there is no card when it
  ends: the message says why it woke. A wait is not changed, only removed and made again. It takes no `--precheck`.
- A paused bot's waits stay until it is resumed.
- Waiting for Slack, mail or a calendar is not there, since orcxide is not connected to them. What can call a webhook
  on this computer can wake a bot.
- Not verified: `watch-pr` against GitHub itself; its test reads a stand-in's answer.

## Bots: the chats and workers under a bot (#651, #653)

Under each bot are its Home Chat, its other open chats and, under the chat that started them, the workspaces of its
workers and those that were handed to it, after Orca. A workspace whose chat is not listed is under the Home Chat.

- A chat's workspaces are folded until opened: five that run and two more, then eight more at each "Show more".
- Chats that settled a day ago are behind "Show N older" once there are two of them. When a chat settled is taken
  from the file its agent reports in.
- Which bots are folded, and "Hide sleeping workers", are kept with the folders of the bots. Which chats are unfolded
  is not kept across a restart.
- **Not as Orca:** only chats with a terminal are listed, so a closed conversation is found on the bot's page and not
  here. A bot has no settings for what a worker's line shows (project, agent, time).

`orcxide bot work list` prints what a bot started and the workspaces under it, as `orca bot work list` does. **Not as
Orca:** the pull request of a worker and where its request was asked are not in the line, and there is no
`bot work forget`: a request here always starts the worker it names, so there is no record of a conversation's work
to forget.

## The defaults are those of Orca (#644)

- The theme follows the desktop (`theme = "system"`). A change of the desktop between dark and light is followed only
  while that is the choice, also when it was chosen after the start.
- Keep computer awake is off, with Orca's modes Off, Agent and On (`notifications.keep_awake = "off"`, `"auto"`,
  `"on"`; the switch of before is still read, `true` as Agent), "Keep the screen on" apart
  (`notifications.keep_screen_on`, off), and a switch in the status bar. Sleep and the lid switch are held by
  `systemd-inhibit`. The screen is held by `orcxide hold-screen`, which asks `org.freedesktop.ScreenSaver` or else the
  inhibit portal; a compositor that offers neither (as a bare sway) still turns the screen off, since GPUI has no
  `idle-inhibit` of Wayland. Orca's check whether the computer sleeps when its screen goes off is not made.
- Worktrees made outside orcxide are hidden (`workspaces.hide_external = true`). They are only left out of the lists:
  nothing is removed, and the cleanup rules see only what is listed.
- The right sidebar is open on the first start and then as it was left (`side_closed` in `view.json`). Where there is
  nothing to show (no directory) it is hidden until there is. Further windows start with it closed, as in Orca.
- Bold text in the eight base ANSI colors is drawn in the bright ones (`terminal.bold_bright_colors = true`), as
  xterm.js does in Orca. Text of SGR 2 is drawn halfway to its background, and is held to half the minimum contrast.

## Files that are not UTF-8, and line ends (#648)

- The editor and the diffs read what is not UTF-8 in the encoding of the settings ("File encoding", UTF-8 by default),
  else in a guess ("Guess file encoding", on), as Orca does for its diffs; the editor of Orca reads UTF-8 only. A byte
  order mark decides before both. The guess is chardetng's, over 8 KiB from the start of the file, or from around its
  first letter that is not ASCII when that is further in; Orca uses chardet with a threshold of confidence, so they can
  guess differently. The names and the code pages are those of Orca. The header of a file has the menu of encodings, which reads the file
  again in the one picked (until orcxide ends).
- A file is saved in the encoding and with the byte order mark it was read with. The lines that were not changed are
  written back byte for byte, with their line ends, so that a character with two spellings in Shift_JIS stays as it
  was. A new or changed line that the encoding cannot hold stops the save, and the window says which character.
- New lines end as most lines of the file do; "Line endings" is for a file that has no line end yet. "Insert final
  newline" (off) adds one at the end on every save, autosave included, to every text but a notebook.
- The sides of a diff are read each in its own encoding. git calls UTF-16 binary, so for such a file the patch is made
  here; "Show whitespace in diffs" has no effect on it.
- A file over SSH is read, shown and saved as one of this machine: in its encoding, with the lines that were not
  changed byte for byte, and with "Line endings" and "Insert final newline".
- Letters that look like ASCII ones are framed in the editor (`editor.highlight_ambiguous_characters`, on), by the
  rules and the lists of monaco-editor, with the language of the window and the locale of the system as the languages
  the person reads. Markdown is not. Unlike Monaco: comments are framed too, there is no hover that names the letter,
  no invisible characters, and the two-column diff is not framed (the file that is edited beside a diff is).

## An editor theme apart from the app theme (#648)

- "Light editor theme" and "Dark editor theme" follow the app theme unless another is chosen, as in Orca: the light
  or the dark one of the editor (Monaco's `vs` and `vs-dark` colors), or one of a plugin.
- Editors, diffs and notebook cells are laid out and painted inside an element that sets the theme of GPUI Component
  for them alone. The pop-ups of an editor keep the app theme.

## JSON schemas (#648)

- A JSON file is checked against the schema of its `$schema`, or the one that the catalog of SchemaStore has for its
  name, as in Orca; "Download JSON schemas" (on by default) turns both downloads off. The rules for what may be
  downloaded are Orca's: HTTPS only, no host of this machine or its network, 2 MB, kept for ten minutes.
- The language server of JSON, when installed, asks orcxide for the schemas of the network; without it, orcxide
  checks the file itself. `curl` follows redirects here, and where it ends is held to the same rules.

## Middle click on a tab (#637)

As in Orca, the middle button closes the tab it is let go over, of a terminal, a file, the diffs or the browser, and a
tab of the floating terminal. A pinned tab stays. It asks as the × does: about what runs in the terminals, and about a
file that is not saved. It closes on release, as a close on the press would leave the release to what comes under the
pointer.

## The menus of the tabs (#637)

As in Orca, the menu of a terminal tab starts with "Split terminal" ("Split Pane Right", "Split Pane Down"), which
brings the tab to the front and splits its current pane, and has "Copy Tab ID". It has no "Split terminal" while the
tab is shown as a chat. The ID is in Orca's form (`orcxideTabId:` and `tabKind:`); no command of `orcxide` takes it
yet. The menu of a page tab has "Copy Tab ID" too, with the `browserPageId` that `--page` takes. It has no entry that
mutes the page, which Orca has: the engine of orcxide's browser is not told to mute here.

The menu of a file tab has Orca's entries in Orca's order: "Move Tab to Split", "Move to New Window", "Move to
Window", "Rename", "Pin Tab", "Copy Tab ID", the closing ones, "Open Markdown Preview", "Copy Path", "Copy Relative
Path" and "Open Containing Folder". "Rename" types the name on the tab with its stem chosen, never writes over another
file, keeps what is not saved, and can be undone in the explorer when the file is in the folder it shows. Unlike Orca,
"Open Markdown Preview" shows the preview in the same tab, as orcxide has one tab for a file, and a file with changes
that are not saved is not moved to another window: it says to save it first. The same now holds on the way to the main
window, where a moved workspace dropped what was not saved.

## Moving panes by dragging (#637)

A pane is taken by the line over it (Orca also has a handle that shows at the top of a pane). The half of the pane
under the pointer that is nearest is marked, and letting go puts the dragged one there, also in the pane of a tab that
another group shows. A move that changes nothing is not offered. On a tab of terminals the middle of it takes the pane
into that tab, to the right of its current pane (Orca picks the pane and the side by the sizes), and its ends, another
tab or the rest of the strip give the pane a tab of its own there. The terminal runs on, and the agent of a tab goes
with its pane: which pane that is was taken to be the first one before, and is now read from the file it reports in.
A pinned tab does not lose its last pane, and a pane stays on its SSH host. Not built: Orca's preview of the tab under
the pointer, and cancelling a drag with Escape.

## The menu of the button for a new tab (#637)

The menu starts with "Search open tabs, history, files, URLs, agents…", which opens a list like the one to jump with:
it has the open tabs and the agents, and as it is typed into also the files of the workspace, the visited pages, an
address that is typed, and a search for the text. Orca has the field inside the menu, ranks its sources together with
its own rules and offers to create a file of the name; here the field is in the list, and no file is created from it.
The kinds of tabs under it are a terminal, a browser tab, a new Markdown file and "Open Markdown...", and Customize
moves them up and down, hides them (not the terminal) and resets the order. It is kept as `new_tab_menu` in the
settings, under the names Orca uses. Orca drags the entries and records their shortcuts there; neither is built.

## Bots: Look around (#652)

After Orca: a bot that runs Claude looks around a few times a day (every 4 hours from 8 to 20 on weekdays unless
said otherwise), from one interval after its first conversation, and lists up to five next steps under
"Suggestions". Start puts the request in the message box of its Home Chat without sending it; Dismiss keeps the step
away for 30 days. "Look now", "How often", "Weekdays only" and "Look for" are there, and on the command line
`bot look-around set`. Ten failed looks in a row turn it off.

Under "Automations" on the bot's home, "Tidy memory" and "Look around" stand among the automations, ordered as
Orca's cards are: failed, running, by the next run, with none, paused. A look whose time has come and that has not
started says "Due now". When failures turn a look or the tidy-up off, the Home Chat gets Orca's line about it (kept in
`.cards.json` in the bot's home). It shows in the chat view, and not above the terminal.

A look is `claude -p` in the bot's home that loads no settings of the owner (`--setting-sources ""`), no MCP server,
and only Bash, Read, Grep and Glob. Every use of a tool is first asked to `orcxide bot look-guard`, a port of
Orca's allow-list of read-only commands; what is not listed is refused. Should the guard not run at all, Claude's
own permissions still refuse a command that writes, as nothing allows it.

- **Not as Orca:** only Claude looks around (Orca also holds Codex to reads through its approvals); a new suggestion
  is not marked as new; one look runs at a time.
- Not verified: a real Claude in a look, and with it the guard as a hook of Claude. The tests run a stand-in.

## Bots: cards in the chat (#652)

A chat of a bot shows, among its messages and, while something waits, above its terminal: a bot it proposes
(`orcxide bot create --offer`), which is made only when "Create bot" is pressed, and the open items it wrote last,
with their status and, where one needs the owner, its options. The new bot begins with Orca's `SOUL.md` for a
proposal and takes the agent and model of the offer, not the folder, project or permissions of the proposer.

As in Orca, an offer is changed before it is accepted ("Edit" under the pointer, "Rename" when the name is taken) in
the dialog of a new bot, and hands workspaces over (`--worktree`, repeatable, by name, id or another selector): the
new bot's first turn takes them over, and the card says how many it took. Closing the dialog after a change asks first.

- A workspace is held by the bot from the moment its Home Chat starts, not once that turn has run; one that is gone
  by then is left out.
The chat also keeps a card for what its agent saved, in `.cards.json` in the bot's home, written by the command
that saved it: an automation that was created or edited (a row that opens to when, where it runs, where its results go,
its agent, its last three runs and its prompt, with "Run now", "Edit in chat", its switch and "Open page"; one with a
webhook is Orca's "Set up a webhook" card) and a tool that `bot tools add` added (with "Remove", which asks first).
The cards show what is there now.

"Memory updated" is added by the window: it reads `MEMORY.md` and the topic notes when a chat of a bot starts to work
and again when it rests, and lists the facts that are new and gone, the notes that changed, and whether anything else in
`MEMORY.md` did. A value that looks secret is not written down ("value hidden"). No card is made when another chat of
that bot worked during the turn, when the bot was being tidied, or when the owner saved the memory meanwhile. The window looks about once a
second, so a change written before it has seen the turn begin is not told.

`bot import plan` and `bot import done` run from a chat keep Orca's cards: the plan with a tick on each item that comes,
"Not now" and "Import N items" (the answer is typed into the chat, in Orca's words), and the summary with "Open" on the
soul, the memory and the automations. Unsent ticks are kept by the window only, and are gone when it closes.

`bot connectors --offer github|google` keeps Orca's "Connect a service" card. GitHub is what a bot here watches with
`gh`: the card opens that page of the bot and reads "Connected" once a repository is watched. Google asks for the OAuth
client file of the owner, signs the bot in to read with it, and tells the bot which account.

- **Not as Orca:** there is no card for Slack, Linear, Discord, Telegram, Lark or iMessage, which Orca connects through
  its cloud, nor its sign-in card for webhooks. The words about what each connector does say what it does here. A
  sign-in that waits for the browser cannot be cancelled from the card, and ends by itself. The bot is not told when
  GitHub gets connected.

- **Not as Orca:** Orca also asks that the turn itself edited the memory, which it sees in the calls of its agent; a
  terminal says nothing of them, so a change by another program during the turn is told as the chat's.

- A wait (`watch-pr`, `--once`) has no card. "Open page" goes to the bot's home, as orcxide has no page for one
  automation; the key and the signing secret of a webhook are unfolded there too. The tool card has no sign-in button.
- **Not as Orca:** an offer proposes no effort or server; a question with several picks is answered on the item.

## Keeping the place in the chat (ported from Orca)

- The end is followed until the wheel goes up, and again once the reader is back within 4 px of it, presses
  "Jump to latest" or sends a message. The button shows when more than 48 px are below.
- Orca's "New" line, which marks what arrived while the window was not the active one, is not built.

## The rail of the chat (ported from Orca)

- Marks at the right of the chat are the messages of the reader; a mark, or a result of the filter that Alt+Down or
  its button opens, goes back to that message and stops following the end.
- At most 20 marks, fewer in a low chat: a longer conversation is sampled with both ends, the message being answered
  and the one pointed at. A chat narrower than 512 px has no rail.
- Not built: Orca's list of prompts in history that is not loaded yet (the rail covers the loaded messages), and
  stepping through messages with the wheel over the rail.

## Carrying on after a restart (ported from Orca)

- "Resume running agents on restart" is on by default for a new profile and off for one from before, as in Orca,
  until it is chosen. Agents are brought back in their
  conversations either way (see "Bringing tabs back after a restart"); the setting asks the ones that were in the middle
  of a turn to carry on, with Orca's words.
- What was working is what the status file of the agent says. A restart of the machine loses that file, so the window
  also remembers it with its layout; a turn that ended after the window was closed, followed by a reboot, is asked
  about needlessly, which the words allow for.
- Claude Code and Codex only, which take the prompt on the command line that resumes. A tab's first pane only.
- With the setting off, the status bar says how many agents were cut off ("N agents to resume", Orca's words). Its
  menu lists them, Resume asks all of them to carry on by typing the same words, and Dismiss all forgets them. It is
  kept with the layout, so it stands until an agent works again. Unlike Orca there is no toast beside it, no choosing
  of single ones and no list of what failed; one that does not read yet goes on waiting.

## Replies and selections in the chat (ported from Orca)

- Reply on a message puts it over the message box; what is sent starts with Orca's quote of it (at most 500
  characters), so the agent reads it too. A command is sent without it. The quote of a sent reply is shown as such, and
  a press on it goes back to the message when it is loaded.
- Text selected in the conversation gets "Add to Chat", which quotes it into the message box.

## Custom slash commands in the chat (ported from Orca)

- `/` at the start of a message to Claude Code also offers the commands of the project and of the user
  (`.claude/commands`, a folder giving `folder:name`) and the commands and skills of the plugins that are on
  (`plugin:name`), within Orca's bounds. They are read from the files when offered.
- Not for an agent on an SSH host, whose files are not here, and not for Codex.

## Links in the chat (ported from Orca)

- A path in a message that names a file that is there, from the directory of the agent, is a link that opens the file in
  the editor at the line and column written after it. Plain words and whole spans of inline code; not blocks of code,
  and not for an agent on an SSH host.
- An address of the web opens as one in a terminal does, and a link shows where it leads.
- As in Orca, `#123` and `owner/repo#123` are links to GitHub in a project whose `origin` is on github.com. A number
  alone means the repository of `upstream` where there is one, as Orca's "auto" issue source does, else of `origin`;
  "Link #123 to GitHub in chat" (on by default) turns the number alone off. Not for GitHub Enterprise hosts or for
  agents on SSH hosts, and orcxide has no setting of the issue source of a project.
- As in Orca, a web link of a chat under the pointer shows a card ("Link previews", on by default): the page's site,
  icon, title, description and picture, or, for an issue or a pull request of github.com, its state, checks, title,
  labels, author and time, read with the user's `gh`. Orca's rules of what is never asked are kept (credentials in the
  address, names and addresses of the user's own machine or network, on every redirect; `curl` is told the addresses
  that were looked at), with its limits (4 redirects, 5 s, 1 MiB of a page or a picture, 64 KiB of an icon). The
  request calls itself OrcxideLinkPreview.
- Not as Orca: the card is a tooltip, which the pointer cannot enter, so it has no "Retry" and no menu "Stop showing
  this preview for numbers like #123"; it opens after the delay of tooltips, not 350 ms; AVIF pictures are not shown;
  agents on SSH hosts get web previews fetched from this machine, and none from `gh`. Not built: the card over a link
  in a terminal.
- As in Orca, the pull requests that a turn's `gh pr create` printed are listed under it ("Opened pull requests", on by
  default), with title and counts read with `gh` while the line is on the screen, again each minute while open and
  after a later `git push` or `gh pr merge`/`edit`/`close`/`reopen`/`ready`. Only repositories of the chat's remotes
  are read. Not as Orca: no button on the line that turns the setting off; several are not folded away; a command's
  here-documents and quotes are read more simply; no GitLab (Orca shows none either) and none for the commands of
  sub-agents.
- The lines saying how CI went ("CI results") are described under "CI results in chats".

## Pictures in the chat (ported from Orca)

- A press on a picture shows it over the chat; the arrows (and buttons) go through the pictures of the loaded
  messages, stopping at the ends, Escape closes, and Download asks where to save, starting in the download directory.
- As in Orca's dialog, the enlarged picture is zoomed and moved: a click on it goes to its own size (twice that when it
  is shown at it) and back, a click beside it closes, a drag moves a zoomed picture (Alt-drag any), the wheel moves and
  zooms with control held, Ctrl+plus, minus and 0 zoom it instead of the window, and the bar has zoom out, zoom in, "Fit
  to screen" and "Copy as PNG". It is drawn over the chat, not over the window as Orca's modal is.

## The workers of a chat (ported from Orca)

- Below the conversation stand the workers that its agent started, those of their workers among them, with how far
  each is; a press shows its terminal. It opens by itself while one waits for a permission.
- Allow and Deny answer the permission hook of the worker as the person, whatever "coordinator approvals" says, and
  the coordinator is told. The dialog in the worker's terminal stays: whoever answers first wins.
- As in Orca the dock lists what runs and what failed in the last four hours (four failures at most), needs first; a
  worker that succeeded leaves it. A failed one whose terminal is closed opens on why it failed. "Clear" and "Clear
  failed" take failures out. Terminals that run workers of a Run this chat coordinates are rows that open them.
- "Stop" closes the worker's terminal and those of its helpers that are not kept open, also of one that the user chose
  to keep: it is the user who asks. A Stop or Clear that fails says why, with "Retry" and "Dismiss".
- The oldest question is a card; the others are lines with "Show".
- **Not as Orca:** Stop asks first, naming what is lost. Stop and Clear stand on the row, not only under the pointer.
  Ages are drawn again every 30 seconds unless something runs. A question has no countdown, as here none is denied by
  itself: after two minutes only the dialog in the worker's terminal is left.
- Not built: the model of a worker on its row (it is not kept), and receipts of answered questions in the
  conversation.

## Explorer and source control: what was missing (#639)

- A folder that is unfolded and holds nothing but one folder takes it onto its row, three folders and 18 characters
  of names at most, as in Orca; a symlink keeps a row of its own. What is hidden still counts as being there. "Compact
  Folders" in the menu of the explorer turns it off; unlike the other two entries there, the choice is kept, in
  `explorer.json` beside the list of projects. In such a row each folder is pressed, dragged and dropped on by itself,
  and Left and Right go from one to the next.
- "Copy" puts the file itself on the clipboard, as `text/uri-list` for the file managers of KDE and
  `x-special/gnome-copied-files` for those of GNOME, and its path as text. Orca offers only the one of the desktop it
  runs on, through `wl-copy`. Wayland only: on X11 the path is copied as text.
- "Add as Project..." is on a folder of a project that is not a git repository, as in Orca, and asks first. A folder
  without git is then asked about as when it is added from the sidebar.
- "Open in" of the menu of a row puts the apps in place of the menu, which has no submenus. The menu of the explorer
  has "Open in {app}" for each app and "Open in File Manager", for the folder of the workspace.
- "Open in Orcxide Browser" is on every file, "Open Markdown Preview" on Markdown, as in Orca.
- What is not committed is listed under "Changes" and "Staged" (Staged first where the setting says so), conflicts
  above them, as in Orca: untracked files are among the changes. A file that is staged in part is in both of its
  groups, with the line counts of all its changes in each. A heading folds its group and has "Stage all" or "Unstage
  all", not while the list is narrowed by name. The "Discard all" and "View all" of each group of Orca are not made:
  the two above the list are of everything.
- Discarding a file still puts it back to the last commit, what is staged included, from either of its rows. Orca
  keeps what is staged when a row of "Changes" is discarded. The question says so for a file that is staged in part.
- "Open in File Explorer" in the menu of a change chooses the file in the explorer.

## Bots: more events, "Only when" and the event's thread (#655)

Orca is told of events by its cloud; orcxide asks `gh`, as before, and Linear with `ORCXIDE_LINEAR_API_KEY` (or the key
kept in the window). Added are Orca's events that `gh` or Linear can be asked about: pull request merged or closed,
issue closed, comment, review comment, review, CI passes, label added, deployment finished, security alert, and in
Linear: assigned, issue created, issue moved. `--on` takes orcxide's names and Orca's (`github.pr_merged`), with Orca's
filters `contains=`, `label=`, `subject=`, `from=`, `except=`; they are also `--contains`, `--label`, `--subject`. The
window calls this "Only when". Text is read only to filter: the prompt still gets nothing but the address (D11).

- Comments, reviews and labels of whoever `gh` is signed in as start nothing unless `from` names them, as Orca leaves
  the owner's out: the bot and its workers act as the owner. A comment with the mark of orcxide's replies starts
  nothing either.
- Merged and closed pull requests and closed issues are asked about by who opened them: the lists of GitHub do not say
  who merged or closed.
- Of a security alert only the address is read; a secret scanning alert holds the secret.
- `--results-to thread` posts the run's last message as a comment on the issue or pull request, with secrets redacted
  and the mark. It is not the default, unlike in Orca: it publishes what an agent wrote under the owner's name, so it
  is chosen. What cannot be posted goes to the Home Chat with why.

"Mentioned", "review requested" and "assigned" on GitHub are of whoever `gh` is signed in as: a mention is looked for in
the comments on issues and pull requests (not in their descriptions or in review comments), the other two and "pull
request ready" in the repository's issue events. Conflicts and finished CI start once for each head of an open pull
request of the repository; unlike in Orca they need no `subject=`.

Later added: `github.pr_pushed` (a head committed after the pull request was opened, by who committed it; asked with
GraphQL), `github.workflow_finished` (each attempt of a finished run, those of this repository's own heads), and
`linear.mentioned` (the owner's mention notifications). `in=` names other repositories (`gh` is asked once for each,
with `GH_REPO`) or Linear team keys, `project=` Linear projects by name or id. An automation with them is left out of
a shared bot. Not as Orca: `run=` for one workflow run is not there, and `from=` is still of GitHub only. Not verified
against a real GitHub or Linear: the tests give the answers.

## Bots: the webhooks card (#655)

Orca's hooks are reached through its cloud relay; orcxide keeps its own on 127.0.0.1 (D11), so a sender outside the
machine needs a tunnel that the user sets up. The card on the page of a bot, the rotation with the old key kept for a day
or stopped, the recent calls, the sample call, the sender signatures (GitHub, Standard Webhooks, Sentry, Linear,
PagerDuty, Stripe) and `where=` follow Orca. A call without the right key or signature is counted and nothing of it is
kept; a delivery that names itself again starts nothing; a hook starts at most 200 runs in an hour. A secret is kept in
`automations.json` (mode 0600), since the daemon has to check signatures with it, and is left out of a shared bot, as
keys are. The per-hook choice of where the results go, and what happens to a waiting call, are under "sending results to
the owner, a channel or a Linear issue".

**What is kept of a call** (so that `webhooks calls --call` and `webhooks check` work, as Orca's cloud keeps it): of
the last 50 calls of a hook that had the right key and were not ignored, the headers without those that carry a
credential, a signature, a cookie or what a proxy added, and up to 64 KiB of the body, with the hook's key blanked
wherever it was echoed. They are in `webhook-payloads.json` (mode 0600) beside the automations, follow a rename and go
with the automation. Nothing is kept of a refused, ignored or duplicate call. **Not as Orca:** a form body is kept and
filtered as text.

## Bots: what a bound project gives (#655)

As in Orca, the chats of a bot that is bound to a project are told of it, load its skills and get its variables; where
Orca gives the MCP servers of the project's repository, orcxide gives those of its configuration whose directories
include the project. The secrets are granted one by one in the settings of the bot, and changing the project takes every
grant back. They are given to a chat that the owner starts, from the window or with `orcxide bot start`, and not to what
runs unattended (automations) or to a chat that a bot starts; Orca has the switches and the rule ("owner-approved runs")
but, at 2d3012bf3, no run that passes them. The client only names the project and the granted secrets to the daemon,
which reads the values when it starts the terminal, so none is kept in a layout or sent by a client. This keeps a
secret from being handed over by mistake, not from an agent that runs as the user.

The project's instructions file (Orca's `instructionsPath`) is a setting of the project, "Bot instructions file", which
Orca has no field for on a screen. As in Orca it is a path from the project root, at most 32,768 bytes of it are told,
and nothing is told when it is a link, leads out of the project or is not a plain file.

## Bots: the first bot (#655)

As in Orca, New bot says how many bots OpenClaw or Hermes keep on the computer while there is no bot, until that is put
away, and offers a free name under one that is taken ("Use Scout 2"). The search offers "Browse templates" while there
is no bot. That it was put away is a file beside the folder of the bots, where Orca keeps it in the window's storage.
Not built: installing an agent that is missing, as Orca downloads its own copies of the agents, which orcxide does not do.

## Bots: mascots, colours and pasted pictures (#655)

A new bot, made in the window or with `orcxide bot create`, has one of Orca's mascots. Its settings offer them with
Orca's colours and any color of one's own. A mascot is written into the home of the bot as an SVG with its color filled
in, as Orca fills it for its own pictures, and its file name says which mascot, color and outfit it is; so everything
that shows a bot's picture shows it, and no field of `bot.json` is added. "Paste picture" takes a PNG or JPEG from the
clipboard. What is brought, from a file or the clipboard, is turned as its camera says, cut square from its middle and
kept as a 512 px PNG, and one under 128 px on its short side is refused, as in Orca; the file it came from is not
touched. Pictures brought before are left as they are, and Orca's softening of a picture whose PNG is over 2 MB is not
done. Replacing a picture that was brought asks, as its copy is deleted; replacing a mascot does not.

A mascot can wear one of Orca's nine outfits. The art is Orca's large sheets; the picture holds its outfit's whole sheet
and shows the mascot's part of it, so no image is decoded or cut here (a dressed picture is up to about 400 KB). The face
an outfit redraws (eyes looking down) is drawn as Orca draws it.

A picture can be generated from a description of at most 500 characters, as Orca does with the user's own Codex: one
separate run in an empty temporary folder, read-only, with Orca's instructions around the description; the picture is
taken from where the image tool saved it under `CODEX_HOME`, and that folder of the run is removed. The field shows only
when Codex has its image tool; what was made is shown first and becomes the bot's picture only when taken, and throwing
it away asks. Verified with a stand-in for Codex only, so what real Codex answers, its features list and where it saves
are Orca's reading of them.

Missing: Orca's Grok and Antigravity, its choice between agents, and keeping a generated picture across a restart.

## `automations`, as Orca names it (#658)

`orcxide automations` has Orca's commands and flags over the same automations as the older `automation`, which still
works. The id of an automation is its name. `--trigger` takes Orca's presets, a cron expression or the RRULE forms that
Orca takes, and is kept as cron. `--on` takes `github.issue_opened`, `github.pr_opened`, `github.ci_failed` and
`webhook`, one for each automation, narrowed by `from=` and `except=` only.

As elsewhere, what deletes or writes over something asks for `--force`: `remove`, which Orca does not ask for, `edit`
over a value and `cancel-run`. `watch-pr` and `--once` need `--bot`.

Not taken, as orcxide has nothing behind them: `--repo`, `--project`, `--host`, `--setup`, `--base-branch`,
`--workspace-mode` and `--source-context` (no new worktree for each run), `--timezone`, `--precheck-timeout` (60
seconds), `--extra-agent-args`, `--agent`/`--model`/`--effort` of a bot's automation, `--item`, `--runs-in chat:<id>` and
the other places of `--results-to`.

## Agents by the ID of their conversation (#658)

`orcxide agent list|show|read|send|wait|installed` are Orca's. The ID is `orcxide_session_id:` and the id the agent
reported to its hook, so it is the one the agent resumes by. `agent list`, which used to print what can be started, is
now `agent installed`. `agent send|read|wait` with the number of a terminal work as before.

orcxide's chats are views of terminal agents, so unlike Orca, which refuses terminal agents, `send` types the message
into the terminal. It refuses an agent that waits for a person, where the text would answer the question, and one that
has ended, where it would go to the shell. The daemon now says which file each terminal reports in; with a daemon from
before this, the list is empty until it is restarted.

As in Orca, a message to a busy agent is queued and `--now` sends it into the running turn. The queue is orcxide's own,
not that of the agent's program: the message is kept with its receipt, and the daemon types it once the turn has ended,
one message a turn. It is lost with its terminal, and `agent wait` then says `unproven`.

`wait` takes the request to be done when the agent's transcript holds the message once more than before and its turn
is over. Without a transcript it can only tell for an agent that was not busy. The receipts, with the text sent, are
kept in the runtime directory, which only the user reads. Not taken: `--now`, a turn shared with another message and
`--environment`.

## `file open` and `file diff` open tabs (#658)

As in Orca, `orcxide file open` and `file diff` open a tab in the file's worktree and leave the view as it is;
`--focus` goes there. `file open` takes `--line` and `--column`. `file diff PATH` used to print the changed lines; it
now opens the diff, and `git diff` prints it. The diff is of everything that is not committed: orcxide has no view of
the staged part alone, so `--staged` is not taken.

## Accounts from the command line (#658)

`orcxide account add` runs the agent's own sign-in in the terminal it is given in, with a new folder of the kind the
window makes, and keeps the account only when that succeeds. As in Orca, Claude Code signs in with `claude auth login`
and Codex with `codex login --device-auth`. `account list --agent` and `account rm --agent --account` follow Orca's.
`account rm` deletes the folder orcxide made, with the sign-in and the past sessions in it, so it asks for `--force`; a
folder added by hand stays on disk, and the agent's own sign-in is never removed. The former
`account add AGENT NAME DIRECTORY` and `account remove AGENT NAME` still work and delete nothing.

## Commands for discovering orcxide (#658)

`orcxide agent-context` prints the commands of the registry in the shape of Orca's schema. `skills installed` lists
what the agents can read, and `skills update` brings only the installed skills of orcxide to this version; a copy
changed by hand stays without `--force`. A repeated `--skill` now keeps every name, for `skills install` too.

Not built, because orcxide lacks what they act on: `skills share` (there is no publishing of skill bundles),
`vm recipe doctor` (there are no per-workspace environment recipes), `mcp env` (it serves Orca's WSL terminals) and
`profile state` (there is no profile database to recover).

## Plugins from the command line (#658)

Orca's plugins run JavaScript in a sandbox; those of orcxide are a `plugin.toml` of commands, panels, themes and
icons, so only the commands that mean something for that are there: `plugin install|update|uninstall`,
`plugin catalog list|add|rm`, `plugin validate|inspect`, beside `list|show|enable|disable`. A catalog is added, and a
plugin with commands or panels installed or updated, only with `--approve <fingerprint>` of what is asked, with Orca's
exit codes (2 invalid, 3 approval needed). A new version asks again, as in the window. `uninstall` and `catalog rm`
ask for `--force`. Install takes the id of a catalog entry; Git URLs and folders are not taken, as the window takes
none.

`plugin create <dir> --template theme|icon-theme|command|panel|mcp-server` writes a plugin into a new or empty folder,
`plugin validate` (also `plugin check`) reads the manifest as the app does and looks at every file it names, and
`plugin release-entry` prints the release of the committed head for a catalog, without publishing it. The templates
are those of Orca's that mean something for a `plugin.toml`. Not built: `types`, `test`, `logs`, `system`, `restart`,
`dev`, `open` and `shot`, which serve Orca's plugin runtime.

## Rolling a plugin back

As in Orca, a plugin that was updated has "Roll back to …" in its place in the list: the version that was replaced is put
back, the one that is left is kept in its turn, and the automatic update leaves the version that was rolled back from
alone until a newer one. One earlier version is kept, under `plugin-previous/`. Where the earlier version runs more than
the installed one does, the dialog shows its `plugin.toml` and asks as for an install. Orca has this in the menu of the
row; here it is a button of the row. There is no command for it, as in Orca.

## Disabled agents, launch commands and default models (#646)

- As in Orca, `agents.disabled` takes an agent out of every list and refuses to start or continue it; its status hooks
  are taken out too. Its conversations stay where they are.
- `agents.settings.<id>.command` takes the place of the program. Orca gives it to a shell; here it is split into words
  and run without one, so a line that needs a shell is refused when the settings are read. An agent that is not found
  on `PATH` is offered when its command can be run.
- `model` and `effort` are given to a new session only, and not to one whose arguments name their own, as Orca yields
  to them. An effort is chosen for a model: without a default model it is not used.

## A server of its own for each Codex in a terminal (#646)

Codex since 0.157 runs its terminals as clients of one server for each `CODEX_HOME`, which keeps the hooks and the
life of whichever started it. As Orca does, orcxide starts its Codex with `--no-daemon`, where `codex --help` names
it, asked at every start so that an older Codex is not broken. A Codex that was typed into a shell is not wrapped:
orcxide adds nothing to the startup files of a shell, where Orca defines a `codex` function. For that one there is
the warning, whose fix runs `codex features disable daemon_auto_start` and, only if chosen, `codex app-server daemon
stop`. Both change what Codex does outside orcxide, so it is asked first.

## Tab names from the first prompt (#646)

Off by default, as in Orca (`tabAutoGenerateTitle`). The name is made from the prompt the hooks told of, by rules
and without a model. It is made once, is not saved (the prompt is kept beside the status file, so it is made again),
and never covers a name the user gave. It is shown on the tab; the lists of agents go on naming the agent.

## Searching the whole history (#657)

Orca keeps a full-text index that a person turns on. orcxide reads the conversations anew at each search, on all
cores: there is nothing to turn on, to fall behind or to hold a second copy of what was said. It costs time in a
large history; an index can be added behind the same flags. All words must be said in one conversation; what tools
printed is not searched. As in Orca, `orcxide search TEXT` searches this history; the search of the files here, which
had that name before, is `orcxide file search TEXT`.

## Starting an agent with options (#657)

"Start with options…" in the menu of new tabs asks for the agent, its model and effort, the permission and the first
prompt. It offers first what the settings start the agent with, and changes nothing in them: a choice holds for the
one session. Arguments of the user that name a model or an effort stand, and the dialog says so.

## Appearance and general switches (#647)

- "Sidebar appearance" has Orca's tint color and strength (`#18181b`, 0.08, at most 0.35), mixed into the background of
  the window for the left sidebar only. Orca also takes the colors of rows and borders from the tint and offers the
  setting only to who has it on already; here the rows keep the colors of the theme, and the setting is always offered.
- What the status bar shows besides the usage of agents is chosen in Appearance and in the menu of the bar: remote
  hosts, the Resource Manager, ports and git blame. The keep-awake switch and the button of the activity have no
  switch, as Orca's bar has no such items.
- Preview tabs, the order of Ctrl+Tab (most recent, or as the tabs stand) and the middle click paste of terminals are
  switches, with Orca's wording and defaults. A tab keeps that it was opened to look at while preview tabs are off.
  The middle click setting is that of the terminals; the editor has no such paste of its own.
- "Show Git Ignored Files" (`files.show_ignored`) and the tree or list of source control (`source_control.view_mode`)
  are settings; the dotfiles toggle of the explorer is remembered for each worktree in `view.json`.
- "PR Updates" (`source_control.pr_auto_refresh`) is Orca's cadence: the usual intervals, five times them, or none but
  a first read and what is read on coming back to the window. It applies to the pull requests of the sidebar and to the
  checks panel. `minimal` is read from the file and shown as "Less often", which is what Orca's window offers.
- The terminal's font (`font.family`) and line height (`font.line_height`, 1 to 3) are settings. As in Orca, the line
  height is a multiple of the height that the font itself asks for, and 1 without a value. Each field of a font (terminal, interface, editor, chat) can be typed or picked from the installed families.
- "App icon" is the icon in the tray: orcxide has no icon of its own in the launcher to change, since it installs no
  desktop entry. The built in pictures (classic, light, blue) are orcxide's own prompt sign, not Orca's logos. A custom
  image is checked as Orca checks it (PNG or JPEG, square, 64 to 2048 pixels, at most 10 MB) and is read from where it
  is instead of being copied, so nothing is written over and removing it keeps the file.
- The pet (`appearance.pet`, off by default, under Experimental) is "Mochi", a small animal drawn for orcxide; Orca's
  bundled pets are others' characters and are not copied. Its moods follow Orca: it waits while an agent asks, runs
  while one works, shows something to review after one finished unseen, and idles. It can be dragged, hidden, sized
  (60 to 360) and replaced by an image from the menu in the status bar, which keeps the file where it is. Orca's pet
  bundles, sprite sheets and the window outside the program are not built.

## Links and chat (#649)

- What a plain click and a middle click on a link of a terminal do (`terminal.link_click`,
  `terminal.link_middle_click`) has Orca's choices, wording and defaults: the card of actions, opening it, or nothing of
  its own, in which case Ctrl-click is needed. The middle click applies to web addresses only, and a program that takes
  the mouse gets it first. Links of a chat are not governed by these.
- `browser.open_links_in_background` opens a link in the view of the browser without turning to it. "Open links as"
  (`browser.open_links_in_app_placement`, "Split" by default) is as in Orca: a link that opens in the browser while
  the browser has no tab puts it in a group to the right of the one in use, which keeps what it shows; "Tab" adds it
  to that group. Not as Orca: orcxide has one view of the browser, so once it has a tab, links open there, wherever it
  stands, and "Split" goes by the group in use, not by the pane of the link. Labels for localhost per worktree are
  described below.
- The chat has Orca's code text size (12), line height (1.5) and contrast (100, where the text is 88% of its color over
  the background, so it is a little softer than before), "Match terminal interface" (the terminal's font, size and
  colors for the messages; buttons keep the colors of the app) and "Scroll to latest when sending".
- "Match Claude Code to terminal theme" (`terminal.claude_theme_sync`, off by default) writes `themes/orcxide.json` in
  Claude Code's configuration directory and selects it in its `settings.json`, only over `dark`, `light`, `auto` or no
  theme, and puts that back when turned off. Turning it on in the window asks first, naming the file. Unlike Orca, only
  the usual configuration directory (`CLAUDE_CONFIG_DIR` or `~/.claude`) is synced, not those of accounts, and the
  version of Claude Code is not asked for whether it loads custom themes.
- Spellcheck of the chat box ("Spellcheck", on by default): words are checked with `spellbook` against the Hunspell
  dictionary of the language of the locale in `/usr/share/hunspell`, else `en_US`; the menu of an underlined word
  offers corrections and "Learn Spelling", kept in `dictionary.txt` beside the configuration. Code, paths, addresses,
  `@` and `/` words, words with digits or inner capitals, and Japanese, Chinese and Korean are not checked. Not as
  Orca: Chromium's dictionaries and rules are not there, and there are no system text replacements on Linux, so the
  setting is called and described without them; one dictionary at a time.

## Idle stop and idle compaction of chats (#649)

Orca stops and compacts the chats of its own transport. Here a chat is a view of a terminal agent or of the client of
the protocol, so both act on that program.

- "Stop idle agents after" (`chat.idle_stop`, 30 minutes by default, Orca's choices) ends the program of the terminal
  of a chat whose agent has been done for that long, on screen or not, and leaves in its place a shell line that runs
  the command which goes on with the conversation once Return is pressed. The next message from the chat starts it and
  is sent when it takes input; a message that was changed meanwhile stays in the field. The tab stays stopped over a
  restart of orcxide and of the daemon.
- Only what can go on is stopped: Claude Code, Codex, and an agent of the protocol that can load a session. What would
  be lost or cut short holds it back: text typed or pasted into its terminal after its last turn (it may still be in the
  field of the agent), queued messages, an open question or permission request, subagents, background commands, a
  schedule, monitor or wake-up it set, its workers, and being a worker itself. A turn has to have been seen since
  orcxide started. Not stopped either: chats of bots (answers, mail and automations are typed into them), terminals of
  SSH hosts, and agents that were typed into a shell. A text that `orcxide terminal send` left unentered in the field
  is not noticed.
- "Claude Artifacts" (`chat.claude_artifacts`, off, as in Orca): a structured chat of Claude Code is started with
  `CLAUDE_CODE_ARTIFACT` at `1` or `0`, unless the agent's environment already says it.
- "Compact idle Claude chats" (`chat.idle_compaction`, on) types `/compact` at 90% of the life of an hour-long prompt
  cache that holds 200k tokens or more, as Orca does, and not when Claude Code is told not to compact by itself. A
  stopped agent is started for it and stopped again once the compaction is in the transcript. Five-minute caches are
  left alone. The line of such a compaction reads "Context compacted while idle" while the chat is open.
- Not verified with a signed-in agent: the tests use stand-ins.

## Names of chats (#649)

- "Name chats automatically" (`chat.auto_name`, on) as Orca's: the tab of a chat is named after its first message, cut
  at 48 characters; when its turn ends, the title the agent saved itself (Claude Code's `ai-title`) takes its place.
  With a recipe for "Chat name" (an agent, a model, arguments or a template of its own), that agent is asked for the
  name instead, and twice more if it fails. A name the user gave is never touched; bot chats and workers are skipped.
- Differences: the recipe is edited under Git, "Source Control AI", with the other recipes; a failed naming is not
  reported; an agent that saves no title (Codex's interface, clients of the protocol) keeps the first message.
- "Generate chat titles with Antigravity" (`chat.antigravity_chat_naming`, off) as Orca's, shown where the recipe names
  no agent and no arguments: a chat of Antigravity is then named by `agy acp`, asked on a home of its own under
  `acp-text-task-homes/antigravity/` of orcxide's data, which holds a copy of the sign-in and is removed when `agy` has
  ended; one left by a crash is removed before the next is made. Nothing is asked where `agy` is not signed in with a
  Google account, is set to another way of signing in or to a gateway, or had trouble with the keyring. **Not as
  Orca:** orcxide has no chat sign-in of Antigravity besides `agy`'s own, and no `installation_id` is shared with
  the run.

## Suggested prompts (#649)

- "Suggested prompts" (`chat.prompt_suggestions`, on): after a turn of a chat on screen that was seen at work ends
  with a reply, a suggestion stands in the empty field; Tab, the right arrow or the "Tab" button put it there, and
  nothing is sent. "Suggest next prompt for other agents" (off) and "Suggestion predictor" as Orca's.
- Differences: Orca takes the suggestions of Claude Code and Codex from their own connections. Here the agent is a
  terminal program, so it is asked once without a terminal (Claude Code with `haiku`, Codex as for drafts), which
  costs more than a native suggestion; the program of `drafts.command` is asked instead where one is set. The
  predictor is Claude Code or Codex only. What is sent is shorter than Orca's: the first and last messages of the
  user and the end of the last reply, without the files and commands of the turn. Claude Code's own grey suggestion
  in the terminal is left as it is.

## CI results in chats (#649)

- "CI results" (`chat.ci_results`, on): a line stands among the messages, by its time, for each finished result of the
  checks of a pull request the agent opened, or of that of the branch after it pushed: "CI failing on repo#3 at
  8d5f74b" or "CI green on", with links, and a button that turns the lines off. What makes a new result is Orca's rule.
- Differences: the checks are read with `gh` every minute while the chat is open, not in the background for closed
  chats, and not for agents on hosts; the agent is not told of the result; lines are kept beside the status file, so
  they go with the tab. `gh` gives no id of a run, so a rerun is told by the address of its details.

## Localhost worktree labels (#649)

- "Localhost worktree labels" (`browser.localhost_worktree_labels`, off): a link or a port of this computer whose port
  is one a workspace listens on opens as `http://<worktree>.orcxide.localhost:PORT/`, through a proxy on 127.0.0.1
  that passes it on. The labels are made as Orca makes them.
- The names end in `orcxide.localhost`, not in Orca's `orca.localhost`. Only `http` addresses, and none of a
  workspace on a host. A request that does not change the protocol ends its connection, so that each is routed by its
  own name. The proxy listens while orcxide runs.

## Predictive echo for terminals on hosts (#649)

- "Predict typing in remote terminals" (`terminal.predictive_echo`: off, auto, always; off) and "Predicted text
  style" (underline, dim, none; underline) are Orca's, and so are the rules: nothing is drawn before one typed
  character was echoed where expected, so that a password prompt shows nothing; "auto" draws only where echoes are slow.
- Differences: there is one choice for all hosts, not one for each ("Apply to"). The program that runs on the host is
  not known, so predictions stop on the alternate screen (editors, pagers, `tmux`) and not by Orca's list of programs.
  The underline is solid, not dotted. A prediction is given up by time alone, as no host says which input it has taken.

## Inline visuals in chats (#649)

- "Inline visuals" (`chat.inline_visuals`, on): Claude Code that orcxide starts is given a plugin with Orca's skill,
  ported, and `ORCXIDE_CHAT_SCRATCH_DIR`. A line `::orcxide-visual{file="…" title="…"}` in a reply is replaced by the
  page, with Orca's rules for the line, the size and what the page may load.
- The page is interactive, as in Orca: a frame without an origin, under Orca's content policy, that is clicked, typed
  into and scrolled. Pictures of this computer are filled into it, and then nothing comes from a CDN.
- Differences: orcxide has no web view inside its window, so the page runs in a headless Chromium of its own (not that
  of the browser tabs, without their data) and its frames are drawn in the chat. No name but those of the allowed CDNs
  is found, and everything else goes to a proxy that is not there, this computer included. The left button, the
  wheel and keys reach the page; the shape of the pointer, a right press, a drop and the text that an input method
  is still composing do not. The scale of the screen is the one the browser was started with. One folder, in the data
  directory, serves all chats and is not emptied. Only Claude Code on this computer learns of it, not Codex, chats over
  ACP or agents on hosts, and there is no sharing of a page.

## Automations: a worktree for each run, and how a run is started (#659)

As in Orca, an automation says either to work in its directory or to make a new worktree for each run
(`--workspace-mode new_per_run`), from a base branch (`--base-branch`, else that of the project), named
`auto-<name>-<time>`. Its directory has to be in a project of orcxide. The worktree stays after the run; the cleanup of
workspaces is where it goes.

- `--setup run` starts the setup of the project in a terminal of its own beside the agent, and opens one for each
  default tab of `orca.yaml`, as Orca does. Each stays a shell when its command ends. Only commands that were accepted
  run: where a branch changed the `orca.yaml`, neither the setup runs nor does a tab with a command open. With
  `--setup skip` every default tab opens as a shell and runs nothing.
- "Open workspace" on the page of a run shows its worktree, with the terminals of the agent, the setup and the default
  tabs in tabs. A run of no window opens none by itself. A terminal that was closed, or whose daemon is gone, is not
  brought back.
- `--model`, `--effort` and `--extra-agent-args` are for the agent. The extra arguments are those that Orca allows: the
  model, the effort and, of Claude Code, more directories. None of the three goes with a session that is used again,
  nor does a new worktree.
- `--timezone` is the zone the schedule is read in; `--precheck-timeout` is at most 600 seconds, 60 by default.
- A bot's automation runs in its home with its bot's agent and model: it takes the zone and the time limit only.
- `automation edit` and `automations create` / `edit` take them too, and what is not given stays. As in Orca,
  `--setup` is refused for an automation that makes no worktree, and an empty `--base-branch` or `--extra-agent-args`
  takes the saved one away, which here needs `--force`. `automations` takes no `--model` or `--effort` of its own, as
  Orca keeps them for bots, and no `--repo`: a worktree is made of the project of the workspace.
- A wait is of a bot only: Orca's command line refuses one of no bot too, and its editor makes none.
- As in Orca, saving from the editor asks to accept a setup that was not, when the automation is new or its workspace,
  its setup choice or its base branch changed; "Do not run" keeps it with `skip`. What is shown is the `orca.yaml` of
  the chosen repository, where Orca reads that of the base branch: a base branch with other commands runs none.
- "Open in" of the editor keeps Chat or Terminal, as Orca does: unless one is picked, as new agents open. A chat takes
  no extra arguments. Here the agent of a run is one in a terminal either way; with Chat, "Open workspace" shows it in
  the chat view. An automation made by the command line, which has no option for it, opens as a terminal.
- Not built: Orca's SSH target (an automation runs on this computer).

## Automations: the editor of the page (#643, #659)

An automation is made with "New Automation" on the page, or changed with "Edit" in the menu of its row, in a dialog
as Orca's: the name and the prompt beside the settings, with the defaults, words and choices of Orca (weekdays at 9:00,
the agent of new workspaces, 12 hours of grace, a fresh session, the chosen worktree, and the setup of the project only
where the project runs it without asking). The time is picked as hour, minute and AM or PM, and a custom cron is shown
field by field. One that is given no name is "Untitled automation", with a number when that is taken, as names tell the
automations apart here. A new schedule is read by the clock of this computer; a changed one keeps its zone, which only
the command line sets. Closing it asks before what was changed is lost, and a template asks before it replaces what was
written. The agents offered are those that are installed and not turned off, and those of the user; model, effort and
the base branch are typed, where Orca offers lists. An automation that an event starts keeps its event, and who may start
it: those are chosen on the page of its bot. A wait is not changed. The place is chosen among the worktrees of the
listed projects.

## Automations with every agent

A run can use any agent of the catalog or of the user that is not turned off, as in Orca, from the editor and from
`--provider`. Claude Code and Codex take the prompt on the command line as before; each other agent takes it its own way,
and one that takes none is typed it once it reads and its screen has been still for 1.4 seconds, with 30 seconds at most.
The run goes on when the typing fails, and the command says so. Model, effort and extra arguments are asked only of
agents that have an option for them, with the allowed extra arguments of Orca. A bot's automation still runs its bot's
agent, which is Claude Code or Codex.

## The actions of the activity list (#643)

As in Orca, the menu of a row opens it or goes to its workspace, copies its path or title, marks it read or unread and
takes a finished one from the list; on one of several picked rows it marks or clears all of them. Rows are picked by
their box, with Ctrl and Shift, or by kind with "Select rows". "Clear completed" takes the listed ones that are done or
failed and offers "Undo" for four seconds. Clearing closes no tab and ends no agent, so it does not ask. What was cleared
is kept with the tab over a restart, and is listed again when its agent does something after it was cleared.

The bulk bar shows Orca's icons with tooltips, and the way back is a toast at the bottom of the window. "Mark as unread"
has the bell that the row uses, not Orca's own icon. Not built: the marks of bot items, which are not in this list.

## The session history: groups, order, latest turns and deletion (#643)

The sessions of the workspace, of its project or of all directories are listed. "View options" holds, as in Orca, the
agents, the grouping, "Hide empty sessions" and "Reset view". The menu of a session copies the command that resumes it
in a shell, its id and the path of its log, and opens the log or the working directory. "Open Log" and "View Log" open
the file in the editor of the user, as other files are opened here. The filter also finds a session by its branch and
model, which are read for Claude Code, Codex, Gemini CLI, Copilot, Grok and Pi. Under an opened session of Claude Code
its sub-agents are listed.

A session in which nothing was typed and that was given no title is never listed, so "Hide empty sessions" only takes
away titled ones. What is chosen in the view is not kept over a restart, unlike in Orca. Not built: jumping to the pane
or worktree of a session, the number of sessions listed, sessions of sub-agents as their own kind, sub-agents of OMP,
and dragging a session onto a pane.

As in Orca, the sessions are under their project (else their folder), folder or agent, each group with its count, ordered
by when they were changed last or made. In the filter `repo:` looks at the project, `path:` at the directory and the
file, quotes keep words together, and a query of more than 2 KB finds nothing. "Latest turns" shows the last three
things said, without a prompt that repeats the title. Agents are named as Orca names them.

"Delete" asks with Orca's words and cannot be turned off; on a session that cannot be deleted it is greyed out and says
why. What is a file or a directory goes to the trash of the desktop, as in Orca.

- Deleted are what Orca deletes: the transcript of Claude Code (with its directory of subagents and its `session-env`),
  Gemini CLI, Cursor, Devin, Copilot, Droid, Pi, OMP, OpenClaw and CodeBuddy; the directory of the session of Rovo Dev,
  Cline and Grok; an Antigravity conversation with what is kept beside it. Codex and OpenCode 2 delete their own
  (`codex delete`, `opencode session delete`). A link, and anything not really inside the place of its agent, is refused.
- The tabs and panes of a deleted session are closed. When Codex refuses because one is open, they are closed and it is
  asked again for up to five seconds; Orca first looks for Codex's lock on the session, orcxide does not.
- A session of Devin that is a row of its database is not deleted.
- The time a session was made is that of its file, where the file system says it.

## Bots: the headers of a tool (#332, #655)

- Orca keeps the headers of a tool sealed by the app, outside the bot's folder, and the agent reaches the tool through
  an HTTP relay of the app. orcxide keeps them where it keeps the values of variables, `.orcxide/bot-tools.json` of the
  home, readable by the owner only. A bot can read its own home, so this keeps them off command lines, out of the
  agents' configuration and out of copies of the bot, not away from the bot itself.
- There is no process of orcxide that always runs, so the relay is one of the agent's own: a tool at a URL with headers
  is handed to the agent as the command `orcxide bot tools serve`, which carries what is said over the streamable HTTP
  transport with `curl`, the address and the headers on its input. Redirects are not followed. It does not open the
  stream on which a server can speak outside an answer, so what such a server says on its own is not heard.
- Headers come in by pasting in the window and by "Edit" of a tool; the command line, which a bot types too, refuses
  them. A header whose value is read from the environment (`$NAME`, `${NAME}`, `<token>`) is refused.
- When a tool is pointed at another scheme, host or port, the saved values are not sent there: they have to be typed
  again, and the question before saving names them.

## Bots: signing in to a tool (#332, #655)

- As Orca, orcxide is the OAuth client of a tool at a URL: it looks at the metadata the app publishes (RFC 9728, RFC
  8414 or OpenID), registers itself (RFC 7591), uses PKCE, a resource indicator and the check of `iss`, listens on a
  port of 127.0.0.1 for the browser, renews and revokes. The agent never holds a token: it is added by the bridge of
  `orcxide bot tools serve`.
- The sign-in is in the keyring (`secret-tool`), one entry per bot and tool; without a keyring there is no sign-in, as
  in Orca. `.orcxide/bot-tools.json` says only which tools sign in and how that stands.
- Orca also names itself by a metadata document on its site. orcxide has no site, so an app that does not let a client
  register cannot be signed in to; many large providers do not. Composio's connectors are not ported.
- An app on a public address may not send orcxide to a sign-in server on a private one. Redirects of the metadata and
  of the endpoints are not followed, where Orca follows five that it checks. Behind a proxy, only addresses that are
  plainly private are refused.
- A URL tool is asked whether it wants a sign-in when it is added without headers, and when "Check" is refused. Sign
  out, removing the tool, pointing it elsewhere and deleting the bot end the sign-in, each after a question.
  `orcxide bot remove` leaves it.
- `orcxide bot tools connect --name X` signs in from a terminal of this computer. Signing in from another computer, by
  pasting back the address, is not there.
- Tested against a stand-in app and a stand-in keyring only: no real provider has been signed in to.

## Bots: tools for more agents (#332, #655)

As Orca does for its terminals, the tools of a bot also reach Copilot (`--additional-mcp-config`), Amp
(`--mcp-config`), OpenCode 1 and 2 (`OPENCODE_CONFIG_CONTENT`) and Pi (an extension loaded with `--extension`), for one
run and without changing a file of theirs. The servers of the settings still reach Claude Code and Codex only. Settings
of a bot say when its agent gets none.

- Copilot and Amp are asked for `--help` at each start, and one that does not name the flag is started without the
  tools. Pi before 0.99 loads the extension and registers nothing.
- An entry the user has of the same name in `OPENCODE_CONFIG_CONTENT` stays; content that is not plain JSON is left
  alone and the run gets no tools.
- Not as Orca: the extension of Pi is not written into Pi's own folder, the words are on the command line and not in a
  file (no value is among them), and a skipped tool is not reported.
- Not verified with any of these agents: the tests look at what is started.

## Bots: sending results to the owner, a channel or a Linear issue (#655)

Orca posts through the apps it installs in Slack, Feishu, Telegram and Linear. orcxide has no apps of its own, so a
channel is the address of an incoming webhook that the owner gives: `orcxide bot channel add --bot X <name>` reads it
from standard input and keeps it in the keyring; the home of the bot holds the names only. `owner` is the channel that
is the owner. `--results-to owner`, `channel:<name>` or `linear:<issue>` (a comment, with the Linear key already set)
sends the last message of a run, with secrets redacted; what cannot be sent goes to the Home Chat with why. Only the
owner sets channels: a bot is refused. The automation's form and the webhook card choose among them.

A call of a webhook that waits to be typed into the Home Chat is cancelled when its key is stopped or its hook is
deleted, after the question says so.

- **Not as Orca:** no channel is found by its name in a workspace, a run in the Home Chat is not sent elsewhere, and
  channels are added from the command line only. `orcxide bot remove` leaves their addresses in the keyring.
- Verified with stand-ins of the channel and the keyring; no Slack, Discord or Linear was posted to.

## Bots: Gmail and Calendar events (#655)

`gmail.new_email` and `calendar.starting_soon` follow Orca's rules: `from=` (only mail whose sender Gmail's DMARC check
passed), `to=`, the subject (`contains=`), `label=`, and `minutes=` and the calendar (`in=`, the primary one by
default). The prompt gets the address of the mail or meeting only (D11).

The mail and meetings are those of the account that the bot uses (see "Google").

- **Not as Orca:** Gmail is asked for the last day's mail at each look (at most 25) rather than for its history.

## Google

As Orca, the Google of a computer is one: the OAuth client of the owner (a "Desktop app" client; orcxide has none of its
own), each account signed in with it, the default account, and the bots that may use them (`orcxide google …`). It
takes the place of the sign-in of each bot (`orcxide bot google`), which only read; such a sign-in is not moved over,
and its entry stays in the keyring.

- The client's secret and each account's tokens are in the keyring, and nowhere when there is none: Orca then writes an
  owner-only file. The files in `<data>/google/`, which only the owner reads, hold addresses, scopes and the list of
  bots. The files are locked while they change.
- Tokens go only to Google: nothing outside the program changes the addresses that are called.
- A bot is refused every change of the set-up (client, sign-in, disconnect, which bots). The terminal of a bot is told
  by `ORCXIDE_BOT`, else by its folder, as for the other commands of bots.
- **More than Orca asks** (as orcxide does elsewhere): `disconnect` needs `--force`, and so do a client that replaces
  another and an export over a file.
- **Settings › Bots** is Orca's page for the switches of bots, which moved there from General, and for Google: import
  the file of the team's app (or let it go on the card), pick services and connect (the address of a page that can't
  load is pasted in the field, with Enter), the accounts with what mends each, the default, adding a service, removal,
  "Use another account" and "Share setup". The rest of Orca's page (connectors, the list of bots, Composio) is not on
  it. It differs where the guided set-up is missing: there is no "Set up Google", and "Use another account" signs in
  through the app at once, without Orca's menu that also offers a new app. Adding a service opens in the page, not in
  a dialog, and the services have no product logos (they are Google's).
- **Not built:** Orca's guided set-up of the client in the Google Cloud Console (its cards and watchers), and sign-in
  from a paired phone (orcxide has no pairing).
- `gmail …`, `calendar …` and `contacts find` print what others wrote fenced as content, and are Orca's commands with
  Orca's guards: mail is saved as a draft and sent as its own step, a draft goes to Trash (never deleted), Spam and
  Trash are not moved to, a download never writes over a file, and a change of a meeting asks Google to refuse it when
  the meeting changed meanwhile. As elsewhere in orcxide, `gmail trash-draft` and `calendar delete` also need
  `--force`.
- `drive …`, `docs …` and `sheets …` are Orca's too, with its limits and, as in Orca, no confirmation for `drive share`
  or `sheets write`: nothing here deletes a file, a share names each address (all are checked before the first), an
  edit of a doc must find its exact text and is refused when the doc changed meanwhile, formulas are typed as text
  unless asked for, and an upsert refuses an ambiguous key before it writes. A PDF of Drive is read with `pdftotext`
  of poppler-utils. Markdown for `docs append` is read by the CommonMark parser that the program has, so rare edges
  differ from Orca's own reader. A file's text is fetched again for each page; Orca keeps it for a few minutes.
- **Not built:** the "asked by … via …" line that Orca adds to what a bot writes, or shares, for someone other than its owner
  (orcxide does not know who asked in a turn), and the rare named references of HTML in link addresses, which stay as
  written.
- Verified with a stand-in of Google and of the keyring only; no real account has been signed in to.

## `open --new-window`

As in Orca, `orcxide open --new-window <project|workspace>` (or `--project`, `--worktree`, `--bot`) starts the program
when needed and gives what is named a window of its own, or brings forward the window that already holds it. It asks
the open window over its socket, which has no answer back, so the command says that it asked, not which window it got.
`--host` takes only `local`: terminals of SSH hosts stay in the main window.

## `browser screenshot --annotate`, `--if-changed`, and `tab create --focus`, `--split`

Orca hands `--annotate` and `--if-changed` to `agent-browser`; here they are done over the DevTools protocol. The labels
are drawn on the page for the moment of the capture, with the numbers of `browser snapshot`. `--if-changed` keeps a
digest of the last capture it made of the page. As in Orca, a new tab opens behind the visible one unless `--focus`
or `--split` is given.

## Chat: one pane of a tab, several at once, and its menu (#638)

As in Orca, a tab in chat view has one chat, which covers one pane; the other panes of a split tab stay terminals
beside it, and each tab group shows its own tab, so several chats can be seen at once. The shortcut takes the whole tab
out of chat view; the button and the menu of another pane move the chat there; closing the pane of the chat ends the
chat view rather than moving it. Any pane can be a chat when an agent whose conversation can be read is in it, typed into its shell or
started from the list. A tab switched away from keeps its chat view, with what was typed.

A right click on the transcript opens Orca's menu: what was pressed (a picture, the selection, a link, a block of
code, a message), then the chat (find, back to the terminal, hand off, copy the context), then the pane (split,
equalize, expand, the ids, close). A selection that the press missed is dropped and not offered. "Copy Context" copies
the recent text of the terminal under the chat, as Orca's does.

A tab in chat view is one again after a restart, of the window or of the program: the layout that the daemon keeps
names the pane of the chat by its session, and the chat is opened once its agent is there, still running or resumed.
An agent that does not come back leaves the terminal. The menu opens on the transcript, the cards and the queue; the
fields keep their own menus.

- **Not as Orca:** "Rewind to here" is offered where orcxide can rewind (Claude Code). The rows have no icons. "Delete
  from Slack" needs Orca's service and is not there.

## The statuses of workspaces (#636)

- The statuses are Orca's, with their ids (`todo`, `in-progress`, `in-review`, `completed`), and are kept in
  `[[board.statuses]]` of the settings, so that the window and the command line see the same ones. Orca's rules make a
  written list sound. What was kept as `Todo`, `InProgress`, `InReview` or `Done` is still read.
- A workspace whose status is gone is shown under "In progress", or else under the first status.
- The board is as that of Orca: the card menu of the sidebar, a search over what a card says, a workspace that is
  asked for from a column, and columns of one width that is dragged at an edge. The cards have no arrows any more.
- The gear of the board adds, renames, recolors, reorders and removes statuses, and has Orca's switch that moves the
  Linear issue along. As in Orca, removing a status asks nothing: its workspaces go to the column beside it.

## Terminal handles and task IDs are links (#660)

As in Orca, `term_…` and `task_…` in the output are links: Ctrl+click, or "Switch terminal" and "Open task terminal" on
the card, leads to the terminal, and to the one a task was dispatched to last. A handle or ID that names no terminal of
this daemon does nothing.

- **Not as Orca:** pointing at one shows the underline and no tooltip, as for the other links. Orca says so when no
  terminal was dispatched for a task; here nothing happens, as for a handle whose terminal has closed.

## Status of agents on SSH hosts (#660)

Orca runs a server of its own on the host, which the hooks there call. orcxide has nothing that runs on a host of
another processor or system, so a hook writes what it was given into the terminal of the connection, as a title that is
not shown, and the window reads it as it reads a hook of this machine. The same holds for the hooks and plugins of every
agent that has them; the command they call on a host is a small `sh` script, written by each command that opens a
terminal there.

- The hooks are put into the files of the agents of the host as into those of this machine, by the same code: what it
  reads is copied here over `ssh`, changed, and what became different is written back, only while it is still what was
  read, with a `.bak` beside it. It is done when a terminal of the host is opened, again every 15 seconds while the
  host does not answer, and again when the setting changes. Turned off, they are taken out when a terminal is open.
  As Orca, which puts them in with each connection, it is also done again when a host is connected anew.
- **An agent that was installed later** gets its hooks at its next start, which waits for them, on this machine and on
  a host: only one that was not found the last time. Orca does this for agents of this machine
  (`managed-agent-hook-launch-reconcile.ts`); Codex is left to its own launch preparation there, and here on this
  machine, where the run is given its hooks. An agent started with `orcxide agent start` is given its hooks, or the
  plugin of OpenCode 1 and MiMo Code, at each start, since the command does not know what the window found; a start of
  one of those two from the list names the plugin when the terminals were not told of it at the window's start.
- Claude Code and Codex started from the list are also given hooks for the run, so they report before anything is
  installed. A Codex typed into a shell reports once its hooks are installed, which also trusts them.
- Anything that prints to the terminal of a host can write such a title. It is taken from terminals of hosts only; the
  path of a conversation in it is fetched from the host and never read here.
- What is longer than a title can take (48 kB) keeps only what names the conversation and the tool.
- The cards of a question and of a permission request are shown for agents of hosts too.

## What a repository on an SSH host asks of its worktrees (#660)

As Orca does for a repository on its host, and as orcxide does for one on this machine:

- The dialog of a new workspace offers the branches of the host for "Start from", the base that is used when it is
  left empty, whether to run the setup script (on, Orca's default policy), and sparse checkout presets.
- `orca.yaml` and `.worktreeinclude` are read over `ssh` and understood on this machine. A script of the host links
  the shared directories and copies the other entries: only what git ignores, nothing over what is there, and nothing
  outside of the worktree.
- Nothing of `orca.yaml` runs before the user accepted exactly those commands for that repository on that host. What
  was accepted is in `host-trust.json`, and the presets in `host-sparse-presets.json`, beside the settings. The presets
  are not in `[[remotes]]`, where changing one would count as changing the project.
- The setup script and the default tabs are terminals of the host. The archive script runs over `ssh` before the
  worktree goes; when it fails the worktree stays, and can then be removed without it. That is what orcxide does on this machine; Orca
  says so and deletes anyway.
- A repository on a host has no settings of its own yet, so there are no scripts, base branch or setup policy of the
  user for it, only those of `orca.yaml`. There are no settings pages for its presets: they are managed in the dialog.

## The chat of terminal agents other than Claude Code and Codex (#657)

As in Orca, the chat view also shows Grok, Muse, OMP, OpenCode (both releases), ZCode and OpenClaude: their
transcripts or databases are read, with the reasoning, the calls of tools and what came of them. Messages are typed
into the terminal as with Claude Code; stopping OpenCode sends Escape twice, as Orca does. As Orca, their chats are
only of this computer: on an SSH host only Claude Code and Codex are shown. Their questions and permission requests
are answered in the terminal: Orca draws cards for some of them; not built.

## Agents that are driven over the Agent Client Protocol (#657)

Orca shows the other agents of its chat interface through structured sessions over the Agent Client Protocol (ACP). As
there, a new agent opens as such a chat when new agents open in the chat interface; in the terminal interface it keeps
its own program. Claude Code and Codex are driven over their own protocols (below).

- The client is `orcxide acp AGENT -- COMMAND…`, run in the tab's terminal in the daemon. So the conversation lives on
  when the window closes, and the chat view, the queue, stopping (Escape), the approval card (keys 1, 2 and Escape),
  notifications and restoring use what terminal agents already have. Orca renders its structured sessions in a view of
  their own and has no terminal behind them.
- The protocol keeps no file, so orcxide records each conversation in
  `$XDG_STATE_HOME/orcxide/chats/AGENT/ID.jsonl`, and a conversation with such a record is resumed as a chat.
- How each agent is started and signed in is ported from Orca's launch specs. Full access answers each permission
  request with "allow once", and adds the flag of Grok and Antigravity that stops them asking.
- The hooks of an agent report nothing inside such a chat; the client reports the states.
- Not built: questions and forms the agent asks (elicitation), sub-agents, images in replies, the MCP servers of the
  workspace, the arguments the user sets for an agent in a chat, Antigravity's separate homes and sign-in choice,
  per-agent extensions of the protocol, installing an agent from the chat, and Pi, which Orca drives over a protocol of
  Pi's own. Bot chats and chats on SSH hosts keep the agent's own program.

## The mark of new messages in a chat (#649)

As in Orca, on by default: the first reply that came, or kept growing, while the chat was not in front (another window
or another tab) is marked "New", a reader who was at the latest message is brought to the mark, and writing in the
field takes it away. Orca places the mark by the positions of its journal; here it is by the message that was read
last, so it is not drawn when that message is no longer among those shown.

## What is meant for an agent is typed only where the agent reads

A chat is a bridge over a terminal, and the shell that is left when an agent ends, or never started, runs what is typed
there as a command. So everything that is written for an agent is written only while the agent is what reads the
terminal: messages, queued messages, attachments, slash commands, the switches of model, effort and permission mode,
Stop, the answers to questions and permission requests, "Continue" after a usage limit, what bots, the browser, the
review notes and orchestration say, and `orcxide agent send`. It is checked before every write, so that an agent that
ends between the paste and the Enter gets no Enter.

- The agent reads when the job in front of the terminal holds its program (recognised as Orca recognises agents, or the
  command that the user set for it, or our client of the Agent Client Protocol; for a terminal of an SSH host, `ssh`)
  and pastes are marked, which the program asks for once its prompt is up. A shell that waits for commands and leads the
  job in front is never taken for the agent, whatever it left running beside itself. The words
  that a shell was given to run (`sh -c …`) do not count: our wrapper names the agent in them, and is still in front
  just after the agent has ended.
- Where it cannot be told, nothing is written. Orca's renderer is more lenient: it holds back the Enter only when the
  foreground is proven to be a shell, while its `terminal send` guard wants a recognised agent, as we do everywhere.
  So an agent whose process has a name that is not known, started by a command of the user that runs another program,
  is refused; and on a platform where the processes of a terminal cannot be listed, chats send nothing.
- What was written stays: in the field with Orca's "Message not sent", in the queue (which is then paused) when it had
  left the field, or on the card of the question. Commands refuse with "Terminal term_N is not running a recognized
  agent. Nothing was sent." and keep mail and what bots are owed for later.
- `orcxide terminal send`, the pane's own keys, pastes, drops and dictation, and the quick commands for the shell write
  to whatever is there, as before.
- What remains: what the agent had not yet read when it died stays in the input of the terminal, and the next program
  reads it. Nothing tells which process of the job reads, so a program that the agent starts in its own job to ask
  something (an editor) is typed into as the agent would be.

## Automations: the list as Orca's (#643)

As in Orca, a schedule that comes at most every 15 minutes starts up to 3 minutes after its time, a delay that is the
same each time for one automation, so that hourly and daily runs do not all start at :00. A wait is not delayed. A run
is missed when it is later than its grace and 2 minutes more, the delay not counted.

The page has Orca's two tabs, "Automations" and "Runs", one reload button and "New Automation". The list has Orca's
"Filters" menu (status, last run, agent, with a search among the agents) with a chip for each that narrows it, and its
columns: name with the schedule in words, project, next run, last run. A missed run counts as skipped there, not as
failed, as in Orca. The agent is named after the schedule, where Orca shows its logo, which orcxide does not carry. A
press on a row opens its runs; Orca's page of one automation, with its prompt and health, is not built.

## The browser of an SSH workspace (#660)

As in Orca, the pages of a workspace on an SSH host go through that host: their traffic, their names and `localhost`
are those of the host. "SSH workspaces" (`browser.ssh_workspaces`, `"host"` by default, or `"device"`) and the hosts of
`browser.ssh_workspaces_from_this_device` ("Browse locally") choose this computer instead. A terminal of an SSH host is
what makes a workspace one of an SSH host.

- **A Chromium of its own for each host and browser profile**, with its own directory under `browser/ssh.hosts/`, so
  that sign-ins last and stay apart, as with Orca's partitions. A browser context of the protocol
  (`Target.createBrowserContext` with `proxyServer`) would keep nothing: it is off the record.
- **The proxy is our own SOCKS5 server, in the process that owns the browser**, on a port of the loopback that it holds
  for as long as the browser lives. Each connection is an `ssh -W` over the shared connection. `ssh -D` was not used:
  the port would be chosen before `ssh` listens on it, anyone could take it in between, and it cannot be seen who did.
  Only connections of the same user are answered.
- **Nothing falls back to this computer.** All of the browser is sent to the proxy (`<-loopback>` too), WebRTC has no UDP
  past the proxy and QUIC is off. Names are not looked up here: that is what Chromium does behind a SOCKS proxy, seen
  with Chrome 159 for pages, prefetch, preconnect, sockets and STUN servers. The proxy dials nothing here: with the host or
  `ssh` gone, a page fails. The one exception is the browser's own protocol port, which its developer tools need.
- **The route is proven before a page is loaded**, by loading what only the proxy answers, so that a proxy set by a
  policy of the system does not go unseen. A browser that runs without its proxy is closed and started again. A routed
  directory is never started without a route. What is left open: should the process that owns a browser be killed by
  force, the browser lives on, with a port that another program could take, until orcxide closes it at its next use.
- **The host is checked first**, as Orca's probe to a port that is refused: its own `ssh` server is asked for through
  it (`ssh -W` to the address of `SSH_CONNECTION`). A refusal is "The SSH server blocks browser traffic", with "Try
  anyway"; a host that is not reached is "SSH connection unavailable".
- **A host that refuses to forward** carries the traffic itself, as with Orca's relay: `orcxide-relay tunnel` runs
  there over one `ssh`, dials what the pages ask for as the user of that `ssh` and listens on nothing. Each connection
  has a window in each direction, so that one that is not read holds back no other. Orca's runs on the Node of the
  host; ours runs where a relay was built for the system of the host, and elsewhere the refusal is said. It is only
  used after the host refused, and is remembered for the run of the window. The check asks for the host's own `ssh`
  port, so a server that forwards to some places only is not noticed, where Orca's asks for an address that is not the
  loopback's.
- **Differences from Orca.** Agents on a
  host cannot drive the browser yet, so nothing says that their control is paused. Cookies cannot be imported into
  the browser of a host. "Open in Browser" on a forwarded port opens the port of the host in a routed browser (Orca
  opens the local port there, which in such a browser is another one). The two choices of the setting have no
  tooltips. The `orcxide browser` command line speaks to the browser of this computer only.

## The editor of files: large files

- As in Orca, a text of up to 50 MiB is opened and edited, a notebook of up to 128 MiB, and Markdown is previewed up
  to 8 MiB. What is larger says so.
- A text above 2 MiB is edited plain: no colors, language server, suggested words, minimap, framed letters, wrapped
  lines or blame, each of which reads all of the text at every change or frame. Orca's editor (Monaco) colors such files up to 20 MB, a line as it is shown,
  which the editor component cannot.
- Nothing done at each change or frame may read or copy all of the text, or typing takes seconds. Whether the text
  differs from the file is found once for each text and kept, and texts are told apart by whether their ropes are the
  same one. A large text is searched for conflicts and its draft written aside, so those come a moment after what was
  typed.

## The editor of files: the table of CSV and TSV

- The table is Orca's: cells are typed in, rows and columns are inserted, moved and deleted, sorting and filtering are
  only looked at, and a file of 1 MiB or more is read-only. The text of the editor of the file is what the table
  changes, so saving, auto save, the mark of unsaved changes, drafts and conflicts are those of any file.
- Unlike Orca, deleting rows or columns, clearing cells and pasting over values ask first and name what is lost. They
  can also be undone.
- Sorting compares text by its letters and numbers in order, not by the collation of the language as Orca's
  `Intl.Collator` does: there is none without a large dependency.

## The editor of files: front matter

- As in Orca, the preview of Markdown shows the `---` or `+++` block at the head of a file in a box, which a button
  beside "Table of Contents" hides (Orca has it in its "More actions" menu). The choice is for the open tab.

## The editor of files: the application of the system

- A file that cannot be shown, and a document of which only the first pages are shown, have Orca's "Open with default
  app" button. It runs `xdg-open`, whose exit says whether an application took the file, which GPUI's
  `open_with_system` does not; another platform needs its own.

## The editor of files: a picture shown large

- A press on a picture of the preview of Markdown, or on a diagram of a Mermaid file, shows it over the tab, as
  Orca's pan and zoom dialog does: zoom in and out, fit, drag to move, copy as PNG, close, Escape.
- It is drawn over the tab of the file, not over the window as Orca's modal is, with the bar of pictures that the
  editor already has.
- A picture that is a link is followed, not enlarged. A picture from the network is shown, but cannot be copied: its
  bytes are not ours.
- A diagram inside Markdown is enlarged the same way.

## The explorer: finding by name from the keyboard

- As in Orca: Ctrl+F opens the name filter of the explorer and selects what is in it, and a character typed in the
  tree opens it with that character (`/` opens it empty).
- The keys are those of the list and of the field, as its other keys are: they are not among the shortcuts that can
  be changed, and elsewhere in the right panel Ctrl+F does not reach the explorer.

## The preview of Markdown: a carousel of pictures

- A `carousel` block whose slides, parted by `<!-- slide -->` lines, are each one picture from the web or a file is
  shown one slide at a time, as in Orca; any other stays a block of code.
- A slide is read with the Markdown parser rather than with Orca's own, so a picture written in a way that the two
  read differently may differ. The button that expands is always shown, not only under the pointer.
- The exported HTML and PDF keep such a block as code. Orca draws the carousel there too: that is not built.

## The editor of files: format on save

- A save by autosave runs the formatter as an asked for save does, as Orca's "Format on save" does.
- The formatter works on a copy of what was saved, in a folder `.orcxide-format-*` beside the file that is removed
  when it is done. What it made is written only when the editor and the file still hold what was saved, so neither
  what was typed meanwhile nor what something else wrote is lost. A formatter that picks its settings by the exact
  path of a file, not by its folder and name, sees another path than the file's.

## The editor of files: naming an untitled file

- A file of "New Markdown" asks for a name and a folder of the workspace when it is saved, as in Orca; autosave
  keeps writing it under `untitled.md` until then. Nothing that has the chosen name is written over.
- As in Orca, that a file is still untitled is kept over a restart, and renaming it ends that. An untitled file that
  is still empty on disk when its tab is closed (or its changes are given up) is deleted without a question, as Orca
  deletes it: there is nothing in it. One that was made with something in it (a template, a plugin's content) stays.
  Orca keeps it with the session, and removes such a file when it is closed untouched: neither is built.

## Cookies of another browser for an agent

As in Orca, `browser cookie sources` lists the browsers to import from, and `browser cookie import` (with up to ten
`--domain`) and `browser cookie refresh` ask the person: "An agent wants your {site} sign-in", with "Don't allow". The
command only asks. It leaves a request in the data directory, and the window reads the other browser and writes the
cookies after a yes, so that a command cannot answer its own question; it waits five minutes. Differences from Orca:
there is no `--page`, the profile of the in-app browser is named with `--profile` or is the one in use; and the question
is over the window, not over the page.

## Importing from a browser that is not listed, and after an import

As in Orca, "Import browsing data" takes the folder of a profile, or of several, of a browser it does not list, and
brings over its history: the keys of its cookies and passwords are not known. Once an import is done, each category that
failed has its own "Try again", and "Import more" goes back to choose. The folder is typed or pasted (a full path, `~/` for the home) or chosen with
the dialog of the desktop, and each profile found says how many pages of history it would bring, as Orca. Differences
from Orca: "Another browser" opens in the dialog rather than as a page of its own; a paste is told by more than one
letter arriving at once; the address to copy a path from is copied by clicking it; and extensions are not imported.

## Exported files in the import dialog

As in Orca, the dialog takes a CSV of passwords (up to 1 MB) or a JSON file of cookies (up to 32 MB). It is looked at
when it is chosen, the dialog says how much it holds and that whoever opens it can read it, and it is read again for
the import: a file that has changed since is not read. Beside a browser that can't be read for one of the two, the file
adds to it; otherwise the file is the source. The desktop's dialog has no filter of endings, so a file of another kind
is turned down after it is chosen. This takes the place of "Cookie file…".

## "Refresh" of a browser profile and the import hint

- "Refresh" brings the recorded sites of a profile up to date from the same profile of the same browser, as Orca.
  The record is `orcxide-import.json` in the profile: the source, the sites, and each cookie by name, domain, path,
  expiry and the first 16 characters of the SHA-256 of its value. It is what says whether a site changed here since,
  which is kept until "Refresh these too". Clearing the cookies or removing the profile forgets it.
- Orca says what came of it in a toast. Here it is a line with its buttons under the profiles of the settings and above
  the page, until it is closed.
- An import from a cookie file records nothing: there is no browser to refresh it from.
- "Import browser data" with "Hide Hint" is shown on an empty tab, where Orca shows it on its new tab page.

## Passwords of the browser

- As Orca: a vault for each profile of the browser, the same matching of origins, the same table of what to save, the
  CSV import and the settings. The vault is `browser-passwords/<profile>.json` of the data directory, mode 0600.
- Orca seals with the storage of Electron. Here each value is AES-256-GCM, bound to its kind, entry and origin, with a
  key of 32 random bytes that is in the keyring of the desktop, through `secret-tool`, which gets it on its input.
  Without a keyring that answers, passwords are off and the settings say so. A key is made only while there is no
  vault at all, so that a keyring that lost it is not given another one that opens nothing; a vault that cannot be read
  or opened is never written over.
- Only the window reads a vault. Nothing of `orcxide browser`, the daemon or an agent does.
- Removing a profile deletes its vault, and the question before it says so.
- Linux has no Touch ID: "Ask for Touch ID before filling" is shown off with Orca's reason, and passwords show and
  fill without a check, as Orca on Linux.
- Orca says what came of an action in a toast; here it is a line of the section.
- The half that runs in the page is Orca's preload, with its types taken off, in `browser/passwords/detector.js`. It is
  put into an isolated world with a binding that only that world has, so that the page's scripts reach neither. The
  origin of a report is asked of that world, never read from what was reported, and a fill is sent to the document that
  asked (`uniqueContextId`), so that a page that was left in the meantime cannot get it.
- Each tab that is looked at has a connection of its own for this, as for dialogs; none where the browser goes through
  an SSH host, as Orca. A tab that only an agent opened and nobody looked at is not watched.
- The list under a field and the offer to save are drawn by the window. A press on the list counts from 500 ms after it
  is shown; Down goes into it, as in Orca.
- What a page shows of a filled field can be read by a script that runs in the page, so also by
  `orcxide browser eval`, as in Orca. The snapshot leaves the values of password fields out.
- `browser snapshot` takes Orca's `--interactive`, `--depth`, `--selector`, `--urls`, `--delta` and `--full`.
  **Not as Orca:** what is listed is still this list of controls and text, not the accessibility tree, so `--compact` has
  nothing to leave out, and `--delta` compares lines (a control whose number moved counts as changed).
- `browser capture start|stop`, `console`, `network` and `intercept enable|disable|list` need a connection that stays:
  `orcxide browser-hold`, a process of its own for each tab, which the command starts, tells through files of the
  profile (readable by the user only) and which ends when nothing is held or the tab is gone. It listens on no port.
  1000 entries of each kind are kept; `Authorization` and `Cookie` of a paused request are not written down. As in Orca
  there is no command to let one paused request go: `intercept disable` lets all go. **Not as Orca:** the console is
  heard only between `capture start` and `stop`.
- `browser viewport`, `geolocation` and `set device|offline|headers|credentials|media` hold through the same process.
  The headers and the password are kept in the keyring while it runs, not in its files. `set device` takes the names of
  the "Viewport Size" of orcxide. `browser download` refuses to write over a file without `--force`.
  `clipboard read|write` are asked once. A dialog can only be answered by a connection that was there when it opened
  (tried with Chrome: one that comes later is told there is none), so `dialog accept|dismiss` work while the process of
  the tab holds something, such as a capture. **Not as Orca:** not otherwise. Not verified against the window: its own resizes
  leave a tab whose viewport is held as it is.
- The saved passwords of a Chromium browser are read from copies of `Login Data` and `Login Data For Account`, decrypted
  with the key that its cookies use (`v10`, `v11`, `v12`), and go straight into the vault; `v20` values and others
  that cannot be opened are counted. On Linux a key that the keyring does not give shows as such a count, not as an
  error of its own. The import dialog has "Saved passwords" on by default, as Orca, for Chromium browsers only.

## Memory Saver of the browser

As Orca: a tab that was out of view for the hours of the setting (4, from 1 to 168; on by default) is unloaded, with
memory critically low (400 MiB available) the one that was out of view longest after 10 minutes. It is loaded again
when it is shown or an agent speaks to it.

- Orca destroys the web view and restores its history. The DevTools protocol cannot give a history back, so here the
  process of the page is ended instead (`chrome://kill`, which writes no crash report; `Page.crash` does), and
  `Page.reload` brings it back. The tab keeps its id, history and place. The browser is started with
  `--process-per-tab`, so that the process draws no other tab; tabs that a page opened share it with their opener, and
  are unloaded together or not at all. What the browser lists for such a tab is kept in `orcxide-unloaded.json`.
- Not unloaded, as Orca: something was typed (in any frame), the document came of a POST, sound plays or did in the
  last minute, camera or microphone or notifications are allowed, picture-in-picture, a PDF, anything that is not
  `http`, `https` or `data`, a title that changed out of view, developer tools on it, a tab an agent used in the last
  30 minutes, one come back to more than 15 times, and one that does not answer.
- What differs: a POST that was sent before the window watched the tab is told by the history, which says only that a
  form was submitted, so any such page stays. Allowed camera, microphone and notifications are those of the site, not
  of the document.
- The window keeps the time; a browser that only `orcxide browser` started is looked after while a window runs.

## Profile of a tab of the browser

As Orca: the "Profile" submenu of the menu of the toolbar chooses the profile of the tab that is shown, or makes one;
the profile of the settings is that of new tabs. A switch is asked first, as it loads the page again.

- Each profile is a user data directory, so each has a browser of its own. The window keeps the tabs of each and shows
  those of a workspace in one row; a switch opens the page in the other browser and closes the old tab, so the tab has
  another id afterwards and no history, as the new web view of Orca has none.
- Which profile the tab is of that a workspace shows is in `orcxide-fronts.json` beside the profiles.
  `orcxide browser` speaks to that browser, or to the one that has the tab of `--page`; `tab list` lists the tabs of the
  workspace in every profile whose browser runs, with `profileId`; `tab create` uses the profile of the settings.
- The saved layout names the profile of each page. The pages of all profiles are opened again on the first turn to the
  browser.
- What differs: the submenu says "Profile" without the name of the chosen one beside it, which is marked in the list.
- `browser tab profile list|create|delete|set-default|set|show|use-default|clone` and `tab create --profile` are those
  of Orca. `set` and `use-default` open the page anew, so the tab gets another id and loses its history, and are
  refused without `--force`, as is `delete`, which takes the passwords of the profile with it. `tab create --headless`
  changes nothing, as in Orca where there is a window on the desktop.

## Slow tests

Tests that look as if they hang have been tests that are slow in an unoptimized build. Two causes were found:

- Pictures are decoded and drawn by crates that are many times slower without optimization. A frame of the page of
  mascots took over ten seconds. Those crates are optimized in the `dev` profile; our own are not.
- Advancing the clock of a test runs everything that the window does now and then, each time drawing it. A test waits
  in steps of the shortest wait up to the longest, and stops when what it waits for is there, rather than advancing
  by the longest at once.

## A finished worker's countdown is seen (ported from Orca)

- A temporary worker's pane says "Closes 2 min after finishing", then "Finished · closes in m:ss" with "Keep open";
  its tab's menu has "Allow Auto-Close" once the user kept it. The countdown waits while the agent is in a turn and
  starts anew at the next rest.
- A worker that the user kept open in the window is not stopped or released by the coordinator, as in Orca.
  `--keep-open` and `worker-keep-open` are the coordinator's own and refuse nothing.
- **Not as Orca:** the agent's turns are looked at every 2 seconds, not heard of as they happen, so a shorter turn
  does not restart the countdown. A worker is still only closed once its agent says it is done, so one that says
  nothing stays at 0:00.

## Settings > Orchestration: the skill and how to use it (ported from Orca)

- Under its settings stand the orchestration skill with "Install" and "Copy install command", which installed agents
  find it ("Agent coverage"), and Orca's five examples, whose prompts are copied.
- **Not as Orca:** the coverage is read each time the section is drawn, so there is no "Re-check". An agent needs
  attention only where the skill's file is there and cannot be read.

## Flags of `orchestration send` and `reply` (ported from Orca)

- `send --interrupt` presses Escape in the terminal of a worker whose agent is in a turn (twice for OpenCode), then
  types the notice of its mail; the receipt says which happened. A permission prompt is left alone, as Escape would
  deny it. `send --delivery immediate` refuses a busy or settled worker. `reply --run` answers as that Run.
- As in Orca, `send --to bot:<name>` takes `--chat <id|new>` or `--item <n>`; `--file` goes with `--item` and copies
  the files into the home of the bot, and the message names the copies. A bot's `--type status` is recorded on an item
  and wakes no one, with Orca's choice of item (the one named, else the chat's one open item).
- **Not as Orca:** the window types mail to a chat, so without a window it waits; a chat that was closed and is not
  found any more leaves its mail to the Home Chat. A bot has no `reply --id` for bot mail (it answers with `send`), so
  a status is not refused while the other bot waits, and the item linking a worker or the request that woke a turn is
  not looked at.
- As in Orca, a `status`, `dispatch` or `handoff` to `dispatch:<id>` of a finished worker becomes its next task:
  `follow_up` in its terminal while its agent runs, `reopened` in its saved conversation (orcxide opens a new terminal
  with the agent's resume arguments), else `started_fresh` with what was done before. `--item` gives that work to an
  item. **Not as Orca:** `--for` is not built, and a leftover shell of a finished agent is not closed first.
- `worker-retain` was there already, as the other name of `worker-keep-open`.
- Not built: `--on-client` (there are no paired computers).

## Workers follow how agents open (ported from Orca)

- Where "Open agents as" is Chat, a worker that is opened from its row shows as a chat, and `worker-start` starts an
  agent that is driven over the Agent Client Protocol in its chat. The tab of a worker now follows its status, as that
  of any agent.
- **Not as Orca:** a worker given `--model` or `--effort` starts in the agent's own interface. A worker that was
  started before this has no status file kept, and opens as a terminal.

## Mail between agents in a chat (ported from Orca)

- A worker's brief, the notice of mail that orcxide types and a message to a bot each show in a chat as one row that
  opens: "Task from", "Update from" (a worker), "Message from". The row of a notice holds the messages that were
  there when it was typed.
- Mail that the agent has not been told of waits under the chat with Steer and Delete. **Not as Orca:** Delete asks
  first, as anything that loses something does here; there is no Edit.
- A worker that the chat started, the next task of one that finished and a job handed to a bot show as "Started",
  "Follow-up" and "Handed off" rows that open. **Not as Orca:** a row is read from the command and what it answered,
  of the tool calls of Claude Code and Codex; it has no avatar and no badge.
- **Not built:** the sender's name in "Task from".

## Notifications as Orca delivers them (ported from Orca)

- A turn that did not finish is not told as finished: the title says "failed" for one that the agent ended with an
  error (`StopFailure`) and "stopped" for one the user stopped, as Orca's titles do. How a turn ended is kept beside
  the status of the terminal, so that the status itself, and what the list and the tray do with it, stay as they were.
  Orca also reads Droid's transcript for this, which is not ported.
- The body of a failed turn is what the agent said of the error. Where a usage limit ended the turn, it says so in the
  words of Orca's chats, with when the limit resets. Orca also names the limit ("weekly", "session"), which the record
  of the session does not tell here.
- As Orca: with "suppress when focused", nothing is said of the whole workspace that is shown in the focused window,
  also of its other tabs; what comes within 5 seconds of a notification of the same workspace is left out, except
  that a tab that waits for input yields only to its own; and a bell marks the icon of the tray too, whatever the
  switches say. Orca keeps the panes of a split apart in this; a tab is one here, as its status is.
- As Orca, a notification is closed once its tab is looked at, read, answered (the agent works again) or closed. The
  number comes from `notify-send --print-id`, and `gdbus` closes it (`org.freedesktop.Notifications`). A
  `notify-send` that knows no `--print-id` shows the notification all the same, which then stays.
- The sound and its volume are set as in Orca: a file of one's own is picked in a file dialog and kept while another
  sound is chosen, a chosen sound is played, and the volume is a slider in steps of 5 for the sounds that orcxide
  plays. The file dialog of GPUI takes no filter, so it does not narrow to audio files as Orca's does.
- Ctrl+Q quits, as Exit does in Orca's menu: it asks what a close of the window asks (files that are not saved), also
  where the close would only hide the window to the tray, and the Quit of the tray does the same. Terminals go on in
  the daemon; without one they end with the program, as they do when the window is closed.
- The application menu of Orca (File, Edit, View, Window, Help) opens from a button at the top of the rail, in one
  place whether orcxide or the compositor draws the title bar. Its File menu has Quit Completely, which stops every
  terminal session before quitting and keeps their tabs from coming back, as does the tray. Its View menu has Toggle
  Developer Tools while the browser is shown, for the page in front; orcxide draws its window itself, which has no
  developer tools of its own. Not in it: reload, the button of Orca Mobile and Report Crash.

## Shortcuts that could not be assigned (ported from Orca)

- Find and replace in the editor, find in a chat, back, previous and next of a bot item, and Toggle Child Workspaces
  are actions of the shortcuts, with Orca's titles and keys; Toggle Child Workspaces has no key until one is chosen.
- A bot item here unfolds under its row, not in a pane of its own: back folds it, previous and next open the item
  around it in the list, and it has the same arrows and place in the list. Its keys act while the focus is within it.
- Toggle Child Workspaces acts on the shown workspace's own children, or else on those it is one of. Orca takes the
  workspace under the pointer first; that is not done.
- In the editor the component of GPUI searches on Ctrl+F and Ctrl+H itself, so these are taken off it when the action
  has other keys.

## The list to jump with takes the keys and the tasks as Orca's does (ported from Orca)

- Ctrl+N and Ctrl+J go down, Ctrl+P and Ctrl+K up, Home and End to the ends. While the list is open, these are its own.
- The row that creates a worktree opens the dialog of a new workspace with what was typed in it, and so does a
  pasted address, with the item linked. Nothing is created before the dialog is confirmed.
- A task that was found shows the workspace that has it, else its page among the tasks. Ctrl+Enter opens the dialog
  of a new workspace for it instead. A GitLab item takes the page that orcxide has for it.

## A modifier pressed twice as a shortcut (ported from Orca)

- A key of the configuration may be `doubletap-shift`, `doubletap-ctrl`, `doubletap-alt` or `doubletap-super`, which
  Settings > Shortcuts records as Orca does: two presses of the modifier alone, the second within 300 ms of letting go.
- GPUI tells which modifiers are held rather than which key went up or down, so a tap is one modifier that comes while
  none is held and goes again, with no other key between. The left and right keys count as one, as in Orca.
- A row of numbered keys cannot be given to it. The first of its actions that the focused place has is done.

## Korean particles (ported from Orca)

- A particle that the translations write in both forms after a text that is put in takes the form that fits it, when
  the text ends in Hangul; otherwise both stay, as in Orca.

## Plural forms (ported from Orca)

- A counted text has the plural forms of Orca's translations beside it, as `text#one`, `text#few` and `text#many`,
  chosen by the rules of CLDR for the first number that is put in. So Russian takes its three forms, French and
  Portuguese the singular for none, and English says "1 automation" where only the plural was written.
- Orca's forms are taken only for the texts that orcxide has as Orca writes them; the others stay as they were.

## German and Turkish texts of the components

- `gpui-component` has no German and no Turkish, and its texts are compiled into it. `vendor/rust-i18n-support` is
  the 4.2.4 release of the crate that reads them while it is built, with one change: for `gpui-component` it adds
  `gpui-component/de-tr.yml`. The alternative was a copy of the whole component library.
- A release of `gpui-component` with new texts needs them added there; until then they show in English.

## Dates as the language writes them

- Where Orca formats a date or a time with `Intl`, `dates.rs` writes it by the same patterns and names of CLDR for the
  ten languages, so that no library of locale data is needed. Its test holds what `Intl` of Node prints.
- The language is the only setting: a region that writes dates otherwise (such as British English) is not told apart,
  as Orca formats by the language of the interface too. The zone of a whole date is the abbreviation of the machine.

## The editor of files: audio and video

- As in Orca, `.mp3`, `.wav`, `.m4a`, `.aac`, `.ogg`, `.oga`, `.flac`, `.opus`, `.mp4`, `.m4v`, `.mov` and `.webm` are
  played in the tab, and notes are put on moments of a video and sent to an agent.
- GStreamer plays them (`playbin`, pictures through an `appsink` that the window draws), a new dependency of the build
  and of what is installed. It is in a crate of its own, `orcxide-media`, whose Linux part it is; other platforms have
  no player yet. Which codecs play depends on the plugins that are installed, as Orca's depends on Chromium's.
- The player has what Chromium's has in Orca: play, the position, mute and volume, speed. Space and the arrows work on
  the tab. It has no full screen or picture-in-picture. Position and speed are those of the tab; the volume is that
  of every tab until the window closes. A player that is no longer seen pauses.
- Notes: pins and boxes on up to 8 frames, up to 2000 characters each, undo and redo, a list, and the same words to the
  agent as Orca's ("Notes on …", each frame with its time). They stay with the tab until an agent takes them; closing
  the tab asks first, which Orca does not, and so does closing the window; what deletes the file or removes its
  workspace or project names them, and a tab with notes is not moved to another window. A video that changed on disk is
  opened again with its notes. They are not kept over a restart, as in Orca.
- Differences from Orca: the window of the notes is always adding, without its "Done" and C key, and does not show a
  note's words on pointing at its number. "Save & send notes" lists the agents that run in the workspace; starting a
  new one from it is not built. An agent that asks a question is not sent to, as with the notes on a diff.
- A video that is not played (`.mkv`, `.avi`) keeps its stills by `ffmpeg`.

## Updates of the agents' command line tools (ported from Orca)

- As in Orca: an hourly look for newer releases of the tools of the enabled agents, "N CLI updates" in the status bar
  with a list, a card that offers a release once and at most daily, the failure with its output and "Try again", and
  the setting "Agent CLI updates" (Off, Update reminder, Auto-update). Releases are asked of where each maker publishes
  them (npm, GitHub, Homebrew, Claude's downloads, the ACP registry, Antigravity's manifest), with `curl`.
- Without a choice the mode is Auto-update after a quiet first day of reminders, announced by "Get the latest models
  sooner" until it is answered. Every profile gets that first day, as orcxide cannot tell a new user from one who
  updated it. The setting shows "Auto-update" during the day too.
- Auto-update runs only for the native install of Claude Code and the installer's layout of OpenCode 2, with Orca's
  conditions (nothing that turns updates off, no `minimumVersion`, no managed settings), and not while an agent of the
  kind is open in the window. Orca also updates Codex so, but only on macOS. An agent running outside the window is not
  seen.
- Not ported: the models that a release would bring and channel lag, the reading of npm's logs and of the Node range of
  a release, system packages and Nix (an install the account cannot write says where it is), the unified Cursor/Grok
  feed, and the toasts of a run (the list and the status bar show it). mise and Volta installs are told by their paths
  and offered `mise upgrade` / `volta install`. Updates of CLIs on SSH hosts are not offered.

## Settings of bots (ported from Orca)

- "Queue follow-ups while a bot works" is off, as in Orca: what is written to a bot's chat while it works is typed at
  once and read at its next step. The chats of other agents keep their own setting of the chat.
- "Ask before switching a bot's agent" is on; the question has "Don't ask again".
- "Ask before removing access" belongs to sharing, which needs Orca's accounts; not built.

## Copying a prompt of a past session

- The menu of a session has "Copy first prompt" and "Copy recent prompt". Orca offers one of the two in the card of a
  session's details; orcxide has no such card. The prompt is read from the conversation when it is asked for.

## A base that could not be fetched (ported from Orca)

A new worktree fetches its `origin/` base as before, and now says what came of it, as Orca does. A fetch that fails
while the remote-tracking ref is there starts from that ref, and a card says so with "Try again", which fetches and
fast-forwards a clean workspace that has no commits of its own. Without the ref, a local branch of the name stands in
and "Workspace created from a local base" says so; without one either, nothing is made. The command line prints the
same as a warning. `branch.<name>.base` records what a branch was made from, as Orca records it. Different from Orca:
the fetch has no time limit (so there is no "timed out" card), only `origin` is fetched from, a host's workspace has
no "Try again", and the repositories of a task folder say nothing.

## A terminal service that needs a restart (ported from Orca)

"Restart daemon" (the table of *Manage sessions*, the Resource Manager, the bars of the sidebar) asks first, names
every terminal that ends with it and what runs in it, and then does what `orcxide daemon restart` does while the window
stays: it stops the daemon, starts one and brings the tabs back as a window that is opened does, agents in their
conversations. The window stops hearing its terminals before that, so that their end does not close their tabs.

- The daemon is stopped in the version it speaks (hello, list and stop are the same in all of them), so one of an older
  version can be listed and ended; `orcxide daemon stop` does that too. One that does not end within 5 seconds is killed:
  the process that listens on the socket, which the kernel names.
- "New terminals end when orcxide quits" is shown when the window runs its terminals itself: the daemon could not be
  started, or one of another version runs. **Not as Orca:** the terminals the window already runs itself stay as they
  are; only new ones go to the daemon. What an older daemon kept of the layout is brought back beside them.
- "Terminal service may need a restart": Orca asks its daemon to probe its file system; here the daemon is asked what it
  runs every 30 seconds, and 10 seconds without an answer count as stuck.
- **Not as Orca:** there are no "older terminal hosts" kept beside the current one, so the table has no such group, and
  its sessions are called `term_N`. Orca's bar for a daemon whose AppImage is gone does not apply.

## Linked work in "Edit Details…" (ported from Orca)

The issues, reviews and tasks of a workspace are listed there as "Reviews" and "Issues & tasks", opened, unlinked and
added: by a pasted address, by a number, or by words of the title. An issue or review of another repository is refused
with Orca's words, and so is one that is linked already. Nothing is kept before "Save", and what was linked from the
command line while the form was open stays.

**Not as Orca:**
- A number asks the forge and offers what it names (on GitLab the merge request and the issue), so there is no
  "Reference type" to choose. Bitbucket, Azure DevOps and Gitea are linked by address only.
- A link keeps no title: the row shows its address.
- Words search the tasks of Linear and Jira that are assigned to you, not all of them.

**Sessions & terminals** (ported from Orca's observation of pull request addresses): each terminal's output is read for
`…/owner/repository/pull/N`, over the pieces it comes in and each address once per terminal. What was not linked yet is
linked only when `gh` says it is of the branch and the commit that are checked out, or is the pull request of the
branch; three are asked about at a time. The link keeps which terminals showed it (their tab, SSH host, agent and
conversation). "Edit Details…" lists them as "Seen in …" under "Sessions & terminals", and a card has them over the
badge of the link; pressing one shows that terminal, in whichever window it is. "Unlink PR" of the Checks panel keeps a
terminal from linking that pull request again, until it is linked by hand.

**Not as Orca:**
- A terminal is known by its session of the daemon: after the daemon is restarted, as after a reboot, it says "Tab
  unavailable", where Orca's tabs keep their identity.
- Output that is replayed when a window attaches to a terminal is not read, so what was shown with no window open is not
  linked.
- A card has no hover card of its whole linked work, so the one over a badge holds only the address and the terminals.
- The unlinked pull request is still shown by the card and the Checks panel as the one of the branch.

## Worktree shared paths (ported from Orca)

A project keeps paths of its primary checkout that new worktrees link to, set in its settings and saved at once. They
are linked before the `sharedDirectories` of `orca.yaml`, files as well as directories, whether git ignores them or
not; what is missing in the primary checkout is left. A link to a directory that a rule `name/` ignores is excluded in
`.git/info/exclude`, in a block of its own that loses its rules with the last worktree that has the link. This also
covers the directories of `orca.yaml`. A removal does not name these links as lost.

**Not as Orca:** nothing is copied in their place where the file system could (Orca does so on macOS only), and the
worktrees of hosts over SSH and of task folders take only what `orca.yaml` and `.worktreeinclude` say.

## The copy button of a code block in a preview

It is shown while the pointer is on the preview. Orca shows that of the block under the pointer only; the text view
that draws the preview gives no way to know which one that is.

## The card that offers a setup script (ported from Orca)

At the foot of the sidebar, once the project of the shown workspace has a second worktree and neither its settings nor
its `orca.yaml` set worktrees up. It offers what Superset, Conductor, Codex, cmux, Cursor, Capy, Copilot or a dev
container say, or else the install command of the package manager, in Orca's order. A guess is shown and can be changed
before it is saved; an imported script is saved only from a dialog that shows all of it. Both are saved as the local
script of the project, and the files are only read. Dismissing is kept with the project.

**Not as Orca:** there is no policy to ignore the scripts of `orca.yaml`, so no card for that. The named commands of a
dev container run in the order of their names. A project on a host over SSH is not looked into.

## An agent waits for the setup of its workspace (ported from Orca)

Off unless the project says so, in its settings, with "Wait before agent" where a workspace is made (which the project
keeps), or with `setupAgentStartupPolicy: wait-for-setup` in `orca.yaml`. The setup terminal writes its exit status
into a marker beside the status files of agents; the agent's terminal waits up to two hours for it, says what Orca
says, and leaves a shell when the setup failed. A prompt that is typed to the agent is typed after that. Both ends are
terminals, so a closed window changes nothing.

**Not as Orca:** the workspaces that the command line makes without a window, such as those of automations, start
their agent at once.

## Git and the GitHub CLI are asked about (ported from Orca)

While no workspace is shown, a card at the foot of the sidebar says that git is not installed, or, when a project is
on GitHub, that the GitHub CLI is not installed or not signed in. It is asked again at each activation of the window,
when the projects change, and every thirty seconds while something is missing. A nudge about the GitHub CLI can be
dismissed until a GitHub project appears that was not there then. Orca shows this on its start page; orcxide has none.

## Deleting a group can take its projects off the list (ported from Orca)

The question that deletes a group of projects has Orca's box "Remove N contained projects". Ticked, the projects leave
orcxide as "Remove" of each would, with their terminals, which the question names; their folders stay.

## A repository is cloned on an SSH host

The dialog of a project on a host also clones from a URL into a folder of that host, as Orca's "Set project location"
does, and lists the clone as a project, also when the dialog is closed while git runs. A folder name is asked only when
the one of the URL is taken. Not as in Orca: a folder that holds the same repository already is treated as any other
folder that is taken, and no new repository is created on a host, which Orca does not do either.

## A tab says more under the pointer

A tab shows a card under the pointer, as in Orca: the whole title, and the agent, shell, "Editor" or address of the
page, with the path for a file. Not as in Orca: there is no favicon in the card, no source of a forked chat and no
message about a chat that could not be named, which orcxide does not keep for a tab.

## A strip of tabs that do not fit

When the tabs of a group do not fit, the strip has a button at each end and a thumb under it, as in Orca, and it moves
on while a dragged tab rests on a button. Not as in Orca: the thumb is seen while the pointer is on the tabs, not also
for a moment after the wheel; it is centred under the pointer while it is dragged; and the buttons stay in a strip
narrower than 260 pixels.

## The rail is customized and hidden

- As on Orca's app rail, "Customize" below the pages takes the buttons of Tasks, Automations and Skills off it and
  turns "Auto-hide rail" on; when the window is too low for all of them it is "More", which holds those that left.
  Orca has no order to choose either.
- A hidden rail takes no width. It comes out after the pointer rested 90 ms at the left edge and goes 320 ms after it
  left, not while its menu or the help menu is open. The handle at its edge hides it and keeps it open.
- As in Orca, Skills is not on the rail until it is chosen. The browser is a button of orcxide's own, which cannot be
  taken off.
- Not built: Orca's Mobile page, which pairs the Orca Mobile app with a server of the desktop app that orcxide does not
  have (pairing on a local network needs no Orca account, the relay does); the introduction of the rail and its tour,
  which Orca shows to those who do not have the rail yet, while orcxide has no other layout.
- Up, Down, Home and End move along the entries of the rail, which is one stop of Tab, as in Orca. The application
  menu, the menu of the rail and the gear are stops of their own and the arrows pass them by; a press of the pointer
  does not give an entry the keys, so that those of a terminal stay with it.
- The foot of the rail has one gear, as Orca's account button when nobody is signed in: its menu has the milestones that
  are left, Settings and Resources. There is no account, sign-in or "Send Feedback", which are Orca's cloud. Orca keeps
  "Restart" in the menu at the foot of its sidebar, which the rail replaces; orcxide has it in the Help menu of the
  application menu.

## Agents spawned, time worked and pull requests made (ported from Orca)

- "Stats & Usage" begins with Orca's three figures. An agent counts as spawned each time it starts to work, and its
  time is that from then until it rests or asks, as Orca's transition recorder counts it. A status that is brought back
  with a window does not count as starting. The agents still working when the window closes are counted up to then.
- A pull request counts when it is made on a page of orcxide, or is first seen on the branch of a workspace, by its
  address. Orca also sees it from its Checks panel; here the list of pull requests of the cards is what sees it, so
  nothing is counted while neither the cards nor the grouping show pull requests.
- The figures are of the windows of this computer, in `stats.json` beside the registry. Agents on an SSH host count
  as those here do; a remote host has no page of its own.

## The usage of OpenCode, Muse and Grok (ported from Orca)

- "Stats & Usage" reads OpenCode's databases and Muse's logs as Orca does, each off until turned on, and counts them in
  the overview. The cost of OpenCode is what its database recorded; Muse records none, so none is shown.
- Muse and OpenCode are read for the usual place of each only (`OPENCODE_DB` as Orca takes it). Added accounts of them
  do not exist in orcxide.
- The page of Grok shows the week's credits that the status bar asks for, and no button to set up an account: Grok has
  no accounts in orcxide's settings.

## The picture of the usage to share (ported from Orca)

- Claude and Codex have Orca's "Share usage": a card of the figures and the last ten days in a dialog, "Copy image" and
  "Share on X". The card is drawn as SVG and made a PNG with `resvg`, which GPUI already brings.
- The card says orcxide and this repository's address, without Orca's logo or GitHub's mark, and the post does not name
  Orca's account.

## Idle agents are put to sleep by Orca's rules (ported from Orca)

- A switch and a delay under Experimental, with Orca's defaults: off, 30 minutes, 1 to 1440. A file that only has
  `hibernate_after_minutes` above 0, from before the switch, keeps meaning on.
- Every agent whose conversation Orca can resume is put to sleep, not Claude Code alone.
- As in Orca, it stays when its tab is looked at, subagents run, a worker's task is not settled, or text was put into
  its terminal or message box since the last turn began; and it has to stay like that for a minute before it is stopped.
  A turn is seen by the status orcxide reads, so one shorter than a read counts as typed text that may not be sent.
- orcxide also keeps one that has queued messages, waits for its own workers or lives in the home of a bot.
- As in Orca it is done pane by pane: the agent of a split tab stops in its own pane, and so does one that was typed
  into a shell. The pane stays, and its agent goes on with the conversation by itself once its tab is shown.
- A tab of an SSH host is put to sleep too: its session on the host is ended, and it goes on there.
- As in Orca, what the stopped program last showed stays on the terminal: the rows of its screen, as plain text, without
  their colors or what had scrolled away. It is lost when the machine or the daemon starts again.
- While it sleeps, its terminal says so and starts it at Return, which is how it looks after orcxide or the machine
  starts again with the tab hidden. An agent typed into a shell is started again on its own, without the shell.
- The "zz" name beside the tabs is now only what "Sleep" of a workspace leaves.
- An agent typed into a shell of an SSH host is named by its hooks there, with the directory it works in. Before it is
  stopped the relay of the host is asked what is in front (`front`), and it is left alone when that is not it, when the
  relay cannot tell (an older one, or a host that is not Linux) and without a relay. It then goes on as a tab that was
  started for it. After the window starts again it counts once it has reported again.
- Not as in Orca: text another program sends into a terminal through the daemon, unsubmitted, is not noticed.
  Text sent into a sleeping one is lost: its Return starts the agent.

## The Resource Manager: processor shares, itself and several at once (ported from Orca)

- Each terminal says its share of a processor, written as Orca writes it, from two readings of `/proc`.
- orcxide counts itself by its two processes, "Window" and "Daemon", where Orca has Main, Renderer and Other. The
  daemon is found as the parent of the programs of its terminals, so it is left out while none runs.
- Rows are chosen with Ctrl or Shift and ended together, asked first as every end of a terminal is. A plain press still
  goes to the terminal.
- Orca's "PTYs" tab is there: the terminals with no tab first, then each workspace, the one used last above; each row
  with "End", "Go to terminal" and its details, and "End all" for a line. "End all" ends at once when nothing runs, and
  otherwise asks, naming the programs. One with no tab that an agent owns is left, saying "Agent running".
- Not as in Orca: "End" of one row asks too when something runs in it, the buttons do not hide until the pointer is
  there, a terminal has no incarnation, and there is one list for the whole machine.
- Not built: the figures of other machines. Orca keeps a history of the memory of each workspace but draws none of it,
  so neither does orcxide.

## Subagents are named as Orca names them (ported from Orca)

- A row says what the subagent was named or launched to do, and without that its kind with the end of its id. Claude
  Code notes the description beside the transcript of the session; Codex names its subagent in the first record of the
  subagent's own transcript. Both are read when the row is made, not kept.
- Codex now tells orcxide of `SubagentStart` and `SubagentStop` through its installed hooks, which orcxide trusts again
  because the set changed. A Codex whose hooks are not trusted yet tells nothing of its subagents.
- Not built: a waiting state of a row of a child, and what a subagent says.

## The subagents of the other agents (ported from Orca)

- As Orca: a worker session of Droid neither begins nor ends the turn of Droid nor becomes its conversation. DeepSeek
  Harness and Muse work on while their children do, after their own turn ended, and what a child says is not taken
  for the agent's; Muse asks for a child once it says that the user is asked. A child that says nothing for 45 minutes
  (4 hours with a tool running) or, of Muse, 10 minutes is no longer waited for. The hooks of both now also tell of
  `SubagentStart` and `SubagentStop`.
- Pi, OMP and Prime Agent: the extension tells of their subagents, which have rows, and holds back the end of the turn
  while one runs. OpenCode's turn goes on while a session of a subagent is busy.
- Chats over ACP: the subagents of Droid, Grok, Hermes, OpenCode and Antigravity have rows while they run.
- What differs: the rows of a chat over ACP have no state but running, and no tokens, reply or stop button of their
  own; a resting child of Hermes or Antigravity stays as working. Muse's session log is not read, so a child of Muse
  that ends without a hook is waited for until it is silent for long enough. The silence is noticed while the tab is
  watched.
- Tried with stand-ins and by running the extensions in Node, not with any of these agents.

## Pictures, skills and file names in the chat of an agent on a host (#556)

- The pictures a conversation names are files of the host: each is fetched once over `ssh`, only when it has the
  extension of a picture, up to 20 MiB, into a directory beside the status that only the user can read, and removed with
  the pane. No file of this machine is shown for a path of the host.
- `@` offers the files of the workspace on the host (`git ls-files`, or `find` where there is no checkout), and `/` and
  `$` the skills that the host has for the user and the workspace. Both are asked for when first typed; a host that does
  not answer offers none.
- The custom commands of the host are asked for with its skills, and paths that messages name become links to files of
  the workspace on the host, shown in its file list. Not built: links to files of the host outside the workspace, and
  the menu of actions on such a link.

## Which hook scripts run (ported from Orca)

As in Orca, a project has a "Command source", under "Advanced" of its worktree hooks: "orca.yaml only", "Local only"
or "Run both". Until one is chosen, a script written in the settings is the one that runs ("Local only"), and
`orca.yaml` otherwise. With "Local only" nothing of `orca.yaml` is asked about, its default tabs open without their
commands, and in a task folder no other repository's setup runs; a repository that is itself set to "Local only" is
left out too. This changes what a project with both ran before: `orca.yaml` took the place of the settings. The suspend
and resume scripts, which Orca does not have, are not affected. **Not there:** the look at the `orca.yaml` that Orca
shows under "Advanced".

## Bots in the palette

As in Orca, the palette lists group chats beside bots, and an `@` typed into its empty field (or the full-width one of
an input method) narrows it to them: all of them before anything is typed, then those that fit, with a row that goes
back to searching everything. Backspace in the empty field leaves. Not as Orca: the rows are those of the palette, not
drawn as the rows of the sidebar.

## Images in the fields of GitHub

As in Orca, an image that is pasted or dropped into a comment, a reply, a description or the body of a new issue or pull
request of GitHub is uploaded as GitHub's own page does, with `gh`, and the field holds its place until the address
is there; what is on its way is not sent. PNG, JPEG, GIF, WebP and SVG up to 10 MB, on github.com and `ghe.com`. Not
as Orca: the fields are of Markdown only, without its editor that shows the picture; a paste that holds text pastes the
text; and an upload is not given up after two minutes. Tested against a stand-in for `gh` only.

## Reviewers and drafts in the list of tasks

As Orca's menus of pull requests, the list of GitHub is narrowed to a reviewer (asked for a review, or one who gave it)
and to drafts, and the default view keeps both. Not as Orca: the reviewers offered are `@me` and the authors that are
listed, with no login typed into the menu (`reviewed-by:` typed into the search does the same).

## Chat or CLI for each agent

As in Orca, the row of an installed agent that has a chat offers "Chat | CLI": choosing other than "Open agents as"
keeps that choice for the agent (`agents.settings.<id>.surface`), choosing the default drops it. After the default is
changed, the agents that stay where they were are named with "Set all to …". Not as Orca: the notice is a line on the
page of the agents, right under "Open agents as", not a toast, and there is no "Choose per agent" link.

## The page of an empty tab (ported from Orca)

An empty tab of the browser lists what Orca lists: the servers that run in this workspace and, folded, in the others, the
pull request and issues of this workspace, and the sites visited most, which can be removed from the history and put
back. A port is listed once `curl` got a page from it. A globe stands where Orca draws the icon of the site, the servers
of this machine are what is scanned (not those of an SSH host), and the putting back is a line of the page, not a toast.

## Links of a page for other applications (ported from Orca)

A link of a page for another application, as `mailto:`, is asked about, and the answer can be remembered for an HTTPS
site or one of this machine. The name of the application is not said, as Orca does not say it on Linux. The browser
does not tell whether a click led to the link, so a remembered answer opens at most one application in three seconds;
that nothing could be opened is not said.

The page is kept from going to such a link by a script in a world of its own, which tells of the address. Left to go
there, a headless Chromium asks in a dialog of its own that nobody sees, and the tab takes no click or key from then
on. A frame of another site, a link that opens a new tab and a redirect of a server are not reached by the script.

## A page of the browser that does not load (ported from Orca)

As in Orca, such a page is covered by what went wrong, "Retry", for a certificate "Open Externally" and "Proceed
Anyway (Unsafe)", for an SSH host that was passed over "Run connection check", and, for an address that may come up (a
dev server, a refused connection, a host that reconnects), loading again by itself with growing waits, 120 times at
most. What went wrong is read from the error page of the browser. **Differences:** "Proceed Anyway (Unsafe)" is the
browser's own exception, which it may keep for days and over a restart, where Orca keeps one until it quits; the
browser does not say when the network is back, so an offline page is tried again by the clock.

A server or a proxy that asks who is there is answered with "Sign in" over the page, as in Orca, again after a refusal.
It is asked in a tab that the view has looked at: the requests of such a tab stop at orcxide for a moment on their way.

## The landing page (ported from Orca)

Closing the last tab of what the main window shows leaves the window on Orca's landing page: "Add project", "Create
worktree" and the keys, with no workspace chosen. It used to go to another workspace's tabs, and to close the window
with the last one of all; a window beside the main one still does. A start without saved tabs still opens a shell, where
Orca shows the landing page, and putting the shown workspace to sleep still goes to another one. Orca's "Star on GitHub"
is not there.

## Fork Agent (ported from Orca)

"Fork Agent" in the menu of a pane makes a workspace from the branch of the shown one, "Fork of …", and starts the
agent of the pane there with what the terminal shows (at most 36,000 characters) typed but not sent, or copies that with
"Copy context". The name of its branch is the first of `…-fork`, `…-fork-2`, … that no branch has. Orca also forks a
workspace of an SSH host; here only one of this machine can be.

- **Up in the empty field of a chat brings back what was sent**, and Down goes forward again, as in Orca: the texts of
  the conversation that is shown. A change to a recalled text ends it, and within several lines the arrows move the
  cursor until its first or last line.

- **The size of the text of a chat and its width are changed from the chat** too, by the button that Orca has there.
- **A HEIC, HEIF or TIFF picture that is attached goes as a JPEG copy**, which the agents read, converted as Orca
  converts it: at most 2000 px on the long edge and 3.75 MiB, on white, Display P3 turned into sRGB. A TIFF of several
  pages, or a picture that cannot be read, goes as it is and that is said. HEIC is decoded by `heic-rs` (pure Rust,
  MIT or Apache-2.0); Orca uses libheif. The decoder is young: a photo that it cannot read goes as a file. Orca gives up
  after 60 seconds, which is not done here. HEVC is under patents in some places.

- **A question card can be folded to a strip** with its first question, as in Orca, which writes nothing to the agent.
  Escape folds it when the card itself has the focus, not one of its fields, as in Orca; in the field of the chat,
  Escape still stops the turn.
- **Files go with an answer of a structured chat**, as in Orca: by "Attach files", by pasting into the answer field or
  by dropping them on the question, at most 10 for each. No agent takes a file as an answer, so their paths follow the
  words as "Attached image:" or "Attached file:" lines, after the chosen label where one choice can be made. A form of
  an MCP server, and a chat on a host, take none.

- **A chat over the Agent Client Protocol offers the modes and levels of effort that the agent lists** (its
  configuration options, else its modes) beside its models, and its commands in the menu of `/`, as in Orca.

## Structured chats of Claude Code and Codex (#657)

In Orca a new chat with Claude Code is by default "structured": no terminal, the agent is talked to over the protocol
that it has for programs. orcxide does the same when new agents open as chats (the setting "Default surface"), for
Claude Code and Codex on this machine. With the terminal as the default, and for conversations that were started in one, the
chat stays what it was: a view of the transcript whose keys go to the agent's own interface.

- **A client in the tab's terminal, as for the Agent Client Protocol.** `orcxide structured claude … --run claude …`
  starts `claude -p --input-format stream-json --output-format stream-json --include-partial-messages
  --replay-user-messages --permission-prompt-tool stdio` and prints a readable view. The daemon keeps the terminal, so
  the agent works on while no window is open, and everything that types into a tab (queue, follow-ups, automations,
  orchestration) works without another path. Orca holds these children in its own process instead.
- **The conversation is what Claude Code writes down.** It writes the same transcript as in a terminal, so sub-agents,
  tasks, rewind, fork, past sessions and search read it as before. Orca keeps a journal of its own from the stream.
  What the transcript does not say yet goes into a small file beside the tab's status (`.live`): the reply as it is
  written, retries and failures. The view appends it and drops what the transcript holds by then.
- **What Claude Code asks is answered over the protocol.** The request is written where the permission card and the
  question card read, and the card's choice goes back: allow, allow for the rest of the run ("Always allow" rewrites
  the destination of what Claude Code suggests to the session, as Orca does), or deny, in Orca's words. A plan can be
  approved on the card, which a terminal chat can not. Chosen answers are told to the client as such, between
  `ESC _ orcxide;` and `ESC \`, not as the keys of a selector. A form of an MCP server is shown on the question card, a question for each field; one without fields, and a page that
  a server asks to open, on the approval card. As Orca, a form that can not be shown in full is declined (more than
  four fields, nested values). "Cancel" on the card turns a form or a question down, and the turn goes on. There is no
  "skip" for an optional field, which is left out when nothing is given.
- **Full access** is the flag that the agent is started with, as before. Claude Code still asks for questions and plans.
- **Status** comes from the client, not from hooks: they are not given, and `ORCXIDE_STATUS` is kept from the agent so
  that installed hooks report nothing. "Done" is what `session_state_changed` says (asked for with
  `CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS`), else the result of the turn.
- **Messages during a turn are sent at once**; Claude Code folds them into the turn. Escape interrupts and cancels
  what was not taken up.
- **A conversation keeps its form.** `$XDG_STATE_HOME/orcxide/structured/claude/ID.json` says that it was structured;
  resuming it, restoring it after a restart or waking a resting one starts the client again with `--resume`. A new
  conversation gets its id from orcxide (`--session-id`) and is kept only once something was said.
- **Not on SSH hosts** (as Orca without its managed server).
- **The chats of bots are structured whatever the default surface is**, as in Orca, where they are native chats.
  Claude Code takes the preamble into its system prompt as before; Codex is given it as the developer instructions of
  the thread. An agent that is started by hand in a bot's home follows the default surface. The chats of bots of other
  agents stay terminals: the client of the Agent Client Protocol has no place for a bot's preamble, permissions and
  servers yet.
- **The menus under the composer speak to the client.** `/model`, `/effort`, `/fast` and `/permissions MODE` are
  control requests (`set_model`, `apply_flag_settings`, `set_permission_mode`), not keys, so there is no question
  about the cache to agree to and no screen to read the mode from: the mode is a menu, not Shift+Tab. `/plan` and
  `/default` enter and leave plan mode, and an approved plan is built in the mode that planning was entered from, as
  in Orca. Claude Code takes `bypassPermissions` only when it was started to skip them; when it refuses, the client
  allows what is asked instead. What was chosen is kept with the conversation's record and set again on resume.
- **Codex is driven over its app server** (`codex app-server`, JSON-RPC, a message to a line). The options of the
  command line that the app server takes are kept, and those that say what Codex may do become the approval policy,
  reviewer and sandbox of the thread, as Orca translates them; without such flags its configuration decides. A turn
  is begun with `turn/start`, words that come during it steer it (`turn/steer`), and Escape interrupts it. Approvals
  of commands, file changes and MCP tools and the questions of `request_user_input` are the cards of the chat; forms of
  MCP servers are shown as those of Claude Code; as in Orca, requests for more permissions (those of plugins) and
  tools of the client are declined. Models and their levels of effort come from
  `model/list`; model, effort, permissions and plan mode are told with the next turn. It runs beside the shared
  server of the machine, so the setting that keeps a `codex` of its own from that server is not needed here.
- **Forks keep the form.** "Fork from this response" and a rewind of a structured chat give a structured chat, set as
  the one it comes from. `/fork`, `/btw` and `/side` are taken by the composer, as neither protocol has such commands:
  a copy of the conversation up to its last finished response is made, asked the question, while the first one goes on.
  Claude Code's copy is made from its transcript, Codex's by `thread/fork` of its app server, up to the end of the turn.
  A `/btw` or `/side` draft is marked "Side chat" over the field (Orca draws a pill in the text), and its copy opens
  beside the chat; a `/fork` opens a tab.
- **What hooks add for a terminal chat, the client adds.** The notes of automation results for a bot's Home Chat,
  and what to know of the bots that a message names with `@`, go before the words of the message between
  `<orcxide_context>` tags, as Orca sends the context of a turn with it. The chat, titles and search leave the block
  out.
- **A retried request is a warning row** that stays with the turn, one for each run of retries of Claude Code, as
  in Orca, and one for the turn of Codex. It stands at the end of the turn so far, where Orca keeps it between the
  replies it came between.
- **One background task of Claude Code is stopped** from its row over the field (`stop_task`); the row goes when
  the conversation says that it ended. Codex has no such request.
- **`/mcp` opens the tray of the MCP servers**, as Orca's: each server under where the agent found it, how it is, a
  sign-in where the agent takes one, "Reconnect" for a failed one and the switch. The client orders the agent
  (`mcp_status`, `mcp_authenticate`, `mcp_reconnect`, `mcp_toggle`; for Codex `config/read` with
  `mcpServerStatus/list`, `mcpServer/oauth/login`, `config/mcpServer/reload` and `config/batchWrite`), and reads the
  servers again while a sign-in or a connection is under way, for at most five minutes. The page of a sign-in is
  opened by the window that asked for it. The chat is on this machine, so the field where Orca takes the address the
  browser landed on is not needed. Not built: the servers of a chat at rest, Orca's own list of servers in the tray
  with its check and sign-in, and "Manage MCP servers".
- **The ring of the context is the agent's report**: `get_context_usage` of Claude Code, asked for after each turn,
  and `thread/tokenUsage/updated` of Codex. A click shows the breakdown with the parts and colours of Orca, those of
  Codex without parts, as it gives none. Orca opens it on hover too. `/context` still answers in the chat.
- **A conversation moves between a terminal and a chat.** The menu of a terminal tab of Claude Code or Codex has
  "Resume in New Chat": a structured chat goes on with the conversation and the terminal closes. A structured chat has
  "Open a copy in terminal" (also in the menu of its tab): the agent forks the conversation in its own interface
  (`claude --resume ID --fork-session`, `codex fork ID`). Not built: the setting that hides the button, the question
  about queued messages, and both on SSH hosts.
- **`/clear` starts anew in the same tab, and what was said stays above "Context cleared"**, as in Orca. As Orca, the
  client does not give `/clear` to Claude Code: it ends the process and starts one with a new id. For Codex it opens a
  new thread. Orca keeps one journal for the chat; orcxide keeps the conversations that the agents write, so the record
  of the new conversation names those that were left (`earlier`, at most 50), and the view reads them above it as far
  as its limit of messages goes. What stands above the line can not be rewound or forked from. A conversation that was
  cleared and never spoken in is started anew when it is gone on with. A chat in a terminal follows the id that the
  tab keeps, as before.
- **The slash commands of a structured chat are Orca's**, not those of a chat in a terminal: `/plan`, `/mcp`,
  `/model`, `/effort`, `/clear`, `/compact`, for Codex also `/default`, `/new` and `/goal`, and the ones the window
  runs itself (`/resume`, `/usage`, `/fork`, `/side`, `/btw`). Nothing is typed out as keys and nothing sends the user
  to the terminal. `/clear` and `/compact` are refused while a turn or a question stands, and `/reset` and `/new` of
  Claude Code are refused as Orca refuses them. Any other word goes to the agent, as in Orca: its "not available in
  chat sessions" is reached by no name that is outside its menu. Orca opens a picker for a bare `/model` or `/effort`;
  orcxide writes the command and a space, and lists the choices under the field.
- 
- **An agent that ended is started again by the next message**, as in Orca: the client stays, and a new process goes on
  with the conversation (`--resume`, or `thread/resume`); one that never took a message starts anew. Its words are Orca's:
  that it stopped while it answered, before it finished starting, or that it could not start. A process that ends
  between turns lost nothing and is only named in the terminal. Nothing is started before a message asks for it.
- **How long a turn takes is said under its message**, in every chat, with Orca's words: "Working for" while it runs,
  then "Worked for", "Interrupted after" or "Failed after". The times are those of the records, from the message to the
  last record of its turn. While the agent works and asks for nothing, a line at the end of the chat says what Orca's
  says: "Waiting for {agent}…" while nothing has come of the prompt, then "Thinking for" and how long since the last step ended ("Thinking" while a call runs), and in a structured chat what its
  client is told (compaction, or a retry that counts down) or, once it was told to stop, "Stopping…". Until that turn
  ends the stop button is off and the field says "Queue a message to run after the stop". Orca's "Sending to {agent}…"
  needs to know whether a message was delivered, which is not kept.
- **A turn that is over shows its answer, and the rest on demand**, as in Orca: the line under the prompt is then a
  button ("Toggle turn details"). Kept in sight are the last words or error of the turn, words that other words follow
  with no work between, those that lead into a question, cards of sub-agents and background tasks, and the lines that
  tell of compaction, `/clear`, an interruption or a warning. A turn that runs, waits for an answer or has no known times
  is not folded, and a search opens the turn that it finds something in.

- **The field of a permission card is ready for typing**, as in Orca, where a key typed on the card starts the reply:
  the field takes the focus when the card appears, unless a message was being written. Typed words are kept beside the
  chat's status until the request is answered, so that they outlive a reload; Escape or "Cancel" takes them back.

- **From Claude Code 2.1.284, Ultracode is a switch beside the level of effort**, as in Orca, which the CLI says its
  version before the chat starts: the effort menu has it under the levels, and a new level leaves it on. An older CLI, or
  one whose version is not known, runs Ultracode at "Extra high" whatever is sent with it, so there it stays a level.

- **A turn that fails for want of a sign-in offers one**, with Orca's one line. The client tells it apart as Orca does
  (a 401 or Claude's "not logged in", not a refusal or a failing server; `unauthorized` of Codex). "Sign in" runs
  `claude auth login` or `codex login` in a tab with the chat's account. The line says "Signed in" once the file of the
  sign-in was written, which is not read; the next message starts the agent again, so that it reads it.
- **A request can be refused with words**, typed on its card as in Orca: "Deny and send", or "Send and keep planning"
  for a plan. Claude gets them as the reason of the refusal; Codex, which takes none, as its next message. Orca also
  moves typing on the card into the field and keeps the words over a reload; neither is built.
- **Claude is asked for its thinking as a summary** (`--thinking-display summarized`), as Orca does, when its
  `--version` says 2.1.94 or later; it is asked once when a chat starts.
- **What Codex warns of is a row of the chat**, as in Orca: its warnings, its configuration and deprecation notices and
  a switch of the model. A plan that is being written streams like a reply.
- **A file change that Codex asks to make is shown as its diff**, with why it is asked and, where it would give write
  access to a folder, which; it is then not offered for the whole session, as in Orca.
- **A new structured chat begins with the model and effort chosen last** in a chat of the same agent, as in Orca. An
  effort belongs to its model, and `max` and `ultracode` of Claude Code are not carried. Arguments of the agent that name
  a model or an effort win, and the chats of bots are left alone. Unlike Orca, the choice is not kept for each account.
- **A structured chat of Claude Code offers what its CLI lists when it starts**: its models with their levels of effort,
  with Ultracode where a model has `xhigh`, and its commands, such as the prompts of MCP servers, in the menu of `/`.

**Not built yet:** the other agents that Orca drives over a protocol of their own (Pi, Muse and ZCode: orcxide runs
  Muse over ACP and the others in a terminal), and structured chats for the bots of agents driven over ACP.

## Who is told of an agent (ported from Orca)

- **A dispatched worker's finished turn is its coordinator's news**, and an agent that a bot started (in a workspace
  below the bot's home, or a worker in the home) raises only permission prompts: no finished turn, question or bell.
  As in Orca. A terminal is a worker while its Dispatch is open, and for 30 minutes after. A bot has no lineage
  across hosts here, so only nesting says what is below its home.

## A workspace started from a work item (ported from Orca)

- **The default agent starts in it with the item typed and left unsent**, as in Orca: the address of an issue or pull
  request, and for Linear the line that names the linked issue above it. Without a default agent the workspace starts
  alone.

## A worker that stops without a report or goes quiet (ported from Orca)

- **Its coordinator is mailed an escalation; the Dispatch stays open.** A turn that ended on an error, the usage limit,
  an interruption or just ended without `worker_done`; a prompt that is not an open approval; and a working turn that
  says nothing for 10 minutes, shows no tool output for 15, or nothing for 2 hours. Each is told once. The waits and
  the words are Orca's.
- **What runs is read from Claude Code's transcript.** Of another agent no tool is named, so a long tool call is told
  as no progress after 10 minutes.

## Terminals of finished automation runs (ported from Orca)

- **Each automation keeps the terminals of its newest 3 finished runs; an older one closes 10 minutes after it ended**,
  unless somebody looked at it, as in Orca. The output is already kept with the run.
- **A run that made a workspace for itself keeps its terminal:** Orca puts the workspace to sleep, which the daemon
  cannot do for a window.

## A question on an item is told (ported from Orca)

- **It is a notification**, "{bot} asked you", under the bot's "Needs permission" switch. A click opens the item; it is
  closed once the item waits no longer. What was already asked when the window opened is not told again.

## Pages and filters of `bot item` (ported from Orca)

- **`list` takes `--here`, `--link`, `--limit` (50, at most 100) and `--cursor`; `show` numbers the events and takes
  `--after`.** With `--json`, `list` prints `{"items": [...], "nextCursor": ...}` as Orca's does. An event is numbered
  within its item, not across all items.
- **`set` and `reassign` take `--expected-version`**, against the `Version:` that `show` prints, as in Orca.
- **Not built:** `list --everyone`: there are no teammates whose items would be apart from the owner's.

## A check-back on an item that waits (ported from Orca)

- **An item that has waited 3 days with no automation to wake its bot is asked about once**, as in Orca: an event on
  the item and a message to its chat. It is checked while a window is open, which is where this program keeps a bot's
  chats. A snoozed item, one the owner took and one of a paused bot are left alone.
- **Not built:** the note to a turn about idle items, the wait that a usage limit puts on an item, and the unanswered
  question put on an item.

## Escape in the settings

As in Orca: Escape empties the search of the settings when it holds something, and leaves the settings when it does
not. On the page of the shortcuts, where the key may have been meant for a key that was being recorded, a second one
within 2.2 seconds is asked for. Orca says so in a toast; orcxide, which has none, says it at the top of the page.

## Terminal splits and shell arguments

As in Orca, a split or a closed pane gives the panes of a row or a column equal shares (`terminal.equalize_splits`, on
by default), and a shell that is chosen with `terminal.shell` is started with `-l` unless `terminal.shell_args` says
otherwise; an empty list passes nothing. Orca offers "-l (default)" and "Custom args" with a field of one argument per
line; orcxide has one field that holds the list as it is written in the file.

## Format on save and spelling in a Markdown preview

As in Orca, formatting is off until `editor.format_on_save` is turned on. Before, a `formatters` command of the
configuration ran at every save: whoever has one now turns the switch on. A project has its own formatter in its
settings, with Orca's rules: a command that reads the file on standard input and writes it on standard output, run in
the root of the workspace without a shell, for the files its globs name. Where a project's formatter does not take a
file, the command of `formatters` for its kind still does. A formatter is run on this computer only, and Orca's 15
seconds are not a limit here.

"Rich Markdown spellcheck" marks misspelled words where the text of a Markdown preview is edited, which stands in
orcxide where Orca has its rich editor.

## The command line, browser use and skills in the settings

"orcxide in other terminals" registers what `orcxide app install` does, which also adds the entry of the desktop: one
installation, taken away by the same switch and by "Uninstall orcxide".

"Agent browser use" (`browser.agent_use`, on by default) refuses the commands of `orcxide browser` with Orca's words.
The view of the browser in the window works either way. Orca's team policy and its steps for importing logins are not
in the panel.

The browser and command-line panels both install `orcxide-cli`, the one skill that teaches the `orcxide` command, where
Orca has `orca-cli` for both. The Tasks section installs `linear-tickets`.

`orcxide-computer-use` is Orca's Computer Use skill, rewritten for what `orcxide computer` does: pictures of the
screen and points within a window instead of an accessibility tree. Its panel stands in General, beside the switch.

## Search this page

Ctrl+F on Tasks, Skills, Artifacts, Automations and Activity puts the cursor in the page's search field, under Orca's
name "Search this page". It acts only while the page has the focus, so the finding of the editor, the browser, a chat
and the settings keep their own rows.

## A shortcut for a new tab of each agent

The Shortcuts list ends with Orca's group "Agents": "New <agent> tab" for every agent orcxide knows, none with a key.
In the settings file each is `NewAgentTab-<id>`. The key does nothing where the agent is not installed. As in Orca, the
titles are not translated.

## The ways to the settings file

The links under every section of the settings open the file here, with the default app of the desktop, or show it in
the file manager, which are Orca's "Open with default app" and "Reveal in file manager". The shortcuts are kept in the
same file, so the Shortcuts section needs no second set. Orca's "Open in VS Code" and "Open in Cursor" are left to the
default app.

## Mutes and switches hold bells and look-around notices (ported from Orca)

- The mute of a bot or of a group holds the bells of its terminals too, as Orca's mute of their workspace does.
- A notice of a look around that failed is under the switch of all notifications and the mute of the bot's home,
  besides the bot's own switch and mute, and a click on it opens the Home Chat.

## Runs and webhooks of a bot that need a look (ported from Orca)

- The main window tells the owner of a run of a bot's automation that could not start or ended before it finished,
  and of a webhook of one that refused calls or reached its runs an hour, in Orca's words, under the switches of a
  notice of a look around. What was there when orcxide started is not told.
- Orca counts refused calls in its cloud, which does not say how many make a burst. Here it is ten in ten minutes, told
  again at most every ten minutes; the cap of an hour is told at most once an hour.

## A bell that comes with a finished turn (ported from Orca)

A bell waits before it is told: a quarter of a second, or a second and a half in a tab whose agent works, since
orcxide reads what an agent reports once a second. The statuses are read then, and a finished turn that is told takes
the bell's place.

## Read only while the user is there (ported from Orca)

What an agent came to in the focused window is marked read, and its notification taken back, only with input within
the last three minutes, as Orca's idle time of the desktop. Wayland tells no program that without a protocol of its
own, so it is the input of orcxide's windows that counts; a window that was just opened counts as looked at.

## What became of a test notification (ported from Orca)

The settings say under the button what Orca says in a toast: that it was sent, that the system did not show it, or
that notifications are disabled. orcxide has no toasts.

## What keeps the computer awake, and what Antigravity grants itself (ported from Orca)

- An agent whose status says it works but has reported nothing for two hours no longer keeps the computer awake; a
  look around or a tidy-up of a bot does, while it runs.
- Antigravity reports `ask_permission` to its hooks and then grants it by itself when started to skip permissions.
  orcxide says so with a variable of the environment where it chose "Full access", and takes such a report as work.

## Opening a directory of an SSH host in VS Code, Cursor or Zed (ported from Orca)

A right-click on a worktree of a host offers the apps of "Open in" that connect to a host by themselves. VS Code and
Cursor are given `--remote ssh-remote+[user@]host`, which carries no port, and Zed an `ssh://` address, which carries
neither a key nor a jump host: what they cannot carry needs a name in `~/.ssh/config`, as in Orca.

## Formulas and HTML previews in chat messages

- Which `$` begins a formula follows Orca's rules, so that prices, shell variables and citations stay text; `\(…\)`
  and `\[…\]` are formulas too. They are set with the same pure Rust typesetting (RaTeX) as a Markdown preview of a
  file. A formula on its own line that is wider than the chat is scrolled along.
- A fence marked `html` that holds a whole page gets Orca's "Code" and "Preview". The preview is drawn by the headless
  Chromium that draws inline visuals, but by one of its own that reaches no network, with scripts off and Orca's
  content security policy. It needs that Chromium; without it the preview says "Visualization unavailable".
- Orca shows a live inert frame. Here it is a picture of the page (at most 4000 px tall) that is scrolled, so hover
  styles, links and selecting its text do not work. "Copy code" is offered beside it, as in Orca.

## Splits that move

As in Orca, `terminal.animate_splits` ("Animate terminal splits", off by default) makes a split or a closed pane take
180 ms, and nothing moves where motion is reduced. Orca slides the divider and clips a terminal that already has its
final size. orcxide's panes take their places at once and the room a pane gains is uncovered, from the divider on a
split and from the closed edge on a close.

## Tiling window manager mode

As in Orca, `appearance.tiling_window_mode` (off by default) takes the minimize and maximize controls away: there is
no title bar, the tabs are at the top, and a close button lies at the upper right. The window asks the compositor to
draw no decorations of its own. It applies at once; Orca, whose frame is fixed when its window is made, asks for a
restart.

## Reasoning effort of a bot

As in Orca, a bot keeps a level of effort beside its model (`bot set --effort`, the rows under the models in its
settings, `bot create --offer --effort`). A new chat of its own agent is started with it unless the arguments already
name one or the model does not offer it. Changing the agent clears it, and so does a model without that level. From
the command line, what would be replaced or cleared is named and needs `--force`. A bot that has one is not read by an
older build, which refuses keys it does not know; a bot without one is written as before.

## How bots work: workers and tasks

As Orca's "Use worker agents" and "Track tasks and questions", both on by default: a setting for all bots
(`[bots] use_workers`, `track_tasks`), an answer of one bot's own with "Reset to default", and `bot set --code-work
self|workers|default --questions chat|needs-you|default` (`--all-bots` writes the setting). They change what a chat is
told when it starts, and `bot item set --status needs-you` adds Orca's tip for a bot that should ask in its chat.

As in Orca, a chat changes them only on a turn of the owner's own message, and the owner's shell with no agent in it
does so too. orcxide tells whose turn it is from what the window saw: Enter in a bot's pane or a message of the chat
view leaves a mark, and the hook that opens a turn takes it. This keeps an agent from doing it unasked; it is no wall
against a program that goes out of its way. A chat that is open is told a changed answer with its next message (Orca's
hook or, for structured chats, the message itself). An owner whose bot already used a worker or an item gets the
"Bots' worker agents are now optional" card once; others hear Orca's sentence from the bot at its first worker and its
first question on an item. `skills get` begins with Orca's note where the answers change a guide.

Unlike Orca: the sentence names "Settings → Bots" where Orca links to it; an answer counts as chosen only when it
differs from the default for all bots or a bot has its own; and there are no teammates of a shared bot.

## Hidden projects in lists to choose from

As in Orca, a project hidden from the sidebar is also left out of the lists a project or one of its workspaces is chosen
from (an automation's workspace, a bot's project, a quick command's scope, the jump palette), unless it is the one
already chosen.

## Places of worktrees made elsewhere

As in Orca, the worktrees a known tool or an added folder makes are shown or hidden as one: "Claude Code"
(`.claude/worktrees/*`) and "GSD" (`.gsd-workspaces/*`) under a checkout of the project, folders added in the settings or
for one project, and "Other locations" for the rest. A listed place is hidden until it is shown, also where the other
external worktrees are listed, and the notices under a project speak only of the others. A folder that was added is
known by its path. Unlike Orca, taking a folder off the list is confirmed; nothing is done to what is in it.

## Keeping a fork up to date

As in Orca, a project has "Keep fork up to date": Ask (the default), Safe auto or Off, and "Sync now". A sync only
fast-forwards the default branch of `origin` from that of `upstream` with a push that is not forced, and moves no local
branch; Safe auto does it when it is chosen and when the projects are read, at most once in ten minutes. Unlike Orca, a
project counts as a fork when it has the remotes `origin` and `upstream`: GitHub is not asked for the parent, and no
saved parent is compared with the remote. Projects on SSH hosts do not have the setting.

## Browser profile of a project

As in Orca, a project can name the browser profile of its new tabs; it follows the Browser setting otherwise, and also
once the named profile was deleted. The floating terminal and workspaces on SSH hosts follow the Browser setting.

## An item made for another bot or chat (ported from Orca)

`bot item add --for bot:<name>` and `--chat <id>` make the item and send the other chat a request, as `send --to bot:`
does; a refused request makes no item. Orca makes the item after its mail is stored; here both are files, so the item
is made first and taken out again when the request is refused. Until a chat writes the item it keeps the conversation
it was made for, and the window gives it the file that chat reports in once its tab is there; what the owner says
before that is owed to that conversation. A later comment of the bot that made it goes to the item's chat as its
request, and is refused once that chat is closed. `reassign --chat` and `list --chat` follow. Orca's
`--expected-version` and `--everyone` are not built.

## Links to items, and the guides of a bot (ported from Orca)

`[words](item:<n>)` in a chat opens the item on its bot's page, `bot item show` prints the `Link as:` line, and the
preamble teaches both. It also says how repeating automations are made and how a line of memory is removed, and names
the `automations`, `items` and `google` references of the `orcxide-cli` guide. These are Orca's guides cut down to what
the commands of orcxide do; the rest of Orca's references are not brought.

## The header of a bot says what it is at (ported from Orca)

The line under the name says "Paused", "Running <automation>" (the terminal of its latest run is working) or "Idle · next <time> · <automation>", in place of the agent, which the settings show. The bound project has a "Project" row that opens the settings; the popover of Orca, with repositories, variables and skills of a project, is not built, as a project here is one folder.

## "Made by" and "Move to Project" (ported from Orca)

A card of a workspace that is listed under a bot says "Made by <bot>", and its menu has "Move to Project", which keeps the workspace in `<bots>.handed.released.json` so that no bot lists it. Handing it to a bot again undoes that. Nothing is deleted or written over, so it asks nothing.

## The Home Chat tab (ported from Orca)

The tab of a bot's Home Chat is named "Home", leads its group and is drawn before the strip, so it is not scrolled away. A title the user typed still wins. It can be closed, as before.

## "Reply to" and hand-offs in a group (ported from Orca)

What a bot said has "Reply to <bot>", which puts its name at the head of the field, and a reply to another bot's words has the line "<bot> asked <bot>" above it, read from the post its turn answers. The other lines of Orca ("told", "read ... reply", "read an update to its items") name turns that orcxide does not give.

## Connectors in the settings of a bot (ported from Orca)

"Connectors" turns Google on or off for a bot and chooses its accounts, all or some, as `google bot` does on the command line, with the warning about who can ask the bot. Turning it off, or giving it every account, while a list was chosen names the accounts whose choice is lost and asks first. GitHub stays under "Places to ask it"; the other connectors of Orca (Slack, Linear apps, Composio) are not built.

## "Send to bot…" from tasks (ported from Orca)

The rows of GitHub, GitLab, Linear and Jira have "Send to bot…": pick a bot and, if wanted, say what it should do. A new chat of the bot begins with the link (with Linear, the key before it) and the note. The title of the task is shown in the dialog and never sent, since anyone outside could have written it; a link that is not of the web or names a password, and a key that is not as `ABC-123`, are refused. No workspace is made and the tracker is left alone.

## Items are not left alone (ported from Orca)

Beside the check-back on a wait of three days:

- A turn of a chat is told of its items: those In progress with no live worker and nothing to wake the bot (once per time they became so), those under Needs you (when they changed), and every fifth turn that a person starts, to put an unanswered question on an item, or to ask it again when the bot asks in chat. The notes go with the message, as the results of automations do, so no turn starts for them. What a chat was told is kept beside its status file.
- While every live worker of an item is stopped by a usage limit of its agent, the item is Waiting and says until when; it goes back In progress when one goes on. Only workers in terminals of this window are looked at.

## Workers go on after a restart (ported from Orca)

When a restart of the machine or of the daemon takes a terminal and its agent goes on in its conversation in a new one, the Dispatch of a worker follows it there (told apart by the file it reported in), and so does the run of its coordinator. For two minutes after the daemon started, a worker of the daemon before is not reported lost, so that the window has time to bring it back. An agent that is not resumed is reported as before. Not ported: offering the resume of a worker to a person, and typing Orca's continue prompt beside the one orcxide gives an interrupted turn.

## What a run of an automation waits on (ported from Orca)

An open run that stands at a permission prompt or a question, or whose agent has said nothing for ten minutes, says so in `automations runs`, and for an automation of a bot the Home Chat is told once for each wait. Differences: Orca also tells the chat that started a run by hand, which orcxide does not record, and it mails the notice; orcxide types it into the Home Chat as it does results. Work in the background of an agent is not seen, so a long silent tool counts as quiet.

## The editor of Automations can aim at a bot (ported from Orca)

The project list of the editor offers the bots too. For a bot, the workspace and session choices give way to "Runs in" and "Send results to", and the agent is the bot's. A channel or a Linear issue is still named on the bot's page; the editor keeps one that was named.

## The line that says why a past session was found (ported from Orca)

Under a session that a search found, what was said around the first word is shown as it was written, with the words marked and "You: " before what the user said; else that the match is in the session's metadata. orcxide keeps no index, so the text comes from reading the history at each search, as before. Not ported: the note that a transcript is gone, which cannot happen here.

## Where a past session is resumed (ported from Orca)

The menu of a past Claude Code or Codex session offers "Resume in New Chat" and "Resume in New Terminal". A conversation that a chat of this window holds is forked into the terminal, so that the chat keeps its own, as Orca does. Differences: Orca shows these items on the rows its native chat owns and its copy of a queued-prompt confirmation is not needed here, as a chat of orcxide keeps its queue; a click on the row resumes as before.

## The artifacts of a past Antigravity session (ported from Orca)

Its menu offers "Reveal Artifacts Folder" when the conversation has files beside its records, and shows the first of them by name in the file manager.

## Snoozing the notifications of a thread (ported from Orca)

The menu of a thread offers "Snooze" with Orca's choices and "Pick a time…". A snoozed thread is listed under "Snoozed" with when it is back, and a turn of it that ends well, or its bell, notifies nothing. What it asks, a failed turn and a message that is sent to it end the snooze. When the time comes the thread is back in the list and a notification says so. A thread that came back says "Woke" until it is opened. Differences: Orca follows requests of workers and of sub-agents one by one, which orcxide does not; a snooze is not shared with a paired phone; a second window does not know of it.

## Hooks that could not be put in or taken out

The message in the window now has "Try again", which puts in or takes out the hooks of this computer again, asks every SSH host again and, when Codex could not be told to trust them, tries that again. A failure to trust the hooks of Codex and a failure on an SSH host are said there too, a host once until "Try again". Differences from Orca: the message is a line of the sidebar, not a card with a title, a cause and the paths of the settings files to copy.

## Signing in to ZCode (ported from Orca)

The open row of ZCode in the settings of agents has "Use GLM with ZCode" with Orca's three ways to sign in. Each opens a shell on this computer with the command typed, so that nothing runs until Enter is pressed. orcxide does not see or keep the key. Verifying a sign-in needs a ZCode installation and a Z.AI or BigModel account.

## Add apps (ported from Orca)

The tools of a bot have "Add apps to <bot>": Orca's catalog of the vendors' own MCP servers with its categories, a search, the site of Datadog and Intercom, the host of a self-managed GitLab, and "Add by URL", which leads to the field for a tool. An app is added under its id and, when it wants a sign-in, offered orcxide's sign-in as any tool at a URL is. Differences from Orca: the list is part of the settings of the bot and not a dialog of its own; the connectors (GitHub, Slack, Google and the others), Composio's catalog and Webhooks are not in it; no logos; one that was added is managed in the rows of the tools above. Verifying a sign-in needs an account with the vendor.

## Issue command, Jira project and GitHub account of a project

As in Orca, a project can have a command for new workspaces of a GitHub issue (`issueCommand` in `orca.yaml`, or
"Custom GitHub issue command" in its settings), a "Default Jira project", and a "GitHub account" that its `gh` calls are
signed in with. The command runs in a split once the workspace's agent was started; a shared one is asked about first,
like a setup script. The token of a bound account is read from `gh auth token` and passed to `gh` in its environment;
when it cannot be read the call fails instead of using the ambient login. Unlike Orca: a local override is kept in
orcxide's settings, not in `.orca/issue-command`; an old `gh` is not probed for, it fails like a missing account;
projects on SSH hosts do not run the command; and the Jira choices are kept per project, not per host.

## "Explore Orcxide"

Help > Explore Orcxide is Orca's tour of the workflows (`src/renderer/src/components/feature-wall` and
`src/shared/feature-education/explore` at ff0a65441): the same five workflows and their pages, wording, set-up buttons,
keys (up and down, Ctrl+Enter, Escape) and ticks. A page is ticked once it was seen and what it asks to set up is set
up; what was seen is kept with the rest of the guidance in `education.json`.

Not as in Orca: there are no animated pictures. They are React scenes of Orca's own screens, not images that could be
copied, so "Try it out" opens the screen of orcxide that the page is about instead. "Usage" counts as done once seen,
and the tour is not offered by itself; it is opened from the menu only.

## One project on several hosts, and the default host of new worktrees

As in Orca, a repository on an SSH host that is a clone of the same repository as a project here is that project. The
two are matched by the host and path of their `origin`, whatever form the address has. Its worktrees stand under the
project in the sidebar when it is grouped by project (else under "Hosts", as before), and "New workspace" of such a
project has "Run on", to choose this computer or the host. Settings > General > "Default host for new worktrees"
chooses which the dialog opens on: "Automatic" follows the terminal that is in front, as Orca follows the active
workspace; a host where the project is not is passed over.

The "Projects" of the list and the project filter of the jump palette take the copy with its project. Orca can also
keep a checkout apart from its project, but only as a stored value that nothing in its window sets, so orcxide has no
such value. The settings of a project are those of the repository here; the copy on the host has none of its own in
orcxide. Hosts of paired Orca servers are not offered, as orcxide has none of their projects. Where two projects
here are clones of one repository, the copy on the host goes under the first.

A task, an issue or a review is worked on where a new workspace of its repository is made by default. On a host that
is its dialog, with the name filled in and the item named, which "Remove" takes off; "Run on" keeps it. A review is
fetched there and started from, the default agent is started with the address left unsent (Claude Code and Codex, the
agents orcxide starts on hosts), and the card names the item, which opens it. The link is in `host-links.json` beside
the settings and goes with the worktree. Unlike here, "Start workspace" of the Tasks page asks in that dialog first, and
a card of a host has no "Edit Details…" for further links.

"Host" under "Show properties" puts the host on a card where the list holds workspaces of more than one, as Orca does:
"Local Linux" for this computer, the name `ssh` takes for a host. Grouped by project, that is a project with a copy on
a host.

## The catalog of MCP servers

"Add a server" lists Orca's catalog (`src/shared/mcp-servers/mcp-server-catalog.ts` at ff0a65441) with its categories
and lines, over the fields that take anything else. A press adds the server by its address; the agents sign in to it
themselves. A server whose address has a part that differs from account to account is put in the fields with Orca's
default, to be looked at before it is added.

Not as in Orca: GitHub is left out, as it takes a token in a header and the servers of the settings keep none; there
are no logos (brand material) and no search. Of the rest of Orca's page, hosts other than this one are not built.

"View details" switches a server per agent and has "Turn all on" and "Turn all off"; one that is off for all is kept
with `off = true`. "Check connection" also asks a server for its tools (`tools/list`) and names them there.

The details of a server keep its headers, or the variables of one that a program starts, and sign in to one that asks
for it, in the way of a bot's tools: the values are in `mcp/.orcxide/bot-tools.json` beside the settings, which only its
owner can read, and the tokens in the keyring. An agent is handed `orcxide bot tools serve` for such a server, so that
neither reaches it. A saved value is never shown; replacing or removing one asks first.

"In your agents" lists, as Orca does, the servers that each agent keeps in its own files for the user (Claude Code,
Codex, OpenCode, Gemini CLI, Copilot, Pi, Grok, Cursor, Droid, Amp, Antigravity, Muse, ZCode), one row for each name
and definition; an entry that orcxide could not run as its agent does is not listed. "Move to orcxide" and "Move all"
add the server, values and all, and then remove it from the files of Claude Code and Codex, the agents that are given
it again, after copying each file to `<name>.bak`. They ask first, naming the files. Copies of other agents stay, and
their servers can only be copied. A repository's `.mcp.json` is listed with the project. Not as in Orca, which splices
the text, Claude Code's file is written again as a whole: the keys keep their order and are indented by two spaces.

After a change the page has "Restart N idle sessions" for the chats in terminals that have nothing at stake, as the
idle sweep judges it: their agents are started again in their conversations. Not as in Orca, chats over the protocol
and chats that are at work are not offered. A project's settings list its MCP files ("MCP configs") and add an empty
`.mcp.json` where there is none; a file that is there is never written over.

## The unified sidebar

The experimental "Unified sidebar" (off at first, as in Orca) replaces the list of projects and the Threads section
with one list, and puts "New" and a "View" menu above it: "Show" (threads alone, or with workspaces) and "Group by"
(Project, Agent status, None). Under a heading six threads are listed before "Show more"; one that asks, failed, is
unread or is in front is never left behind it. "Done" is folded at the bottom.

"New" opens a start page: a first message, the project or Home, and "Last workspace" or "New workspace". The latter is
chosen while workspaces are listed, as in Orca, and the default agent is started with the message.

As in Orca, snoozed threads wait under "Snoozed", the row of a thread names the pull request of its workspace, and
"View" also offers what the list holds: with threads alone, the parts of a row ("Thread display", "PR/MR") and "Plain
terminals"; with workspaces, "Plain terminals" and "Closed threads". As in Orca, a closed thread is then listed beside
its workspace only when asked for; one that woke or is unread is listed anyway. A plain terminal is one of this window
that runs no agent.

The start page chooses the agent, its model, the branch a new workspace starts from ("Start from") and files, whose
paths follow the message. "New chats start in" under Experimental says which of "Last workspace" and "New workspace" the
page opens on; until it is set, that follows the list, as in Orca.

Not as in Orca: the choices are lists on the page instead of the chips of its composer, the model is one of those known
beforehand, with no effort, and "Start from" offers branches only (an issue or a pull request starts from the tasks).

## The notice of a blocked clipboard write

When a program asks to write the clipboard with OSC 52 while "Allow clipboard writes (OSC 52)" is off, a card says so
once a session, for 12 seconds, as Orca's toast does. "Open Setting" opens the Terminal settings with the search filled
with the name of the setting, where Orca clears the search and scrolls to the row. Orca's second toast, of a copy that
could not be confirmed, has no counterpart: the clipboard of GPUI reports no failure.

## The notice of equal splits

As in Orca, who used orcxide before panes shared the space equally is told so once, at the next split or closed pane
in the terminal interface, with "Turn off". Who had projects when the window first started with this counts as such;
a new profile is told nothing. The card has no drawing of a pane.

## Jump to top of the workspace list

As in Orca, a hard scroll upward in a long list of workspaces offers "Jump to top" over it, for 2.6 seconds after the
last such scroll, with Orca's limits. Only the wheel and the touchpad are read: the list has no scrollbar to drag, so
Orca's second measure, the speed of a dragged scrollbar, has nothing to measure.

## The new agent loader

"New agent loader" under Experimental draws an agent at work as Orca's braille dots: its twenty steps on a clock of
12 a second, with the changing dots half lit in between. It takes the place of the mark of a working agent on cards,
rows and lists. Orca's pulsing dot for marks under 8 px has no counterpart, as orcxide has no such mark for work.

## Moving a tab to another workspace

As in Orca, a tab that is dragged onto a workspace in the sidebar moves there with what runs in it. Tabs of a host over
SSH and tabs of the workspace of a bot stay where they are, and so does a file that is open in the target already.
Holding it over a workspace for 350 ms opens that one, so the tab can be put in its place there, and the former one
comes back when the tab is let go elsewhere. "Move to Workspace…" in the menu of a tab lists the workspaces that would
take it, those last busy first. A page of the browser moves the same ways, from the row of tabs over it: it stays open
and is the other workspace's from then on. A page held over the card of a workspace opens that one after 350 ms, as a
tab does, and is dropped on the card, on a tab or into what the workspace shows. As in Orca, it stays on its host: a
page of a workspace on an SSH host goes to the other directories of that host, from the menu or onto their rows, and to
none of this computer. A row of a host opens under a held page only when a terminal is on it already, as hovering is not
to start a shell on a host. Differences from Orca: the list is the one of the palette, and nothing is dragged into a
workspace that another window shows. The program
that runs in a moved tab keeps the directory it was started in.

## The page of an automation

As in Orca, pressing an automation opens its page: whether it is active, a notice when its last run failed, the last
and the next run and the estimated spend, the prompt, how it is scheduled and run, and its newest runs, from which one
run or the whole history is opened. Deleting from there asks first, as from the list. Differences from Orca: the spend
is summed from the runs that reported a price, a model without one leaves a "+" behind the sum, "Copy URL" of a webhook
stays in the menu of the list, and there is no notice about SSH hosts, as automations of orcxide do not run on them.

## The columns of the list of GitHub

As in Orca, a row of the list says who opened the item, that it is a draft, and its labels; who an issue is assigned
to and who reviews a pull request; whether an issue is open; and when it last changed. Assignees, reviewers and the
state of an issue are changed from the row, with the same questions as in the page of the item. As in Orca, people are
pictured, three assignees or the first who reviews, with how many more there are, and their initials until the picture
is there; the menu pictures them too, and their names are in the tooltip. "Close as duplicate" in a row opens the page
of the issue with its search for the other one, which differs from Orca.

A list of GitHub has a heading line over its columns, with Orca's names and order. As in Orca, a pull request says in the
column "Merge" where it stands, and the menu there enables or disables auto-merge, merges it in one of the three ways
after a question, or opens it on GitHub. The list is not told the ways the repository allows, its merge queue or the
rights of the account: all three ways are offered, and GitHub refuses what it does not allow. Pull requests, issues and
runs share one list here where Orca shows one kind at a time, so "Reviewers", "Checks" and "Merge" are there when pull
requests are listed, "Status" when issues are, and the column of people is "Assignees / Reviewers" for both. A list of
GitLab has Orca's heading too, "ID", "Title", "Type / State" and "Updated", with `!` before the number of a merge
request.

## A local base that cannot be updated for want of history

As in Orca, a new workspace of a shallow clone whose local base cannot be updated says so, and offers to download the
history (`git fetch --unshallow origin`, in a new tab of the workspace) or to stop updating local bases.

## A local base with commits of its own

As in Orca, when a new workspace starts from `origin` and the local base has commits that `origin` does not, a card
says how many, with "Sync" and "Stop checking". "Sync" saves them on a new branch (`main-backup`) and moves the base to
where `origin` has it; "Undo" moves it back, and the backup branch stays. Nothing is moved that has moved since the
commits were counted, or that is checked out or being rebased, and no hook of the repository runs. It is not asked
about first, as nothing is lost. Differences from Orca: the move is `git branch -f` after a check of where the branch
is, not one `git update-ref` transaction, so a commit made to it in the instant between is only held by the reflog;
Orca's "Check again" after an answer that was lost is not there; and a workspace on an SSH host is told of it without
"Sync".

## The preview in the card of a terminal link

As in Orca, the card of a web address that was pressed in a terminal also says where it leads: the preview of the
page, or the issue or pull request of GitHub, as the cards of chat messages do, and under the same setting ("Link
previews").

## The preview of a HTML file

As in Orca, "Preview" of a HTML file opens the file, as it is saved, in a tab of the in-app browser: a live page that
runs its scripts, follows its links and takes a find and a zoom. A tab of the workspace that shows the file already is
brought forward instead, without loading it again. Differences from Orca: there is no preview of a file on a host. The
still picture of the page that stood here before is gone.

## The line over a pane

The pane of an agent is not headed "Terminal": it shows, in the order of Orca's `resolvePaneHeaderTitle`, the name
the user gave the pane, the task of a worker, the name of the conversation, the title made from its prompt, or the name
of the agent, with the agent beside it where the title does not name it. A terminal agent names its conversation in the
title of its terminal; the last such name stays when the title goes back to its status.

Differences from Orca: the task of a worker heads its terminal until the terminal is given another, not only while the
prompt is that of the dispatch; the name of a past conversation is not looked up in the history; and in place of the
logo of the agent, which orcxide does not carry, stands the badge it gives that agent elsewhere.

## What hooks say in a chat

As in Orca: a Stop hook that sends the agent back to work is one quiet line, "Hook: …", with the longer words on a
click, and a warning of Claude Code in a structured chat says what a hook blocked or stopped without the copy of the
prompt. A hook that only fails stays out of the chat, as in Orca's structured chats.

## Editing a server, and where it is on

"View details" of a server of orcxide edits its name, and its command and arguments or its URL, as Orca's page does.
Saved headers, variables and a sign-in go with a new name. They never go to another destination: with saved values,
another command or another host is refused until they are removed, and a new URL ends a sign-in after a question.

Which workspaces get a server is chosen by repository and folder, not by worktree, with "Workspaces added later", as
in Orca. `directories` are the only ones that get it, `except_directories` those that do not get one that every new one
gets, and `only_directories` means that even an empty `directories` is the whole choice. A linked worktree counts as
the repository that its `.git` file names. An older entry that names a worktree still holds for what is under it.

A paste in "Add a server" is read as that of a bot's tools: a URL, a start command, a `claude mcp add` or
`codex mcp add` line or a config, several of them at once, with the values of their headers and variables. The values
go beside the settings, never into them. Orca's editor shows a row for each field of the one server before it is
added; here the pasted text is what is added, with fields for its name and for more headers or variables.

As in Orca, opening the page checks every server that is on, which starts the programs of those that are started. A
row offers "Sign in" where a sign-in is wanted and "Enter key" where the server refuses and has none, and adding one
server with a URL starts its sign-in in the browser when it asks for one.

The catalog of "Add a server" is Orca's: GitHub, Linear and the apps that bots are offered, with a search, the sites
of Datadog and Intercom, the address of a GitLab, and "Manage" on one that is added. GitHub is put in the fields with
an `Authorization` header, and "Bearer " is put before a token that is typed alone, at its own address only.

## Where skills are found

As in Orca, skills are looked for in the folders of every agent that has its own, in the home directory and in the
repository, and in Codex's plugin cache: up to four directories deep, nine for plugins, following links, and one
`SKILL.md` that is reached twice is one skill. Only one of the user's own can be deleted, not one of a repository, a
plugin or an agent; the question names the links that would lead nowhere. `skill add` and `skill remove` keep to the
three folders that skills are installed into. Not as in Orca: the skills of Claude Code's and Antigravity's plugins are
not listed yet, and the filters are rows of chips rather than tabs and a menu.

The skills that orcxide brings are also linked, as in Orca, from `.agents/skills` into the folder of each agent that
does not read that one (Cursor, Grok, Kiro and others) and is on the computer. What is there already stays.

The settings of a project list the servers of orcxide, each with "On in this repo" and whether that is inherited, as
in Orca, with "Manage global" and the project's own files. Not as in Orca yet: signing in and adding a server for one
repository from there.

## Numbers and money follow the language

Token counts and amounts of the usage and rate views are written with the separators and the place of the currency
sign that `Intl.NumberFormat` gives each language, as Orca's `usage-formatters.ts` gets from `toLocaleString`. A small
table in `i18n.rs` holds them; an ICU library for ten languages and one currency was not worth its size. Percentages
and byte sizes are written as before.

The test that looks for untranslated texts now reads a file as far as its module of tests, not as far as the first
item that only tests use, so what stands after such an item is checked too.

## Stopping an agent with Esc

As in Orca, Esc in the message box stops a working agent on the second press within two seconds, and a setting
("Stop with Esc": Press twice, Press once, Do nothing) says otherwise. The Stop button takes one press. The words
"Press Esc again to stop" stand above the box, where Orca floats a toast.

## "★ Insight" of Claude Code

As in Orca, the lines between the rules that an output style of Claude Code draws around an insight are a callout
headed "Insight". Difference: while the reply is still arriving, the insight is shown as written until its closing
rule comes, where Orca draws the callout as it grows.

## "Used the browser" in a run of calls

As in Orca, commands that drive the browser read as "Used the browser", and a run of them has a "Show" button.
A call that is not folded into a run has the button too. It shows the browser of the workspace, on the page of the
newest call that named one with `--page`. Differences: without `--page` it is the tab the browser shows, which is the
one the agent drove last unless the user has turned to another since; and the button also stands where the browser or
the page has since been closed.

## Continue after a reply that was cut off

As in Orca, the line that says the agent stopped in the middle of a reply has a "Continue" button, which tells the
agent to check its last step and carry on. Orca's words to the agent name the restart of Orca; here the process of the
agent ended, so they say only that the reply was cut off.

## The record of an answered permission

As in Orca, an answer given on the card of a permission request stays in the conversation as a quiet line ("You allowed
…", "You denied …", with what was typed instead), which opens to the command. It is kept beside the status of the pane,
in the runtime directory, so it lasts as long as that does. Differences: an answer given in the terminal is not
recorded, and Orca also records who else answered.

## Thumbnails of attached pictures

As in Orca, a picture that waits to be sent shows itself in its chip, and a press shows it large.

## Mermaid in chats

As in Orca, a `mermaid` block of a reply is drawn, and a press shows it large. It is drawn by `mmdc` as in the preview
of a Markdown file; without that program the block says what is wrong above its source.

## Quick commands in the menu of a chat

As in Orca, the menu of a chat has the saved commands of its project, each run in a new tab, and adding one.

## Send and voice buttons of the message box

As in Orca, the message box has a Send button, in whose place Stop stands while the agent works and nothing is written,
and a microphone where voice dictation is on. While Ctrl is held over a draft of a working agent, Send says "Steer" or
"Queue", and a press does that.

## History of workspaces that are gone

As in Orca, turning on "Delete Claude Code and Codex chats with workspaces" asks first, then deletes the chats of
workspaces that no longer exist, and the row says what the Codex history takes. What counts as gone is Orca's rule: the
chat ran only in one directory that was directly in `<workspaces>/<project>` and is not there; the parent is there, is
not a checkout, and nothing listed is in the directory. Unlike Orca, the question names the chats, and only those are
deleted; and orcxide keeps no chats of its own to delete beside these.

While the switch is on, the chats are looked for again when the window starts and every six hours, as Orca's cleanup
runs do, so that a workspace deleted outside of orcxide is noticed. **Not as Orca:** Orca deletes what it finds.
orcxide shows a card with the number; "Review…" names the chats and asks, and what is deleted is what was named and
is still of a workspace that is gone. What was put away or cancelled is not told of again until orcxide starts anew.

## Drafts of the message boxes

As in Orca, what is written and not sent in a message box, with its attached files, is kept over a restart, and over a
closing of the chat. It is kept in the layout by the session of the pane, as the waiting messages are, so it comes back
where the daemon runs. An attached picture that orcxide wrote for a paste is kept by its path only.

## The list of models is searched

As in Orca, the button of the model opens a list that is searched by typing, matched as Orca matches: separators read
alike and every word is wanted. In the lists that Claude Code and Codex give of their models, those that a newer one of
their family has replaced stand under "More models", by Orca's rules; an alias of a model that is listed by its full id
shows only while it is in use or searched for. Unlike Orca, the lists of a chat that runs in the terminal are not
folded (they hold the current aliases only), and there is no offer to update the CLI for a newer model, as orcxide lists
what the agent offers.

- As in Orca, models that only a newer command line runs stand greyed at the top of the list, under "Requires Claude
  2.1.290+" or the like, with Update, Copy or Open as the update of that command line allows. It shows while the
  update check knows of a newer version that has the model, so not with that check off. **Not as Orca:** the list of
  which version runs which model is Orca's as of 219953a35ee6 and is kept in the program, not fetched; a release
  that lags behind on the chosen channel is not spoken of; and Codex shows it only in a structured chat.

## Bots: what orcxide typed in a bot's chat

As in Orca, the chat of a bot does not show what orcxide typed to it as the owner's words: that it was just created,
what an item, a wait, a retry or GitHub asked for, a handover and an automation's prompt each show as a line, or are
left out; consecutive news fold into "N updates". A turn that nobody asked for and that ends in `NO_REPLY` is hidden,
and one that was asked for and only says that shows "Nothing to report".

- **Not as Orca:** Orca keeps with each message who sent it; orcxide tells by the words. An automation that was since
  edited or removed leaves its old prompts looking like the owner's. Only `NO_REPLY` on a line of its own is taken
  out.
- Not verified: the chats of a real agent over days.

## Bots: the Connectors page of the right sidebar

As in Orca, the right sidebar of a bot's home has "Connectors" after "Home": Google, the tools and apps of the bot,
GitHub and the webhooks, with the number of tools that wait to be signed in to on its tab.

- **Not as Orca:** the count is only of tools that are signed out or lost.

## Bots: the fields of groups and items

As in Orca, the message of a group and the comment on an item are fields of several lines that Enter sends and
Shift+Enter breaks, what is written is kept until it is sent (`bots.drafts.json` beside the homes), and at an "@" in
a group the names of its bots are offered.

- As in Orca, both take what is dictated, with a microphone beside them where voice dictation is on, and a pasted
  picture or file goes with what is sent.
- **Not as Orca:** Orca's fields are the composer of its chat, with pills in the text for a mention or a pasted
  picture. The message box of orcxide's chats has none either; here an attached file stands as a name below.

## Bots: the card over an item, and the keys of an open one

As in Orca, the pointer over a folded row of the items shows a card with its title and what is asked, waited for or
described, and an option of the first question can be picked there. In an open item a digit picks the option of that
number (the one after the last goes to the comment box), and Ctrl with the up and down arrows walks the options and
the comment box.

- **Not as Orca:** each question is answered as it is picked, in the card as in the item; Orca sends the answers of
  several questions together. The card has no star on the recommended option but says "Recommended".
- Not verified: the card under a real pointer.

## The Activity page of a chat's workers

As in Orca, where the agent of a chat that is not a bot's started workers, the right sidebar has "Activity": the open
workers, with Stop (which asks first), and the last 50 that ended; a press shows a worker's terminal.

A row shows how long the worker has taken and, while it is at work, its last progress note; its agent, progress and
result are in the card under the pointer.

- **Not as Orca:** the card is plain text, without the chat, the workspace and the branch; and a worker whose terminal
  is closed cannot be opened.

## Bots: a look around is kept as a chat

As in Orca, a look is a conversation of the bot's home that is kept, so that "Chats" lists it, with its last words and
a usage limit that stopped it.

- As in Orca, the chat of a look that its usage limit stopped is closed (taken off "Chats", its record kept) once a
  later look finished or hit the limit. One that is open in a tab, that a group uses, or whose record was written
  more than a minute after the look ended stays: somebody went on in it. It is closed only once, so one that is
  brought back stays.
- **Not as Orca:** a look that its usage limit stopped is not recorded as done when its chat is continued: the chat
  has no way to leave suggestions then, and a look recorded as done would replace the list with nothing. Looks made
  before this did not keep which chat they are, and are left.
- Not verified: that a real Claude keeps the name "Look around" and a real Codex lists the thread.

## Bots: items with news

As in Orca, an item that anyone but the owner changed since the list was last looked at has a dot and stands first in
its group; the dots stay while the list is open. The mark is kept with the items, for each bot.

- **Not as Orca:** the marks are by the second, not by the number of an event.

## Bots: the first screen of a new bot

As in Orca, the Home Chat of a bot that has not answered its first message shows who it is, the steps "Create bot",
"Start <agent>" and "First message", "Try again" and the sign-in where the turn failed, and a row for each thing it
reads with a command it has (projects, GitHub, Linear, workspaces, MCP servers).

- **Not as Orca:** a failure is told by the status of the chat (done or failed without a word), "Details" shows the
  last error that the agent recorded (nothing where it recorded none), and there is no offer to install the agent:
  Orca's installs a copy that it keeps and updates itself, which orcxide does not, and a bot is made here only with an
  agent that is installed. One whose agent is gone later is told so when it is opened, and the menu of a new tab has
  "Install <agent>". A bot made for a workspace goes straight to its chat.
- Not verified: with a real agent, both the steps and the counts.

## A sub-agent's own chat (ported from Orca)

- A row of a sub-agent no longer unfolds its steps in the conversation: it opens to what the sub-agent is doing, or
  what came of it, with "Open". Its own view fills the chat where the conversation and the message box were: back to
  whoever started it, a switcher over every sub-agent (those that one started are listed under it), its state, Stop
  and Close, and a line that says it is read-only. Escape goes back.
- Stop is offered where the client of a structured chat of Claude Code has been told the sub-agent's task
  (`task_started`), and sends `stop_task`. As in Orca it asks nothing first: the transcript stays.
- A permission or question card that waits is shown in this view too, whoever asked. Orca draws it there only when
  the open sub-agent asked, and says "Main agent needs you" otherwise; orcxide does not know who asked.
- Not from Orca: its clock, the role and model chips, and a path of every ancestor (Back goes one up). The last 100
  steps are read, as before.

## Steering an agent over ACP during a turn (ported from Orca)

- Words that reach such a chat while its agent works join the turn where the agent takes them: `_session/steering`
  of Copilot, OMP, OpenCode, Kilo and MiMo Code when they say they have it; `session/steer` of CodeBuddy, found by
  asking with no words; `/steer` of Hermes when it lists the command; a second prompt of Antigravity. Every other
  agent is given them when the turn ends, as before.
- As in Orca, a refusal cancels the turn and sends them as the next one, except for OpenCode, Kilo and MiMo Code,
  where they wait; what may or may not have arrived is not sent again, and the chat says so.
- Not from Orca: where an agent answers `promptRequired` the words wait for the end of the turn, without Orca's
  cancel after 1.5 seconds of a turn that does not end.

## Questions of Codex that do not wait (ported from Orca)

- What `request_user_input_async` asked stands on a card while the message box stays usable, until the user's next
  message or an interrupted turn. Submit sends a message that quotes each answered question, which waits for the end
  of the turn where follow-ups do; Skip puts the questions away, kept beside the tab's status.
- They are read from the conversation that Codex writes, in terminal and structured chats alike.
- Not from Orca: after a queued answer is deleted the card comes back only when the conversation is next written;
  nothing is read out to a screen reader; other chats and the sidebar do not mark such a question.

## Custom CLI agents (ported from Orca)

- **Add agent** in Settings → Agents writes `[[agents.custom]]`: name, id, command and arguments, variables, how the
  first prompt is passed (pasted, an argument, after a flag), what it is detected and recognised by, and how it tells
  its status (nothing, OSC 7501, the hooks of Claude Code as a plugin, Pi's extension). The presets, the limit of 32
  and the wording are Orca's. A command without a status preset is what was there before.
- As in Orca, an agent is offered while what it is detected by is installed. Its tab keeps its own id, so no account,
  model or bot setting of a built-in agent applies to it.
- OSC 7501 is read from every terminal and the question whether it is taken is answered. It sets the status where
  no hook has just spoken (see below). Its message is what the notification says, and a part of the program (a record
  with an `id`) that works or waits is listed as a subagent, by its title or message.
- **Not as Orca:** removing one asks first, naming its command and variables. The form is on the page, not in a
  dialog. The HTTP status webhook is left out (orcxide opens no port). The extension written into a Pi-like agent's own directory is removed only when the status hooks are
  turned off, not with the agent.
- As in Orca, both kinds take an "Icon URL (optional)": an `https` address, read with `curl` as the pictures of
  comments are, or an SVG written into the address as base64. It is kept as `icon`, and stands on the agent's row,
  its tabs and its threads. **Not as Orca:** an SVG that names other pictures is not drawn, and there is no switch to
  draw one in the color of the text.
- Not verified: with a real Claude Code profile (that `CLAUDE_CODE_PLUGIN_DIRS` loads the plugin), a Pi-like agent,
  or a program that reports by OSC 7501.

## Custom ACP agents (ported from Orca)

- `[[agents.acp]]` adds a program that speaks the Agent Client Protocol, from the "Chat UI (ACP)" side of **Add
  agent**. It is offered while its program is there and always opens as a chat, whatever new agents open as. In full
  access its own flags are added and its requests are allowed; else they are asked one by one.
- What the protocol of orcxide needs of an agent of the catalog, it takes from `acp/specs.rs`; for one of the user
  only its sign-in command comes from the configuration (`orcxide acp` reads it), and its variables from the
  terminal it is started in.
- Bots stay with the agents of the catalog: what a bot needs is not known of one of the user.
- As in Orca, "Test connection" starts the program of the form once, in an empty folder, for at most 20 seconds:
  it shows the agent's name and version and its ways of signing in, from which variables and the sign-in command can
  be taken over. A conversation is made, and models and commands counted, only where the agent can delete it again.
  Orca also tries DeepSeek Harness with a patch that keeps its conversation apart; here it is asked as any other.
- **Official ACP Registry** lists what the registry has for this machine. An entry is installed from a build with
  a checksum, else from its npm package (`npm install --global --prefix`), else its Python one (`uv tool install`),
  each pinned to one version, into `$XDG_DATA_HOME/orcxide/acp-agents/<id>/<version>`. A build is downloaded with
  `curl` over https alone, checked against the SHA-256 of the registry or of the `.sha256` file beside it, and left
  out when there is neither. It is unpacked apart, and its program has to be inside what was unpacked. An agent of
  the catalog is shown as built in. Updating keeps the name, the sign-in command, the flags and the variables, and
  leaves the older version on the disk until the agent is removed.
- Removing one that came from the registry names the folder and deletes it; two agents of the same entry keep it
  until the last goes.
- **Not as Orca:** removing one asks first. Left out: the icon of a registry entry (it is drawn in the color of the text, which is not built), standing instructions of a
  folder, which Orca writes into `AGENTS.md` for its bots (bots here are agents of the catalog). The list of past
  conversations does not look for theirs, and Orca's session history has no rows of them either.
- As in Orca, "Agent-enforced ACP permission mode IDs" (Ask, Accept edits, Approve for me, Full access; Ask is
  needed when any is given) hold such an agent to the permissions itself: the chat sets the mode after opening the
  conversation and sends nothing before, adds no full access arguments and answers no request for the user. Without
  a mode for the chosen permissions, or when the agent does not take it, the conversation ends with the reason. With
  "the agent's own settings" no mode is set. **Not as Orca:** the mode is not set again when the permissions change
  while the chat runs.
- Not verified: with a real agent, also going on with its conversation after a restart; with the real registry and
  what `npm`, `uv`, `tar` and `unzip` do with its entries (the tests stand in for them).

## Accounts share history and settings (ported from Orca)

An account that orcxide made (not a folder of the user's named in the configuration) shares with the agent's usual
folder, as Orca does: for Claude Code the history folders and `history.jsonl` are links into `~/.claude`, the
settings and the chosen keys of `.claude.json` are copied, and skills, commands, plugins and memory are linked or
copied; for Codex the sessions and databases are those of `~/.codex` (the switch "Share Codex history across
accounts", on by default) and `config.toml` is copied. It happens when an account is added, when the window starts
and before an agent of an account starts. Sign-ins, keys and settings that name another host or provider are never
copied, and the usual folder is only added to, never rewritten.

Where this differs from Orca, it is so that nothing is moved, deleted or overwritten unasked:

- Orca moves the history of an account into the usual folder before it links. orcxide links only where the account
  holds nothing (no file, an empty file or an empty folder). An account with history of its own keeps it, and the
  settings say so.
- At the first copy into an account that already has settings, its values stay and only what it lacks is added. From
  then on an entry is copied when the user changes it, as in Orca.
- `config.toml` follows the same rule, where Orca writes the whole file anew and writes changes of the account back
  into `~/.codex`.
- An account's copy that cannot be read is left as it is.

A list of sessions shows a shared session once, and resuming it uses the account that new sessions use.

## Why a run was skipped (ported from Orca)

A run that its check skipped keeps what the check gave: the exit code, whether it ran out of time, and the newest 4000
characters of each of what it printed. The history shows "Exit 3 · the last error line" under "Precheck skipped", and
the page of the run shows the reason and the output. A run of a bot that is paused says so. The reason is stored in the
language of the run. What the check started is stopped with it when it runs out of time.

## Repeated skips are one run (ported from Orca)

A run that nothing could start, for the same reason and in the same way as the run before it, is counted into that run:
"3 times, most recently …". This covers missed runs, runs of a paused bot and runs that failed to start (Orca records
the last two as "Unavailable", which orcxide does not have). Runs the user started, and runs that their check skipped,
stay apart, as in Orca.

## The keys of the page of Automations (ported from Orca)

In the search of the list, Up and Down move along the rows and Enter opens the one they are on. Among runs the same keys
work while no field has the focus. Escape clears a search, then leaves its field, then goes back a level (run, runs,
page of an automation, list), and then leaves the page.

## Back and Forward over pages (ported from Orca)

Back and Forward go through the Tasks, Automations, Artifacts and Skills pages and the start page as well as the
workspaces, and a page that is closed is left behind. As in Orca, the runs of an automation or of all, and one run,
are places of their own, and so is each issue, pull request or merge request that is open on the Tasks page. Going up
by hand steps back so that Forward still leads there. The editor of an automation is not a place. Differences from
Orca: the tab of a pull request that was open is not kept, and leaving an issue of Linear by Back saves or asks about
what was typed as its own "Back" does.

## Agent status hooks of one agent (ported from Orca)

While "Agent status hooks" is on, a chevron beside it lists the installed agents that have hooks, each with a switch.
Turning one off takes its hooks out (`agents.status_hooks_off`), and turning the switch for all off or on sets every
agent again. As in Orca, the switch shows what is in the files of the agent: an agent is taken to have hooks when one
of its files names orcxide's script or directory, or is a file of orcxide's own. It does not check that every event is
there.

## "Live agent status is on" (ported from Orca)

The card is shown once, to who has an installed agent that is given hooks, with "Settings › Agents", "Turn off" and
"Got it". It counts as said when it is shown, answered or not. Those who used orcxide before it see it once too.

## "Enable orchestration" in the floating terminal (ported from Orca)

The card stands at the bottom right of the floating terminal until it is dismissed, or the orchestration skill and the
`orcxide` command are both there. "Enable" opens a dialog that installs the skill and says which agents have it.

## The usage shown is that of the selected account (ported from Orca)

The status bar shows the figures of the account that new sessions use, and asks for them while its card is closed. The
card begins with that account; the others follow under their names.

## Accounts on the usage card (ported from Orca)

The card of Claude and of Codex lists the accounts with the figures of each, marks the one that new sessions use, and a
press on another one selects it. "Manage Accounts…" opens the Accounts settings. A session that already runs keeps its
account. The card of a chat stays that of the chat's account.

## Naming an account on the command line (ported from Orca)

`account list` says the e-mail address each account is signed in with, and `account select` takes a name or an address,
in any case. An address shared by several accounts is refused with their names, as Orca refuses it with their ids.

## The list of accounts in the settings (ported from Orca)

Each account says what it has used, rows of added accounts are dragged into another order, which is that of
`[[agents.accounts]]` in the file, and the search of the settings finds an account by its name or e-mail address.

## The Overview of Stats (ported from Orca)

Below the four figures: the tokens of each of the last 42 days, the mix of new input, output and cache, and a row for
each provider with its state, most used model and project, figures and share. A day before what the chosen range read
is drawn dashed.

## The chart of daily usage (ported from Orca)

A part of a bar says its day and count under the pointer, and a press on a kind in the legend leaves it out; the last
one shown stays. The scope and range of the page are kept in the settings (`usage_history.scope` and `.range`).

## The card of every provider (ported from Orca)

A press on the usage in the status bar opens one card with a row for each provider; a row opens its details, from which
"‹ Usage" goes back. While no agent with usage is installed and no account or key is there, the status bar offers
"Configure usage tracking", which opens the Accounts settings, until it is hidden.

## A turn of Claude Code that leaves work running (ported from Orca)

When the hook that ends a turn lists shells or monitors that still run, the agent stays at work and its row in the
workspace card says what it monitors, so nothing tells that it is done until a later turn ends with none. Ambient
monitors of artifacts and a worker's wait for its messages do not count. As in Orca, such a tab has the mark of
monitoring in place of that of work, on the tab, in the workspace card, the activity list, the threads and the agent
dashboard, and they say "Monitoring background tasks"; the name of the shell or monitor stands in the workspace card.
Not as in Orca yet: the rows of bots keep the mark of work, and an ambient shell that never ends holds the agent until
its next turn.

## A worker that waits is told on its coordinator's thread (ported from Orca)

In the unified sidebar the thread of an agent whose worker asks something or waits to be allowed stands with those that
need you. The worker is answered from its row under the agent in the workspace card, or from the chat of the coordinator.
As in Orca, a press on the thread opens the coordinator, and its menu has "Open worker · <name>" for each worker that
waits.

## The sign-in of the CLI itself (ported from Orca)

The "System default" row of an agent's accounts says whose sign-in it is: signed out, kept also as an account, or not
kept. "Sign in" or "Add to orcxide" there opens the form that adds an account, whose sign-in leaves that of the CLI as
it is. It is told as kept when an account was signed in with the same address and organization.

## Switching accounts automatically (after Orca)

- "Switch accounts automatically" is off by default. While it is on and the selected account of Claude Code or Codex
  has reached the limit of its session, week or month with nothing paying for more, the first account of the list that is
  not paused, is signed in and has usage left is selected, and the sidebar says so. The order of the accounts is their
  priority.
- Only a saved account is left for another: the sign-in of the CLI itself is neither left nor chosen.
- After a switch, by hand or automatic, the agents that run in terminals follow, as Orca has it: a choice "Running
  Claude terminals" ("Restart idle sessions", the default, "Always restart", "Never restart"). An idle one is stopped
  and started again with its conversation under the new account; the others are asked about, and the question says
  what a restart loses (Orca says so in a notice with "Restart now"; here nothing is lost without the answer). Unlike
  Orca, "Always restart" never restarts one with something typed and not sent. Codex has no setting: every restart of
  it is asked about. A stopped (sleeping) agent goes on under the new account when shown. After an automatic switch,
  a turn that the limit cut off is told to go on as it starts.
- An account that reached its limit is passed over until the limit resets, or for 5 hours when that is not said, as
  Orca's `accountCooldowns`; choosing it by hand ends that.
- As in Orca, "Switch account" on the card of a usage limit lists the accounts of the chat's agent, with "Manage
  Accounts…", and is "Add account…" where there is only the usual sign-in. The chat goes on under the chosen one at
  once, and it is selected.
- Not moved: agents typed into a shell, chats over the protocol that have no conversation on disk, and agents on SSH
  hosts, which take no account. A switch made with `orcxide account select` is not yet followed by a window that runs.

## The setup and the default tabs of a worker's new worktree have terminals (ported from Orca)

- `worker-start` with `--worktree new-child` or `new-top-level` runs the setup script in a "Setup" terminal and opens
  the default tabs of the project, each with a tab in the open window, without going there. The agent starts at once, or
  after the setup has ended where the project says `wait-for-setup`; a setup that failed then is told in the reply, and
  the worker still starts.
- A script that nobody accepted does not run, and default tabs that have a command are not opened then, as for an
  automation that makes a workspace.
- The setup says how it ended in a file beside the records of the agents, which the daemon's directory takes with it.
- As in Orca, `orcxide worktree create` does the same: its setup runs in a terminal and the default tabs open. It waits
  for the setup only where `--agent` follows and the project says `wait-for-setup`.

## What was opened for a worker, or by it, closes with it (ported from Orca)

- The setup terminal and the default tabs that `worker-start` opened, and the terminals that the worker's agent makes
  with `terminal create` or `terminal split` without `--keep-open`, are closed when the worker is: released, by itself
  or not, or stopped. A setup that still runs becomes an ordinary terminal; a failed one stays open until a
  `--retry-of` starts.
- `worker-stop`, `worker-release` and the chat's Stop name those terminals before they end what runs in them. Where the
  worker's own terminal was closed by hand, `worker-release` closes what is left.
- **Not as Orca:** a follow-up in the terminal of a finished worker does not make that terminal close by itself, so what
  was bound stays as long as it does.

## The strip of a terminal that closes with a worker (ported from Orca)

- Such a terminal says "Closes with <the worker's tab>", then "<name> finished · closes in m:ss", with "Keep open",
  which leaves it as an ordinary terminal. The name goes to the worker's tab while it has one, and is "its worker"
  otherwise. A setup that runs or failed shows nothing.
- The mark of the worker's agent stands before its name while a tab has it. **Not as Orca:** not once that tab is gone.

## A worker in a new worktree is kept open (ported from Orca)

A worker that `worker-start` gave a new worktree stays after it finishes, and its reply says so, unless the chat of a
bot is at the head of who started it. With it stay its setup terminal, default tabs and what its agent made.

## MCP servers of plugins

A plugin can add up to 16 servers, as Orca's `contributes.mcpServers`: `[[mcp_servers]]` in its `plugin.toml` with a
`name` and either a `url` or a `command` with `args` and `env`. There are no headers, as a plugin is public. A plugin
with a server needs the same approval as one with commands, and an update that adds or changes a server asks again.

The page lists them under "From plugins". Only their agents, workspaces and sign-in change there; they are not edited,
given keys or removed. A name that a server of the user has is left to it, and the plugin's gets `-2`. As in Orca, a
plugin whose file changed goes on giving the servers that were agreed to until it is agreed to again, and one that is
turned off gives none.

Differences from Orca, which writes them into the host's list: they are never written into the settings. Their names
and switches are in `mcp/.orcxide/plugin-servers.json`, and their variables and sign-ins in `mcp/plugins`, apart from
those of the user's servers. Both stay while a plugin is off or removed, so that nothing is lost without a question;
they are used again when a plugin of that name offers the server again, at the same destination only. A list of
servers that the administrator fixes gets none from plugins.

## One process of a command server for every agent

"Share one process across agents" in the details of a server that a command starts is off at first, as in Orca
(`shared_process = true`). An agent is then handed `orcxide mcp shared`, which carries what it says over a Unix socket
in the runtime directory to `orcxide mcp host`, the only client of the server. As in Orca, the host introduces each
agent with what the server said of itself, keeps the ids of their calls apart, sends progress, resource updates and
log lines to those they are for, subscribes to a resource once, and ends the server with the last agent. The server
runs in the home directory.

Orca serves this over HTTP on a port of the loopback interface; orcxide opens no network port. Other differences: the
host is a process of its own, started by the first agent, so it needs neither the window nor the daemon; the server
gets the environment of that first agent without what names the agent, where Orca takes that of the login shell, and
another command, value or passed variable gives another process; a server that could not start is not remembered for
a while; and after a change the old process goes on for the agents that have it. A server of a plugin keeps a process
per agent.

## MCP servers in the settings of a project

As in Orca, each server has its row with how its sign-in stands, "Sign in" or "Enter key" and the switch for the
repository or folder; "Add a server for this repo" adds one that is on there alone; and the servers that the files of
the repository define are listed, with why one of them or a whole file cannot be used.

Orca knows what a server wants from its host, which keeps watching; orcxide asks the addresses of the servers when
the settings of a project are opened, and on "Refresh". Commands are not started for it. "Saved key is missing" is not
said, as the keys are kept in a file that orcxide reads itself. Unlike Orca, the list of the files stays with "Create
empty config" while no file defines a server.

## Skills of the plugins of Claude Code and Antigravity

As in Orca, the Skills screen lists the skills of the plugins that these agents load: for Claude Code the installed
plugins that `enabledPlugins` of the user's or the project's settings switches on, in the install that counts for the
project; for Antigravity those of `~/.gemini/config/plugins` that are not switched off. They are listed only, under
"Claude plugin …" and "Antigravity plugin …". Orca's `/plugin:skill` name for calling one is not shown.

## The picker of branches

As in Orca, the branch in Source Control and under the field of a chat opens a picker: a search, the local branches
that no other worktree holds (the last committed to first), the branches of the remotes, "Create branch X from Y",
and above them why a switch is held back (a working agent, changed files, a paused merge or rebase). The switch is
refused on the same grounds as Orca's, and a failure after `HEAD` has moved is told as such. It replaces the row of
buttons and the "New branch" field. The text to create a branch names the branch you are on.

Differences from Orca: the chat of a host still only copies the name of the branch; Orca's messages of Windows (files
another program holds open) are left out; a submodule with unknown files alone never keeps a switch back.

## Signing in to Bitbucket and naming a Gitea server in Settings

As in Orca, Settings > Integrations connects Bitbucket (email and API token, or an access token, and an API base URL),
checking it with `GET /user` before it is kept, and takes the address of a Gitea server. The token is kept only in the
keyring; `forges.json` beside `integrations.json` holds the rest. The environment wins: a sign-in of Bitbucket is taken
as a whole from the environment or from what is kept, so that a kept token never goes to an address of the
environment. The Gitea token still comes from `ORCXIDE_GITEA_TOKEN`, as in Orca.

Differences from Orca: the form is in the card, not a dialog, as for Linear and Jira; a kept sign-in is replaced by
disconnecting and connecting again; replacing or removing a saved Gitea address is asked about first.

## Statuses a program reports by escape sequences (ported from Orca)

- A program says its status with OSC 7501 (the Program Status Protocol) or, for agents, OSC 9999 with JSON of the
  state (`working`, `blocked`, `waiting`, `done`) and maybe the prompt, the reply and the tool asked for, which the
  notification shows. A new shell prompt (OSC 133;A) or a reset of the terminal after such a report ends a status that
  works or waits; a finished turn stays.
- As in Orca, hooks come first and the sequences fill in where they do not speak: with hooks off or not installed,
  for an agent without any, and once hooks have been silent for two minutes, when a finished turn gives way only to
  new work. That a hook spoke is kept beside the status.
- Not as in Orca: a report that came within the two minutes is not looked at again when they are over, and none of
  Orca's rules for single agents (Claude's dialog, Copilot's error, Antigravity's helpers) are there.
- Not as in Orca: of a record its progress is not shown, a title only names a part, a finished turn whose parts still
  run is shown as finished, and `blocked` for a sign-in waits like a question.

## Browser extensions

Chromium takes an extension only over its debugging pipe (`Extensions.loadUnpacked`, with
`--enable-unsafe-extension-debugging`); branded Chrome no longer takes `--load-extension`. So the guard of a browser
whose profile has extensions starts it with that pipe beside its port, holds the pipe (the browser ends when it
closes), loads them, and follows `orcxide-extensions.json` of the profile while it runs. Tried with the installed Google
Chrome: an extension is loaded and taken out over the pipe. "Extensions" in the settings of the browser, as in Orca, has
the switch, "Load unpacked…", a switch for each, "Reload from folder" and "Remove", which asks first. Differences:

- They are those of one profile: each profile keeps its own, and "Remove" takes it from that one.
- A browser keeps nothing of what is loaded this way, so each is loaded at every start. What it saved stays, but it is
  told of an installation each time, and one that opens a page then opens it again. Not tried with a published one.
- A browser that is running without the pipe, as one of a profile that never had an extension, has to be closed first.
- The browser of an SSH host loads none.
- Not built from Orca: the buttons, popups and side panels of extensions, their options from the settings, and
  "Add from the Chrome Web Store" there.

"Extensions" in the import dialog brings those of the Chrome Web Store from another Chromium, as Orca does: only their
ids are read of the other browser, each package is downloaded from Google over https (no redirect elsewhere), its CRX3
signatures are checked, that of the store among them, and it is added only after the question of what it may do is
answered with "Add". The downloads are done by `curl`, as the other requests. Not tried against the store: the checks
are tested with packages made in the tests.

## Accounts of OpenCode, Devin and Muse (ported from Orca)

- The folder of such an account holds `data`, `state` and `config`, and the agent is started with its `XDG_…`
  variables there, as Orca does. Orca signs in in a folder of its own and copies the sign-in out of it; orcxide runs the
  sign-in in the new folder of the account itself, as it does for Claude Code and Codex, so nothing is copied.
- OpenCode needs its version 2, for `--standalone`. Both `opencode` and `opencode2` sign in with the selected account.
- An orcxide that an agent of such an account runs starts itself again with its own `XDG_…` directories, so that it
  finds its registry and settings.
- The conversations of such an account are its own. A switch does not move what runs.
- Not as in Orca yet: automatic switching (orcxide does not see the limits of these agents), stopping the background
  service of an OpenCode account before it is removed, and the sign-in of the usual folder is not looked at.

## Accounts of Antigravity (ported from Orca)

- `agy` has one sign-in, so an account of it is a saved copy of that sign-in, which a switch puts where `agy` reads it.
  "Save current account" saves it; a sign-in that is not saved yet is saved before a switch writes over it.
- The copies are in the keyring of the desktop, through `secret-tool`. Orca seals them in a file of its own. What
  orcxide writes to a file only names the accounts.
- Linux only, as `agy` keeps its sign-in there: the keyring, or its files where there is no session bus or over SSH.
- A switch is for what is started after it. An `agy` that runs may write its own sign-in back when it renews it.
- Not as in Orca yet: the sign-in from a chat, renaming and reordering these accounts, their usage one by one, and
  switching them automatically. A keyring write goes to the default collection, not one looked up first, and a locked
  keyring is reported as one that cannot be accessed.

## Bots: Telegram from this computer (ported from Orca)

As Orca's connection with a pasted @BotFather token: the daemon asks Telegram for the updates by long polling, so
nothing listens and no cloud is used, and it works with the window closed. The token is in the keyring; which bot of
Telegram a bot has, who claimed it, who may ask and which chat continues which conversation are in
`bots.chat-apps.json` beside the homes. A new connection answers no one until someone sends its `pair NNNNNN` code in a
direct message, who is its owner from then on; the owner switches on others who have written. A webhook that the bot
already has is taken off only after asking. Removing asks first.

A message is given to a chat of the bot, one for each conversation, started in a terminal of the daemon; a terminal
that is gone is continued from the agent's session. While the agent starts or asks to be allowed something, further
messages wait. The reply that the agent's hook reports at the end of a turn is sent back, with secrets redacted and
silent replies left out. Agents whose hooks report no reply cannot answer.

As Orca's `bot reply`, a bot in a turn that an app woke can post a note and up to 10 files there before its answer
(`--text`, `--file`). The files are copied when the command is given and the daemon sends them; one that the app does
not take is said in the conversation. As in Orca any file that the agent can read can be named. As in Orca,
`--react`, `--note`, `--card-file`, and `--choice` on Feishu/Lark, are refused there with `local_connector_text_only`
and nothing is posted: Orca takes them only in Slack, GitHub and Linear. The card file is not read first.

As Orca does, Telegram shows "Working on it…" with a Stop button from when a message is given to the agent until it is
answered; Stop, by someone who may ask the bot, presses Escape in the agent's terminal. Not as Orca: the words do not
follow what the agent does (no plan or step lines), and Feishu/Lark has its `OnIt` reaction only, no status card.

As Orca does, the names of people of Feishu/Lark, which its events leave out, are read from the members of the chat
and kept; one who was seen in a group is named in the direct chat too. Not as Orca: the first message of a chat waits
for that call instead of at most a short time, and there is no search of the company for people to add.

As Orca's, `bot reply --leave-thread` stops the bot from being asked in the Telegram or Feishu/Lark group thread that
woke it, until a person who may ask it names it there (on Telegram a reply to it names it), and "Left this thread.
@mention the agent to bring it back." is posted after its answer. A direct chat cannot be left. Not as Orca: a turn
that was begun by typing in its terminal cannot leave either, since that is not told apart from the mail of another
agent.

As Orca does, a message on Feishu/Lark bears the `OnIt` reaction from when it is taken until it is answered. Which
reaction to take away is kept in memory, so one that was put on before the daemon restarted stays.

`bot reply --choice` puts up to 10 buttons under a reply on Telegram, as in Orca: the label comes back as the next
message of who pressed it, if they may ask the bot, and the first press that is taken closes them. Feishu/Lark takes no
buttons, as in Orca. Not as Orca: the buttons of the oldest 50 replies and more expire, and an unconfirmed delivery is
not told apart from a failed one.

- **Not as Orca:** the QR code and Telegram's managed bots go through Orca's cloud and are not here. A bot has one
  Telegram bot, not several. Replies are plain text. As in Orca,
  an answer over 12 KiB or three messages (24 KiB for Feishu/Lark) goes as `reply.md` with its start beside it, and as
  messages when the file is not taken. Pictures,
  documents, voice, audio and video of a Telegram or Feishu/Lark message (at most 4, of 20 MB each) are fetched only for one who may
  ask, kept in `.chat-files/` of the bot's home until the bot is deleted, and named to the agent by path. Not as Orca:
  pictures are not put into the turn as images, the photos of an album are separate messages, and a folder of the bot's
  work other than its home may make the agent ask before it reads them. A member's request runs with what the bot is allowed, as in Orca.
- As Orca does, an approval or a question of the agent is posted in the chat that woke it with a button for each answer
  (in Feishu/Lark as an orange or a blue card), which the bot's owner and those they added may press. The message then
  says who chose what and loses its buttons, as it does when it is answered on the computer. **Not as Orca:** the
  buttons press the keys of Claude Code's dialogs in its terminal, as the window does, so they are offered for bots of
  Claude Code only, and for one question with one choice; anything else is said to wait on the computer. Allow is once
  only, and no answer can be typed in the chat.
- Verified with stand-ins of Telegram, the keyring and the agents only; Telegram itself was never called.

`orcxide bot post --to owner` queues a message for the owner's direct chat of the app they used last (Telegram or
Feishu/Lark), which the daemon sends, trying again each minute for a day. The chat of that conversation is told of it
with the owner's next message.

In a group or forum topic the bot answers what names it or replies to it, as in Orca; a topic is one
conversation, and elsewhere in a group a chain of replies is one. What is read of a group is only the message
itself: Orca also keeps the recent messages of the group as context, which is not ported yet.

## Bots: Feishu and Lark from this computer (ported from Orca)

- The app is made either by scanning Orca's "scan to create" code or by hand with its App ID and App Secret. The
  secret is in the keyring only. An app made by hand is claimed with a pair code, as a Telegram bot is.
- Events come over Feishu/Lark's long connection, a websocket that this computer opens; nothing listens here. The
  frames are read by hand, as in Orca: they are a small protobuf message. A press of a card's button arrives there too
  (`card.action.trigger`), which an app made by hand must subscribe to.
- Messages are read and answers are sent as plain text. Not ported yet: status cards,
  files, merged forwards, the recent messages of a group as context, and the names of people (events carry ids only).

## Bots: Composio apps with the owner's key (ported from Orca)

- The owner's Composio project key is in the keyring. Each bot is a Composio user of its own with one tool router
  session, whose MCP server is its `composio` tool. The key is added by `orcxide bot tools serve`, only when calling
  the address of the session that the keyring holds, so the bot's tools file never holds the key and cannot send it
  elsewhere.
- Deleting a bot deletes its app sign-ins at Composio.
- Not ported: events that Composio calls a bot on (they need a public address, which only Orca Cloud gives), the
  Connect card in a chat, and app logos (third-party pictures).


## Chat: a long paste is "Pasted text" (ported from Orca)

- A paste of 32 KiB or more into a structured chat, or one that would take the message past 256 KiB, is kept in a
  file beside the chat's pictures and attached, as in Orca. Chats in a terminal take it as words.
- **Not as Orca:** it stands among the attached files, not at the cursor in the words, as every attachment here does.
  In a sent message the line that names the file stands as a "Pasted text" card above the words.
- The preview shows the file in rows of 100 characters, and up to 8 MiB.

## Spelling: "Add to Dictionary" (as Orca)

- The words a person accepts are kept in `dictionary.txt` beside the configuration. The menu of the field calls
  that "Add to Dictionary", as Orca does, not the component's "Learn Spelling": its words are replaced in every
  language by `vendor/rust-i18n-support/gpui-component/de-tr.yml`.

## MCP: skills that a server serves (ported from Orca)

- In a structured chat of Claude Code, the skills of connected MCP servers over HTTP are among its commands, and a
  call sends the server's `SKILL.md`, checked against what it listed, as a message the agent takes as composed.
  Who may use them follows Orca: a Pro or Max plan, or a Team or Enterprise plan whose managed settings allow it,
  and Claude Code 2.1.248 or later.
- The settings come from the CLI (`get_settings`) and the plan from its credentials file, of which only the plan and
  the names and addresses of the servers it signed in to are read. Nothing is kept.
- **Not ported yet:** servers started by a command (Orca asks them only when a skill of theirs is typed), the wait for
  a listing that is not there yet when a skill is typed, and reading again when a `SKILL.md` changed since it was
  listed (the next listing does).
- Verified with stand-ins of the server and the CLI only.

## Chat: goals (ported from Orca)

A structured chat shows the goal it pursues over the message box: its state, the objective, the time spent on it and,
for Claude Code, how many checks did not find it met, with buttons to clear, pause, resume and show the whole of it.

- **Codex keeps the goal**: `/goal <objective>` sets it (the old one is cleared first, so that the new one begins with
  nothing spent), `/goal clear|pause|resume` and the buttons change it, and what Codex says of it is shown and noted in
  the conversation. A version of Codex without goals has none.
- **Claude Code only reports its own `/goal`**: what it says itself (`Goal set:`, `Goal cleared`) and the feedback of
  its stop hook are read. It can be cleared (the button sends `/goal clear`) and not paused. It is taken as met when a
  turn that the model worked in ends well with nothing left in the background.
- **Not ported**: a goal chip in the message box (the goal is typed as `/goal`), a list of the single checks in the
  conversation (the banner keeps their count and the last one), and reading Codex's `thread/goal/updated` of a
  thread that no chat is open on.

## Chat: the tree of a Workflow run (ported from Orca)

The runs of the Workflow tool of Claude Code stand over the message box, with their phases and agents and how each
stands, read from the `workflow_progress` that Claude Code says of the task (an undocumented field, read with care).
A phase is open while it runs or when it failed. A run that ended stays until the next turn begins.

**Not ported**: Orca keeps them in its dock of background work with their tokens and times, and opens an agent's own
record on a click.

## Dates in the language of the window

The dates of the items, the automations, the results and the tidying of a bot are written by `dates.rs`, as Orca writes
them for the language, and no longer as `2027-01-01 09:00`. What the command line prints stays in figures and English,
for the agents that read it.

## Agent updates: the age settings of npm (ported from Orca)

When an update failed and npm refused a release for its date, `min-release-age` and `before` are read with
`npm config get`, one key at a time (the whole list can print the tokens of registries), and the failure names the
setting that did it.

## Approval of orca.yaml scripts in Project settings (ported from Orca)

- A project whose `orca.yaml` brings commands shows "Approved", "Partially approved" or "Needs approval", with
  "Approve" and "Revoke", as Orca's row does.
- Both ask first, naming the commands: revoking takes something away, and approving lets the commands run without a
  further question. Orca revokes at once.
- Revoking is a flag of the message that accepts commands, with a default, so the protocol version stays.

## "Keep main up to date?" (ported from Orca)

- When a workspace is made while "Update the local base branch" is off and the local base is only behind
  `origin`'s, a card offers to turn it on. As in Orca, not the first time; "Not now" is quiet until the next start,
  and closing the card keeps it from being asked again.
- The window finds this itself, from the reflog of the new branch, so the protocol of the daemon does not change. A
  workspace on an SSH host is not asked about.

## Filters of the issues of Linear (ported from Orca)

- "Filters" narrows the listed issues by team, status, priority, assignee and labels; what is chosen is kept.
- The values offered are those of the issues that were read, and issues that are not read yet are not looked
  through. Orca reads the values from the teams and asks Linear for the filtered issues.

## The link under the pointer of a page (ported from Orca)

- The address is shown at the foot of the page, its middle cut, and steps to the other corner from the pointer.
- The page is asked what link is at the point, for the pointer is not moved in it. Links of frames of other
  documents are not seen.
- Orca's delays before it appears and goes, and its growing after a while, are not done.

## "Create pull request" with changes that are not committed

As in Orca's intent behind "Create PR": the edited files are saved, a branch that is only behind is fast-forwarded,
everything is staged (new files too) and committed with the message of the commit field, or with one that Source
Control AI writes. The branch is then pushed and the pull request made with the generated title and description,
without a further question, as in Orca and as the "Push & Create PR" button does. Where the description cannot be
generated the form stays open instead. Not ported: the force push with
lease after a rebase ("Sync this branch before creating a review." is said instead), and the checks of a task folder
member. Turning to another workspace ends the run at the next step; what was staged stays staged.

## The issue source of a fork

As in Orca: where a repository has both `origin` and `upstream` on different repositories, the Tasks page offers
"Issue source: Upstream | Origin", upstream until one is chosen. The choice is kept by repository in the settings
(`issue_sources`) and is what the issues and "New issue" go by; pull requests are left to `gh`. Not ported: the
"Issues from owner/name" chip, and a switch for each of several repositories that are listed together (it is that of
the first).

## `@` names in the comment fields of GitHub

As in Orca: the fields whose text goes to GitHub offer logins after an `@`: the author and the commenters of what is
open, then who can be assigned in the repository (asked once, at the first `@`). Up and Down choose, Enter and Tab
put the login in, Escape closes. Not ported: the avatars and the full names, which would be asked about one by one,
and the participants that only GraphQL tells.

## The cursor of an agent over a page

As in Orca, the page that is shown has a cursor where an agent moves and clicks, with a ring for a press. The command
line that acts for the agent is another process than the window, so it notes the place in the directory of the browser
profile and the window reads it with the frames. Not ported: the spring along a curved path (a short glide stands for
it), the badge on the tab, and the cursor for actions that send no mouse event (typing, filling).

## The icons of pages

As in Orca, a page tab shows the icon its page names (else `/favicon.ico` of the site), and a globe where there is
none. The browser fetches it (`Network.loadNetworkResource`), so it goes the way of the page: a remote workspace's
host, and the profile's cookies. It is read when a page loads or changes its address, at most 256 KiB, and kept in
memory only: a tab that was not looked at since the window started has the globe.

## "Duplicate" and "Close others" of a page tab

As in Orca's menu of a browser tab. "Close others" is asked about first, naming the pages, which Orca does not do:
what is typed into a page is lost with it. Not ported: "Move to split", "Pin", muting, "Copy tab ID".

## The row of a workspace being made

As in Orca, the list shows a row with the name and "Creating worktree…" under the project while a workspace is made.
Not ported: progress of the checkout in percent, "Cancel" of a creation, and keeping a failed row (the dialog, which
stays open until the creation is done, says what failed).

## "Clear history" can be undone

As in Orca, clearing the browsing history is not asked about: the list then says "Cleared browsing history" with
"Undo", until it is closed.

## "Refresh projects" of a group

As in Orca, a group that the import of a folder made looks at that folder again and adds the repositories that are not
listed yet to the group. What it says goes to the notes of the sidebar, as ox has no toasts there. Not ported: nested
groups, so nothing goes to a sub-group.

## Usage format of the status bar (ported from Orca)

- "Usage format" in Appearance takes a template with the placeholders of Orca. A template for one provider is set in
  the file only (`appearance.status_bar_usage_format_by_provider`), as no screen of Orca sets one either.
- The template stands for the name of the provider as well as for its figures: Orca shows an icon before it, which
  orcxide's status bar does not have.
- The pools of Antigravity that count for `{5h}` and `{7d}` are those whose name begins with "Gemini"; orcxide keeps
  no ids of pools.

## Shell variables of chats

- The agent of a structured chat gets what the login shell exports (`$SHELL -ilc`, asked when it starts, five
  seconds at most), as Orca's "Share shell variables with chats" does.
- A variable that the agent would start with anyway keeps its value: orcxide says there which session and account it
  is of. Orca starts from the shell's environment alone. The search path gets the directories it lacks.
- The names to pass are typed in one field with commas between them; Orca has one chip for each.

## Background compaction (ported from Orca)

- Off, as in Orca, Claude Code is started with `--settings '{"precomputeCompactionEnabled":false}'` and OpenCode 2.3.1
  or later with `compaction.background` off in `OPENCODE_CONFIG_CONTENT`; on, Claude Code gets `true` and a thread of
  Codex 0.163.0 or later `features.async_compaction`.
- The choice holds from the start of a chat's agent; Orca also applies it to one that runs. A `false` of Claude Code's
  own is looked for in the settings files of the user and the project; Orca asks the running agent for its settings,
  which include those of a managed policy.
- orcxide has no structured chat of Pi.

## The command in PATH (ported from Orca)

- Settings, General, "orcxide in other terminals" links `~/.local/bin/orcxide` to the program that runs, after a
  question that names the place, and removes that link after another. A file or a directory there is never replaced
  or removed, and a link to something else is replaced only by Register, whose question names what it points to.
- Nothing is changed in the files of the shell: when `~/.local/bin` is not in `PATH`, the setting says so.

## `--surface` of a launched agent (ported from Orca)

- `agent launch` and `worktree create --agent` follow the setting of the user for the agent, chat or terminal, and
  `--surface` picks for one launch. `--surface chat` is refused before anything starts for an agent that is neither
  driven (Claude Code, Codex) nor speaks the agent protocol. Orca instead falls back to a terminal when support can
  not be checked; here it is known from the agent itself.
- A chat is still a terminal of the daemon, which runs `orcxide structured` or `orcxide acp`: the handle that is
  given is that of the terminal.

## A star and a crash report without a service of our own

"Star" beside the updates asks the user's `gh` whether this repository is starred and stars it on a click, as Orca
does for its own; where `gh` cannot tell, the button opens the page.

"Report Crash..." (Help) sends nothing by itself. A panic of the thread of the window is kept in a file that only the
user can read, with home directories cut from it, and the next start asks about it once. The report is shown before it
goes anywhere, and "Open GitHub issue" opens a prefilled issue that the user submits. **Not as Orca:** there is no
upload, no attached logs, and freezes and crashes of other threads or by signals are not noticed.

## Automations: starting again

As in Orca, a run in a folder that is there is not started while the index of its checkout stays locked
(`.git/index.lock`), and a scheduled one is then tried again after 2, 5, 15 and 30 minutes, until it starts, it is run
by hand, or the next time of the schedule takes its place. The lock is the one such reason here: orcxide's terminals
have no relay or agent host that is away for a while, as Orca's do. Not there: retries of one-time waits, and of runs
on SSH hosts.

## Bots: the project of a new one

As in Orca, the dialog of a new bot links it to a project before it is made ("Link to a project", where there are
projects); its settings change it later. Not there: "Add project…" and "Manage projects" in that list, and choosing the
picture in the dialog, as a new bot still starts with a mascot.

## Packs of repositories are combined (ported from Orca)

- While the main window is open, every ten minutes each git project is looked at, and one with 128 packs or more
  (512 while an agent works in it) is given `git maintenance run --task=geometric-repack`, which removes no object that
  nothing reaches (`gc.pruneExpire=never`) and fetches nothing. A repository that was worked on rests for six hours.
- It needs Git 2.56 or later. A repository whose configuration turns automatic maintenance off, that keeps precious
  objects or a repack filter, borrows objects, has bitmaps, or is being collected is left alone.
- "Tidy Git storage in shallow clones" (Settings → Experimental, off) is Orca's: without it shallow clones are left
  alone.
- Not built from Orca: partial clones are left alone (Orca repacks them and indexes them again), the packing of loose
  refs, reclaiming an orphaned `maintenance.lock`, and repositories on SSH hosts.

## Android devices and emulators from the command line

`orcxide emulator …` has the commands of Orca for Android, through `adb` and the `emulator` program of the SDK
(`ANDROID_HOME`, `ANDROID_SDK_ROOT`, `~/Android/Sdk`, then `adb` on `PATH`). A virtual device is started with its own
window, `attach` only says which device the commands of a worktree are about, and `kill` forgets that without stopping
anything. `shutdown` stops only an emulator and needs `--force`.

Without the stream of Orca (scrcpy) what is typed is US ASCII on one line, a gesture is a straight swipe from its first
point to its last, and `type --text-stdin` is not there, since `adb` would put the text into process arguments. Not
built: `emulator tabs|close-tab|shake`, and iOS, which needs macOS.

Settings → Mobile Emulator is Orca's page: the switch (on), the Android SDK that was found with "Locate SDK folder",
"When opening" (last used), "Default device", "Android graphics" and what agents do with a device. While it is off
nothing is asked of `adb`, which would start its server, and the commands answer `emulator_disabled`. As in Orca, an
`attach` that names no device takes the one of the worktree while it runs, else the default device, else a running
one, else the first. "Automatic" graphics are those of the virtual device, which is what Orca does but on macOS. The
clipboard switch belongs to the stream of scrcpy and is not there.

"New Mobile Emulator" opens a tab with the screen of a device, as Orca's does: the device list, Back, Home, Recent
apps, rotate, shut down (after a question) and a menu with the screenshot, volume, power and "Open URL…". A click is a
tap, a drag a swipe, and the keys are typed into the device. The picture is `screencap`, asked again 250 ms after the
one before while the tab is shown, not the video of scrcpy: nothing has to be pushed to the device and nothing listens,
at a few pictures a second. Not built: that stream and with it the clipboard, shake, and the frames around devices.

## A pasted link of another project

As in Orca, a link of GitHub that is pasted into the name of a new workspace, and is of neither the `origin` nor the
`upstream` of the selected project, asks "Switch project?": keep the project, switch to the one of the list that is that
repository, or add a project. Not as Orca: the question is in the dialog and not a second one over it; a kept pull
request names the workspace and is linked to it, but the workspace starts from the base, as its number would be fetched
from the wrong repository. "Add project..." opens the dialog for adding one, and once it is added the dialog of the
workspace comes back with the link and what was written, and asks again; leaving the dialog for adding forgets it.

## Removed SSH hosts

As in Orca, a host that was removed is remembered by its name (50 at most, in `removed_ssh_hosts` of the settings),
"Add all" of `~/.ssh/config` leaves it out, and "Restore removed hosts" asks and adds it again; adding it by hand does the
same. Not as Orca: the button is in the dialog for a new host, and the old projects and automations of the host are not
taken over again, as they leave with it. Not ported: selecting several hosts to test or remove.

## The address bar completes a visited host

As in Orca, a letter typed at the end of the address bar completes it to the host of a visited page that starts with it
(with a path typed, to the visited page), the added part selected: Enter goes there, the next letter replaces it, and
Backspace takes it away. The first row follows, what was typed stays as the last one, and a search says "Google Search"
or the name of the engine. Not ported: the completion is not kept while the history changes under it.

## Why a workspace has no name

As in Orca, the mark of a workspace that could not be named says why in one short line (not installed, not signed in, a
usage limit, a model that is not there), and "Copy" of its menu has "Auto-Name Error" with the whole error. A branch
name that has nothing usable is such a failure too, and is no longer passed over. There is no time limit for the agent,
so no line for one.

## Pinned page tabs

As in Orca, "Pin" in the menu of a page tab puts it first, shows a pin where the cross is (which shows again under the
pointer), and "Close others" leaves it. The pin is kept in the profile by the number the browser has for the page, so it
lasts as long as that browser runs: a page that is opened again after it ended is not pinned.

## Icons in the lists of addresses

As in Orca, a row under the address bar and a row of the history have the icon of their site, a search has a magnifier,
and a globe stands for the rest. The icons are those that pages had since the window opened: they are not kept with the
history.

## The dialog a run waits on

- A run of an automation whose agent said nothing or works still is looked up on its screen: a dialog at the foot of
  it (a trust prompt, an approval, an update, a menu) is named, as Orca does, and the run counts as waiting.
- The screen is read only of a terminal of the running daemon; no daemon is started for it.

## Waiting for a worker's agent

- `worker-start` waits up to `--timeout-ms` (a minute unless given) for the agent to be ready, then answers that it
  is still starting and goes on waiting in the background, as Orca does; a dialog on its screen is named to the
  coordinator.
- The brief is still given on the command line, not typed once the agent is ready, and only agents whose hooks say how
  they are can be waited for.

## The designs of a workspace card (ported from Orca)

- "Card style" (Classic, PR focused, Minimal) is on the settings page under Appearance, with a sample behind
  "Preview", and in "Workspace options". Minimal is the default, as for a new profile of Orca. Orca shows the switch
  only to profiles that are not on Minimal; orcxide has no older profiles, so the switch is always there.
- "Card layout" is offered for Classic only. The newer designs have "Card display", with "Branch name" (off unless
  asked) and, for PR focused, "Details row".
- A Minimal card folds its agents into marks on the second line; a click unfolds them. Orca's "Agent activity
  layout" (compact or full list) is not built: Classic and PR focused list every agent.
- The parts of a card are the ones orcxide had: a port of the arrangement, not of Orca's card template.

## Environment recipes: checking them (ported from Orca)

- `environmentRecipes` of `orca.yaml` are read as Orca reads them, and `orcxide vm recipe doctor ID` checks one.
  Without `--provision` (or `--connect`) nothing is run. With it the `create` command runs, its JSON answer is
  checked, and `destroy` runs when there is one. Secrets are taken out of the output that is shown.
- The command is run because the user asked for it by name, so it does not ask for the approval that a workspace's
  scripts need, as in Orca.
- orcxide can only use an environment that is reached over SSH. A recipe that answers with an Orca server is valid
  for Orca; the doctor warns about it.
- Not built: making a workspace on such an environment, and suspending, waking and destroying it with the workspace.
  The `suspend` and `resume` of `scripts` are what workspaces have.

## `automations create --repo` and `--item`, `repo hide --host`

- As in Orca, `--repo` runs each time in a new worktree of that project, and `--item` links a bot's automation to one
  of its own open items.
- A project of orcxide is on this computer only, so `--host` takes `local` alone.

## Window material (ported from Orca)

- `appearance.window_material` is Opaque or Translucent, which are what Orca offers on Linux: the compositor decides
  whether to blur. The window is see-through only when the background opacity of the terminals is below 1, and this
  is settled when the program starts.
- GPUI cannot cut a hole in a fill, so in a see-through window nothing fills the whole of it: each region beside the
  terminals fills itself, and the card of the panes has no margins or rounded corners.
- While the settings no longer match how the window was made, "Restart required" with "Restart now" stands under the
  setting, as in Orca. The restart is refused while files are unsaved.
- The effect has not been seen on a screen. A region that fills nothing of its own would show the desktop.

## Cancelling a workspace that is being made

As in Orca, asking for a workspace puts the dialog away; the workspace has a row of its own and a panel in place of the
panes, with what is being done, the time it has taken and the percent of the checkout. A failed one keeps its row and
panel, with "Retry" and "Dismiss". With "Create more" the dialog stays and no panel is shown.

Unlike Orca, which only drops the row and lets `git` go on, "Cancel" ends `git` with its hooks and `ssh` (`SIGTERM` to
their process group, `SIGKILL` after three seconds) and takes back what this creation made: the worktree and its
directory, the branch it made (kept when it has got commits meanwhile), and the checkouts and root of a task folder.
What was there before stays. A workspace that was made before the request to cancel arrived stays, listed as any
other. A fetched remote branch and a fast-forwarded local base stay too.

The daemon makes the workspaces, so it is asked through an optional field of `CreateWorktree`: the name of a file in
its runtime directory that it writes the step into, beside which `<file>.cancel` asks it to stop. The protocol version
stays; a daemon from before this goes on and the workspace is listed once it is there.

`git` runs in a process group of its own, so an `ssh` that asks on the terminal orcxide was started from cannot be
answered there; cancelling ends it.

Not built: the chat that takes messages while its workspace is being made, and the card of a temporary VM. Workspaces
on SSH hosts are made as before, without a row of this kind.

## Searching the projects of the list

As in Orca, "Projects" of the options of the list has a search field, the chosen ones as chips, and "Clear". Not as
Orca: it is a panel of its own under the options button, not a submenu, as a menu here cannot hold a field.

## Filters of the issues of Linear

As in Orca, Linear is asked for the issues that the chosen attributes keep, so matches beyond the ones that were read are
listed. Not as Orca: what can be chosen is what the read issues have (plus the first ones without the filter), not every
state, member and label of the teams; states and labels are matched by name. The issues of a project or a view are
filtered among what was read.

## The bubble of a link

As in Orca, the bubble that says where the link under the pointer leads grows to the width of the page when the pointer
stays on it for 1.6 s, unless it stepped to the other corner. Not ported: links in frames of other documents have none.

## Skills that are out of date (ported from Orca)

As Orca, a window looks at the skills of orcxide in the shared folder and Claude's when it opens. A copy that is as
orcxide wrote it is brought up to date without asking; one that differs otherwise is named on a card, and "Update
skill" replaces it only after the question that names each file written over. Closing the card keeps it closed until
the copies or what is offered change. Nothing is installed that was not there.

As Orca does, the Skills page says of each installed skill of orcxide whether it is up to date, has an update or was
changed ("Review skill"), and "Details" names each place with the same and updates those that are not current; a
changed copy is moved to `~/.agents/.orcxide-skill-backups` first. Not as Orca: the card does not open that dialog, the
dialog is of one skill and has no progress rows or "Re-check", and Settings shows no pill.

## The start page: "Open terminal", "Open browser", "New file"

The three buttons of Orca's start page open a tab with no agent in the folder of threads that belong to no project.
Orca makes a fresh folder for each such thread; orcxide has the one folder "Home" for them, so the tab joins what is
there already. The buttons are there also while a project is chosen, as in Orca, where the host of the project is not
an SSH host; orcxide's page lists projects of this computer only.

Missing: "From an issue, PR or branch". The page's "Start from" offers the branches only; the dialog of a new
workspace is where an issue, a pull request or a ticket is picked.

## Folder workspaces: "Attached worktrees" and "PR Checks"

The right sidebar of the workspace of a plain folder has Orca's two tabs. A worktree is attached when it is nested
under that workspace ("Nest under"), at any depth; the panel lists them indented, and a row goes to its workspace. "PR
Checks" asks the forge about the branch of each, or the review linked to its workspace, when the tab is opened and with
"Refresh PR checks", and not on a timer. A row says how the review stands in Orca's words, and its checks are listed
when that line is pressed.

Missing: "Create worktree" for the repositories of the folder in the empty state, the comments of the reviews, and the
sorting of the rows by how they stand (they are in the order of the list of workspaces, as Orca's are in the order of
its children).

## Installing an update of the app

- A newer release that has `orcxide-<version>-<arch>-linux.tar.gz` (with `orcxide` and what stands beside it at its
  top) and the same name with `.sha256` has "Update" in its card and in Settings > General. The archive is downloaded
  with `curl` over HTTPS, checked against the checksum, unpacked and put in place as `orcxide app install` does, and
  "Restart to Update" starts it. As in Orca, nothing is downloaded before the user asks.
- Only a program that `orcxide app install` installed, and that runs from there, is replaced. A build run from its
  own folder, or a package of a distribution, keeps "Release notes" only.
- No release is published yet, and nothing here publishes one. The checksum stands beside the archive, so it guards
  against a broken download, not against someone who can change the release; signatures are not checked.
- Not built: taking prereleases with a modifier click, progress in percent, and installing at quit.

## `--host` of the CLI for projects on SSH hosts

- As in Orca, `project setups` lists where each project is, `--host` takes `local`, `ssh:<name>` or the name alone, and
  `worktree create --project <p> --host <h>` makes the workspace there. A clone on a host is the project here whose
  `origin` names the same repository, as in the window; one that matches none is a project of its own, named as its
  folder. orcxide keeps no record of setups, so each listed clone is asked over `ssh` (`BatchMode`, 10 seconds to
  connect), and one that does not answer has `setupState` "error".
- On a host only the worktree is made, with what `orca.yaml` links and copies into it. Flags that start an agent, link
  an item or nest the workspace are refused there, and the setup script does not run: the terminals of a host belong to
  the window.
- Not built: the `project setup-*` commands and `--project-host-setup`. Orca itself sets up SSH hosts only through its
  window, and the setups they make and change are records that orcxide does not have.
