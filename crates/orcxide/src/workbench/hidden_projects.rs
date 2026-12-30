// Hiding a project, the notice that offers to undo it, the list of hidden projects and their labels follow Orca
// (https://github.com/stablyai/orca), commit 2d3012bf3b93:
//   src/renderer/src/components/sidebar/hidden-projects/HiddenProjectsSectionSurface.tsx
//   src/renderer/src/components/sidebar/hidden-projects/set-project-hidden.ts
//   src/shared/repository/appearance/repo-display-labels.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Projects that are left out of the sidebar, and the list under it that brings them back. What runs in them keeps
//! running.

use std::cmp::Reverse;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::*;
use orcxide_core::{Project, Repository};

use super::Workbench;
use super::dialog::button;
use super::project_icon::project_badge;
use super::sidebar::small;
use crate::backend::Change;
use crate::i18n::{tr, trf};

/// The project that was hidden last, for the notice that undoes it.
pub(super) struct Hid {
    repository: PathBuf,
    name: String,
    at: u64,
}

/// The names of the listed ones; same-named ones carry as many parent folders as tell them apart.
fn labels(projects: &[&Project]) -> Vec<String> {
    projects
        .iter()
        .map(|project| {
            let repository = &project.repository;
            let twins: Vec<&Path> = projects
                .iter()
                .filter(|other| other.repository.name == repository.name)
                .map(|other| other.repository.path.as_path())
                .collect();
            let mut depth = 1;
            loop {
                let label = label(repository, &repository.path, depth);
                let alike = twins
                    .iter()
                    .filter(|path| self::label(repository, path, depth) == label)
                    .count();
                if alike < 2 || depth >= repository.path.components().count() {
                    return label;
                }
                depth += 1;
            }
        })
        .collect()
}

/// The name after the last `depth - 1` folders above `path`.
fn label(repository: &Repository, path: &Path, depth: usize) -> String {
    let mut parts: Vec<String> = path
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .filter_map(|part| match part {
            std::path::Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let keep = parts.len().min(depth - 1);
    parts.drain(..parts.len() - keep);
    parts.push(repository.name.clone());
    parts.join("/")
}

impl Workbench {
    /// The projects that a list to choose from offers, as in Orca
    /// (`src/shared/project/catalog/hidden-projects.ts` at commit 482c3f7633df, Copyright (c) 2026 Lovecast Inc.,
    /// MIT License: see `licenses/orca-MIT.txt`): not the hidden ones, but for the one that `chosen` is in.
    pub(super) fn picker_projects<'a>(
        &'a self,
        chosen: Option<&'a Path>,
    ) -> impl Iterator<Item = &'a Project> {
        self.sidebar.projects.iter().filter(move |project| {
            !project.repository.settings.hidden
                || chosen.is_some_and(|chosen| {
                    project.repository.path == chosen
                        || project.worktrees.iter().any(|w| w.path == chosen)
                })
        })
    }

    /// Leave a project out of the sidebar, or bring it back.
    pub(super) fn set_project_hidden(
        &mut self,
        repository: &Path,
        hidden: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project_at(repository) else {
            return;
        };
        let name = project.repository.name.clone();
        let mut settings = project.repository.settings.clone();
        settings.hidden = hidden;
        settings.hidden_at = if hidden { super::now() } else { 0 };
        let at = settings.hidden_at;
        let change = Change::Configure {
            repository: repository.to_owned(),
            name: name.clone(),
            settings: Box::new(settings),
        };
        let repository = repository.to_owned();
        self.change(change, window, cx, move |this, result, _, _| {
            if result.is_err() {
                return;
            }
            if hidden {
                this.sidebar.hid = Some(Hid {
                    repository,
                    name,
                    at,
                });
            } else if this
                .sidebar
                .hid
                .as_ref()
                .is_some_and(|h| h.repository == repository)
            {
                this.sidebar.hid = None;
            }
        });
    }

    /// Bring a hidden project back, also into a filter of projects that would leave it out.
    fn show_hidden_project(&mut self, repository: &Path, window: &Window, cx: &mut Context<Self>) {
        let wanted = &self.kept.view.list.filters.projects;
        if !wanted.is_empty() && !wanted.iter().any(|p| p == repository) {
            self.filter_project(repository.to_owned(), cx);
        }
        self.set_project_hidden(repository, false, window, cx);
    }

    /// Undo the hiding that the notice tells of: one that was shown or hidden again since is left alone.
    fn undo_hiding(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(hid) = self.sidebar.hid.take() else {
            return;
        };
        match self.project_at(&hid.repository) {
            None => self
                .sidebar
                .report(trf("{} was removed from orcxide.", &[&hid.name])),
            Some(project) => {
                let settings = &project.repository.settings;
                if settings.hidden && settings.hidden_at == hid.at {
                    self.set_project_hidden(&hid.repository, false, window, cx);
                }
            }
        }
        cx.notify();
    }

    /// The notice after a project was hidden.
    pub(super) fn hidden_notice(&self, cx: &Context<Self>) -> Option<Div> {
        let hid = self.sidebar.hid.as_ref()?;
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_1()
                .mx_2()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .child(div().flex_1().child(trf("{} hidden", &[&hid.name])))
                        .child(small("hidden-notice-close", IconName::X).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.sidebar.hid = None;
                                cx.notify();
                            },
                        ))),
                )
                .child(div().text_color(cx.theme().muted_foreground).child(tr(
                    "Its terminals and agents keep running. Show it again from Hidden projects below the list.",
                )))
                .child(
                    div().flex().justify_end().child(
                        button("undo-hiding", tr("Undo"), false, cx)
                            .debug_selector(|| "undo-hiding".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.undo_hiding(window, cx);
                            })),
                    ),
                ),
        )
    }

    /// The hidden projects, folded away until asked for; nothing without one.
    pub(super) fn hidden_projects(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let mut hidden: Vec<(usize, &Project)> = self
            .sidebar
            .projects
            .iter()
            .enumerate()
            .filter(|(_, p)| p.repository.settings.hidden)
            .collect();
        if hidden.is_empty() {
            return None;
        }
        hidden.sort_by_cached_key(|(_, p)| {
            (
                Reverse(p.repository.settings.hidden_at),
                p.repository.name.to_lowercase(),
            )
        });
        // Over every project, so that one keeps its folder once its twin is shown again.
        let all: Vec<&Project> = self.sidebar.projects.iter().collect();
        let labels = labels(&all);
        let open = self.sidebar.hidden_open;
        let muted = cx.theme().muted_foreground;
        let rows = hidden.iter().filter(|_| open).map(|&(number, project)| {
            let repository = project.repository.path.clone();
            div()
                .id(("hidden-project", number))
                .debug_selector(move || format!("hidden-project-{number}"))
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .px_2()
                .h_7()
                .child(project_badge(number, &project.repository))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(labels[number].clone()),
                )
                .child(
                    button(("show-project", number), tr("Show"), false, cx)
                        .debug_selector(move || format!("show-project-{number}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_hidden_project(&repository, window, cx);
                        })),
                )
        });
        let mark = if open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        Some(
            div()
                .id("hidden-projects")
                .flex()
                .flex_col()
                .flex_none()
                .max_h(relative(0.4))
                .overflow_y_scroll()
                .border_t_1()
                .border_color(cx.theme().border)
                .px_2()
                .py_1()
                .child(
                    div()
                        .id("hidden-projects-fold")
                        .debug_selector(|| "hidden-projects-fold".to_owned())
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .h_7()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(muted)
                        .child(trf("Hidden projects ({})", &[&hidden.len().to_string()]))
                        .child(Icon::new(mark).size_3())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sidebar.hidden_open = !this.sidebar.hidden_open;
                            cx.notify();
                        })),
                )
                .children(rows),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use orcxide_core::{Project, Repository, RepositorySettings};

    use super::labels;

    #[test]
    fn same_named_projects_carry_the_folders_that_tell_them_apart() {
        let project = |name: &str, path: &str| Project {
            repository: Repository {
                name: name.to_owned(),
                path: PathBuf::from(path),
                folder: false,
                settings: RepositorySettings::default(),
            },
            worktrees: Vec::new(),
            details: BTreeMap::new(),
            problem: None,
            task_folders: std::collections::BTreeMap::default(),
        };
        let all = [
            project("app", "/a/one/app"),
            project("app", "/b/one/app"),
            project("lib", "/a/lib"),
        ];
        let all: Vec<&Project> = all.iter().collect();
        assert_eq!(labels(&all), ["a/one/app", "b/one/app", "lib"]);
    }
}
