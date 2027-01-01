// What is asked before a folder that is no repository is added, and its wording, follow Orca
// (https://github.com/stablyai/orca), commits 5958ef38f8c1 and 7873f6ff7468:
//   src/renderer/src/components/sidebar/project-admission/dialog/NonGitFolderDialog.tsx
//   src/renderer/src/components/sidebar/project-admission/nested-import/AddRepoNestedImportStep.tsx
//   src/renderer/src/components/sidebar/project-admission/nested-import/useAddRepoNestedReviewState.ts
//   src/renderer/src/components/repo/NestedRepoChecklist.tsx
//   src/renderer/src/components/sidebar/project-admission/nested-import/nested-import-result-toasts.ts
//   src/main/project-groups/nested-multi-repo-project-import.ts
//   src/main/project-groups/nested-repo-import.ts
// "Refresh projects" of a group follows the same, commit 219953a35ee6:
//   src/renderer/src/components/sidebar/worktree-list/rows/project-group-folder-refresh.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A folder that is to be added: a repository goes on the list at once, one with repositories under it offers them,
//! and any other folder is asked about.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _};
use gpui_kit::*;
use orcxide_core::{Folder, ProjectGroup, ProjectMember, Repository, scan_folder};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::project_groups::new_id;
use super::sidebar::Question;
use crate::backend::{Change, Repositories};
use crate::i18n::{tr, trf};

/// The repositories under a folder, and which of them are to be added.
pub(super) struct Review {
    folder: PathBuf,
    /// Each with whether it is chosen.
    repositories: Vec<(PathBuf, bool)>,
    truncated: bool,
    focus: FocusHandle,
    /// What the project, or the group, is to be called; empty for the name of the folder.
    name: Entity<InputState>,
    /// Imported separately, they are grouped in the sidebar.
    group: bool,
}

/// What the chosen repositories become.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Import {
    /// A project each.
    Separately,
    /// One project, of the folder, with all of them.
    MultiRepo,
}

/// What could not be imported, and the first of what was.
#[derive(Default)]
pub(super) struct Imported {
    pub(super) first: Option<PathBuf>,
    pub(super) failed: Vec<String>,
}

impl Workbench {
    /// Look at a folder that was typed, chosen or dropped, and add it or ask what is to be added.
    pub(super) fn admit(&mut self, path: PathBuf, window: &Window, cx: &mut Context<Self>) {
        let listed = path.canonicalize().is_ok_and(|real| {
            self.sidebar
                .projects
                .iter()
                .any(|p| p.repository.path == real)
        });
        if listed {
            self.submit(Change::Add(path), window, cx);
            return;
        }
        // The dialog that asked, which stays until the folder was looked at, and stops that when it is put away.
        let mut stop = Arc::new(AtomicBool::new(false));
        let asking = self
            .sidebar
            .field
            .as_mut()
            .filter(|field| matches!(field.question, Question::Repository))
            .map(|field| {
                field.waiting = true;
                field.error = None;
                field.completions.clear();
                if let Some(project) = &mut field.project {
                    project.stop = Arc::default();
                    stop = project.stop.clone();
                }
                field.input.clone()
            });
        cx.notify();
        let looked_at = path.clone();
        let looking = cx.background_spawn(async move {
            // A link is followed, as adding it does.
            let real = looked_at.canonicalize().unwrap_or(looked_at);
            (scan_folder(&real, &stop), real)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (found, real) = looking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let here = this.sidebar.field.as_ref().map(|field| &field.input);
                if asking.is_some() && here != asking.as_ref() {
                    return;
                }
                let Folder::Plain {
                    repositories,
                    truncated,
                } = found
                else {
                    this.submit(Change::Add(path), window, cx);
                    return;
                };
                if asking.is_some() {
                    this.close_field(window, cx);
                }
                if repositories.is_empty() {
                    this.ask_folder(real, window, cx);
                } else {
                    let focus = cx.focus_handle();
                    let called = file_name(&real);
                    let name = cx.new(|cx| InputState::new(window, cx).placeholder(called));
                    this.sidebar.review = Some(Review {
                        folder: real,
                        repositories: repositories.into_iter().map(|r| (r, true)).collect(),
                        truncated,
                        focus,
                        name,
                        group: false,
                    });
                    this.focus_active(window, cx);
                }
            });
        })
        .detach();
    }

    /// Add several folders that were chosen together. As in Orca, the repositories are added and the others are
    /// skipped, as each of those wants a question of its own.
    pub(super) fn admit_several(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let in_dialog = self.sidebar.field.as_ref();
        if in_dialog.is_some_and(|field| matches!(field.question, Question::Repository)) {
            self.close_field(window, cx);
        }
        let repositories = self.backend.repositories();
        let adding = cx.background_spawn(async move {
            let stop = AtomicBool::new(false);
            let (git, plain): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|path| {
                let real = path.canonicalize().unwrap_or_else(|_| path.clone());
                matches!(scan_folder(&real, &stop), Folder::Repository)
            });
            (import_each(&repositories, git, None), plain.len())
        });
        cx.spawn_in(window, async move |this, cx| {
            let (imported, skipped) = adding.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if skipped > 0 {
                    this.sidebar.report(format!(
                        "{}: {}",
                        tr("Some folders were skipped"),
                        tr("Add skipped folders individually to review or confirm them.")
                    ));
                }
                this.took_in(imported, window, cx);
            });
        })
        .detach();
    }

    /// Look at the folder of the group `id` again, and add to it the repositories that are not listed yet.
    pub(super) fn refresh_group(&self, id: &str, window: &Window, cx: &Context<Self>) {
        let group = self.project_groups().into_iter().find(|g| g.id == id);
        let Some((group, folder)) = group.and_then(|g| Some((g.clone(), g.folder?))) else {
            return;
        };
        let repositories = self.backend.repositories();
        let adding = cx.background_spawn(async move {
            let Folder::Plain {
                repositories: found,
                truncated,
            } = scan_folder(&folder, &AtomicBool::new(false))
            else {
                return (None, group.name);
            };
            let listed = repositories.list();
            let new: Vec<PathBuf> = found
                .into_iter()
                .filter(|path| listed.iter().all(|p| p.repository.path != *path))
                .collect();
            let count = new.len();
            let failed = import_each(&repositories, new, Some(&group)).failed;
            (Some((count, failed, truncated)), group.name)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (done, name) = adding.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.sidebar.report(refreshed(done, &name));
                this.refresh(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Say what could not be added, and show the first of what was.
    fn took_in(&mut self, imported: Imported, window: &mut Window, cx: &mut Context<Self>) {
        let Imported { first, failed } = imported;
        if let Some(problem) = failed.first() {
            let said = if first.is_none() {
                format!("{}: {problem}", tr("No repositories imported"))
            } else {
                format!(
                    "{}: {} ({problem})",
                    tr("Some repositories could not be imported"),
                    trf("{} failed", &[&failed.len().to_string()])
                )
            };
            self.sidebar.report(said);
        }
        if let Some(path) = first {
            self.show_workspace(Some(path), window, cx);
        }
        self.refresh(window, cx);
        cx.notify();
    }

    /// Ask before a folder without git becomes a project.
    fn ask_folder(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let lines = vec![
            Line::Text(
                tr("This folder isn't a Git repository. You'll have the editor, terminal, and search, but Git-based features won't be available.")
                    .to_owned(),
            ),
            Line::Item(folder.display().to_string()),
        ];
        let open = Choice::new(
            "open-folder",
            "Open as Folder",
            false,
            move |this, window, cx| this.submit(Change::Add(folder.clone()), window, cx),
        );
        let ticket = self.next_id();
        let title = tr("Open as Folder").to_owned();
        let confirmation = Confirmation::new(title, lines, vec![open], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// Give the keys to the list of repositories, when it is shown.
    pub(super) fn focus_review(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(review) = &self.sidebar.review else {
            return false;
        };
        review.focus.focus(window, cx);
        true
    }

    fn close_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar.review = None;
        self.focus_active(window, cx);
    }

    /// Import the chosen repositories as said, or with none chosen add the folder itself.
    pub(super) fn import_reviewed(
        &mut self,
        how: Import,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(review) = self.sidebar.review.take() else {
            return;
        };
        self.focus_active(window, cx);
        let typed = review.name.read(cx).value().trim().to_owned();
        let chosen: Vec<PathBuf> = review
            .repositories
            .into_iter()
            .filter_map(|(path, chosen)| chosen.then_some(path))
            .collect();
        if chosen.is_empty() {
            self.submit(Change::Add(review.folder), window, cx);
            return;
        }
        let group = (how == Import::Separately && review.group).then(|| ProjectGroup {
            id: new_id(),
            name: if typed.is_empty() {
                file_name(&review.folder)
            } else {
                typed.clone()
            },
            folder: Some(review.folder.clone()),
        });
        let repositories = self.backend.repositories();
        let folder = review.folder;
        let adding = cx.background_spawn(async move {
            match how {
                Import::Separately => import_each(&repositories, chosen, group.as_ref()),
                Import::MultiRepo => import_project(&repositories, &folder, &typed, chosen),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let imported = adding.await;
            let _ = this.update_in(cx, |this, window, cx| this.took_in(imported, window, cx));
        })
        .detach();
    }

    /// Group the repositories in the sidebar when they are imported separately, or do not.
    pub(super) fn group_reviewed(&mut self, group: bool, cx: &mut Context<Self>) {
        if let Some(review) = &mut self.sidebar.review {
            review.group = group;
            cx.notify();
        }
    }

    /// Choose the repository at `at`, or leave it; all of them without `at`.
    pub(super) fn choose_reviewed(
        &mut self,
        at: Option<usize>,
        chosen: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(review) = &mut self.sidebar.review else {
            return;
        };
        for (index, repository) in review.repositories.iter_mut().enumerate() {
            if at.is_none_or(|at| at == index) {
                repository.1 = chosen;
            }
        }
        cx.notify();
    }

    pub(super) fn review_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let review = self.sidebar.review.as_ref()?;
        let total = review.repositories.len();
        let count = review.repositories.iter().filter(|r| r.1).count();
        let found = trf(
            "Found {} repositories in {}.",
            &[&total.to_string(), &review.folder.display().to_string()],
        );
        let muted = cx.theme().muted_foreground;
        Some(
            div()
                .track_focus(&review.focus)
                .flex()
                .flex_col()
                .min_h_0()
                .gap_3()
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "escape" => this.close_review(window, cx),
                        // Not while the name is being typed.
                        "enter" if this.review_focused(window) => {
                            this.import_reviewed(Import::Separately, window, cx);
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(found)
                .children(review.truncated.then(|| {
                    div()
                        .text_color(muted)
                        .child(tr("Only the first of them are listed."))
                }))
                .children(Self::review_list(review, count, cx))
                .children((count == 0).then(|| {
                    div().text_color(muted).child(tr("No repositories are selected. Open the parent folder instead to use editor, terminal, and search without Git features."))
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(tr("Create a Multi-Repo Project?"))
                        .child(div().text_color(muted).child(tr("Recommended when these repositories belong together. orcxide creates one project with coordinated multi-repo worktrees and unified Source Control."))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(tr("Project name"))
                        .child(
                            div()
                                .debug_selector(|| "project-name".to_owned())
                                .child(Input::new(&review.name)),
                        ),
                )
                .child(Self::review_buttons(review, count, cx))
                .into_any_element(),
        )
    }

    /// The choice of all of them, and of each.
    fn review_list(review: &Review, count: usize, cx: &Context<Self>) -> [Div; 2] {
        let total = review.repositories.len();
        let workbench = cx.weak_entity();
        let choice = move |id: ElementId, label: String, checked: bool, at: Option<usize>| {
            let workbench = workbench.clone();
            Checkbox::new(id)
                .label(label)
                .checked(checked)
                .on_click(move |&chosen, _, cx| {
                    let _ = workbench.update(cx, |this, cx| this.choose_reviewed(at, chosen, cx));
                })
        };
        let all = if count == total {
            tr("Deselect all")
        } else {
            tr("Select all")
        };
        let said = trf(
            "{} of {} selected",
            &[&count.to_string(), &total.to_string()],
        );
        let head = div()
            .flex()
            .justify_between()
            .gap_2()
            .child(choice(
                "all-repositories".into(),
                all.to_owned(),
                count == total,
                None,
            ))
            .child(div().text_color(cx.theme().muted_foreground).child(said));
        let rows = review
            .repositories
            .iter()
            .enumerate()
            .map(|(at, (path, chosen))| {
                let name = under(&review.folder, path);
                choice(("repository", at).into(), name, *chosen, Some(at))
            });
        let list = div().flex().flex_col().min_h_0().child(
            div()
                .id("repositories")
                .flex()
                .flex_col()
                .gap_1()
                .max_h_64()
                .min_h_0()
                .overflow_y_scroll()
                .children(rows),
        );
        [head, list]
    }

    fn review_buttons(review: &Review, count: usize, cx: &Context<Self>) -> Div {
        let none = count == 0;
        let group = Checkbox::new("group-imported")
            .label(tr("Group in sidebar when importing separately"))
            .checked(review.group)
            .disabled(none)
            .on_click(cx.listener(|this, &group: &bool, _, cx| this.group_reviewed(group, cx)));
        let folder = review.folder.clone();
        let choice = |id: &'static str, label: &'static str, primary: bool| {
            button(id, tr(label), primary, cx).debug_selector(move || id.to_owned())
        };
        let import = |how: Import| {
            cx.listener(move |this, _, window, cx| this.import_reviewed(how, window, cx))
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .debug_selector(|| "group-imported".to_owned())
                    .child(group),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .child(
                        choice("cancel-import", "Cancel", false).on_click(
                            cx.listener(|this, _, window, cx| this.close_review(window, cx)),
                        ),
                    )
                    .children(none.then(|| {
                        choice("open-as-folder", "Open as Folder", false).on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.close_review(window, cx);
                                this.submit(Change::Add(folder.clone()), window, cx);
                            },
                        ))
                    }))
                    // With nothing chosen neither import does anything.
                    .children((!none).then(|| {
                        choice("import", "Import separately", false)
                            .on_click(import(Import::Separately))
                    }))
                    .children((!none).then(|| {
                        choice("create-multi-repo", "Create Multi-Repo Project", true)
                            .on_click(import(Import::MultiRepo))
                    })),
            )
    }

    fn review_focused(&self, window: &Window) -> bool {
        let review = self.sidebar.review.as_ref();
        review.is_some_and(|review| review.focus.is_focused(window))
    }
}

fn file_name(folder: &Path) -> String {
    super::removal::file_name(folder)
}

/// Add each repository as a project of its own, in `group` when one is named.
/// What "Refresh projects" says: how many were added to `group`, or why none or not all; `None` where its folder
/// could not be looked at.
fn refreshed(done: Option<(usize, Vec<String>, bool)>, group: &str) -> String {
    let Some((count, failed, truncated)) = done else {
        return tr("Could not scan this project group").to_owned();
    };
    let incomplete = tr("The folder scan stopped early; some new projects may not have been found");
    let said = if let Some(problem) = failed.first() {
        let partial = tr("Some new projects could not be added to the group");
        format!("{partial} ({problem})")
    } else if count == 0 {
        return if truncated {
            incomplete.to_owned()
        } else {
            tr("No new projects found").to_owned()
        };
    } else {
        trf("Added {} projects to {}", &[&count.to_string(), group])
    };
    if truncated {
        format!("{said}. {incomplete}")
    } else {
        said
    }
}

fn import_each(
    repositories: &Repositories,
    chosen: Vec<PathBuf>,
    group: Option<&ProjectGroup>,
) -> Imported {
    let mut imported = Imported::default();
    for path in chosen {
        match repositories.change(Change::Add(path)) {
            Ok(added) => {
                if let Some(group) = group
                    && let Some(mut project) = listed(repositories, &added)
                {
                    project.settings.group = Some(group.clone());
                    let change = Change::Configure {
                        repository: added.clone(),
                        name: project.name,
                        settings: Box::new(project.settings),
                    };
                    if let Err(problem) = repositories.change(change) {
                        imported.failed.push(problem);
                    }
                }
                imported.first.get_or_insert(added);
            }
            Err(problem) => imported.failed.push(problem),
        }
    }
    imported
}

pub(super) fn listed(repositories: &Repositories, path: &Path) -> Option<Repository> {
    let mut listed = repositories.list().into_iter().map(|p| p.repository);
    listed.find(|repository| repository.path == path)
}

/// Make `folder` one project with the chosen repositories as its members. A project that is listed already keeps
/// what it has and gets those that are new.
pub(super) fn import_project(
    repositories: &Repositories,
    folder: &Path,
    name: &str,
    chosen: Vec<PathBuf>,
) -> Imported {
    let mut imported = Imported::default();
    let listed_before: Vec<Repository> = repositories
        .list()
        .into_iter()
        .map(|p| p.repository)
        .collect();
    let mut members = Vec::new();
    for path in chosen {
        if !path.join(".git").exists() {
            imported
                .failed
                .push(tr("Not a valid git repository").to_owned());
            continue;
        }
        let known = listed_before.iter().find(|r| r.path == path);
        members.push(ProjectMember {
            name: known.map_or_else(|| file_name(&path), |r| r.name.clone()),
            path,
            ..ProjectMember::default()
        });
    }
    if members.is_empty() {
        return imported;
    }
    let anchor = match repositories.change(Change::Add(folder.to_path_buf())) {
        Ok(anchor) => anchor,
        Err(problem) => {
            imported.failed.push(problem);
            return imported;
        }
    };
    let Some(mut project) = listed(repositories, &anchor) else {
        return imported;
    };
    for member in members {
        if !project
            .settings
            .members
            .iter()
            .any(|m| m.path == member.path)
        {
            project.settings.members.push(member);
        }
    }
    let change = Change::Configure {
        repository: anchor.clone(),
        name: if name.is_empty() {
            project.name
        } else {
            name.to_owned()
        },
        settings: Box::new(project.settings),
    };
    match repositories.change(change) {
        Ok(_) => imported.first = Some(anchor),
        Err(problem) => imported.failed.push(problem),
    }
    imported
}

/// The path of a repository as said of the folder it is in.
fn under(folder: &Path, path: &Path) -> String {
    path.strip_prefix(folder)
        .unwrap_or(path)
        .display()
        .to_string()
}
