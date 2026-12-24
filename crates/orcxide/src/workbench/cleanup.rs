//! The worktrees with what each would leave behind, to remove the ones that are done with.

use crate::i18n::{tr, trf};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Changes, Removal, State, base_ref, state};

use super::Workbench;
use super::details::name_of;
use crate::backend::Change;
use crate::config::CleanupConfig;

struct Candidate {
    repository: PathBuf,
    path: PathBuf,
    title: String,
    /// Absent when git could not say.
    state: Option<State>,
    pinned: bool,
}

/// How often the rules run.
const EVERY: Duration = Duration::from_secs(3600);
/// Before the first run, so that what runs in the worktrees has been seen.
const FIRST: Duration = Duration::from_secs(60);
/// How many past removals the list shows.
const SHOWN: usize = 10;

#[derive(Default)]
pub(super) struct Cleanup {
    candidates: Vec<Candidate>,
    chosen: BTreeSet<PathBuf>,
    reading: bool,
    /// What the rules removed before, the latest last.
    log: Vec<String>,
}

fn age(seconds: u64) -> String {
    match seconds {
        0..3600 => tr("just now").to_owned(),
        3600..86_400 => trf("{} h idle", &[&(seconds / 3600).to_string()]),
        _ => trf("{} d idle", &[&(seconds / 86_400).to_string()]),
    }
}

fn summary(state: Option<State>) -> String {
    let Some(state) = state else {
        return tr("unknown").to_owned();
    };
    let mut parts = vec![age(state.idle_seconds)];
    if state.changed {
        parts.push(tr("uncommitted changes").to_owned());
    }
    if state.ahead > 0 {
        parts.push(trf("{} commits not merged", &[&state.ahead.to_string()]));
    }
    parts.join(" · ")
}

impl Workbench {
    #[cfg(test)]
    pub(super) fn repositories(&self) -> crate::backend::Repositories {
        self.backend.repositories()
    }

    /// Use these rules, and write what they remove to `log`.
    pub fn set_cleanup(
        &mut self,
        rules: CleanupConfig,
        log: Option<PathBuf>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        self.rules = rules;
        self.cleanup_log = log;
        cx.spawn_in(window, async move |this, cx| {
            let mut wait = FIRST;
            loop {
                cx.background_executor().timer(wait).await;
                wait = EVERY;
                let run = this.update_in(cx, |this, window, cx| this.run_rules(window, cx));
                if run.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Show the list, or leave it.
    pub(super) fn toggle_cleanup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cleanup.take().is_none() {
            let log = self
                .cleanup_log
                .as_ref()
                .and_then(|file| fs::read_to_string(file).ok())
                .unwrap_or_default();
            let lines: Vec<&str> = log.lines().collect();
            self.cleanup = Some(Cleanup {
                reading: true,
                log: lines[lines.len().saturating_sub(SHOWN)..]
                    .iter()
                    .map(|line| (*line).to_owned())
                    .collect(),
                ..Cleanup::default()
            });
            self.overlay = None;
            self.read_candidates(window, cx, |this, candidates, _, _| {
                if let Some(cleanup) = &mut this.cleanup {
                    cleanup.candidates = candidates;
                    cleanup.reading = false;
                }
            });
        }
        self.focus_active(window, cx);
    }

    /// Ask git about every worktree that could go, and then do `then` with them.
    fn read_candidates(
        &self,
        window: &Window,
        cx: &Context<Self>,
        then: impl FnOnce(&mut Self, Vec<Candidate>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        // The primary checkout and folders stay.
        let listed: Vec<Candidate> = self
            .sidebar
            .projects
            .iter()
            .flat_map(|project| {
                project.worktrees.iter().skip(1).map(|worktree| Candidate {
                    repository: project.repository.path.clone(),
                    path: worktree.path.clone(),
                    title: format!(
                        "{} — {}",
                        name_of(project, worktree),
                        project.repository.name
                    ),
                    state: None,
                    pinned: project
                        .details
                        .get(&worktree.path)
                        .is_some_and(|d| d.pinned),
                })
            })
            .collect();
        let reading = cx.background_spawn(async move {
            listed
                .into_iter()
                .map(|candidate| Candidate {
                    state: base_ref(&candidate.repository)
                        .and_then(|base| state(&candidate.path, &base))
                        .ok(),
                    ..candidate
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let candidates = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                then(this, candidates, window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether the rules would remove it: nothing is in it that would be lost, nobody is using it, and it was left
    /// alone long enough. With `only_enabled`, also whether they are on.
    fn matches(&self, candidate: &Candidate, only_enabled: bool) -> bool {
        let (enabled, days) = self.rules.of(&candidate.repository);
        let open = self
            .workspaces
            .iter()
            .any(|w| w.path.as_ref() == Some(&candidate.path) && !w.tabs.is_empty());
        (enabled || !only_enabled)
            && !candidate.pinned
            && !open
            && !self.usage.is_running(&candidate.path)
            && candidate.state.is_some_and(|state| {
                !state.changed && state.ahead == 0 && state.idle_seconds >= u64::from(days) * 86_400
            })
    }

    /// Remove what the rules that are on match.
    pub(super) fn run_rules(&self, window: &Window, cx: &Context<Self>) {
        let any = self
            .sidebar
            .projects
            .iter()
            .any(|p| self.rules.of(&p.repository.path).0);
        if !any {
            return;
        }
        self.read_candidates(window, cx, |this, candidates, window, cx| {
            let queue = candidates
                .iter()
                .filter(|candidate| this.matches(candidate, true))
                .map(|c| (c.repository.clone(), c.path.clone()))
                .collect();
            this.remove_queued(queue, true, window, cx);
        });
    }

    /// Choose what the rules match, on or off: to see it before anything goes.
    pub(super) fn choose_matching(&mut self, cx: &mut Context<Self>) {
        let Some(cleanup) = &self.cleanup else {
            return;
        };
        let matching = cleanup
            .candidates
            .iter()
            .filter(|candidate| self.matches(candidate, false))
            .map(|c| c.path.clone())
            .collect();
        if let Some(cleanup) = &mut self.cleanup {
            cleanup.chosen = matching;
            cx.notify();
        }
    }

    fn write_log(&self, path: &Path) {
        let Some(file) = &self.cleanup_log else {
            return;
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let written = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(file)
            .and_then(|mut log| writeln!(log, "{now} removed {}", path.display()));
        if let Err(error) = written {
            eprintln!("orcxide: {}: {error}", file.display());
        }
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
        self.remove_queued(queue, false, window, cx);
    }

    fn remove_queued(
        &mut self,
        mut queue: Vec<(PathBuf, PathBuf)>,
        by_rules: bool,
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
            changes: Changes::Keep,
        };
        let change = Change::Remove {
            repository,
            path: path.clone(),
            how,
        };
        self.change(change, window, cx, move |this, result, window, cx| {
            if result.is_ok() {
                if by_rules {
                    this.write_log(&path);
                }
                if let Some(cleanup) = &mut this.cleanup {
                    cleanup.candidates.retain(|c| c.path != path);
                }
                this.drop_workspace(&path, window, cx);
            }
            this.remove_queued(queue, by_rules, window, cx);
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
                .track_focus(&self.overlay_focus)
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
                        .child(tr("Clean up worktrees")),
                )
                .when(cleanup.reading, |list| list.child(tr("Reading…")))
                .children(rows)
                .child(
                    div()
                        .id("choose-matching")
                        .child(tr("Choose what the rules match"))
                        .on_click(cx.listener(|this, _, _, cx| this.choose_matching(cx))),
                )
                .child(
                    div()
                        .id("remove-chosen")
                        .child(trf(
                            "Remove {} chosen",
                            &[&cleanup.chosen.len().to_string()],
                        ))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.remove_chosen(window, cx)),
                        ),
                )
                .children(
                    cleanup
                        .log
                        .iter()
                        .map(|line| div().opacity(0.6).child(line.clone())),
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
