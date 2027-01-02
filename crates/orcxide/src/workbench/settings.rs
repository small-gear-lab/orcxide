// What Escape does in the settings follows Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/settings/navigation/use-settings-keyboard-navigation.ts
//   src/renderer/src/components/settings/navigation/settings-navigation-foundations.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The settings that can be changed in the window, found by typing.

mod agents;
mod command;
mod custom_agents;
mod extensions;
mod passwords;
mod profiles;
mod site_permissions;
#[cfg(test)]
pub(super) use agents::Field as AgentField;
pub(super) use profiles::browser_program;
mod shortcuts;
pub(in crate::workbench) mod source_ai;

use super::keybound::SearchSettings;
use super::rates::keys::Secret;
use super::view::View;
use crate::i18n::{Language, set_language, tr, trf};
use orcxide_core::source_ai::ActionId;
use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{self, Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use toml_edit::{DocumentMut, Item, Table, value};

mod cleanup;
mod colors;
mod general;
mod google;
mod import;
mod looks;
mod mobile_emulator;
mod notifications;
mod terminal;
mod themes_import;

use super::dialog::button;
use super::{Overlay, Workbench};
use crate::browser::address::SearchEngine;
use crate::config::LinkPlacement;
use crate::config::{AndroidGraphics, EmulatorOpening};
use crate::config::{
    CacheDuration, ChangesView, ChatWidth, CompareBase, Config, Contrast, CursorStyle,
    DashboardMode, DictationMode, EscapeStop, FloatingTrigger, GroupOrder, IdleStop, KeepAwake,
    KeepModel, KeyCasing, Ligatures, Percentage, PrRefresh, PredictiveEcho, PredictiveEchoStyle,
    PrefixChoice, SendShortcut, ShortcutPriority, SidebarAppearance, SilenceStop,
    SuggestionPredictor, Surface, TabOrder, ThemeChoice, UnreadBadge, UsageMode,
};
use crate::terminal_import::Source;
#[cfg(test)]
pub(super) use cleanup::Policy as CleanupPolicy;
use orcxide_core::Permissions;

/// How long a second Escape leaves the shortcuts.
const ESCAPE_AGAIN: std::time::Duration = std::time::Duration::from_millis(2200);

/// What the page of the settings adds to its key context.
pub(super) const CONTEXT: &str = "SettingsPage";

/// How a setting is shown and changed.
enum Control {
    /// The design of the cards of the sidebar, with a sample of it.
    CardStyle,
    /// On or off.
    Switch(fn(&Config) -> bool),
    /// One of a few values, and which of them is chosen.
    Choice(&'static [&'static str], fn(&Config) -> &'static str),
    /// As a choice, where the window calls the values otherwise than the file does.
    Named(
        &'static [(&'static str, &'static str)],
        fn(&Config) -> &'static str,
    ),
    /// A number that is typed.
    Number(terminal::Number),
    /// The length of the history.
    Rows,
    /// A text that is typed.
    Text(fn(&Config) -> String),
    /// A key or a cookie that is typed and kept in the keyring.
    Secret(Secret),
    /// A color that is typed.
    Color(fn(&Config) -> String),
    /// The address of a proxy that is typed.
    Proxy(fn(&Config) -> String),
    /// Hosts that are typed with something between them.
    Hosts(fn(&Config) -> String),
    /// On or off in what is kept of how the window is arranged, which is not in the file: read, and turned.
    Kept(fn(&View) -> bool, fn(&mut View)),
    /// The permission that new chats start with, agent by agent, and the way to where it is set.
    ChatPermissions,
    /// The button that uninstalls.
    Uninstall,
    /// The command in `PATH`: whether it is there, and the button that registers or removes it.
    Command,
    /// A button that gives these settings their defaults back.
    Reset(&'static [&'static str]),
    /// The icon in the tray: one of the built in ones, or an image of the user.
    AppIcon,
    /// A font: typed, or chosen among the installed ones.
    Font(fn(&Config) -> String),
    /// The sound of the notifications, from a menu.
    Sound,
    /// The volume of that sound.
    Volume,
    /// Where new workspaces of a project on several hosts are made, from a menu.
    DefaultHost,
    /// The device that is opened, of those there are.
    EmulatorDevice,
    /// "New chats start in": a choice that follows the arrangement of the list until it is made.
    NewChats,
    /// A button that sends a test notification.
    Test,
    /// The agent of a new workspace, from a menu.
    Agent,
    /// The encoding that is tried first for a file that is not UTF-8, from a menu.
    Encoding,
    /// The buttons of the zoom of the window.
    Zoom,
    /// A switch that is on when its key is off.
    Inverse(fn(&Config) -> bool),
    /// One of two choices, for a setting that is off or on.
    Either([&'static str; 2], fn(&Config) -> bool),
    /// The state of the automatic cleanup, and the button that runs it.
    Cleanup,
    /// The terminals that run, with the button that ends them all.
    Sessions,
    /// What is built in, or what a plugin brings for the look.
    Looks(looks::Looks),
}

const USAGE_FORMAT: &str = "appearance.status_bar_usage_format";

/// What a template of [`USAGE_FORMAT`] can name, and what each is.
const USAGE_PLACEHOLDERS: &[(&str, &str)] = &[
    ("{provider}", "provider name"),
    ("{plan}", "plan (Codex)"),
    ("{5h} {7d} {fable} {30d}", "window percentage"),
    ("{5h.reset}", "time until reset, e.g. 3h 15m"),
    ("{5h.resetAt}", "reset clock time, e.g. 20:50"),
    (
        "{buckets}",
        "named usage pools, e.g. Antigravity and Cursor plan pools",
    ),
    ("[ … ]", "dropped when a placeholder inside is empty"),
];

/// The placeholders of [`USAGE_FORMAT`], under its words.
fn usage_placeholders(muted: Hsla) -> Div {
    let rows = USAGE_PLACEHOLDERS.iter().map(|&(token, said)| {
        div()
            .flex()
            .gap_3()
            .child(div().min_w(px(150.)).child(token))
            .child(tr(said))
    });
    div().text_xs().text_color(muted).children(rows)
}

/// What is said under the title of a setting.
fn said_of(key: &str, said: &'static str, muted: Hsla) -> Div {
    div()
        .child(div().text_color(muted).child(tr(said)))
        .children((key == USAGE_FORMAT).then(|| usage_placeholders(muted)))
}

const ANTIGRAVITY_NAMING: &str = "chat.antigravity_chat_naming";
const SHELL_VARIABLES: &str = "chat.shell_variables";

struct Setting {
    /// The table and the key, as in the file.
    key: &'static str,
    section: Section,
    title: &'static str,
    said: &'static str,
    control: Control,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Section {
    #[default]
    General,
    Appearance,
    Editor,
    Terminal,
    /// The agents: which there are, and how each is started.
    Agents,
    /// The switches of bots, and what their computer holds for them.
    Bots,
    /// The chat view of agents.
    Chat,
    SourceControl,
    Notifications,
    Voice,
    Orchestration,
    Shortcuts,
    Plugins,
    /// "Stats & Usage".
    Usage,
    QuickCommands,
    Projects,
    McpServers,
    Accounts,
    Browser,
    /// Android devices and emulators.
    MobileEmulator,
    Integrations,
    Tasks,
    /// "Workspace Cleanup".
    Cleanup,
    /// What Orca offers there.
    Experimental,
    /// Every other setting, written as in the file.
    Values,
}

impl Section {
    const ALL: [Self; 25] = [
        Self::General,
        Self::Appearance,
        Self::Editor,
        Self::Terminal,
        Self::Agents,
        Self::Bots,
        Self::Chat,
        Self::SourceControl,
        Self::Notifications,
        Self::Voice,
        Self::Orchestration,
        Self::Shortcuts,
        Self::Plugins,
        Self::Usage,
        Self::QuickCommands,
        Self::Projects,
        Self::McpServers,
        Self::Accounts,
        Self::Browser,
        Self::MobileEmulator,
        Self::Integrations,
        Self::Tasks,
        Self::Cleanup,
        Self::Experimental,
        Self::Values,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Editor => "Editor",
            Self::Terminal => "Terminal",
            Self::Agents => "Agents",
            Self::Bots => "Bots",
            Self::Chat => "Chat",
            Self::SourceControl => "Source Control",
            Self::Notifications => "Notifications",
            Self::Voice => "Voice",
            Self::Orchestration => "Orchestration",
            Self::Shortcuts => "Shortcuts",
            Self::Plugins => "Plugins",
            Self::Usage => "Stats & Usage",
            Self::QuickCommands => "Quick Commands",
            Self::Projects => "Projects",
            Self::McpServers => "MCP Servers",
            Self::Accounts => "Accounts",
            Self::Browser => "Browser",
            Self::MobileEmulator => "Mobile Emulator",
            Self::Integrations => "Integrations",
            Self::Tasks => "Tasks",
            Self::Cleanup => "Workspace Cleanup",
            Self::Experimental => "Experimental",
            Self::Values => "All values",
        }
    }

    /// Whether it is more than a list of settings.
    const fn draws_itself(self) -> bool {
        matches!(
            self,
            Self::Shortcuts
                | Self::Plugins
                | Self::Usage
                | Self::QuickCommands
                | Self::Projects
                | Self::McpServers
                | Self::Accounts
                | Self::Integrations
        )
    }

    const fn icon(self) -> IconName {
        match self {
            Self::General => IconName::House,
            Self::Appearance => IconName::Palette,
            Self::Editor => IconName::File,
            Self::Terminal => IconName::SquareTerminal,
            Self::Agents => IconName::Bot,
            Self::Bots => IconName::Users,
            Self::Chat => IconName::MessageSquare,
            Self::SourceControl => IconName::GitBranch,
            Self::Notifications => IconName::Bell,
            Self::Voice => IconName::Mic,
            Self::Orchestration => IconName::Network,
            Self::Shortcuts => IconName::Keyboard,
            Self::Plugins => IconName::Puzzle,
            Self::Usage => IconName::ChartColumn,
            Self::QuickCommands => IconName::Zap,
            Self::Projects => IconName::Folder,
            Self::McpServers => IconName::Plug,
            Self::Accounts => IconName::User,
            Self::Browser => IconName::Globe,
            Self::MobileEmulator => IconName::Smartphone,
            Self::Integrations => IconName::Link,
            Self::Tasks => IconName::ListChecks,
            Self::Cleanup => IconName::BrushCleaning,
            Self::Experimental => IconName::FlaskConical,
            Self::Values => IconName::List,
        }
    }
}

const DEFAULT_HOST: &str = "workspaces.default_host";
const NEW_CHATS: &str = "appearance.new_chats_start_in";

const SETTINGS: &[Setting] = &[
    Setting {
        key: "mobile_emulator.enabled",
        section: Section::MobileEmulator,
        title: "Enable mobile emulator",
        said: "Show New Mobile Emulator and let agents connect to the active emulator.",
        control: Control::Switch(|c| c.mobile_emulator.enabled),
    },
    Setting {
        key: "mobile_emulator.opening",
        section: Section::MobileEmulator,
        title: "When opening",
        said: "Only new emulator tabs on this computer use this setting.",
        control: Control::Named(
            &[
                ("last-used", "Last used"),
                ("ask", "Ask every time"),
                ("specific", "Specific device"),
            ],
            |c| match c.mobile_emulator.opening {
                EmulatorOpening::LastUsed => "last-used",
                EmulatorOpening::Ask => "ask",
                EmulatorOpening::Specific => "specific",
            },
        ),
    },
    Setting {
        key: "mobile_emulator.default_device",
        section: Section::MobileEmulator,
        title: "Default device",
        said: "Choose a device. If it’s unavailable, orcxide asks you to pick another.",
        control: Control::EmulatorDevice,
    },
    Setting {
        key: "mobile_emulator.android_graphics",
        section: Section::MobileEmulator,
        title: "Android graphics",
        said: "Renderer for Android virtual devices orcxide starts. AVD setting and Automatic follow each device’s own graphics mode.",
        control: Control::Named(
            &[
                ("auto", "Automatic"),
                ("avd", "AVD setting"),
                ("host", "Host GPU"),
            ],
            |c| match c.mobile_emulator.android_graphics {
                AndroidGraphics::Auto => "auto",
                AndroidGraphics::Avd => "avd",
                AndroidGraphics::Host => "host",
            },
        ),
    },
    Setting {
        key: "agents.permissions",
        section: Section::Agents,
        title: "Permissions",
        said: "Set what agents can do without asking.",
        control: Control::Named(
            &[
                ("ask", "Ask for approval"),
                ("auto", "Approve for me"),
                ("full-access", "Full access"),
                ("own", "Each agent's own settings"),
            ],
            |c| match c.agents.permissions {
                Permissions::Own => "own",
                Permissions::Ask => "ask",
                Permissions::AcceptEdits => "accept-edits",
                Permissions::Auto => "auto",
                Permissions::FullAccess => "full-access",
            },
        ),
    },
    Setting {
        key: "chat.permissions",
        section: Section::Chat,
        title: "Permissions for new chats",
        said: "New chats follow each agent’s permission in Settings → Agents.",
        control: Control::ChatPermissions,
    },
    Setting {
        key: "chat.send_shortcut",
        section: Section::Chat,
        title: "Send messages with",
        said: "Choose Ctrl+Enter or Shift+Enter to add new lines with Enter.",
        control: Control::Named(
            &[
                ("enter", "Enter"),
                ("mod-enter", "Ctrl+Enter"),
                ("shift-enter", "Shift+Enter"),
            ],
            |c| match c.chat.send_shortcut {
                SendShortcut::Enter => "enter",
                SendShortcut::ModEnter => "mod-enter",
                SendShortcut::ShiftEnter => "shift-enter",
            },
        ),
    },
    Setting {
        key: "chat.escape_to_stop",
        section: Section::Chat,
        title: "Stop with Esc",
        said: "How many times to press Esc in the message box to stop the agent. The Stop button always takes one click.",
        control: Control::Named(
            &[
                ("confirm", "Press twice"),
                ("stop", "Press once"),
                ("ignore", "Do nothing"),
            ],
            |c| match c.chat.escape_to_stop {
                EscapeStop::Confirm => "confirm",
                EscapeStop::Stop => "stop",
                EscapeStop::Ignore => "ignore",
            },
        ),
    },
    Setting {
        key: "chat.queue_follow_ups",
        section: Section::Chat,
        title: "Queue follow-ups",
        said: "Hold messages until the turn ends. Ctrl+Enter, or Ctrl+Alt+Enter when Ctrl+Enter sends, reverses this for one message. With an empty box, it sends the first queued message now.",
        control: Control::Switch(|c| c.chat.queue_follow_ups),
    },
    Setting {
        key: "chat.mark_new_messages",
        section: Section::Chat,
        title: "Mark new messages",
        said: "Mark where new messages start when you return. If you were at the latest message, scroll to the marker.",
        control: Control::Switch(|c| c.chat.mark_new_messages),
    },
    Setting {
        key: "chat.composer_spellcheck",
        section: Section::Chat,
        title: "Spellcheck",
        said: "Underline misspellings in the chat box.",
        control: Control::Switch(|c| c.chat.composer_spellcheck),
    },
    Setting {
        key: "chat.opened_pull_requests",
        section: Section::Chat,
        title: "Opened pull requests",
        said: "List pull requests opened each turn with titles and line counts.",
        control: Control::Switch(|c| c.chat.opened_pull_requests),
    },
    Setting {
        key: "chat.inline_visuals",
        section: Section::Chat,
        title: "Inline visuals",
        said: "Let agents include charts, diagrams and mockups in new chats.",
        control: Control::Switch(|c| c.chat.inline_visuals),
    },
    Setting {
        key: "chat.ci_results",
        section: Section::Chat,
        title: "CI results",
        said: "Show CI results for pull requests the agent opened or pushed to.",
        control: Control::Switch(|c| c.chat.ci_results),
    },
    Setting {
        key: "chat.link_previews",
        section: Section::Chat,
        title: "Link previews",
        said: "Hover over web links in chat to preview them. The site can see orcxide's request.",
        control: Control::Switch(|c| c.chat.link_previews),
    },
    Setting {
        key: "chat.link_issue_numbers",
        section: Section::Chat,
        title: "Link #123 to GitHub in chat",
        said: "Open the project's issues and pull requests. owner/repo#123 and full URLs always stay linked.",
        control: Control::Switch(|c| c.chat.link_issue_numbers),
    },
    Setting {
        key: "chat.resume_after_limit",
        section: Section::Chat,
        title: "Resume chats when usage limits reset",
        said: "When the limit resets at a known time, orcxide asks the agent to resume with the same models, including for subagents.",
        control: Control::Switch(|c| c.chat.resume_after_limit),
    },
    Setting {
        key: "chat.resume_interrupted",
        section: Section::Chat,
        title: "Resume running agents on restart",
        said: "Continue interrupted chats when orcxide restarts. After this computer reboots, also reopen supported terminal agents and ask those that were working to continue.",
        control: Control::Switch(|c| c.chat.resume_interrupted),
    },
    Setting {
        key: "chat.auto_name",
        section: Section::Chat,
        title: "Name chats automatically",
        said: "Titles default to the first message.",
        control: Control::Switch(|c| c.chat.auto_name),
    },
    Setting {
        key: ANTIGRAVITY_NAMING,
        section: Section::Chat,
        title: "Generate chat titles with Antigravity",
        said: "Antigravity names chats from the first message using your Google account’s Antigravity quota.",
        control: Control::Switch(|c| c.chat.antigravity_chat_naming),
    },
    Setting {
        key: "chat.continue_in_terminal_button",
        section: Section::Chat,
        title: "Show \"Open a copy in terminal\" button",
        said: "",
        control: Control::Switch(|c| c.chat.continue_in_terminal_button),
    },
    Setting {
        key: "chat.share_shell_variables",
        section: Section::Chat,
        title: "Share shell variables with chats",
        said: "Claude and Codex inherit all exported login shell variables. Turn off to choose which to share.",
        control: Control::Switch(|c| c.chat.share_shell_variables),
    },
    Setting {
        key: SHELL_VARIABLES,
        section: Section::Chat,
        title: "Variables to pass from your shell",
        said: "Always includes PATH, locale and SSH_AUTH_SOCK. Applies when chats start or resume.",
        control: Control::Hosts(|c| c.chat.shell_variables.join(", ")),
    },
    Setting {
        key: "chat.background_compaction",
        section: Section::Chat,
        title: "Background compaction",
        said: "Prepare context summaries while the agent works in Codex, Claude, Pi, and OpenCode 2.3.1+. Precomputed summaries count toward usage even if the chat ends before compacting.",
        control: Control::Switch(|c| c.chat.background_compaction),
    },
    Setting {
        key: "chat.prompt_suggestions",
        section: Section::Chat,
        title: "Suggested prompts",
        said: "Press Tab to accept. Each suggestion counts as an extra Claude or Codex request.",
        control: Control::Switch(|c| c.chat.prompt_suggestions),
    },
    Setting {
        key: "chat.prompt_suggestions_fallback",
        section: Section::Chat,
        title: "Suggest next prompt for other agents",
        said: "Predict follow-ups for Antigravity, OpenCode, Grok, and other ACP chats using a fast sidecar request on an enabled agent.",
        control: Control::Switch(|c| c.chat.prompt_suggestions_fallback),
    },
    Setting {
        key: "chat.suggestion_predictor",
        section: Section::Chat,
        title: "Suggestion predictor",
        said: "Which enabled agent generates sidecar follow-ups when available. Claude and Codex chats always keep their native suggestions.",
        control: Control::Named(
            &[
                ("auto", "Automatic (fastest available)"),
                ("claude", "Claude"),
                ("codex", "Codex"),
            ],
            |c| match c.chat.suggestion_predictor {
                SuggestionPredictor::Auto => "auto",
                SuggestionPredictor::Claude => "claude",
                SuggestionPredictor::Codex => "codex",
            },
        ),
    },
    Setting {
        key: "chat.idle_stop",
        section: Section::Chat,
        title: "Stop idle agents after",
        said: "Free memory until your next message restarts the agent. Choose Never for agents that work between turns.",
        control: Control::Named(
            &[
                ("15m", "15 minutes"),
                ("30m", "30 minutes"),
                ("1h", "1 hour"),
                ("2h", "2 hours"),
                ("4h", "4 hours"),
                ("8h", "8 hours"),
                ("1d", "1 day"),
                ("never", "Never"),
            ],
            |c| match c.chat.idle_stop {
                IdleStop::Quarter => "15m",
                IdleStop::Half => "30m",
                IdleStop::Hour => "1h",
                IdleStop::TwoHours => "2h",
                IdleStop::FourHours => "4h",
                IdleStop::EightHours => "8h",
                IdleStop::Day => "1d",
                IdleStop::Never => "never",
            },
        ),
    },
    Setting {
        key: "chat.idle_compaction",
        section: Section::Chat,
        title: "Compact idle Claude chats",
        said: "When a Claude chat over 200k tokens sits idle for most of an hour, compacts it before Claude's prompt cache expires, so your next message costs far less of your usage. Claude Code does the same in a terminal.",
        control: Control::Switch(|c| c.chat.idle_compaction),
    },
    Setting {
        key: "chat.claude_artifacts",
        section: Section::Chat,
        title: "Claude Artifacts",
        said: "Let Claude publish to claude.ai. Adds context and usage to every request starting with the next agent launch.",
        control: Control::Switch(|c| c.chat.claude_artifacts),
    },
    Setting {
        key: "chat.font_family",
        section: Section::Chat,
        title: "Font family",
        said: "Font used for messages, activity, and the message box.",
        control: Control::Font(|c| c.chat.font_family.clone()),
    },
    Setting {
        key: "chat.text_size",
        section: Section::Chat,
        title: "Text size",
        said: "Applies to messages, activity and input.",
        control: Control::Number(terminal::Number::CHAT_TEXT_SIZE),
    },
    Setting {
        key: "chat.width",
        section: Section::Chat,
        title: "Width",
        said: "Limit the width of messages and the message box.",
        control: Control::Named(
            &[
                ("comfortable", "Comfortable"),
                ("wide", "Wide"),
                ("full", "Full"),
            ],
            |c| match c.chat.width {
                ChatWidth::Comfortable => "comfortable",
                ChatWidth::Wide => "wide",
                ChatWidth::Full => "full",
            },
        ),
    },
    Setting {
        key: "chat.code_size",
        section: Section::Chat,
        title: "Code text size",
        said: "Code blocks, commands and tool output.",
        control: Control::Number(terminal::Number::CHAT_CODE_SIZE),
    },
    Setting {
        key: "chat.line_height",
        section: Section::Chat,
        title: "Line height",
        said: "Line spacing for message paragraphs and lists.",
        control: Control::Number(terminal::Number::CHAT_LINE_HEIGHT),
    },
    Setting {
        key: "chat.contrast",
        section: Section::Chat,
        title: "Contrast",
        said: "Adjust text brightness against the chat background.",
        control: Control::Number(terminal::Number::CHAT_CONTRAST),
    },
    Setting {
        key: "chat.match_terminal",
        section: Section::Chat,
        title: "Match terminal interface",
        said: "Keep chat fonts and colors in sync with your terminal.",
        control: Control::Switch(|c| c.chat.match_terminal),
    },
    Setting {
        key: "chat.reset_appearance",
        section: Section::Chat,
        title: "Reset chat appearance",
        said: "Restore the defaults above.",
        control: Control::Reset(&[
            "chat.font_family",
            "chat.text_size",
            "chat.width",
            "chat.code_size",
            "chat.line_height",
            "chat.contrast",
            "chat.match_terminal",
        ]),
    },
    Setting {
        key: "chat.file_changes",
        section: Section::Chat,
        title: "File changes per turn",
        said: "List changed files and line counts below each reply.",
        control: Control::Switch(|c| c.chat.file_changes),
    },
    Setting {
        key: "chat.show_folder_and_branch",
        section: Section::Chat,
        title: "Show folder and branch",
        said: "",
        control: Control::Switch(|c| c.chat.show_folder_and_branch),
    },
    Setting {
        key: "chat.scroll_to_latest_on_send",
        section: Section::Chat,
        title: "Scroll to latest when sending",
        said: "Follow the reply when you send a message, even if you’ve scrolled up.",
        control: Control::Switch(|c| c.chat.scroll_to_latest_on_send),
    },
    Setting {
        key: "chat.delete_with_workspace",
        section: Section::Chat,
        title: "Delete Claude Code and Codex chats with workspaces",
        said: "Permanently delete Claude Code and Codex transcripts when you delete a workspace.",
        control: Control::Switch(|c| c.chat.delete_with_workspace),
    },
    Setting {
        key: "chat.cache_timer",
        section: Section::Chat,
        title: "Cache timer",
        said: "Show a countdown after a Claude agent becomes idle.",
        control: Control::Switch(|c| c.chat.cache_timer),
    },
    Setting {
        key: "chat.cache_duration",
        section: Section::Chat,
        title: "Timer duration",
        said: "Match this to your provider’s cache TTL.",
        control: Control::Named(&[("5m", "5 minutes"), ("1h", "1 hour")], |c| {
            match c.chat.cache_duration {
                CacheDuration::FiveMinutes => "5m",
                CacheDuration::Hour => "1h",
            }
        }),
    },
    Setting {
        key: "language",
        section: Section::General,
        title: "Language",
        said: "The language of the window",
        control: Control::Choice(Language::CODES, |c| c.language.code()),
    },
    Setting {
        key: "agents.default",
        section: Section::Agents,
        title: "Default agent",
        said: "The agent of a new workspace.",
        control: Control::Agent,
    },
    Setting {
        key: "workspaces.directory",
        section: Section::General,
        title: "Workspace directory",
        said: "Use a relative path like .orca/worktrees per project or an absolute path for a shared folder.",
        control: Control::Text(|c| c.workspaces.directory.clone()),
    },
    Setting {
        key: DEFAULT_HOST,
        section: Section::General,
        title: "Default host for new worktrees",
        said: "Default host for new worktrees when the project is available there.",
        control: Control::DefaultHost,
    },
    Setting {
        key: "workspaces.nest",
        section: Section::General,
        title: "Folder per project",
        said: "Create workspaces inside a repo-named subfolder.",
        control: Control::Switch(|c| c.workspaces.nest),
    },
    Setting {
        key: "workspaces.branch_prefix",
        section: Section::General,
        title: "Branch prefix",
        said: "Use your Git username, a custom prefix or no prefix.",
        control: Control::Named(
            &[
                ("git-username", "Git username"),
                ("custom", "Custom"),
                ("none", "None"),
            ],
            |c| match c.workspaces.branch_prefix {
                PrefixChoice::GitUsername => "git-username",
                PrefixChoice::Custom => "custom",
                PrefixChoice::None => "none",
            },
        ),
    },
    Setting {
        key: "workspaces.branch_prefix_custom",
        section: Section::General,
        title: "Custom branch prefix",
        said: "Prefix added to branch names when creating worktrees.",
        control: Control::Text(|c| c.workspaces.branch_prefix_custom.clone()),
    },
    Setting {
        key: "network.proxy",
        section: Section::General,
        title: "HTTP proxy",
        said: "Leave blank to use system settings and inherited proxy variables.",
        control: Control::Proxy(|c| c.network.proxy.clone().unwrap_or_default()),
    },
    Setting {
        key: "network.no_proxy",
        section: Section::General,
        title: "Proxy bypass rules",
        said: "Optional. Separate hosts with commas, semicolons, or new lines.",
        control: Control::Hosts(|c| c.network.no_proxy.join(", ")),
    },
    Setting {
        key: "machine_name",
        section: Section::General,
        title: "Machine name",
        said: "Choose the name other devices and hosts list this computer under.",
        control: Control::Text(|c| c.machine_name.clone()),
    },
    Setting {
        key: "tabs.confirm_close_pinned",
        section: Section::General,
        title: "Closing a pinned tab",
        said: "",
        control: Control::Switch(|c| c.tabs.confirm_close_pinned),
    },
    Setting {
        key: "appearance.keep_pinned_in_lists",
        section: Section::Appearance,
        title: "Keep pinned worktrees in their lists",
        said: "Show pinned worktrees in All, Project, Status and PR as well as Pinned.",
        control: Control::Switch(|c| c.appearance.keep_pinned_in_lists),
    },
    Setting {
        key: "appearance.pet",
        section: Section::Experimental,
        title: "Pet",
        said: "Show a pet in the bottom right. Use the status bar pet menu to change it, upload an image or hide it.",
        control: Control::Switch(|c| c.appearance.pet),
    },
    Setting {
        key: "appearance.unified_sidebar",
        section: Section::Experimental,
        title: "Unified sidebar",
        said: "Lists your threads and workspaces together in one list, and New opens a start page.",
        control: Control::Switch(|c| c.appearance.unified_sidebar),
    },
    Setting {
        key: NEW_CHATS,
        section: Section::Experimental,
        title: "New chats start in",
        said: "Last workspace opens where you were. New workspace always starts with its own copy.",
        control: Control::NewChats,
    },
    Setting {
        key: "appearance.new_agent_loader",
        section: Section::Experimental,
        title: "New agent loader",
        said: "Show moving dots instead of a spinning ring while an agent works.",
        control: Control::Switch(|c| c.appearance.new_agent_loader),
    },
    Setting {
        key: "workspaces.tidy_shallow_clones",
        section: Section::Experimental,
        title: "Tidy Git storage in shallow clones",
        said: "Combine Git’s pack files when a clone with partial history collects too many, so Git stays fast. orcxide already does this for full clones. Needs Git 2.56 or later.",
        control: Control::Switch(|c| c.workspaces.tidy_shallow_clones),
    },
    Setting {
        key: "agents.hibernate",
        section: Section::Experimental,
        title: "Put idle agents to sleep",
        said: "Stop idle background agent terminals after a delay. Reopen to resume supported sessions. Agents started by Orcxide keep their launch options. Others may use current defaults. Experimental.",
        control: Control::Switch(|c| c.agents.hibernates()),
    },
    Setting {
        key: "agents.hibernate_after_minutes",
        section: Section::Experimental,
        title: "Sleep after",
        said: "Idle time after a background agent finishes.",
        control: Control::Number(terminal::Number::HIBERNATE_AFTER),
    },
    Setting {
        key: "dashboard.enabled",
        section: Section::Experimental,
        title: "Agent Dashboard",
        said: "Adds an Agent Dashboard entry to the left sidebar. Monitor agents that need you, are working, or are done, with optional idle agents.",
        control: Control::Switch(|c| c.dashboard.enabled),
    },
    Setting {
        key: "dashboard.mode",
        section: Section::Experimental,
        title: "Open as",
        said: "Show the dashboard as an in-window board beside the sidebar or a separate pop-out window.",
        control: Control::Named(
            &[("in-window", "In-window"), ("popout", "Pop-out")],
            |c| match c.dashboard.mode {
                DashboardMode::InWindow => "in-window",
                DashboardMode::Popout => "popout",
            },
        ),
    },
    Setting {
        key: "dashboard.show_idle",
        section: Section::Experimental,
        title: "Show idle agents",
        said: "Include agents that have gone quiet for 30 minutes without reporting completion. Hidden by default.",
        control: Control::Switch(|c| c.dashboard.show_idle),
    },
    Setting {
        key: "tabs.ctrl_tab_order",
        section: Section::General,
        title: "Tab order",
        said: "Cycle through tabs by last use or by position.",
        control: Control::Named(
            &[("mru", "Most recent"), ("sequential", "Tab strip order")],
            |c| match c.tabs.ctrl_tab_order {
                TabOrder::Mru => "mru",
                TabOrder::Sequential => "sequential",
            },
        ),
    },
    Setting {
        key: "tabs.preview_tabs",
        section: Section::General,
        title: "Preview tabs",
        said: "Single-click to reuse a preview tab until you edit or pin it.",
        control: Control::Switch(|c| c.tabs.preview_tabs),
    },
    Setting {
        key: "floating.enabled",
        section: Section::General,
        title: "Enable floating terminal",
        said: "Shows the floating terminal button and panel.",
        control: Control::Switch(|c| c.floating.enabled),
    },
    Setting {
        key: "floating.directory",
        section: Section::General,
        title: "Terminal directory",
        said: "New floating terminals start here.",
        control: Control::Text(|c| c.floating.directory.clone()),
    },
    Setting {
        key: "floating.trigger",
        section: Section::General,
        title: "Toggle button location",
        said: "The keyboard shortcut works regardless of where the toggle is shown.",
        control: Control::Named(
            &[
                ("floating-button", "Floating button"),
                ("status-bar", "Status bar"),
            ],
            |c| match c.floating.trigger {
                FloatingTrigger::FloatingButton => "floating-button",
                FloatingTrigger::StatusBar => "status-bar",
            },
        ),
    },
    Setting {
        key: "tasks.github",
        section: Section::Tasks,
        title: "GitHub",
        said: "Show in Tasks",
        control: Control::Switch(|c| c.tasks.github),
    },
    Setting {
        key: "tasks.gitlab",
        section: Section::Tasks,
        title: "GitLab",
        said: "Show in Tasks",
        control: Control::Switch(|c| c.tasks.gitlab),
    },
    Setting {
        key: "tasks.linear",
        section: Section::Tasks,
        title: "Linear",
        said: "Show in Tasks",
        control: Control::Switch(|c| c.tasks.linear),
    },
    Setting {
        key: "tasks.jira",
        section: Section::Tasks,
        title: "Jira",
        said: "Show in Tasks",
        control: Control::Switch(|c| c.tasks.jira),
    },
    Setting {
        key: "editor.wrap",
        section: Section::Editor,
        title: "Wrap lines in the editor",
        said: "Wrap long lines in file editors instead of requiring horizontal scrolling.",
        control: Control::Kept(|view| !view.no_wrap, |view| view.no_wrap = !view.no_wrap),
    },
    Setting {
        key: "editor.wrap_diffs",
        section: Section::Editor,
        title: "Wrap lines in diffs",
        said: "Wrap long lines in diff editors instead of requiring horizontal scrolling.",
        control: Control::Kept(
            |view| view.diff_wrap,
            |view| view.diff_wrap = !view.diff_wrap,
        ),
    },
    Setting {
        key: "autosave",
        section: Section::General,
        title: "Auto save",
        said: "Save edits after a short pause.",
        control: Control::Switch(|c| c.autosave),
    },
    Setting {
        key: "vim",
        section: Section::General,
        title: "Vim mode",
        said: "Use Vim motions and commands in editable files and diffs.",
        control: Control::Switch(|c| c.vim),
    },
    Setting {
        key: "side_by_side_diff",
        section: Section::General,
        title: "Default diff view",
        said: "Preferred presentation format for showing git diffs by default.",
        control: Control::Either(["Inline", "Side-by-side"], |c| c.side_by_side_diff),
    },
    Setting {
        key: "bots.enabled",
        section: Section::Bots,
        title: "Enable bots",
        said: "Show local and remote bots and let local bots receive messages and run automations. Turning this off hides bots but keeps files, memory and chats.",
        control: Control::Switch(|c| c.bots.enabled),
    },
    Setting {
        key: "confirmations.bot_agent_switch",
        section: Section::Bots,
        title: "Ask before switching a bot’s agent",
        said: "Switching agents in Home Chat also changes the bot’s default agent.",
        control: Control::Switch(|c| c.confirmations.bot_agent_switch),
    },
    Setting {
        key: "bots.queue_follow_ups",
        section: Section::Bots,
        title: "Queue follow-ups while a bot works",
        said: "Wait until the bot finishes. When off, it reads follow-ups at its next step. Slack is unaffected.",
        control: Control::Switch(|c| c.bots.queue_follow_ups),
    },
    Setting {
        key: "bots.use_workers",
        section: Section::Bots,
        title: "Use worker agents",
        said: "Bots hand code work to other agents, so several tasks can run at once. When off, they do it themselves.",
        control: Control::Switch(|c| c.bots.use_workers),
    },
    Setting {
        key: "bots.track_tasks",
        section: Section::Bots,
        title: "Track tasks and questions",
        said: "Bots list them under Needs you and In progress. When off, they are only in the chat.",
        control: Control::Switch(|c| c.bots.track_tasks),
    },
    Setting {
        key: "agents.default_surface",
        section: Section::Agents,
        title: "Open agents as",
        said: "The default for agents on this computer.",
        control: Control::Named(
            &[("terminal", "Terminal"), ("chat", "Chat UI")],
            |c| match c.agents.default_surface {
                Surface::Terminal => "terminal",
                Surface::Chat => "chat",
            },
        ),
    },
    Setting {
        key: "usage.claude_checks",
        section: Section::General,
        title: "Check Claude usage",
        said: "Use your Claude Code login to check usage, credits and inactive accounts. Turn off for terminal readings only.",
        control: Control::Switch(|c| c.usage.claude_checks),
    },
    Setting {
        key: "computer.enabled",
        section: Section::General,
        title: "Computer use",
        said: "Let agents see the screen and use keys and the pointer, on Wayland",
        control: Control::Switch(|c| c.computer.enabled),
    },
    Setting {
        key: "agents.cli_updates",
        section: Section::Agents,
        title: "Agent CLI updates",
        said: "Update supported local CLIs between sessions",
        control: Control::Named(
            &[
                ("off", "Off"),
                ("remind", "Update reminder"),
                ("auto", "Auto-update"),
            ],
            |c| match c.agents.cli_updates.as_str() {
                "off" => "off",
                "remind" => "remind",
                _ => "auto",
            },
        ),
    },
    Setting {
        key: "agents.status_hooks",
        section: Section::Agents,
        title: "Agent status hooks",
        said: "Let agents say what they do, through hooks in their own settings",
        control: Control::Switch(|c| c.agents.status_hooks),
    },
    Setting {
        key: "agents.auto_switch",
        section: Section::Accounts,
        title: "Switch accounts automatically",
        said: "Try the next eligible account when a usage limit is reached.",
        control: Control::Switch(|c| c.agents.auto_switch),
    },
    Setting {
        key: "agents.claude_running_sessions",
        section: Section::Accounts,
        title: "Running Claude terminals",
        said: "Idle sessions resume on the new account. You can restart busy sessions manually.",
        control: Control::Named(
            &[
                ("ask", "Restart idle sessions"),
                ("restart", "Always restart"),
                ("keep", "Never restart"),
            ],
            |c| match c.agents.claude_running_sessions.as_str() {
                "restart" => "restart",
                "keep" => "keep",
                _ => "ask",
            },
        ),
    },
    Setting {
        key: "agents.trust_folders",
        section: Section::Agents,
        title: "Automatically trust folders for agents",
        said: "Agents launched by orcxide skip the trust prompt and load project hooks and settings immediately. Turn off here or per project to allow prompts. Unattended runs may pause until you answer. Existing trust stays in place.",
        control: Control::Switch(|c| c.agents.trust_folders),
    },
    Setting {
        key: "agents.name_tabs",
        section: Section::Agents,
        title: "Name tabs automatically",
        said: "Titles come from the first agent prompt unless you rename the tab.",
        control: Control::Switch(|c| c.agents.name_tabs),
    },
    Setting {
        key: "agents.codex_own_server",
        section: Section::Agents,
        title: "Separate server per Codex terminal",
        said: "New terminals track status and close independently. Turn off for Codex’s agents overview.",
        control: Control::Switch(|c| c.agents.codex_own_server),
    },
    Setting {
        key: "agents.codex_share_history",
        section: Section::Agents,
        title: "Share Codex history across accounts",
        said: "Resume chats across Codex accounts, including ~/.codex. Turning this off leaves shared history intact.",
        control: Control::Switch(|c| c.agents.codex_share_history),
    },
    Setting {
        key: "agents.codex_shared_server_warning",
        section: Section::Agents,
        title: "Warn about shared Codex servers",
        said: "Manually started Codex sessions may show the wrong status on a shared server.",
        control: Control::Switch(|c| c.agents.codex_shared_server_warning),
    },
    Setting {
        key: "drafts.auto_rename_branch",
        section: Section::General,
        title: "Automatically rename branches and worktrees",
        said: "Rename the auto-generated branch based on the work once an agent starts.",
        control: Control::Switch(|c| c.drafts.auto_rename_branch),
    },
    Setting {
        key: "uninstall",
        section: Section::General,
        title: "Uninstall orcxide",
        said: "Remove agent hooks, the orcxide command, its desktop entry and hooks on SSH hosts.",
        control: Control::Uninstall,
    },
    Setting {
        key: "command_line",
        section: Section::General,
        title: "orcxide in other terminals",
        said: "Register `orcxide` in ~/.local/bin.",
        control: Control::Command,
    },
    Setting {
        key: "updates.check_automatically",
        section: Section::General,
        title: "Check for updates automatically",
        said: "Checks in the background and notifies you when an update is ready.",
        control: Control::Switch(|c| c.updates.check_automatically),
    },
    Setting {
        key: "files.follow_symlinks",
        section: Section::General,
        title: "Follow symlinked directories",
        said: "Include linked folders in Quick Open and expand local links in File Explorer.",
        control: Control::Switch(|c| c.files.follow_symlinks),
    },
    Setting {
        key: "files.show_ignored",
        section: Section::General,
        title: "Show Git-ignored files",
        said: "Files matched by .gitignore.",
        control: Control::Switch(|c| c.files.show_ignored),
    },
    Setting {
        key: "workspaces.hide_external",
        section: Section::General,
        title: "External worktrees",
        said: "Show the worktrees that were made outside orcxide.",
        control: Control::Inverse(|c| c.workspaces.hide_external),
    },
    Setting {
        key: "confirmations.running",
        section: Section::General,
        title: "Closing a running chat or terminal",
        said: "Ask before stopping an agent or command that’s still running.",
        control: Control::Switch(|c| c.confirmations.running),
    },
    Setting {
        key: "confirmations.workspaces",
        section: Section::General,
        title: "Deleting a workspace",
        said: "",
        control: Control::Switch(|c| c.confirmations.workspaces),
    },
    Setting {
        key: "confirmations.threads",
        section: Section::General,
        title: "Deleting a thread",
        said: "",
        control: Control::Switch(|c| c.confirmations.threads),
    },
    Setting {
        key: "confirmations.automations",
        section: Section::General,
        title: "Deleting an automation",
        said: "Its run history is deleted too.",
        control: Control::Switch(|c| c.confirmations.automations),
    },
    Setting {
        key: "confirmations.chats",
        section: Section::General,
        title: "Deleting a chat",
        said: "",
        control: Control::Switch(|c| c.confirmations.chats),
    },
    Setting {
        key: "confirmations.artifacts",
        section: Section::General,
        title: "Deleting an artifact",
        said: "Anyone with its public link loses access.",
        control: Control::Switch(|c| c.confirmations.artifacts),
    },
    Setting {
        key: "confirmations.codex_reset",
        section: Section::General,
        title: "Using a Codex reset",
        said: "Ask before a rate-limit reset credit of Codex is used.",
        control: Control::Switch(|c| c.confirmations.codex_reset),
    },
    Setting {
        key: "theme",
        section: Section::Appearance,
        title: "Theme",
        said: "Colors: dark, light, or as the desktop says",
        control: Control::Choice(&["system", "dark", "light"], |c| match c.theme {
            ThemeChoice::System => "system",
            ThemeChoice::Dark => "dark",
            ThemeChoice::Light => "light",
        }),
    },
    Setting {
        key: "plugin_theme_light",
        section: Section::Appearance,
        title: "Light theme",
        said: "App colors for this mode.",
        control: Control::Looks(looks::Looks::Theme(crate::plugins::Mode::Light)),
    },
    Setting {
        key: "plugin_theme_dark",
        section: Section::Appearance,
        title: "Dark theme",
        said: "App colors for this mode.",
        control: Control::Looks(looks::Looks::Theme(crate::plugins::Mode::Dark)),
    },
    Setting {
        key: "editor_theme_light",
        section: Section::Appearance,
        title: "Light editor theme",
        said: "Editor, diff and notebook colors in light mode.",
        control: Control::Looks(looks::Looks::EditorTheme(crate::plugins::Mode::Light)),
    },
    Setting {
        key: "editor_theme_dark",
        section: Section::Appearance,
        title: "Dark editor theme",
        said: "Editor, diff and notebook colors in dark mode.",
        control: Control::Looks(looks::Looks::EditorTheme(crate::plugins::Mode::Dark)),
    },
    Setting {
        key: "icon_theme",
        section: Section::Appearance,
        title: "Icon theme",
        said: "File and folder icons from an enabled plugin.",
        control: Control::Looks(looks::Looks::Icons),
    },
    Setting {
        key: "appearance.reduce_visual_effects",
        section: Section::Appearance,
        title: "Reduce visual effects",
        said: "Turn off animations of menus, dialogs and scrolling.",
        control: Control::Switch(|c| c.appearance.reduce_visual_effects),
    },
    Setting {
        key: "appearance.show_tasks_button",
        section: Section::Appearance,
        title: "Show Tasks button",
        said: "Show the Tasks button at the top of the left sidebar.",
        control: Control::Switch(|c| c.appearance.show_tasks_button),
    },
    Setting {
        key: "appearance.show_automations_button",
        section: Section::Appearance,
        title: "Show Automations button",
        said: "Show the Automations button at the top of the left sidebar.",
        control: Control::Switch(|c| c.appearance.show_automations_button),
    },
    Setting {
        key: "appearance.show_artifacts_button",
        section: Section::Appearance,
        title: "Show Artifacts button",
        said: "Show the Artifacts button at the top of the left sidebar.",
        control: Control::Switch(|c| c.appearance.show_artifacts_button),
    },
    Setting {
        key: "appearance.show_skills_button",
        section: Section::Appearance,
        title: "Show Skills button",
        said: "Show the Skills button at the top of the left sidebar.",
        control: Control::Switch(|c| c.appearance.show_skills_button),
    },
    Setting {
        key: "appearance.show_status_bar",
        section: Section::Appearance,
        title: "Show Status Bar",
        said: "Show the status bar at the bottom of the window.",
        control: Control::Switch(|c| c.appearance.show_status_bar),
    },
    Setting {
        key: "appearance.show_titlebar_app_name",
        section: Section::Appearance,
        title: "Show Titlebar App Name",
        said: "Show Orcxide in the titlebar.",
        control: Control::Switch(|c| c.appearance.show_titlebar_app_name),
    },
    Setting {
        key: "appearance.tiling_window_mode",
        section: Section::Appearance,
        title: "Tiling window manager mode",
        said: "Hide minimize and maximize controls and move tabs to the top. Use your window manager to move or resize orcxide.",
        control: Control::Switch(|c| c.appearance.tiling_window_mode),
    },
    Setting {
        key: "appearance.sidebar_appearance",
        section: Section::Appearance,
        title: "Sidebar appearance",
        said: "The background of the left sidebar.",
        control: Control::Named(&[("default", "Default"), ("tinted", "Tinted")], |c| match c
            .appearance
            .sidebar_appearance
        {
            SidebarAppearance::Default => "default",
            SidebarAppearance::Tinted => "tinted",
        }),
    },
    Setting {
        key: "appearance.sidebar_tint_color",
        section: Section::Appearance,
        title: "Sidebar tint",
        said: "Color added to the sidebar background.",
        control: Control::Color(|c| c.appearance.sidebar_tint_color.clone()),
    },
    Setting {
        key: "appearance.sidebar_tint_strength",
        section: Section::Appearance,
        title: "Tint strength",
        said: "Adjust the sidebar tint intensity.",
        control: Control::Number(terminal::Number::SIDEBAR_TINT),
    },
    Setting {
        key: "appearance.card_style",
        section: Section::Appearance,
        title: "Card style",
        said: "How workspace cards look.",
        control: Control::CardStyle,
    },
    Setting {
        key: "appearance.window_material",
        section: Section::Appearance,
        title: "Window material",
        said: "What shows behind translucent terminals. Requires restart.",
        control: Control::Named(&[("off", "Opaque"), ("translucent", "Translucent")], |c| {
            c.appearance.window_material.code()
        }),
    },
    Setting {
        key: "appearance.status_bar_ssh",
        section: Section::Appearance,
        title: "Remote hosts",
        said: "Connection status for SSH hosts.",
        control: Control::Switch(|c| c.appearance.status_bar_ssh),
    },
    Setting {
        key: "appearance.status_bar_resources",
        section: Section::Appearance,
        title: "Resource manager",
        said: "Open Resource Manager for CPU, memory, sessions, daemon controls and disk scans.",
        control: Control::Switch(|c| c.appearance.status_bar_resources),
    },
    Setting {
        key: "appearance.status_bar_ports",
        section: Section::Appearance,
        title: "Ports",
        said: "See workspace ports and external listeners.",
        control: Control::Switch(|c| c.appearance.status_bar_ports),
    },
    Setting {
        key: USAGE_FORMAT,
        section: Section::Appearance,
        title: "Usage format",
        said: "Use placeholders to format each provider’s usage in the status bar.",
        control: Control::Text(|c| c.appearance.status_bar_usage_format.clone()),
    },
    Setting {
        key: "appearance.ui_zoom",
        section: Section::Appearance,
        title: "UI zoom",
        said: "Scale the entire application interface.",
        control: Control::Zoom,
    },
    Setting {
        key: "appearance.font_family",
        section: Section::Appearance,
        title: "Interface font",
        said: "Choose the font used by the orcxide interface.",
        control: Control::Font(|c| c.appearance.font_family.clone()),
    },
    Setting {
        key: "appearance.app_icon",
        section: Section::Appearance,
        title: "App icon",
        said: "Appears in the system tray.",
        control: Control::AppIcon,
    },
    Setting {
        key: "window.minimize_to_tray_on_close",
        section: Section::Appearance,
        title: "Minimize to tray on close",
        said: "Close the window to keep orcxide running in the tray. On Linux without a detected tray, orcxide minimizes.",
        control: Control::Switch(|c| c.window.minimize_to_tray_on_close),
    },
    Setting {
        key: "orchestration.max_depth",
        section: Section::Orchestration,
        title: "Worker nesting limit",
        said: "Set how many levels of workers can run. At 1, only the coordinator can start workers.",
        control: Control::Number(terminal::Number::WORKER_DEPTH),
    },
    Setting {
        key: "orchestration.auto_release",
        section: Section::Orchestration,
        title: "Auto-close finished workers",
        said: "Close the worker’s terminal 2 minutes after it finishes unless you choose Keep open. A worker still at work is left until it is done.",
        control: Control::Switch(|c| c.orchestration.auto_release),
    },
    Setting {
        key: "orchestration.coordinator_approvals",
        section: Section::Orchestration,
        title: "Let coordinators approve worker permissions",
        said: "Coordinators can approve a request with a reason. You can still allow or deny it. The first answer counts.",
        control: Control::Switch(|c| c.orchestration.coordinator_approvals),
    },
    Setting {
        key: "voice.enabled",
        section: Section::Voice,
        title: "Dictation",
        said: "Turn on to dictate with its shortcut in any pane.",
        control: Control::Switch(|c| c.voice.enabled),
    },
    Setting {
        key: "voice.mode",
        section: Section::Voice,
        title: "Mode",
        said: "Auto starts and stops with a press, or records while the keys are held.",
        control: Control::Named(
            &[("auto", "Auto"), ("hold", "Hold"), ("toggle", "Toggle")],
            |c| match c.voice.mode {
                DictationMode::Auto => "auto",
                DictationMode::Hold => "hold",
                DictationMode::Toggle => "toggle",
            },
        ),
    },
    Setting {
        key: "voice.language",
        section: Section::Voice,
        title: "Language",
        said: "The language you speak.",
        control: Control::Choice(
            &[
                "auto", "en", "de", "es", "fr", "ja", "ko", "pt", "ru", "tr", "zh",
            ],
            |c| {
                ["en", "de", "es", "fr", "ja", "ko", "pt", "ru", "tr", "zh"]
                    .into_iter()
                    .find(|code| *code == c.voice.language)
                    .unwrap_or("auto")
            },
        ),
    },
    Setting {
        key: "voice.remove_filler_words",
        section: Section::Voice,
        title: "Remove filler words",
        said: "Drops “um” and “uh”.",
        control: Control::Switch(|c| c.voice.remove_filler_words),
    },
    // Only a program that was built for a graphics card has this switch, which would otherwise do nothing.
    #[cfg(feature = "voice-gpu")]
    Setting {
        key: "voice.speech_gpu",
        section: Section::Voice,
        title: "Use GPU",
        said: "Turn off if dictation freezes your computer.",
        control: Control::Switch(|c| c.voice.speech_gpu),
    },
    Setting {
        key: "voice.repo_name_hint",
        section: Section::Voice,
        title: "Use the repo name as a hint",
        said: "Helps recognize the repo's name.",
        control: Control::Switch(|c| c.voice.repo_name_hint),
    },
    Setting {
        key: "voice.stop_after_silence",
        section: Section::Voice,
        title: "Stop after silence",
        said: "Ends dictation when you stop talking.",
        control: Control::Named(
            &[
                ("off", "Off"),
                ("30", "30 seconds"),
                ("60", "1 minute"),
                ("120", "2 minutes"),
            ],
            |c| match c.voice.stop_after_silence {
                SilenceStop::Off => "off",
                SilenceStop::HalfMinute => "30",
                SilenceStop::Minute => "60",
                SilenceStop::TwoMinutes => "120",
            },
        ),
    },
    Setting {
        key: "voice.keep_model_loaded",
        section: Section::Voice,
        title: "Keep model loaded",
        said: "Dictation starts at once while it’s loaded.",
        control: Control::Named(
            &[
                ("never", "Never"),
                ("5", "5 minutes"),
                ("15", "15 minutes"),
                ("60", "1 hour"),
                ("always", "Always"),
            ],
            |c| match c.voice.keep_model_loaded {
                KeepModel::Never => "never",
                KeepModel::FiveMinutes => "5",
                KeepModel::Quarter => "15",
                KeepModel::Hour => "60",
                KeepModel::Always => "always",
            },
        ),
    },
    Setting {
        key: "voice.ai_cleanup_instructions",
        section: Section::Voice,
        title: "Instructions",
        said: "Leave empty for the built-in ones.",
        control: Control::Text(|c| c.voice.ai_cleanup_instructions.clone()),
    },
    Setting {
        key: "voice.correction_word",
        section: Section::Voice,
        title: "Correction word",
        said: "Say it to take back what you just said.",
        control: Control::Text(|c| c.voice.correction_word.clone()),
    },
    Setting {
        key: "usage.percentage",
        section: Section::Appearance,
        title: "Usage percentages",
        said: "Show usage as a percentage used or remaining.",
        control: Control::Named(&[("used", "Used"), ("remaining", "Remaining")], |c| match c
            .usage
            .percentage
        {
            Percentage::Used => "used",
            Percentage::Remaining => "remaining",
        }),
    },
    Setting {
        key: "usage.mode",
        section: Section::Appearance,
        title: "Usage display",
        said: "Show one headline number per provider in the status bar, or every limit.",
        control: Control::Named(
            &[("compact", "Compact"), ("detailed", "Detailed")],
            |c| match c.usage.mode {
                UsageMode::Compact => "compact",
                UsageMode::Detailed => "detailed",
            },
        ),
    },
    Setting {
        key: "usage.claude",
        section: Section::Appearance,
        title: "Claude usage",
        said: "Show Claude's usage limits in the status bar.",
        control: Control::Switch(|c| c.usage.claude),
    },
    Setting {
        key: "usage.codex",
        section: Section::Appearance,
        title: "Codex usage",
        said: "Show Codex's usage limits in the status bar.",
        control: Control::Switch(|c| c.usage.codex),
    },
    Setting {
        key: "usage.others.kimi",
        section: Section::Appearance,
        title: "Kimi usage",
        said: "Show Kimi's usage limits in the status bar.",
        control: Control::Switch(|c| c.usage.others.kimi),
    },
    Setting {
        key: "usage.others.grok",
        section: Section::Appearance,
        title: "Grok usage",
        said: "Show Grok's usage limits in the status bar.",
        control: Control::Switch(|c| c.usage.others.grok),
    },
    Setting {
        key: "usage.others.gemini",
        section: Section::Appearance,
        title: "Gemini usage",
        said: "Show Gemini token and cost usage in the status bar.",
        control: Control::Switch(|c| c.usage.others.gemini),
    },
    Setting {
        key: "usage.others.antigravity",
        section: Section::Appearance,
        title: "Antigravity usage",
        said: "Show Antigravity subscription usage in the status bar.",
        control: Control::Switch(|c| c.usage.others.antigravity),
    },
    Setting {
        key: "usage.others.opencode_go",
        section: Section::Appearance,
        title: "OpenCode Go usage",
        said: "Show OpenCode Go token and cost usage in the status bar.",
        control: Control::Switch(|c| c.usage.others.opencode_go),
    },
    Setting {
        key: "usage.others.minimax",
        section: Section::Appearance,
        title: "MiniMax usage",
        said: "Show MiniMax subscription usage in the status bar.",
        control: Control::Switch(|c| c.usage.others.minimax),
    },
    Setting {
        key: "usage.others.cursor",
        section: Section::Appearance,
        title: "Cursor usage",
        said: "Show Cursor plan usage from the Cursor sign-in on this computer.",
        control: Control::Switch(|c| c.usage.others.cursor),
    },
    Setting {
        key: "usage.others.copilot",
        section: Section::Appearance,
        title: "Copilot usage",
        said: "Show Copilot usage limits in the status bar.",
        control: Control::Switch(|c| c.usage.others.copilot),
    },
    Setting {
        key: "usage.others.zcode",
        section: Section::Appearance,
        title: "ZCode usage",
        said: "Show ZCode Coding Plan quota usage in the status bar.",
        control: Control::Switch(|c| c.usage.others.zcode),
    },
    Setting {
        key: "usage.others.muse",
        section: Section::Appearance,
        title: "Muse usage",
        said: "Show Muse subscription quota in the status bar.",
        control: Control::Switch(|c| c.usage.others.muse),
    },
    Setting {
        key: "usage.others.deepseek",
        section: Section::Appearance,
        title: "DeepSeek balance",
        said: "Show your DeepSeek API prepaid balance in the status bar.",
        control: Control::Switch(|c| c.usage.others.deepseek),
    },
    Setting {
        key: "usage.others.mistral_vibe",
        section: Section::Appearance,
        title: "Mistral Vibe usage",
        said: "Show Mistral Vibe usage limits in the status bar.",
        control: Control::Switch(|c| c.usage.others.mistral_vibe),
    },
    Setting {
        key: "usage_accounts.gemini_cli_oauth",
        section: Section::Accounts,
        title: "Use Gemini CLI credentials (experimental)",
        said: "Show Gemini token and cost usage in the status bar.",
        control: Control::Switch(|c| c.usage_accounts.gemini_cli_oauth),
    },
    Setting {
        key: "usage_accounts.deepseek_api_key",
        section: Section::Accounts,
        title: "DeepSeek API",
        said: "Track your DeepSeek API prepaid balance in the status bar and on mobile.",
        control: Control::Secret(Secret::DeepSeek),
    },
    Setting {
        key: "usage_accounts.minimax_api_key",
        section: Section::Accounts,
        title: "MiniMax API key",
        said: "Paste the API key from your MiniMax console → API keys. Stored locally and sent to the selected MiniMax endpoint for usage refreshes. The API key takes priority over the cookie.",
        control: Control::Secret(Secret::MiniMaxKey),
    },
    Setting {
        key: "usage_accounts.minimax_cookie",
        section: Section::Accounts,
        title: "MiniMax session cookie",
        said: "Paste your MiniMax session cookie for local rate-limit fetching.",
        control: Control::Secret(Secret::MiniMaxCookie),
    },
    Setting {
        key: "usage_accounts.minimax_group_id",
        section: Section::Accounts,
        title: "MiniMax group ID",
        said: "Change only if MiniMax reports usage for the wrong workspace or model.",
        control: Control::Text(|c| c.usage_accounts.minimax_group_id.clone()),
    },
    Setting {
        key: "usage_accounts.minimax_models",
        section: Section::Accounts,
        title: "MiniMax models",
        said: "Optional comma-separated model names. Leave as general unless MiniMax returns a model-specific error.",
        control: Control::Text(|c| c.usage_accounts.minimax_models.clone()),
    },
    Setting {
        key: "usage_accounts.minimax_mainland",
        section: Section::Accounts,
        title: "MiniMax endpoint",
        said: "Stored locally and sent to the selected MiniMax endpoint for usage refreshes.",
        control: Control::Either(["platform.minimax.io", "www.minimax.cn"], |c| {
            c.usage_accounts.minimax_mainland
        }),
    },
    Setting {
        key: "usage_accounts.opencode_go_api_key",
        section: Section::Accounts,
        title: "OpenCode Go API key",
        said: "Show OpenCode Go usage in the status bar. Only legacy OpenCode Black accounts need a session cookie.",
        control: Control::Secret(Secret::OpenCodeGoKey),
    },
    Setting {
        key: "usage_accounts.opencode_go_cookie",
        section: Section::Accounts,
        title: "OpenCode Go session cookie",
        said: "Configure OpenCode Go provider settings.",
        control: Control::Secret(Secret::OpenCodeGoCookie),
    },
    Setting {
        key: "usage_accounts.opencode_go_workspace",
        section: Section::Accounts,
        title: "OpenCode Go workspace ID",
        said: "Configure OpenCode Go provider settings.",
        control: Control::Text(|c| c.usage_accounts.opencode_go_workspace.clone()),
    },
    Setting {
        key: "usage_accounts.zcode_api_key",
        section: Section::Accounts,
        title: "GLM Coding Plan",
        said: "Show GLM Coding Plan usage in the status bar with a Z.AI or Zhipu API key. No ZCode CLI required.",
        control: Control::Secret(Secret::ZCode),
    },
    Setting {
        key: "usage_accounts.zcode_zhipu",
        section: Section::Accounts,
        title: "GLM Coding Plan site",
        said: "Choose Z.AI for international plans or Zhipu BigModel for mainland China.",
        control: Control::Either(["Z.AI", "Zhipu · BigModel (open.bigmodel.cn)"], |c| {
            c.usage_accounts.zcode_zhipu
        }),
    },
    Setting {
        key: "usage_history.claude",
        section: Section::Usage,
        title: "Enable Claude usage analytics",
        said: "Reads local Claude usage logs to show token, model, and session stats.",
        control: Control::Switch(|c| c.usage_history.claude),
    },
    Setting {
        key: "usage_history.codex",
        section: Section::Usage,
        title: "Enable Codex usage analytics",
        said: "Reads local Codex usage logs to show token, model, and session stats.",
        control: Control::Switch(|c| c.usage_history.codex),
    },
    Setting {
        key: "usage_history.opencode",
        section: Section::Usage,
        title: "Enable OpenCode usage analytics",
        said: "Reads local OpenCode usage logs to show token, model, and session stats.",
        control: Control::Switch(|c| c.usage_history.opencode),
    },
    Setting {
        key: "usage_history.muse",
        section: Section::Usage,
        title: "Enable Muse usage analytics",
        said: "Reads local Muse session logs to show token, model, and session stats.",
        control: Control::Switch(|c| c.usage_history.muse),
    },
    Setting {
        key: "font.size",
        section: Section::Terminal,
        title: "Font size",
        said: "Default terminal font size for new panes and live updates.",
        control: Control::Number(terminal::Number::FONT_SIZE),
    },
    Setting {
        key: "font.family",
        section: Section::Terminal,
        title: "Font family",
        said: "Font of the terminal. Empty for the monospace font of the theme.",
        control: Control::Font(|c| c.font.family.clone().unwrap_or_default()),
    },
    Setting {
        key: "font.line_height",
        section: Section::Terminal,
        title: "Line height",
        said: "The height of a line of the terminal, as a multiple of the height of the font.",
        control: Control::Number(terminal::Number::LINE_HEIGHT),
    },
    Setting {
        key: "terminal.predictive_echo",
        section: Section::Terminal,
        title: "Predict typing in remote terminals",
        said: "Display text before the remote host confirms each keystroke to reduce typing lag.",
        control: Control::Named(
            &[("off", "Off"), ("auto", "Auto"), ("always", "Always")],
            |c| match c.terminal.predictive_echo {
                PredictiveEcho::Off => "off",
                PredictiveEcho::Auto => "auto",
                PredictiveEcho::Always => "always",
            },
        ),
    },
    Setting {
        key: "terminal.predictive_echo_style",
        section: Section::Terminal,
        title: "Predicted text style",
        said: "Style typed text until the remote host confirms it.",
        control: Control::Named(
            &[("underline", "Underline"), ("dim", "Dim"), ("none", "None")],
            |c| match c.terminal.predictive_echo_style {
                PredictiveEchoStyle::Underline => "underline",
                PredictiveEchoStyle::Dim => "dim",
                PredictiveEchoStyle::None => "none",
            },
        ),
    },
    Setting {
        key: "terminal.cursor_style",
        section: Section::Terminal,
        title: "Cursor shape",
        said: "Default cursor appearance for orcxide terminal panes.",
        control: Control::Named(
            &[
                ("bar", "Bar"),
                ("block", "Block"),
                ("underline", "Underline"),
            ],
            |c| match c.terminal.cursor_style {
                CursorStyle::Bar => "bar",
                CursorStyle::Block => "block",
                CursorStyle::Underline => "underline",
            },
        ),
    },
    Setting {
        key: "terminal.cursor_blink",
        section: Section::Terminal,
        title: "Blinking cursor",
        said: "Make the selected cursor shape blink.",
        control: Control::Switch(|c| c.terminal.cursor_blink),
    },
    Setting {
        key: "terminal.bold_weight",
        section: Section::Terminal,
        title: "Bold font weight",
        said: "Some fonts use the same face for several weights. If bold looks unchanged, lower the regular weight or switch fonts.",
        control: Control::Number(terminal::Number::BOLD_WEIGHT),
    },
    Setting {
        key: "terminal.bold_bright_colors",
        section: Section::Terminal,
        title: "Bold text in bright colors",
        said: "Use brighter versions of the eight base ANSI colors for bold text.",
        control: Control::Switch(|c| c.terminal.bold_bright_colors),
    },
    Setting {
        key: "terminal.ligatures",
        section: Section::Terminal,
        title: "Font ligatures",
        said: "Auto enables them in the fonts that are known to have them.",
        control: Control::Named(
            &[("auto", "Automatic"), ("on", "On"), ("off", "Off")],
            |c| match c.terminal.ligatures {
                Ligatures::Auto => "auto",
                Ligatures::On => "on",
                Ligatures::Off => "off",
            },
        ),
    },
    Setting {
        key: "terminal.contrast",
        section: Section::Terminal,
        title: "Color contrast",
        said: "Improve readability or keep the app’s original colors.",
        control: Control::Named(
            &[("auto", "Automatic"), ("off", "Off"), ("custom", "Custom")],
            |c| match c.terminal.contrast {
                Contrast::Auto => "auto",
                Contrast::Off => "off",
                Contrast::Custom => "custom",
            },
        ),
    },
    Setting {
        key: "terminal.contrast_ratio",
        section: Section::Terminal,
        title: "Contrast target",
        said: "Higher values increase contrast where possible. Background colors stay unchanged.",
        control: Control::Number(terminal::Number::CONTRAST),
    },
    Setting {
        key: "terminal.background_opacity",
        section: Section::Terminal,
        title: "Background opacity",
        said: "Controls the transparency of the terminal background.",
        control: Control::Number(terminal::Number::BACKGROUND_OPACITY),
    },
    Setting {
        key: "terminal.allow_osc52",
        section: Section::Terminal,
        title: "Allow clipboard writes (OSC 52)",
        said: "Let terminal apps write to your system clipboard, including over SSH.",
        control: Control::Switch(|c| c.terminal.allow_osc52),
    },
    Setting {
        key: "terminal.trim_on_copy",
        section: Section::Terminal,
        title: "Trim indentation on copy",
        said: "Remove only the leading spaces shared by all selected lines.",
        control: Control::Switch(|c| c.terminal.trim_on_copy),
    },
    Setting {
        key: "terminal.scroll_on_input",
        section: Section::Terminal,
        title: "Scroll to bottom on input",
        said: "Jump to the latest output when you type or paste.",
        control: Control::Switch(|c| c.terminal.scroll_on_input),
    },
    Setting {
        key: "terminal.history_per_workspace",
        section: Section::Terminal,
        title: "Save shell history by workspace",
        said: "Applies to new Bash, zsh and fish sessions. Turn off for normal shell history.",
        control: Control::Switch(|c| c.terminal.history_per_workspace),
    },
    Setting {
        key: "terminal.max_terminals",
        section: Section::Terminal,
        title: "Maximum running terminals",
        said: "Limits your running terminals across projects on this host. 0 is no limit.",
        control: Control::Number(terminal::Number::MAX_TERMINALS),
    },
    Setting {
        key: "terminal.sessions",
        section: Section::Terminal,
        title: "Manage sessions",
        said: "Stop sessions or restart the daemon to recover frozen terminals.",
        control: Control::Sessions,
    },
    Setting {
        key: "terminal.cursor_opacity",
        section: Section::Terminal,
        title: "Cursor opacity",
        said: "Opacity of the terminal cursor.",
        control: Control::Number(terminal::Number::OPACITY),
    },
    Setting {
        key: terminal::ROWS,
        section: Section::Terminal,
        title: "Scrollback rows",
        said: "Retained desktop terminal rows for new and open panes.",
        control: Control::Rows,
    },
    Setting {
        key: "font.weight",
        section: Section::Terminal,
        title: "Font weight",
        said: "Controls the terminal text font weight.",
        control: Control::Number(terminal::Number::FONT_WEIGHT),
    },
    Setting {
        key: "terminal.padding_x",
        section: Section::Terminal,
        title: "Horizontal padding",
        said: "Space on each side of the terminal, in pixels.",
        control: Control::Number(terminal::Number::PADDING_X),
    },
    Setting {
        key: "terminal.padding_y",
        section: Section::Terminal,
        title: "Vertical padding",
        said: "Space above and below the terminal, in pixels.",
        control: Control::Number(terminal::Number::PADDING_Y),
    },
    Setting {
        key: "terminal.inactive_pane_opacity",
        section: Section::Terminal,
        title: "Inactive pane opacity",
        said: "Dim panes that don’t have focus.",
        control: Control::Number(terminal::Number::PANE_OPACITY),
    },
    Setting {
        key: "terminal.divider_color_dark",
        section: Section::Terminal,
        title: "Dark divider color",
        said: "Controls the split divider line between panes in dark mode.",
        control: Control::Color(|c| c.terminal.divider_color_dark.clone()),
    },
    Setting {
        key: "terminal.divider_color_light",
        section: Section::Terminal,
        title: "Light divider color",
        said: "Controls the split divider line between panes in light mode.",
        control: Control::Color(|c| c.terminal.divider_color_light.clone()),
    },
    Setting {
        key: "terminal.divider_thickness",
        section: Section::Terminal,
        title: "Divider thickness",
        said: "Width of the line between panes.",
        control: Control::Number(terminal::Number::DIVIDER),
    },
    Setting {
        key: "terminal.scroll_speed",
        section: Section::Terminal,
        title: "Scroll speed",
        said: "Scrollback wheel multiplier.",
        control: Control::Number(terminal::Number::SCROLL),
    },
    Setting {
        key: "terminal.fast_scroll_speed",
        section: Section::Terminal,
        title: "Fast scroll speed",
        said: "Extra multiplier while scrolling with a modifier key.",
        control: Control::Number(terminal::Number::FAST_SCROLL),
    },
    Setting {
        key: "terminal.tui_scroll_speed",
        section: Section::Terminal,
        title: "TUI scroll speed",
        said: "Discrete wheel reports for full-screen terminal apps.",
        control: Control::Number(terminal::Number::TUI_SCROLL),
    },
    Setting {
        key: "terminal.claude_theme_sync",
        section: Section::Terminal,
        title: "Match Claude Code to terminal theme",
        said: "Sync Claude Code colors across this computer, even outside orcxide. Turn off to restore the previous theme. Choosing a theme in Claude Code stops syncing.",
        control: Control::Switch(|c| c.terminal.claude_theme_sync),
    },
    Setting {
        key: "terminal.link_click",
        section: Section::Terminal,
        title: "Plain click",
        said: "Choose what a click does. Ctrl-click always opens the link directly.",
        control: Control::Named(
            &[
                ("actions", "Show actions"),
                ("open", "Open link"),
                ("none", "Require Ctrl-click for files"),
            ],
            |c| c.terminal.link_click.said(),
        ),
    },
    Setting {
        key: "terminal.link_middle_click",
        section: Section::Terminal,
        title: "Middle click",
        said: "Choose what a mouse-wheel click does on a detected terminal URL.",
        control: Control::Named(
            &[
                ("actions", "Show actions"),
                ("open", "Open link"),
                ("none", "Use default behavior"),
            ],
            |c| c.terminal.link_middle_click.said(),
        ),
    },
    Setting {
        key: "terminal.copy_on_select",
        section: Section::Terminal,
        title: "Copy on select",
        said: "Copy selected text in terminals automatically.",
        control: Control::Switch(|c| c.terminal.copy_on_select),
    },
    Setting {
        key: "terminal.middle_click_paste",
        section: Section::Terminal,
        title: "Middle-click paste from selection",
        said: "Paste the Linux selection clipboard with the middle button.",
        control: Control::Switch(|c| c.terminal.middle_click_paste),
    },
    Setting {
        key: "terminal.right_click_to_paste",
        section: Section::Terminal,
        title: "Right-click to paste",
        said: "Right-click pastes. Ctrl+right-click opens the menu.",
        control: Control::Switch(|c| c.terminal.right_click_to_paste),
    },
    Setting {
        key: "terminal.equalize_splits",
        section: Section::Terminal,
        title: "Equalize terminal splits",
        said: "Share space evenly in a row or column when you split or close a pane.",
        control: Control::Switch(|c| c.terminal.equalize_splits),
    },
    Setting {
        key: "terminal.animate_splits",
        section: Section::Terminal,
        title: "Animate terminal splits",
        said: "Smoothly resize panes when you split or close a terminal.",
        control: Control::Switch(|c| c.terminal.animate_splits),
    },
    Setting {
        key: "terminal.focus_follows_mouse",
        section: Section::Terminal,
        title: "Focus follows mouse",
        said: "Hovering a terminal pane activates it without needing to click.",
        control: Control::Switch(|c| c.terminal.focus_follows_mouse),
    },
    Setting {
        key: "terminal.hide_mouse_while_typing",
        section: Section::Terminal,
        title: "Hide mouse while typing",
        said: "Hide the mouse cursor when typing in the terminal.",
        control: Control::Switch(|c| c.terminal.hide_mouse_while_typing),
    },
    Setting {
        key: "terminal.inline_images",
        section: Section::Terminal,
        title: "Inline images",
        said: "Display SIXEL, iTerm2 (IIP) and Kitty graphics in terminals.",
        control: Control::Switch(|c| c.terminal.inline_images),
    },
    Setting {
        key: "terminal.header_image_previews",
        section: Section::Terminal,
        title: "Image previews in pane headers",
        said: "Show recent local images you paste or drop.",
        control: Control::Switch(|c| c.terminal.header_image_previews),
    },
    Setting {
        key: "terminal.word_separators",
        section: Section::Terminal,
        title: "Word separators",
        said: "These characters, including spaces, separate words when you double-click.",
        control: Control::Text(|c| c.terminal.word_separators.clone()),
    },
    Setting {
        key: "terminal.shell",
        section: Section::Terminal,
        title: "Default shell",
        said: "Default shell for new terminal panes. Empty for your login shell.",
        control: Control::Text(|c| c.terminal.shell.clone()),
    },
    Setting {
        key: "terminal.shell_args",
        section: Section::Terminal,
        title: "Shell arguments",
        said: "A list, as [\"-i\"]; [] passes none. Empty starts the shell as a login shell with -l.",
        control: Control::Text(|c| {
            let arguments = c.terminal.shell_args.as_ref();
            arguments.map_or_else(String::new, |of| toml::Value::from(of.clone()).to_string())
        }),
    },
    Setting {
        key: "shortcut_priority",
        section: Section::Shortcuts,
        title: "Terminal shortcuts",
        said: "Choose who handles a shortcut when both orcxide and the terminal use it.",
        control: Control::Choice(&["orcxide-first", "terminal-first"], |c| {
            match c.shortcut_priority {
                ShortcutPriority::OrcxideFirst => "orcxide-first",
                ShortcutPriority::TerminalFirst => "terminal-first",
            }
        }),
    },
    Setting {
        key: "notifications.enabled",
        section: Section::Notifications,
        title: "Enable notifications",
        said: "Native system notifications for background events.",
        control: Control::Switch(|c| c.notifications.enabled),
    },
    Setting {
        key: "notifications.kinds.agent_task_complete",
        section: Section::Notifications,
        title: "Agent task complete",
        said: "A coding agent finishes and becomes idle.",
        control: Control::Switch(|c| c.notifications.kinds.agent_task_complete),
    },
    Setting {
        key: "notifications.kinds.agent_needs_input",
        section: Section::Notifications,
        title: "Agent needs input",
        said: "A coding agent asks for permission or has a question.",
        control: Control::Switch(|c| c.notifications.kinds.agent_needs_input),
    },
    Setting {
        key: "notifications.kinds.terminal_bell",
        section: Section::Notifications,
        title: "Terminal bell",
        said: "A background terminal emits a bell character.",
        control: Control::Switch(|c| c.notifications.kinds.terminal_bell),
    },
    Setting {
        key: "notifications.suppress_when_focused",
        section: Section::Notifications,
        title: "Mute while focused",
        said: "Skip notifications when the triggering worktree is already visible.",
        control: Control::Switch(|c| c.notifications.suppress_when_focused),
    },
    Setting {
        key: "notifications.unread_badge",
        section: Section::Notifications,
        title: "Unread badge",
        said: "Count workspaces with unread activity. Off by default.",
        control: Control::Named(&[("off", "Off"), ("count", "Count")], |c| {
            match c.notifications.unread_badge {
                UnreadBadge::Off => "off",
                UnreadBadge::Count => "count",
            }
        }),
    },
    Setting {
        key: "notifications.sound_id",
        section: Section::Notifications,
        title: "Notification sound",
        said: "Choose the alert Orcxide plays when a desktop notification is delivered.",
        control: Control::Sound,
    },
    Setting {
        key: "notifications.sound_volume",
        section: Section::Notifications,
        title: "Sound volume",
        said: "Of the built-in sounds and of your own file.",
        control: Control::Volume,
    },
    Setting {
        key: "notifications.test",
        section: Section::Notifications,
        title: "Send test notification",
        said: "See and hear what a notification is like.",
        control: Control::Test,
    },
    Setting {
        key: "notifications.sources.hidden_workspaces",
        section: Section::Notifications,
        title: "Notify about hidden workspaces",
        said: "Turn off to mute desktop alerts for workspaces hidden by the sidebar's Hide switches.",
        control: Control::Switch(|c| c.notifications.sources.hidden_workspaces),
    },
    Setting {
        key: "notifications.warnings.disk_almost_full",
        section: Section::Notifications,
        title: "Disk almost full",
        said: "Suggest cleaning up workspaces when your disk is almost full.",
        control: Control::Switch(|c| c.notifications.warnings.disk_almost_full),
    },
    Setting {
        key: "notifications.warnings.hidden_browser_tabs",
        section: Section::Notifications,
        title: "Hidden browser tabs",
        said: "Suggest closing tabs when many hidden browser tabs stay loaded.",
        control: Control::Switch(|c| c.notifications.warnings.hidden_browser_tabs),
    },
    Setting {
        key: "notifications.warnings.large_chat_history",
        section: Section::Notifications,
        title: "Large chat history",
        said: "Suggest deleting old chats when history takes up too much space.",
        control: Control::Switch(|c| c.notifications.warnings.large_chat_history),
    },
    Setting {
        key: "notifications.keep_awake",
        section: Section::Notifications,
        title: "Keep computer awake",
        said: "Agent mode prevents sleep while agents work, even with the lid closed if power settings allow.",
        control: Control::Named(
            &[("on", "On"), ("auto", "Agent"), ("off", "Off")],
            |c| match c.notifications.keep_awake {
                KeepAwake::On => "on",
                KeepAwake::Auto => "auto",
                KeepAwake::Off => "off",
            },
        ),
    },
    Setting {
        key: "notifications.keep_screen_on",
        section: Section::Notifications,
        title: "Keep the screen on",
        said: "The screen stays on while Orcxide keeps this computer awake. When this is off, the screen can turn off and lock.",
        control: Control::Switch(|c| c.notifications.keep_screen_on),
    },
    Setting {
        key: "browser.agent_use",
        section: Section::Browser,
        title: "Agent browser use",
        said: "Let coding agents drive this browser with your logins.",
        control: Control::Switch(|c| c.browser.agent_use.unwrap_or(true)),
    },
    Setting {
        key: "browser.open_links_in_app",
        section: Section::Browser,
        title: "Link routing",
        said: "Open web links in Orcxide. Sign-in pages and ⇧+Ctrl+click use your system browser.",
        control: Control::Switch(|c| c.browser.open_links_in_app),
    },
    Setting {
        key: "browser.open_links_in_app_placement",
        section: Section::Browser,
        title: "Open links as",
        said: "Split opens beside the current pane. Tab opens inside it.",
        control: Control::Named(&[("split", "Split"), ("tab", "Tab")], |c| {
            match c.browser.open_links_in_app_placement {
                LinkPlacement::Split => "split",
                LinkPlacement::Tab => "tab",
            }
        }),
    },
    Setting {
        key: "browser.localhost_worktree_labels",
        section: Section::Browser,
        title: "Localhost worktree labels",
        said: "Give each worktree its own localhost URLs to distinguish tabs.",
        control: Control::Switch(|c| c.browser.localhost_worktree_labels),
    },
    Setting {
        key: "browser.open_links_in_background",
        section: Section::Browser,
        title: "Open links in the background",
        said: "Open links in the orcxide browser without leaving the terminal.",
        control: Control::Switch(|c| c.browser.open_links_in_background),
    },
    Setting {
        key: "browser.open_links_modifier_inverts",
        section: Section::Browser,
        title: "Hold Shift to open in Orcxide",
        said: "Use ⇧+Ctrl+click to open a link in Orcxide instead of your system browser.",
        control: Control::Switch(|c| c.browser.open_links_modifier_inverts),
    },
    Setting {
        key: "browser.window",
        section: Section::Browser,
        title: "Browser window",
        said: "Also give the browser a window of its own on the desktop, for a sign-in that wants one. Takes effect when the browser next starts.",
        control: Control::Switch(|c| c.browser.window),
    },
    Setting {
        key: "browser.home_page",
        section: Section::Browser,
        title: "Default home page",
        said: "Leave blank to open an empty tab.",
        control: Control::Text(|c| c.browser.home_page.clone()),
    },
    Setting {
        key: "browser.search_engine",
        section: Section::Browser,
        title: "Default search engine",
        said: "Search from the address bar when you enter text instead of a URL.",
        control: Control::Named(
            &[
                ("google", "Google"),
                ("duckduckgo", "DuckDuckGo"),
                ("bing", "Bing"),
                ("kagi", "Kagi"),
            ],
            |c| c.browser.search_engine.name(),
        ),
    },
    Setting {
        key: "browser.kagi_session_link",
        section: Section::Browser,
        title: "Kagi private session link",
        said: "Optional private session link for Kagi auth.",
        control: Control::Text(|c| c.browser.kagi_session_link.clone()),
    },
    Setting {
        key: "browser.default_zoom",
        section: Section::Browser,
        title: "Default zoom",
        said: "Zoom for sites you haven't zoomed.",
        control: Control::Number(terminal::Number::DEFAULT_ZOOM),
    },
    Setting {
        key: "browser.memory_saver",
        section: Section::Browser,
        title: "Memory Saver",
        said: "Unload inactive tabs to free memory. Tabs reload when reopened.",
        control: Control::Switch(|c| c.browser.memory_saver.unwrap_or(true)),
    },
    Setting {
        key: "browser.memory_saver_hours",
        section: Section::Browser,
        title: "Unviewed for",
        said: "Unload tabs after this much time out of view.",
        control: Control::Number(terminal::Number::UNVIEWED_HOURS),
    },
    Setting {
        key: "browser.ssh_workspaces",
        section: Section::Browser,
        title: "SSH workspaces",
        said: "Route traffic through the SSH host or this device.",
        control: Control::Named(&[("host", "SSH host"), ("device", "This device")], |c| {
            c.browser.ssh_workspaces.name()
        }),
    },
    Setting {
        key: "editor.font_family",
        section: Section::Editor,
        title: "Editor font family",
        said: "Applies to editors and diffs. Leave blank to use the terminal font.",
        control: Control::Font(|c| c.editor.font_family.clone()),
    },
    Setting {
        key: "editor.font_size",
        section: Section::Editor,
        title: "Editor font size",
        said: "Applies to editors and diffs. Leave blank to match the terminal.",
        control: Control::Number(terminal::Number::EDITOR_SIZE),
    },
    Setting {
        key: "editor.font_weight",
        section: Section::Editor,
        title: "Editor font weight",
        said: "Applies to editors and diffs. Leave blank for regular (400).",
        control: Control::Number(terminal::Number::EDITOR_WEIGHT),
    },
    Setting {
        key: "editor.line_height",
        section: Section::Editor,
        title: "Editor line height",
        said: "Use a font size multiplier or 8 and above for pixels. Leave blank or enter 0 for automatic spacing.",
        control: Control::Number(terminal::Number::EDITOR_LINE_HEIGHT),
    },
    Setting {
        key: "editor.file_encoding",
        section: Section::Editor,
        title: "File encoding",
        said: "Choose how files and Git diffs display text saved in a legacy encoding such as GBK.",
        control: Control::Encoding,
    },
    Setting {
        key: "editor.guess_file_encoding",
        section: Section::Editor,
        title: "Guess file encoding",
        said: "Try to detect the encoding of non-UTF-8 files when opening them and Git diffs.",
        control: Control::Switch(|c| c.editor.guess_file_encoding),
    },
    Setting {
        key: "editor.end_of_line",
        section: Section::Editor,
        title: "Line endings",
        said: "Auto uses the workspace host’s default (LF on Linux, macOS and WSL, CRLF on Windows). Existing line endings stay unchanged.",
        control: Control::Named(&[("auto", "Auto"), ("lf", "LF"), ("crlf", "CRLF")], |c| {
            c.editor.end_of_line.name()
        }),
    },
    Setting {
        key: "editor.insert_final_newline",
        section: Section::Editor,
        title: "Insert final newline",
        said: "End nonempty code files with a line break on save. Off by default.",
        control: Control::Switch(|c| c.editor.insert_final_newline),
    },
    Setting {
        key: "editor.format_on_save",
        section: Section::Editor,
        title: "Format on save",
        said: "Run the project formatter on manual and automatic saves. Set it in Settings → Projects. Off by default.",
        control: Control::Switch(|c| c.editor.format_on_save),
    },
    Setting {
        key: "editor.markdown_spellcheck",
        section: Section::Editor,
        title: "Rich Markdown spellcheck",
        said: "Show spelling errors and suggestions in the rich editor.",
        control: Control::Switch(|c| c.editor.markdown_spellcheck),
    },
    Setting {
        key: "editor.markdown_review_notes",
        section: Section::Editor,
        title: "Markdown review notes",
        said: "Show note controls in Markdown views and include notes in agent handoffs.",
        control: Control::Switch(|c| c.editor.markdown_review_notes),
    },
    Setting {
        key: "editor.remote_json_schemas",
        section: Section::Editor,
        title: "Download JSON schemas",
        said: "Fetch schemas and filename mappings for validation and completion. Workspace schemas work offline.",
        control: Control::Switch(|c| c.editor.remote_json_schemas),
    },
    Setting {
        key: "editor.highlight_ambiguous_characters",
        section: Section::Editor,
        title: "Highlight ambiguous characters",
        said: "Box letters that look like common ASCII ones, such as the Turkish dotless i. Markdown is never boxed.",
        control: Control::Switch(|c| c.editor.highlight_ambiguous_characters),
    },
    Setting {
        key: "editor.ligatures",
        section: Section::Editor,
        title: "Editor font ligatures",
        said: "Render ligatures such as => and !== in file editors and diff views.",
        control: Control::Named(&[("auto", "Auto"), ("on", "On"), ("off", "Off")], |c| {
            c.editor.ligatures.name()
        }),
    },
    Setting {
        key: "editor.autosave_delay_ms",
        section: Section::Editor,
        title: "Auto save delay",
        said: "How long orcxide waits after your last edit before saving automatically.",
        control: Control::Number(terminal::Number::AUTOSAVE_DELAY),
    },
    Setting {
        key: "editor.minimap",
        section: Section::Editor,
        title: "Minimap",
        said: "Show the minimap overview when editing a file.",
        control: Control::Switch(|c| c.editor.minimap),
    },
    Setting {
        key: "editor.inline_blame",
        section: Section::Editor,
        title: "Inline Git blame",
        said: "Show who last changed the cursor line, and when, beside the editor.",
        control: Control::Switch(|c| c.editor.inline_blame),
    },
    Setting {
        key: "editor.status_bar_blame",
        section: Section::Editor,
        title: "Git blame",
        said: "Show who last changed the cursor line in the status bar.",
        control: Control::Switch(|c| c.editor.status_bar_blame),
    },
    Setting {
        key: "editor.collapse_unchanged",
        section: Section::Editor,
        title: "Collapse unchanged lines",
        said: "Show changes with surrounding lines. Expand hidden lines as needed. View All Changes always collapses unchanged lines.",
        control: Control::Switch(|c| c.editor.collapse_unchanged),
    },
    Setting {
        key: "editor.diff_file_tree",
        section: Section::Editor,
        title: "Default diff file tree",
        said: "Show or hide the file tree when opening combined diff views.",
        control: Control::Switch(|c| c.editor.diff_file_tree),
    },
    Setting {
        key: "editor.diff_whitespace",
        section: Section::Editor,
        title: "Show whitespace in diffs",
        said: "Show leading and trailing whitespace differences in diffs.",
        control: Control::Switch(|c| c.editor.diff_whitespace),
    },
    Setting {
        key: "editor.markdown_default_view",
        section: Section::Editor,
        title: "Default Markdown view",
        said: "How a Markdown file is shown when it is opened.",
        control: Control::Named(&[("preview", "Preview"), ("source", "Source")], |c| {
            c.editor.markdown_default_view.name()
        }),
    },
    Setting {
        key: "workspaces.update_local_base",
        section: Section::SourceControl,
        title: "Update the local base branch",
        said: "When creating a workspace, refresh the remote base and fast-forward its local branch. Skip branches with uncommitted changes or local-only commits.",
        control: Control::Switch(|c| c.workspaces.update_local_base),
    },
    Setting {
        key: "source_control.view_mode",
        section: Section::SourceControl,
        title: "Default view",
        said: "Show changed files as a list or as a tree.",
        control: Control::Named(&[("list", "List"), ("tree", "Tree")], |c| {
            match c.source_control.view_mode {
                ChangesView::List => "list",
                ChangesView::Tree => "tree",
            }
        }),
    },
    Setting {
        key: "source_control.group_order",
        section: Section::SourceControl,
        title: "Source control group order",
        said: "Choose whether Staged Changes or Changes appear first in Source Control.",
        control: Control::Named(
            &[
                ("changes-first", "Changes first"),
                ("staged-first", "Staged first"),
            ],
            |c| match c.source_control.group_order {
                GroupOrder::ChangesFirst => "changes-first",
                GroupOrder::StagedFirst => "staged-first",
            },
        ),
    },
    Setting {
        key: "source_control.compare_base",
        section: Section::SourceControl,
        title: "Default comparison base",
        said: "Compare commits against the repository default or the branch’s upstream. If there’s no upstream, use the repository default. PR and rebase targets stay unchanged.",
        control: Control::Named(
            &[
                ("repository-default", "Repository default"),
                ("branch-upstream", "Branch upstream"),
            ],
            |c| match c.source_control.compare_base {
                CompareBase::RepositoryDefault => "repository-default",
                CompareBase::BranchUpstream => "branch-upstream",
            },
        ),
    },
    Setting {
        key: "source_control.jira_key_casing",
        section: Section::SourceControl,
        title: "Jira issue key case",
        said: "Choose PROJ-123 or proj-123 in suggested workspace and branch names. Existing and manually entered names stay unchanged.",
        control: Control::Named(
            &[("lowercase", "Lowercase"), ("preserve", "Uppercase key")],
            |c| match c.source_control.jira_key_casing {
                KeyCasing::Lowercase => "lowercase",
                KeyCasing::Preserve => "preserve",
            },
        ),
    },
    Setting {
        key: "source_control.pr_auto_refresh",
        section: Section::SourceControl,
        title: "PR Updates",
        said: "How often orcxide checks GitHub for pull request and CI changes.",
        control: Control::Named(
            &[
                ("default", "Automatic"),
                ("reduced", "Less often"),
                ("off", "Manual"),
            ],
            |c| match c.source_control.pr_auto_refresh {
                PrRefresh::Default => "default",
                PrRefresh::Reduced | PrRefresh::Minimal => "reduced",
                PrRefresh::Off => "off",
            },
        ),
    },
    Setting {
        key: "source_control.draft",
        section: Section::SourceControl,
        title: "Draft by default",
        said: "Create hosted reviews as drafts unless changed in the composer.",
        control: Control::Switch(|c| c.source_control.draft),
    },
    Setting {
        key: "source_control.use_template",
        section: Section::SourceControl,
        title: "Use review template when available",
        said: "Prefer repository pull request templates when no description is set.",
        control: Control::Switch(|c| c.source_control.use_template),
    },
    Setting {
        key: "source_control.generate_on_open",
        section: Section::SourceControl,
        title: "Generate details when opening Create PR",
        said: "Run hosted-review detail generation once when the composer opens.",
        control: Control::Switch(|c| c.source_control.generate_on_open),
    },
    Setting {
        key: "source_control.open_after_create",
        section: Section::SourceControl,
        title: "Open hosted review after creation",
        said: "Open the created hosted review in your browser after submit.",
        control: Control::Switch(|c| c.source_control.open_after_create),
    },
    Setting {
        key: "source_control_ai.enabled",
        section: Section::SourceControl,
        title: "Show Source Control AI actions",
        said: "Show buttons that run the selected agent with each action’s template.",
        control: Control::Switch(|c| c.source_control_ai.enabled),
    },
    Setting {
        key: "cleanup.status",
        section: Section::Cleanup,
        title: "Automatic cleanup",
        said: "Check cleanup status, see the next run or run the rules now.",
        control: Control::Cleanup,
    },
    Setting {
        key: "cleanup.bot_workspaces",
        section: Section::Cleanup,
        title: "Delete finished bot workspaces",
        said: "Delete once the worker a bot started is released. Keep workspaces with uncommitted changes and unmerged commits.",
        control: Control::Switch(|c| c.cleanup.bot_workspaces),
    },
    Setting {
        key: "cleanup.merged",
        section: Section::Cleanup,
        title: "Delete merged workspaces",
        said: "All changes reached the base branch via squash or rebase.",
        control: Control::Switch(|c| c.cleanup.merged),
    },
    Setting {
        key: "cleanup.unchanged",
        section: Section::Cleanup,
        title: "Delete unchanged workspaces",
        said: "No edits or commits ahead of the base branch. Includes fast-forwards without a PR.",
        control: Control::Switch(|c| c.cleanup.unchanged),
    },
    Setting {
        key: "cleanup.unchanged_days",
        section: Section::Cleanup,
        title: "Unchanged for",
        said: "Days since the workspace was last active.",
        control: Control::Number(terminal::Number::UNCHANGED_DAYS),
    },
    Setting {
        key: "cleanup.enabled",
        section: Section::Cleanup,
        title: "Delete inactive workspaces",
        said: "No activity for a number of days.",
        control: Control::Switch(|c| c.cleanup.enabled),
    },
    Setting {
        key: "cleanup.idle_days",
        section: Section::Cleanup,
        title: "Inactive for",
        said: "Days since the workspace was last active.",
        control: Control::Number(terminal::Number::IDLE_DAYS),
    },
    Setting {
        key: "cleanup.automation_runs",
        section: Section::Cleanup,
        title: "Delete finished automation workspaces",
        said: "Delete once the automation finishes.",
        control: Control::Switch(|c| c.cleanup.automation_runs),
    },
    Setting {
        key: "cleanup.orchestration_workers",
        section: Section::Cleanup,
        title: "Delete released worker workspaces",
        said: "Delete once the orchestration coordinator releases the worker.",
        control: Control::Switch(|c| c.cleanup.orchestration_workers),
    },
    Setting {
        key: "cleanup.delete_ignored",
        section: Section::Cleanup,
        title: "Keep workspaces with ignored files",
        said: "Doesn’t protect finished bot workspaces. Deleted .env and local config files can’t be recovered.",
        control: Control::Inverse(|c| !c.cleanup.delete_ignored),
    },
];

impl Setting {
    /// The value a press on the row gives: the other one, or the one after. None for a value that is typed.
    fn next(&self, config: &Config) -> Option<toml_edit::Value> {
        let after = |values: &[&str], chosen: &str| {
            let at = values.iter().position(|v| *v == chosen);
            values[at.map_or(0, |at| (at + 1) % values.len())].into()
        };
        match self.control {
            Control::Switch(on) => Some((!on(config)).into()),
            // The key is the other way around.
            Control::Inverse(on) => Some(on(config).into()),
            Control::Either(_, on) => Some((!on(config)).into()),
            Control::Choice(values, chosen) => Some(after(values, chosen(config))),
            Control::Named(values, chosen) => {
                let values: Vec<&str> = values.iter().map(|&(value, _)| value).collect();
                Some(after(&values, chosen(config)))
            }
            Control::Number(_)
            | Control::Rows
            | Control::Text(_)
            | Control::Secret(_)
            | Control::Color(_)
            | Control::Font(_)
            | Control::Sound
            | Control::Volume
            | Control::Proxy(_)
            | Control::Hosts(_)
            | Control::Reset(_)
            | Control::Test
            | Control::Agent
            | Control::DefaultHost
            | Control::EmulatorDevice
            | Control::NewChats
            | Control::Encoding
            | Control::Zoom
            | Control::CardStyle
            | Control::Cleanup
            | Control::Sessions
            | Control::Looks(_)
            | Control::Kept(..)
            | Control::ChatPermissions
            | Control::Uninstall
            | Control::Command
            | Control::AppIcon => None,
        }
    }

    /// Whether there is anything to set: the link of Kagi belongs to its searches, and the volume to a sound that
    /// orcxide plays itself.
    fn applies(&self, config: &Config) -> bool {
        // The names are asked for when not all are shared.
        if self.key == SHELL_VARIABLES && config.chat.share_shell_variables {
            return false;
        }
        let unviewed =
            self.key != "browser.memory_saver_hours" || config.browser.memory_saver.unwrap_or(true);
        let played = !matches!(
            crate::sounds::chosen(&config.notifications),
            "system" | "none"
        );
        unviewed
            && (self.key != DEFAULT_HOST
                || !config.ssh_hosts.is_empty()
                || !config.remotes.is_empty()
                || !config.workspaces.default_host.is_empty())
            && (self.key != "agents.hibernate_after_minutes" || config.agents.hibernates())
            && (self.key != "mobile_emulator.default_device"
                || config.mobile_emulator.opening == EmulatorOpening::Specific)
            && (self.key != NEW_CHATS || config.appearance.unified_sidebar)
            && (self.key != KAGI_LINK || config.browser.search_engine == SearchEngine::Kagi)
            && (!matches!(self.control, Control::Volume) || played)
            // Of a shell that was chosen, as in Orca.
            && (self.key != "terminal.shell_args" || !config.terminal.shell.trim().is_empty())
    }

    /// Whether a press anywhere on its row changes it.
    const fn pressed_by_its_row(&self) -> bool {
        !matches!(
            self.control,
            Control::Font(_)
                | Control::Secret(_)
                | Control::AppIcon
                | Control::Sound
                | Control::Volume
                | Control::Proxy(_)
                | Control::Hosts(_)
                | Control::Reset(_)
                | Control::Test
                | Control::Agent
                | Control::DefaultHost
                | Control::EmulatorDevice
                | Control::NewChats
                | Control::Encoding
                | Control::Zoom
                | Control::CardStyle
                | Control::Cleanup
                | Control::Sessions
                | Control::Looks(_)
                | Control::ChatPermissions
                | Control::Uninstall
        )
    }

    /// Its title and what is said of it: those of the two of the links follow each other, as in Orca.
    fn words(&self, config: &Config) -> (&'static str, &'static str) {
        let browser = &config.browser;
        match self.key {
            "browser.open_links_in_app" if browser.open_links_modifier_inverts => (
                self.title,
                "Open web links in Orcxide. Sign-in pages still use your system browser.",
            ),
            "browser.open_links_modifier_inverts" if browser.open_links_in_app => (
                "Hold Shift to open in your web browser",
                "Use ⇧+Ctrl+click to open a link in your system browser.",
            ),
            _ => (self.title, self.said),
        }
    }

    fn matches(&self, sought: &str) -> bool {
        self.key.contains(sought)
            || tr(self.title).to_lowercase().contains(sought)
            || tr(self.said).to_lowercase().contains(sought)
    }
}

/// The settings that no switch or choice gives, lists and tables among them.
/// What a section shows in rows of its own.
#[cfg(test)]
const DRAWN: &[&str] = &[
    // Chosen on the card of the mobile emulator.
    "mobile_emulator.android_sdk_path",
    // Without the feature there is no graphics card to switch.
    #[cfg(not(feature = "voice-gpu"))]
    "voice.speech_gpu",
    "agents.paused_accounts",
    // Under each agent's accounts, while accounts are switched.
    "agents.auto_switch_off",
    "usage_history.range",
    "usage_history.scope",
    "source_control_ai.custom_command",
    "source_control_ai.actions",
    // In the menu of the rail, as in Orca.
    "appearance.app_rail_auto_hide",
    // The places of worktrees made elsewhere, under General.
    "workspaces.shown_places",
    "workspaces.places",
    // The switches of the agents under "Agent status hooks".
    "agents.status_hooks_off",
];

const KAGI_LINK: &str = "browser.kagi_session_link";

const VALUES: &[&str] = &[
    KAGI_LINK,
    "usage_accounts.deepseek_api_key",
    "usage_accounts.minimax_api_key",
    "usage_accounts.minimax_cookie",
    "usage_accounts.minimax_group_id",
    "usage_accounts.minimax_models",
    "usage_accounts.opencode_go_api_key",
    "usage_accounts.opencode_go_cookie",
    "usage_accounts.opencode_go_workspace",
    "usage_accounts.zcode_api_key",
    "appearance.app_icon_file",
    // Orca keeps these and no screen of it sets them.
    "appearance.status_bar_usage_format_by_provider",
    "notifications.sources.muted_hosts",
    "font.fallbacks",
    "plugin_theme",
    // The workspace board has these of its own.
    "board.statuses",
    "board.column_width",
    "board.sync_linear_status",
    // As in Orca, no screen turns the board on: a new profile does not have it.
    "board.available",
    "voice.model",
    // The vocabulary under the settings of Voice.
    "voice.dictation_terms",
    // The choice of the microphone there.
    "voice.microphone",
    "voice.compatible_base_url",
    "voice.compatible_model",
    "voice.ai_cleanup_agent",
    "artifacts.url",
    // A person allows it in the file, on purpose.
    "artifacts.from_commands",
    "browser.program",
    "browser.profile",
    // Written when it was asked or chosen.
    "browser.open_links_prompted",
    // Written from the browser view, and listed under "SSH workspaces".
    "browser.ssh_workspaces_from_this_device",
    "browser.ssh_workspaces_unchecked",
    // A switch under "Session & cookies".
    "browser.suggest_sign_in_import",
    "workspaces.delete_kept_branches",
    "font.size",
    "orchestration.max_depth",
    "terminal.cursor_opacity",
    "terminal.scrollback_rows",
    "terminal.theme_dark",
    "terminal.theme_light",
    "terminal.match_dark_theme",
    "terminal.colors",
    "terminal.colors_light",
    "external_editor",
    "open_in_applications",
    // Arranged from the menu of the button for a new tab.
    "new_tab_menu",
    "formatters",
    "keybindings",
    "ssh_hosts",
    // Written by removing a host, and restored in the dialog for a new one.
    "removed_ssh_hosts",
    "remotes",
    "agents.permissions",
    "agents.disabled",
    "agents.settings",
    "agents.accounts",
    "agents.selected",
    "agents.acp",
    "agents.custom",
    "agents.mcp_servers",
    "cleanup.enabled",
    "cleanup.idle_days",
    "cleanup.delete_ignored",
    "cleanup.repositories",
    "notifications.sound",
    "drafts.command",
    "drafts.attribution",
    "drafts.recipes",
    "drafts.repositories",
    "source_control_ai.repositories",
    "quick_commands",
];

/// The value of `key` as a file would hold it; empty when it is not set.
fn shown(config: &Config, key: &str) -> String {
    let Ok(all) = toml::Value::try_from(config) else {
        return String::new();
    };
    let found = key.split('.').try_fold(&all, |found, part| found.get(part));
    match found {
        // Without the digits that widening a number to 64 bits adds.
        Some(toml::Value::Float(number)) => {
            toml::Value::Float((number * 1e4).round() / 1e4).to_string()
        }
        Some(found) => found.to_string(),
        None => String::new(),
    }
}

/// The files of the settings: that of the user, and that of an administrator.
#[derive(Debug, Clone)]
pub struct SettingsFiles {
    pub user: PathBuf,
    pub managed: PathBuf,
}

#[derive(Default)]
pub(super) struct Settings {
    pub(super) files: Option<SettingsFiles>,
    /// Whether the sample card under "Card style" is shown.
    card_preview: bool,
    /// The place of the command in `PATH`, and the program that it is to name.
    command: Option<(PathBuf, PathBuf)>,
    pub(super) search: Option<(Entity<InputState>, Subscription)>,
    custom_app: Option<general::App>,
    volume: Option<notifications::Volume>,
    recipes: source_ai::Editors,
    /// A field for each of [`VALUES`], while the settings are shown.
    values: Vec<(&'static str, Entity<InputState>, Subscription)>,
    /// The fields of the numbers of the terminal.
    numbers: Vec<terminal::Field>,
    colors: colors::Colors,
    /// The import of themes, while it is open.
    importing: Option<themes_import::Importing>,
    /// Another length of the history than the usual ones is being typed.
    custom_rows: bool,
    said: Option<SharedString>,
    /// While a second Escape leaves the shortcuts.
    escape_again: Option<Task<()>>,
    pub(super) section: Section,
    agents: agents::Page,
    shortcuts: shortcuts::Editing,
    pub(super) profiles: profiles::Page,
    pub(super) passwords: passwords::State,
    pub(super) google: google::Page,
    pub(super) codex_history: Option<u64>,
    pub(super) emulator: mobile_emulator::Page,
    pub(super) mcp: super::mcp_servers::Servers,
    pub(super) accounts: super::accounts::Accounts,
    pub(super) integrations: super::integrations::Integrations,
}

/// Whether the file of an administrator fixes `key`.
pub(super) fn managed(file: &Path, key: &str) -> bool {
    let Ok(table) = fs::read_to_string(file)
        .unwrap_or_default()
        .parse::<toml::Table>()
    else {
        return false;
    };
    let mut parts = key.split('.');
    let first = parts.next().and_then(|part| table.get(part));
    parts
        .try_fold(first, |found, part| found.map(|v| v.get(part)))
        .flatten()
        .is_some()
}

/// The file as it is, to be changed; empty when there is none.
pub(super) fn read_document(file: &Path) -> Result<DocumentMut, String> {
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.to_string()),
    };
    text.parse().map_err(|error| format!("{error}"))
}

/// Write the file, unless it would not be read afterwards.
pub(super) fn save_document(file: &Path, document: &DocumentMut) -> Result<(), String> {
    let written = document.to_string();
    Config::parse(&written)?;
    if let Some(directory) = file.parent() {
        fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    fs::write(file, written).map_err(|error| error.to_string())
}

/// Set `key` in the file, or take it out, and leave the rest, comments too, as it was. A file that would not be
/// read afterwards is not written.
pub fn write(file: &Path, key: &str, new: Option<toml_edit::Value>) -> Result<(), String> {
    let mut document = read_document(file)?;
    place(&mut document, &key.split('.').collect::<Vec<_>>(), new)?;
    save_document(file, &document)
}

/// [`write`], in a document that was read, of the key with these parts.
fn place(
    document: &mut DocumentMut,
    parts: &[&str],
    new: Option<toml_edit::Value>,
) -> Result<(), String> {
    let mut tables = parts.to_vec();
    // A key has at least one part.
    let key = tables.pop().unwrap_or_default();
    let mut table = document.as_table_mut() as &mut dyn toml_edit::TableLike;
    for name in tables {
        table = table
            .entry(name)
            .or_insert_with(|| Item::Table(Table::new()))
            .as_table_like_mut()
            .ok_or_else(|| trf("{} is not a table", &[name]))?;
    }
    match (new, table.get_mut(key)) {
        (None, _) => {
            table.remove(key);
        }
        // In its place, so that the comments around it stay.
        (Some(new), Some(Item::Value(old))) => {
            let decor = old.decor().clone();
            *old = new;
            *old.decor_mut() = decor;
        }
        (Some(new), _) => {
            table.insert(key, value(new));
        }
    }
    Ok(())
}

/// The choice that the colors were last given by.
struct Chosen(ThemeChoice);

impl Global for Chosen {}

/// The desktop changed between dark and light: follow it, unless a mode was chosen meanwhile.
pub fn follow_desktop(window: &mut Window, cx: &mut App) {
    if cx
        .try_global::<Chosen>()
        .is_some_and(|chosen| chosen.0 == ThemeChoice::System)
    {
        Theme::sync_system_appearance(Some(window), cx);
        crate::look::clear_root(cx);
    }
}

/// Give the window the colors of the choice.
pub fn set_theme(choice: ThemeChoice, window: Option<&mut Window>, cx: &mut App) {
    cx.set_global(Chosen(choice));
    match choice {
        ThemeChoice::Dark => Theme::change(ThemeMode::Dark, window, cx),
        ThemeChoice::Light => Theme::change(ThemeMode::Light, window, cx),
        ThemeChoice::System => Theme::sync_system_appearance(window, cx),
    }
    crate::look::clear_root(cx);
}

impl Workbench {
    pub(super) fn settings_files(&self) -> Option<SettingsFiles> {
        self.settings.files.clone()
    }

    pub fn set_settings_files(&mut self, files: Option<SettingsFiles>) {
        self.settings.files = files;
    }

    /// The pages and the settings, for the list to jump with: what each is called and the page it is on.
    pub(super) fn settings_places() -> Vec<(String, String, Section)> {
        let pages = Section::ALL.into_iter().map(|section| {
            let name = tr(section.name()).to_owned();
            (name.clone(), name, section)
        });
        let settings = SETTINGS.iter().map(|setting| {
            let page = tr(setting.section.name()).to_owned();
            (tr(setting.title).to_owned(), page, setting.section)
        });
        pages.chain(settings).collect()
    }

    pub(super) fn open_settings_at(
        &mut self,
        section: Section,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay != Some(Overlay::Settings) {
            self.toggle_settings(window, cx);
        }
        self.settings.section = section;
        if section == Section::Accounts {
            self.agy_accounts(super::agy_accounts::AgyDo::List, cx);
        }
        if section == Section::Bots {
            self.settings.google.changed();
        }
        if section == Section::MobileEmulator {
            self.check_emulator(cx);
        }
        self.focus_settings(window, cx);
        cx.notify();
    }

    pub(super) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Settings);
        self.cleanup = None;
        self.settings.said = None;
        self.settings.escape_again = None;
        self.project_form = None;
        self.settings.values.clear();
        self.settings.numbers.clear();
        self.settings.volume = None;
        self.settings.recipes = source_ai::Editors::default();
        self.settings.custom_rows = false;
        self.settings.custom_app = None;
        self.settings.colors = colors::Colors::opened(crate::terminal_view::scheme(cx));
        self.settings.shortcuts.stop();
        self.settings.agents.close();
        if self.overlay == Some(Overlay::Settings) {
            self.measure_codex_history(cx);
            // For the table of the sessions.
            self.read_terminals(window, cx);
            self.detect_for_page();
            self.check_star(cx);
            if self.settings.section == Section::McpServers {
                self.open_mcp_page(window, cx);
            }
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Find a setting")));
            let typed = cx.subscribe(&input, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.settings.search = Some((input, typed));
            self.vocabulary_fields(true, window, cx);
            self.microphone_settings(true, cx);
            self.cloud_fields(true, window, cx);
            self.settings.values = self.value_fields(window, cx);
            self.settings.numbers = self.number_fields(window, cx);
            self.settings.volume = Some(self.volume_field(window, cx));
            self.settings.recipes = self.recipe_fields(None, window, cx);
            self.open_plugin_market(window, cx);
            self.password_search(window, cx);
            if self.settings.section == Section::Usage {
                self.refresh_stats(cx);
            }
            if self.settings.section == Section::MobileEmulator {
                self.check_emulator(cx);
            }
        } else {
            self.settings.search = None;
            self.vocabulary_fields(false, window, cx);
            self.microphone_settings(false, cx);
            self.cloud_fields(false, window, cx);
        }
        self.focus_active(window, cx);
    }

    fn value_fields(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(&'static str, Entity<InputState>, Subscription)> {
        let Some(files) = &self.settings.files else {
            return Vec::new();
        };
        let config = Config::load_from(Some(&files.user), &files.managed).unwrap_or_default();
        VALUES
            .iter()
            .map(|&key| {
                let input = cx.new(|cx| {
                    let secret = Secret::of_setting(key);
                    let placeholder = match secret {
                        Some(secret) => secret.placeholder(),
                        None if key == KAGI_LINK => "https://kagi.com/search?token=...",
                        None => tr("not set"),
                    };
                    let mut input = InputState::new(window, cx)
                        .placeholder(placeholder)
                        .masked(secret.is_some() || key == KAGI_LINK);
                    input.set_value(shown(&config, key), window, cx);
                    input
                });
                let entered =
                    cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
                        if matches!(event, InputEvent::PressEnter { .. }) {
                            let text = input.read(cx).value().to_string();
                            this.enter_setting(key, &text, window, cx);
                        }
                    });
                (key, input, entered)
            })
            .collect()
    }

    /// Put what was typed for `key` in the file; nothing typed gives the usual value back.
    pub(super) fn enter_setting(
        &mut self,
        key: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Never to the file.
        if let Some(secret) = Secret::of_setting(key) {
            return self.save_usage_key(secret, text, window, cx);
        }
        let mut text = text.trim();
        let link;
        if key == KAGI_LINK && !text.is_empty() {
            let Some(read) = crate::browser::kagi::session_link(text) else {
                let wrong =
                    "Enter a Kagi private session link from https://kagi.com/search?token=...";
                self.settings.said = Some(tr(wrong).into());
                return cx.notify();
            };
            link = read;
            text = &link;
        }
        // A text needs no quotes.
        let new = (!text.is_empty()).then(|| {
            text.parse::<toml_edit::Value>()
                .unwrap_or_else(|_| text.into())
        });
        self.put_setting(key, new, window, cx);
    }

    /// Show only the rows that `words` names, as if it had been typed in the search of the settings.
    pub(super) fn seek_setting(
        &self,
        words: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((input, _)) = &self.settings.search {
            input.update(cx, |input, cx| input.set_value(words, window, cx));
            cx.notify();
        }
    }

    pub(super) fn focus_settings(&self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.settings.search {
            Some((input, _)) => input.update(cx, |input, cx| input.focus(window, cx)),
            None => self.overlay_focus.focus(window, cx),
        }
    }

    /// Give the setting `wanted`, or its next value, in the file and in the window.
    pub(super) fn change_setting(
        &mut self,
        key: &str,
        wanted: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(files), Some(setting)) = (
            self.settings.files.clone(),
            SETTINGS.iter().find(|s| s.key == key),
        ) else {
            return;
        };
        if let Control::Kept(on, turn) = setting.control {
            // A choice that is pressed again stays.
            if wanted.is_none_or(|wanted| (wanted == "true") != on(&self.kept.view)) {
                self.arrange_window(turn, cx);
                self.set_editors_wrap(!self.kept.view.no_wrap, window, cx);
            }
            return;
        }
        match Config::load_from(Some(&files.user), &files.managed) {
            Ok(config) => {
                let sources = config.tasks;
                let shown = [sources.github, sources.gitlab, sources.linear, sources.jira];
                if key.starts_with("tasks.")
                    && setting.next(&config).and_then(|new| new.as_bool()) == Some(false)
                    && shown.into_iter().filter(|on| *on).count() == 1
                {
                    self.settings.said = Some(tr("Keep at least one visible in Tasks.").into());
                    cx.notify();
                    return;
                }
                // The choices of a setting that is on or off are written as that, not as the word pressed.
                let wanted = wanted.map(|wanted| match setting.control {
                    Control::Either(..) => (wanted == "true").into(),
                    _ => toml_edit::Value::from(wanted),
                });
                if let Some(new) = wanted.or_else(|| setting.next(&config)) {
                    // Turning it on deletes what is left of workspaces deleted before, so it asks first.
                    if key == super::history_sweep::SETTING && new.as_bool() == Some(true) {
                        self.ask_history_sweep(window, cx);
                        return;
                    }
                    self.put_setting(key, Some(new), window, cx);
                    // A browser that is chosen here is not asked about again.
                    if key == "browser.open_links_in_app" {
                        let asked = toml_edit::Value::from(true);
                        self.put_setting("browser.open_links_prompted", Some(asked), window, cx);
                    }
                }
            }
            Err(error) => {
                self.settings.said = Some(error.into());
                cx.notify();
            }
        }
    }

    /// Write how the menu of the button for a new tab is arranged.
    pub(super) fn keep_new_tab_menu(&mut self, layout: &crate::config::NewTabMenuConfig) {
        let Some(files) = &self.settings.files else {
            return;
        };
        for (key, ids) in [
            ("new_tab_menu.order", &layout.order),
            ("new_tab_menu.hidden", &layout.hidden),
        ] {
            let array: toml_edit::Array = ids.iter().map(String::as_str).collect();
            if !managed(&files.managed, key)
                && let Err(error) = write(&files.user, key, Some(array.into()))
            {
                self.sidebar.report(error);
            }
        }
    }

    /// Turn a confirmation off, as "Don't ask again" says to. One that an administrator fixes stays.
    pub(super) fn stop_asking(&mut self, key: &str) {
        if let Some(files) = &self.settings.files {
            if managed(&files.managed, key) {
                return;
            }
            if let Err(error) = write(&files.user, key, Some(false.into())) {
                self.sidebar.report(error);
            }
        }
        let asks = &mut self.prefs.confirmations;
        match key {
            "confirmations.running" => asks.running = false,
            "confirmations.workspaces" => asks.workspaces = false,
            "confirmations.threads" => asks.threads = false,
            "confirmations.automations" => asks.automations = false,
            "confirmations.chats" => asks.chats = false,
            "confirmations.artifacts" => asks.artifacts = false,
            "confirmations.bot_agent_switch" => asks.bot_agent_switch = false,
            "confirmations.codex_reset" => asks.codex_reset = false,
            _ => self.switching.close_pinned_unasked = true,
        }
    }

    /// Skip on the card of the first bot: the same switch as the one in the settings.
    pub(super) fn turn_off_bots(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(files) = self.settings.files.clone() {
            let off = Some(false.into());
            if let Err(error) = write(&files.user, "bots.enabled", off) {
                self.sidebar.report(error);
                cx.notify();
                return;
            }
        }
        self.set_bots_enabled(false);
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The other of "used" and "left", as chosen in the card of the usage; kept in the file.
    pub(super) fn flip_percentage(&mut self, cx: &mut Context<Self>) {
        const KEY: &str = "usage.percentage";
        let (next, name) = match self.rates.shown.percentage {
            Percentage::Used => (Percentage::Remaining, "remaining"),
            Percentage::Remaining => (Percentage::Used, "used"),
        };
        if let Some(files) = &self.settings.files {
            if managed(&files.managed, KEY) {
                return;
            }
            if let Err(error) = write(&files.user, KEY, Some(name.into())) {
                self.sidebar.report(error);
            }
        }
        self.rates.shown.percentage = next;
        cx.notify();
    }

    /// The other of "compact" and "detailed", as chosen in the card of the usage; kept in the file.
    pub(super) fn flip_usage_mode(&mut self, cx: &mut Context<Self>) {
        const KEY: &str = "usage.mode";
        let (next, name) = match self.rates.shown.mode {
            UsageMode::Compact => (UsageMode::Detailed, "detailed"),
            UsageMode::Detailed => (UsageMode::Compact, "compact"),
        };
        if let Some(files) = &self.settings.files {
            if managed(&files.managed, KEY) {
                return;
            }
            if let Err(error) = write(&files.user, KEY, Some(name.into())) {
                self.sidebar.report(error);
            }
        }
        self.rates.shown.mode = next;
        cx.notify();
    }

    pub(super) fn put_setting(
        &mut self,
        key: &str,
        new: Option<toml_edit::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(files) = self.settings.files.clone() else {
            return;
        };
        if managed(&files.managed, key) {
            return;
        }
        // The switch for all sets every agent, as in Orca.
        if key == "agents.status_hooks"
            && let Err(error) = write(&files.user, "agents.status_hooks_off", None)
        {
            self.sidebar.report(error);
        }
        // The theme of another program is replaced only once that was said.
        if key == "terminal.claude_theme_sync" && self.ask_claude_theme(new.as_ref(), window, cx) {
            return;
        }
        // What can remove workspaces is asked about first.
        if key.starts_with("cleanup.") {
            self.change_cleanup_key(key, new, window, cx);
            return;
        }
        self.write_setting(key, new, window, cx);
    }

    /// Write a setting and follow it, after whatever had to be asked first.
    pub(super) fn write_setting(
        &mut self,
        key: &str,
        new: Option<toml_edit::Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(files) = self.settings.files.clone() else {
            return;
        };
        if key == "agents.default_surface" {
            self.settings.agents.surface_changed = true;
        }
        let changed = write(&files.user, key, new)
            .and_then(|()| Config::load_from(Some(&files.user), &files.managed));
        self.follow_settings(changed, window, cx);
        // What is found depends on the switch and on the folder.
        if key.starts_with("mobile_emulator.") {
            self.check_emulator(cx);
        }
    }

    /// Write several settings at once, each by the parts of its key, so that a part may hold a dot.
    pub(super) fn write_settings_at(
        &mut self,
        settings: Vec<(Vec<String>, Option<toml_edit::Value>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(files) = self.settings.files.clone() else {
            return;
        };
        let written = read_document(&files.user).and_then(|mut document| {
            for (parts, new) in settings {
                let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
                place(&mut document, &parts, new)?;
            }
            save_document(&files.user, &document)
        });
        let changed = written.and_then(|()| Config::load_from(Some(&files.user), &files.managed));
        self.follow_settings(changed, window, cx);
    }

    /// Make the window follow the settings as they were read after a change.
    /// Say what went wrong where the settings say it.
    pub(super) fn say_in_settings(&mut self, said: &str, cx: &mut Context<Self>) {
        self.settings.said = Some(said.to_owned().into());
        cx.notify();
    }

    fn follow_settings(
        &mut self,
        changed: Result<Config, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match changed {
            Ok(config) => {
                self.configure_others(&config, cx);
                self.take_config(&config, window, cx);
                self.settings.said = None;
            }
            Err(error) => self.settings.said = Some(error.into()),
        }
        // The press took the focus from the search.
        self.focus_settings(window, cx);
        cx.notify();
    }

    /// Do as the settings file says now.
    fn take_config(&mut self, config: &Config, window: &mut Window, cx: &mut Context<Self>) {
        self.set_terminal(config.font.clone(), config.terminal.clone(), cx);
        set_language(config.language);
        crate::workbench::bind_keys_with(cx, &config.keybindings, config.shortcut_priority);
        set_theme(config.theme, Some(window), cx);
        self.set_autosave(config.autosave);
        self.set_editing(config.editor.clone(), window, cx);
        self.set_tabs(config.tabs);
        self.set_task_sources(config.tasks);
        self.set_confirmations(config.confirmations);
        self.set_general(config);
        self.refresh(window, cx);
        let themes = crate::plugins::themes_of(config);
        let code = crate::plugins::editor_themes_of(config);
        let colored = crate::look::set_colors(cx, &themes);
        if let Err(error) = colored.and_then(|()| crate::look::set_code_colors(cx, &code)) {
            self.sidebar.report(error);
        }
        set_theme(config.theme, Some(window), cx);
        self.set_vim(config.vim, window, cx);
        self.set_side_by_side(config.side_by_side_diff, cx);
        self.set_notifications(config.notifications.clone());
        self.set_drafts(config.drafts.clone());
        self.set_minimize_to_tray(config.window.minimize_to_tray_on_close);
        self.set_app_icon(&config.appearance, cx);
        self.sync_claude_theme(cx);
        self.note_chat_code_size(cx);
        self.read_chats_again();
        self.check_spelling(cx);
        self.set_bots_enabled(config.bots.enabled);
        self.set_bot_follow_ups(config.bots.queue_follow_ups);
        self.set_bot_work_choices(config.bots.work_choices());
        self.set_external_editor(config.external_editor.clone());
        self.set_open_in(config.open_in_applications.0.clone());
        self.set_workspaces(config.workspaces.clone());
        self.set_source_control(config.source_control.clone());
        self.set_issue_sources(config.issue_sources.clone());
        self.set_source_ai(config.source_control_ai.clone());
        self.set_floating(config.floating.clone());
        self.set_dashboard(config.dashboard, cx);
        crate::look::set_interface(cx, &config.appearance);
        crate::look::set_dots_loader(cx, config.appearance.new_agent_loader);
        self.set_usage(config.usage);
        self.set_usage_accounts(&config.usage_accounts);
        self.set_usage_history(config.usage_history);
        self.set_updates(config.updates, cx);
        self.set_agent_updates(&config.agents.cli_updates, cx);
        // Both change which agents have the status hooks.
        let hooked = self.agents.without_hooks() != config.agents.without_hooks()
            || self.agents.custom != config.agents.custom;
        let shares = self.agents.codex_share_history != config.agents.codex_share_history;
        self.agents.follow(&config.agents);
        if shares {
            self.share_with_accounts(cx);
        }
        if hooked {
            self.install_hooks();
        }
        self.set_voice(config.voice.clone());
        self.follow_cleanup(config.cleanup.clone());
        self.set_artifact_service(config.artifacts.url.clone());
        self.read_bots();
        if self.agents.status_hooks != config.agents.status_hooks {
            self.agents.status_hooks = config.agents.status_hooks;
            self.install_hooks();
        }
        for (key, input, _) in &self.settings.values {
            let value = shown(config, key);
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.refresh_numbers(config, window, cx);
        self.refresh_volume(window, cx);
        self.refresh_colors(config, window, cx);
    }

    /// The other windows do as the file says, as this one.
    fn configure_others(&self, config: &Config, cx: &mut Context<Self>) {
        for other in self.other_windows(cx) {
            let config = config.clone();
            cx.defer(move |cx| {
                let _ = other.window.update(cx, |_, window, cx| {
                    other.workbench.update(cx, |this, cx| {
                        this.take_config(&config, window, cx);
                        cx.notify();
                    });
                });
            });
        }
    }

    /// The fields of the values that match what is sought.
    fn value_rows(&self, files: &SettingsFiles, sought: &str, cx: &Context<Self>) -> Vec<Div> {
        let muted = cx.theme().muted_foreground;
        self.settings
            .values
            .iter()
            .filter(|(key, ..)| key.contains(sought))
            .map(|&(key, ref input, _)| {
                let fixed = managed(&files.managed, key);
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_4()
                    .py_2()
                    .child(div().font_weight(FontWeight::MEDIUM).child(key))
                    .child(Input::new(input).disabled(fixed))
                    .children(fixed.then(|| {
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(tr("set by the administrator"))
                    }))
            })
            .collect()
    }

    /// The settings file of the user, which holds the shortcuts too; made when it is not there.
    fn settings_file(&self) -> Option<PathBuf> {
        let files = self.settings.files.clone()?;
        if !files.user.exists()
            && let Some(directory) = files.user.parent()
        {
            // Opening a file that is not there shows an error instead of an editor.
            let _ = fs::create_dir_all(directory).and_then(|()| fs::write(&files.user, ""));
        }
        Some(files.user)
    }

    fn edit_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(file) = self.settings_file() {
            self.view_file(&file, window, cx);
        }
    }

    /// The ways to the file, under every section.
    fn settings_file_links(cx: &Context<Self>) -> Div {
        type Press = fn(&mut Workbench, &mut Window, &mut Context<Workbench>);
        let links: [(&'static str, &'static str, Press); 3] = [
            (
                "settings-file",
                "Edit the file (read at the next start)",
                |this, window, cx| {
                    this.edit_settings(window, cx);
                },
            ),
            (
                "settings-file-open",
                "Open with default app",
                |this, _, cx| {
                    if let Some(file) = this.settings_file() {
                        cx.open_with_system(&file);
                    }
                },
            ),
            (
                "settings-file-reveal",
                "Reveal in file manager",
                |this, _, cx| {
                    if let Some(file) = this.settings_file() {
                        cx.reveal_path(&file);
                    }
                },
            ),
        ];
        let muted = cx.theme().muted_foreground;
        div()
            .flex()
            .flex_wrap()
            .gap_4()
            .text_color(muted)
            .children(links.map(|(id, label, press)| {
                div()
                    .id(id)
                    .debug_selector(move || id.to_owned())
                    .cursor_pointer()
                    .child(tr(label))
                    .on_click(cx.listener(move |this, _, window, cx| press(this, window, cx)))
            }))
    }

    fn sought(&self, cx: &Context<Self>) -> String {
        self.settings
            .search
            .as_ref()
            .map_or_else(String::new, |(input, _)| {
                input.read(cx).value().to_lowercase()
            })
    }

    /// What stands in the place of the sidebar: the way back, the search and the sections.
    pub(super) fn settings_nav(&self, cx: &Context<Self>) -> Div {
        let searching = !self.sought(cx).is_empty();
        let row = |id: &'static str, icon: IconName, name: &'static str| {
            div()
                .id(id)
                .debug_selector(move || format!("section-{name}"))
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .h_8()
                .px_3()
                .rounded_lg()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().sidebar_accent))
                .child(Icon::new(icon).size_4())
                .child(tr(name))
        };
        let sections = Section::ALL.into_iter().map(|section| {
            row(section.name(), section.icon(), section.name())
                .when(!searching && self.settings.section == section, |row| {
                    row.bg(cx.theme().sidebar_accent)
                        .font_weight(FontWeight::MEDIUM)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.settings.section = section;
                    if section == Section::Accounts {
                        this.agy_accounts(super::agy_accounts::AgyDo::List, cx);
                    }
                    if section == Section::McpServers {
                        this.open_mcp_page(window, cx);
                    }
                    if section == Section::Bots {
                        this.settings.google.changed();
                    }
                    this.settings.shortcuts.stop();
                    if section == Section::MobileEmulator {
                        this.check_emulator(cx);
                    }
                    if section == Section::Integrations {
                        this.check_integrations(window, cx);
                    }
                    if section == Section::Usage {
                        this.refresh_stats(cx);
                    }
                    this.focus_settings(window, cx);
                    cx.notify();
                }))
        });
        div()
            .w(px(256.))
            .flex_none()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .text_sm()
            .child(
                row("back-to-app", IconName::ArrowLeft, "Back to app")
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_settings(window, cx))),
            )
            .children(
                self.settings
                    .search
                    .as_ref()
                    .map(|(input, _)| Input::new(input)),
            )
            // More sections than a low window holds.
            .child(
                div()
                    .id("settings-sections")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .overflow_y_scroll()
                    .children(sections),
            )
    }

    fn uninstall_control(cx: &Context<Self>) -> Div {
        div().child(
            button("uninstall-orcxide", tr("Uninstall…"), false, cx)
                .on_click(cx.listener(|this, _, window, cx| this.ask_uninstall(window, cx))),
        )
    }

    fn setting_row(
        &self,
        setting: &'static Setting,
        config: &Config,
        fixed: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let key = setting.key;
        let control = match setting.control {
            Control::Switch(on) | Control::Inverse(on) => switch(on(config), cx),
            Control::ChatPermissions => Self::chat_permissions(config, cx),
            Control::Command => self.command_control(cx),
            Control::Uninstall => Self::uninstall_control(cx),
            Control::Kept(on, _) => {
                let values = [("false", tr("Off")), ("true", tr("On"))];
                let chosen = if on(&self.kept.view) { "true" } else { "false" };
                segments(key, &values, chosen, fixed, cx)
            }
            Control::Either([off, yes], on) => {
                let values = [("false", tr(off)), ("true", tr(yes))];
                let chosen = if on(config) { "true" } else { "false" };
                segments(key, &values, chosen, fixed, cx)
            }
            Control::Cleanup => self.cleanup_status(cx),
            Control::Sessions => self.sessions_control(cx),
            Control::Looks(looks) => Self::looks_control(key, looks, config, fixed, cx),
            Control::Choice(values, chosen) => {
                let values: Vec<_> = values.iter().map(|&value| (value, value)).collect();
                segments(key, &values, chosen(config), fixed, cx)
            }
            Control::Named(values, chosen) => {
                let values: Vec<_> = values
                    .iter()
                    .map(|&(value, said)| (value, tr(said)))
                    .collect();
                segments(key, &values, chosen(config), fixed, cx)
            }
            Control::Number(number) => self.number_control(key, number, config, fixed, cx),
            Control::Rows => self.rows_control(config, fixed, cx),
            Control::Text(_) | Control::Color(_) | Control::Proxy(_) | Control::Hosts(_) => {
                self.text_control(key, fixed)
            }
            Control::Reset(keys) => Self::reset_control(keys, fixed, cx),
            Control::Secret(secret) => self.usage_key_control(secret, setting.title, cx),
            Control::Font(_) => self.font_control(key, fixed, cx),
            Control::AppIcon => Self::app_icon_control(config, fixed, cx),
            Control::Sound => Self::sound_control(config, fixed, cx),
            Control::Volume => self.volume_control(config, fixed, cx),
            Control::Test => self.test_control(cx),
            Control::Agent => self.agent_control(config, fixed, cx),
            Control::DefaultHost => Self::default_host_control(config, fixed, cx),
            Control::EmulatorDevice => self.emulator_device_control(config, fixed, cx),
            Control::NewChats => {
                let values = [("last", tr("Last workspace")), ("new", tr("New workspace"))];
                let chosen = match config.appearance.new_chats_start_in.as_str() {
                    "new" => "new",
                    "last" => "last",
                    _ if self.kept.view.unified.threads_only => "last",
                    _ => "new",
                };
                segments(key, &values, chosen, fixed, cx)
            }
            Control::Encoding => Self::encoding_control(config, fixed, cx),
            Control::Zoom => Self::zoom_control(config, fixed, cx),
            Control::CardStyle => self.card_style_control(key, config, fixed, cx),
        };
        div()
            .id(key)
            .debug_selector(move || format!("setting-{key}"))
            .flex()
            // In a narrow window the control goes under the words instead of squeezing them.
            .flex_wrap()
            .items_center()
            .gap_4()
            .px_4()
            .py_3()
            .child(self.setting_words(setting, config, fixed, cx))
            .child(control)
            .children(Self::restart_banner(key, config, cx))
            .when(!fixed && setting.pressed_by_its_row(), |row| {
                row.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.change_setting(key, None, window, cx);
                    }))
            })
    }

    /// The title of a setting and what is said under it.
    fn setting_words(
        &self,
        setting: &'static Setting,
        config: &Config,
        fixed: bool,
        cx: &Context<Self>,
    ) -> Div {
        let key = setting.key;
        let muted = cx.theme().muted_foreground;
        let (title, said) = setting.words(config);
        div()
            .flex_1()
            .min_w(px(240.))
            .child(if key == "agents.status_hooks" {
                self.hooks_title(title, config.agents.status_hooks, cx)
            } else {
                div().font_weight(FontWeight::MEDIUM).child(tr(title))
            })
            .child(said_of(key, said, muted))
            .children(
                (key == super::history_sweep::SETTING)
                    .then(|| self.codex_history_said())
                    .flatten()
                    .map(|size| div().text_xs().text_color(muted).child(size)),
            )
            .children(fixed.then(|| {
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("set by the administrator"))
            }))
    }

    /// Orca's "Restart required" under "Window material", while the windows are not what the settings say.
    fn restart_banner(key: &str, config: &Config, cx: &Context<Self>) -> Option<Div> {
        let material = config.appearance.window_material;
        let wanted = material.shows_through(config.terminal.background_opacity);
        if key != "appearance.window_material" || wanted == crate::look::see_through(cx) {
            return None;
        }
        let said = div()
            .flex_1()
            .min_w(px(240.))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Restart required")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("Restart orcxide to apply the window material change.")),
            );
        let now = button("window-material-restart", tr("Restart now"), true, cx)
            .text_xs()
            .on_click(cx.listener(|this, _, _, cx| this.restart(cx)));
        Some(
            div()
                .debug_selector(|| "window-material-banner".to_owned())
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().warning)
                .px_3()
                .py_2()
                .child(said)
                .child(now),
        )
    }

    /// The one setting of the shortcuts that is a row like the others, when the search asks for it.
    fn priority_row(
        &self,
        files: &SettingsFiles,
        config: &Config,
        sought: &str,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        SETTINGS
            .iter()
            .find(|s| s.section == Section::Shortcuts && s.matches(sought))
            .map(|setting| {
                let fixed = managed(&files.managed, setting.key);
                self.setting_row(setting, config, fixed, cx)
            })
    }

    /// The card of a section that draws itself.
    fn own_card(
        &self,
        section: Section,
        files: &SettingsFiles,
        config: &Config,
        sought: &str,
        cx: &Context<Self>,
    ) -> Option<Div> {
        match section {
            Section::Usage => Some(self.stats_view(cx)),
            Section::QuickCommands => self.quick_card(sought, cx),
            Section::Projects => self.project_cards(sought, cx),
            Section::McpServers => self.mcp_card(sought, cx),
            Section::Plugins => self.plugin_cards(sought, cx),
            Section::Accounts => self.accounts_page(files, config, sought, cx),
            Section::Integrations => self.integration_cards(sought, cx),
            _ => {
                let priority = self.priority_row(files, config, sought, cx);
                self.shortcut_list(files, config, sought, priority, cx)
            }
        }
    }

    /// The accounts, and under them the rows of the providers whose usage is asked with a key or a switch.
    fn accounts_page(
        &self,
        files: &SettingsFiles,
        config: &Config,
        sought: &str,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let cards = self.account_cards(sought, cx);
        let rows: Vec<_> = SETTINGS
            .iter()
            .filter(|s| s.section == Section::Accounts && s.matches(sought) && s.applies(config))
            .enumerate()
            .map(|(at, setting)| {
                let fixed = managed(&files.managed, setting.key);
                div()
                    .when(at > 0, |line| {
                        line.border_t_1().border_color(cx.theme().border)
                    })
                    .child(self.setting_row(setting, config, fixed, cx))
            })
            .collect();
        if rows.is_empty() {
            return cards;
        }
        let card = div()
            .flex()
            .flex_col()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .children(rows);
        Some(div().flex().flex_col().gap_6().children(cards).child(card))
    }

    /// What stands under the settings of a section.
    fn under_settings(
        &self,
        section: Section,
        config: &Config,
        sought: &str,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        match section {
            Section::Bots if config.bots.enabled => self
                .google_card(sought, cx)
                .map(IntoElement::into_any_element)
                .into_iter()
                .collect(),
            Section::MobileEmulator => self.emulator_cards(sought, cx),
            Section::Browser if !sought.is_empty() => {
                let mut cards = Vec::new();
                if self.profiles_sought(sought) {
                    cards.extend(self.profile_cards(cx));
                }
                if Self::passwords_sought(sought) {
                    cards.extend(self.password_card(cx));
                }
                if Self::site_permissions_sought(sought) {
                    cards.extend(self.site_permission_card(cx));
                }
                cards
            }
            Section::General if !sought.is_empty() && Self::command_line_sought(sought) => {
                self.command_line_rows(cx)
            }
            _ if !sought.is_empty() => Vec::new(),
            // The version and the check.
            Section::General => self
                .open_in_card(cx)
                .map(IntoElement::into_any_element)
                .into_iter()
                .chain([self.place_rows(None, cx).into_any_element()])
                .chain([self.update_row(cx).into_any_element()])
                .chain(self.command_line_rows(cx))
                .chain([self
                    .skill_panel(
                        "computer-skill",
                        "orcxide-computer-use",
                        "orcxide Computer Use skill",
                        "Enables agents to inspect and operate local desktop apps.",
                        cx,
                    )
                    .into_any_element()])
                .collect(),
            Section::Tasks => vec![
                self.skill_panel(
                    "linear-skill",
                    "linear-tickets",
                    "Linear agent skill",
                    "Install the Linear skill for agents to read and update tickets.",
                    cx,
                )
                .into_any_element(),
            ],
            Section::Agents => self.agent_catalog(cx),
            Section::Orchestration => self.orchestration_rows(cx),
            Section::Browser => {
                let mut cards: Vec<AnyElement> = config
                    .browser
                    .agent_use
                    .unwrap_or(true)
                    .then(|| {
                        self.skill_panel(
                            "browser-skill",
                            "orcxide-cli",
                            "Install browser use skill",
                            "Install the Browser Use skill so agents can operate orcxide's browser.",
                            cx,
                        )
                        .into_any_element()
                    })
                    .into_iter()
                    .collect();
                cards.extend(self.ssh_route_cards(cx));
                cards.extend(self.profile_cards(cx));
                cards.extend(self.password_card(cx));
                cards.extend(self.site_permission_card(cx));
                cards
            }
            Section::SourceControl => self.recipe_rows(cx),
            Section::Voice => {
                let mut rows = self.microphone_rows(cx);
                rows.extend(self.speech_model_rows(cx));
                rows.extend(self.cloud_rows(cx));
                rows.extend(self.dictation_cleanup_rows(cx));
                rows.extend(self.vocabulary_rows(cx));
                rows
            }
            Section::Notifications => self.machine_rows(cx),
            Section::Cleanup => self.cleanup_activity(cx),
            Section::Terminal => [Source::Ghostty, Source::Kitty]
                .map(|source| Self::import_row(source, cx))
                .into_iter()
                .chain([self.theme_import_row(cx)])
                .collect(),
            _ => Vec::new(),
        }
    }

    /// A switch for each SSH host: whether it can notify here.
    fn machine_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let muted = self.notifications.sources.muted_hosts.clone();
        let hosts = self.hosts.targets.iter().map(|t| &t.label);
        // What was muted stays within reach after its host was taken out.
        let gone = muted
            .iter()
            .filter(|&name| self.hosts.targets.iter().all(|t| t.label != *name));
        let names: Vec<String> = hosts.chain(gone).cloned().collect();
        let rows = names.into_iter().enumerate().map(|(at, name)| {
            let on = !muted.contains(&name);
            let mut wanted: toml_edit::Array = muted
                .iter()
                .filter(|&m| *m != name)
                .map(String::as_str)
                .collect();
            if on {
                wanted.push(name.as_str());
            }
            div()
                .id(("machine", at))
                .debug_selector(move || format!("machine-{at}"))
                .flex()
                .items_center()
                .gap_4()
                .px_4()
                .py_3()
                .cursor_pointer()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::MEDIUM).child(name.clone()))
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child(tr("Whether this machine can notify you here.")),
                        ),
                )
                .child(switch(on, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let new = Some(wanted.clone().into());
                    this.put_setting("notifications.sources.muted_hosts", new, window, cx);
                }))
                .into_any_element()
        });
        rows.collect()
    }

    fn on_settings_keys(page: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        page.key_context(CONTEXT)
            .on_action(cx.listener(|this, _: &SearchSettings, window, cx| {
                this.focus_settings(window, cx);
            }))
            .map(|page| Self::on_settings_escape(page, cx))
    }

    /// Escape on the page of the settings, and on the list of their sections with its search.
    pub(super) fn on_settings_escape<E: InteractiveElement>(element: E, cx: &Context<Self>) -> E {
        element
            // From a field, which takes the key as an action of its own, and else as a key.
            .on_action(cx.listener(|this, _: &input::Escape, window, cx| {
                this.escape_settings(window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let stroke = &event.keystroke;
                if stroke.key == "escape" && !stroke.modifiers.modified() {
                    cx.stop_propagation();
                    this.escape_settings(window, cx);
                }
            }))
    }

    /// Escape in the settings empties their search, and else leaves them. The shortcuts, where the key may have been
    /// meant for a key that was being recorded, are left by the second one. As in Orca.
    fn escape_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((input, _)) = &self.settings.search
            && !input.read(cx).value().is_empty()
        {
            input.update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.focus(window, cx);
            });
            return cx.notify();
        }
        if self.settings.section == Section::Shortcuts && self.settings.escape_again.is_none() {
            let asked: SharedString = tr("Press ESC again to exit settings").into();
            self.settings.said = Some(asked.clone());
            self.settings.escape_again = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(ESCAPE_AGAIN).await;
                let _ = this.update(cx, |this, cx| {
                    this.settings.escape_again = None;
                    if this.settings.said.as_ref() == Some(&asked) {
                        this.settings.said = None;
                    }
                    cx.notify();
                });
            }));
            return cx.notify();
        }
        self.toggle_settings(window, cx);
    }

    fn recipe_names_chats(&self) -> bool {
        let recipe = self.ai.config.recipe(ActionId::ConversationName, None);
        let said = |value: &Option<String>| value.as_deref().is_some_and(|v| !v.trim().is_empty());
        said(&recipe.agent) || said(&recipe.arguments)
    }

    /// The row of a setting and what is said right under it.
    fn row_with_what_follows(
        &self,
        setting: &'static Setting,
        config: &Config,
        fixed: bool,
        cx: &Context<Self>,
    ) -> impl Iterator<Item = AnyElement> {
        let row = self
            .setting_row(setting, config, fixed, cx)
            .into_any_element();
        // Who does not follow a new default is said where it was changed.
        let kept = (setting.key == "agents.default_surface")
            .then(|| self.kept_surfaces(config, cx))
            .flatten();
        let hooks = (setting.key == "agents.status_hooks")
            .then(|| self.hook_rows(config, fixed, cx))
            .flatten();
        std::iter::once(row)
            .chain(kept.map(IntoElement::into_any_element))
            .chain(hooks.map(IntoElement::into_any_element))
    }

    pub(super) fn settings_view(&self, cx: &Context<Self>) -> AnyElement {
        let Some(files) = &self.settings.files else {
            return div().into_any_element();
        };
        let config = Config::load_from(Some(&files.user), &files.managed).unwrap_or_default();
        let sought = self.sought(cx);
        // A search looks in every section.
        let cards = Section::ALL.into_iter().filter_map(|section| {
            if sought.is_empty() && section != self.settings.section {
                return None;
            }
            // With nothing sought, the figures of Usage take the place of its settings.
            if section.draws_itself() && (section != Section::Usage || sought.is_empty()) {
                return self.own_card(section, files, &config, &sought, cx);
            }
            let values = if section == Section::Values {
                self.value_rows(files, &sought, cx)
            } else {
                Vec::new()
            };
            let under = self.under_settings(section, &config, &sought, cx);
            let rows: Vec<_> = SETTINGS
                .iter()
                .filter(|s| s.section == section && s.matches(&sought) && s.applies(&config))
                // As in Orca, not where the recipe says who writes the names.
                .filter(|s| s.key != ANTIGRAVITY_NAMING || !self.recipe_names_chats())
                .flat_map(|setting| {
                    let fixed = managed(&files.managed, setting.key);
                    self.row_with_what_follows(setting, &config, fixed, cx)
                })
                .chain(values.into_iter().map(IntoElement::into_any_element))
                .chain(under)
                .enumerate()
                .map(|(at, row)| {
                    div()
                        .when(at > 0, |line| {
                            line.border_t_1().border_color(cx.theme().border)
                        })
                        .child(row)
                })
                .collect();
            (!rows.is_empty()).then(|| {
                let card = div()
                    .flex()
                    .flex_col()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .children(rows);
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr(section.name())),
                    )
                    .children((section == Section::Values).then(|| {
                        div().text_color(cx.theme().muted_foreground).child(tr(
                            "Written as in the file; Enter saves. Most are used from the next start.",
                        ))
                    }))
                    .child(card)
            })
        });
        div()
            .id("settings")
            .track_focus(&self.overlay_focus)
            .map(|page| Self::on_settings_keys(page, cx))
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .p_6()
            .text_sm()
            .child(
                div()
                    .w_full()
                    .max_w(px(720.))
                    .flex()
                    .flex_col()
                    .gap_6()
                    .children(self.settings.said.clone())
                    .children(cards)
                    .children(
                        (!sought.is_empty() || self.settings.section == Section::Terminal)
                            .then(|| self.colors_card(&config, &sought, cx))
                            .flatten(),
                    )
                    .child(Self::settings_file_links(cx)),
            )
            .into_any_element()
    }
}

/// One of a few values side by side, the chosen one marked, each with what a press on it does.
pub(super) fn segments_of<T: Copy + PartialEq + 'static>(
    values: &[(T, impl Into<SharedString> + Clone)],
    chosen: T,
    cx: &Context<Workbench>,
    press: fn(&mut Workbench, T, &mut Window, &mut Context<Workbench>),
) -> Div {
    let segments = values.iter().enumerate().map(|(at, (value, said))| {
        let (value, said) = (*value, said.clone().into());
        div()
            .id(("segment", at))
            .px_2()
            .py_0p5()
            .rounded_md()
            .when(value == chosen, |segment| {
                segment
                    .bg(cx.theme().secondary)
                    .font_weight(FontWeight::MEDIUM)
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                press(this, value, window, cx);
            }))
            .child(said)
    });
    div()
        .flex()
        .gap_0p5()
        .p_0p5()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .children(segments)
}

/// The values of a setting side by side.
fn segments(
    key: &'static str,
    values: &[(&'static str, &'static str)],
    chosen: &str,
    fixed: bool,
    cx: &Context<Workbench>,
) -> Div {
    let segments = values.iter().map(|&(value, said)| {
        div()
            .id(value)
            .debug_selector(move || format!("{key}-{value}"))
            .px_2()
            .py_0p5()
            .rounded_md()
            .when(value == chosen, |segment| {
                segment
                    .bg(cx.theme().secondary)
                    .font_weight(FontWeight::MEDIUM)
            })
            .when(!fixed, |segment| {
                segment
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.change_setting(key, Some(value), window, cx);
                    }))
            })
            .child(said)
    });
    div()
        .flex()
        .gap_0p5()
        .p_0p5()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .children(segments)
}

/// The picture of a switch; the row it is in takes the press.
pub(super) fn switch(on: bool, cx: &App) -> Div {
    div()
        .w(px(32.))
        .h(px(18.))
        .flex_none()
        .flex()
        .items_center()
        .px(px(2.))
        .rounded_full()
        .bg(if on {
            cx.theme().primary
        } else {
            cx.theme().input
        })
        .when(on, Styled::justify_end)
        .child(div().size(px(14.)).rounded_full().bg(cx.theme().background))
}

#[cfg(test)]
mod tests {
    use super::{Config, DRAWN, SETTINGS, VALUES, managed, shown, write};
    use std::fs;
    use std::path::Path;

    #[test]
    fn a_value_is_set_and_the_rest_is_kept() {
        let root = std::env::temp_dir().join(format!("orcxide-settings-{}", std::process::id()));
        let file = root.join("new/config.toml");
        write(&file, "autosave", Some(true.into())).expect("a new file");
        std::fs::write(&file, "# mine\nautosave = false\n[font]\nsize = 12\n").expect("write");
        write(&file, "autosave", Some(true.into())).expect("set");
        write(&file, "notifications.enabled", Some(false.into())).expect("a new table");
        let text = std::fs::read_to_string(&file).expect("read");
        assert!(
            text.starts_with("# mine\nautosave = true\n[font]\nsize = 12\n"),
            "{text}"
        );
        assert!(text.contains("[notifications]\nenabled = false"), "{text}");
        assert!(managed(&file, "notifications.enabled") && managed(&file, "autosave"));
        assert!(!managed(&file, "notifications.sound") && !managed(&file, "theme"));
        std::fs::write(&file, "nonsense").expect("write");
        assert!(write(&file, "autosave", Some(true.into())).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn every_setting_of_the_file_is_in_the_window() {
        // A table is there by its own name, or each of what is in it is.
        fn check(name: &str, value: &toml::Value) {
            let known = SETTINGS.iter().any(|s| s.key == name)
                || VALUES.contains(&name)
                || DRAWN.contains(&name);
            match value.as_table().filter(|_| !known) {
                Some(table) => {
                    for (inner, value) in table {
                        check(&format!("{name}.{inner}"), value);
                    }
                }
                None => assert!(known, "{name}"),
            }
        }
        let all = toml::Value::try_from(Config::default()).unwrap();
        for (name, value) in all.as_table().unwrap() {
            check(name, value);
        }
    }

    #[test]
    fn a_list_is_written_and_a_wrong_value_is_not() {
        let root =
            std::env::temp_dir().join(format!("orcxide-settings-values-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let file = root.join("config.toml");
        fs::write(&file, "# mine\nautosave = true\n").unwrap();
        let accounts = r#"[{ agent = "claude", name = "Work", directory = "/tmp/work" }]"#;
        write(&file, "agents.accounts", Some(accounts.parse().unwrap())).unwrap();
        let config = Config::load_from(Some(&file), Path::new("/nonexistent")).unwrap();
        assert_eq!(config.agents.accounts[0].name, "Work");
        assert!(shown(&config, "agents.accounts").contains("Work"));

        let before = fs::read_to_string(&file).unwrap();
        assert!(before.starts_with("# mine"));
        assert!(write(&file, "font.size", Some(1.0.into())).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), before);

        write(&file, "agents.accounts", None).unwrap();
        let config = Config::load_from(Some(&file), Path::new("/nonexistent")).unwrap();
        assert_eq!(config.agents.accounts, []);
        let _ = fs::remove_dir_all(&root);
    }
}
