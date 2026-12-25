//! What the user prefers about new workspaces and about what is outside of orcxide.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

use gpui_kit::*;
use orcxide_core::{BranchPrefix, Scope};

use super::Workbench;
use super::floating::Floating;
use super::project_secrets::Keyring;
use crate::backend::Change;
use crate::config::{
    CompareBase, FloatingConfig, OpenInApplication, SourceControlConfig, WorkspacesConfig,
};
use crate::i18n::tr;

#[derive(Default)]
pub(super) struct Prefs {
    /// The editor of `external_editor`: the program and its arguments.
    pub(super) editor: Vec<String>,
    /// The apps of the "Open in" menu.
    pub(super) open_in: Vec<OpenInApplication>,
    /// Nothing until the settings are given: a new workspace is then as it is asked for.
    workspaces: Option<WorkspacesConfig>,
    /// The floating terminal, with what the settings say of it.
    pub(super) floating: Floating,
    /// Where the secrets of projects are kept.
    pub(super) keyring: Keyring,
    pub(super) source_control: SourceControlConfig,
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
        let Some((program, arguments)) = command.split_first() else {
            return;
        };
        let started = Command::new(program)
            .args(arguments)
            .arg(target)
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
