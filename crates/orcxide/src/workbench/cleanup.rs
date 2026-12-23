//! The worktrees with what each would leave behind, to remove the ones that are done with.

use std::collections::BTreeSet;
use std::path::PathBuf;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Removal, State, base_ref, state};

use super::Workbench;
use super::details::name_of;
use crate::backend::Change;

struct Candidate {
    repository: PathBuf,
    path: PathBuf,
    title: String,
    /// Absent when git could not say.
    state: Option<State>,
}

#[derive(Default)]
pub(super) struct Cleanup {
    candidates: Vec<Candidate>,
    chosen: BTreeSet<PathBuf>,
    reading: bool,
}

fn age(seconds: u64) -> String {
    match seconds {
        0..3600 => "just now".to_owned(),
        3600..86_400 => format!("{} h idle", seconds / 3600),
        _ => format!("{} d idle", seconds / 86_400),
    }
}

fn summary(state: Option<State>) -> String {
    let Some(state) = state else {
        return "unknown".to_owned();
    };
    let mut parts = vec![age(state.idle_seconds)];
    if state.changed {
        parts.push("uncommitted changes".to_owned());
    }
    if state.ahead > 0 {
        parts.push(format!("{} commits not merged", state.ahead));
    }
    parts.join(" · ")
}

impl Workbench {
    /// Show the list, or leave it.
    pub(super) fn toggle_cleanup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cleanup.take().is_none() {
            self.cleanup = Some(Cleanup {
                reading: true,
                ..Cleanup::default()
            });
            self.show_board = false;
            self.read_candidates(window, cx);
        }
        self.focus_active(window, cx);
    }

    fn read_candidates(&self, window: &Window, cx: &Context<Self>) {
        // The primary checkout and folders stay.
        let listed: Vec<(PathBuf, PathBuf, String)> = self
            .sidebar
            .projects
            .iter()
            .flat_map(|project| {
                project.worktrees.iter().skip(1).map(|worktree| {
                    let title = format!(
                        "{} — {}",
                        name_of(project, worktree),
                        project.repository.name
                    );
                    (
                        project.repository.path.clone(),
                        worktree.path.clone(),
                        title,
                    )
                })
            })
            .collect();
        let reading = cx.background_spawn(async move {
            listed
                .into_iter()
                .map(|(repository, path, title)| {
                    let found = base_ref(&repository)
                        .and_then(|base| state(&path, &base))
                        .ok();
                    Candidate {
                        repository,
                        path,
                        title,
                        state: found,
                    }
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let candidates = reading.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(cleanup) = &mut this.cleanup {
                    cleanup.candidates = candidates;
                    cleanup.reading = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Choose a worktree for removal, or not after all. One with uncommitted changes cannot be chosen.
    pub(super) fn choose_candidate(&mut self, path: &PathBuf, cx: &mut Context<Self>) {
        let Some(cleanup) = &mut self.cleanup else {
            return;
        };
        let clean = cleanup
            .candidates
            .iter()
            .any(|c| c.path == *path && c.state.is_some_and(|s| !s.changed));
        if !cleanup.chosen.remove(path) && clean {
            cleanup.chosen.insert(path.clone());
        }
        cx.notify();
    }

    /// Remove the chosen ones, one after another. Nothing is forced, so git refuses what would be lost.
    pub(super) fn remove_chosen(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(cleanup) = &mut self.cleanup else {
            return;
        };
        let queue: Vec<(PathBuf, PathBuf)> = cleanup
            .candidates
            .iter()
            .filter(|c| cleanup.chosen.contains(&c.path))
            .map(|c| (c.repository.clone(), c.path.clone()))
            .collect();
        cleanup.chosen.clear();
        self.remove_queued(queue, window, cx);
    }

    fn remove_queued(
        &mut self,
        mut queue: Vec<(PathBuf, PathBuf)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some((repository, path)) = queue.pop() else {
            return;
        };
        let how = Removal {
            force: false,
            delete_branch: true,
            skip_archive: false,
        };
        let change = Change::Remove {
            repository,
            path: path.clone(),
            how,
        };
        self.change(change, window, cx, move |this, result, window, cx| {
            if result.is_ok() {
                if let Some(cleanup) = &mut this.cleanup {
                    cleanup.candidates.retain(|c| c.path != path);
                }
                this.drop_workspace(&path, window, cx);
            }
            this.remove_queued(queue, window, cx);
        });
    }

    pub(super) fn cleanup(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let cleanup = self.cleanup.as_ref()?;
        let rows = cleanup.candidates.iter().enumerate().map(|(number, c)| {
            let path = c.path.clone();
            let mark = if cleanup.chosen.contains(&c.path) {
                "[x]"
            } else if c.state.is_some_and(|s| !s.changed) {
                "[ ]"
            } else {
                " — "
            };
            let size = self.usage.size(&c.path).unwrap_or_default();
            div()
                .id(("candidate", number))
                .flex()
                .gap_3()
                .child(mark)
                .child(c.title.clone())
                .child(div().opacity(0.7).child(summary(c.state)))
                .child(div().opacity(0.7).child(size))
                .on_click(cx.listener(move |this, _, _, cx| this.choose_candidate(&path, cx)))
        });
        Some(
            div()
                .id("cleanup")
                .track_focus(&self.board_focus)
                .size_full()
                .p_2()
                .flex()
                .flex_col()
                .gap_1()
                .text_sm()
                .overflow_y_scroll()
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .child("Clean up worktrees"),
                )
                .when(cleanup.reading, |list| list.child("Reading…"))
                .children(rows)
                .child(
                    div()
                        .id("remove-chosen")
                        .child(format!("Remove {} chosen", cleanup.chosen.len()))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.remove_chosen(window, cx)),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::State;

    use super::summary;

    #[test]
    fn what_would_be_left_behind_is_said() {
        let state = State {
            changed: true,
            ahead: 2,
            idle_seconds: 200_000,
        };
        assert_eq!(
            summary(Some(state)),
            "2 d idle · uncommitted changes · 2 commits not merged"
        );
        assert_eq!(summary(None), "unknown");
    }
}
