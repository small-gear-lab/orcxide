//! The window: terminals in tabs, each tab split into panes.

#[cfg(test)]
use crate::config::ShortcutPriority;
use crate::i18n::{tr, trf};
pub use dashboard::bind_keys as bind_dashboard_keys;
pub use rates::Source as UsageSource;
pub use rates::keys::file_of_user as usage_keys_file;
pub use settings::{SettingsFiles, follow_desktop, set_theme, write as write_setting};
pub use shortcuts::{Keys, bind_fixed_keys, bind_keys_with, check_keys};
pub use sidebar::expanded;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::time::Instant;
use std::time::{SystemTime, UNIX_EPOCH};
pub use tally::StatsFile;
pub use windows::Setup as WindowSetup;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_terminal::{IMAGES_VARIABLE, SpawnOptions, limit, reached, said_full};

use crate::backend::Backend;
use crate::config::{AgentsConfig, CleanupConfig, DraftsConfig, NotificationsConfig};
use crate::config::{FontConfig, TabOrder, TabsConfig, TasksConfig, TerminalConfig};
use crate::groups::{Groups, Item};
use crate::layout::{Direction, Id, Node};
use crate::saved::{Asleep, OnHost, Saved, SavedFile, SavedTab, SavedWorkspace};
use crate::status::Status;
use crate::terminal_view::{Opened, PaneEvent, TerminalView, WebLinks};
use orcxide_core::{Roots, SkillRoots};
use orcxide_protocol::runtime_directory;

mod account_moves;
mod accounts;
mod activity;
mod add_to_chat;
mod admission;
mod agent_input;
mod agent_menu;
mod agent_updates;
mod agents;
mod agy_accounts;
mod annotate;
mod announced;
mod app_actions;
mod app_menu;
mod artifacts;
mod artifacts_page;
mod attached;
mod attention;
mod automations;
mod base_notice;
mod board;
mod board_settings;
mod bot_apps;
mod bot_automations;
mod bot_cards;
mod bot_chat_cards;
mod bot_chats;
mod bot_composio;
mod bot_connector_cards;
mod bot_connectors;
mod bot_extras;
mod bot_faces;
mod bot_field;
mod bot_folders;
mod bot_generate;
mod bot_github;
mod bot_google_setup;
mod bot_group_items;
mod bot_group_row;
mod bot_group_window;
mod bot_groups;
mod bot_hand;
mod bot_home;
mod bot_import;
mod bot_import_cards;
mod bot_item_card;
mod bot_item_list;
mod bot_items;
mod bot_look;
mod bot_memory;
mod bot_page;
mod bot_rename;
mod bot_results;
mod bot_row;
mod bot_run_notices;
mod bot_runs;
mod bot_section;
mod bot_select;
mod bot_tree;
mod branch_picker;
mod pending;
mod rest_card;
pub use bot_tree::Work;
mod bot_lark;
mod bot_send;
mod bot_settings;
mod bot_share;
mod bot_soul;
mod bot_telegram;
mod bot_templates;
mod bot_tidy;
mod bot_tool_edit;
mod bot_tool_sign_in;
mod bots;
mod browser;
mod browser_import;
mod cache_timer;
mod card;
mod chat;
mod checks;
mod children;
mod claude_colors;
mod cleanup;
mod closing;
mod code;
pub use code::file_of;
mod cloud_speech;
mod codex_server;
mod command_line;
mod commands;
mod composer;
mod confirm;
mod crash;
mod create_menu;
mod daemon_service;
mod dashboard;
mod design;
mod details;
mod dialog;
mod dictation;
mod dictation_cleanup;
mod diff;
mod double_tap;
mod draft;
mod editing;
mod editor_drop;
mod emoji_field;
mod emulator;
mod explorer;
mod feature_tour;
mod file_tabs;
mod file_view;
mod finder;
mod first_work;
pub mod floating;
mod fork;
mod forwards;
mod frame;
mod github_images;
mod gitlab_page;
mod graph;
mod guide;
mod handoff;
mod hibernate;
mod hidden_projects;
mod hints;
mod history_sweep;
mod hooks_card;
mod host_projects;
mod hosts;
mod integrations;
mod issue_command;
mod item_edit;
mod jira_copy;
mod jump;
mod jump_to_top;
mod kept_branches;
mod keybound;
mod landing;
mod launch_hooks;
mod launch_picker;
mod linear_project;
mod linked_work;
mod listing;
mod mcp_add;
mod mcp_catalog;
mod mcp_keys;
mod mcp_launch;
mod mcp_repo;
mod mcp_servers;
mod mention_chats;
mod mentions;
mod message_drafts;
mod microphone;
mod name_search;
mod nesting;
mod new_markdown;
mod new_project;
mod new_ticket;
mod new_workspace;
mod orchestration_card;
mod orchestration_settings;
mod outside;
mod page;
mod page_search;
mod palette;
mod palette_actions;
mod palette_filter;
mod palette_tasks;
mod pan_zoom;
mod pane_drag;
mod pane_look;
mod pane_menu;
mod panel;
mod past;
mod perf_notices;
mod pet;
mod pictures_kept;
mod pins;
mod places;
mod plugin_market;
mod ports;
mod preferences;
mod preflight;
mod presence;
mod program_reports;
mod project_env;
mod project_filter;
mod project_groups;
mod project_icon;
mod project_removal;
mod project_secrets;
mod project_settings;
mod projects;
mod pull_links;
mod question;
mod quick;
mod quit;
mod rail;
mod rates;
mod recent_files;
mod removal;
mod reopen;
mod resources;
mod restore;
mod resume_offer;
mod reveal;
mod review;
mod search;
mod sections;
mod settings;
mod setup_choice;
mod setup_guide;
mod setup_prompt;
mod setup_wait;
mod shared_paths;
mod shortcuts;
mod side;
mod side_activity;
mod sidebar;
mod sidebar_menu;
mod sidebar_select;
mod skill_freshness;
mod skills;
mod source_ai;
mod space;
mod sparse_presets;
mod split_motion;
mod ssh_hosts;
pub use ssh_hosts::{carry_over, hooks_of};
mod star;
mod stats;
mod switching;
mod tab_card;
mod tab_color;
mod tab_groups;
mod tab_moves;
mod tab_scroll;
mod tabs;
mod tally;
mod task_cells;
mod task_folders;
mod task_places;
mod tasks;
mod teams;
#[cfg(test)]
mod tests;
mod threads;
mod ticket;
mod tidy;
mod tips;
mod tours;
mod tray_icon;
mod unified_sidebar;
mod uninstall;
mod unsaved;
mod updates;
mod usage;
mod usage_resume;
mod view;
mod view_menu;
mod vocabulary;
mod web_picture;
mod window_asked;
mod windows;
mod work_intro_card;
mod worker_lifetime;
mod write;

const CONTEXT: &str = "Workbench";

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(
        workbench,
        [
            NewTab,
            CloseTab,
            ClosePane,
            EqualizePanes,
            SetPaneTitle,
            ClearPaneTitle,
            CopySessionId,
            NextTab,
            PreviousTab,
            SplitRight,
            SplitDown,
            NextPane,
            PreviousPane,
            ZoomPane,
            ToggleSidebar,
            ToggleFloatingTerminal,
            ToggleBoard,
            JumpTo,
            OpenFile,
            StartAgent,
            ResumeSession,
            NewWorktree,
            DeleteWorktree,
            ToggleRightSidebar,
            CollapseProjects,
            CloseAllEditorTabs,
            ToggleMarkdownPreview,
            ToggleWordWrap,
            AddSelectionToChat,
            NextChange,
            PreviousChange,
            ShowActivity,
            ToggleChat,
            ToggleDictation,
            ShowDiff,
            SearchText,
            ShowSkills,
            ShowArtifacts,
            ShowAutomations,
            ShowBrowser,
            ShowSettings,
            ShowTasks,
            ShowFiles,
            OpenExternally,
            ReopenClosedTab
        ]
    );
}
use keys::{
    AddSelectionToChat, CloseAllEditorTabs, CollapseProjects, DeleteWorktree, NewWorktree,
    NextChange, PreviousChange, ToggleMarkdownPreview, ToggleRightSidebar, ToggleWordWrap,
};
use keys::{
    ClosePane, CloseTab, JumpTo, NewTab, NextPane, NextTab, OpenExternally, OpenFile, PreviousPane,
    PreviousTab, ReopenClosedTab, ResumeSession, SearchText, ShowActivity, ShowArtifacts,
    ShowAutomations, ShowBrowser, ShowDiff, ShowFiles, ShowSettings, ShowSkills, ShowTasks,
    SplitDown, SplitRight, StartAgent, ToggleBoard, ToggleChat, ToggleDictation,
    ToggleFloatingTerminal, ToggleSidebar, ZoomPane,
};

use keys::{ClearPaneTitle, CopySessionId, EqualizePanes, SetPaneTitle};

/// Bind the usual shortcuts.
#[cfg(test)]
pub fn bind_keys(cx: &mut App) {
    bind_fixed_keys(cx);
    bind_keys_with(cx, &BTreeMap::new(), ShortcutPriority::default());
}

#[expect(clippy::struct_excessive_bools, reason = "each is a thing of its own")]
struct Tab {
    /// Its agent was cut off by a restart and waits to be asked to carry on.
    to_resume: bool,
    id: Id,
    /// Where the agent of the tab reports, and what it said last.
    status_file: Option<PathBuf>,
    status: Option<Status>,
    /// Its agent wanted the user, who has not looked since.
    unread: bool,
    /// The agent of the catalog that runs in it.
    agent: Option<String>,
    /// Since when its agent is done and nobody looked.
    idle_since: Option<Instant>,
    /// The conversation that its agent, which was stopped for sitting idle, goes on with.
    resting: Option<String>,
    /// A name it keeps, rather than the title of its terminal.
    name: Option<String>,
    /// What the user called it, shown before any other name.
    custom_title: Option<String>,
    /// The name of its chat, made of the first message or given by an agent.
    chat_name: Option<String>,
    /// The SSH host its terminal is on, so that removing the host closes it.
    host: Option<OnHost>,
    layout: Node,
    /// The pane that has, or had last, the focus.
    active: Id,
    /// Only the active pane is shown.
    zoomed: bool,
    /// Comes before the others and is not closed with them.
    pinned: bool,
    /// The color of its dot, as `#rrggbb`.
    color: Option<String>,
    /// When it was taken from the activity list, in milliseconds since 1970; its agent is listed again when it does
    /// something after that.
    cleared: Option<u64>,
}

struct Pane {
    view: Entity<TerminalView>,
    /// The number of its session in the daemon, when it is there.
    session: Option<Id>,
    /// Where an agent in it reports, and what it said last.
    status_file: Option<PathBuf>,
    status: Option<Status>,
    /// Since when the agent has had this status, in seconds since 1970.
    since: Option<u64>,
    /// The agent that was typed into its shell and is in front.
    recognised: Option<&'static str>,
    /// The agent that the hooks of a host last spoke for in this terminal of it, and where it works there.
    typed_there: Option<(&'static str, Option<PathBuf>)>,
    /// Said over a terminal that was brought back, until it is used.
    banner: Option<restore::Banner>,
    /// What the user called it, shown over it.
    title: Option<String>,
    /// The last name its agent gave the conversation in the title of the terminal, kept over later titles.
    conversation: Option<String>,
    /// What started its program, when it was started for this pane and not brought back.
    born: Option<SpawnOptions>,
    /// The agent that was stopped here for sitting idle, to be started again when the tab is shown.
    hibernated: Option<Asleep>,
    _events: Subscription,
}

/// The tabs of one checkout. The one without a path is for what belongs to no repository.
struct Workspace {
    path: Option<PathBuf>,
    /// When it was last shown, in seconds since 1970.
    used: Option<u64>,
    /// When something last happened in it: a terminal was opened or an agent said something.
    stirred: Option<u64>,
    /// Conversations that wait to be continued.
    asleep: Vec<Asleep>,
    tabs: Vec<Tab>,
    current: usize,
    /// Which tabs stand in which group.
    groups: Groups,
    /// It was brought back and has not been shown since.
    unseen: bool,
}

impl Workspace {
    fn empty(path: Option<PathBuf>) -> Self {
        Self {
            path,
            used: None,
            stirred: None,
            asleep: Vec::new(),
            tabs: Vec::new(),
            current: 0,
            groups: Groups::default(),
            unseen: false,
        }
    }
}

/// What can take the place of the terminals.
/// A place that Back and Forward go to.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Visit {
    Workspace(PathBuf),
    Page(Overlay),
    /// A place on the page of Automations other than its list.
    Runs(Box<automations::Place>),
    /// What is open on the Tasks page.
    Task(Box<task_places::Place>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Overlay {
    Board,
    Activity,
    Chat,
    Diff,
    /// The graph of the commits.
    Graph,
    Search,
    File,
    Skills,
    Artifacts,
    Settings,
    Guide,
    /// The checklist of what is left to set up.
    SetupGuide,
    /// "Explore Orcxide".
    FeatureTour,
    /// The start page of the unified sidebar.
    StartPage,
    Tasks,
    Automations,
    Browser,
    /// The screen of an Android device.
    Emulator,
    Panel,
    /// The files and changes of a workspace on an SSH host.
    Host,
    /// The room of a group chat of bots.
    Group,
}

/// The script that opens a file of a terminal in the editor of the user.
const EDITOR: &str = if cfg!(test) {
    r#"echo "at line $2"; cat "$1"; exec sh"#
} else {
    r#"exec ${VISUAL:-${EDITOR:-vi}} ${2:++$2} "$1""#
};

/// What is looked after for the chats of agents.
#[derive(Default)]
struct ChatCare {
    /// The pane whose conversation is being taken back: nothing is sent to it meanwhile.
    rewinding: Option<Id>,
    /// The terminals that were brought back in new ones, for the workers that worked in them.
    moved: Vec<crate::cli::Moved>,
    /// What is known of the sessions of agents, for the limits that end their turns.
    limits: BTreeMap<Id, usage_resume::Watched>,
    /// The tabs whose chat name is being written.
    naming: std::collections::HashSet<Id>,
    /// The chats that sit idle.
    rest: chat::idle::Idle,
    /// Since when each tab of an idle Claude has been so.
    idle: BTreeMap<Id, std::time::SystemTime>,
    /// The chats of the other tabs that are in chat view.
    beside: Vec<chat::Chat>,
    /// Where the readers of the chats have read to.
    readers: chat::new_rows::Readers,
    /// The chats that go with the workspaces whose removal was agreed to.
    doomed: Vec<(std::path::PathBuf, Vec<orcxide_core::ChatWithin>)>,
}

pub struct Workbench {
    side: Option<side::Side>,
    workspaces: Vec<Workspace>,
    /// The workspace that is shown.
    active: usize,
    sidebar: sidebar::Sidebar,
    kept: view::Kept,
    bots: bots::Roster,
    palette: Option<palette::Palette>,
    usage: usage::Usage,
    updates: updates::Updates,
    projects: projects::Projects,
    tray: tray_icon::TrayIcon,
    dashboard: dashboard::Dashboard,
    windows: windows::Windows,
    /// The limits of the accounts, and the card that shows them.
    rates: rates::Rates,
    stats: stats::Stats,
    usage_focus: FocusHandle,
    pulls: card::Pulls,
    form: Option<details::Form>,
    /// What is asked before something is thrown away.
    confirmation: Option<confirm::Confirmation>,
    /// What the removal that is asked about does with uncommitted changes, which the question names.
    discards: orcxide_core::Changes,
    care: ChatCare,
    /// What is shown instead of the terminals.
    overlay: Option<Overlay>,
    cleanup: Option<cleanup::Cleanup>,
    /// When worktrees are removed without being asked.
    rules: CleanupConfig,
    rounds: cleanup::Rounds,
    agents: AgentsConfig,
    /// Where agents are looked for; `PATH` when absent.
    agent_path: Option<OsString>,
    /// Where agents report, one file each; absent without a runtime directory.
    /// Where the settings of the agents are, which get the hooks.
    hook_places: Option<crate::agent_hooks::Places>,
    status_directory: Option<PathBuf>,
    requests: Option<std::os::unix::net::UnixListener>,
    /// What hooks run to report: orcxide itself.
    hook_program: String,
    /// Where the configuration of Claude Code is, to trust a workspace in it; none in tests.
    claude_home: Option<crate::folder_trust::ClaudeHome>,
    /// Where past sessions are read; absent without a home directory.
    session_roots: Option<Roots>,
    inbox: activity::Inbox,
    prefs: preferences::Prefs,
    formatters: BTreeMap<String, Vec<String>>,
    ai: source_ai::State,
    /// The files that are open in tabs, in the order of the tabs, and the one that was shown last.
    files: Vec<file_view::FileView>,
    code: code::Code,
    editing: editing::Editing,
    shown_file: Option<Id>,
    chat: Option<chat::Chat>,
    dictation: dictation::Dictation,
    artifacts: artifacts::Artifacts,
    /// The past sessions, as the sidebar lists them.
    past: Option<past::Past>,
    handing: Option<Box<handoff::Handing>>,
    /// What is being written into the terminal of an agent.
    writing: Option<Task<()>>,
    diff: diff::Review,
    emulator: emulator::Emulator,
    search: Option<search::Search>,
    skills: skills::Skills,
    quick: quick::Quick,
    project_form: Option<project_settings::Form>,
    settings: settings::Settings,
    guide: guide::Guide,
    plugin_market: plugin_market::PluginMarket,
    skill_roots: Option<SkillRoots>,
    tasks: tasks::Tasks,
    review: review::Review,
    /// The `gh` that is run for the window.
    gh_program: Vec<String>,
    glab_program: Vec<String>,
    /// The addresses and tokens of the forges.
    forge_vars: crate::github::hosted::Vars,
    automations: automations::Automations,
    checks: checks::Checks,
    browser: browser::Browser,
    panel: Option<panel::Panel>,
    autosave: bool,
    /// Diffs are shown in two columns.
    side_by_side: bool,
    /// Listens to the keys of the editor while Vim keys are on.
    vim: Option<Subscription>,
    /// Where `.ssh/config` is looked for.
    ssh_home: Option<PathBuf>,
    remotes: Vec<crate::remotes::Remote>,
    hosts: hosts::Hosts,
    explorer: explorer::Explorer,
    explorer_focus: FocusHandle,
    /// How what is deleted in the explorer goes to the trash.
    trash: explorer::operations::Trash,
    /// Notes on changed lines that were not sent yet, by the directory of the changes.
    notes: diff::Notes,
    /// How long a done agent is left running unseen.
    hibernation: hibernate::Hibernation,
    notifications: NotificationsConfig,
    programs: attention::Programs,
    attention: attention::Attention,
    cleanup_log: Option<PathBuf>,
    /// Where the keys go while the board is shown.
    overlay_focus: FocusHandle,
    list_focus: FocusHandle,
    notices: perf_notices::Notices,
    /// The workspaces that were shown, the last first.
    recent: Vec<PathBuf>,
    /// How `sh` opens the file `$1`.
    editor: &'static str,
    panes: HashMap<Id, Pane>,
    /// The tabs that can be brought back, the last closed at the end.
    closed: Vec<tabs::Closed>,
    switching: switching::Switching,
    renaming: Option<tabs::Rename>,
    /// Where the tab that is dragged over a group would go.
    drop_hint: tab_groups::DropHint,
    /// What a new pane runs; the login shell of the user when there is none.
    shell: Option<(String, Vec<String>)>,
    last_id: Id,
    font: FontConfig,
    terminal: TerminalConfig,
    backend: Backend,
}

/// Where the hooks of the agents are written, where they report, the program they call, and where their
/// conversations are. None of these for tests, which must neither change nor read what is of whoever runs them.
fn agent_places() -> (
    Option<crate::agent_hooks::Places>,
    Option<PathBuf>,
    String,
    Option<Roots>,
) {
    (
        crate::agent_hooks::Places::of_user().filter(|_| !cfg!(test)),
        runtime_directory()
            .filter(|_| !cfg!(test))
            .map(|runtime| runtime.path().join("status")),
        std::env::current_exe()
            .ok()
            .filter(|_| !cfg!(test))
            .map_or_else(|| "true".to_owned(), |p| p.to_string_lossy().into_owned()),
        Roots::of_user().filter(|_| !cfg!(test)),
    )
}

impl Workbench {
    /// [`Self::with`] and nothing to set up.
    #[cfg(test)]
    pub fn new(
        options: SpawnOptions,
        backend: Backend,
        font: FontConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::with(options, backend, font, window, cx, |_, _, _| {})
    }

    /// Bring back the window the daemon remembers, after `set_up`. Without one, or with a program to run, open a tab.
    pub fn with(
        options: SpawnOptions,
        backend: Backend,
        font: FontConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
        set_up: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
    ) -> Self {
        let saved = backend.load_layout();
        Self::build(saved.as_ref(), options, backend, font, window, cx, set_up)
    }

    /// A window with what `saved` names.
    fn build(
        saved: Option<&Saved>,
        options: SpawnOptions,
        backend: Backend,
        font: FontConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
        set_up: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
    ) -> Self {
        let (hook_places, status_directory, hook_program, session_roots) = agent_places();
        let this = Self {
            workspaces: vec![Workspace::empty(None)],
            active: 0,
            sidebar: sidebar::Sidebar::default(),
            kept: view::Kept::default(),
            bots: bots::Roster::default(),
            palette: None,
            usage: usage::Usage::default(),
            updates: updates::Updates::default(),
            projects: projects::Projects::default(),
            tray: tray_icon::TrayIcon::default(),
            dashboard: dashboard::Dashboard::default(),
            windows: windows::Windows::default(),
            rates: rates::Rates::default(),
            stats: stats::Stats::default(),
            usage_focus: cx.focus_handle(),
            pulls: card::Pulls::default(),
            form: None,
            confirmation: None,
            discards: orcxide_core::Changes::Keep,
            care: ChatCare::default(),
            overlay: None,
            side: None,
            cleanup: None,
            rules: CleanupConfig::off(),
            rounds: cleanup::Rounds::default(),
            agents: AgentsConfig::default(),
            agent_path: None,
            requests: None,
            hook_places,
            status_directory,
            hook_program,
            claude_home: crate::folder_trust::ClaudeHome::of_user(),
            session_roots,
            hibernation: hibernate::Hibernation::default(),
            inbox: activity::Inbox::default(),
            prefs: preferences::Prefs::default(),
            formatters: BTreeMap::new(),
            ai: source_ai::State::default(),
            files: Vec::new(),
            code: code::Code::default(),
            editing: editing::Editing::default(),
            shown_file: None,
            chat: None,
            dictation: dictation::Dictation::default(),
            artifacts: artifacts::Artifacts::default(),
            past: None,
            handing: None,
            writing: None,
            diff: diff::Review::default(),
            emulator: emulator::Emulator::default(),
            search: None,
            skills: skills::Skills::default(),
            quick: quick::Quick::default(),
            project_form: None,
            settings: settings::Settings::default(),
            guide: guide::Guide::default(),
            plugin_market: plugin_market::PluginMarket::default(),
            tasks: tasks::Tasks::default(),
            review: review::Review::default(),
            gh_program: crate::github::Gh::program(),
            glab_program: crate::github::Gh::glab_program(),
            forge_vars: Self::forge_variables(),
            automations: automations::Automations::default(),
            checks: checks::Checks::default(),
            browser: browser::Browser::default(),
            panel: None,
            autosave: false,
            side_by_side: false,
            vim: None,
            remotes: Vec::new(),
            hosts: hosts::Hosts::default(),
            ssh_home: std::env::home_dir().filter(|_| !cfg!(test)),
            skill_roots: SkillRoots::of_user().filter(|_| !cfg!(test)),
            explorer: explorer::Explorer::default(),
            explorer_focus: cx.focus_handle(),
            trash: explorer::operations::trash(),
            notes: diff::Notes::default(),
            notifications: NotificationsConfig::default(),
            programs: attention::Programs::default(),
            attention: attention::Attention::default(),
            cleanup_log: None,
            overlay_focus: cx.focus_handle(),
            list_focus: cx.focus_handle(),
            notices: perf_notices::Notices::default(),
            recent: Vec::new(),
            editor: EDITOR,
            panes: HashMap::new(),
            closed: Vec::new(),
            switching: switching::Switching::default(),
            renaming: None,
            drop_hint: tab_groups::DropHint::default(),
            shell: Self::shell_of_tests(),
            last_id: 0,
            font,
            terminal: TerminalConfig::default(),
            backend,
        };
        this.begin(set_up, saved, options, window, cx)
    }

    /// Open the tabs, read what is shown and keep watch.
    fn begin(
        mut self,
        set_up: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
        saved: Option<&Saved>,
        options: SpawnOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        set_up(&mut self, window, cx);
        // In a test nothing runs on its own that looks for browsers.
        if !cfg!(test) {
            Self::start_memory_saver(cx);
        }
        self.first_tabs(saved, options, window, cx);
        self.refresh(window, cx);
        self.watch(window, cx);
        self
    }

    /// Tests must not run the shell of whoever runs them, with its settings and its history.
    fn shell_of_tests() -> Option<(String, Vec<String>)> {
        cfg!(test).then(|| ("sh".to_owned(), Vec::new()))
    }

    /// The variables the forges are asked with. Tests must not see those of whoever runs them.
    fn forge_variables() -> crate::github::hosted::Vars {
        if cfg!(test) {
            crate::github::hosted::Vars::only([])
        } else {
            crate::github::hosted::Vars::default()
        }
    }

    /// What the window starts with: what is remembered, and else, or when a program is to be run, a tab.
    fn first_tabs(
        &mut self,
        saved: Option<&Saved>,
        options: SpawnOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.register_window(window, cx);
        if let Some(saved) = saved {
            self.rates.cooldowns.clone_from(&saved.cooldowns);
            self.restore(saved, window, cx);
        }
        // What is beside the main window has only what was in it.
        if self.is_secondary() {
            return;
        }
        if let Some(saved) = saved {
            self.reopen_windows(saved, cx);
        }
        self.recover_drafts(window, cx);
        // A workspace that came back with tabs of files only stays as it was.
        let nothing = self.workspace().tabs.is_empty() && self.files_here().next().is_none();
        if nothing || options.command.is_some() {
            // The first tab has the shell of the others: in tests, not that of whoever runs them.
            let command = options.command.or_else(|| self.local_shell());
            self.open_tab(SpawnOptions { command, ..options }, None, window, cx);
        }
    }

    /// What goes on beside the window as long as it is there.
    fn watch(&self, window: &Window, cx: &mut Context<Self>) {
        self.refresh(window, cx);
        Self::ask_before_closing(window, cx);
        Self::watch_usage(window, cx);
        Self::watch_agents(window, cx);
        Self::watch_packs(window, cx);
        cx.observe_keystrokes(|this, _, _, _| this.attention.input())
            .detach();
        cx.on_app_quit(|this, cx| {
            this.count_all_rest(cx);
            async {}
        })
        .detach();
        cx.on_release(|this, cx| this.count_all_rest(cx)).detach();
        cx.observe_self(|this, _| {
            this.note_automations_place();
            this.note_task_place();
        })
        .detach();
    }

    /// The window stays while something in it would be lost.
    fn ask_before_closing(window: &Window, cx: &Context<Self>) {
        let asked = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            asked
                .update(cx, |this, cx| {
                    this.tray.leaving = tray_icon::Leaving::No;
                    if this.is_secondary() {
                        // Its tabs go back to the main window, which closes it.
                        if this.may_close_window(window, cx) {
                            this.give_back(cx);
                        }
                        return false;
                    }
                    !this.close_to_tray(window, cx) && this.may_close_window(window, cx)
                })
                .unwrap_or(true)
        });
    }

    const fn next_id(&mut self) -> Id {
        self.last_id += 1;
        self.last_id
    }

    /// Give the panes, those that are open and those to come, the font and the settings of the terminal.
    pub fn set_terminal(
        &mut self,
        font: FontConfig,
        terminal: TerminalConfig,
        cx: &mut Context<Self>,
    ) {
        if self.font == font && self.terminal == terminal {
            return;
        }
        for pane in self.panes.values() {
            let (font, terminal) = (font.clone(), terminal.clone());
            pane.view
                .update(cx, |view, cx| view.configure(font, terminal, cx));
        }
        (self.font, self.terminal) = (font, terminal);
    }

    fn add_pane(
        &mut self,
        opened: io::Result<Opened>,
        session: Option<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Id {
        let id = self.next_id();
        self.put_pane(id, opened, session, window, cx);
        id
    }

    /// Show the terminal that was opened as the pane `id`.
    fn put_pane(
        &mut self,
        id: Id,
        opened: io::Result<Opened>,
        session: Option<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let font = self.font.clone();
        let terminal = self.terminal.clone();
        let workbench = cx.weak_entity();
        let view = cx.new(|cx| {
            let mut view = TerminalView::new(opened, font.clone(), window, cx);
            view.configure(font, terminal, cx);
            view.menu_known = Some(Self::pane_facts(workbench.clone(), id));
            view.menu_extra = Some(Self::quick_pane_menu(workbench));
            view.web_links = WebLinks::Window;
            view
        });
        let events = cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
            this.pane_event(id, event.clone(), window, cx);
        });
        self.panes.insert(
            id,
            Pane {
                view,
                session,
                status_file: None,
                status: None,
                since: None,
                recognised: None,
                typed_there: None,
                banner: None,
                title: None,
                conversation: None,
                born: None,
                hibernated: None,
                _events: events,
            },
        );
    }

    /// Start a program in a new pane, where the program of the pane `beside` is.
    fn open_pane(
        &mut self,
        mut options: SpawnOptions,
        beside: Option<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Id {
        let beside = beside.and_then(|id| self.panes.get(&id));
        if options.working_directory.is_none() {
            options.working_directory = beside
                .and_then(|pane| pane.view.read(cx).working_directory())
                .or_else(|| {
                    let path = self.workspace().path.as_deref();
                    path.map(|path| self.start_directory(path))
                })
                .or_else(|| std::env::current_dir().ok());
        }
        let beside = beside.and_then(|pane| pane.session);
        let status_file = self.report_from(&mut options);
        self.refuse_pictures(&mut options);
        self.keep_history(&mut options);
        limit(&mut options, self.terminal.max_terminals);
        // Without a daemon nothing else counts them.
        let full = match self.backend {
            Backend::Local(_) => reached(&mut options, self.panes.len()),
            Backend::Daemon(_) => None,
        };
        let born = full.is_none().then(|| options.clone());
        let (opened, session) = if let Some(most) = full {
            (Err(std::io::Error::other(said_full(most))), None)
        } else {
            self.backend.spawn(options, beside)
        };
        let pane = self.add_pane(opened, session, window, cx);
        if let Some(added) = self.panes.get_mut(&pane) {
            added.status_file = status_file;
            added.born = born;
        }
        pane
    }

    /// Without inline images, a process takes no picture sequences, wherever it runs.
    fn refuse_pictures(&self, options: &mut SpawnOptions) {
        if !self.terminal.inline_images {
            options
                .environment
                .push((IMAGES_VARIABLE.to_owned(), "0".to_owned()));
        }
    }

    /// Tell the terminals which workspace they are of; those of the floating terminal are of none.
    fn name_picture_folders(&self, cx: &App) {
        let view = |id: &Id| self.panes.get(id).map(|pane| pane.view.read(cx));
        for workspace in &self.workspaces {
            let panes = workspace.tabs.iter().flat_map(|tab| tab.layout.panes());
            for pane in panes.filter_map(|id| view(&id)) {
                pane.name_picture_folder(workspace.path.as_deref());
            }
        }
        for pane in self.floating_panes().iter().filter_map(view) {
            pane.name_picture_folder(None);
        }
    }

    fn workspace(&self) -> &Workspace {
        &self.workspaces[self.active]
    }

    fn workspace_mut(&mut self) -> &mut Workspace {
        &mut self.workspaces[self.active]
    }

    fn tab(&self) -> Option<&Tab> {
        let workspace = self.workspace();
        workspace.tabs.get(workspace.current)
    }

    fn tab_mut(&mut self) -> Option<&mut Tab> {
        let workspace = self.workspace_mut();
        workspace.tabs.get_mut(workspace.current)
    }

    /// The place of the workspace of a path, made when there is none.
    fn workspace_of(&mut self, path: Option<PathBuf>) -> usize {
        if let Some(index) = self.workspaces.iter().position(|w| w.path == path) {
            return index;
        }
        self.workspaces.push(Workspace::empty(path));
        self.workspaces.len() - 1
    }

    /// Show a workspace, with a shell when it has none yet.
    fn show_workspace(
        &mut self,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(there) = &path
            && self.show_elsewhere(there.clone(), cx)
        {
            return;
        }
        self.enter_workspace(path);
        if self.workspace().tabs.is_empty() {
            let shell = self.new_shell();
            // Looking at a workspace is not something that happens in it: the list must not move under the pointer.
            let stirred = self.workspace().stirred;
            self.open_tab(shell, None, window, cx);
            self.workspace_mut().stirred = stirred;
        } else {
            // Back to what the focused group showed.
            if std::mem::take(&mut self.workspace_mut().unseen)
                || self.workspace().groups.is_split()
            {
                self.bring_focused_forward();
            }
            self.focus_active(window, cx);
        }
        self.follow_active_lines(cx);
        self.refresh_side(window, cx);
        self.ready_views(window, cx);
    }

    /// Make a workspace the one that is shown, whatever it holds.
    fn enter_workspace(&mut self, path: Option<PathBuf>) {
        let now = now();
        self.workspace_mut().used = Some(now);
        if let Some(left) = self.workspace().path.clone() {
            self.recent.retain(|p| *p != left);
            self.recent.insert(0, left.clone());
            if self.switching.history.0.is_empty() {
                self.record_visit(Visit::Workspace(left));
            }
        }
        if let Some(entered) = &path {
            self.record_visit(Visit::Workspace(entered.clone()));
        }
        self.overlay = None;
        self.cleanup = None;
        self.sidebar.pending_shown = None;
        self.sidebar.reveal();
        self.active = self.workspace_of(path);
        self.workspace_mut().used = Some(now);
    }

    /// Put what is shown now at the end of the history, in place of what lay ahead.
    fn record_visit(&mut self, visit: Visit) {
        let (shown, at) = &mut self.switching.history;
        if shown.get(*at) != Some(&visit) {
            shown.truncate(*at + 1);
            shown.push(visit);
            *at = shown.len() - 1;
        }
    }

    /// Record a page that the history goes to, after the workspace it was opened from.
    fn record_page(&mut self, page: Overlay) {
        if !matches!(
            page,
            Overlay::Tasks
                | Overlay::Automations
                | Overlay::Artifacts
                | Overlay::Skills
                | Overlay::StartPage
        ) {
            return;
        }
        if self.switching.history.0.is_empty()
            && let Some(path) = self.workspace().path.clone()
        {
            self.record_visit(Visit::Workspace(path));
        }
        self.record_visit(Visit::Page(page));
    }

    /// A page that is closed is left behind: Back goes on from what came before it.
    fn rewind_page(&mut self, page: Overlay) {
        let (shown, at) = &mut self.switching.history;
        while *at > 0 && shown.get(*at).is_some_and(|visit| visit.is_on(page)) {
            *at -= 1;
        }
    }

    /// Whether there is a workspace or a page that was shown `step` places away from this one.
    fn can_go(&self, step: isize) -> bool {
        let (shown, at) = &self.switching.history;
        at.checked_add_signed(step)
            .is_some_and(|to| to < shown.len())
    }

    /// Go back, with -1, or forward among the workspaces and pages that were shown.
    fn go(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_go(step) {
            return;
        }
        self.switching.history.1 = self.switching.history.1.saturating_add_signed(step);
        match self
            .switching
            .history
            .0
            .get(self.switching.history.1)
            .cloned()
        {
            Some(Visit::Workspace(path)) => self.show_workspace(Some(path), window, cx),
            Some(Visit::Page(page)) if self.overlay != Some(page) => match page {
                Overlay::Tasks => self.toggle_tasks(window, cx),
                Overlay::Automations => self.toggle_automations(window, cx),
                Overlay::Artifacts => self.toggle_artifacts(window, cx),
                Overlay::Skills => self.toggle_skills(window, cx),
                Overlay::StartPage => self.open_start_page(window, cx),
                _ => {}
            },
            // Back from a place on the page to its list.
            Some(Visit::Page(Overlay::Automations)) => {
                self.show_automations_place(None, window, cx);
            }
            Some(Visit::Runs(place)) => self.show_automations_place(Some(*place), window, cx),
            // Back from what was open on the Tasks page to its list.
            Some(Visit::Page(Overlay::Tasks)) => self.show_task_place(None, window, cx),
            Some(Visit::Task(place)) => self.show_task_place(Some(*place), window, cx),
            _ => {}
        }
        cx.notify();
    }

    /// How long ago the workspace of `path` was last shown, as `5m`.
    fn age_of(&self, path: &std::path::Path) -> Option<String> {
        if self.workspace().path.as_deref() == Some(path) {
            return Some(tr("now").to_owned());
        }
        let used = self
            .workspaces
            .iter()
            .find(|w| w.path.as_deref() == Some(path))?
            .used?;
        Some(age(now().saturating_sub(used)))
    }

    /// A tab as the layout keeps it: by the sessions of its panes. Nothing for one that has none. `splits` numbers
    /// the splits of all the tabs.
    fn saved_tab(&self, tab: &Tab, splits: &mut Id) -> Option<SavedTab> {
        let session = |pane: Id| self.panes.get(&pane).and_then(|pane| pane.session);
        let layout = tab.layout.renumbered(&mut |pane| session(pane), &mut || {
            *splits += 1;
            *splits
        })?;
        Some(SavedTab {
            title: tab.name.clone(),
            custom_title: tab.custom_title.clone(),
            host: tab.host.clone(),
            status_file: tab.status_file.clone(),
            agent: tab.agent.clone(),
            pane_status: tab
                .layout
                .panes()
                .into_iter()
                .filter_map(|pane| {
                    let file = self.panes.get(&pane)?.status_file.clone()?;
                    Some((session(pane)?, file))
                })
                .collect(),
            pane_titles: self.titles_to_save(&tab.layout),
            queued: self.queues_to_save(&tab.layout),
            drafts: self.message_drafts_to_save(&tab.layout),
            layout,
            active: session(tab.active).unwrap_or_default(),
            zoomed: tab.zoomed,
            pinned: tab.pinned,
            color: tab.color.clone(),
            cleared: tab.cleared,
            working: tab.status == Some(Status::Working),
            chat: self.chat_pane_of(tab).and_then(session),
            resting: tab.resting.clone(),
            hibernated: self.hibernated_to_save(tab),
            chat_name: tab.chat_name.clone(),
            to_resume: tab.to_resume,
        })
    }

    /// Tell the daemon what the window looks like now.
    fn remember(&self) {
        let session = |pane: Id| self.panes.get(&pane).and_then(|pane| pane.session);
        let mut splits = 0;
        let workspaces = self
            .workspaces
            .iter()
            .map(|workspace| SavedWorkspace {
                path: workspace.path.clone(),
                used: workspace.used,
                stirred: workspace.stirred,
                asleep: workspace.asleep.clone(),
                current: workspace.current,
                files: self.saved_files(workspace.path.as_deref()),
                groups: workspace
                    .groups
                    .saved(|item| self.saved_item(workspace, item)),
                tabs: workspace
                    .tabs
                    .iter()
                    .filter_map(|tab| self.saved_tab(tab, &mut splits))
                    .collect(),
            })
            .collect();
        let mine = Saved {
            cooldowns: self.rates.cooling_still(),
            workspaces,
            active: self.active,
            browser: self.saved_browser(),
            floating: self.prefs.floating.saved(session, |id| {
                let file = self.files.iter().find(|file| file.id == id)?;
                Some(SavedFile {
                    path: file.path.clone(),
                    preview: false,
                    pinned: false,
                    untitled: file.untitled,
                })
            }),
            windows: Vec::new(),
        };
        if let Some(mut whole) = self.with_the_others(mine) {
            // After Quit Completely the terminals that were ended do not come back.
            if self.tray.leaving == (tray_icon::Leaving::Gone { stop: true }) {
                whole.forget_terminals();
            }
            self.backend.save_layout(&whole);
        }
    }

    fn open_tab(
        &mut self,
        options: SpawnOptions,
        beside: Option<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pane = self.open_pane(options, beside, window, cx);
        let tab = self.tab_of_pane(pane);
        let workspace = self.workspace_mut();
        workspace.stirred = Some(now());
        workspace.tabs.push(tab);
        let index = workspace.tabs.len() - 1;
        self.show_tab(index, window, cx);
    }

    /// A new tab that holds `pane` alone.
    const fn tab_of_pane(&mut self, pane: Id) -> Tab {
        Tab {
            id: self.next_id(),
            status_file: None,
            status: None,
            unread: false,
            agent: None,
            idle_since: None,
            resting: None,
            to_resume: false,
            name: None,
            custom_title: None,
            chat_name: None,
            host: None,
            layout: Node::Pane(pane),
            active: pane,
            zoomed: false,
            pinned: false,
            color: None,
            cleared: None,
        }
    }

    /// The program of a new terminal of this machine: the chosen shell, or else that of the user.
    fn local_shell(&self) -> Option<(String, Vec<String>)> {
        Some(self.terminal.shell.trim())
            .filter(|shell| !shell.is_empty())
            .map(|shell| {
                let arguments = self.terminal.shell_args.clone();
                (
                    shell.to_owned(),
                    arguments.unwrap_or_else(|| vec!["-l".to_owned()]),
                )
            })
            .or_else(|| self.shell.clone())
    }

    fn new_shell(&self) -> SpawnOptions {
        // The chosen shell is a program of this machine.
        let there = self.tab().is_some_and(|tab| tab.host.is_some());
        let command = if there {
            self.shell.clone()
        } else {
            self.local_shell()
        };
        SpawnOptions {
            command,
            ..SpawnOptions::default()
        }
    }

    fn tab_title(&self, tab: &Tab, index: usize, cx: &App) -> String {
        let made = self
            .agents
            .name_tabs
            .then(|| self.inbox.titles.get(&tab.id));
        let home = self.bots.pinned_homes.contains(&tab.id);
        tab.custom_title
            .clone()
            .or_else(|| home.then(|| tr("Home").to_owned()))
            .or_else(|| tab.chat_name.clone())
            .or_else(|| made.flatten().cloned())
            .or_else(|| tab.name.clone())
            .or_else(|| self.recognised_name(tab))
            .or_else(|| {
                self.panes
                    .get(&tab.active)
                    .map(|pane| pane.view.read(cx).title().to_owned())
                    .filter(|title| !title.is_empty())
            })
            .unwrap_or_else(|| trf("Terminal {}", &[&(index + 1).to_string()]))
    }

    pub fn set_formatters(&mut self, formatters: BTreeMap<String, Vec<String>>) {
        self.formatters = formatters;
    }

    pub fn set_hosts(
        &mut self,
        targets: Vec<crate::ssh_target::SshTarget>,
        remotes: Vec<crate::remotes::Remote>,
    ) {
        self.hosts.targets = targets;
        self.remotes = remotes;
        // What is read of a project that left the list goes with it.
        let listed = self.remotes.clone();
        self.close_host_view(|remote, _| !listed.contains(remote));
    }

    pub const fn set_tabs(&mut self, tabs: TabsConfig) {
        self.switching.close_pinned_unasked = !tabs.confirm_close_pinned;
        self.switching.no_preview = !tabs.preview_tabs;
        self.switching.sequential = matches!(tabs.ctrl_tab_order, TabOrder::Sequential);
    }

    pub const fn set_task_sources(&mut self, sources: TasksConfig) {
        self.settings.integrations.sources = sources;
    }

    pub const fn set_autosave(&mut self, autosave: bool) {
        self.autosave = autosave;
    }

    pub fn set_drafts(&mut self, drafts: DraftsConfig) {
        self.ai.drafts = drafts;
    }

    /// The name of what takes the place of the terminals.
    #[cfg(test)]
    fn shown_overlay(&self) -> Option<String> {
        self.overlay.map(|overlay| format!("{overlay:?}"))
    }

    fn toggle_overlay(&mut self, overlay: Overlay) {
        self.prefs.floating.blur();
        self.overlay = (self.overlay != Some(overlay)).then_some(overlay);
        if self.overlay.is_some() {
            self.record_page(overlay);
        } else {
            self.rewind_page(overlay);
        }
    }

    fn active_pane(&self) -> Option<Id> {
        self.tab().map(|tab| tab.active)
    }

    fn open_shell_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (shell, beside) = (self.new_shell(), self.active_pane());
        self.open_tab(shell, beside, window, cx);
    }

    fn active_view(&self) -> Option<&Entity<TerminalView>> {
        let tab = self.tab()?;
        self.panes.get(&tab.active).map(|pane| &pane.view)
    }

    fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.wake_shown(window, cx);
        self.prune_chats(cx);
        self.sync_groups();
        self.mark_host_panes(cx);
        self.ready_unread(window, cx);
        self.drop_dashboard_under_a_page();
        // What is asked keeps the keys until it is answered.
        if self.focus_question(window, cx)
            || self.focus_confirmation(window, cx)
            || self.focus_review(window, cx)
            || self.focus_host_form(window, cx)
            || self.focus_quick_form(window, cx)
            || self.focus_launch_picker(window, cx)
            || self.focus_account_form(window, cx)
            || self.focus_mcp_form(window, cx)
            || self.focus_next(window, cx)
        {
        } else if self.prefs.floating.has_keys() {
            self.focus_floating(window, cx);
        } else if let Some(board) = self.dashboard_drawer() {
            board.focus_handle(cx).focus(window, cx);
        } else if let Some(chat) = self.chat.as_ref().filter(|chat| {
            self.overlay == Some(Overlay::Chat) && self.active_pane() == Some(chat.pane)
        }) {
            let input = chat.composer.input.clone();
            input.update(cx, |input, cx| input.focus(window, cx));
        } else if self.overlay == Some(Overlay::File) {
            self.focus_file(window, cx);
        } else if self.overlay == Some(Overlay::Search) {
            self.focus_search(window, cx);
        } else if self.overlay == Some(Overlay::Settings) {
            self.focus_settings(window, cx);
        } else if self.overlay.is_some_and(|o| o != Overlay::Chat)
            || self.cleanup.is_some()
            || self.nothing_here()
        {
            self.overlay_focus.focus(window, cx);
        } else if let Some(view) = self.active_view() {
            let view = view.clone();
            view.update(cx, |view, cx| view.focus(window, cx));
        } else {
            self.focus_file(window, cx);
        }
        self.note_shown_tab();
        self.name_window(window, cx);
        self.remember();
        cx.notify();
    }

    fn name_window(&self, window: &mut Window, cx: &App) {
        let title = self.active_view().map(|view| view.read(cx).title());
        window.set_window_title(title.filter(|t| !t.is_empty()).unwrap_or("orcxide"));
    }

    fn show_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // A tab that is chosen is to be seen.
        self.overlay = None;
        self.cleanup = None;
        self.workspace_mut().current = index;
        if let Some(tab) = self.tab_mut() {
            tab.unread = false;
        }
        self.focus_active(window, cx);
    }

    /// The next or the previous of the tabs of the focused group.
    fn step_tab(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.strip_items();
        let at = self
            .front_item()
            .or_else(|| self.tab().map(|tab| Item::Terminal(tab.id)))
            .and_then(|front| items.iter().position(|&item| item == front));
        if let Some(&item) = items.get(around(at.unwrap_or(0), step, items.len())) {
            self.go_to_item(item, window, cx);
        }
    }

    /// The file for the middle of the window: the shown one of this workspace, or else its first.
    fn shown_here(&self) -> Option<Id> {
        self.file()
            .or_else(|| self.files_here().next())
            .map(|file| file.id)
    }

    /// Whether a file is in front while a terminal stands in another group: its keys are not for that one.
    fn terminal_elsewhere(&self) -> bool {
        let other = matches!(
            self.overlay,
            Some(
                Overlay::File
                    | Overlay::Diff
                    | Overlay::Graph
                    | Overlay::Browser
                    | Overlay::Emulator
            )
        );
        other && self.workspace().groups.is_split()
    }

    fn split(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal_elsewhere() || self.nothing_here() {
            return;
        }
        let shell = self.new_shell();
        self.split_with(shell, direction, window, cx);
    }

    /// [`Self::split`], with what runs in the new pane.
    fn split_with(
        &mut self,
        options: SpawnOptions,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let beside = self.active_pane();
        let pane = self.open_pane(options, beside, window, cx);
        let split = self.next_id();
        let Some(tab) = self.tab_mut() else {
            return;
        };
        tab.layout.split(tab.active, direction, pane, split);
        tab.active = pane;
        tab.zoomed = false;
        if self.terminal.equalize_splits {
            self.equalize_panes(pane, window, cx);
            self.splits_equalized(cx);
        }
        self.move_split(pane, direction, false, 1.0, cx);
        self.focus_active(window, cx);
    }

    fn step_pane(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal_elsewhere() {
            cx.propagate();
            return;
        }
        let Some(tab) = self.tab_mut() else {
            return;
        };
        let panes = tab.layout.panes();
        // With nowhere to go, the terminal gets the key: Ctrl+[ is its Escape.
        if panes.len() < 2 {
            cx.propagate();
            return;
        }
        let at = panes.iter().position(|id| *id == tab.active).unwrap_or(0);
        tab.active = panes[around(at, step, panes.len())];
        self.focus_active(window, cx);
    }

    /// Take a pane away, with its tab when it was the last one there, and the window when that was the last tab of
    /// all workspaces.
    fn close_pane(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        if self.drop_floating(id, window, cx) {
            return;
        }
        let found = self.workspaces.iter().enumerate().find_map(|(at, w)| {
            let index = w
                .tabs
                .iter()
                .position(|tab| tab.layout.panes().contains(&id))?;
            Some((at, index))
        });
        let Some((at, index)) = found else {
            return;
        };
        if let Some(pane) = self.panes.remove(&id) {
            pane.view.update(cx, |view, _| view.close());
            // Its file is of no use any more.
            if let Some(file) = &pane.status_file {
                let _ = std::fs::remove_file(file);
                chat::forget(file);
            }
        }
        let workspace = &mut self.workspaces[at];
        let mut tab = workspace.tabs.remove(index);
        // The file of a tab that goes is of no use any more, also that of an agent that is not in its pane.
        if tab.layout.panes().len() == 1
            && let Some(file) = &tab.status_file
        {
            let _ = std::fs::remove_file(file);
        }
        let place = tab
            .layout
            .panes()
            .iter()
            .position(|p| *p == id)
            .unwrap_or(0);
        if let Some(layout) = tab.layout.clone().without(id) {
            // The neighbor that takes the room of the pane uncovers it from the edge where it closed.
            let closed = split_motion::place_of(&tab.layout, id);
            if tab.active == id {
                let panes = layout.panes();
                tab.active = panes[place.saturating_sub(1).min(panes.len() - 1)];
                tab.zoomed = false;
            }
            tab.layout = layout;
            let (beside, zoomed) = (tab.active, tab.zoomed);
            workspace.tabs.insert(index, tab);
            if self.terminal.equalize_splits {
                self.equalize_in(at, beside);
                self.splits_equalized(cx);
            }
            if let Some((direction, first)) = closed
                && !zoomed
            {
                self.move_split(beside, direction, !first, 0.5, cx);
            }
        } else if index < workspace.current || workspace.current == workspace.tabs.len() {
            workspace.current = workspace.current.saturating_sub(1);
        }
        // The neighbor in its group takes the place of a tab that went.
        self.sync_groups();
        // The main window stays when the last tab of what it shows goes, on its landing page, as in Orca.
        if !self.is_secondary() && self.nothing_here() {
            if at == self.active {
                self.overlay = None;
                self.refresh_side(window, cx);
            }
            self.focus_active(window, cx);
            return;
        }
        // Where files are open, their tabs stay.
        if self.workspace().tabs.is_empty()
            && self.files_here().next().is_none()
            && let Some(other) = self.workspaces.iter().position(|w| !w.tabs.is_empty())
        {
            self.active = other;
        }
        if self.tab().is_some() {
            self.focus_active(window, cx);
            return;
        }
        self.remember();
        let terminals = self.workspaces.iter().any(|w| !w.tabs.is_empty());
        if !terminals && self.files.is_empty() && self.is_secondary() {
            // The tab of the diffs, the graph or the browser keeps the window.
            if self.is_empty_window() {
                self.leave(window, cx);
            } else {
                self.bring_focused_forward();
                self.ready_views(window, cx);
            }
            return;
        }
        if !terminals && !self.unsaved_files(cx).is_empty() {
            // The program of the last terminal ended by itself: the window stays for the files.
            self.ask_unsaved(Vec::new(), window, cx);
        } else if let Some(id) = self.shown_here() {
            self.show_file_tab(id, window, cx);
        } else if let Some(file) = self.files.first() {
            let (id, workspace) = (file.id, file.workspace.clone());
            self.active = self.workspace_of(workspace);
            self.show_file_tab(id, window, cx);
        } else {
            window.remove_window();
        }
    }

    /// Close the pane of a program that ended, unless it ended before anything was done with it: then what it said
    /// stays to be read.
    fn pane_ended(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let split = self
            .workspaces
            .iter()
            .flat_map(|workspace| &workspace.tabs)
            .any(|tab| {
                let panes = tab.layout.panes();
                panes.len() > 1 && panes.contains(&id)
            });
        let kept = self.panes.get(&id).is_some_and(|pane| {
            let view = pane.view.read(cx);
            // Beside other panes only one that never said a word stays.
            pane.born.is_some()
                && !view.typed()
                && (!split || view.retained_text().trim().is_empty())
        });
        if !kept {
            self.hand_over_closed(id);
            self.close_pane(id, window, cx);
            return;
        }
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.status = None;
            pane.since = None;
            pane.recognised = None;
            pane.view.update(cx, TerminalView::keep_ended);
        }
        cx.notify();
    }

    /// Start the program of the pane `id` again, in its place.
    fn restart_pane(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(old) = self.panes.get(&id) else {
            return;
        };
        let Some(options) = old.born.clone() else {
            return;
        };
        let (title, status_file) = (old.title.clone(), old.status_file.clone());
        old.view.clone().update(cx, |view, _| view.close());
        let (opened, session) = self.backend.spawn(options.clone(), None);
        self.put_pane(id, opened, session, window, cx);
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.title = title;
            pane.status_file = status_file;
            pane.born = Some(options);
        }
        self.focus_active(window, cx);
    }

    /// An agent whose hooks cannot write here said its state through its terminal.
    fn told(&mut self, pane: Id, state: &str, window: &mut Window, cx: &mut Context<Self>) {
        let file = self
            .panes
            .get(&pane)
            .and_then(|pane| pane.status_file.clone());
        let Some(file) = file else {
            return;
        };
        // What its hooks say comes this way where they cannot write here.
        let _ = crate::status::heard_hook(&file);
        // A state that is not one is not written.
        if crate::status::report(&file, &[state.to_owned()]).is_ok() {
            self.read_statuses(window, cx);
        }
    }

    fn pane_event(
        &mut self,
        id: Id,
        event: PaneEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            PaneEvent::Exited => self.pane_ended(id, window, cx),
            PaneEvent::Restart => self.restart_pane(id, window, cx),
            PaneEvent::Bell => self.rung(id, window, cx),
            PaneEvent::Entered => self.owner_entered(id, cx),
            PaneEvent::CopyBlocked => self.clipboard_write_blocked(cx),
            PaneEvent::PullLink(link) => self.pull_link_shown(id, link, window, cx),
            PaneEvent::AddToChat(selected) => {
                if let Some(pane) = self.panes.get(&id) {
                    let title = pane.view.read(cx).title();
                    let title = if title.is_empty() { "Terminal" } else { title };
                    let text = add_to_chat::terminal_reference(title, &selected);
                    self.add_to_chat(&text, window, cx);
                }
            }
            PaneEvent::Told(state) => self.told(id, &state, window, cx),
            PaneEvent::Program(state, msg) => {
                self.program_said(id, state, msg.as_deref(), window, cx);
            }
            PaneEvent::ProgramPart {
                id: part,
                state,
                label,
            } => self.program_part(id, &part, state, &label, cx),
            PaneEvent::AgentReport(json) => self.agent_reported(id, &json, window, cx),
            PaneEvent::ProgramEnded => self.program_ended(id, window, cx),
            PaneEvent::Conversation(path) => self.told_conversation(id, &path, window, cx),
            PaneEvent::Hook(said) => self.told_hook(id, &said, window, cx),
            PaneEvent::OpenTerminal(handle) => self.open_terminal_of(&handle, window, cx),
            PaneEvent::OpenTask(id) => self.open_task_terminal(&id, window, cx),
            PaneEvent::OpenLink { url, shift } => {
                self.open_terminal_link(url, shift, window, cx);
            }
            PaneEvent::OpenLinkIn { url, in_app } => {
                self.open_link_in(url, in_app, window, cx);
            }
            PaneEvent::LinkShown(address) => self.preview_terminal_link(id, &address, cx),
            PaneEvent::LinkSettings => {
                self.open_settings_at(settings::Section::Browser, window, cx);
            }
            PaneEvent::OpenFile { path, line, column } => {
                if path.is_dir() {
                    self.show_in_explorer(&path, window, cx);
                } else {
                    self.view_file_at(&path, line, column, window, cx);
                }
            }
            PaneEvent::Split(direction) => {
                if let Some(tab) = self.tab_mut()
                    && tab.layout.panes().contains(&id)
                {
                    tab.active = id;
                    self.split(direction, window, cx);
                }
            }
            PaneEvent::Close => self.request_close(vec![id], window, cx),
            PaneEvent::Ask(asked) => self.pane_asked(id, asked, window, cx),
            PaneEvent::TitleChanged => {
                self.keep_conversation_name(id, cx);
                self.read_title(id, window, cx);
                self.name_window(window, cx);
                cx.notify();
            }
            PaneEvent::Hovered => self.pane_hovered(id, window, cx),
            PaneEvent::Focused => {
                if let Some(tab) = self.tab_mut()
                    && tab.layout.panes().contains(&id)
                {
                    tab.active = id;
                    self.name_window(window, cx);
                    self.remember();
                    cx.notify();
                }
            }
        }
    }

    fn tree(&self, node: &Node, cx: &Context<Self>) -> AnyElement {
        match node {
            Node::Pane(id) => self
                .pane_frame(*id, cx)
                .relative()
                .map(|frame| self.pane_drop(frame, *id, cx))
                .when(self.dimmed(*id), |pane| {
                    pane.opacity(self.terminal.inactive_pane_opacity.clamp(0.0, 1.0))
                })
                .child(self.pane_header(*id, cx))
                .children(self.worker_banner(*id, cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .children(self.chat_in(*id).map_or_else(
                            || {
                                let pane = self.panes.get(id)?;
                                Some(pane.view.clone().into_any_element())
                            },
                            |chat| Some(self.filled(self.chat_view(chat, cx), cx)),
                        )),
                )
                .children(self.split_cover(*id, cx))
                .into_any_element(),
            Node::Split {
                id,
                direction,
                children,
                sizes,
            } => {
                let split = *id;
                let direction = *direction;
                let group = match direction {
                    Direction::Right => h_resizable(("split", split)),
                    Direction::Down => v_resizable(("split", split)),
                }
                .with_handle_appearance(self.divider(direction, cx));
                let line = pane_look::thickness(&self.terminal);
                let workbench = cx.weak_entity();
                group
                    .on_resize(move |state, _, cx| {
                        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                        let sizes: Vec<u32> = state
                            .read(cx)
                            .sizes()
                            .iter()
                            .map(|size| size.as_f32().round() as u32)
                            .collect();
                        // The window is gone only when nothing is left to remember.
                        let _ = workbench.update(cx, |this, _| this.resized(split, &sizes));
                    })
                    .children(children.iter().enumerate().map(|(at, child)| {
                        // The line has room of its own before every panel but the first.
                        let panel = resizable_panel()
                            .when(at > 0 && direction == Direction::Right, |p| p.pl(line))
                            .when(at > 0 && direction == Direction::Down, |p| p.pt(line))
                            .child(self.tree(child, cx));
                        match sizes.get(at) {
                            #[allow(clippy::cast_precision_loss)]
                            Some(&size) => panel.size(px(size as f32)),
                            None => panel,
                        }
                    }))
                    .into_any_element()
            }
        }
    }

    fn resized(&mut self, split: Id, sizes: &[u32]) {
        let tabs = &mut self.workspace_mut().tabs;
        if tabs.iter_mut().any(|tab| tab.layout.resize(split, sizes)) {
            self.remember();
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// A time that has passed, in its largest unit.
pub fn age(seconds: u64) -> String {
    match seconds {
        0..60 => tr("now").to_owned(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86400),
    }
}

/// `step` places from `at`, going around a ring of `len`.
const fn around(at: usize, step: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    (at + step.rem_euclid(len.cast_signed()).cast_unsigned()) % len
}

impl Workbench {
    /// What is under the tab bar: the terminals of the tab, or what takes their place.
    /// `content` over the colour of the terminals, which a see-through window would not have under it.
    fn filled(&self, content: AnyElement, cx: &Context<Self>) -> AnyElement {
        if !crate::look::see_through(cx) {
            return content;
        }
        let palette = crate::terminal_view::shown_palette(&self.terminal, cx);
        div()
            .size_full()
            .bg(rgb(palette.background().to_u32()))
            .child(content)
            .into_any_element()
    }

    fn middle(&self, terminals: Option<AnyElement>, cx: &Context<Self>) -> AnyElement {
        // Terminals fill themselves; whatever stands in their place does not.
        let in_front = terminals.is_some()
            && self.cleanup.is_none()
            && match self.overlay {
                Some(Overlay::File) => self.file().is_none(),
                None
                | Some(
                    Overlay::Chat
                    | Overlay::Guide
                    | Overlay::SetupGuide
                    | Overlay::FeatureTour
                    | Overlay::StartPage,
                ) => true,
                Some(_) => false,
            };
        let content = self.page_or_terminals(terminals, cx);
        if in_front {
            content
        } else {
            self.filled(content, cx)
        }
    }

    fn page_or_terminals(&self, terminals: Option<AnyElement>, cx: &Context<Self>) -> AnyElement {
        if let Some(cleanup) = self.cleanup(cx) {
            return cleanup.into_any_element();
        }
        match self.overlay {
            Some(Overlay::Board) => self.board(cx).into_any_element(),
            Some(Overlay::Activity) => self.activity(cx).into_any_element(),
            Some(Overlay::Diff) => self.diff_view(true, cx).into_any_element(),
            Some(Overlay::Graph) => self.graph_view(cx),
            Some(Overlay::Emulator) => self.emulator_view(cx),
            Some(Overlay::Search) => self.search_view(cx),
            Some(Overlay::Skills) => self.skills_view(cx),
            Some(Overlay::Artifacts) => self.artifacts_view(cx),
            Some(Overlay::Settings) => self.settings_view(cx),
            Some(Overlay::Tasks) => self.tasks_view(cx),
            Some(Overlay::Automations) => self.automations_view(cx),
            Some(Overlay::Browser) => self.browser_view(true, cx),
            Some(Overlay::Panel) => self.panel_view(cx),
            Some(Overlay::Host) => self.host_view(cx),
            Some(Overlay::Group) => self.group_view(self.bots.room.id, cx),
            Some(Overlay::File) if self.file().is_some() => self.file_view(cx),
            // With nothing open here, the landing page.
            _ if terminals.is_none() && self.nothing_here() => self.landing(cx),
            // Without terminals, the file that is left.
            None if terminals.is_none() => self.file_view(cx),
            // The guide is a dialog over the terminals.
            Some(
                Overlay::Chat
                | Overlay::Guide
                | Overlay::SetupGuide
                | Overlay::FeatureTour
                | Overlay::StartPage
                | Overlay::File,
            )
            | None => div().size_full().children(terminals).into_any_element(),
        }
    }
}

impl Workbench {
    /// The actions that open a tab or go from one to another.
    fn tab_actions(root: Div, cx: &Context<Self>) -> Div {
        Self::switching_actions(root, cx)
            .on_action(cx.listener(|this, _: &NewTab, window, cx| {
                // On the landing page no workspace is chosen to open it in.
                if !this.nothing_here() {
                    this.open_shell_tab(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ReopenClosedTab, window, cx| {
                this.reopen_closed_tab(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| this.step_tab(1, window, cx)))
            .on_action(
                cx.listener(|this, page: &chat::visuals::OpenVisual, window, cx| {
                    this.open_file_in_browser(&page.0, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &PreviousTab, window, cx| this.step_tab(-1, window, cx)),
            )
    }

    /// The actions that show a view in place of the terminals.
    fn dictation_actions(root: Div, cx: &Context<Self>) -> Div {
        root.on_action(cx.listener(|this, _: &ToggleDictation, window, cx| {
            this.toggle_dictation(window, cx);
        }))
        .on_key_up(cx.listener(|this, _: &KeyUpEvent, window, cx| {
            this.release_dictation(window, cx);
        }))
    }

    /// What the user does in the window says that they are there.
    fn note_input(root: Div, cx: &Context<Self>) -> Div {
        root.on_mouse_move(cx.listener(|this, _, _, _| this.attention.input()))
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.attention.input()))
            .on_scroll(cx.listener(|this, _, _, _| this.attention.input()))
    }

    fn view_actions(root: Div, cx: &Context<Self>) -> Div {
        Self::dictation_actions(Self::note_input(root, cx), cx)
            .on_action(cx.listener(|this, _: &ShowTasks, window, cx| {
                this.toggle_tasks(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleBoard, window, cx| {
                this.toggle_board(window, cx);
                this.cleanup = None;
                this.focus_active(window, cx);
                cx.notify();
            }))
            .on_action(
                cx.listener(|this, _: &dashboard::ToggleDashboard, window, cx| {
                    this.toggle_dashboard(window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &ShowSettings, window, cx| {
                this.toggle_settings(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowAutomations, window, cx| {
                this.toggle_automations(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowBrowser, window, cx| {
                this.toggle_browser(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowArtifacts, window, cx| {
                this.toggle_artifacts(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowSkills, window, cx| {
                this.toggle_skills(window, cx);
            }))
    }
}

impl Workbench {
    /// The panes of a tab, or the one that takes their place.
    fn terminals(&self, tab: &Tab, cx: &Context<Self>) -> AnyElement {
        let panes = if tab.zoomed {
            self.tree(&Node::Pane(tab.active), cx)
        } else {
            self.tree(&tab.layout, cx)
        };
        match self.unread_results(tab, cx) {
            Some(notes) => div()
                .size_full()
                .flex()
                .flex_col()
                .child(notes)
                .child(div().flex_1().min_h_0().child(panes))
                .into_any_element(),
            None => panes,
        }
    }

    /// What the shortcut that closes a pane closes: over a file, the diffs or the browser, it is that tab.
    /// Close what is shown as one: a view, a file, or the terminal tab with all its panes.
    fn close_whole_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.front_item().is_some_and(crate::groups::Item::is_view);
        match self.tab() {
            Some(tab) if !view && self.overlay != Some(Overlay::File) => {
                let panes = tab.layout.panes();
                self.request_close(panes, window, cx);
            }
            _ => self.close_front(window, cx),
        }
    }

    fn close_front(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.front_item().filter(|item| item.is_view()) {
            self.close_view(view, window, cx);
        } else if self.overlay == Some(Overlay::File)
            && let Some(id) = self.file().map(|file| file.id)
        {
            self.request_close_file(id, window, cx);
        } else if let Some(tab) = self.tab() {
            self.request_close(vec![tab.active], window, cx);
        }
    }
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_chrome(window);
        self.sync_groups();
        self.tip_advance(window, cx);
        self.tour_advance();
        self.follow_board_preview(window, cx);
        self.sync_live();
        self.sync_tools(cx);
        self.keep_message_drafts(cx);
        self.name_picture_folders(cx);
        let shown = self.tab().map(|tab| self.terminals(tab, cx));
        Self::tab_actions(Self::view_actions(div(), cx), cx)
            .font(crate::look::font(cx))
            .size_full()
            .flex()
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().foreground)
            // The shortcuts of the window wait while something is asked.
            .when(self.confirmation.is_none(), |root| {
                root.key_context(self.key_context())
            })
            .on_action(cx.listener(|this, _: &ClosePane, window, cx| this.close_front(window, cx)))
            .on_action(
                cx.listener(|this, _: &CloseTab, window, cx| this.close_whole_tab(window, cx)),
            )
            .on_action(cx.listener(|this, _: &SplitRight, window, cx| {
                this.split(Direction::Right, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SplitDown, window, cx| {
                this.split(Direction::Down, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NextPane, window, cx| this.step_pane(1, window, cx)))
            .on_action(
                cx.listener(|this, _: &PreviousPane, window, cx| this.step_pane(-1, window, cx)),
            )
            .on_action(cx.listener(|this, _: &ZoomPane, window, cx| {
                if let Some(tab) = this.tab_mut() {
                    tab.zoomed = !tab.zoomed;
                }
                this.focus_active(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| {
                this.sidebar.hidden = !this.sidebar.hidden;
                this.focus_active(window, cx);
            }))
            .on_action(cx.listener(|this, _: &JumpTo, window, cx| {
                this.open_palette(palette::Kind::Jump, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenFile, window, cx| {
                this.open_palette(palette::Kind::Files, window, cx);
            }))
            .relative()
            .on_action(cx.listener(|this, _: &StartAgent, window, cx| {
                this.open_palette(palette::Kind::Agents, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ResumeSession, window, cx| {
                this.open_palette(palette::Kind::Sessions, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowActivity, window, cx| {
                this.toggle_activity(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleChat, window, cx| this.toggle_chat(window, cx)))
            .on_action(cx.listener(|this, _: &ShowDiff, window, cx| {
                this.toggle_side(side::Side::Changes, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SearchText, window, cx| {
                this.toggle_search(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowFiles, window, cx| {
                this.toggle_side(side::Side::Files, window, cx);
                if this.side == Some(side::Side::Files) {
                    this.focus_explorer(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &OpenExternally, _, cx| {
                this.open_externally(None, cx);
            }))
            .map(|root| Self::on_commands(root, cx))
            .map(|root| Self::floating_actions(root, cx))
            .map(|root| Self::on_keybound(root, cx))
            .map(|root| Self::on_quit(root, cx))
            .flex_col()
            .children(self.title_bar(window, cx))
            .child(self.body(shown, window, cx))
            .children(self.window_close(cx))
            .children(self.foot(cx))
            .children(self.pet_overlay(window, cx))
            .children(self.floating_layer(window, cx))
            .children(self.automation_dialog(cx))
            .children(self.dialog(cx))
            .children(self.palette(cx))
            .children(self.quick_menu(cx))
            .children(self.switcher(cx))
            .children(self.corner_cards(cx))
            .children(self.dictation_pill(cx))
            .children(self.tour_card(cx))
            .child(self.tour_settle())
    }
}
