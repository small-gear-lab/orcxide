// Upgrading a group that a folder import made follows Orca (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/main/persistence/loading-store/profile-loading/folder-scan-group-project-migration.ts
//   src/renderer/src/components/settings/repository/hooks/ProjectGroupHooksSection.tsx
//   src/renderer/src/components/sidebar/worktree-list/rows/ProjectGroupHeaderMenuContent.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A group of the repositories of a folder becomes one project of them.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::{ProjectGroup, Repository};

use super::super::Workbench;
use super::super::admission::{import_project, listed};
use crate::backend::{Change, Repositories};
use crate::i18n::{tr, trf};

/// What an upgrade did.
struct Upgraded {
    /// Absent when the group has no local repositories to upgrade.
    anchor: Option<PathBuf>,
    failed: Vec<String>,
}

fn upgrade(repositories: &Repositories, group: &ProjectGroup) -> Upgraded {
    let mut done = Upgraded {
        anchor: None,
        failed: Vec::new(),
    };
    let Some(folder) = group.folder.as_deref() else {
        return done;
    };
    let projects: Vec<Repository> = repositories
        .list()
        .into_iter()
        .map(|p| p.repository)
        .collect();
    let of_group = |r: &&Repository| r.settings.group.as_ref().is_some_and(|g| g.id == group.id);
    let members: Vec<PathBuf> = projects
        .iter()
        .filter(of_group)
        .filter(|r| !r.folder && r.path != folder)
        .map(|r| r.path.clone())
        .collect();
    let at_folder = projects.iter().find(|r| r.path == folder);
    if members.is_empty() || at_folder.is_some_and(|r| !r.folder) {
        return done;
    }
    // A project that is listed for the folder keeps its name.
    let name = if at_folder.is_some() { "" } else { &group.name };
    let imported = import_project(repositories, folder, name, members);
    done.anchor = imported.first;
    done.failed = imported.failed;
    if done.anchor.is_some() && done.failed.is_empty() {
        ungroup(repositories, &group.id, &mut done.failed);
    }
    done
}

/// Take every project out of the group of `id`, which is gone with that.
fn ungroup(repositories: &Repositories, id: &str, failed: &mut Vec<String>) {
    let paths: Vec<PathBuf> = repositories
        .list()
        .into_iter()
        .map(|p| p.repository)
        .filter(|r| r.settings.group.as_ref().is_some_and(|g| g.id == id))
        .map(|r| r.path)
        .collect();
    for path in paths {
        let Some(mut project) = listed(repositories, Path::new(&path)) else {
            continue;
        };
        project.settings.group = None;
        let change = Change::Configure {
            repository: path,
            name: project.name,
            settings: Box::new(project.settings),
        };
        if let Err(problem) = repositories.change(change) {
            failed.push(problem);
        }
    }
}

impl Workbench {
    /// "Upgrade to Multi-Repo Project" of the group of `id`.
    pub(in crate::workbench) fn upgrade_group(
        &mut self,
        id: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let groups = self.project_groups();
        let Some(group) = groups.into_iter().find(|g| g.id == id) else {
            return;
        };
        if self.sidebar.upgrading.is_some() {
            return;
        }
        self.sidebar.upgrading = Some(group.id.clone());
        self.sidebar.upgrade_said = None;
        let repositories = self.backend.repositories();
        let upgrading = cx.background_spawn({
            let group = group.clone();
            async move { upgrade(&repositories, &group) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = upgrading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.sidebar.upgrading = None;
                if let Some(problem) = done.failed.first() {
                    this.sidebar.report(problem.clone());
                } else {
                    let said = if done.anchor.is_some() {
                        trf("Upgraded “{}” to a Multi-Repo Project", &[&group.name])
                    } else {
                        tr("This group has no local repositories to upgrade.").to_owned()
                    };
                    this.sidebar.upgrade_said = Some(said.clone());
                    Self::unsay_upgrade(said, cx);
                }
                this.refresh(window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The toast that says what the last upgrade did, wherever one is.
    pub(in crate::workbench) fn upgrade_toast(&self, cx: &Context<Self>) -> Option<Div> {
        let said = self.sidebar.upgrade_said.clone()?;
        let toast = div()
            .id("upgrade-toast")
            .occlude()
            .px_3()
            .py_2()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .text_sm()
            .shadow_md()
            .cursor_pointer()
            .child(said)
            .on_click(cx.listener(|this, _, _, cx| {
                this.sidebar.upgrade_said = None;
                cx.notify();
            }));
        Some(
            div()
                .absolute()
                .bottom_4()
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(toast),
        )
    }

    /// Good news goes by itself, as Orca's toast does.
    fn unsay_upgrade(said: String, cx: &Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = this.update(cx, |this, cx| {
                if this.sidebar.upgrade_said.as_ref() == Some(&said) {
                    this.sidebar.upgrade_said = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Over the projects in the settings: the groups that can become one project of their repositories.
    pub(in crate::workbench) fn upgrade_banners(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        self.project_groups()
            .into_iter()
            .filter(|group| group.folder.is_some())
            .enumerate()
            .map(|(at, group)| {
                let id = group.id;
                let button = Button::new(("upgrade-group", at))
                    .debug_selector(move || format!("upgrade-group-{at}"))
                    .label(tr("Upgrade to Multi-Repo Project"))
                    .small()
                    .disabled(self.sidebar.upgrading.is_some())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.upgrade_group(&id, window, cx);
                    }));
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(format!(
                                        "{} · {}",
                                        tr("Upgrade to Multi-Repo Project"),
                                        group.name
                                    )),
                            )
                            .child(div().text_color(muted).text_xs().child(tr(
                                "Convert this folder group into a single Multi-Repo Project with coordinated worktrees and unified Source Control. Your custom hooks and workspaces are preserved.",
                            ))),
                    )
                    .child(button)
                    .into_any_element()
            })
            .collect()
    }
}
