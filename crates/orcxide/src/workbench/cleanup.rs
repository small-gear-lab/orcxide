//! The worktrees with what each would leave behind, to remove the ones that are done with.

use crate::i18n::{tr, trf};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    Changes, ChatWithin, Loss, Removal, State, base_ref, landed, state, whole_loss,
};
use serde::{Deserialize, Serialize};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::details::name_of;
use super::dialog::button;
use super::removal::{chat_lines, found_lines};
use super::space::Space;
use crate::automations::Store;
use crate::backend::Change;
use crate::cleanup_rules::{Facts, Kept, Made, Reason, Rules, evaluate};
use crate::config::CleanupConfig;

pub(super) struct Candidate {
    pub(super) repository: PathBuf,
    pub(super) path: PathBuf,
    title: String,
    /// Absent when git could not say.
    state: Option<State>,
    /// What removing it would throw away; absent when git could not say.
    loss: Option<Loss>,
    pinned: bool,
    /// Its commits are all in the base already.
    landed: bool,
    made: Option<Made>,
}

/// How often the rules run.
const EVERY: Duration = Duration::from_secs(3600);
/// Before the first run, so that what runs in the worktrees has been seen.
const FIRST: Duration = Duration::from_secs(60);
/// How many past removals the list shows.
const SHOWN: usize = 10;

/// What one run of the rules did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Record {
    /// Seconds since 1970.
    pub(super) at: u64,
    pub(super) removed: Vec<String>,
    /// The workspaces a rule looked at and left, each with why.
    pub(super) kept: Vec<(String, String)>,
    pub(super) failed: Vec<String>,
}

/// What each rule would take now, for the page of the settings.
#[derive(Debug, Default)]
pub(super) struct Preview {
    pub(super) checking: bool,
    /// For each rule that has a match: its title, and the path and name of each workspace.
    pub(super) rules: Vec<(&'static str, Vec<(PathBuf, String)>)>,
}

/// The rules one at a time, each as if it alone were on.
fn single(days: (u32, u32), delete_ignored: bool) -> [(&'static str, Rules); 5] {
    let none = Rules {
        delete_ignored,
        ..Rules::default()
    };
    [
        (
            "Delete finished bot workspaces",
            Rules {
                bot_workspaces: true,
                ..none
            },
        ),
        (
            "Delete merged workspaces",
            Rules {
                merged: true,
                ..none
            },
        ),
        (
            "Delete unchanged workspaces",
            Rules {
                unchanged: Some(days.0),
                ..none
            },
        ),
        (
            "Delete inactive workspaces",
            Rules {
                inactive: Some(days.1),
                ..none
            },
        ),
        (
            "Delete released worker workspaces",
            Rules {
                orchestration_workers: true,
                ..none
            },
        ),
    ]
}

/// What stays of the clean up while its page is closed: the runs of the rules, and the sizes of the workspaces.
#[derive(Default)]
pub(super) struct Rounds {
    pub(super) space: Space,
    /// When the next one by itself is due.
    pub(super) next: Option<SystemTime>,
    pub(super) last: Option<Record>,
    pub(super) running: bool,
    /// What "Preview" found, until it is asked again.
    pub(super) preview: Option<Preview>,
}

/// The file of the last run, beside the log of the removals.
const LAST_RUN: &str = "cleanup-run.json";

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Why it stays, as the page words it.
fn why(kept: Kept) -> String {
    let said = match kept {
        Kept::RulesOff => "No rule on",
        Kept::Pinned => "Pinned",
        Kept::NoRuleMatched => "No rule matched",
        Kept::Waiting(elapsed, days) => {
            return trf(
                "Waiting {} of {} days",
                &[&elapsed.to_string(), &days.to_string()],
            );
        }
        Kept::RecentlyActive => "Used in the last hour",
        Kept::InUse => "In use",
        Kept::Unknown => "Couldn't read Git status",
        Kept::Changes => "Uncommitted changes",
        Kept::Unmerged => "Commits not merged",
        Kept::Ignored => "Ignored files",
    };
    tr(said).to_owned()
}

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
    /// The chats that the question says go with them.
    doomed: Vec<(PathBuf, Vec<ChatWithin>)>,
    /// What each workspace takes on disk, when that is shown.
    pub(super) space: bool,
}

impl Cleanup {
    /// Whether a worktree that could go holds changes; none when git did not say.
    pub(super) fn idle(&self, path: &PathBuf) -> Option<u64> {
        let found = self.candidates.iter().find(|c| c.path == *path)?;
        Some(found.state?.idle_seconds)
    }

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
        self.rounds.last = self
            .last_run_file()
            .and_then(|file| fs::read(file).ok())
            .and_then(|text| serde_json::from_slice(&text).ok());
        cx.spawn_in(window, async move |this, cx| {
            let mut wait = FIRST;
            loop {
                let due = SystemTime::now() + wait;
                if this
                    .update(cx, |this, _| this.rounds.next = Some(due))
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(wait).await;
                wait = EVERY;
                // Tidying up is done once, by the main window.
                let run = this.update_in(cx, |this, window, cx| {
                    if !this.is_secondary() {
                        this.run_rules(window, cx);
                    }
                });
                if run.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Follow rules that were changed in the window.
    pub(super) fn follow_cleanup(&mut self, rules: CleanupConfig) {
        self.rules = rules;
    }

    pub(super) const fn cleanup_rules(&self) -> &CleanupConfig {
        &self.rules
    }

    fn last_run_file(&self) -> Option<PathBuf> {
        Some(self.cleanup_log.as_ref()?.with_file_name(LAST_RUN))
    }

    /// Keep what a run did, to be shown until the next.
    fn finish_run(&mut self, mut record: Record) {
        record.at = now();
        if let Some(file) = self.last_run_file() {
            let written = serde_json::to_vec(&record)
                .map_err(std::io::Error::other)
                .and_then(|text| fs::write(&file, text));
            if let Err(error) = written {
                eprintln!("orcxide: {}: {error}", file.display());
            }
        }
        self.rounds.last = Some(record);
        self.rounds.running = false;
    }

    /// The worktrees that were made for workers, which are released since.
    fn made_for_workers(&self) -> Vec<(PathBuf, Made)> {
        let directory = self.cleanup_log.as_ref().and_then(|log| log.parent());
        directory.map_or_else(Vec::new, |directory| {
            crate::cli::made_worktrees(&Store::new(directory.to_path_buf()))
        })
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
    pub(super) fn read_candidates(
        &self,
        window: &Window,
        cx: &Context<Self>,
        then: impl FnOnce(&mut Self, Vec<Candidate>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let made = self.made_for_workers();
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
                    landed: false,
                    made: made
                        .iter()
                        .find(|(path, _)| *path == worktree.path)
                        .map(|&(_, made)| made),
                })
            })
            .collect();
        let listed = self.with_task_folders(listed, |candidate| &candidate.path);
        let reading = cx.background_spawn(async move {
            listed
                .into_iter()
                .map(|(candidate, folder)| {
                    let base = base_ref(&candidate.repository).ok();
                    let found = base
                        .as_ref()
                        .and_then(|base| state(&candidate.path, base).ok());
                    // Asked only of a branch with commits, which the others have none of.
                    let landed = found.is_some_and(|s| s.ahead > 0)
                        && base.is_some_and(|base| landed(&candidate.path, &base));
                    let loss = whole_loss(folder.as_ref(), &candidate.path);
                    // `loss` also sees untracked files that the settings of git hide from `state`.
                    let hidden = loss.as_ref().is_some_and(holds_changes);
                    Candidate {
                        state: found.map(|state| State {
                            changed: state.changed || hidden,
                            ..state
                        }),
                        loss,
                        landed,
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
                .unsaved_anywhere(cx)
                .iter()
                .any(|file| file.starts_with(path))
            || self
                .other_windows(cx)
                .iter()
                .any(|other| other.workbench.read(cx).holds(Some(path)))
    }

    /// The rule of `rules` that would remove it now, or why it stays.
    pub(super) fn judge(
        &self,
        candidate: &Candidate,
        rules: Rules,
        cx: &App,
    ) -> Result<Reason, Kept> {
        let facts = Facts {
            pinned: candidate.pinned,
            in_use: self.in_use(&candidate.path, cx),
            state: candidate.state,
            loss: candidate.loss.as_ref(),
            landed: candidate.landed,
            made: candidate.made,
        };
        evaluate(rules, &facts)
    }

    /// What the rules that are on say of `candidates`: those to remove, and a record with those they leave.
    pub(super) fn sorted_out(
        &self,
        candidates: Vec<Candidate>,
        cx: &App,
    ) -> (Vec<Candidate>, Record) {
        let mut record = Record::default();
        let mut matching = Vec::new();
        for candidate in candidates {
            let rules = self.rules.rules(&candidate.repository);
            match self.judge(&candidate, rules, cx) {
                Ok(_) => matching.push(candidate),
                Err(Kept::RulesOff | Kept::NoRuleMatched) => {}
                Err(kept) => record.kept.push((candidate.title, why(kept))),
            }
        }
        (matching, record)
    }

    /// Read what each rule would take now, for the projects that follow the rules of this page.
    pub(super) fn preview_rules(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.rounds.preview = Some(Preview {
            checking: true,
            rules: Vec::new(),
        });
        cx.notify();
        self.read_candidates(window, cx, |this, candidates, _, cx| {
            let rules = &this.rules;
            let followed = candidates
                .iter()
                .filter(|c| !rules.repositories.contains_key(&c.repository));
            let followed: Vec<&Candidate> = followed.collect();
            let delete_ignored = rules.rules(Path::new("")).delete_ignored;
            let days = (rules.unchanged_days, rules.of(Path::new("")).1);
            let found = single(days, delete_ignored)
                .into_iter()
                .filter_map(|(title, only)| {
                    let taken: Vec<_> = followed
                        .iter()
                        .filter(|c| this.judge(c, only, cx).is_ok())
                        .map(|c| (c.path.clone(), c.title.clone()))
                        .collect();
                    (!taken.is_empty()).then_some((title, taken))
                })
                .collect();
            this.rounds.preview = Some(Preview {
                checking: false,
                rules: found,
            });
        });
    }

    /// "Pin & keep": no rule takes a pinned workspace.
    pub(super) fn pin_and_keep(&mut self, path: &Path, window: &Window, cx: &mut Context<Self>) {
        if let Some(preview) = &mut self.rounds.preview {
            for (_, taken) in &mut preview.rules {
                taken.retain(|(held, _)| held != path);
            }
            preview.rules.retain(|(_, taken)| !taken.is_empty());
        }
        self.change_details(path.to_owned(), |details| details.pinned = true, window, cx);
    }

    /// Whether any project has a rule on.
    pub(super) fn any_rule(&self) -> bool {
        self.sidebar
            .projects
            .iter()
            .any(|p| self.rules.rules(&p.repository.path).any())
    }

    /// Remove what the rules that are on match.
    pub(super) fn run_rules(&mut self, window: &Window, cx: &Context<Self>) {
        if self.rounds.running || !self.any_rule() {
            return;
        }
        self.rounds.running = true;
        self.read_candidates(window, cx, |this, candidates, window, cx| {
            let (matching, record) = this.sorted_out(candidates, cx);
            this.remove_by_rules(&matching, record, window, cx);
        });
    }

    /// Remove `matching` as a run of the rules, which is written down.
    pub(super) fn remove_by_rules(
        &mut self,
        matching: &[Candidate],
        record: Record,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.rounds.running = true;
        let queue = matching
            .iter()
            .map(|c| (c.repository.clone(), c.path.clone()))
            .collect();
        self.remove_queued(queue, Some(record), Vec::new(), window, cx);
    }

    /// Choose what the rules match, on or off: to see it before anything goes.
    pub(super) fn choose_matching(&mut self, cx: &mut Context<Self>) {
        let Some(cleanup) = &self.cleanup else {
            return;
        };
        // With no rule on, the one of the inactive workspaces shows what there is to clear out.
        let asked = |candidate: &&Candidate| {
            let mut rules = self.rules.rules(&candidate.repository);
            if !rules.any() {
                rules.inactive = Some(self.rules.of(&candidate.repository).1);
            }
            self.judge(candidate, rules, cx).is_ok()
        };
        let matching = cleanup
            .candidates
            .iter()
            .filter(asked)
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
        let now = now();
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
        let going: Vec<PathBuf> = chosen.iter().map(|(_, path, _)| path.clone()).collect();
        if self.refuses_unsaved(&going, cx) {
            return;
        }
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
        let chats: Vec<_> = chosen
            .iter()
            .map(|(_, path, _)| self.chats_going_with(path, cx))
            .collect();
        let chosen = self.with_task_folders(chosen, |chosen| &chosen.1);
        let looking = cx.background_spawn(async move {
            chosen
                .into_iter()
                .map(|(chosen, folder)| {
                    let found = whole_loss(folder.as_ref(), &chosen.1);
                    (chosen, found)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = looking.await;
            let mut going = Vec::new();
            for found in chats {
                going.push(found.await);
            }
            let _ = this.update(cx, |this, cx| this.say_losses(ticket, found, going, cx));
        })
        .detach();
    }

    /// Put what git found in the question, when it is still the one that asked for it.
    fn say_losses(
        &mut self,
        ticket: u64,
        found: Vec<(Chosen, Option<Loss>)>,
        going: Vec<Vec<ChatWithin>>,
        cx: &mut Context<Self>,
    ) {
        let deletes = if found.len() == 1 {
            tr("Deletes this workspace from disk. Merged branches are deleted too.")
        } else {
            tr("Deletes these workspaces from disk. Merged branches are deleted too.")
        };
        let mut lines = vec![Line::Text(deletes.to_owned())];
        let mut asked = Vec::new();
        let mut doomed = Vec::new();
        for (((repository, path, name), found), chats) in found.into_iter().zip(going) {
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
            lines.extend(chat_lines(&chats));
            doomed.push((path.clone(), chats));
            asked.push((repository, path));
        }
        if let Some(confirmation) = self.confirmation.as_mut().filter(|c| c.ticket == ticket) {
            confirmation.lines = lines;
            confirmation.waiting = false;
            if let Some(cleanup) = &mut self.cleanup {
                cleanup.asked = asked;
                cleanup.doomed = doomed;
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
        self.care.doomed = std::mem::take(&mut cleanup.doomed);
        self.remove_queued(queue, None, Vec::new(), window, cx);
    }

    /// Remove the queued ones from the last on, and then say all that failed: each change forgets the problem of
    /// the one before. With a `record`, the rules remove them.
    fn remove_queued(
        &mut self,
        mut queue: Vec<(PathBuf, PathBuf)>,
        mut record: Option<Record>,
        mut failures: Vec<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some((repository, path)) = queue.pop() else {
            if let Some(mut record) = record {
                record.failed.clone_from(&failures);
                self.finish_run(record);
            }
            if !failures.is_empty() {
                self.sidebar.report(failures.join("\n"));
            }
            cx.notify();
            return;
        };
        // The ones before may have taken long, and someone may have started to use it since.
        if let Some(run) = &mut record
            && self.in_use(&path, cx)
        {
            run.kept
                .push((path.display().to_string(), why(Kept::InUse)));
            self.remove_queued(queue, record, failures, window, cx);
            return;
        }
        if let Some(said) = self.unsaved_refusal(&path, cx) {
            failures.push(said);
            self.remove_queued(queue, record, failures, window, cx);
            return;
        }
        let how = Removal {
            archive_must_succeed: false,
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
                    if let Some(run) = &mut record {
                        this.write_log(&path);
                        run.removed.push(path.display().to_string());
                    }
                    if let Some(cleanup) = &mut this.cleanup {
                        cleanup.candidates.retain(|c| c.path != path);
                        this.rounds.space.forget(&path, this.cleanup_log.as_deref());
                    }
                    // What the rules remove keeps its chats: no question named them.
                    if record.is_none() {
                        this.delete_doomed_chats(&path, cx);
                    }
                    this.drop_workspace(&path, window, cx);
                }
                Err(problem) => failures.push(format!("{}: {problem}", path.display())),
            }
            this.remove_queued(queue, record, failures, window, cx);
        });
    }

    /// For each of them, what a removal would take with it.
    pub(super) fn lines_of(&self, candidates: &[Candidate], cx: &App) -> Vec<Line> {
        let mut lines = Vec::new();
        for candidate in candidates {
            lines.push(Line::Heading(candidate.title.clone()));
            lines.push(Line::Text(candidate.path.display().to_string()));
            lines.extend(found_lines(candidate.loss.as_ref()));
            lines.extend(self.going_with(&candidate.path, cx));
        }
        lines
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
        let space = cleanup.space;
        let list = button("cleanup-list", tr("Clean up worktrees"), !space, cx)
            .debug_selector(|| "cleanup-list".to_owned())
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(cleanup) = &mut this.cleanup {
                    cleanup.space = false;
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
        let shown = if cleanup.space {
            self.space_view(cx)
        } else {
            self.cleanup_rows(cleanup, cx)
        };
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
