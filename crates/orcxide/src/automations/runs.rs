// What is kept of a run, how many runs there are of one automation and how much of its output is kept follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/automations/history/automation-run.ts
//   src/shared/automations/history/automation-run-retention.ts
//   src/main/automations/launch/automation-launch.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The runs of the automations, and what each printed.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{History, Outcome, Store};

/// How many runs are remembered of one automation.
const RUNS: usize = 100;
/// How many bytes of what a run printed are kept, the newest ones.
const OUTPUT: usize = 256 * 1024;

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
            event: None,
            workspace: None,
            made_workspace: false,
            prompt: None,
            answer: None,
            usage: None,
            status_file: None,
            tabs: Vec::new(),
        }
    }
}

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

    /// Put a run at the end of those of `name`, and drop the oldest ones that are too many.
    pub(super) fn add(&self, history: &mut History, name: &str, run: Run) {
        let runs = history.runs.entry(name.to_owned()).or_default();
        runs.push(run);
        let extra = runs.len().saturating_sub(RUNS);
        self.forget_output(&runs.drain(..extra).collect::<Vec<_>>());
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
        self.write("automation-runs.json", &history)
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
