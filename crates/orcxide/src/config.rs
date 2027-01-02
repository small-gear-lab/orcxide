//! The settings of the user: `$XDG_CONFIG_HOME/orcxide/config.toml`.

use orcxide_core::Status;
use orcxide_core::statuses::StatusDefinition;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::browser::address::SearchEngine;
use crate::cleanup_rules::{MAX_DAYS, Rules};

mod editor;
use crate::custom_agents::{PromptDelivery, StatusPreset};
use crate::github::issue_source::IssueSource;
use crate::i18n::{Language, tr, trf};
use crate::mcp::McpServer;
use crate::remotes::Remote;
use crate::ssh_target::SshTarget;
pub use editor::{AUTOSAVE_DELAYS, EditorConfig, Ligatures, MarkdownView};
use orcxide_core::Roots;
use orcxide_core::source_ai::{ActionId, Recipe};
use orcxide_core::{AGENTS, BranchPrefix, NewWorktree, Permissions, QuickCommand};
use orcxide_terminal::{COLORS, Palette, Rgb, Scheme};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The name other devices and hosts list this computer under; its host name when empty.
    pub machine_name: String,
    pub font: FontConfig,
    pub editor: EditorConfig,
    pub terminal: TerminalConfig,
    pub cleanup: CleanupConfig,
    pub agents: AgentsConfig,
    pub notifications: NotificationsConfig,
    pub window: WindowConfig,
    pub orchestration: OrchestrationConfig,
    pub voice: VoiceConfig,
    pub artifacts: ArtifactsConfig,
    pub updates: UpdatesConfig,
    pub tabs: TabsConfig,
    pub confirmations: ConfirmationsConfig,
    pub floating: FloatingConfig,
    pub dashboard: DashboardConfig,
    /// The workspace board: its statuses and how wide its columns are.
    pub board: BoardConfig,
    pub tasks: TasksConfig,
    /// By repository: whether the issues of a fork are read from `upstream` or `origin`.
    pub issue_sources: BTreeMap<PathBuf, IssueSource>,
    /// The editor outside of orcxide: the program and its arguments, to which the file or directory is added.
    pub external_editor: Vec<String>,
    /// The apps of the "Open in" menu of a workspace.
    pub open_in_applications: OpenInApplications,
    pub workspaces: WorkspacesConfig,
    pub appearance: AppearanceConfig,
    /// How the menu of the button for a new tab is arranged.
    pub new_tab_menu: NewTabMenuConfig,
    /// By extension: the command that formats a saved file, to which its path is added.
    pub formatters: BTreeMap<String, Vec<String>>,
    /// Save a file that is edited a moment after the typing stops.
    pub autosave: bool,
    /// The keys of Vim in the built-in editor.
    pub vim: bool,
    /// Show diffs in two columns, the old file at the left.
    pub side_by_side_diff: bool,
    /// By action: the keys in place of the usual ones; an empty text for none.
    pub keybindings: BTreeMap<String, crate::workbench::Keys>,
    /// Who takes a key that is a shortcut and that the program of a terminal would use.
    pub shortcut_priority: ShortcutPriority,
    pub theme: ThemeChoice,
    pub language: Language,
    pub network: NetworkConfig,
    /// The SSH hosts that were added, by the name `host` of a remote repository says.
    pub ssh_hosts: Vec<SshTarget>,
    /// Names of hosts that were removed: "Add all" of `~/.ssh/config` leaves them out until they are restored.
    pub removed_ssh_hosts: Vec<String>,
    /// Repositories on SSH hosts.
    pub remotes: Vec<Remote>,
    pub drafts: DraftsConfig,
    pub source_control: SourceControlConfig,
    pub source_control_ai: SourceAiConfig,
    pub bots: BotsConfig,
    pub usage: UsageConfig,
    pub usage_accounts: UsageAccounts,
    pub usage_history: UsageHistoryConfig,
    pub computer: ComputerConfig,
    pub mobile_emulator: MobileEmulatorConfig,
    pub browser: BrowserConfig,
    /// Commands and prompts that are run with one click.
    pub quick_commands: Vec<QuickCommand>,
    /// The colors of an enabled plugin, as `plugin/theme`.
    pub plugin_theme: Option<String>,
    /// As `plugin_theme`, for one mode, where it stands in place of it.
    pub plugin_theme_light: Option<String>,
    pub plugin_theme_dark: Option<String>,
    /// The colors of the code in the light mode, apart from those of the app: `light`, `dark` or `plugin/theme`.
    pub editor_theme_light: Option<String>,
    /// As `editor_theme_light`, for the dark mode.
    pub editor_theme_dark: Option<String>,
    /// The pictures of files of an enabled plugin, as `plugin/title`.
    pub icon_theme: Option<String>,
    /// How plugins of catalogs update: `auto`, which is also without this, or `manual`.
    pub plugin_update_policy: Option<String>,
    pub files: FilesConfig,
    pub chat: ChatConfig,
}

/// An app of the "Open in" menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenInApplication {
    pub label: String,
    /// The program and its arguments, separated by spaces; the directory is added.
    pub command: String,
}

/// How many apps the menu has at most, as in Orca.
pub const OPEN_IN_MAX: usize = 8;

/// The editors Orca offers to add, by name and command.
pub const OPEN_IN_PRESETS: [(&str, &str); 5] = [
    ("VS Code", "code"),
    ("Cursor", "cursor"),
    ("Zed", "zed"),
    ("Devin Desktop", "devin-desktop"),
    ("Antigravity IDE", "antigravity-ide"),
];

/// The apps of the menu: VS Code until it is changed, as in Orca.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OpenInApplications(pub Vec<OpenInApplication>);

impl Default for OpenInApplications {
    fn default() -> Self {
        let (label, command) = OPEN_IN_PRESETS[0];
        Self(vec![OpenInApplication {
            label: label.to_owned(),
            command: command.to_owned(),
        }])
    }
}

/// Where new workspaces are made and what their branches are called.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
// Each is a switch of its own in the settings.
#[allow(clippy::struct_excessive_bools)]
pub struct WorkspacesConfig {
    /// A directory shared by all projects, or a relative one inside each project; the one of orcxide when empty.
    pub directory: String,
    /// Make workspaces in a directory named after the repository, inside a shared one.
    pub nest: bool,
    pub branch_prefix: PrefixChoice,
    pub branch_prefix_custom: String,
    /// Fast-forward the local base branch when a workspace is made, unless it has work of its own.
    pub update_local_base: bool,
    /// Leave the worktrees of a project that were made outside orcxide out of the lists. Nothing is done to them.
    pub hide_external: bool,
    /// The listed places (`claude`, `gsd` or one of `places`) whose worktrees are shown.
    pub shown_places: Vec<String>,
    /// Folders whose worktrees are shown or hidden as one.
    pub places: Vec<PathBuf>,
    /// Delete the branch of a removed worktree even when it is not merged, without asking.
    pub delete_kept_branches: bool,
    /// Combine the pack files of shallow clones too, as those of full clones are.
    pub tidy_shallow_clones: bool,
    /// Where a new workspace of a project that is also on SSH hosts is made: `local`, or `ssh:` and the name of a
    /// host; empty to follow the workspace that is shown.
    pub default_host: String,
}

impl Default for WorkspacesConfig {
    fn default() -> Self {
        Self {
            directory: String::new(),
            nest: true,
            branch_prefix: PrefixChoice::default(),
            branch_prefix_custom: String::new(),
            update_local_base: false,
            // As Orca.
            hide_external: true,
            shown_places: Vec::new(),
            places: Vec::new(),
            delete_kept_branches: false,
            tidy_shallow_clones: false,
            default_host: String::new(),
        }
    }
}

/// How changes are listed and compared, and what a new pull request starts with.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SourceControlConfig {
    pub group_order: GroupOrder,
    /// How often pull requests and checks are asked about by themselves.
    pub pr_auto_refresh: PrRefresh,
    /// How the changed files are listed, as last chosen in the panel.
    pub view_mode: ChangesView,
    pub compare_base: CompareBase,
    pub jira_key_casing: KeyCasing,
    /// Create pull requests as drafts unless changed in the form.
    pub draft: bool,
    /// Start the description with the template of the repository.
    pub use_template: bool,
    /// Have a title and a description drafted when the form opens without a description.
    pub generate_on_open: bool,
    /// Open the made pull request in the browser.
    pub open_after_create: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChangesView {
    #[default]
    List,
    Tree,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PrRefresh {
    #[default]
    Default,
    Reduced,
    /// Kept from a file that says it; the window shows it as "Less often".
    Minimal,
    Off,
}

impl PrRefresh {
    /// How many times as long as usual is waited; none where nothing is asked by the clock.
    #[must_use]
    pub const fn factor(self) -> Option<u32> {
        match self {
            Self::Default => Some(1),
            Self::Reduced => Some(5),
            Self::Minimal => Some(10),
            Self::Off => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GroupOrder {
    #[default]
    ChangesFirst,
    StagedFirst,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CompareBase {
    #[default]
    RepositoryDefault,
    BranchUpstream,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeyCasing {
    #[default]
    Lowercase,
    Preserve,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PrefixChoice {
    #[default]
    GitUsername,
    Custom,
    None,
}

impl WorkspacesConfig {
    pub fn prefix(&self) -> BranchPrefix {
        match self.branch_prefix {
            PrefixChoice::GitUsername => BranchPrefix::GitUsername,
            PrefixChoice::Custom => BranchPrefix::Custom(self.branch_prefix_custom.clone()),
            PrefixChoice::None => BranchPrefix::None,
        }
    }

    /// Say to a workspace that is asked for where it goes and what is put before its branch.
    pub fn place(&self, wanted: &mut NewWorktree) {
        wanted.prefix = self.prefix();
        wanted.update_base = self.update_local_base;
        wanted.flat = !self.nest;
        let directory = self.directory.trim();
        wanted.directory = (!directory.is_empty()).then(|| crate::workbench::expanded(directory));
    }
}

/// The order of the kinds of tabs in the menu of the button for a new tab, and those left out of it: `terminal`,
/// `browser`, `markdown`, `open-markdown`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NewTabMenuConfig {
    pub order: Vec<String>,
    pub hidden: Vec<String>,
}

/// The typeface and the size of the window.
/// The pictures of the icon in the tray.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppIcon {
    #[default]
    Classic,
    Light,
    Blue,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
// Each is a switch of its own in the settings.
#[allow(clippy::struct_excessive_bools)]
pub struct AppearanceConfig {
    /// Which of the card designs of Orca the sidebar draws.
    pub card_style: CardStyle,
    /// What shows behind translucent terminals.
    pub window_material: WindowMaterial,
    /// Geist when empty.
    pub font_family: String,
    /// Steps of 1.2 times the size, as Orca counts its zoom; 0 is the usual size.
    pub ui_zoom: f32,
    /// No animations of menus, dialogs and scrolling.
    pub reduce_visual_effects: bool,
    pub show_tasks_button: bool,
    pub show_automations_button: bool,
    /// Off until asked for, as in Orca.
    pub show_artifacts_button: bool,
    pub show_skills_button: bool,
    /// The rail of icons is hidden until the pointer is at the left edge of the window.
    pub app_rail_auto_hide: bool,
    /// The line at the foot of the window.
    pub show_status_bar: bool,
    /// Orca's "Show Titlebar App Name".
    pub show_titlebar_app_name: bool,
    /// Orca's "Tiling window manager mode": no title bar, only a button that closes the window.
    pub tiling_window_mode: bool,
    /// Whether the left sidebar has a tint of its own.
    pub sidebar_appearance: SidebarAppearance,
    /// The color that is mixed into the background of a tinted sidebar, as `#rrggbb`.
    pub sidebar_tint_color: String,
    /// How much of it, from 0 to [`SIDEBAR_TINT_MAX`].
    pub sidebar_tint_strength: f32,
    /// What the status bar shows besides the usage of agents.
    pub status_bar_ssh: bool,
    pub status_bar_resources: bool,
    pub status_bar_ports: bool,
    /// The text of each provider's usage in the status bar, with placeholders; the built-in one when empty.
    pub status_bar_usage_format: String,
    /// Such a text for one provider, by its id, which wins over the one for all.
    pub status_bar_usage_format_by_provider: BTreeMap<String, String>,
    /// Which picture the icon in the tray is.
    pub app_icon: AppIcon,
    /// The image of `custom`: a square PNG or JPEG, read from where it is.
    pub app_icon_file: String,
    /// A small animal that floats over the window and shows what the agents do.
    pub pet: bool,
    /// Orca's experimental "Unified sidebar".
    pub unified_sidebar: bool,
    /// "New chats start in" of that sidebar: `last` or `new`; as the list is shown when empty.
    pub new_chats_start_in: String,
    /// Show moving dots instead of the mark of an agent at work.
    pub new_agent_loader: bool,
    /// Show pinned worktrees in the other groups of the list as well as among the pinned.
    pub keep_pinned_in_lists: bool,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            font_family: String::new(),
            ui_zoom: 0.0,
            reduce_visual_effects: false,
            show_tasks_button: true,
            show_automations_button: true,
            show_artifacts_button: false,
            show_skills_button: false,
            app_rail_auto_hide: false,
            show_status_bar: true,
            show_titlebar_app_name: true,
            tiling_window_mode: false,
            sidebar_appearance: SidebarAppearance::default(),
            card_style: CardStyle::default(),
            window_material: WindowMaterial::default(),
            sidebar_tint_color: SIDEBAR_TINT.0.to_owned(),
            sidebar_tint_strength: SIDEBAR_TINT.1,
            status_bar_ssh: true,
            status_bar_resources: true,
            status_bar_ports: true,
            status_bar_usage_format: String::new(),
            status_bar_usage_format_by_provider: BTreeMap::new(),
            app_icon: AppIcon::default(),
            app_icon_file: String::new(),
            pet: false,
            unified_sidebar: false,
            new_chats_start_in: String::new(),
            new_agent_loader: false,
            keep_pinned_in_lists: false,
        }
    }
}

/// The designs of a workspace card in the sidebar.
// Ported from Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/renderer/src/store/appearance/worktree-card-style.ts
//   src/shared/settings/default-experimental-settings.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
// The choices of the window material follow Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/shared/app-lifecycle/windows/window-material.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WindowMaterial {
    #[default]
    Off,
    /// The desktop shows through. Linux compositors add their own blur, so "blur" is this too.
    #[serde(alias = "blur")]
    Translucent,
}

impl WindowMaterial {
    /// Whether the window is made see-through: only when something would show through it.
    pub fn shows_through(self, background_opacity: f32) -> bool {
        self != Self::Off && background_opacity < 1.0
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Translucent => "translucent",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CardStyle {
    Classic,
    PrFocused,
    /// What a new profile of Orca draws.
    #[default]
    Minimal,
}

impl CardStyle {
    pub const ALL: [Self; 3] = [Self::Classic, Self::PrFocused, Self::Minimal];

    /// As it is written in the settings file.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::PrFocused => "pr-focused",
            Self::Minimal => "minimal",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::PrFocused => "PR focused",
            Self::Minimal => "Minimal",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SidebarAppearance {
    #[default]
    Default,
    Tinted,
}

/// The color and the strength of the tint of the sidebar, and the strongest it gets, as Orca has them.
// Ported from Orca (https://github.com/stablyai/orca), commit 544803b9c:
//   src/shared/sidebar-list/appearance/left-sidebar-appearance.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
pub const SIDEBAR_TINT: (&str, f32) = ("#18181b", 0.08);
pub const SIDEBAR_TINT_MAX: f32 = 0.35;

impl AppearanceConfig {
    /// The tint of a tinted sidebar: its color and how much of it. A color that is none counts as the usual one.
    #[must_use]
    pub fn sidebar_tint(&self) -> Option<(Rgb, f32)> {
        if self.sidebar_appearance != SidebarAppearance::Tinted {
            return None;
        }
        let color =
            Rgb::parse(self.sidebar_tint_color.trim()).or_else(|| Rgb::parse(SIDEBAR_TINT.0))?;
        let strength = if self.sidebar_tint_strength.is_finite() {
            self.sidebar_tint_strength.clamp(0.0, SIDEBAR_TINT_MAX)
        } else {
            SIDEBAR_TINT.1
        };
        Some((color, strength))
    }
}

/// The range and the step of the zoom, as Orca has them.
pub const UI_ZOOM: (f32, f32, f32) = (-3.0, 5.0, 0.5);

/// Voice dictation, with the defaults of Orca.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
// Each is a switch of its own in the settings.
#[allow(clippy::struct_excessive_bools)]
pub struct VoiceConfig {
    pub enabled: bool,
    /// The speech model that is used, by its name in the settings; empty for none.
    pub model: String,
    /// `auto`, or the code of the language that is spoken.
    pub language: String,
    pub mode: DictationMode,
    /// The sounds made while thinking are taken out of what was dictated.
    pub remove_filler_words: bool,
    /// The name of the project is a hint for how to spell it.
    pub repo_name_hint: bool,
    /// The words that dictation spells as said here, in every project.
    pub dictation_terms: Vec<orcxide_core::Term>,
    /// The silence that ends a dictation that was not held.
    pub stop_after_silence: SilenceStop,
    /// How long the speech model stays loaded after a dictation.
    pub keep_model_loaded: KeepModel,
    /// The speech model runs on a graphics card when the program was built for it and one serves.
    pub speech_gpu: bool,
    /// The name of the source to listen to; the system's default when none.
    pub microphone: Option<String>,
    /// The server of the model "openai-compatible", and its name there. Its key is in the keyring.
    pub compatible_base_url: String,
    pub compatible_model: String,
    /// The agent that the user agreed to send dictated text to for cleanup; none leaves cleanup off.
    pub ai_cleanup_agent: Option<String>,
    /// What the agent is told; the built-in words when empty.
    pub ai_cleanup_instructions: String,
    /// The word that takes back what was said just before it; none when empty.
    pub correction_word: String,
}

/// How long an idle speech model stays loaded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeepModel {
    #[serde(rename = "never")]
    Never,
    #[serde(rename = "5")]
    FiveMinutes,
    #[default]
    #[serde(rename = "15")]
    Quarter,
    #[serde(rename = "60")]
    Hour,
    #[serde(rename = "always")]
    Always,
}

impl KeepModel {
    /// The minutes after which it is unloaded; none keeps it.
    pub const fn minutes(self) -> Option<u64> {
        match self {
            Self::Never => Some(0),
            Self::FiveMinutes => Some(5),
            Self::Quarter => Some(15),
            Self::Hour => Some(60),
            Self::Always => None,
        }
    }
}

/// How long nobody speaks before a dictation ends by itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SilenceStop {
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "30")]
    HalfMinute,
    #[default]
    #[serde(rename = "60")]
    Minute,
    #[serde(rename = "120")]
    TwoMinutes,
}

impl SilenceStop {
    pub const fn seconds(self) -> Option<u32> {
        match self {
            Self::Off => None,
            Self::HalfMinute => Some(30),
            Self::Minute => Some(60),
            Self::TwoMinutes => Some(120),
        }
    }
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            model: String::new(),
            language: "auto".to_owned(),
            mode: DictationMode::default(),
            remove_filler_words: true,
            repo_name_hint: true,
            dictation_terms: Vec::new(),
            stop_after_silence: SilenceStop::default(),
            keep_model_loaded: KeepModel::default(),
            speech_gpu: true,
            microphone: None,
            compatible_base_url: String::new(),
            compatible_model: String::new(),
            ai_cleanup_agent: None,
            ai_cleanup_instructions: String::new(),
            correction_word: orcxide_core::DEFAULT_CORRECTION_WORD.to_owned(),
        }
    }
}

/// What the shortcut of dictation does: start and stop by presses, by holding it, or either.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DictationMode {
    #[default]
    Auto,
    Hold,
    Toggle,
}

/// Sharing files by a link. There is no service unless one is named.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ArtifactsConfig {
    /// The origin of a service that speaks the protocol of Orca's.
    pub url: String,
    /// Whether `orcxide artifacts share` and `update`, which agents can run too, may publish.
    pub from_commands: bool,
}

/// The window of orcxide.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WindowConfig {
    /// Closing the window keeps the program running in the tray.
    pub minimize_to_tray_on_close: bool,
}

/// The board of all agents by state, which is off until it is turned on, as in Orca.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DashboardConfig {
    pub enabled: bool,
    pub mode: DashboardMode,
    /// Show the lane of the agents that went quiet without saying that they are done.
    pub show_idle: bool,
}

/// The columns of the workspace board, as Orca keeps them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BoardConfig {
    #[serde(deserialize_with = "orcxide_core::statuses::read")]
    pub statuses: Vec<StatusDefinition>,
    pub column_width: u16,
    /// Move the Linear issue of a workspace to the state that is named as its new status.
    pub sync_linear_status: bool,
    /// Whether there is a board. As in Orca, a profile that was used before it was retired keeps it, and a new one
    /// never sees it: see [`Config::settle_defaults`].
    pub available: bool,
}

impl Default for BoardConfig {
    fn default() -> Self {
        Self {
            statuses: orcxide_core::statuses::defaults(),
            column_width: 308,
            sync_linear_status: false,
            available: true,
        }
    }
}

impl BoardConfig {
    /// The narrowest and the widest a column is, and by how much a key changes it.
    pub const WIDTHS: (u16, u16, u16) = (220, 520, 20);

    pub fn width(&self) -> u16 {
        self.column_width.clamp(Self::WIDTHS.0, Self::WIDTHS.1)
    }

    /// The column that a workspace of `status` is in.
    pub fn column(&self, status: Status) -> Status {
        orcxide_core::statuses::column_of(status, &self.statuses)
    }

    /// What the column of `status` is called.
    pub fn name_of(&self, status: Status) -> String {
        let column = self.column(status);
        let definition = self.statuses.iter().find(|s| s.id == column);
        definition.map_or_default(status_name)
    }
}

/// The name of a status: a usual one that was not renamed is said in the language of the window.
pub fn status_name(status: &StatusDefinition) -> String {
    let usual = match (status.id, status.label.as_str()) {
        (Status::TODO, "Todo") => tr("Todo"),
        (Status::IN_PROGRESS, "In progress") => tr("In progress"),
        (Status::IN_REVIEW, "In review") => tr("In review"),
        (Status::DONE, "Done") => tr("Done"),
        _ => return status.label.clone(),
    };
    usual.to_owned()
}

/// Where the dashboard opens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DashboardMode {
    #[default]
    InWindow,
    Popout,
}

/// Agents that hand work to other agents, as `orcxide orchestration` has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OrchestrationConfig {
    /// How deep workers can start workers; at 1 only the coordinator can.
    pub max_depth: u32,
    /// A finished worker is closed two minutes after it reports, unless it is kept open.
    pub auto_release: bool,
    /// Coordinators may answer the permission prompts of their workers with `approve`.
    pub coordinator_approvals: bool,
}

/// The nesting depth when the file says none, or less than 1.
pub const WORKER_DEPTH: u32 = 4;

impl Default for OrchestrationConfig {
    fn default() -> Self {
        Self {
            max_depth: WORKER_DEPTH,
            auto_release: true,
            coordinator_approvals: false,
        }
    }
}

impl OrchestrationConfig {
    #[must_use]
    pub const fn depth(self) -> u32 {
        if self.max_depth == 0 {
            WORKER_DEPTH
        } else {
            self.max_depth
        }
    }
}

/// The bots beside the projects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)]
pub struct BotsConfig {
    pub enabled: bool,
    /// What is written to the chat of a bot while it works waits until it is done; else it reads it at its next step.
    pub queue_follow_ups: bool,
    /// Bots hand code work to other agents; off, they do it themselves. A bot may have its own answer.
    pub use_workers: bool,
    /// Bots list questions and work under Needs you and In progress; off, they are only in the chat.
    pub track_tasks: bool,
}

impl BotsConfig {
    pub const fn work_choices(&self) -> orcxide_core::WorkChoices {
        orcxide_core::WorkChoices {
            use_workers: self.use_workers,
            track_tasks: self.track_tasks,
        }
    }
}

impl Default for BotsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            queue_follow_ups: false,
            use_workers: true,
            track_tasks: true,
        }
    }
}

/// The usage of the agents' accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UsageConfig {
    /// Show Claude's usage limits in the status bar.
    pub claude: bool,
    /// Show Codex's usage limits in the status bar.
    pub codex: bool,
    /// Ask Anthropic, with the login of Claude Code, how much of its limits is used.
    pub claude_checks: bool,
    pub percentage: Percentage,
    /// How much of each provider the status bar says.
    pub mode: UsageMode,
    pub others: OtherUsage,
}

/// The other agents whose usage limits the status bar shows.
// Each provider is one switch of the status bar.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OtherUsage {
    pub gemini: bool,
    pub antigravity: bool,
    pub opencode_go: bool,
    pub kimi: bool,
    pub minimax: bool,
    pub grok: bool,
    pub cursor: bool,
    pub copilot: bool,
    pub zcode: bool,
    pub muse: bool,
    pub deepseek: bool,
    pub mistral_vibe: bool,
}

impl Default for OtherUsage {
    fn default() -> Self {
        Self {
            gemini: true,
            antigravity: true,
            opencode_go: true,
            kimi: true,
            minimax: true,
            grok: true,
            cursor: true,
            copilot: true,
            zcode: true,
            muse: true,
            deepseek: true,
            mistral_vibe: true,
        }
    }
}

impl Default for UsageConfig {
    fn default() -> Self {
        Self {
            claude: true,
            codex: true,
            claude_checks: true,
            percentage: Percentage::Used,
            mode: UsageMode::Compact,
            others: OtherUsage::default(),
        }
    }
}

/// How the usage of some providers is asked. Their keys and cookies are not here: they are in the keyring.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UsageAccounts {
    pub minimax_group_id: String,
    /// The models whose figures are shown, separated by commas; `general` when empty.
    pub minimax_models: String,
    /// Ask the service of mainland China in place of the one for abroad.
    pub minimax_mainland: bool,
    pub opencode_go_workspace: String,
    /// The saved key of the GLM Coding Plan is one of Zhipu (`BigModel`) in place of Z.AI.
    pub zcode_zhipu: bool,
    /// Use the Google sign-in of Gemini CLI to ask for its quota.
    pub gemini_cli_oauth: bool,
}

/// The floating terminal, which is off until it is turned on, as in Orca.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FloatingConfig {
    pub enabled: bool,
    /// Where its new terminals start; the home directory when empty.
    pub directory: String,
    pub trigger: FloatingTrigger,
}

/// Where the button that shows the floating terminal is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FloatingTrigger {
    #[default]
    FloatingButton,
    StatusBar,
}

/// The sources that the Tasks view lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)]
pub struct TasksConfig {
    pub github: bool,
    pub gitlab: bool,
    pub linear: bool,
    pub jira: bool,
}

impl Default for TasksConfig {
    fn default() -> Self {
        Self {
            github: true,
            gitlab: true,
            linear: true,
            jira: true,
        }
    }
}

/// Which key sends a message of the chat; with any but `Enter`, plain Enter adds a line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SendShortcut {
    #[default]
    Enter,
    ModEnter,
    ShiftEnter,
}

/// How wide the messages of the chat and its field get.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatWidth {
    #[default]
    Comfortable,
    Wide,
    Full,
}

/// Who suggests the next message of a chat whose agent cannot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionPredictor {
    #[default]
    Auto,
    Claude,
    Codex,
}

/// How long a chat sits idle before its agent is stopped, after Orca's choices.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum IdleStop {
    #[serde(rename = "15m")]
    Quarter,
    #[default]
    #[serde(rename = "30m")]
    Half,
    #[serde(rename = "1h")]
    Hour,
    #[serde(rename = "2h")]
    TwoHours,
    #[serde(rename = "4h")]
    FourHours,
    #[serde(rename = "8h")]
    EightHours,
    #[serde(rename = "1d")]
    Day,
    #[serde(rename = "never")]
    Never,
}

impl IdleStop {
    /// The wait; none for a chat that is never stopped.
    #[must_use]
    pub const fn after(self) -> Option<std::time::Duration> {
        let minutes: u64 = match self {
            Self::Quarter => 15,
            Self::Half => 30,
            Self::Hour => 60,
            Self::TwoHours => 120,
            Self::FourHours => 240,
            Self::EightHours => 480,
            Self::Day => 1440,
            Self::Never => return None,
        };
        Some(std::time::Duration::from_secs(minutes * 60))
    }
}

/// How long the prompt cache of Claude is kept by the provider.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CacheDuration {
    #[default]
    #[serde(rename = "5m")]
    FiveMinutes,
    #[serde(rename = "1h")]
    Hour,
}

impl CacheDuration {
    #[must_use]
    pub const fn seconds(self) -> u64 {
        match self {
            Self::FiveMinutes => 300,
            Self::Hour => 3600,
        }
    }
}

/// What Escape in the message box does while the agent works, as Orca's `nativeChatEscapeToStop`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EscapeStop {
    /// A second press stops, so that a stray one does not end a long turn.
    #[default]
    Confirm,
    Stop,
    Ignore,
}

/// The sizes of the text of the chat.
pub const CHAT_TEXT_SIZES: (f32, f32) = (12.0, 28.0);

/// The chat view and what goes with the chats of agents.
// Each is a switch of its own in the settings.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChatConfig {
    pub send_shortcut: SendShortcut,
    pub escape_to_stop: EscapeStop,
    /// Hold what is written while the agent works until its turn ends.
    pub queue_follow_ups: bool,
    /// Have the agent go on when the usage limit that ended its turn resets.
    pub resume_after_limit: bool,
    /// Ask an agent that was working when its program was lost to carry on, once it is brought back.
    pub resume_interrupted: bool,
    /// Empty for the font of the interface.
    pub font_family: String,
    pub text_size: f32,
    pub width: ChatWidth,
    /// The text of code blocks, commands and what tools print.
    pub code_size: f32,
    /// Of a line of a message, as a multiple of the text size.
    pub line_height: f32,
    /// How bright the text stands against the chat, from 50 to 150.
    pub contrast: u16,
    /// The font, the text size and the colors of the terminal in place of those of the chat.
    pub match_terminal: bool,
    /// List changed files and line counts below each reply.
    pub file_changes: bool,
    /// Show the machine, the folder and the branch under the message box.
    pub show_folder_and_branch: bool,
    /// Mark where new messages start when the reader returns.
    pub mark_new_messages: bool,
    /// A number like `#123` in a message is a link to that issue or pull request of the project on GitHub.
    pub link_issue_numbers: bool,
    /// A web link under the pointer shows what the page says about itself, which the site can see being asked.
    pub link_previews: bool,
    /// The pull requests that a turn opened are listed under its reply.
    pub opened_pull_requests: bool,
    /// Misspellings are underlined in the box of a chat.
    pub composer_spellcheck: bool,
    /// A chat has its button "Open a copy in terminal"; the menu of its tab offers it either way.
    pub continue_in_terminal_button: bool,
    /// A reader who has gone up is brought to the end by what they send.
    pub scroll_to_latest_on_send: bool,
    /// Stop the agent of a chat that sits idle, until the next message.
    pub idle_stop: IdleStop,
    /// Name chats after their first message, and then as their agent or the recipe of "Chat name" says.
    pub auto_name: bool,
    /// Ask Antigravity for the titles of its chats, which takes from the quota of the Google account.
    pub antigravity_chat_naming: bool,
    /// Suggest the next message of a chat after each turn.
    pub prompt_suggestions: bool,
    /// Also for agents other than Claude Code and Codex.
    pub prompt_suggestions_fallback: bool,
    pub suggestion_predictor: SuggestionPredictor,
    /// Show the results of the checks of pull requests the agent opened or pushed to.
    pub ci_results: bool,
    /// Let agents include charts, diagrams and mockups in new chats.
    pub inline_visuals: bool,
    /// Chats get every variable that the login shell exports; otherwise those of `shell_variables`, with the search
    /// path, the locale and the ssh agent.
    pub share_shell_variables: bool,
    pub shell_variables: Vec<String>,
    /// Agents of chats prepare summaries of their context while they work, which counts toward usage.
    pub background_compaction: bool,
    /// Compact a long idle chat of Claude Code before its prompt cache expires.
    pub idle_compaction: bool,
    /// Give Claude Code its tool that publishes to claude.ai, in structured chats.
    pub claude_artifacts: bool,
    /// Delete the chats of Claude Code and Codex that ran in a workspace with it.
    pub delete_with_workspace: bool,
    /// Count down how long the prompt cache of an idle Claude is kept.
    pub cache_timer: bool,
    pub cache_duration: CacheDuration,
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            send_shortcut: SendShortcut::default(),
            escape_to_stop: EscapeStop::default(),
            queue_follow_ups: true,
            resume_after_limit: true,
            resume_interrupted: true,
            font_family: String::new(),
            text_size: 13.0,
            width: ChatWidth::default(),
            code_size: 12.0,
            line_height: 1.5,
            contrast: 100,
            match_terminal: false,
            file_changes: true,
            show_folder_and_branch: false,
            mark_new_messages: true,
            link_issue_numbers: true,
            link_previews: true,
            opened_pull_requests: true,
            composer_spellcheck: true,
            continue_in_terminal_button: true,
            scroll_to_latest_on_send: true,
            idle_stop: IdleStop::default(),
            auto_name: true,
            antigravity_chat_naming: false,
            ci_results: true,
            inline_visuals: true,
            prompt_suggestions: true,
            prompt_suggestions_fallback: false,
            suggestion_predictor: SuggestionPredictor::Auto,
            share_shell_variables: true,
            shell_variables: Vec::new(),
            background_compaction: false,
            idle_compaction: true,
            claude_artifacts: false,
            delete_with_workspace: false,
            cache_timer: false,
            cache_duration: CacheDuration::default(),
        }
    }
}

/// How the files of a workspace are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FilesConfig {
    /// List what is in linked directories, in the explorer and when a file is looked for.
    pub follow_symlinks: bool,
    /// The explorer lists what git ignores.
    pub show_ignored: bool,
}

impl Default for FilesConfig {
    fn default() -> Self {
        Self {
            follow_symlinks: false,
            show_ignored: true,
        }
    }
}

/// What is asked before it is done. A pinned tab has its own key, under `tabs`.
// Each is a switch of its own in the settings.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConfirmationsConfig {
    /// Before a terminal that runs an agent or a command is closed.
    pub running: bool,
    pub workspaces: bool,
    pub threads: bool,
    pub automations: bool,
    pub chats: bool,
    pub artifacts: bool,
    pub bot_agent_switch: bool,
    /// Before a reset of Codex's limits is used.
    pub codex_reset: bool,
}

impl Default for ConfirmationsConfig {
    fn default() -> Self {
        Self {
            running: true,
            workspaces: true,
            threads: true,
            automations: true,
            chats: true,
            artifacts: true,
            bot_agent_switch: true,
            codex_reset: true,
        }
    }
}

/// What is done with the tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TabsConfig {
    /// Ask before a pinned tab is closed.
    pub confirm_close_pinned: bool,
    /// A file that is only looked at has a tab which the next such file takes over.
    pub preview_tabs: bool,
    /// The order in which Ctrl+Tab goes through the tabs.
    pub ctrl_tab_order: TabOrder,
}

/// The order of Ctrl+Tab, as the two of Orca.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TabOrder {
    /// The tab used before first.
    #[default]
    Mru,
    /// As the tabs stand in their strip.
    Sequential,
}

impl Default for TabsConfig {
    fn default() -> Self {
        Self {
            confirm_close_pinned: true,
            preview_tabs: true,
            ctrl_tab_order: TabOrder::default(),
        }
    }
}

/// What is opened when a device is asked for without one being named, as the three of Orca.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EmulatorOpening {
    /// The device that was used last.
    #[default]
    LastUsed,
    Ask,
    /// [`MobileEmulatorConfig::default_device`].
    Specific,
}

/// The renderer of the virtual devices that orcxide starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AndroidGraphics {
    #[default]
    Auto,
    /// The graphics mode of the virtual device itself.
    Avd,
    Host,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MobileEmulatorConfig {
    /// Offer a tab with a device, and let agents use the `emulator` commands.
    pub enabled: bool,
    pub opening: EmulatorOpening,
    /// The name of a virtual device, or the serial of a connected one.
    pub default_device: String,
    /// The folder of the Android SDK; looked for in the usual places when empty.
    pub android_sdk_path: String,
    pub android_graphics: AndroidGraphics,
}

impl Default for MobileEmulatorConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            opening: EmulatorOpening::default(),
            default_device: String::new(),
            android_sdk_path: String::new(),
            android_graphics: AndroidGraphics::default(),
        }
    }
}

/// Whose transcripts are read for "Stats & Usage"; nobody's until it is turned on there, as in Orca.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[expect(clippy::struct_excessive_bools, reason = "a switch for each provider")]
pub struct UsageHistoryConfig {
    pub claude: bool,
    pub codex: bool,
    pub opencode: bool,
    pub muse: bool,
    /// How far back the page looked last, and at which directories.
    pub range: orcxide_core::usage_history::Range,
    pub scope: orcxide_core::usage_history::Scope,
}

/// How much of each provider the status bar says of its usage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UsageMode {
    /// The number of one window.
    #[default]
    Compact,
    /// A bar and the number of every window.
    Detailed,
}

/// Whether a usage is told by what is used of it or by what is left.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Percentage {
    #[default]
    Used,
    Remaining,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LinkPlacement {
    /// In a group of its own, beside what the link was in.
    #[default]
    Split,
    /// As a tab of the group that the link was in.
    Tab,
}

/// The browser that `orcxide browser` drives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
// Each is a switch of its own in the settings.
#[allow(clippy::struct_excessive_bools)]
pub struct BrowserConfig {
    /// A Chromium; the one that is installed, without this.
    pub program: Option<String>,
    /// Give the Chromium a window of its own on the desktop. Without it the pages are only in the window of orcxide,
    /// as the browser of Orca is part of its app.
    pub window: bool,
    /// The name of the profile that is used; `default` without this.
    pub profile: Option<String>,
    /// "Agent browser use": `orcxide browser` works; on without this, as in Orca.
    pub agent_use: Option<bool>,
    /// Open the web links of terminals in the built-in browser.
    pub open_links_in_app: bool,
    /// Give each worktree its own localhost addresses.
    pub localhost_worktree_labels: bool,
    /// It was asked once which browser the links of terminals open in, or chosen in the settings.
    pub open_links_prompted: bool,
    /// Shift with Ctrl+click opens a link in the other of the two browsers, not always in that of the system.
    pub open_links_modifier_inverts: bool,
    /// A link that opens in the view of the browser does so without turning to it.
    pub open_links_in_background: bool,
    /// Where the browser first comes to stand when a link opens in it.
    pub open_links_in_app_placement: LinkPlacement,
    /// What a new tab of the browser view opens; an empty page without this.
    pub home_page: String,
    /// Where the address bar searches.
    pub search_engine: SearchEngine,
    /// The private session link of Kagi, which signs its searches in: a secret.
    pub kagi_session_link: String,
    /// The zoom in percent of the sites that have none of their own; 0 for 100.
    #[serde(deserialize_with = "whole")]
    pub default_zoom: u16,
    /// Whether the pages of an SSH workspace go through its host or through this computer.
    pub ssh_workspaces: SshEgress,
    /// The SSH hosts whose workspaces browse from this computer all the same.
    pub ssh_workspaces_from_this_device: Vec<String>,
    /// The SSH hosts whose refusal to forward was passed over ("Try anyway").
    pub ssh_workspaces_unchecked: Vec<String>,
    /// "Suggest importing logins on sign-in pages"; on without this, as in Orca.
    pub suggest_sign_in_import: Option<bool>,
    /// "Offer to save passwords"; on without this, as in Orca.
    pub passwords_offer_to_save: Option<bool>,
    /// "Turn browser extensions on or off"; on without this, as in Orca.
    pub extensions: Option<bool>,
    /// "Memory Saver"; on without this, as in Orca.
    pub memory_saver: Option<bool>,
    /// After how many hours out of view a tab is unloaded; 0 for the 4 of Orca.
    #[serde(deserialize_with = "whole")]
    pub memory_saver_hours: u16,
}

/// Through what the browser of an SSH workspace reaches the network.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SshEgress {
    #[default]
    Host,
    Device,
}

impl SshEgress {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Device => "device",
        }
    }
}

impl BrowserConfig {
    /// Whether the pages of the workspaces of `host` go through it.
    pub fn through_host(&self, host: &str) -> bool {
        self.ssh_workspaces == SshEgress::Host
            && !self
                .ssh_workspaces_from_this_device
                .iter()
                .any(|h| h == host)
    }
}

/// A number that was typed, to the nearest whole one.
fn whole<'de, D: serde::Deserializer<'de>>(from: D) -> Result<u16, D::Error> {
    let number = f64::deserialize(from)?
        .round()
        .clamp(0., f64::from(u16::MAX));
    // Not negative and in range, after the clamp.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(number as u16)
}

/// Whether `orcxide computer` may see and use the desktop.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ComputerConfig {
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShortcutPriority {
    #[default]
    OrcxideFirst,
    TerminalFirst,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    Dark,
    Light,
    /// As the desktop says.
    #[default]
    System,
}

/// What orcxide and the programs it starts use to reach the network.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetworkConfig {
    /// Such as `http://proxy.example:3128`.
    pub proxy: Option<String>,
    /// Hosts that are reached without it.
    pub no_proxy: Vec<String>,
}

/// The name of this computer: the one that was chosen for it, else the one it has.
#[must_use]
pub fn computer_name(chosen: &str) -> String {
    let chosen = chosen.trim();
    if !chosen.is_empty() {
        return chosen.to_owned();
    }
    let said = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let said = said.trim();
    let name = if said.is_empty() { "unknown" } else { said };
    name.to_owned()
}

/// Why a text is no address of a proxy, in the words of Orca.
///
/// Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917b: `src/shared/network/network-proxy.ts`.
/// Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.
///
/// # Errors
///
/// What is wrong with `typed`; what is written for it otherwise, which is nothing for a blank one.
pub fn proxy_url(typed: &str) -> Result<String, &'static str> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Ok(String::new());
    }
    if typed.len() > 2048 {
        return Err("Proxy URL is too long.");
    }
    let invalid = "Enter a valid proxy URL.";
    let (scheme, rest) = typed.split_once(':').ok_or(invalid)?;
    let scheme = scheme.to_ascii_lowercase();
    if !scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    {
        return Err(invalid);
    }
    if !["http", "https", "socks", "socks4", "socks5"].contains(&scheme.as_str()) {
        return Err("Use an http, https, socks, socks4, or socks5 proxy URL.");
    }
    let rest = rest.trim_start_matches('/');
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    let (name, port) = match host.rsplit_once(':') {
        Some((name, port)) if !port.ends_with(']') => (name, Some(port)),
        _ => (host, None),
    };
    if name.is_empty() {
        return Err("Proxy URL must include a host.");
    }
    if name.contains(char::is_whitespace) || port.is_some_and(|port| port.parse::<u16>().is_err()) {
        return Err(invalid);
    }
    Ok(format!("{scheme}://{authority}"))
}

/// The hosts of a text that separates them with commas, semicolons or new lines.
#[must_use]
pub fn proxy_bypass(typed: &str) -> Vec<String> {
    typed
        .split([',', ';', '\n'])
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .map(str::to_owned)
        .collect()
}

impl NetworkConfig {
    /// The variables that are to be set and are not so already, given what `current` says.
    pub fn missing(
        &self,
        current: impl Fn(&str) -> Option<std::ffi::OsString>,
    ) -> Vec<(&'static str, String)> {
        let Some(proxy) = &self.proxy else {
            return Vec::new();
        };
        let hosts = self.no_proxy.join(",");
        // Programs differ in which case they read.
        let mut wanted: Vec<(&str, &str)> =
            ["http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY"]
                .map(|name| (name, proxy.as_str()))
                .into();
        if !hosts.is_empty() {
            wanted.extend([("no_proxy", hosts.as_str()), ("NO_PROXY", hosts.as_str())]);
        }
        wanted
            .into_iter()
            .filter(|(name, value)| current(name).is_none_or(|now| now != *value))
            .map(|(name, value)| (name, value.to_owned()))
            .collect()
    }
}

/// The AI actions of source control: whether they are offered, and the recipe of each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SourceAiConfig {
    /// Show the buttons that run an agent from source control.
    pub enabled: bool,
    /// The command line a text recipe with the custom command runs.
    pub custom_command: String,
    /// By action, as `fix_checks`.
    pub actions: BTreeMap<String, Recipe>,
    /// What differs for one repository, by the path of its primary checkout.
    pub repositories: BTreeMap<PathBuf, RepositoryAiConfig>,
}

impl Default for SourceAiConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            custom_command: String::new(),
            actions: BTreeMap::new(),
            repositories: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RepositoryAiConfig {
    pub enabled: Option<bool>,
    /// The "Custom command" of the repository; the general one when none.
    pub custom_command: Option<String>,
    pub hosted_review: ReviewOverrides,
    pub actions: BTreeMap<String, Recipe>,
}

/// What a repository has of its own for a pull request that is created; what it has none of is as in all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReviewOverrides {
    pub draft: Option<bool>,
    pub use_template: Option<bool>,
    pub generate_on_open: Option<bool>,
    pub open_after_create: Option<bool>,
}

impl SourceAiConfig {
    fn own(&self, repository: Option<&std::path::Path>) -> Option<&RepositoryAiConfig> {
        self.repositories.get(repository?)
    }

    #[must_use]
    pub fn enabled_in(&self, repository: Option<&std::path::Path>) -> bool {
        self.own(repository)
            .and_then(|own| own.enabled)
            .unwrap_or(self.enabled)
    }

    /// The "Custom command" of `repository`.
    #[must_use]
    pub fn command_in(&self, repository: Option<&std::path::Path>) -> &str {
        self.own(repository)
            .and_then(|own| own.custom_command.as_deref())
            .unwrap_or(&self.custom_command)
    }

    /// `general`, with what `repository` has of its own.
    #[must_use]
    pub fn review_defaults(
        &self,
        general: &SourceControlConfig,
        repository: Option<&std::path::Path>,
    ) -> SourceControlConfig {
        let mut defaults = general.clone();
        if let Some(own) = self.own(repository).map(|own| own.hosted_review) {
            defaults.draft = own.draft.unwrap_or(defaults.draft);
            defaults.use_template = own.use_template.unwrap_or(defaults.use_template);
            defaults.generate_on_open = own.generate_on_open.unwrap_or(defaults.generate_on_open);
            defaults.open_after_create =
                own.open_after_create.unwrap_or(defaults.open_after_create);
        }
        defaults
    }

    /// What an action does in `repository`.
    #[must_use]
    pub fn recipe(&self, action: ActionId, repository: Option<&std::path::Path>) -> Recipe {
        let own = self
            .own(repository)
            .and_then(|own| own.actions.get(action.key()));
        let general = self.actions.get(action.key());
        general
            .map_or_else(Recipe::default, Clone::clone)
            .under(own)
    }
}

/// How commit messages and pull requests are drafted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DraftsConfig {
    /// A program that reads a request and writes the draft; Claude Code or Codex when empty.
    pub command: Vec<String>,
    /// What is added at the end of each draft, such as a line that says an agent wrote it. Nothing by default.
    pub attribution: String,
    pub recipes: Recipes,
    /// What differs for one repository, by the path of its primary checkout.
    pub repositories: BTreeMap<PathBuf, Recipes>,
    /// Name a workspace that was made without a name, and its branch, after its first request.
    pub auto_rename_branch: bool,
}

impl Default for DraftsConfig {
    fn default() -> Self {
        Self {
            command: Vec::new(),
            attribution: String::new(),
            recipes: Recipes::default(),
            repositories: BTreeMap::new(),
            auto_rename_branch: true,
        }
    }
}

/// What is asked for, before the change itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Recipes {
    pub commit: Option<String>,
    pub pull_request: Option<String>,
    /// The request for a name of a branch; `{basePrompt}`, `{firstPrompt}` and `{assistantMessage}` are filled in.
    pub branch_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UpdatesConfig {
    /// Look for a newer version on start and once a day. Nothing is downloaded either way.
    pub check_automatically: bool,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            check_automatically: true,
        }
    }
}

/// The kinds of notifications that are wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotificationKinds {
    /// Of an agent that finished its turn, or failed.
    pub agent_task_complete: bool,
    /// Of an agent that asks for permission or has a question.
    pub agent_needs_input: bool,
    /// Of a terminal that nobody looks at and that rings its bell.
    pub terminal_bell: bool,
}

impl Default for NotificationKinds {
    fn default() -> Self {
        Self {
            agent_task_complete: true,
            agent_needs_input: true,
            terminal_bell: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UnreadBadge {
    Off,
    /// The number of workspaces with unread activity.
    Count,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sources {
    /// Tell also of the workspaces that the filters of the list hide.
    pub hidden_workspaces: bool,
    /// The SSH hosts that nothing is told of.
    pub muted_hosts: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Warnings {
    pub disk_almost_full: bool,
    pub hidden_browser_tabs: bool,
    pub large_chat_history: bool,
}

impl Default for Warnings {
    fn default() -> Self {
        Self {
            disk_almost_full: true,
            hidden_browser_tabs: true,
            large_chat_history: true,
        }
    }
}

/// When the computer is kept from sleeping, as the three modes of Orca.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum KeepAwake {
    #[default]
    Off,
    /// While an agent works; Orca calls this "Agent".
    Auto,
    On,
}

impl<'de> Deserialize<'de> for KeepAwake {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        /// It was a switch before there were modes.
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Switch(bool),
            Mode(String),
        }
        match Written::deserialize(from)? {
            Written::Switch(true) => Ok(Self::Auto),
            Written::Switch(false) => Ok(Self::Off),
            Written::Mode(mode) => match mode.as_str() {
                "off" => Ok(Self::Off),
                "auto" => Ok(Self::Auto),
                "on" => Ok(Self::On),
                other => Err(serde::de::Error::unknown_variant(
                    other,
                    &["off", "auto", "on"],
                )),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotificationsConfig {
    /// Say on the desktop that an agent asks or is done.
    pub enabled: bool,
    /// Which events are told.
    pub kinds: NotificationKinds,
    /// Say nothing of what is already shown.
    pub suppress_when_focused: bool,
    /// Which sound goes with it: one of [`crate::sounds::CHOICES`].
    pub sound_id: String,
    /// A sound file of one's own, for `custom`.
    pub sound: Option<PathBuf>,
    /// Of the sounds that orcxide plays, in percent.
    pub sound_volume: u8,
    /// Whether the launcher shows how many workspaces have unread activity.
    pub unread_badge: UnreadBadge,
    /// When the computer is kept from sleeping.
    pub keep_awake: KeepAwake,
    /// The screen stays on too while the computer is kept awake.
    pub keep_screen_on: bool,
    /// Which workspaces and machines can notify.
    pub sources: Sources,
    /// Which warnings of the machine are shown in the window.
    pub warnings: Warnings,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            kinds: NotificationKinds::default(),
            suppress_when_focused: true,
            sound_id: String::new(),
            sound: None,
            sound_volume: 100,
            unread_badge: UnreadBadge::Off,
            keep_awake: KeepAwake::Off,
            keep_screen_on: false,
            sources: Sources::default(),
            warnings: Warnings::default(),
        }
    }
}

/// Where a new agent opens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Surface {
    #[default]
    Terminal,
    /// The chat view, for the agents that have one.
    Chat,
}

impl AgentsConfig {
    /// The agents that are given no hooks: those that are disabled, and those whose hooks alone are off.
    pub fn without_hooks(&self) -> Vec<String> {
        [&self.disabled[..], &self.status_hooks_off[..]].concat()
    }

    /// Whether the agent of this key (its id, with an account after a `:`) is offered and may be started.
    pub fn enabled(&self, key: &str) -> bool {
        let id = key.split(':').next().unwrap_or(key);
        !self.disabled.iter().any(|disabled| disabled == id)
    }
}

/// What is said of an agent that was turned off and is asked for.
pub fn disabled_agent(key: &str) -> String {
    let id = key.split(':').next().unwrap_or(key);
    trf("Agent {} is disabled. Choose an enabled agent.", &[id])
}

/// Where the conversations are: the usual places, and the directory of each account, with its name.
pub fn history_places(usual: Option<Roots>, accounts: &[Account]) -> Vec<(Option<String>, Roots)> {
    let usual = usual.map(|roots| (None, roots));
    let accounts = accounts.iter().map(|account| {
        let roots = crate::account_kinds::roots(&account.agent, &account.directory);
        (Some(account.name.clone()), roots)
    });
    usual.into_iter().chain(accounts).collect()
}

/// How the agents are started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
// Switches of the file, each of its own.
#[allow(clippy::struct_excessive_bools)]
pub struct AgentsConfig {
    /// What agents may do without asking, unless said otherwise for one.
    pub permissions: Permissions,
    /// The agent chosen for a new workspace, by its id; `blank` for none. None is chosen without this.
    pub default: String,
    pub default_surface: Surface,
    /// Stop an agent that was done and not looked at for a while, to continue it when asked. Unset, a delay
    /// written above 0 turns it on, as the file said it before there was this switch.
    pub hibernate: Option<bool>,
    /// How long that while is: from 1 to 1440 minutes, and 30 otherwise.
    pub hibernate_after_minutes: Option<u32>,
    /// Agents that are not offered and cannot be started, by their ids.
    pub disabled: Vec<String>,
    /// What differs for one agent, by its id.
    pub settings: BTreeMap<String, AgentSettings>,
    /// Accounts kept apart, each in a configuration directory of its own.
    pub accounts: Vec<Account>,
    /// By agent: the name of the account new sessions use; the usual sign-in without one.
    pub selected: BTreeMap<String, String>,
    /// Select the next account of Claude Code or Codex when the selected one has reached a limit. Off by default.
    pub auto_switch: bool,
    /// The agents whose accounts are not switched automatically while the others' are.
    pub auto_switch_off: Vec<String>,
    /// What a change of the account of Claude Code does with those that run in terminals: `restart` them all, `keep`
    /// them, or otherwise restart the idle ones and ask about the rest.
    pub claude_running_sessions: String,
    /// The accounts that automatic switching passes over, each as `agent:name`.
    pub paused_accounts: Vec<String>,
    /// Commands of the user, offered with the agents.
    pub custom: Vec<CustomAgent>,
    /// Agents of the user that speak the Agent Client Protocol, which have a chat.
    pub acp: Vec<CustomAcpAgent>,
    /// MCP servers that are handed to the agents when they are started.
    pub mcp_servers: Vec<McpServer>,
    /// Where what is kept for them lies, beside the file of the user.
    #[serde(skip)]
    pub mcp_home: Option<PathBuf>,
    /// Whether the servers of plugins are given too: not where the administrator fixes the list.
    #[serde(skip)]
    pub plugin_servers: bool,
    /// Put hooks into the own settings of the installed agents, so that they say what they do; taken out again
    /// when false.
    pub status_hooks: bool,
    /// The agents whose hooks are off while `status_hooks` is on.
    pub status_hooks_off: Vec<String>,
    /// Tell Claude Code that the workspaces of the projects are trusted before it starts there; a project can say
    /// otherwise.
    pub trust_folders: bool,
    /// Start Codex with a server of its own, so that what it says is told to the terminal it runs in.
    pub codex_own_server: bool,
    /// The Codex accounts that orcxide made share the sessions of `~/.codex`.
    pub codex_share_history: bool,
    /// Say when a Codex in a terminal shares the server of another.
    pub codex_shared_server_warning: bool,
    /// Name the tab of an agent after what it was first asked.
    pub name_tabs: bool,
    /// What to do when an agent's command line tool has a newer release: `off`, `remind` or `auto`. Without a
    /// choice, reminders for the first day and auto-update after it.
    pub cli_updates: String,
}

impl AgentsConfig {
    /// Where a new agent of this key (its id, with an account after a `:`) opens.
    pub fn surface_of(&self, key: &str) -> Surface {
        let id = key.split(':').next().unwrap_or(key);
        let own = self.settings.get(id).and_then(|own| own.surface);
        own.unwrap_or(self.default_surface)
    }

    pub fn hibernates(&self) -> bool {
        self.hibernate.unwrap_or_else(|| {
            self.hibernate_after_minutes
                .is_some_and(|minutes| minutes > 0)
        })
    }

    pub fn idle_minutes(&self) -> u32 {
        let given = self.hibernate_after_minutes;
        given
            .filter(|minutes| (1..=1440).contains(minutes))
            .unwrap_or(30)
    }
}

impl Default for AgentsConfig {
    fn default() -> Self {
        Self {
            permissions: Permissions::default(),
            default: String::new(),
            default_surface: Surface::Terminal,
            hibernate: None,
            hibernate_after_minutes: None,
            disabled: Vec::new(),
            settings: BTreeMap::new(),
            accounts: Vec::new(),
            selected: BTreeMap::new(),
            auto_switch: false,
            auto_switch_off: Vec::new(),
            claude_running_sessions: String::new(),
            paused_accounts: Vec::new(),
            custom: Vec::new(),
            acp: Vec::new(),
            mcp_servers: Vec::new(),
            mcp_home: None,
            plugin_servers: false,
            status_hooks: true,
            status_hooks_off: Vec::new(),
            trust_folders: true,
            codex_own_server: true,
            codex_share_history: true,
            codex_shared_server_warning: true,
            name_tabs: false,
            cli_updates: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentSettings {
    pub permissions: Option<Permissions>,
    /// Takes the place of the program that starts it, with words of its own.
    pub command: Option<String>,
    /// The model a new session is started with; the agent's own choice without one.
    pub model: Option<String>,
    /// How much effort that model is started with.
    pub effort: Option<String>,
    /// Added to the arguments.
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Where it opens, when that differs from `default_surface`.
    pub surface: Option<Surface>,
}

/// Another account of an agent, which keeps its sign-in in the directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    /// `claude`, `codex`, `opencode`, `devin` or `muse`.
    pub agent: String,
    pub name: String,
    pub directory: PathBuf,
}

impl Account {
    /// The variable that makes Claude Code or Codex use the directory, which is also what they share their history by.
    pub fn variable(agent: &str) -> Option<&'static str> {
        match agent {
            "claude" => Some("CLAUDE_CONFIG_DIR"),
            "codex" => Some("CODEX_HOME"),
            _ => None,
        }
    }
}

/// The ids of the modes of an agent of the protocol, by the permissions that each holds it to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default, rename_all = "kebab-case")]
pub struct PermissionModes {
    pub ask: String,
    pub accept_edits: Option<String>,
    pub auto: Option<String>,
    pub full_access: Option<String>,
}

impl PermissionModes {
    /// The mode for `permissions`; none where the agent has no mode for them.
    pub fn of(&self, permissions: orcxide_core::Permissions) -> Option<&str> {
        use orcxide_core::Permissions;
        match permissions {
            Permissions::Own => None,
            Permissions::Ask => Some(self.ask.as_str()),
            Permissions::AcceptEdits => self.accept_edits.as_deref(),
            Permissions::Auto => self.auto.as_deref(),
            Permissions::FullAccess => self.full_access.as_deref(),
        }
        .filter(|id| !id.is_empty())
    }
}

/// A program of the user that speaks the Agent Client Protocol on its input and output.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CustomAcpAgent {
    /// Made from the name when empty.
    pub id: String,
    pub name: String,
    pub command: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// What is added to the command in full access.
    pub full_access_args: Vec<String>,
    /// What signs it in, for when it says that it is not.
    pub login: String,
    /// Where in the official ACP registry it came from.
    pub registry: Option<RegistryOrigin>,
    /// Its picture: an `https` address or an SVG data URL.
    pub icon: Option<String>,
    /// The ids of its modes that hold it to the permissions; with them it is the agent that asks, not orcxide.
    pub permission_modes: Option<PermissionModes>,
}

/// The entry of the official ACP registry that an agent was installed from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryOrigin {
    pub id: String,
    pub version: String,
    /// `binary`, `npx` or `uvx`.
    pub distribution: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomAgent {
    /// What names it; one is made from the name when none is written.
    #[serde(default)]
    pub id: String,
    pub name: String,
    /// The program and its arguments.
    pub command: Vec<String>,
    /// Variables it is started with. A `~/` at the start of a value is the home folder.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub prompt: PromptDelivery,
    /// The flag before the prompt, `-p` unless written.
    pub prompt_flag: Option<String>,
    /// The program that says whether it is installed, in place of the command.
    pub detect: Option<String>,
    /// The name its process goes by, when it is typed into a shell.
    pub process: Option<String>,
    #[serde(default)]
    pub status: StatusPreset,
    /// Its picture: an `https` address or an SVG data URL.
    pub icon: Option<String>,
}

/// When worktrees are removed without being asked. As in Orca, only that of the finished workspaces of bots is on
/// before it is chosen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)]
pub struct CleanupConfig {
    /// The rule of the inactive workspaces: those left alone for `idle_days`.
    pub enabled: bool,
    pub idle_days: u32,
    /// Those whose commits reached the base by a squash or a rebase.
    pub merged: bool,
    /// Those with no commit ahead of the base, left alone for `unchanged_days`.
    pub unchanged: bool,
    pub unchanged_days: u32,
    /// Those a bot had made for a worker that is released.
    pub bot_workspaces: bool,
    /// Those made for a worker of the orchestration that is released.
    pub orchestration_workers: bool,
    /// Those made for a run of an automation that is over.
    pub automation_runs: bool,
    /// Also remove a worktree that holds files git ignores, which are deleted with it. On unless turned off.
    pub delete_ignored: bool,
    /// What differs for one repository, by the path of its primary checkout.
    pub repositories: BTreeMap<PathBuf, RepositoryCleanup>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RepositoryCleanup {
    pub enabled: Option<bool>,
    pub idle_days: Option<u32>,
    pub delete_ignored: Option<bool>,
    pub merged: Option<bool>,
    pub unchanged: Option<bool>,
    pub unchanged_days: Option<u32>,
    pub bot_workspaces: Option<bool>,
    pub orchestration_workers: Option<bool>,
    pub automation_runs: Option<bool>,
}

impl Default for CleanupConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            idle_days: 30,
            delete_ignored: true,
            merged: false,
            unchanged: false,
            unchanged_days: 1,
            bot_workspaces: true,
            orchestration_workers: false,
            automation_runs: false,
            repositories: BTreeMap::new(),
        }
    }
}

impl CleanupConfig {
    /// No rule at all: for where the settings could not be read, and for a window that has none of its own.
    #[must_use]
    pub fn off() -> Self {
        Self {
            bot_workspaces: false,
            ..Self::default()
        }
    }

    /// Every rule that applies to the workspaces of a repository.
    #[must_use]
    pub fn rules(&self, repository: &Path) -> Rules {
        let own = self
            .repositories
            .get(repository)
            .copied()
            .unwrap_or_default();
        let unchanged_days = own.unchanged_days.unwrap_or(self.unchanged_days);
        let (inactive, idle_days) = self.of(repository);
        Rules {
            bot_workspaces: own.bot_workspaces.unwrap_or(self.bot_workspaces),
            merged: own.merged.unwrap_or(self.merged),
            orchestration_workers: own
                .orchestration_workers
                .unwrap_or(self.orchestration_workers),
            automation_runs: own.automation_runs.unwrap_or(self.automation_runs),
            unchanged: own
                .unchanged
                .unwrap_or(self.unchanged)
                .then_some(unchanged_days),
            inactive: inactive.then_some(idle_days),
            delete_ignored: self.deletes_ignored(repository),
        }
    }

    /// Whether the rules of a repository are on, and after how many idle days they match.
    #[must_use]
    pub fn of(&self, repository: &Path) -> (bool, u32) {
        let own = self
            .repositories
            .get(repository)
            .copied()
            .unwrap_or_default();
        (
            own.enabled.unwrap_or(self.enabled),
            own.idle_days.unwrap_or(self.idle_days),
        )
    }

    /// Whether the rules may remove a worktree of a repository that holds ignored files.
    #[must_use]
    pub fn deletes_ignored(&self, repository: &Path) -> bool {
        self.repositories
            .get(repository)
            .and_then(|own| own.delete_ignored)
            .unwrap_or(self.delete_ignored)
    }
}

/// What a click on a link does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LinkClick {
    /// Show what can be done with it.
    Actions,
    Open,
    /// Nothing of its own: a plain click wants Ctrl, a middle click does what it does elsewhere.
    #[serde(rename = "none")]
    Usual,
}

impl LinkClick {
    /// As the file says it.
    pub const fn said(self) -> &'static str {
        match self {
            Self::Actions => "actions",
            Self::Open => "open",
            Self::Usual => "none",
        }
    }
}

/// When what is typed into a terminal on a host is shown before the host echoes it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PredictiveEcho {
    #[default]
    Off,
    Auto,
    Always,
}

/// How what the host has not yet echoed is told apart.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PredictiveEchoStyle {
    #[default]
    Underline,
    Dim,
    None,
}

/// What stands before the id of an imported theme where one is chosen.
const CUSTOM: &str = "custom:";

/// Whether an imported theme is made for a dark or a light window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

/// A theme of the terminal that was imported.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CustomTheme {
    pub id: String,
    pub name: String,
    pub mode: ThemeMode,
    /// By the names of the settings, as `#rrggbb`.
    pub colors: BTreeMap<String, String>,
    /// What its file has that is not shown.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unsupported: Vec<String>,
}

impl CustomTheme {
    /// What chooses the theme with this id.
    #[must_use]
    pub fn selection_of(id: &str) -> String {
        format!("{CUSTOM}{id}")
    }

    #[must_use]
    pub fn selection(&self) -> String {
        Self::selection_of(&self.id)
    }
}

/// The cursor and the history of the terminal. The names and the defaults are those of Orca.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
// The switches of the file are each on or off by themselves.
#[allow(clippy::struct_excessive_bools)]
pub struct TerminalConfig {
    pub predictive_echo: PredictiveEcho,
    pub predictive_echo_style: PredictiveEchoStyle,
    pub cursor_style: CursorStyle,
    pub cursor_blink: bool,
    /// From 0, unseen, to 1.
    pub cursor_opacity: f32,
    /// Between [`SCROLLBACK_ROWS`]; a number outside of it counts as the nearer end.
    pub scrollback_rows: u32,
    /// A theme of the dark mode, built in or imported; that of Orca for a name that is none.
    pub theme_dark: String,
    pub theme_light: String,
    /// The light mode has the dark theme and its colors too.
    pub match_dark_theme: bool,
    /// Colors in place of those of the dark theme, by their names, as `#rrggbb`.
    pub colors: BTreeMap<String, String>,
    /// As `colors`, for the light theme.
    pub colors_light: BTreeMap<String, String>,
    /// The themes that were imported; `custom:<id>` chooses one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub custom_themes: Vec<CustomTheme>,
    /// What is selected goes to the clipboard at once.
    pub copy_on_select: bool,
    /// The middle button pastes the primary selection.
    pub middle_click_paste: bool,
    /// What a plain click on a link does.
    pub link_click: LinkClick,
    /// What a click of the middle button on a web address does.
    pub link_middle_click: LinkClick,
    /// Claude Code is given a theme with the colors of the terminal.
    pub claude_theme_sync: bool,
    /// The right button pastes; with Ctrl it opens the menu.
    pub right_click_to_paste: bool,
    /// Pixels left and right of the text.
    pub padding_x: u16,
    /// Pixels above and below the text.
    pub padding_y: u16,
    /// From 0 to 1, for the panes of a split that do not have the keys.
    pub inactive_pane_opacity: f32,
    /// The line between split panes in the dark mode, as `#rrggbb`.
    pub divider_color_dark: String,
    pub divider_color_light: String,
    /// In pixels.
    pub divider_thickness: u16,
    /// The characters that end a word which a double click selects.
    pub word_separators: String,
    /// What a turn of the wheel is multiplied with in the history.
    pub scroll_speed: f32,
    /// A further multiplier while Alt is held.
    pub fast_scroll_speed: f32,
    /// As `scroll_speed`, for a program that takes the wheel.
    pub tui_scroll_speed: f32,
    pub hide_mouse_while_typing: bool,
    pub focus_follows_mouse: bool,
    /// The program of a new terminal; the login shell of the user when empty.
    pub shell: String,
    /// The arguments `shell` is started with; `-l`, which makes it a login shell, when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shell_args: Option<Vec<String>>,
    /// A split or a closed pane gives the panes of a row or a column equal shares.
    pub equalize_splits: bool,
    /// The room a pane gains in a split or when another closes is uncovered.
    pub animate_splits: bool,
    /// Pictures that were pasted or dropped are offered on the title of their pane.
    pub header_image_previews: bool,
    /// Sixel, iTerm2 and kitty pictures in the output are shown.
    pub inline_images: bool,
    /// From 100, thin, to 900, black: the weight of bold text.
    pub bold_weight: u16,
    /// Bold text in the eight base ANSI colors is drawn in the bright ones.
    pub bold_bright_colors: bool,
    pub ligatures: Ligatures,
    pub contrast: Contrast,
    /// The contrast that is kept when `contrast` is custom, from 1 to 21.
    pub contrast_ratio: f32,
    /// From 0 to 1: how much of the background of the theme covers what is behind the terminal.
    pub background_opacity: f32,
    /// Programs may put text on the clipboard with OSC 52.
    pub allow_osc52: bool,
    /// The leading spaces that all selected lines share are not copied.
    pub trim_on_copy: bool,
    /// How many terminals may run at once; 0 for any number.
    pub max_terminals: u16,
    /// Bash, zsh and fish keep a history for each workspace.
    pub history_per_workspace: bool,
    /// Typing and pasting show the newest output.
    pub scroll_on_input: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Contrast {
    /// Enough to read what would be lost on the background.
    #[default]
    Auto,
    /// The colors of the programs as they are.
    Off,
    Custom,
}

/// The fewest and the most rows of history.
pub const SCROLLBACK_ROWS: (u32, u32) = (1_000, 50_000);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorStyle {
    Bar,
    #[default]
    Block,
    Underline,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            predictive_echo: PredictiveEcho::Off,
            predictive_echo_style: PredictiveEchoStyle::Underline,
            cursor_style: CursorStyle::Block,
            cursor_blink: true,
            cursor_opacity: 1.0,
            scrollback_rows: 5_000,
            theme_dark: Scheme::Dark.theme().to_owned(),
            theme_light: Scheme::Light.theme().to_owned(),
            match_dark_theme: false,
            colors: BTreeMap::new(),
            colors_light: BTreeMap::new(),
            copy_on_select: false,
            middle_click_paste: true,
            link_click: LinkClick::Actions,
            link_middle_click: LinkClick::Open,
            claude_theme_sync: false,
            right_click_to_paste: false,
            padding_x: 4,
            padding_y: 4,
            inactive_pane_opacity: 0.9,
            divider_color_dark: "#3f3f46".to_owned(),
            divider_color_light: "#d4d4d8".to_owned(),
            divider_thickness: 3,
            word_separators: " ()[]{}',\"`".to_owned(),
            scroll_speed: 1.15,
            fast_scroll_speed: 5.0,
            tui_scroll_speed: 1.0,
            hide_mouse_while_typing: false,
            focus_follows_mouse: false,
            shell: String::new(),
            shell_args: None,
            equalize_splits: true,
            animate_splits: false,
            header_image_previews: true,
            inline_images: true,
            bold_weight: 700,
            bold_bright_colors: true,
            ligatures: Ligatures::Auto,
            contrast: Contrast::Auto,
            contrast_ratio: 4.5,
            background_opacity: 1.0,
            allow_osc52: true,
            trim_on_copy: true,
            max_terminals: 0,
            history_per_workspace: true,
            scroll_on_input: true,
            custom_themes: Vec::new(),
        }
    }
}

impl TerminalConfig {
    /// Whose theme and colors a mode of the window has.
    #[must_use]
    pub const fn slot(&self, mode: Scheme) -> Scheme {
        match mode {
            Scheme::Light if !self.match_dark_theme => Scheme::Light,
            _ => Scheme::Dark,
        }
    }

    /// The theme that is chosen for a slot, and the colors that are changed in it.
    #[must_use]
    pub fn chosen(&self, slot: Scheme) -> (&str, &BTreeMap<String, String>) {
        let (name, colors) = match slot {
            Scheme::Dark => (&self.theme_dark, &self.colors),
            Scheme::Light => (&self.theme_light, &self.colors_light),
        };
        let name = if self.theme(name, slot).is_some() {
            name
        } else {
            slot.theme()
        };
        (name, colors)
    }

    /// The colors of the theme that `chosen` names, built in or imported, before any that are changed. An imported
    /// one that lacks a color has that of the usual theme of the slot.
    #[must_use]
    pub fn theme(&self, chosen: &str, slot: Scheme) -> Option<Palette> {
        let Some(id) = chosen.strip_prefix(CUSTOM) else {
            return Palette::theme(chosen);
        };
        let theme = self.custom_themes.iter().find(|theme| theme.id == id)?;
        let mut palette = Palette::of(slot);
        for (name, color) in &theme.colors {
            if let Some(color) = Rgb::parse(color) {
                palette.set(name, color);
            }
        }
        Some(palette)
    }

    /// What a chosen theme is called.
    #[must_use]
    pub fn theme_label<'a>(&'a self, chosen: &'a str) -> &'a str {
        let id = chosen.strip_prefix(CUSTOM);
        let theme = id.and_then(|id| self.custom_themes.iter().find(|theme| theme.id == id));
        theme.map_or(chosen, |theme| &theme.name)
    }

    /// The colors of the terminal in a mode of the window.
    #[must_use]
    pub fn palette(&self, mode: Scheme) -> Palette {
        let slot = self.slot(mode);
        let (name, colors) = self.chosen(slot);
        let mut palette = self.theme(name, slot).unwrap_or_else(|| Palette::of(slot));
        palette.bold_is_bright = self.bold_bright_colors;
        for (name, color) in colors {
            if let Some(color) = Rgb::parse(color) {
                palette.set(name, color);
            }
        }
        palette
    }

    #[must_use]
    pub fn rows(&self) -> u32 {
        self.scrollback_rows
            .clamp(SCROLLBACK_ROWS.0, SCROLLBACK_ROWS.1)
    }
}

/// The font of the terminal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FontConfig {
    /// The monospace font of the theme when absent.
    pub family: Option<String>,
    /// Tried in this order for the characters the family does not have.
    pub fallbacks: Vec<String>,
    /// In pixels.
    pub size: f32,
    /// From 100, thin, to 900, black. Bold text is heavier than this by at least 200.
    pub weight: u16,
    /// The height of a line, as a multiple of the size.
    pub line_height: f32,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            family: None,
            // The icons that prompts and agent CLIs draw, and colored emoji.
            fallbacks: vec![
                "Symbols Nerd Font Mono".to_owned(),
                "Noto Color Emoji".to_owned(),
            ],
            size: 14.0,
            weight: 500,
            line_height: 1.0,
        }
    }
}

/// The limit of terminals that the settings of the user have, for the commands that start one.
pub fn terminal_limit() -> u16 {
    // A test reads nothing of the user.
    if cfg!(test) {
        return 0;
    }
    Config::load().map_or(0, |config| config.terminal.max_terminals)
}

/// Note once whether the profile keeps the workspace board: one that was used before this was noted does, and so does
/// a new profile of a user who has it already, as in Orca.
fn settle_board(user: &Path, ran_before: bool) -> io::Result<()> {
    let mark = user.with_file_name(BOARD_MARK);
    if mark.exists() {
        return Ok(());
    }
    let was_used =
        |settings: &Path| settings.exists() || settings.with_file_name(PROFILE_MARK).exists();
    // A named profile is in `profiles/<name>` under the directory of the usual one.
    let profiles = user.parent().and_then(Path::parent);
    let usual = profiles
        .filter(|path| path.ends_with("profiles"))
        .and_then(Path::parent)
        .map(|path| path.join("config.toml"));
    let inherited = usual.is_some_and(|usual| {
        let retired = std::fs::read_to_string(usual.with_file_name(BOARD_MARK))
            .is_ok_and(|said| said == BOARD_RETIRED);
        !retired && was_used(&usual)
    });
    let kept = ran_before || was_used(user) || inherited;
    if let Some(directory) = mark.parent() {
        std::fs::create_dir_all(directory)?;
    }
    std::fs::write(mark, if kept { "kept\n" } else { BOARD_RETIRED })
}

/// The note of [`Config::settle_defaults`], and what it says of a profile from before.
const PROFILE_MARK: &str = "profile";
const FROM_BEFORE: &str = "from-before\n";
/// The note, beside it, of whether the profile has the workspace board, and what it says of one that does not.
const BOARD_MARK: &str = "workspace-board";
const BOARD_RETIRED: &str = "retired\n";

impl Config {
    /// Read the settings; the defaults when there is no file. What an administrator sets in [`MANAGED`] stands
    /// over what the user sets.
    ///
    /// # Errors
    ///
    /// When a file cannot be read, is not valid, or holds a size out of range.
    pub fn load() -> Result<Self, String> {
        let user = Self::user_file();
        Self::load_from(user.as_deref(), Path::new(MANAGED))
    }

    /// Whether updates that ask for nothing new install on their own, as in Orca unless it is turned off. A value
    /// that is not known is taken as the stricter one.
    pub fn updates_plugins_unasked(&self) -> bool {
        matches!(self.plugin_update_policy.as_deref(), None | Some("auto"))
    }

    /// Where the settings of the user are.
    pub fn user_file() -> Option<PathBuf> {
        let usual = path(
            std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
            std::env::var_os("HOME").map(PathBuf::from),
        )?;
        let profile = orcxide_protocol::profile()?;
        Some(usual.parent()?.join(profile).join("config.toml"))
    }

    /// As [`Self::load`], of these files.
    ///
    /// # Errors
    ///
    /// As [`Self::load`].
    pub fn load_from(user: Option<&Path>, managed: &Path) -> Result<Self, String> {
        Self::load_with(user, None, managed)
    }

    /// [`Self::load_from`], with `text` for what the file of the user would hold: to judge a change before it is
    /// written.
    pub(crate) fn load_with(
        user: Option<&Path>,
        text: Option<&str>,
        managed: &Path,
    ) -> Result<Self, String> {
        let mut config = Self::load_files(user, text, managed)?;
        config.agents.mcp_home = user.and_then(Path::parent).map(|folder| folder.join("mcp"));
        let fixed = std::fs::read_to_string(managed)
            .ok()
            .and_then(|text| text.parse::<toml::Table>().ok())
            .is_some_and(|table| {
                (table
                    .get("agents")
                    .and_then(|agents| agents.get("mcp_servers")))
                .is_some()
            });
        config.agents.plugin_servers = !fixed;
        if let (false, Some(home)) = (fixed, &config.agents.mcp_home) {
            let added = crate::mcp_plugins::servers(home, &config.agents.mcp_servers);
            config.agents.mcp_servers.extend(added);
        }
        // The files of the user and of the administrator, for what they choose themselves.
        let chosen = |user: &Path, section: &str, key: &str| {
            let own =
                text.map_or_else(|| std::fs::read_to_string(user), |text| Ok(text.to_owned()));
            let mut files = [own, std::fs::read_to_string(managed)]
                .map(|read| read.ok().and_then(|text| text.parse::<toml::Table>().ok()))
                .into_iter()
                .flatten();
            files.any(|table| {
                table
                    .get(section)
                    .and_then(|section| section.get(key))
                    .is_some()
            })
        };
        if let Some(user) = user
            && std::fs::read_to_string(user.with_file_name(BOARD_MARK))
                .is_ok_and(|mark| mark == BOARD_RETIRED)
            && !chosen(user, "board", "available")
        {
            config.board.available = false;
        }
        // A profile from before these were on keeps them off until they are chosen, as in Orca: the cleanup of the
        // finished workspaces of bots, and carrying on with interrupted agents after a restart.
        if let Some(user) = user
            && std::fs::read_to_string(user.with_file_name(PROFILE_MARK))
                .is_ok_and(|mark| mark == FROM_BEFORE)
        {
            if !chosen(user, "cleanup", "bot_workspaces") {
                config.cleanup.bot_workspaces = false;
            }
            if !chosen(user, "chat", "resume_interrupted") {
                config.chat.resume_interrupted = false;
            }
        }
        Ok(config)
    }

    /// The settings to go on with when those of the files cannot be read: nothing is removed by itself.
    #[must_use]
    pub fn unreadable() -> Self {
        Self {
            cleanup: CleanupConfig::off(),
            ..Self::default()
        }
    }

    /// Note once, beside the settings of the user, whether the profile was there before the defaults changed.
    /// `ran_before` says that orcxide was run in it before.
    ///
    /// # Errors
    ///
    /// When the note cannot be written.
    pub fn settle_defaults(user: &Path, ran_before: bool) -> io::Result<()> {
        settle_board(user, ran_before)?;
        let mark = user.with_file_name(PROFILE_MARK);
        if mark.exists() {
            return Ok(());
        }
        let said = if ran_before || user.exists() {
            FROM_BEFORE
        } else {
            "new\n"
        };
        if let Some(directory) = mark.parent() {
            std::fs::create_dir_all(directory)?;
        }
        std::fs::write(mark, said)
    }

    fn load_files(user: Option<&Path>, text: Option<&str>, managed: &Path) -> Result<Self, String> {
        let read = |path: &Path| match std::fs::read_to_string(path) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("{}: {error}", path.display())),
        };
        let named = |path: &Path, error: String| format!("{}: {error}", path.display());
        let own = || -> Result<Option<(&Path, String)>, String> {
            let Some(path) = user else {
                return Ok(None);
            };
            if let Some(text) = text {
                return Ok(Some((path, text.to_owned())));
            }
            Ok(read(path)?.map(|text| (path, text)))
        };
        let Some(set) = read(managed)? else {
            return own()?.map_or_else(
                || Ok(Self::default()),
                |(path, text)| Self::parse(&text).map_err(|error| named(path, error)),
            );
        };
        let fixed: toml::Table = set
            .parse()
            .map_err(|error: toml::de::Error| named(managed, error.to_string()))?;
        let both = |mut table: toml::Table| {
            lay_over(&mut table, fixed.clone());
            toml::Value::Table(table)
                .try_into::<Self>()
                .map_err(|error| error.to_string())
                .and_then(Self::checked)
        };
        let of_user = own().and_then(|own| {
            own.map_or_else(
                || Ok(toml::Table::new()),
                |(path, text)| {
                    text.parse()
                        .map_err(|error: toml::de::Error| named(path, error.to_string()))
                },
            )
        });
        // A mistake of the user must not take away what the administrator set.
        of_user.and_then(both).or_else(|error| {
            eprintln!("orcxide: {error}; using only {}", managed.display());
            // What the user chose of the cleanup is not known then.
            both(toml::Table::new())
                .map(|mut config| {
                    if !set.contains("bot_workspaces") {
                        config.cleanup.bot_workspaces = false;
                    }
                    config
                })
                .map_err(|error| named(managed, error))
        })
    }

    /// The settings that this text of a file gives.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        toml::from_str::<Self>(text)
            .map_err(|error| error.to_string())?
            .checked()
    }

    fn checked(self) -> Result<Self, String> {
        let mut config = self;
        if !(4.0..=200.0).contains(&config.font.size) {
            return Err(tr("font.size must be between 4 and 200").to_owned());
        }
        if !(0.8..=3.0).contains(&config.font.line_height) {
            return Err(tr("font.line_height must be between 0.8 and 3").to_owned());
        }
        // As in Orca, a row is never lower than the font asks for.
        config.font.line_height = config.font.line_height.max(1.0);
        if !(CHAT_TEXT_SIZES.0..=CHAT_TEXT_SIZES.1).contains(&config.chat.text_size) {
            return Err(tr("chat.text_size must be between 12 and 28").to_owned());
        }
        if !(0.0..=1.0).contains(&config.terminal.cursor_opacity) {
            return Err(tr("terminal.cursor_opacity must be between 0 and 1").to_owned());
        }
        if !(UI_ZOOM.0..=UI_ZOOM.1).contains(&config.appearance.ui_zoom) {
            return Err(tr("appearance.ui_zoom must be between -3 and 5").to_owned());
        }
        let terminal = &config.terminal;
        if let Some((name, color)) = terminal
            .colors
            .iter()
            .chain(&terminal.colors_light)
            .find(|(name, color)| !COLORS.contains(&name.as_str()) || Rgb::parse(color).is_none())
        {
            return Err(trf(
                "terminal colors: {} is no color of a theme, or {} is not #rrggbb",
                &[name, &format!("{color:?}")],
            ));
        }
        let repositories = config.cleanup.repositories.values();
        let cleanup = &config.cleanup;
        let waits = |days: u32| (1..=MAX_DAYS).contains(&days);
        let own = repositories.flat_map(|r| [r.idle_days, r.unchanged_days]);
        if ![cleanup.idle_days, cleanup.unchanged_days]
            .into_iter()
            .chain(own.flatten())
            .all(waits)
        {
            return Err(tr("The days of a cleanup rule are from 1 to 3650").to_owned());
        }
        config
            .agents
            .mcp_servers
            .iter()
            .try_for_each(McpServer::check)?;
        for (at, host) in config.ssh_hosts.iter().enumerate() {
            let twice = config.ssh_hosts[..at].iter().any(|h| h.label == host.label);
            let why = match host.check() {
                Err((_, why)) => why,
                Ok(()) if twice => tr("That SSH host is already in orcxide.").to_owned(),
                Ok(()) => continue,
            };
            return Err(format!("ssh_hosts {:?}: {why}", host.label));
        }
        config.remotes.iter().try_for_each(Remote::check)?;
        crate::workbench::check_keys(&config.keybindings)?;
        let accounts = &config.agents.accounts;
        if let Some(bad) = accounts.iter().find(|a| {
            let unknown = crate::account_kinds::kind(&a.agent).is_none();
            unknown || a.name.is_empty() || !a.directory.is_absolute()
        }) {
            return Err(trf(
                "agents.accounts {}: the agent is claude, codex, opencode, devin or muse, and the directory is an absolute path",
                &[&format!("{:?}", bad.name)],
            ));
        }
        if let Some((id, _)) = config.agents.settings.iter().find(|(_, own)| {
            own.command
                .as_deref()
                .is_some_and(|line| crate::bot_tools::words(line).is_none_or(|w| w.is_empty()))
        }) {
            return Err(trf(
                "agents.settings.{}.command: a program and its arguments, with nothing that only a shell does",
                &[id],
            ));
        }
        crate::custom_agents::check(&mut config.agents.custom)?;
        crate::custom_agents::check_acp(&mut config.agents.acp, &config.agents.custom)?;
        if let Some(unknown) = config
            .agents
            .settings
            .keys()
            .find(|id| AGENTS.iter().all(|agent| agent.id != *id))
        {
            return Err(trf(
                "agents.settings.{}: there is no such agent",
                &[unknown],
            ));
        }
        Ok(config)
    }
}

/// Where an administrator of the machine puts settings that users cannot change.
pub const MANAGED: &str = "/etc/orcxide/managed.toml";

/// Set everything of `over` in `table`; tables are merged, everything else is replaced.
fn lay_over(table: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (table.get_mut(&key), value) {
            (Some(toml::Value::Table(below)), toml::Value::Table(above)) => lay_over(below, above),
            (_, value) => {
                table.insert(key, value);
            }
        }
    }
}

/// A relative `XDG_CONFIG_HOME` is to be ignored, says the XDG specification.
fn path(config_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    config_home
        .filter(|directory| directory.is_absolute())
        .or_else(|| home.map(|home| home.join(".config")))
        .map(|directory| directory.join("orcxide/config.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_agents_sleep_when_the_switch_or_an_older_delay_says_so() {
        let agents = |text: &str| toml::from_str::<super::AgentsConfig>(text).expect("agents");
        let read = |text: &str| (agents(text).hibernates(), agents(text).idle_minutes());
        assert_eq!(read(""), (false, 30));
        assert_eq!(read("hibernate = true"), (true, 30));
        assert_eq!(read("hibernate_after_minutes = 5"), (true, 5));
        assert_eq!(
            read("hibernate = false\nhibernate_after_minutes = 5"),
            (false, 5)
        );
        assert_eq!(
            read("hibernate = true\nhibernate_after_minutes = 2000"),
            (true, 30)
        );
    }

    #[test]
    fn what_is_not_set_keeps_its_default() {
        let config = Config::parse("[font]\nfamily = \"Mono\"\nsize = 18").expect("valid");
        assert_eq!(config.font.family.as_deref(), Some("Mono"));
        assert!((config.font.size - 18.0).abs() < f32::EPSILON);
        assert_eq!(config.font.fallbacks, FontConfig::default().fallbacks);
        assert_eq!(config.theme, ThemeChoice::System);
        assert!(config.workspaces.hide_external);
    }

    #[test]
    fn keep_awake_is_off_and_the_old_switch_is_still_read() {
        let read = |text| Config::parse(text).map(|config| config.notifications.keep_awake);
        assert_eq!(read(""), Ok(KeepAwake::Off));
        assert_eq!(
            read("[notifications]\nkeep_awake = true"),
            Ok(KeepAwake::Auto)
        );
        assert_eq!(
            read("[notifications]\nkeep_awake = false"),
            Ok(KeepAwake::Off)
        );
        assert_eq!(
            read("[notifications]\nkeep_awake = \"on\""),
            Ok(KeepAwake::On)
        );
        assert!(read("[notifications]\nkeep_awake = \"later\"").is_err());
    }

    #[test]
    fn only_a_new_profile_carries_on_with_interrupted_agents_unasked() {
        let root =
            std::env::temp_dir().join(format!("orcxide-resume-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let managed = root.join("managed.toml");
        let on = |user: &Path| {
            let config = Config::load_from(Some(user), &managed).expect("valid");
            config.chat.resume_interrupted
        };
        let new = root.join("new/config.toml");
        Config::settle_defaults(&new, false).expect("noted");
        assert!(on(&new));
        let used = root.join("used/config.toml");
        Config::settle_defaults(&used, true).expect("noted");
        assert!(!on(&used));
        std::fs::write(&used, "[chat]\nresume_interrupted = true").expect("write");
        assert!(on(&used));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_new_profile_has_no_workspace_board_unless_its_user_has_one() {
        let root =
            std::env::temp_dir().join(format!("orcxide-board-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let managed = root.join("managed.toml");
        let has = |user: &Path| {
            let config = Config::load_from(Some(user), &managed).expect("valid");
            config.board.available
        };
        let new = root.join("new/config.toml");
        Config::settle_defaults(&new, false).expect("noted");
        assert!(!has(&new));
        // Once noted it stays so, and what the user writes stands.
        Config::settle_defaults(&new, true).expect("noted");
        assert!(!has(&new));
        std::fs::write(&new, "[board]\navailable = true").expect("write");
        assert!(has(&new));
        // Nor does a further profile of that user have it.
        let further = root.join("new/profiles/work/config.toml");
        std::fs::remove_file(&new).expect("removed");
        Config::settle_defaults(&further, false).expect("noted");
        assert!(!has(&further));

        // One that was used before keeps it, also when its other defaults were noted as those of a new profile.
        let used = root.join("used/config.toml");
        Config::settle_defaults(&used, true).expect("noted");
        assert!(has(&used));
        let noted = root.join("noted/config.toml");
        std::fs::create_dir_all(root.join("noted")).expect("directory");
        std::fs::write(noted.with_file_name(PROFILE_MARK), "new\n").expect("write");
        Config::settle_defaults(&noted, false).expect("noted");
        assert!(has(&noted));
        // A further profile of that user has it too.
        let further = root.join("used/profiles/work/config.toml");
        Config::settle_defaults(&further, false).expect("noted");
        assert!(has(&further));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_a_new_profile_cleans_up_bot_workspaces_unasked() {
        let root = std::env::temp_dir().join(format!("orcxide-cohort-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let managed = root.join("managed.toml");
        let on = |user: &Path| {
            let config = Config::load_from(Some(user), &managed).expect("valid");
            config.cleanup.bot_workspaces
        };
        let new = root.join("new/config.toml");
        Config::settle_defaults(&new, false).expect("noted");
        assert!(on(&new));
        // Also once it was used and has settings.
        std::fs::write(&new, "vim = true").expect("write");
        Config::settle_defaults(&new, true).expect("noted");
        assert!(on(&new));

        // One that was used before, with or without settings, keeps it off until it is chosen.
        let used = root.join("used/config.toml");
        Config::settle_defaults(&used, true).expect("noted");
        assert!(!on(&used));
        let set = root.join("set/config.toml");
        std::fs::create_dir_all(root.join("set")).expect("directory");
        std::fs::write(&set, "vim = true").expect("write");
        Config::settle_defaults(&set, false).expect("noted");
        assert!(!on(&set));
        std::fs::write(&set, "[cleanup]\nbot_workspaces = true").expect("write");
        assert!(on(&set));
        // Settings that cannot be read remove nothing.
        assert!(!Config::unreadable().cleanup.rules(Path::new("/r")).any());
        std::fs::write(&managed, "").expect("write");
        std::fs::write(&new, "nonsense").expect("write");
        assert!(!on(&new));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn what_an_administrator_sets_stands() {
        let root = std::env::temp_dir().join(format!("orcxide-managed-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let (user, managed) = (root.join("user.toml"), root.join("managed.toml"));
        let load = || Config::load_from(Some(&user), &managed);
        std::fs::write(&user, "[font]\nsize = 20\nfamily = \"Mono\"").expect("write");
        assert!((load().expect("valid").font.size - 20.0).abs() < f32::EPSILON);
        std::fs::write(&managed, "[font]\nsize = 12").expect("write");
        let config = load().expect("valid");
        assert!((config.font.size - 12.0).abs() < f32::EPSILON);
        assert_eq!(config.font.family.as_deref(), Some("Mono"));
        // A broken file of the user leaves what is managed.
        std::fs::write(&user, "nonsense").expect("write");
        assert!((load().expect("valid").font.size - 12.0).abs() < f32::EPSILON);
        std::fs::write(&managed, "[font]\nsize = 0").expect("write");
        assert!(load().is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_proxy_url_is_taken_as_orca_takes_it() {
        assert_eq!(
            proxy_url(" http://u:p@host:8/path "),
            Ok("http://u:p@host:8".to_owned())
        );
        assert_eq!(proxy_url("socks5://[::1]"), Ok("socks5://[::1]".to_owned()));
        assert_eq!(proxy_url(""), Ok(String::new()));
        assert_eq!(proxy_url("host"), Err("Enter a valid proxy URL."));
        assert_eq!(
            proxy_url("http://:8"),
            Err("Proxy URL must include a host.")
        );
        assert_eq!(proxy_url("http://h:x"), Err("Enter a valid proxy URL."));
        assert_eq!(
            proxy_url("ftp://h"),
            Err("Use an http, https, socks, socks4, or socks5 proxy URL.")
        );
        assert_eq!(proxy_bypass("a, b;\nc,,"), ["a", "b", "c"]);
    }

    #[test]
    fn a_proxy_is_set_where_it_is_not_yet() {
        let config = Config::parse("[network]\nproxy = \"http://p:1\"\nno_proxy = [\"a\", \"b\"]")
            .expect("valid");
        let all = config.network.missing(|_| None);
        assert_eq!(all.len(), 6);
        assert!(all.contains(&("NO_PROXY", "a,b".to_owned())));
        let set = |name: &str| {
            all.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, value)| value.into())
        };
        assert_eq!(config.network.missing(set).len(), 0);
        assert_eq!(Config::default().network.missing(|_| None).len(), 0);
    }

    #[test]
    fn the_terminal_has_the_defaults_of_orca() {
        let config = Config::parse("").expect("valid");
        assert_eq!(config.terminal.cursor_style, CursorStyle::Block);
        assert!(config.terminal.cursor_blink);
        assert_eq!(config.terminal.rows(), 5_000);
        assert!((config.font.size - 14.0).abs() < f32::EPSILON);
        let config = Config::parse("[terminal]\nscrollback_rows = 10\ncursor_style = \"bar\"")
            .expect("valid");
        assert_eq!(config.terminal.rows(), 1_000);
        assert_eq!(config.terminal.cursor_style, CursorStyle::Bar);
        assert!(Config::parse("[terminal]\ncursor_opacity = 2").is_err());
    }

    #[test]
    fn the_colors_are_those_of_the_theme_of_the_mode_with_what_is_changed() {
        let config = Config::parse("").expect("valid");
        assert_eq!(
            config.terminal.palette(Scheme::Light),
            Palette::of(Scheme::Light)
        );
        let config = Config::parse(
            "[terminal]\ntheme_dark = \"Dracula\"\ntheme_light = \"Nothing\"\n[terminal.colors]\nred = \"#010203\"",
        )
        .expect("valid");
        let dark = config.terminal.palette(Scheme::Dark);
        assert_eq!(dark.get("red"), Rgb::parse("#010203"));
        assert_eq!(
            dark.background(),
            Palette::theme("Dracula").expect("known").background()
        );
        // An unknown theme is that of Orca.
        assert_eq!(
            config.terminal.palette(Scheme::Light),
            Palette::of(Scheme::Light)
        );
        let config = Config::parse("[terminal]\nmatch_dark_theme = true\ntheme_dark = \"Nord\"")
            .expect("valid");
        assert_eq!(
            config.terminal.palette(Scheme::Light),
            config.terminal.palette(Scheme::Dark)
        );
        assert!(Config::parse("[terminal.colors]\nred = \"red\"").is_err());
        assert!(Config::parse("[terminal.colors_light]\npink = \"#ffffff\"").is_err());
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(Config::parse("[font]\nsiez = 18").is_err());
        assert!(Config::parse("[font]\nsize = 0").is_err());
        assert!(Config::parse("[font]\nline_height = nan").is_err());
    }

    #[test]
    fn cleanup_is_off_until_turned_on_and_may_differ_for_a_repository() {
        let config = Config::parse("").expect("valid");
        assert_eq!(config.cleanup.of(Path::new("/r")), (false, 30));
        let config = Config::parse(
            "[cleanup]\nidle_days = 10\n[cleanup.repositories.\"/r\"]\nenabled = true",
        )
        .expect("valid");
        assert_eq!(config.cleanup.of(Path::new("/r")), (true, 10));
        assert_eq!(config.cleanup.of(Path::new("/s")), (false, 10));
        assert!(config.cleanup.deletes_ignored(Path::new("/r")));
        let config =
            Config::parse("[cleanup.repositories.\"/r\"]\ndelete_ignored = false").expect("parse");
        assert!(!config.cleanup.deletes_ignored(Path::new("/r")));
        assert!(config.cleanup.deletes_ignored(Path::new("/s")));
        assert!(Config::parse("[cleanup]\nidle_days = 0").is_err());
    }

    #[test]
    fn agents_are_configured_by_their_id() {
        let config = Config::parse(
            "[agents]\npermissions = \"auto\"\n[agents.settings.codex]\npermissions = \"yolo\"\nargs = [\"-m\", \"x\"]\n[[agents.custom]]\nname = \"Mine\"\ncommand = [\"mine\"]",
        )
        .expect("valid");
        assert_eq!(config.agents.permissions, Permissions::Auto);
        assert_eq!(config.agents.custom.len(), 1);
        assert!(Config::parse("[agents.settings.nobody]").is_err());
        assert!(Config::parse("[[agents.custom]]\nname = \"x\"\ncommand = []").is_err());
    }

    #[test]
    fn accounts_are_of_an_agent_that_can_keep_them_apart() {
        let account = |agent: &str, directory: &str| {
            format!(
                "[[agents.accounts]]\nagent = \"{agent}\"\nname = \"work\"\ndirectory = \"{directory}\""
            )
        };
        assert!(Config::parse(&account("claude", "/a")).is_ok());
        assert!(Config::parse(&account("gemini", "/a")).is_err());
        assert!(Config::parse(&account("codex", "a")).is_err());
    }

    #[test]
    fn the_file_follows_the_xdg_directories() {
        let home = Some(PathBuf::from("/home/u"));
        assert_eq!(
            path(Some("/cfg".into()), home.clone()),
            Some("/cfg/orcxide/config.toml".into())
        );
        assert_eq!(
            path(Some("relative".into()), home),
            Some("/home/u/.config/orcxide/config.toml".into())
        );
    }
}

#[cfg(test)]
mod board_tests {
    use super::*;

    #[test]
    fn the_statuses_of_the_settings_name_the_columns() {
        let config: Config = toml::from_str(
            "[[board.statuses]]\nid = \"todo\"\nlabel = \"Todo\"\n\
             [[board.statuses]]\nid = \"blocked\"\nlabel = \"Blocked\"\ncolor = \"rose\"\n",
        )
        .expect("read");
        let blocked = Status::of("blocked").expect("an id");
        assert_eq!(config.board.name_of(blocked), "Blocked");
        // Work in progress has no column here, so it is shown in the first.
        assert_eq!(config.board.name_of(Status::IN_PROGRESS), "Todo");
        assert!(!config.board.sync_linear_status);
    }

    #[test]
    fn hooks_are_kept_from_disabled_agents_and_from_those_turned_off() {
        let agents = AgentsConfig {
            disabled: vec!["gemini".to_owned()],
            status_hooks_off: vec!["claude".to_owned()],
            ..AgentsConfig::default()
        };
        assert_eq!(agents.without_hooks(), ["gemini", "claude"]);
    }

    #[test]
    fn the_window_is_see_through_only_when_terminals_are() {
        let chosen = |text: &str| {
            Config::parse(text)
                .expect("read")
                .appearance
                .window_material
        };
        assert_eq!(chosen(""), WindowMaterial::Off);
        let blur = chosen("[appearance]\nwindow_material = \"blur\"");
        assert_eq!(blur, WindowMaterial::Translucent);
        assert!(blur.shows_through(0.8));
        assert!(!blur.shows_through(1.0));
        assert!(!WindowMaterial::Off.shows_through(0.8));
    }
}
