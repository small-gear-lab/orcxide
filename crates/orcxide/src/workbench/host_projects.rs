// One project on several hosts, and where its new workspaces are made, follow Orca
// (https://github.com/stablyai/orca), commit ff0a65441:
//   src/shared/project/host-setup/project-host-setup-projection.ts
//   src/renderer/src/lib/workspace/creation/project-host-workspace-target.ts
//   src/renderer/src/components/settings/general/DefaultWorktreeHostSetting.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A repository on a host that is a clone of the same repository as a project here is that project: its worktrees
//! stand under it, and its new workspaces can be made on either.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Git, remote_address, remote_identity};

use super::Workbench;
use super::dialog::button;
use super::listing::{GroupBy, Head};
use super::ssh_hosts::HostForm;
use super::ssh_hosts::items::ForHost;
use crate::i18n::tr;
use crate::remotes::{Over, Remote};

/// The value of the setting for this computer, and what stands before the name of a host.
pub(super) const LOCAL: &str = "local";
pub(super) const SSH: &str = "ssh:";

/// The repositories that the projects are clones of, by their `origin`.
#[derive(Debug, Clone, Default)]
pub(super) struct Clones {
    /// By the path of each project here; `None` for one without an `origin` that is known.
    here: BTreeMap<PathBuf, Option<String>>,
    there: Vec<(Remote, String)>,
}

impl Clones {
    pub(super) fn read_here(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            let origin = remote_address(&path, "origin");
            let identity = origin.and_then(|address| remote_identity(&address));
            self.here.insert(path, identity);
        }
    }

    pub(super) fn read_there(&mut self, git: &Over, remote: &Remote) {
        let said = git.output(&remote.repository, &["remote", "get-url", "origin"]);
        let identity = said
            .ok()
            .and_then(|said| remote_identity(&String::from_utf8_lossy(&said)));
        if let Some(identity) = identity {
            self.there.push((remote.clone(), identity));
        }
    }

    fn of_remote(&self, remote: &Remote) -> Option<&str> {
        let found = self.there.iter().find(|(there, _)| there == remote);
        found.map(|(_, identity)| identity.as_str())
    }
}

impl Workbench {
    /// Read the origins of the projects that were added since the last time; only where there are hosts to join.
    pub(super) fn read_new_clones(&self, window: &Window, cx: &Context<Self>) {
        if self.remotes.is_empty() {
            return;
        }
        let mut new = self.project_paths();
        new.retain(|path| !self.hosts.clones.here.contains_key(path));
        if new.is_empty() {
            return;
        }
        let reading = cx.background_spawn(async move {
            let mut clones = Clones::default();
            clones.read_here(new);
            clones.here
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = reading.await;
            let _ = this.update(cx, |this, cx| {
                this.hosts.clones.here.extend(found);
                cx.notify();
            });
        })
        .detach();
    }

    /// The project here that `remote` is a clone of the same repository as; the first where there are several.
    pub(super) fn project_of_remote(&self, remote: &Remote) -> Option<&Path> {
        let identity = self.hosts.clones.of_remote(remote)?;
        let mut projects = self.sidebar.projects.iter();
        let found = projects.find(|project| {
            let here = self.hosts.clones.here.get(&project.repository.path);
            here.is_some_and(|here| here.as_deref() == Some(identity))
        })?;
        Some(&found.repository.path)
    }

    /// Whether the project at `repository` is neither hidden nor left out by the "Projects" of the list. Its copies on
    /// hosts go with it.
    pub(super) fn lists_project(&self, repository: &Path) -> bool {
        let wanted = &self.kept.view.list.filters.projects;
        let mut projects = self.sidebar.projects.iter();
        let found = projects.find(|project| project.repository.path == repository);
        let hidden = found.is_some_and(|project| project.repository.settings.hidden);
        !hidden && (wanted.is_empty() || wanted.iter().any(|path| path == repository))
    }

    /// The repositories on hosts that are the project at `repository`, with their places in the list.
    fn remotes_of(&self, repository: &Path) -> Vec<(usize, Remote)> {
        let remotes = self.remotes.iter().enumerate();
        remotes
            .filter(|(_, remote)| self.project_of_remote(remote) == Some(repository))
            .map(|(number, remote)| (number, remote.clone()))
            .collect()
    }

    /// Whether the list around a workspace of `repository` holds workspaces of more than one host: of its project
    /// where the list is grouped by project, else anywhere.
    pub(super) fn spans_hosts(&self, repository: &Path) -> bool {
        match self.kept.view.list.group_by {
            GroupBy::Project => !self.remotes_of(repository).is_empty(),
            _ => !self.remotes.is_empty(),
        }
    }

    pub(super) fn listed_by_project(&self, cx: &App) -> bool {
        let groups = self.groups(cx);
        groups
            .iter()
            .any(|group| matches!(group.head, Head::Project(_)))
    }

    /// The rows of the worktrees on hosts that stand under the project `number`.
    pub(super) fn host_rows_of_project(
        &self,
        number: usize,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(project) = self.sidebar.projects.get(number) else {
            return Vec::new();
        };
        let remotes = self.remotes_of(&project.repository.path);
        remotes
            .iter()
            .flat_map(|(number, remote)| self.remote_rows(*number, remote, cx))
            .collect()
    }

    /// The host of the terminal that is in front.
    fn shown_host(&self) -> Option<&str> {
        Some(&self.tab()?.host.as_ref()?.host)
    }

    /// The repository on a host that a new workspace of `repository` is made in; `None` for this computer. As in Orca,
    /// the chosen host where the project is there, else that of the workspace that is shown.
    pub(super) fn preferred_remote(&self, repository: &Path) -> Option<Remote> {
        let remotes = self.remotes_of(repository);
        let on = |host: &str| {
            let found = remotes.iter().find(|(_, remote)| remote.host == host);
            found.map(|(_, remote)| remote.clone())
        };
        let chosen = self.default_host();
        if chosen == LOCAL {
            return None;
        }
        let preferred = chosen.strip_prefix(SSH).and_then(on);
        preferred.or_else(|| self.shown_host().and_then(on))
    }

    /// Ask for a new workspace of `repository`, on the host it is made on by default.
    pub(super) fn start_workspace(
        &mut self,
        repository: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.preferred_remote(&repository) {
            Some(remote) => self.ask_host_worktree(remote, window, cx),
            None => self.ask_worktree(repository, window, cx),
        }
    }

    /// Ask for the workspace of the same project on another host, keeping the name that was typed.
    fn run_on(
        &mut self,
        repository: PathBuf,
        remote: Option<Remote>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // What it is made for goes with it.
        let item = match &self.hosts.form {
            Some(HostForm::Worktree { item, .. }) => item.as_deref().cloned(),
            _ => self.picked_link().map(|link| ForHost {
                draft: link.url.clone(),
                title: String::new(),
                link,
            }),
        };
        let typed = match (&self.hosts.form, &self.sidebar.field) {
            (Some(HostForm::Worktree { name, .. }), _) => name.read(cx).value(),
            (_, Some(field)) => field.input.read(cx).value(),
            _ => SharedString::default(),
        };
        self.close_host_form(window, cx);
        self.close_field(window, cx);
        let input = if let Some(remote) = remote {
            match item {
                Some(item) => self.ask_host_item(remote, item, window, cx),
                None => self.ask_host_worktree(remote, window, cx),
            }
            match &self.hosts.form {
                Some(HostForm::Worktree { name, .. }) => Some(name.clone()),
                _ => None,
            }
        } else {
            self.ask_worktree(repository, window, cx);
            if let Some(item) = item {
                self.take_item(item.link, item.title, window, cx);
            }
            self.sidebar.field.as_ref().map(|field| field.input.clone())
        };
        if let Some(input) = input {
            input.update(cx, |input, cx| input.set_value(typed, window, cx));
        }
    }

    /// "Run on": this computer and the hosts the project is on; none where it is here only.
    fn run_on_choice(
        &self,
        repository: &Path,
        chosen: Option<&Remote>,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let remotes = self.remotes_of(repository);
        if remotes.is_empty() {
            return None;
        }
        let here = [(None, tr("This computer").to_owned())];
        let there = remotes.into_iter().map(|(_, remote)| {
            let host = remote.host.clone();
            (Some(remote), host)
        });
        let choices = here.into_iter().chain(there).enumerate();
        let buttons = choices.map(|(at, (remote, label))| {
            let on = remote.as_ref() == chosen;
            let repository = repository.to_path_buf();
            button(("run-on", at), label, false, cx)
                .debug_selector(move || format!("run-on-{at}"))
                .when(on, |button| button.bg(cx.theme().accent))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !on {
                        this.run_on(repository.clone(), remote.clone(), window, cx);
                    }
                }))
        });
        let title = div()
            .text_color(cx.theme().muted_foreground)
            .child(tr("Run on"));
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(title)
                .children(buttons),
        )
    }

    pub(super) fn run_on_of(&self, repository: &Path, cx: &Context<Self>) -> Option<Div> {
        self.run_on_choice(repository, None, cx)
    }

    pub(super) fn run_on_of_remote(&self, remote: &Remote, cx: &Context<Self>) -> Option<Div> {
        self.run_on_choice(self.project_of_remote(remote)?, Some(remote), cx)
    }
}
