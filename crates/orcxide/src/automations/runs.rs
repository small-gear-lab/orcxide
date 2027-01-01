// What is kept of a run, how many runs there are of one automation and how much of its output is kept follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/automations/history/automation-run.ts
//   src/shared/automations/history/automation-run-retention.ts
//   src/main/persistence/scheduling-automations/automation-run-operations.ts
//   src/main/persistence/scheduling-automations/automation-run-occurrence-folding.ts
//   src/main/automations/launch/automation-launch.ts
//   src/shared/automations/scheduling/automation-start-retry.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The runs of the automations, and what each printed.

use std::collections::BTreeSet;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{Checked, History, Outcome, Store};

/// How many runs are remembered of one automation.
const RUNS: usize = 100;
/// How many bytes of what a run printed are kept, the newest ones.
const OUTPUT: usize = 256 * 1024;
/// How long after a start that could not be made the next is, each time: 2, 5, 15 and 30 minutes.
const START_RETRY_DELAYS: [i64; 4] = [2 * 60, 5 * 60, 15 * 60, 30 * 60];

/// How a run was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    Scheduled,
    Manual,
    /// Something on GitHub, or a webhook.
    Event,
}

/// How a run that started in a terminal ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    Completed,
    Failed,
    /// Its terminal went away before its agent said it was done.
    Closed,
}

/// What a run used of its model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunUsage {
    pub tokens: u64,
    /// The estimated cost as it is said, such as `$0.42`; none when a model has no price.
    pub cost: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub at: i64,
    pub outcome: Outcome,
    /// Tells it from the other runs; runs of before have none, and nothing of what they printed.
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub cause: Option<Cause>,
    /// The daemon of its terminal, while there is something to follow.
    #[serde(default)]
    pub daemon: Option<String>,
    #[serde(default)]
    pub ended: Option<Ended>,
    /// When it was seen to have ended, from which its terminal is kept a while.
    #[serde(default)]
    pub ended_at: Option<i64>,
    /// How often it happened, when repeats were counted into it; 0 and 1 are once.
    #[serde(default)]
    pub times: u32,
    /// When the newest repeat was.
    #[serde(default)]
    pub last_at: Option<i64>,
    /// Why it was skipped.
    #[serde(default)]
    pub why: Option<String>,
    /// What the check before it gave, when that skipped it.
    #[serde(default)]
    pub checked: Option<Checked>,
    /// The address of the event that started it.
    #[serde(default)]
    pub event: Option<String>,
    /// Where its agent worked.
    #[serde(default)]
    pub workspace: Option<PathBuf>,
    /// Whether `workspace` was made for this run, and not one that was there.
    #[serde(default)]
    pub made_workspace: bool,
    /// What it was given, when that is more than the prompt of the automation: an event is in it.
    #[serde(default)]
    pub prompt: Option<String>,
    /// The last message of its agent.
    #[serde(default)]
    pub answer: Option<String>,
    #[serde(default)]
    pub usage: Option<RunUsage>,
    /// Where its agent reports, for the tab that shows its terminal.
    #[serde(default)]
    pub status_file: Option<PathBuf>,
    /// The other terminals opened for it, those of the setup and the default tabs, with their titles.
    #[serde(default)]
    pub tabs: Vec<(String, u64)>,
    /// Nothing started for a reason that passes: a scheduled one is tried again.
    #[serde(default)]
    pub retryable: bool,
    /// The run whose occurrence this one tries again.
    #[serde(default)]
    pub retry_of: Option<String>,
}

impl Run {
    /// An id that no other run has.
    pub fn id() -> String {
        static MADE: AtomicU32 = AtomicU32::new(0);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let number = MADE.fetch_add(1, Ordering::Relaxed);
        format!("{now}-{}-{number}", std::process::id())
    }

    pub fn new(at: i64, outcome: Outcome, cause: Cause) -> Self {
        Self {
            at,
            outcome,
            id: Self::id(),
            cause: Some(cause),
            daemon: None,
            ended: None,
            ended_at: None,
            times: 1,
            last_at: None,
            why: None,
            checked: None,
            event: None,
            workspace: None,
            made_workspace: false,
            prompt: None,
            answer: None,
            usage: None,
            status_file: None,
            tabs: Vec::new(),
            retryable: false,
            retry_of: None,
        }
    }
}

impl Run {
    /// The time it is listed under: that of its newest repeat.
    pub fn listed_at(&self) -> i64 {
        self.last_at.map_or(self.at, |last| last.max(self.at))
    }

    /// Whether `next` is this one again: nothing could start either, for the same reason. A check that says no and
    /// what the user started are written down each time.
    fn repeats(&self, next: &Self) -> bool {
        let nothing_started = matches!(
            next.outcome,
            Outcome::Missed | Outcome::Skipped | Outcome::Failed(_)
        );
        nothing_started
            // Each attempt at an occurrence counts towards the last one.
            && !self.retryable
            && !next.retryable
            // A skip with no reason given cannot be told to be the same one.
            && (next.outcome != Outcome::Skipped || next.why.is_some())
            && next.cause != Some(Cause::Manual)
            && self.outcome == next.outcome
            && self.cause == next.cause
            && self.why == next.why
            && self.checked.is_none()
            && next.checked.is_none()
            && self.made_workspace == next.made_workspace
            && !next.made_workspace
    }

    /// Count `next` into this one, which then holds the event of `next`.
    fn count(&mut self, next: Self) {
        self.times = self.times.max(1) + 1;
        // A late one is counted but does not move the newest back.
        self.last_at = Some(self.listed_at().max(next.at));
        if next.event.is_some() {
            self.event = next.event;
            self.prompt = next.prompt;
        }
    }
}

/// The first attempt of the newest scheduled occurrence in `runs`, when none of its attempts could start and another
/// is due. Run now, or a Rerun, does the job too.
fn start_retry_due(runs: &[Run], now: i64) -> Option<String> {
    let scheduled = |run: &&Run| run.cause == Some(Cause::Scheduled);
    let latest = runs.iter().rev().find(scheduled)?;
    if !latest.retryable {
        return None;
    }
    let first = latest.retry_of.as_ref().unwrap_or(&latest.id);
    let since = runs.iter().position(|run| run.id == *first)?;
    let ran_by_hand = runs[since..].iter().any(|run| {
        run.cause == Some(Cause::Manual)
            && !matches!(run.outcome, Outcome::Skipped | Outcome::Missed)
    });
    let attempts = runs[since..].iter().filter(scheduled).count();
    // After the last delay the occurrence is given up.
    let delay = START_RETRY_DELAYS.get(attempts.checked_sub(1)?)?;
    (!ran_by_hand && now >= latest.at + delay).then(|| first.clone())
}

/// How many terminals of finished runs each automation keeps, and for how long the others stay, in seconds.
const TERMINALS_KEPT: usize = 3;
const TERMINAL_GRACE: i64 = 10 * 60;

impl Store {
    /// The file of what a run printed; none for a name that is not one of a run.
    fn output_file(&self, id: &str) -> Option<PathBuf> {
        let ours = !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit() || b == b'-');
        ours.then(|| self.directory.join("automation-output").join(id))
    }

    /// Remove what runs printed; one that cannot be removed only takes room.
    pub(super) fn forget_output(&self, runs: &[Run]) {
        for file in runs.iter().filter_map(|run| self.output_file(&run.id)) {
            let _ = fs::remove_file(file);
        }
    }

    /// Put a run at the end of those of `name`, or count it into the last one when it is that one again, and drop the
    /// oldest ones that are too many.
    pub(super) fn add(&self, history: &mut History, name: &str, run: Run) {
        let runs = history.runs.entry(name.to_owned()).or_default();
        if let Some(last) = runs.last_mut().filter(|last| last.repeats(&run)) {
            last.count(run);
            return;
        }
        runs.push(run);
        let extra = runs.len().saturating_sub(RUNS);
        self.forget_output(&runs.drain(..extra).collect::<Vec<_>>());
    }

    /// The automations of a schedule for which another attempt to start is due, each with the run that was the first.
    pub fn retries_due(&self, now: i64) -> Result<Vec<(super::Automation, String)>, String> {
        let history = self.history()?;
        let all = self.automations()?.into_iter();
        let scheduled = all.filter(|a| a.on.is_none() && a.once.is_none() && !a.paused);
        Ok(scheduled
            .filter_map(|automation| {
                let first = start_retry_due(history.runs.get(&automation.name)?, now)?;
                Some((automation, first))
            })
            .collect())
    }

    pub fn record(&self, name: &str, run: Run) -> Result<(), String> {
        let _held = self.lock()?;
        let mut history = self.history()?;
        self.add(&mut history, name, run);
        self.write("automation-runs.json", &history)
    }

    /// The runs whose terminals are followed, each with the name of its automation.
    pub fn unfinished(&self) -> Result<Vec<(String, Run)>, String> {
        let history = self.history()?;
        let runs = history.runs.into_iter().flat_map(|(name, runs)| {
            let open = runs
                .into_iter()
                .filter(|run| run.ended.is_none() && run.daemon.is_some());
            open.map(move |run| (name.clone(), run))
        });
        Ok(runs.collect())
    }

    /// The worktrees that were made for runs that are all over; none when the history cannot be read.
    pub fn finished_worktrees(&self) -> Vec<PathBuf> {
        let Ok(history) = self.history() else {
            return Vec::new();
        };
        let going = |run: &Run| run.ended.is_none() && run.daemon.is_some();
        let runs = || history.runs.values().flatten();
        runs()
            .filter(|run| run.made_workspace && !going(run))
            .filter_map(|run| run.workspace.clone())
            .filter(|path| !runs().any(|run| going(run) && run.workspace.as_ref() == Some(path)))
            .collect()
    }

    /// Write down what the agent of a run said and used; what is not known stays as it was.
    pub fn report(
        &self,
        name: &str,
        id: &str,
        answer: Option<String>,
        usage: Option<RunUsage>,
    ) -> Result<(), String> {
        if answer.is_none() && usage.is_none() {
            return Ok(());
        }
        let _held = self.lock()?;
        let mut history = self.history()?;
        let runs = history.runs.get_mut(name);
        let Some(run) = runs.and_then(|runs| runs.iter_mut().find(|run| run.id == id)) else {
            return Ok(());
        };
        run.answer = answer.or_else(|| run.answer.take());
        run.usage = usage.or_else(|| run.usage.take());
        self.write("automation-runs.json", &history)
    }

    pub fn finish(&self, name: &str, id: &str, ended: Ended) -> Result<(), String> {
        let _held = self.lock()?;
        let mut history = self.history()?;
        let runs = history.runs.get_mut(name);
        // It may have been removed meanwhile.
        let Some(run) = runs.and_then(|runs| runs.iter_mut().find(|run| run.id == id)) else {
            return Ok(());
        };
        run.ended = Some(ended);
        run.ended_at = Some(jiff::Timestamp::now().as_second());
        self.write("automation-runs.json", &history)
    }

    /// Let go of the terminal of a run that is over, which was closed or is gone.
    pub fn released(&self, name: &str, id: &str) -> Result<(), String> {
        let _held = self.lock()?;
        let mut history = self.history()?;
        let runs = history.runs.get_mut(name);
        let Some(run) = runs.and_then(|runs| runs.iter_mut().find(|run| run.id == id)) else {
            return Ok(());
        };
        run.daemon = None;
        self.write("automation-runs.json", &history)
    }

    /// The runs that are over and still hold a terminal of the daemon `daemon` that nobody has looked at, older than
    /// the newest few of their automation and over for long enough: the name, the run and the terminal. With them
    /// those whose terminal is not among `sessions`, with no terminal to close.
    // As `run-terminal-retention.ts` of Orca (https://github.com/stablyai/orca), commit ff0a65441.
    // Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.
    pub fn retired_terminals(
        &self,
        daemon: &str,
        sessions: &[u64],
        now: i64,
    ) -> Result<Vec<(String, String, Option<u64>)>, String> {
        let mut retired = Vec::new();
        for (name, runs) in self.history()?.runs {
            let mut held: BTreeSet<u64> = BTreeSet::new();
            let mut kept = 0;
            // The newest first: a terminal that was used again is that of its newest run.
            for run in runs.iter().rev() {
                let Outcome::Started(terminal) = run.outcome else {
                    continue;
                };
                if run.daemon.as_deref() != Some(daemon) {
                    continue;
                }
                if !sessions.contains(&terminal) {
                    if run.ended.is_some() {
                        retired.push((name.clone(), run.id.clone(), None));
                    }
                    continue;
                }
                if !held.insert(terminal) {
                    continue;
                }
                if kept < TERMINALS_KEPT {
                    kept += 1;
                    continue;
                }
                let over = run.ended_at.is_some_and(|at| now - at >= TERMINAL_GRACE);
                let status = run.status_file.as_deref();
                let looked = status.is_some_and(|file| file.with_extension("seen").exists());
                // One whose agent took another turn is at work again, or the user's.
                let done = status
                    .and_then(|file| fs::read_to_string(file).ok())
                    .is_some_and(|said| said.starts_with("done") || said.starts_with("exited"));
                // A worktree of its own keeps its conversation where it can be carried on.
                if over && done && !looked && !run.made_workspace {
                    retired.push((name.clone(), run.id.clone(), Some(terminal)));
                }
            }
        }
        Ok(retired)
    }

    /// Whether a run that is over still holds a terminal.
    pub fn holds_finished_terminals(&self) -> Result<bool, String> {
        Ok(self
            .history()?
            .runs
            .values()
            .flatten()
            .any(|run| run.ended.is_some() && run.daemon.is_some()))
    }

    /// Keep the newest of `text` as what the run has printed, in place of what was kept before.
    pub fn keep_output(&self, name: &str, id: &str, text: &str) -> Result<(), String> {
        // Held, so that nothing is written for a run that was removed meanwhile.
        let _held = self.lock()?;
        let history = self.history()?;
        let runs = history.runs.get(name);
        let known = runs.is_some_and(|runs| runs.iter().any(|run| run.id == id));
        let Some(file) = self.output_file(id).filter(|_| known) else {
            return Ok(());
        };
        let mut start = text.len().saturating_sub(OUTPUT);
        while !text.is_char_boundary(start) {
            start += 1;
        }
        let write = || -> io::Result<()> {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(self.directory.join("automation-output"))?;
            // It can hold what an agent was told in secret: only the user reads it.
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&file)?
                .write_all(&text.as_bytes()[start..])
        };
        write().map_err(|error| format!("{}: {error}", file.display()))
    }

    /// What the run printed; none when nothing was kept.
    pub fn output(&self, id: &str) -> Option<String> {
        fs::read_to_string(self.output_file(id)?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automations::Automation;

    #[test]
    fn a_start_that_could_not_be_made_is_tried_again_after_longer_each_time() {
        let mut runs = Vec::new();
        let mut at = 1000;
        for delay in [120, 300, 900, 1800] {
            let mut run = Run::new(at, Outcome::Skipped, Cause::Scheduled);
            run.retryable = true;
            run.retry_of = runs.first().map(|first: &Run| first.id.clone());
            runs.push(run);
            let first = runs[0].id.clone();
            assert_eq!(start_retry_due(&runs, at + delay - 1), None);
            assert_eq!(start_retry_due(&runs, at + delay), Some(first));
            at += delay;
        }
        // The fifth is the last.
        let mut run = Run::new(at, Outcome::Skipped, Cause::Scheduled);
        run.retryable = true;
        run.retry_of = Some(runs[0].id.clone());
        runs.push(run);
        assert_eq!(start_retry_due(&runs, at + 100_000), None);
        // Run by hand, it is done; one that did not start by hand changes nothing.
        runs.truncate(1);
        runs.push(Run::new(1001, Outcome::Skipped, Cause::Manual));
        assert!(start_retry_due(&runs, 100_000).is_some());
        runs.push(Run::new(1002, Outcome::Started(1), Cause::Manual));
        assert_eq!(start_retry_due(&runs, 100_000), None);
        // A newer occurrence that was missed takes its place.
        runs.truncate(1);
        runs.push(Run::new(2000, Outcome::Missed, Cause::Scheduled));
        assert_eq!(start_retry_due(&runs, 100_000), None);
    }

    #[test]
    fn runs_and_their_output_are_bounded_and_go_with_their_automation() {
        let root = std::env::temp_dir().join(format!("orcxide-runs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let store = Store::new(root.clone());
        let automation: Automation = serde_json::from_str(
            r#"{"name":"a","schedule":"* * * * *","agent":"claude","directory":"/x","prompt":"p",
                "precheck":null,"grace_minutes":60,"reuse":false,"since":0}"#,
        )
        .expect("an automation");
        store
            .change(|all| {
                all.push(automation);
                Ok(())
            })
            .expect("added");
        let mut first = Run::new(1, Outcome::Started(3), Cause::Manual);
        first.daemon = Some("d".to_owned());
        store.record("a", first.clone()).expect("recorded");
        assert_eq!(
            store.unfinished().expect("runs"),
            [("a".to_owned(), first.clone())]
        );
        let long = "é".repeat(OUTPUT);
        store.keep_output("a", &first.id, &long).expect("kept");
        assert_eq!(store.output(&first.id).expect("read").len(), OUTPUT);
        store
            .finish("a", &first.id, Ended::Completed)
            .expect("done");
        assert_eq!(store.unfinished().expect("runs"), []);
        for at in 0..RUNS {
            let at = i64::try_from(at).expect("small");
            store
                .record("a", Run::new(at, Outcome::Skipped, Cause::Scheduled))
                .expect("recorded");
        }
        // The oldest run is gone, and what it printed with it.
        assert_eq!(store.history().expect("history").runs["a"].len(), RUNS);
        assert_eq!(store.output(&first.id), None);
        let newest = store.history().expect("history").runs["a"][RUNS - 1].clone();
        store.keep_output("a", &newest.id, "said").expect("kept");
        store
            .change(|all| {
                all.clear();
                Ok(())
            })
            .expect("removed");
        assert!(!store.history().expect("history").runs.contains_key("a"));
        assert_eq!(store.output(&newest.id), None);
        // Nothing is written for a run that is gone, or outside of the directory of the output.
        store.keep_output("a", &newest.id, "late").expect("ignored");
        assert_eq!(store.output(&newest.id), None);
        assert_eq!(store.output("../automations.json"), None);
        let old: Run = serde_json::from_str(r#"{"at":1,"outcome":"Skipped"}"#).expect("of before");
        assert_eq!((old.cause, old.id.as_str()), (None, ""));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn only_a_worktree_made_for_a_finished_run_is_listed() {
        let root = std::env::temp_dir().join(format!("orcxide-made-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let store = Store::new(root.clone());
        let run = |made: bool, path: &str| {
            let mut run = Run::new(1, Outcome::Started(3), Cause::Manual);
            run.daemon = Some("d".to_owned());
            run.workspace = Some(path.into());
            run.made_workspace = made;
            run
        };
        let (made, own) = (run(true, "/made"), run(false, "/own"));
        for run in [&made, &own] {
            store.record("a", run.clone()).expect("recorded");
        }
        assert_eq!(store.finished_worktrees(), Vec::<PathBuf>::new());
        store.finish("a", &made.id, Ended::Completed).expect("done");
        store.finish("a", &own.id, Ended::Completed).expect("done");
        assert_eq!(store.finished_worktrees(), [PathBuf::from("/made")]);
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod retention_tests {
    use super::*;

    #[test]
    fn the_newest_terminals_stay_and_the_others_close_after_a_while() {
        let root = std::env::temp_dir().join(format!("orcxide-retention-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let store = Store::new(root.clone());
        let status = |n: u64| root.join(format!("s{n}.status"));
        for terminal in 1..=8 {
            let mut run = Run::new(0, Outcome::Started(terminal), Cause::Manual);
            run.daemon = Some("1".to_owned());
            run.status_file = Some(status(terminal));
            run.made_workspace = terminal == 3;
            run.ended = Some(Ended::Completed);
            run.ended_at = Some(if terminal == 4 { 900 } else { 100 });
            std::fs::write(status(terminal), "done").expect("status");
            store.record("a", run).expect("recorded");
        }
        // Looked at, and at work again.
        std::fs::write(status(1).with_extension("seen"), "").expect("seen");
        std::fs::write(status(2), "working").expect("status");
        let sessions: Vec<u64> = (1..=7).collect();
        let retired = store
            .retired_terminals("1", &sessions, 1000)
            .expect("retired");
        let terminals: Vec<_> = retired.iter().map(|(_, _, t)| *t).collect();
        // 8 is gone, 7, 6 and 5 are the newest, 4 has just ended, and 3 made its worktree.
        assert_eq!(terminals, [None]);
        let retired = store
            .retired_terminals("1", &sessions, 2000)
            .expect("retired");
        let terminals: Vec<_> = retired.iter().map(|(_, _, t)| *t).collect();
        assert_eq!(terminals, [None, Some(4)]);
        store.released("a", &retired[0].1).expect("released");
        assert!(store.holds_finished_terminals().expect("runs"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_same_refusal_again_is_counted_into_one_run() {
        let root = std::env::temp_dir().join(format!("orcxide-fold-{}", std::process::id()));
        let store = Store::new(root.clone());
        let refused = |at, why: &str, cause| {
            let mut run = Run::new(at, Outcome::Failed(why.to_owned()), cause);
            run.event = Some(format!("event {at}"));
            run
        };
        for run in [
            refused(10, "no such agent", Cause::Event),
            refused(30, "no such agent", Cause::Event),
            refused(20, "no such agent", Cause::Event),
            refused(40, "no such directory", Cause::Event),
            refused(50, "no such directory", Cause::Manual),
            refused(60, "no such directory", Cause::Manual),
            Run::new(70, Outcome::Missed, Cause::Scheduled),
            Run::new(80, Outcome::Missed, Cause::Scheduled),
        ] {
            store.record("a", run).expect("recorded");
        }
        let runs = store.history().expect("history").runs["a"].clone();
        let counted: Vec<_> = runs
            .iter()
            .map(|r| (r.at, r.times, r.listed_at()))
            .collect();
        assert_eq!(
            counted,
            [
                (10, 3, 30),
                (40, 1, 40),
                (50, 1, 50),
                (60, 1, 60),
                (70, 2, 80)
            ]
        );
        assert_eq!(runs[0].event.as_deref(), Some("event 20"));
        std::fs::remove_dir_all(root).expect("removed");
    }
}
