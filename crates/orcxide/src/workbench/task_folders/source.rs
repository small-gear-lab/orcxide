// Source control of projects with several repositories follows Orca (https://github.com/stablyai/orca), commit
// 7873f6ff7468:
//   src/renderer/src/components/right-sidebar/source-control/panel/panel.tsx
//   src/renderer/src/components/right-sidebar/source-control/panel/task-folder-repo-picker.tsx
//   src/renderer/src/components/right-sidebar/source-control/panel/task-folder-repo-source-control.tsx
//   src/renderer/src/components/right-sidebar/folder-workspaces/OriginalFolderOverview.tsx
//   src/renderer/src/components/right-sidebar/folder-workspaces/FolderWorkspaceNestedReposSection.tsx
//   src/renderer/src/components/right-sidebar/folder-workspaces/use-original-folder-project.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The changes of a task folder are those of one of its repositories at a time, which is picked over them. The folder
//! of a project with several repositories shows how each original checkout stands.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;
use orcxide_core::{ChangedFile, MemberCheckout, Repository, Scope, changed_files, source};

use super::super::Workbench;
use super::super::dialog::button;
use crate::i18n::{tr, trf};

/// How an original checkout of a repository stands.
struct State {
    name: String,
    path: PathBuf,
    branch: Option<String>,
    /// Or why they could not be read.
    changes: Result<Vec<ChangedFile>, String>,
}

/// The original checkouts of the repositories of a folder.
pub(in crate::workbench) struct Overview {
    folder: PathBuf,
    /// Not read yet.
    states: Option<Vec<State>>,
    /// Those that were opened or closed against what their changes say.
    turned: BTreeSet<PathBuf>,
}

/// The repositories that the picker of the workspace at `path` offers, when it has one.
fn offered<'a>(workbench: &'a Workbench, path: &Path) -> Option<Vec<&'a MemberCheckout>> {
    let members: Vec<_> = workbench.task_folder(path)?.repositories().collect();
    let alone = members.len() == 1 && members[0].checkout == path;
    (!members.is_empty() && !alone).then_some(members)
}

impl Workbench {
    /// The checkout whose changes are shown in the workspace at `path`.
    pub(in crate::workbench) fn changes_directory(&self, path: &Path) -> PathBuf {
        let Some(members) = offered(self, path) else {
            return path.to_path_buf();
        };
        let picked = self.sidebar.picked_members.get(path);
        let found = |checkout: &Path| members.iter().find(|m| m.checkout == checkout);
        let member = picked
            .and_then(|checkout| found(checkout))
            .or_else(|| found(path))
            .unwrap_or(&members[0]);
        member.checkout.clone()
    }

    pub(super) fn pick_member(
        &mut self,
        checkout: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.workspace().path.clone() else {
            return;
        };
        self.sidebar.picked_members.insert(path, checkout);
        self.open_changes(window, cx);
        cx.notify();
    }

    /// Over the changes of a task folder: which of its repositories they are of.
    pub(in crate::workbench) fn member_picker(&self, cx: &Context<Self>) -> Option<Div> {
        let path = self.workspace().path.as_deref()?;
        let members = offered(self, path)?;
        let shown = self.changes_directory(path);
        let shared = |name: &str| members.iter().filter(|m| m.name == name).count() > 1;
        let label = |member: &MemberCheckout| {
            if shared(&member.name) {
                format!("{} · {}", member.name, member.relative.display())
            } else {
                member.name.clone()
            }
        };
        let row = div().flex().min_w_0();
        if members.len() == 1 {
            return Some(row.child(label(members[0])));
        }
        let choices: Vec<(String, PathBuf, bool)> = members
            .iter()
            .map(|m| (label(m), m.checkout.clone(), m.checkout == shown))
            .collect();
        let selected = choices.iter().find(|c| c.2).map(|c| c.0.clone());
        let workbench = cx.weak_entity();
        let picker = Button::new("select-repository")
            .debug_selector(|| "select-repository".to_owned())
            .label(selected.unwrap_or_default())
            .tooltip(tr("Select repository"))
            .dropdown_caret(true)
            .ghost()
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                choices
                    .iter()
                    .fold(menu, |menu, (label, checkout, checked)| {
                        let (workbench, checkout) = (workbench.clone(), checkout.clone());
                        let item = PopupMenuItem::new(label.clone()).checked(*checked);
                        menu.item(item.on_click(move |_, window, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.pick_member(checkout.clone(), window, cx);
                            });
                        }))
                    })
            });
        Some(row.child(picker))
    }

    /// The project whose folder the shown workspace is, when it has repositories.
    fn original_project(&self) -> Option<&Repository> {
        let path = self.workspace().path.as_deref()?;
        let project = &self.project_at(path)?.repository;
        let has = project.settings.members.iter().any(|m| !m.folder);
        (project.folder && has).then_some(project)
    }

    /// Read how the original checkouts stand, when they are what is to be shown.
    pub(in crate::workbench) fn open_overview(
        &mut self,
        window: &Window,
        cx: &Context<Self>,
    ) -> bool {
        let Some(project) = self.original_project() else {
            self.sidebar.overview = None;
            return false;
        };
        let folder = project.path.clone();
        let members: Vec<(String, PathBuf)> = project
            .settings
            .members
            .iter()
            .filter(|member| !member.folder)
            .map(|member| (member.name.clone(), member.path.clone()))
            .collect();
        let turned = self
            .sidebar
            .overview
            .take()
            .filter(|overview| overview.folder == folder)
            .map_or_default(|overview| overview.turned);
        self.sidebar.overview = Some(Overview {
            folder: folder.clone(),
            states: None,
            turned,
        });
        let reading = cx.background_spawn(async move {
            members
                .into_iter()
                .map(|(name, path)| {
                    let changes = changed_files(&path, Scope::Uncommitted);
                    let branch = source(&path).ok().and_then(|source| source.branch);
                    State {
                        name,
                        branch,
                        changes: changes.map_err(|error| error.to_string()),
                        path,
                    }
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let states = reading.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(overview) = this
                    .sidebar
                    .overview
                    .as_mut()
                    .filter(|o| o.folder == folder)
                {
                    overview.states = Some(states);
                    cx.notify();
                }
            });
        })
        .detach();
        true
    }

    /// The folder's "Original checkouts", when it is the workspace that is shown.
    pub(in crate::workbench) fn overview_panel(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let overview = self.sidebar.overview.as_ref()?;
        let folder = &self.original_project()?.path;
        if overview.folder != *folder {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let repository = folder.clone();
        let refresh = button("overview-refresh", tr("Refresh repositories"), false, cx)
            .debug_selector(|| "overview-refresh".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_overview(window, cx);
                cx.notify();
            }));
        let create = button("overview-create", tr("Create workspace"), true, cx)
            .debug_selector(|| "overview-create".to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.ask_worktree(repository.clone(), window, cx);
            }));
        let head = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Original checkouts")),
            )
            .child(div().text_color(muted).child(tr(
                "Read-only view. Create a workspace to work on separate branches.",
            )))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(create)
                    .child(refresh),
            );
        let rows: Vec<AnyElement> = overview.states.as_ref().map_or_else(
            || vec![div().child(tr("Checking repositories…")).into_any_element()],
            |states| {
                let count = states.len().to_string();
                let heading = div()
                    .text_color(muted)
                    .child(trf("Workspace repositories ({})", &[&count]));
                std::iter::once(heading.into_any_element())
                    .chain(states.iter().enumerate().map(|(at, state)| {
                        Self::repository_state(at, state, overview, cx).into_any_element()
                    }))
                    .collect()
            },
        );
        Some(
            div()
                .id("overview")
                .size_full()
                .flex()
                .flex_col()
                .gap_2()
                .p_2()
                .overflow_y_scroll()
                .child(head)
                .children(rows)
                .into_any_element(),
        )
    }

    fn repository_state(at: usize, state: &State, overview: &Overview, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        // Those with changes are open at first.
        let quiet = state.changes.as_ref().is_ok_and(Vec::is_empty);
        let closed = quiet != overview.turned.contains(&state.path);
        let badge = state.changes.as_ref().map_or_else(
            |_| tr("Unavailable").to_owned(),
            |changes| changes.len().to_string(),
        );
        let arrow = if closed {
            IconName::ChevronRight
        } else {
            IconName::ChevronDown
        };
        let path = state.path.clone();
        let head = div()
            .id(("repository-state", at))
            .debug_selector(move || format!("repository-state-{at}"))
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .child(Icon::new(arrow).size_3p5())
            .child(state.name.clone())
            .children(
                state
                    .branch
                    .clone()
                    .map(|branch| div().text_color(muted).truncate().child(branch)),
            )
            .child(div().ml_auto().child(badge))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(overview) = &mut this.sidebar.overview {
                    if !overview.turned.remove(&path) {
                        overview.turned.insert(path.clone());
                    }
                    cx.notify();
                }
            }));
        let body = (!closed).then(|| {
            let body = div().pl_5().flex().flex_col().text_color(muted);
            match &state.changes {
                Err(error) => body.text_color(cx.theme().danger).child(error.clone()),
                Ok(changes) if changes.is_empty() => body.child(tr("Working tree clean")),
                Ok(changes) => body.children(changes.iter().map(|change| {
                    let letter = match change.status {
                        '?' => 'U',
                        other => other,
                    };
                    div()
                        .flex()
                        .justify_between()
                        .gap_2()
                        .child(div().truncate().child(change.path.clone()))
                        .child(letter.to_string())
                })),
            }
        });
        div()
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .p_2()
            .child(head)
            .children(body)
    }
}
