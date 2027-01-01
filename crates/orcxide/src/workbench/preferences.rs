//! What the user prefers about new workspaces and about what is outside of orcxide.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

use gpui_kit::*;
use std::rc::Rc;

use orcxide_core::{BranchPrefix, Scope};
use orcxide_terminal::{Rgb, SpawnOptions};

use super::Workbench;
use super::floating::Floating;
use super::project_secrets::Keyring;
use crate::backend::Change;
use crate::browser::address::SearchEngine;
use crate::config::{
    BoardConfig, ChatConfig, CompareBase, Config, ConfirmationsConfig, FloatingConfig,
    NewTabMenuConfig, OpenInApplication, SourceControlConfig, WorkspacesConfig,
};
use crate::i18n::tr;
use crate::icon_theme::IconTheme;
use crate::plugins;
use crate::shell_history;

#[derive(Default)]
// Each is a switch of its own in the settings.
#[allow(clippy::struct_excessive_bools)]
pub(super) struct Prefs {
    pub(super) orchestration: crate::config::OrchestrationConfig,
    /// The editor of `external_editor`: the program and its arguments.
    pub(super) editor: Vec<String>,
    /// The apps of the "Open in" menu.
    pub(super) open_in: Vec<OpenInApplication>,
    /// Where Claude Code keeps its settings; none of it is touched while this is not given.
    pub(super) claude_dir: Option<std::path::PathBuf>,
    /// Whether the pet floats over the window.
    pub(super) pet: bool,
    /// The design of the cards of the sidebar.
    pub(super) card_style: crate::config::CardStyle,
    /// Whether the sidebar is the unified one.
    pub(super) unified_sidebar: bool,
    pub(super) new_chats_start_in: String,
    /// Nothing until the settings are given: a new workspace is then as it is asked for.
    pub(super) workspaces: Option<WorkspacesConfig>,
    /// The floating terminal, with what the settings say of it.
    pub(super) floating: Floating,
    /// Where the secrets of projects are kept.
    pub(super) keyring: Keyring,
    pub(super) source_control: SourceControlConfig,
    /// Where the histories of the shells of workspaces are kept; none until it is given.
    history: Option<PathBuf>,
    /// Where agents write the pages of chats; none until it is given.
    pub(super) visuals_files: Option<PathBuf>,
    pub(super) confirmations: ConfirmationsConfig,
    /// Where orcxide makes worktrees when nothing else is said; none until it is given.
    worktrees_root: Option<PathBuf>,
    pub(super) follow_symlinks: bool,
    /// The explorer leaves out what git ignores.
    pub(super) hide_ignored: bool,
    /// Where what is typed in the search of the menu of a new tab is searched for.
    pub(super) search_engine: SearchEngine,
    pub(super) kagi_session_link: String,
    /// How the menu of the button for a new tab is arranged.
    pub(super) new_tab_menu: NewTabMenuConfig,
    /// The buttons of the rail that are left out.
    pub(super) hidden: Hidden,
    pub(super) rail: super::rail::Rail,
    /// The pictures of files and folders of a plugin, when one is chosen.
    pub(super) icons: Option<Rc<IconTheme>>,
    pub(super) chat: ChatConfig,
    /// The name of this computer.
    pub(super) computer: String,
    pub(super) keep_pinned_in_lists: bool,
    /// The user's text of the usage in the status bar: for all, and for single providers.
    pub(super) usage_format: (String, std::collections::BTreeMap<String, String>),
    /// Orca's "Tiling window manager mode".
    pub(super) tiling: bool,
    /// The window was asked to draw no decorations of the compositor.
    pub(super) asked_bare: bool,
    /// The color and the strength of the tint of the left sidebar; none for the usual one.
    pub(super) tint: Option<(Rgb, f32)>,
    pub(super) board: BoardConfig,
}

/// The buttons of the rail that are not wanted.
#[derive(Debug, Clone, Copy, Default)]
// Each is a switch of its own in the settings.
#[allow(clippy::struct_excessive_bools)]
pub(super) struct Hidden {
    pub(super) tasks: bool,
    pub(super) automations: bool,
    /// The other way around than its neighbours: the button of Skills is off until it is asked for.
    pub(super) skills_shown: bool,
    /// Likewise.
    pub(super) artifacts_shown: bool,
    pub(super) status_bar: bool,
    pub(super) app_name: bool,
    pub(super) status_ssh: bool,
    pub(super) status_resources: bool,
    pub(super) status_ports: bool,
}

impl Prefs {
    /// What is put before a new branch.
    pub(super) fn prefix(&self) -> BranchPrefix {
        self.workspaces
            .as_ref()
            .map_or_default(WorkspacesConfig::prefix)
    }
}

impl Workbench {
    pub fn set_external_editor(&mut self, command: Vec<String>) {
        self.prefs.editor = command;
    }

    pub fn set_floating(&mut self, config: FloatingConfig) {
        self.prefs.floating.set(config);
    }

    pub fn set_open_in(&mut self, apps: Vec<OpenInApplication>) {
        self.prefs.open_in = apps;
    }

    pub fn set_workspaces(&mut self, workspaces: WorkspacesConfig) {
        self.prefs.workspaces = Some(workspaces);
    }

    /// Whether the packs of shallow clones are combined too.
    pub(super) fn tidies_shallow_clones(&self) -> bool {
        let workspaces = self.prefs.workspaces.as_ref();
        workspaces.is_some_and(|w| w.tidy_shallow_clones)
    }

    /// Whether the branch of a removed worktree goes even when it is not merged.
    pub(super) fn deletes_kept_branches(&self) -> bool {
        let workspaces = self.prefs.workspaces.as_ref();
        workspaces.is_some_and(|w| w.delete_kept_branches)
    }

    pub(super) fn delete_kept_branches_from_now(&mut self) {
        let workspaces = self.prefs.workspaces.get_or_insert_default();
        workspaces.delete_kept_branches = true;
    }

    pub const fn set_source_control(&mut self, config: SourceControlConfig) {
        self.diff.scope = match (self.diff.scope, config.compare_base) {
            (Scope::Branch, CompareBase::BranchUpstream) => Scope::Upstream,
            (Scope::Upstream, CompareBase::RepositoryDefault) => Scope::Branch,
            (scope, _) => scope,
        };
        self.prefs.source_control = config;
    }

    /// What "Branch" of the changes compares with.
    pub(super) const fn branch_scope(&self) -> Scope {
        match self.prefs.source_control.compare_base {
            CompareBase::RepositoryDefault => Scope::Branch,
            CompareBase::BranchUpstream => Scope::Upstream,
        }
    }

    pub const fn set_confirmations(&mut self, confirmations: ConfirmationsConfig) {
        self.prefs.confirmations = confirmations;
    }

    /// Whether the worktrees made elsewhere are to be left out, and where orcxide makes them; a relative place is
    /// from the primary checkout of each project.
    pub(super) fn external_places(&self) -> Option<(bool, Vec<PathBuf>)> {
        let workspaces = self.prefs.workspaces.as_ref()?;
        let shared = Some(workspaces.directory.trim()).filter(|d| !d.is_empty());
        let shared = shared.map(PathBuf::from);
        let usual = self.prefs.worktrees_root.clone()?;
        let places = shared.into_iter().chain([usual]).collect();
        Some((workspaces.hide_external, places))
    }

    /// What the settings choose as the host of new workspaces; empty to follow the one that is shown.
    pub(super) fn default_host(&self) -> &str {
        (self.prefs.workspaces.as_ref()).map_or("", |w| w.default_host.as_str())
    }

    /// The folders added to the settings as places of worktrees, and the places that are shown.
    pub(super) fn listed_places(&self) -> (&[PathBuf], &[String]) {
        self.prefs.workspaces.as_ref().map_or((&[], &[]), |w| {
            (w.places.as_slice(), w.shown_places.as_slice())
        })
    }

    /// What the settings say of the window as a whole.
    pub fn set_general(&mut self, config: &Config) {
        self.prefs.chat = config.chat.clone();
        self.prefs.computer = crate::config::computer_name(&config.machine_name);
        self.prefs.keep_pinned_in_lists = config.appearance.keep_pinned_in_lists;
        self.prefs.usage_format = (
            config.appearance.status_bar_usage_format.clone(),
            config
                .appearance
                .status_bar_usage_format_by_provider
                .clone(),
        );
        self.prefs.tiling = config.appearance.tiling_window_mode;
        self.prefs.unified_sidebar = config.appearance.unified_sidebar;
        self.prefs
            .new_chats_start_in
            .clone_from(&config.appearance.new_chats_start_in);
        self.prefs.orchestration = config.orchestration;
        self.prefs.search_engine = config.browser.search_engine;
        self.set_localhost_labels(config.browser.localhost_worktree_labels);
        self.prefs
            .kagi_session_link
            .clone_from(&config.browser.kagi_session_link);
        self.prefs.new_tab_menu = config.new_tab_menu.clone();
        self.prefs.follow_symlinks = config.files.follow_symlinks;
        self.prefs.hide_ignored = !config.files.show_ignored;
        self.follow_explorer_view();
        self.prefs.hidden = Hidden {
            tasks: !config.appearance.show_tasks_button,
            automations: !config.appearance.show_automations_button,
            skills_shown: config.appearance.show_skills_button,
            artifacts_shown: config.appearance.show_artifacts_button,
            status_bar: !config.appearance.show_status_bar,
            app_name: !config.appearance.show_titlebar_app_name,
            status_ssh: !config.appearance.status_bar_ssh,
            status_resources: !config.appearance.status_bar_resources,
            status_ports: !config.appearance.status_bar_ports,
        };
        self.prefs.rail.auto_hide = config.appearance.app_rail_auto_hide;
        self.prefs.tint = config.appearance.sidebar_tint();
        self.prefs.board = config.board.clone();
        self.prefs.pet = config.appearance.pet;
        self.prefs.card_style = config.appearance.card_style;
        self.prefs.icons = config
            .icon_theme
            .as_deref()
            .and_then(plugins::icons)
            .map(Rc::new);
    }

    pub fn set_worktrees_root(&mut self, directory: PathBuf) {
        self.prefs.worktrees_root = Some(directory);
    }

    /// Keep the histories of the shells of workspaces under `directory`.
    pub fn set_history_directory(&mut self, directory: PathBuf) {
        self.prefs.history = Some(directory);
    }

    /// Have the shell that `options` starts keep the history of the workspace that is shown, when that is wanted.
    pub(super) fn keep_history(&self, options: &mut SpawnOptions) {
        if !self.terminal.history_per_workspace {
            return;
        }
        let (Some(root), Some(workspace)) = (&self.prefs.history, &self.workspace().path) else {
            return;
        };
        let shell = options.command.as_ref().map(|(program, _)| program.clone());
        let Some(shell) = shell.or_else(|| std::env::var("SHELL").ok()) else {
            return;
        };
        if let Some((name, value)) = shell_history::variable(&shell, workspace, root)
            && !options.environment.iter().any(|(given, _)| *given == name)
        {
            options.environment.push((name, value));
        }
    }

    /// Give a workspace that is to be made the directory and the branch prefix of the settings.
    pub(super) fn place(&self, change: &mut Change) {
        if let (Change::Create { wanted, .. }, Some(workspaces)) = (change, &self.prefs.workspaces)
        {
            workspaces.place(wanted);
        }
    }

    /// Open a file, or else the workspace that is shown, in the editor outside of orcxide.
    pub(super) fn open_externally(&mut self, file: Option<PathBuf>, cx: &mut Context<Self>) {
        let target = file
            .or_else(|| self.workspace().path.clone())
            .or_else(|| self.active_view()?.read(cx).working_directory());
        let Some(target) = target else {
            return;
        };
        if self.prefs.editor.is_empty() {
            self.sidebar
                .report(tr("set external_editor in the settings first").to_owned());
            cx.notify();
            return;
        }
        let command = self.prefs.editor.clone();
        self.run_outside(&command, &target, cx);
    }

    /// Open a directory with an app of the "Open in" menu.
    pub(super) fn open_in_app(&mut self, command: &str, path: &Path, cx: &mut Context<Self>) {
        let words: Vec<String> = command.split_whitespace().map(str::to_owned).collect();
        self.run_outside(&words, path, cx);
    }

    fn run_outside(&mut self, command: &[String], target: &Path, cx: &mut Context<Self>) {
        let mut words = command.to_vec();
        if !words.is_empty() {
            words.push(target.to_string_lossy().into_owned());
        }
        self.run_outside_as(&words, cx);
    }

    /// Run a program of the desktop with the words as they are.
    pub(super) fn run_outside_as(&mut self, command: &[String], cx: &mut Context<Self>) {
        let Some((program, arguments)) = command.split_first() else {
            return;
        };
        let started = Command::new(program)
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match started {
            // Waited for on a thread of its own, so that it does not stay as a zombie.
            Ok(mut editor) => drop(thread::spawn(move || editor.wait())),
            Err(error) => {
                self.sidebar.report(format!("{program}: {error}"));
                cx.notify();
            }
        }
    }
}
