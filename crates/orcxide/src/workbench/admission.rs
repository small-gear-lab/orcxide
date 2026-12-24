// What is asked before a folder that is no repository is added, and its wording, follow Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/sidebar/project-admission/dialog/NonGitFolderDialog.tsx
//   src/renderer/src/components/sidebar/project-admission/nested-import/AddRepoNestedImportStep.tsx
//   src/renderer/src/components/sidebar/project-admission/nested-import/useAddRepoNestedReviewState.ts
//   src/renderer/src/components/repo/NestedRepoChecklist.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A folder that is to be added: a repository goes on the list at once, one with repositories under it offers them,
//! and any other folder is asked about.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::*;
use orcxide_core::{Folder, scan_folder};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::dialog::button;
use super::sidebar::Question;
use crate::backend::Change;
use crate::i18n::{tr, trf};

/// The repositories under a folder, and which of them are to be added.
pub(super) struct Review {
    folder: PathBuf,
    /// Each with whether it is chosen.
    repositories: Vec<(PathBuf, bool)>,
    truncated: bool,
    focus: FocusHandle,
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
                    this.sidebar.review = Some(Review {
                        folder: real,
                        repositories: repositories.into_iter().map(|r| (r, true)).collect(),
                        truncated,
                        focus,
                    });
                    this.focus_active(window, cx);
                }
            });
        })
        .detach();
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

    /// Add the chosen repositories, or with none chosen the folder itself.
    pub(super) fn import_reviewed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = self.sidebar.review.take() else {
            return;
        };
        self.focus_active(window, cx);
        let chosen: Vec<PathBuf> = review
            .repositories
            .into_iter()
            .filter_map(|(path, chosen)| chosen.then_some(path))
            .collect();
        if chosen.is_empty() {
            self.submit(Change::Add(review.folder), window, cx);
            return;
        }
        let repositories = self.backend.repositories();
        let adding = cx.background_spawn(async move {
            let mut first = None;
            let mut failed = Vec::new();
            for path in chosen {
                match repositories.change(Change::Add(path)) {
                    Ok(added) => {
                        first.get_or_insert(added);
                    }
                    Err(problem) => failed.push(problem),
                }
            }
            (first, failed)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (first, failed) = adding.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(problem) = failed.first() {
                    this.sidebar.report(trf(
                        "Repositories that could not be added: {} ({})",
                        &[&failed.len().to_string(), problem],
                    ));
                }
                if let Some(path) = first {
                    this.show_workspace(Some(path), window, cx);
                }
                this.refresh(window, cx);
                cx.notify();
            });
        })
        .detach();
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
                        "enter" => this.import_reviewed(window, cx),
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
                .child(Self::review_buttons(count, cx))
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

    fn review_buttons(count: usize, cx: &Context<Self>) -> Div {
        let import = if count == 0 {
            tr("Open as Folder")
        } else {
            tr("Import")
        };
        div()
            .flex()
            .justify_end()
            .gap_2()
            .child(
                button("cancel-import", tr("Cancel"), false, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.close_review(window, cx))),
            )
            .child(
                button("import", import, true, cx)
                    .debug_selector(|| "import".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.import_reviewed(window, cx))),
            )
    }
}

/// The path of a repository as said of the folder it is in.
fn under(folder: &Path, path: &Path) -> String {
    path.strip_prefix(folder)
        .unwrap_or(path)
        .display()
        .to_string()
}
