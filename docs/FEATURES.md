# Orca feature inventory

Source: `orca/main` at `825c89df`. Written from the README, the user docs (mostly headings) and the source layout;
see the last section for how deep each area was read.

Path shorthand: `main/` = `src/main/`, `shared/` = `src/shared/`, `cli/` = `src/cli/`,
`ui/` = `src/renderer/src/components/`, `renderer/` = `src/renderer/src/`, `docs/` = `docs/site/content/docs/`.

`(new)` marks a feature that the scope of no roadmap issue (#8, #16–#24) names; its milestone is a proposal.

## Architecture and processes — M0

- Desktop app split into a main process, a preload bridge and a renderer: `main/`, `src/preload/`, `renderer/`
- Background terminal daemon that owns PTYs and outlives the window: `main/daemon/`
- Runtime that UI, CLI and paired clients all call over RPC: `main/runtime/`, `shared/rpc-contract/`
- Local socket, WebSocket and relay transports with protocol version negotiation: `main/runtime/rpc/transports/`, `shared/remote-runtime/protocol/`
- Persistence of repos, layout, sessions and preferences, with atomic snapshots and migrations: `main/persistence/`
- Worker processes and threads that keep slow work off the main loop: `main/worker-threads/`, `main/utility-worker-host/`
- (new) Multiple windows with per-window ownership of workspaces: `main/window/`, `shared/window-ownership/`

## Terminal — M1

- Terminal emulation, rendering and PTY handling: `ui/terminal-pane/`, `main/pty/`, `main/providers/`
- Tabs, split panes, pane resizing and tab groups: `ui/tab-bar/`, `ui/tab-group/`, `ui/pane-resize/`
- Tab pinning, recent-tab switching and a "new tab" menu that takes free input: `ui/tab-bar/`, `shared/new-tab-menu/`
- Sessions that survive closing the window, with layout and screen restore: `main/daemon/`, `shared/workspace-session/`
- Search in scrollback: `ui/terminal-pane/`
- Clickable links and file paths with a choice of where to open them: `ui/link-actions/`, `shared/file-links/`
- Copy, paste and OSC 52 clipboard from TUIs: `shared/terminal/clipboard/`
- Drop or paste files and images into a terminal: `ui/terminal-pane/`
- (new) Copy the terminal context, and reset a broken terminal: `ui/terminal-pane/`
- (new) Predictive local echo for slow remote links: `shared/terminal/predictive-echo/`
- Saved quick commands, run from tab bar or pane: `ui/terminal-quick-commands/`, `shared/terminal/quick-commands/`
- Floating terminal above the workspace: `ui/floating-terminal/`
- (new) Standalone terminals outside a workspace: `ui/standalone-terminal/`
- Terminal themes and contrast settings: `shared/terminal-themes/`
- Import of Ghostty settings and Warp themes: `main/ghostty/`, `main/warp-themes/`, `main/terminal-config-import/`
- (new) Keyboard protocol support and layout-aware key handling: `main/kitty/`, `shared/keybindings/`
- (new) Windows shell choice and administrator mode (M10): `main/windows/`, `docs/terminal.mdx`

## Workspaces and repositories — M2

- Add, hide and configure repositories; repository icons: `main/repository-icons/`, `cli/specs/core.ts`
- Projects set up on several hosts, project groups and multi-repo coordinated worktrees: `main/project-groups/`, `shared/project/`
- Folder workspaces without git: `shared/folder-workspaces/`
- Create (in the background), activate and delete worktrees; choose start ref and branch name: `main/git/worktrees/`, `ui/new-workspace/`, `ui/worktree-creation/`
- Keeping branches on delete, copy-on-write clones: `main/git/`, `native/worktree-cow-clone/`
- (new) Sparse checkout: `ui/sparse/`
- `orca.yaml` with setup and archive hooks, default tabs, and a trust prompt: `main/workspace-hooks/`, `shared/workspace-setup/`
- Copying ignored files into new worktrees and sharing directories: `main/workspaces/creation/`, `docs/model/orca-yaml.mdx`
- Environment variables and secrets from external secret providers: `docs/model/secrets-and-environment.mdx`
- Sidebar with workspace list, grouping, sorting, filtering, hidden projects and drag reorder: `ui/sidebar/`
- (new) Workspace board (kanban by status) and status labels or comments on cards: `ui/sidebar/workspace-board/`, `ui/sidebar/workspace-status/`
- (new) Emoji workspace names: `ui/workspace-emoji/`
- Quick open of files and a jump palette across workspaces and tabs: `ui/cmd-j/`, `ui/worktree-jump/`, `shared/quick-open/`
- Workspace cleanup, manual and rule-based: `ui/workspace-cleanup/`, `shared/workspace-cleanup/`
- Disk usage analysis per workspace: `ui/workspace-space/`, `main/workspaces/`
- Listening ports per workspace: `main/ports/`, `ui/ports/`
- (new) Resource manager with memory and process use per workspace: `main/memory/`, `ui/status-bar/resources/`
- (new) References: register extra places an agent may read: `cli/specs/reference.ts`
- (new) Check that a repository's required tools are present: `main/environment-doctor/`

## Agents — M3

- Catalog of 35+ CLI agents with detection and launch settings, plus any custom command: `shared/agent-launch/catalog/`
- Permission modes (including skip-all) and workspace trust prompts per agent: `shared/agent-launch/permissions/`, `main/agent-launch/trust/`
- Agent status (working, waiting, done, failed) from hooks and process observation: `main/agent-hooks/`, `shared/agent-status/`
- Hook installation and per-agent adapters: `main/claude/`, `main/codex/`, `main/opencode/` and sibling directories
- Desktop notifications, custom sounds, unread marks, per-workspace mute: `main/notifications/`, `ui/notifications/`
- (new) Keep the machine awake while agents work: `main/power/`
- Several accounts per provider with one-click and automatic switching: `main/claude-accounts/`, `main/codex-accounts/`, `main/managed-data-accounts/`
- Usage, rate limits, reset times and estimated cost: `main/rate-limits/`, `main/usage/`, `main/stats/`
- Session history across agents, with search and resume: `main/ai-vault/`, `main/ai-vault-search/`, `ui/session-search/`
- Hibernation of idle agents and resuming them: `renderer/lib/agent-session/hibernation/`
- Native chat view: structured sessions over agent protocols or transcripts: `main/native-chat/`, `main/acp/`, `ui/native-chat/`
- Chat composer with attachments, mentions, queued messages, fork, plan mode, questions, subagents: `ui/native-chat/`
- (new) Switching a conversation between chat and terminal, or handing it to another agent: `ui/agent-session-continuation/`
- (new) MCP apps and rich visuals inside chat: `main/native-chat/`, `resources/native-chat-visuals/`
- Activity feed and agent dashboard, including a pop-out window: `ui/activity/`, `ui/dashboard/`, `ui/dashboard-popout/`
- (new) Automatic naming of chats and other generated text: `main/text-generation/`
- Install and update agent CLIs: `main/agent-cli-update/`, `main/managed-agent-cli/`
- (new) Explanation of failed agent commands and native-chat recovery: `ui/agent-command-failure/`, `ui/native-chat-recovery/`

## Review and editing — M4

- Source control panel: stage, commit, amend, push, pull, branches, conflicts: `ui/source-control/`, `ui/right-sidebar/source-control/`, `main/git/source-control/`
- Generated commit messages and pull request drafts, with editable per-repo recipes: `main/source-control/`, `main/text-generation/`
- Optional attribution on commits and pull requests made through Orca: `docs/review/attribution.mdx`
- Diff viewer with file tree, scopes and combined view: `ui/editor/`
- Notes on changed lines, sent to an agent in a batch: `ui/diff-comments/`, `ui/notes/`
- Worktree checkpoints (progress comments written by agents): `docs/cli/worktree-checkpoints.mdx`, `cli/specs/worktree-set.ts`
- File explorer with git status, drag and drop, and download from remote: `ui/right-sidebar/file-explorer/`, `main/filesystem/`
- Text search in a workspace or folder: `shared/file-search/`, `main/ripgrep/`
- Code editor: autosave, format on save, Vim mode, blame, JSON schemas, minimap: `ui/editor/`, `shared/editor/`
- Markdown editing (rich and source): slash menu, tables, front matter, internal links, review notes: `ui/editor/`, `shared/markdown/`
- Viewers for HTML, Mermaid, PDF, images, audio, video, CSV and notebooks: `ui/editor/`, `main/notebook/`, `main/media/`
- (new) Archive and attachment text handling: `main/archive/`, `shared/attachment-text/`
- Open files or workspaces in external editors, local and over SSH: `main/external-editors/`

## CLI and automation — M5

- `orca` command installed on the PATH, with help for agents and machine-readable output: `cli/`, `main/cli/`
- Commands for repos, projects, worktrees, workspaces, ports and search: `cli/specs/`
- Commands for terminals: create, split, read, send, wait, close; daemon restart: `cli/terminals/`
- Commands for agents: launch, list, send, read, wait: `cli/agents/`, `cli/specs/agent-launch.ts`
- Commands for files, chats, windows, accounts, diagnostics and profiles: `cli/specs/`
- Orchestration: runs, tasks, dispatch, worker lifecycle, mailbox, decision gates, remote workers: `main/runtime/orchestration/`, `cli/orchestration/`, `ui/orchestration/`
- Scheduled and one-off automations with pre-check, missed-run grace, session reuse and run history: `main/automations/`, `ui/automations/`
- Event triggers (GitHub, pull request watch, Google): `shared/automation-github-triggers.ts`, `shared/automation-google-triggers.ts`
- (new) Import and watch of other tools' scheduled jobs: `main/automations/`
- Incoming webhooks that start work, with a hosted delivery side: `main/webhooks/`, `cli/webhooks/`
- Skills: discover, install, update, delete and share between hosts: `main/skills/`, `ui/skills/`
- Bundled skills that teach agents the CLI: `skills/`, `resources/skills/`
- MCP servers: one list per host, sign-in once, choose agents and workspaces, import existing: `main/mcp-servers/`, `main/mcp-skills/`

## External services — M6

- GitHub: issues, pull requests, reviews, checks, auto-merge, stacked PRs, Actions, Projects views: `main/github/`, `ui/github/`, `ui/github-project/`
- GitLab issues and merge requests: `main/gitlab/`, `ui/gitlab/`
- Bitbucket, Gitea and Azure DevOps reviews: `main/bitbucket/`, `main/gitea/`, `main/azure-devops/`
- Linear browsing and editing, in the UI and CLI: `main/linear/`, `cli/linear/`
- Jira browsing and editing, in the UI and CLI: `main/jira/`, `cli/jira/`
- Unified task page and starting a workspace from an item: `ui/task-page/`, `shared/work-items/`
- Sending failed checks and review comments back to an agent: `ui/right-sidebar/checks-panel/`
- Provider credential storage and API rate budget display: `main/credentials/`, `main/github/api/`
- (new) Link previews: `main/link-preview/`

## Remote — M7

- SSH targets: config import, host keys, passphrases, MFA, Kerberos, FIDO2: `main/ssh/`, `ui/ssh-host-form/`, `ui/ssh-authentication/`
- Remote files, git and terminals over SSH, with reconnect and host recovery: `main/ssh/`, `ui/ssh-host-recovery/`
- Port forwarding: `main/ssh/port-forwarding/`
- (new) Plain SSH terminals without a server on the host: `ui/plain-ssh-terminal/`
- CLI bridge usable on the SSH host: `main/ssh/`
- Remote Orca server (`serve`), run as a service, with access links and device revocation: `main/server/`, `cli/server/`
- Installing, updating and rolling back a managed server on a host: `main/managed-server/`, `ui/managed-runtime/`
- Host picker and host identity across the UI: `ui/host-picker/`, `ui/machine-identity/`, `shared/execution-host/`
- Per-workspace VMs and environments from recipes, with suspend, resume and cleanup: `main/ephemeral-vm/`, `main/environment-providers/`
- (new) Network settings, proxy and remote policies: `main/network/`, `main/remote-policies/`
- (new) Web client: the user interface in a browser, connected to a server: `renderer/web/`, `shared/web-client/`

## Browser and device control — M8

- Built-in browser tabs per worktree, downloads, site settings, certificate trust: `main/browser/`, `ui/browser-pane/`
- Profiles, browser identity and cookie import: `main/browser/identity/`, `main/browser/cookies/`
- (new) Password manager, passkeys and Chrome extensions: `main/browser-passwords/`, `main/browser/webauthn/`, `main/browser/extensions/`
- (new) Memory saver, viewport emulation, link routing and remote-workspace browsing: `main/browser/`, `docs/browser/overview.mdx`
- Design mode: pick an element and send markup, styles and a screenshot to an agent; page annotations: `main/browser/element-grab/`
- Browser automation from the CLI: snapshot, click, fill, network, storage, cookies, dialogs: `cli/browser/`, `main/browser/cdp/`
- Computer use: list apps and windows, read UI state, click, type: `main/computer/`, `native/computer-use-linux/`
- Android emulator pane and control: `main/emulator/android/`, `ui/emulator-pane/`
- iOS simulator pane and control (macOS only): `main/emulator/`, `cli/emulator/`

## Bots, plugins, mobile and voice — M9

### Bots

- Create bots from scratch or templates, organize them in folders, set launch settings: `main/bots/`, `ui/bots/`
- Bot soul and memory as editable Markdown files: `main/bots/`, `shared/bot-memory-lines.ts`
- Bot chats, groups, work items with owners and waiting states, "needs you": `main/bots/`, `shared/bots/`
- Bot schedules and triggers, and an idle "look around": `main/automations/`, `main/bots/`
- Access rules: who may ask, what a bot may reach, taking access back: `main/bots/`, `shared/connector-bot-access-contract.ts`
- Team sharing and "shared with me" bots on other people's machines: `main/bots/`
- Import of existing bots and agent setups: `cli/bots/`, `docs/bots/import.mdx`
- (new) Generated bot avatars: `main/avatar-generation/`

### Integrations

- Chat apps: Slack, Discord, Telegram, Lark/Feishu, iMessage: `cli/slack/`, `main/connector-cloud/`, `main/telegram/`, `main/lark/`, `main/imessage/`
- GitHub and Linear as places to ask a bot: `main/connector-cloud/`
- Google Gmail, Calendar, Drive, Docs, Sheets and contacts, with guided setup: `main/google/`, `cli/google/`
- Composio for other apps: `main/composio/`
- Hosted connector service that delivers events to the machine: `main/connector-cloud/`, `cloud/`

### Artifacts and plugins

- Publish files or pages as shareable artifacts, update and unshare: `main/artifacts/`, `ui/artifacts/`
- Plugins: themes, editors, languages, panels, status items, commands, hooks, isolated frames: `main/plugins/`, `ui/plugins/`
- Plugin consent, catalogs (official, community, private) and updates: `main/plugins/catalog/`, `main/plugins/consent/`
- Plugin developer tools: scaffold, validate, test, hot reload: `cli/plugins/`, `examples/plugins/`

### Mobile server (for Orca's own mobile app)

- Pairing by QR or code, device list and revocation: `main/runtime/rpc/server/pairing/`, `ui/mobile/`, `cli/specs/pair.ts`
- End-to-end encrypted WebSocket session and throttling of unpaired devices: `main/runtime/rpc/mobile/`, `shared/remote-runtime/e2ee/`
- Allow-list of RPC methods a phone may call: `main/runtime/rpc/server/runtime-rpc-mobile-method-allowlist.ts`
- Relay for phones outside the LAN (needs a hosted service; decide separately): `main/runtime/mobile-cloud-relay/`, `cloud/`
- Push notifications to the phone: `main/runtime/push/`
- Data the app needs: hosts, workspaces, sessions, terminal streaming, chat: `main/runtime/rpc/methods/`, `mobile/src/session/`
- Data the app needs: files, source control, PR review, tasks, automations, MCP, accounts, history: `mobile/app/h/[hostId]/`
- Data the app needs: browser view, dictation audio, artifacts, bots: `mobile/src/browser/`, `mobile/src/dictation/`, `mobile/src/bots/`
- Web bundle that the desktop serves to the app for some screens: `shared/mobile-web-bundle/`, `mobile/src/mobile-web-shell/`
- Company sign-in and sign-in to the account from a phone: `mobile/app/sign-in-company.tsx`, `main/phone-account-access/`

### Voice

- Dictation into prompts and terminals with local or cloud speech models, voice detection and cleanup: `main/speech/`, `ui/dictation/`

## Polish and distribution — M10

- Settings window with search: `ui/settings/`, `shared/settings/`
- Administrator-managed configuration: `docs/managed-configuration.mdx`, `main/orca-profiles/managed-policy/`
- App themes, appearance, zoom and fonts: `main/theme/`, `shared/theme/`
- Editable keybindings with conflict handling: `main/keybindings/`, `shared/keybindings/`
- Configurable status bar and right sidebar: `ui/status-bar/`, `ui/right-sidebar/`
- Onboarding, setup guide, feature tips and tours: `ui/onboarding/`, `ui/setup-guide/`, `ui/feature-tips/`, `ui/contextual-tours/`
- UI in 11 languages: `renderer/i18n/`, `shared/i18n/`
- Profiles, with optional cloud account sign-in: `main/orca-profiles/`, `ui/orca-profiles/`
- Import of configuration and projects from other tools (e.g. Conductor): `main/configuration-import/`, `docs/migrate-from-conductor.mdx`
- Crash reports, diagnostics, hang watchdog and performance notices: `main/crash-reporting/`, `main/diagnostics/`, `main/hang-watchdog/`, `main/perf-notices/`
- (new) In-app feedback submission (hosted service): `shared/feedback/`, `main/ipc/feedback/`
- Single instance, startup checks and recovery: `main/startup/`, `main/preflight/`
- (new) Application menu, tray and launcher badge: `main/menu/`, `main/tray/`, `main/dock/`, `native/linux-launcher-badge/`
- (new) Secret storage through the OS keyring: `main/linux-secret-service/`, `main/macos-keychain/`, `main/windows-dpapi/`
- (new) Desktop companion pet: `ui/pet/`, `shared/pets/`
- (new) Custom app icon and "star us" prompt (probably not wanted): `main/ipc/custom-app-icon.ts`, `main/star-nag/`
- Packaging, auto update and uninstall: `config/`, `main/updater/`, `main/uninstall/`, `Casks/`
- X11; macOS (including permission prompts): `main/macos-permissions/`, `native/`
- Windows and WSL hosts, including moving projects into a distro: `main/windows/`, `main/wsl/`, `src/wsl-guest/`, `ui/wsl-move/`

## Not to be built

- Product telemetry: `main/telemetry/`, `shared/telemetry/`, `docs/telemetry.mdx`
- A mobile app of our own (for now): `mobile/`

## Needs a decision: depends on a hosted service

- Connector cloud (bot events from chat apps and webhooks), mobile relay, artifact sharing, cloud accounts and
  team features, plugin catalogs, feedback submission: `cloud/`, `main/connector-cloud/`, `main/artifacts/`

## Looked at only superficially

Nearly everything was identified from the README, docs headings, directory and file names and CLI command names.
No feature's implementation was read, and nothing was run. Treat one line as "this exists here", not as a specification.

- **Thinnest (names only, meaning partly inferred):** renderer internals (`renderer/store/`, `renderer/lib/`,
  `renderer/runtime/`, `renderer/web/`), most of `shared/`, `src/preload/`, `src/packages/`,
  `native/`, `resources/`, `config/`
- **Not opened:** `cloud/` contents, `tests/`, `docs/reference/` plugin documents, `docs/connectors/`
- **Large areas condensed to a few lines, each deserving its own sub-inventory:** bots, connectors, the built-in
  browser, native chat, orchestration, plugins, Google
- **Mobile:** screen list and server file names only; the wire protocol was not read, so compatibility with
  Orca's app remains unverified
- **Web client:** scope unknown; placed in M7 because it is a client of a remote server
