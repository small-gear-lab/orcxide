//! The worktrees with what each would leave behind, to remove the ones that are done with.

use crate::i18n::{tr, trf};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Changes, Loss, Removal, State, base_ref, loss, state};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::details::name_of;
use super::dialog::button;
use super::removal::found_lines;
use super::space::Space;
use crate::backend::Change;
use crate::config::CleanupConfig;

struct Candidate {
    repository: PathBuf,
    path: PathBuf,
    title: String,
    /// Absent when git could not say.
    state: Option<State>,
    /// What removing it would throw away; absent when git could not say.
    loss: Option<Loss>,
    pinned: bool,
}

/// How often the rules run.
const EVERY: Duration = Duration::from_secs(3600);
/// Before the first run, so that what runs in the worktrees has been seen.
const FIRST: Duration = Duration::from_secs(60);
/// How many past removals the list shows.
const SHOWN: usize = 10;

/// The repository, path and name of a workspace chosen for removal.
type Chosen = (PathBuf, PathBuf, String);

#[derive(Default)]
pub(super) struct Cleanup {
    candidates: Vec<Candidate>,
    pub(super) chosen: BTreeSet<PathBuf>,
    reading: bool,
    /// What the rules removed before, the latest last.
    log: Vec<String>,
    /// What the question that is open would remove, by repository and path.
    asked: Vec<(PathBuf, PathBuf)>,
    /// What each workspace takes on disk, when that is shown.
    pub(super) space: Option<Space>,
}

impl Cleanup {
    /// Whether a worktree that could go holds changes; none when git did not say.
    pub(super) fn changed(&self, path: &PathBuf) -> Option<bool> {
        let found = self.candidates.iter().find(|c| c.path == *path)?;
        Some(found.state?.changed)
    }
}

fn age(seconds: u64) -> String {
    match seconds {
        0..3600 => tr("just now").to_owned(),
        3600..86_400 => trf("{} h idle", &[&(seconds / 3600).to_string()]),
        _ => trf("{} d idle", &[&(seconds / 86_400).to_string()]),
    }
}

/// Whether it holds changes that are not committed, also in files git does not follow.
const fn holds_changes(loss: &Loss) -> bool {
    !loss.changed.is_empty() || !loss.untracked.is_empty()
}

fn summary(state: Option<State>, loss: Option<&Loss>) -> String {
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
    if loss.is_some_and(|loss| !loss.ignored.is_empty()) {
        parts.push(tr("ignored files").to_owned());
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
                    loss: None,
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
                .map(|candidate| {
                    let found = base_ref(&candidate.repository)
                        .and_then(|base| state(&candidate.path, &base))
                        .ok();
                    let loss = loss(&candidate.path).ok();
                    // `loss` also sees untracked files that the settings of git hide from `state`.
                    let hidden = loss.as_ref().is_some_and(holds_changes);
                    Candidate {
                        state: found.map(|state| State {
                            changed: state.changed || hidden,
                            ..state
                        }),
                        loss,
                        ..candidate
                    }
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

    /// Whether a terminal, an agent, a program or an unsaved file of the editor is in it.
    pub(super) fn in_use(&self, path: &PathBuf, cx: &App) -> bool {
        self.workspaces
            .iter()
            .any(|w| w.path.as_ref() == Some(path) && !(w.tabs.is_empty() && w.asleep.is_empty()))
            || self.usage.is_running(path)
            // Notes that were not sent are the user's, and go with a worktree: the rules leave it.
            || self.notes_under(path) > 0
            || self
                .unsaved_files(cx)
                .iter()
                .any(|file| file.starts_with(path))
    }

    /// Whether the rules would remove it: nothing is in it that would be lost, nobody is using it, and it was left
    /// alone long enough. Ignored files count as lost unless the settings say otherwise. With `only_enabled`, also
    /// whether the rules are on.
    fn matches(&self, candidate: &Candidate, only_enabled: bool, cx: &App) -> bool {
        let (enabled, days) = self.rules.of(&candidate.repository);
        let ignored = self.rules.deletes_ignored(&candidate.repository);
        (enabled || !only_enabled)
            && !candidate.pinned
            && !self.in_use(&candidate.path, cx)
            && candidate.state.is_some_and(|state| {
                !state.changed && state.ahead == 0 && state.idle_seconds >= u64::from(days) * 86_400
            })
            // `commits` also counts when there is no branch to compare with, as for a detached `HEAD`.
            && candidate.loss.as_ref().is_some_and(|loss| {
                !holds_changes(loss) && loss.commits == 0 && (ignored || loss.ignored.is_empty())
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
                .filter(|candidate| this.matches(candidate, true, cx))
                .map(|c| (c.repository.clone(), c.path.clone()))
                .collect();
            this.remove_queued(queue, true, Vec::new(), window, cx);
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
            .filter(|candidate| self.matches(candidate, false, cx))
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

    /// Ask before the chosen ones are removed, and say for each what goes with it.
    pub(super) fn ask_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cleanup) = &self.cleanup else {
            return;
        };
        let chosen: Vec<Chosen> = cleanup
            .candidates
            .iter()
            .filter(|c| cleanup.chosen.contains(&c.path))
            .map(|c| (c.repository.clone(), c.path.clone(), c.title.clone()))
            .collect();
        let title = match chosen.as_slice() {
            [] => return,
            [(_, _, name)] => trf("Remove {}?", &[name]),
            many => trf("Remove {} workspaces?", &[&many.len().to_string()]),
        };
        let ticket = self.next_id();
        let lines = vec![Line::Text(tr("Checking for changes…").to_owned())];
        let remove = Choice::new("remove", "Remove", true, |this, window, cx| {
            this.remove_asked(window, cx);
        });
        let mut confirmation = Confirmation::new(title, lines, vec![remove], ticket, cx);
        confirmation.waiting = true;
        if let Some(cleanup) = &mut self.cleanup {
            cleanup.asked.clear();
        }
        self.ask_confirmation(confirmation, window, cx);
        let looking = cx.background_spawn(async move {
            chosen
                .into_iter()
                .map(|chosen| {
                    let found = loss(&chosen.1).ok();
                    (chosen, found)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = looking.await;
            let _ = this.update(cx, |this, cx| this.say_losses(ticket, found, cx));
        })
        .detach();
    }

    /// Put what git found in the question, when it is still the one that asked for it.
    fn say_losses(
        &mut self,
        ticket: u64,
        found: Vec<(Chosen, Option<Loss>)>,
        cx: &mut Context<Self>,
    ) {
        let deletes = if found.len() == 1 {
            tr("Deletes this workspace from disk. Merged branches are deleted too.")
        } else {
            tr("Deletes these workspaces from disk. Merged branches are deleted too.")
        };
        let mut lines = vec![Line::Text(deletes.to_owned())];
        let mut asked = Vec::new();
        for ((repository, path, name), found) in found {
            lines.push(Line::Heading(name));
            lines.push(Line::Text(path.display().to_string()));
            // Changed since the list was read: the list removes nothing with changes, so this one stays.
            if found.as_ref().is_some_and(holds_changes) {
                lines.push(Line::Warning(
                    tr("Kept: it has uncommitted or untracked changes now").to_owned(),
                ));
                continue;
            }
            lines.extend(found_lines(found.as_ref()));
            lines.extend(self.going_with(&path, cx));
            asked.push((repository, path));
        }
        if let Some(confirmation) = self.confirmation.as_mut().filter(|c| c.ticket == ticket) {
            confirmation.lines = lines;
            confirmation.waiting = false;
            if let Some(cleanup) = &mut self.cleanup {
                cleanup.asked = asked;
            }
            cx.notify();
        }
    }

    /// Remove what was agreed to, one after another. Nothing is forced, so git refuses changes made since.
    fn remove_asked(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(cleanup) = &mut self.cleanup else {
            return;
        };
        let queue = std::mem::take(&mut cleanup.asked);
        cleanup.chosen.clear();
        self.remove_queued(queue, false, Vec::new(), window, cx);
    }

    /// Remove the queued ones from the last on, and then say all that failed: each change forgets the problem of
    /// the one before.
    fn remove_queued(
        &mut self,
        mut queue: Vec<(PathBuf, PathBuf)>,
        by_rules: bool,
        mut failures: Vec<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some((repository, path)) = queue.pop() else {
            if !failures.is_empty() {
                self.sidebar.report(failures.join("\n"));
            }
            return;
        };
        // The ones before may have taken long, and someone may have started to use it since.
        if by_rules && self.in_use(&path, cx) {
            self.remove_queued(queue, by_rules, failures, window, cx);
            return;
        }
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
            match result {
                Ok(_) => {
                    if by_rules {
                        this.write_log(&path);
                    }
                    if let Some(cleanup) = &mut this.cleanup {
                        cleanup.candidates.retain(|c| c.path != path);
                        if let Some(space) = &mut cleanup.space {
                            space.forget(&path);
                        }
                    }
                    this.drop_workspace(&path, window, cx);
                }
                Err(problem) => failures.push(format!("{}: {problem}", path.display())),
            }
            this.remove_queued(queue, by_rules, failures, window, cx);
        });
    }

    fn cleanup_rows(&self, cleanup: &Cleanup, cx: &Context<Self>) -> Vec<AnyElement> {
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
                .child(div().opacity(0.7).child(summary(c.state, c.loss.as_ref())))
                .child(div().opacity(0.7).child(size))
                .on_click(cx.listener(move |this, _, _, cx| this.choose_candidate(&path, cx)))
                .into_any_element()
        });
        let matching = div()
            .id("choose-matching")
            .child(tr("Choose what the rules match"))
            .on_click(cx.listener(|this, _, _, cx| this.choose_matching(cx)));
        let remove = div()
            .id("remove-chosen")
            .child(trf(
                "Remove {} chosen",
                &[&cleanup.chosen.len().to_string()],
            ))
            .on_click(cx.listener(|this, _, window, cx| this.ask_chosen(window, cx)));
        rows.chain([matching.into_any_element(), remove.into_any_element()])
            .chain(
                cleanup
                    .log
                    .iter()
                    .map(|line| div().opacity(0.6).child(line.clone()).into_any_element()),
            )
            .collect()
    }

    /// The two views of the workspaces: what each would leave behind, and what each takes on disk.
    fn cleanup_tabs(cleanup: &Cleanup, cx: &Context<Self>) -> Div {
        let space = cleanup.space.is_some();
        let list = button("cleanup-list", tr("Clean up worktrees"), !space, cx)
            .debug_selector(|| "cleanup-list".to_owned())
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(cleanup) = &mut this.cleanup {
                    cleanup.space = None;
                    cx.notify();
                }
            }));
        let sizes = button("cleanup-space", tr("Space"), space, cx)
            .debug_selector(|| "cleanup-space".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.show_space(window, cx)));
        div().flex().gap_2().child(list).child(sizes)
    }

    pub(super) fn cleanup(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let cleanup = self.cleanup.as_ref()?;
        let shown = cleanup.space.as_ref().map_or_else(
            || self.cleanup_rows(cleanup, cx),
            |space| self.space_view(space, cx),
        );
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
                .child(Self::cleanup_tabs(cleanup, cx))
                .when(cleanup.reading, |list| list.child(tr("Reading…")))
                .children(shown),
        )
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::{Loss, State};

    use super::summary;

    #[test]
    fn what_would_be_left_behind_is_said() {
        let state = State {
            changed: true,
            ahead: 2,
            idle_seconds: 200_000,
        };
        assert_eq!(
            summary(Some(state), None),
            "2 d idle · uncommitted changes · 2 commits not merged"
        );
        let loss = Loss {
            ignored: vec!["target/".to_owned()],
            ..Loss::default()
        };
        assert_eq!(
            summary(Some(state), Some(&loss)),
            "2 d idle · uncommitted changes · 2 commits not merged · ignored files"
        );
        assert_eq!(summary(None, None), "unknown");
    }
}
