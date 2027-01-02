//! Making a worktree so that it can be watched and stopped.
//!
//! The steps and the percent of the checkout follow Orca (<https://github.com/stablyai/orca>), commit 219953a35ee6:
//! `src/main/git/worktrees/creation/worktree-checkout-progress.ts` and
//! `src/renderer/src/lib/workspace/creation/pending-worktree-creation.ts`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.
//!
//! Stopping is orcxide's own: Orca only drops the row and lets `git` go on.

use std::fs;
use std::io::{self, Read};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};

use crate::git::{self, Error, Git, Local};

/// How long `git` is given to clean up after itself before it is ended for good.
const PATIENCE: Duration = Duration::from_secs(3);

/// The most of what `git` says on standard error that is kept.
const SAID: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Fetching,
    Creating,
}

/// Where the making is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Step {
    pub phase: Phase,
    /// Of the files that are checked out, while `git` says it.
    pub percent: Option<u8>,
}

/// One making of a workspace. With a report file, it can be watched and stopped by another process: the daemon
/// writes the step into it, and `<report>.cancel` asks it to stop.
#[derive(Debug, Default)]
pub struct Job {
    report: Option<PathBuf>,
    cancelled: AtomicBool,
    step: Mutex<Option<Step>>,
}

impl Job {
    #[must_use]
    pub fn new(report: Option<PathBuf>) -> Self {
        Self {
            report,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn report(&self) -> Option<&Path> {
        self.report.as_deref()
    }

    fn cancel_file(&self) -> Option<PathBuf> {
        self.report.as_ref().map(|r| r.with_extension("cancel"))
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        if let Some(file) = self.cancel_file() {
            // Without it only a making in this process is stopped.
            let _ = fs::write(file, "");
        }
    }

    #[must_use]
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed) || self.cancel_file().is_some_and(|f| f.exists())
    }

    pub fn set(&self, step: Step) {
        let before = self
            .step
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(step);
        if before == Some(step) {
            return;
        }
        if let Some(report) = &self.report {
            let phase = match step.phase {
                Phase::Fetching => "fetching",
                Phase::Creating => "creating",
            };
            let percent = step.percent.map_or_default(|p| p.to_string());
            let _ = fs::write(report, format!("{phase} {percent}"));
        }
    }

    /// The step, as set here or as the other process reported it.
    #[must_use]
    pub fn step(&self) -> Step {
        let here = *self.step.lock().unwrap_or_else(PoisonError::into_inner);
        here.or_else(|| read_step(self.report.as_deref()?))
            .unwrap_or_default()
    }

    /// Remove the files, once the making has ended.
    pub fn forget(&self) {
        let files = [self.report.clone(), self.cancel_file()];
        for file in files.into_iter().flatten() {
            let _ = fs::remove_file(file);
        }
    }
}

fn read_step(report: &Path) -> Option<Step> {
    let said = fs::read_to_string(report).ok()?;
    let (phase, percent) = said.split_once(' ')?;
    Some(Step {
        phase: match phase {
            "fetching" => Phase::Fetching,
            "creating" => Phase::Creating,
            _ => return None,
        },
        percent: percent.parse().ok(),
    })
}

/// What is said when the making was stopped.
pub fn stopped() -> Error {
    Error::Invalid(crate::words::said("the creation was cancelled", &[]))
}

/// The `git` of this machine for one [`Job`]: it says where the making is, and ends what runs when it is cancelled.
pub struct Watched<'a>(pub &'a Job);

impl Git for Watched<'_> {
    fn is_local(&self) -> bool {
        true
    }

    fn cancelled(&self) -> bool {
        self.0.cancelled()
    }

    fn output(&self, directory: &Path, arguments: &[&str]) -> Result<Vec<u8>, Error> {
        let job = self.0;
        if job.cancelled() {
            return Err(stopped());
        }
        let adds =
            arguments.starts_with(&["worktree", "add"]) || arguments.first() == Some(&"checkout");
        if adds {
            job.set(Step {
                phase: Phase::Creating,
                percent: None,
            });
        } else if arguments.first() == Some(&"fetch") {
            job.set(Step::default());
        }
        let mut child = git::command(directory)
            .args(arguments)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // With the hooks and the `ssh` it starts, so that all of it can be stopped.
            .process_group(0)
            .spawn()?;
        let out = child.stdout.take();
        let errors = child.stderr.take();
        thread::scope(|scope| {
            let out = scope.spawn(move || {
                let mut kept = Vec::new();
                if let Some(mut out) = out {
                    let _ = out.read_to_end(&mut kept);
                }
                kept
            });
            let errors = scope.spawn(move || errors.map_or_default(|e| listen(e, job, adds)));
            let status = loop {
                if job.cancelled() {
                    stop(&mut child);
                    return Err(stopped());
                }
                if let Some(status) = child.try_wait()? {
                    break status;
                }
                thread::sleep(Duration::from_millis(20));
            };
            let out = out.join().unwrap_or_default();
            let errors = errors.join().unwrap_or_default();
            if status.success() {
                return Ok(out);
            }
            Err(Error::Git(without_meters(&errors)))
        })
    }

    fn content(&self, file: &Path) -> Result<Option<Vec<u8>>, Error> {
        Local.content(file)
    }
}

/// Read what `git` says, and take the percent of its meter as it comes.
fn listen(mut errors: impl Read, job: &Job, adds: bool) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut line = Vec::new();
    let mut buffer = [0; 1024];
    loop {
        let read = match errors.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        for &byte in &buffer[..read] {
            if byte != b'\r' && byte != b'\n' {
                if line.len() < 512 {
                    line.push(byte);
                }
                continue;
            }
            if adds && let Some(percent) = percent_of(&String::from_utf8_lossy(&line)) {
                job.set(Step {
                    phase: Phase::Creating,
                    // Once all is written there is nothing left to say of it.
                    percent: (percent < 100).then_some(percent),
                });
            }
            line.clear();
        }
        kept.extend_from_slice(&buffer[..read]);
        kept.drain(..kept.len().saturating_sub(SAID));
    }
    kept
}

/// The percent of a meter of `git`, as `Updating files:  45% (9/20)` in whatever language.
fn percent_of(line: &str) -> Option<u8> {
    let (before, _) = line.split_once("% (")?;
    let digits = before.bytes().rev().take_while(u8::is_ascii_digit).count();
    before[before.len() - digits..].parse().ok()
}

/// What was said, without the meters, which rewrite their line.
fn without_meters(said: &[u8]) -> String {
    let said = String::from_utf8_lossy(said);
    let lines = said
        .lines()
        .map(|line| line.rsplit('\r').next().unwrap_or_default())
        .filter(|line| percent_of(line).is_none());
    lines.collect::<Vec<_>>().join("\n").trim().to_owned()
}

/// End a process with all of its group, and let it clean up first.
fn stop(child: &mut Child) {
    let group = Pid::from_child(child);
    let _ = kill_process_group(group, Signal::TERM);
    let since = Instant::now();
    while since.elapsed() < PATIENCE && matches!(child.try_wait(), Ok(None)) {
        thread::sleep(Duration::from_millis(20));
    }
    // Also what it started and left behind.
    let _ = kill_process_group(group, Signal::KILL);
    let _ = child.wait();
}

/// What was there before a worktree is added, so that only what the adding makes is taken back.
pub struct Before {
    repository: PathBuf,
    path: PathBuf,
    /// Whether anything was at `path`, or `git` knew a worktree there.
    taken: bool,
    /// An empty directory was there, which stays.
    empty: bool,
    /// A branch that is to be made, with the commit it starts at.
    branch: Option<(String, String)>,
}

impl Before {
    /// `start` is the commit a new `branch` starts from; none for a branch that exists.
    pub fn see(repository: &Path, path: &Path, branch: &str, start: Option<&str>) -> Self {
        let empty = fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none());
        let known = crate::worktree::list(repository)
            .is_ok_and(|all| all.iter().any(|worktree| worktree.path == path));
        let commit = start.and_then(|start| {
            let of = format!("{start}^{{commit}}");
            let found = git::run(repository, &["rev-parse", "--verify", "--quiet", &of]);
            found.ok().map(|commit| commit.trim().to_owned())
        });
        Self {
            repository: repository.to_owned(),
            path: path.to_owned(),
            taken: known || (fs::symlink_metadata(path).is_ok() && !empty),
            empty,
            branch: commit.map(|commit| (branch.to_owned(), commit)),
        }
    }

    /// Take back what was made since. A branch that has got commits of its own stays.
    pub fn take_back(&self) {
        if self.taken {
            return;
        }
        let Some(path) = self.path.to_str() else {
            return;
        };
        // Twice forced: one that was stopped while it was made is still locked.
        let remove = ["worktree", "remove", "--force", "--force", "--", path];
        if git::run(&self.repository, &remove).is_err() && self.path.exists() {
            // `git` did not get as far as to know it, or cannot say: the directory was not there before.
            let _ = fs::remove_dir_all(&self.path);
            let _ = git::run(&self.repository, &remove);
        }
        if self.empty {
            let _ = fs::create_dir(&self.path);
        }
        if let Some((branch, commit)) = &self.branch {
            let full = format!("refs/heads/{branch}");
            // Refused when it has moved on.
            let delete = ["update-ref", "-d", &full, commit];
            if git::run(&self.repository, &delete).is_ok() {
                let section = format!("branch.{branch}");
                // Fails when nothing was set of it.
                let _ = git::run(&self.repository, &["config", "--remove-section", &section]);
            }
        }
    }
}

#[cfg(test)]
mod tests;
