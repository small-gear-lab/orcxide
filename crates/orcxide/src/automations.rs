//! Prompts that are given to an agent on a schedule.
//!
//! The definitions are written by the command line, the runs by whoever starts them: the daemon on time, or the
//! command line when asked. Each has a file of its own, and so has what each run printed.

mod calls;
mod options;
mod runs;
pub mod waiting;
pub use calls::{CallState, HOURLY, Line};
pub use options::SETUP_WITHOUT_A_WORKTREE;
pub use options::{PRECHECK_TIMEOUT, RunOptions, workspace_name};
pub use options::{takes_effort, takes_extra_arguments, takes_model};
pub use runs::{Cause, Ended, Run, RunUsage};

use crate::i18n::{tr, trf};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use rustix::process::{Pid, Signal, kill_process_group};
use serde::{Deserialize, Serialize};

use crate::github::{Event, Trigger};
use crate::webhook::{self, Signature, Where};

/// How late a run may start unless said otherwise, in minutes.
pub const GRACE: u32 = 720;

/// The times at which something is due, as the five fields of cron: minute, hour, day of the month, month and day
/// of the week. Each is `*`, a number, `a-b`, any of these with `/step`, or a list of them with commas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    /// One bit for each value that fits.
    fields: [u64; 5],
    /// Whether the day of the month and the day of the week were restricted.
    days: [bool; 2],
}

const RANGES: [(u32, u32); 5] = [(0, 59), (0, 23), (1, 31), (1, 12), (0, 7)];

impl Schedule {
    pub fn parse(text: &str) -> Result<Self, String> {
        let words: Vec<&str> = text.split_whitespace().collect();
        let bad = || {
            trf(
                "{} is not a schedule: give `minute hour day month weekday`",
                &[&format!("{text:?}")],
            )
        };
        if words.len() != RANGES.len() {
            return Err(bad());
        }
        let mut fields = [0_u64; 5];
        for ((word, (low, high)), field) in words.iter().zip(RANGES).zip(&mut fields) {
            for part in word.split(',') {
                let (range, step) = match part.split_once('/') {
                    Some((range, step)) => (range, step.parse().map_err(|_| bad())?),
                    None => (part, 1_usize),
                };
                let number = |n: &str| n.parse::<u32>().map_err(|_| bad());
                let (from, to) = match range.split_once('-') {
                    Some((from, to)) => (number(from)?, number(to)?),
                    None if range == "*" => (low, high),
                    None => (number(range)?, number(range)?),
                };
                if step == 0 || from < low || to > high || from > to {
                    return Err(bad());
                }
                for value in (from..=to).step_by(step) {
                    *field |= 1 << value;
                }
            }
        }
        // Both 0 and 7 are Sunday.
        if fields[4] & (1 << 7) != 0 {
            fields[4] |= 1;
        }
        Ok(Self {
            fields,
            days: [words[2] != "*", words[4] != "*"],
        })
    }

    fn fits(&self, at: i64, zone: &TimeZone) -> bool {
        let Ok(time) = Timestamp::from_second(at) else {
            return false;
        };
        let time = zone.to_datetime(time);
        let has = |field: usize, value: i8| self.fields[field] & (1 << value) != 0;
        let month_day = has(2, time.day());
        let week_day = has(4, time.weekday().to_sunday_zero_offset());
        // As cron does: with both restricted, either one is enough.
        let day = if self.days == [true, true] {
            month_day || week_day
        } else {
            month_day && week_day
        };
        day && has(0, time.minute()) && has(1, time.hour()) && has(3, time.month())
    }

    /// The first time it is due after `now`; none within five years means never.
    pub fn next(&self, now: i64, zone: &TimeZone) -> Option<i64> {
        let mut at = now - now.rem_euclid(60) + 60;
        let end = now + 5 * 366 * 24 * 3600;
        while at <= end {
            let time = zone.to_datetime(Timestamp::from_second(at).ok()?);
            // An hour, a day or a month that does not fit is passed over at once.
            let hour = Self {
                fields: [
                    !0,
                    self.fields[1],
                    self.fields[2],
                    self.fields[3],
                    self.fields[4],
                ],
                days: self.days,
            };
            if !hour.fits(at, zone) {
                at += 3600 - i64::from(time.minute()) * 60;
            } else if self.fits(at, zone) {
                return Some(at);
            } else {
                at += 60;
            }
        }
        None
    }

    /// The last time it was due after `after` and not after `now`, in seconds since 1970. Looks back a week.
    pub fn due(&self, after: i64, now: i64, zone: &TimeZone) -> Option<i64> {
        let first = after.max(now - 7 * 24 * 3600);
        let mut at = now - now.rem_euclid(60);
        while at > first {
            if self.fits(at, zone) {
                return Some(at);
            }
            at -= 60;
        }
        None
    }
}

/// How long a wait without a deadline waits for its event, and the furthest a deadline may be, in seconds.
pub const WAIT_EXPIRY: i64 = 7 * 24 * 3600;
pub const WAIT_MAX: i64 = 360 * 24 * 3600;

/// A wait: an automation that runs at most once, on its first event or at its deadline, and is then deleted.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Once {
    /// The deadline, in seconds since 1970. Without one it runs after seven days if no event came.
    pub by: Option<i64>,
}

/// A rotated key that works until a time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OldKey {
    pub key: String,
    /// In seconds since 1970.
    pub until: i64,
}

/// Where the runs of a bot's automation happen.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunsIn {
    /// A new conversation in the bot's home each time.
    #[default]
    New,
    /// The bot's Home Chat.
    Chat,
}

/// Where the result of a run in a new conversation goes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultsTo {
    /// The bot's Home Chat.
    #[default]
    Chat,
    /// The Home Chat too, where each result starts a turn of the bot.
    React,
    None,
    /// A comment on the issue or pull request of the event.
    Thread,
    /// The owner, by the webhook that is kept as theirs.
    Owner,
    /// The channel that `send_to` names.
    Channel,
    /// A comment on the Linear issue that `send_to` names.
    Linear,
}

/// Where the events of an automation are listened for, when that is not where it runs.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenedIn {
    /// Repositories as `owner/repo`, or the keys of Linear teams.
    #[serde(default, rename = "in")]
    pub within: Vec<String>,
    /// Names or ids of Linear projects.
    #[serde(default)]
    pub projects: Vec<String>,
    /// Addresses that the mail went to.
    #[serde(default)]
    pub to: Vec<String>,
    /// How many minutes before a meeting.
    #[serde(default)]
    pub minutes: Option<u32>,
}

impl ListenedIn {
    pub const fn is_empty(&self) -> bool {
        self.within.is_empty()
            && self.projects.is_empty()
            && self.to.is_empty()
            && self.minutes.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Automation {
    pub name: String,
    pub schedule: String,
    /// The key of the agent, as `orcxide agent installed` shows it.
    pub agent: String,
    pub directory: PathBuf,
    pub prompt: String,
    /// A shell command; the run is skipped when it fails.
    pub precheck: Option<String>,
    /// How late a run may start, in minutes; later it counts as missed.
    pub grace_minutes: u32,
    /// Give the prompt to the terminal of the last run when its agent is done.
    pub reuse: bool,
    /// Nothing starts it but "run now".
    #[serde(default)]
    pub paused: bool,
    /// The event on GitHub that starts it; it has no schedule then.
    #[serde(default)]
    pub on: Option<Trigger>,
    /// Events of people who cannot write to the repository count too.
    #[serde(default)]
    pub anyone: bool,
    /// Only the events of these logins, when there are any.
    #[serde(default)]
    pub from: Vec<String>,
    /// Never the events of these.
    #[serde(default)]
    pub except_from: Vec<String>,
    #[serde(default)]
    pub once: Option<Once>,
    /// The pull request that `github:pr-watch` watches, as `owner/repo#n`; for an event, the one issue or pull
    /// request it is narrowed to.
    #[serde(default)]
    pub subject: Option<String>,
    /// Only events whose text has this, in any case.
    #[serde(default)]
    pub contains: Option<String>,
    /// Where its events are listened for.
    #[serde(default, flatten)]
    pub places: ListenedIn,
    /// Only this label, of `github:labeled`.
    #[serde(default)]
    pub label: Option<String>,
    /// The secret that a webhook has to show.
    #[serde(default)]
    pub token: Option<String>,
    /// The `where=` clauses that a call has to pass.
    #[serde(default)]
    pub filters: Vec<Where>,
    /// The sender whose signature a call has to carry.
    #[serde(default)]
    pub signature: Option<Signature>,
    /// The key from before a rotation, while it still works.
    #[serde(default)]
    pub old_key: Option<OldKey>,
    /// When it was made or last looked at, so that the past is not run.
    pub since: i64,
    #[serde(default)]
    pub runs_in: RunsIn,
    #[serde(default)]
    pub results_to: ResultsTo,
    #[serde(default)]
    pub options: RunOptions,
    /// The channel or the Linear issue that the results go to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub send_to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    /// In the terminal with this number.
    Started(u64),
    /// The check before it failed.
    Skipped,
    /// Nothing could run it in time.
    Missed,
    Failed(String),
    /// Its prompt is to be typed into the bot's Home Chat.
    Asked,
}

impl Automation {
    /// Whether `shown` is a key of its webhook at `now`.
    pub fn takes_key(&self, shown: &str, now: i64) -> bool {
        let same = |key: &str| webhook::same(key, shown);
        self.token.as_deref().is_some_and(same)
            || self
                .old_key
                .as_ref()
                .is_some_and(|old| now < old.until && same(&old.key))
    }

    /// When a wait is over whether or not anything happened.
    pub fn wait_due(&self) -> Option<i64> {
        self.once
            .map(|once| once.by.unwrap_or(self.since + WAIT_EXPIRY))
    }
}

/// What was done, by the name of the automation.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct History {
    /// Up to when the schedule was looked at.
    checked: BTreeMap<String, i64>,
    pub runs: BTreeMap<String, Vec<Run>>,
    /// The events that an automation knows of.
    #[serde(default)]
    seen: BTreeMap<String, BTreeSet<String>>,
    /// What was asked for them: another repository or kind of event is looked at anew.
    #[serde(default)]
    asked: BTreeMap<String, String>,
}

/// The two files.
#[derive(Debug, Clone)]
pub struct Store {
    directory: PathBuf,
}

impl Store {
    pub const fn new(directory: PathBuf) -> Self {
        Self { directory }
    }

    /// Where the files are.
    pub fn directory(&self) -> PathBuf {
        self.directory.clone()
    }

    pub fn read<T: Default + for<'de> Deserialize<'de>>(&self, name: &str) -> Result<T, String> {
        let file = self.directory.join(name);
        match fs::read_to_string(&file) {
            Ok(text) => {
                serde_json::from_str(&text).map_err(|error| format!("{}: {error}", file.display()))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(T::default()),
            Err(error) => Err(format!("{}: {error}", file.display())),
        }
    }

    pub fn write(&self, name: &str, value: &impl Serialize) -> Result<(), String> {
        let text = serde_json::to_string_pretty(value).map_err(|error| error.to_string())?;
        let next = self.directory.join(format!("{name}.next"));
        // It can hold secrets of webhooks: only the user reads it.
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&next)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .and_then(|()| fs::rename(&next, self.directory.join(name)))
            .map_err(|error| error.to_string())
    }

    /// Held while a file is read and written again.
    pub fn lock(&self) -> Result<File, String> {
        fs::create_dir_all(&self.directory)
            .and_then(|()| File::create(self.directory.join("automations.lock")))
            .and_then(|file| file.lock().map(|()| file))
            .map_err(|error| error.to_string())
    }

    pub fn automations(&self) -> Result<Vec<Automation>, String> {
        self.read("automations.json")
    }

    pub fn history(&self) -> Result<History, String> {
        self.read("automation-runs.json")
    }

    /// Put `new` in the place of the automation `old`, with what is remembered of its runs.
    pub fn replace(&self, old: &str, new: Automation) -> Result<(), String> {
        let _held = self.lock()?;
        let mut all = self.automations()?;
        if new.name != old && all.iter().any(|a| a.name == new.name) {
            return Err(trf("there is an automation {} already", &[&new.name]));
        }
        let at = all.iter().position(|a| a.name == old);
        let at = at.ok_or_else(|| trf("there is no automation {}", &[old]))?;
        let name = new.name.clone();
        all[at] = new;
        self.write("automations.json", &all)?;
        if name == old {
            return Ok(());
        }
        self.move_calls(old, Some(&name))?;
        let mut history = self.history()?;
        if let Some(runs) = history.runs.remove(old) {
            history.runs.insert(name.clone(), runs);
        }
        if let Some(seen) = history.seen.remove(old) {
            history.seen.insert(name.clone(), seen);
        }
        if let Some(asked) = history.asked.remove(old) {
            history.asked.insert(name, asked);
        }
        history.checked.remove(old);
        self.write("automation-runs.json", &history)
    }

    /// Stop an automation from starting by itself, or let it again. What was due meanwhile is not run.
    pub fn pause(&self, name: &str, paused: bool, now: i64) -> Result<(), String> {
        self.change(|all| {
            let found = all.iter_mut().find(|a| a.name == name);
            let found = found.ok_or_else(|| trf("there is no automation {}", &[name]))?;
            found.paused = paused;
            if !paused {
                found.since = now;
            }
            Ok(())
        })
    }

    /// Take away an automation that is to run for the last time; whether it was still there.
    pub fn claim(&self, name: &str) -> Result<bool, String> {
        let mut found = false;
        self.change(|all| {
            let before = all.len();
            all.retain(|a| a.name != name);
            found = all.len() < before;
            Ok(())
        })?;
        Ok(found)
    }

    /// Change the definitions.
    pub fn change(
        &self,
        change: impl FnOnce(&mut Vec<Automation>) -> Result<(), String>,
    ) -> Result<(), String> {
        let _held = self.lock()?;
        let mut all = self.automations()?;
        let before: Vec<String> = all.iter().map(|a| a.name.clone()).collect();
        change(&mut all)?;
        self.write("automations.json", &all)?;
        // One made later under the name of one that is removed knows of no events.
        let gone: Vec<&String> = before
            .iter()
            .filter(|name| !all.iter().any(|a| a.name == **name))
            .collect();
        if gone.is_empty() {
            return Ok(());
        }
        let mut history = self.history()?;
        for name in gone {
            self.move_calls(name, None)?;
            history.seen.remove(name);
            history.asked.remove(name);
            history.checked.remove(name);
            let runs = history.runs.remove(name).unwrap_or_default();
            self.forget_output(&runs);
        }
        self.write("automation-runs.json", &history)
    }

    /// The events that are new to an automation. What is there at the first look is only remembered, and so is it
    /// when something else is `asked` than before.
    pub fn take_new(
        &self,
        name: &str,
        asked: &str,
        events: Vec<Event>,
    ) -> Result<Vec<Event>, String> {
        let _held = self.lock()?;
        let mut history = self.history()?;
        let before = history.asked.insert(name.to_owned(), asked.to_owned());
        if before.is_some_and(|before| before != asked) {
            history.seen.remove(name);
        }
        let first = !history.seen.contains_key(name);
        let seen = history.seen.entry(name.to_owned()).or_default();
        let new: Vec<Event> = events
            .into_iter()
            .filter(|event| seen.insert(event.key.clone()))
            .collect();
        self.write("automation-runs.json", &history)?;
        Ok(if first { Vec::new() } else { new })
    }

    /// The waits whose time has come.
    pub fn due_waits(&self, now: i64) -> Result<Vec<Automation>, String> {
        let mut all = self.automations()?;
        all.retain(|a| !a.paused && a.wait_due().is_some_and(|at| at <= now));
        Ok(all)
    }

    /// The automations that are due now, each only once. Those that are too late are written down as missed.
    pub fn take_due(&self, now: i64, zone: &TimeZone) -> Result<Vec<Automation>, String> {
        let all = self.automations()?;
        if all.is_empty() {
            return Ok(Vec::new());
        }
        let _held = self.lock()?;
        let mut history = self.history()?;
        let mut due = Vec::new();
        let mut changed = false;
        for automation in all
            .into_iter()
            .filter(|a| a.on.is_none() && a.once.is_none() && !a.paused)
        {
            let checked = history.checked.get(&automation.name);
            let after = checked.copied().unwrap_or(0).max(automation.since);
            // One whose own zone this computer does not know goes by that of the computer.
            let own = automation.options.timezone.as_ref();
            let own = own.and_then(|_| automation.options.zone().ok());
            let zone = own.as_ref().unwrap_or(zone);
            let Some(at) = Schedule::parse(&automation.schedule)?.due(after, now, zone) else {
                continue;
            };
            // Not yet its turn: it stays unchecked, so that the next look finds it again.
            let spread = spread(&automation.name, &automation.schedule, at, zone);
            if now < at + spread {
                continue;
            }
            changed = true;
            history.checked.insert(automation.name.clone(), now);
            if now - at - spread > i64::from(automation.grace_minutes) * 60 + LATE_START {
                let missed = Run::new(at, Outcome::Missed, Cause::Scheduled);
                self.add(&mut history, &automation.name, missed);
            } else {
                due.push(automation);
            }
        }
        if changed {
            self.write("automation-runs.json", &history)?;
        }
        Ok(due)
    }
}

/// Hourly and daily schedules would start on every desktop at the same moment: each starts up to this much later,
/// in seconds. Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
/// src/shared/automations/scheduling/automation-schedule-spread.ts and
/// src/main/automations/dispatch/dispatch-refusal.ts.
/// Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.
pub const SPREAD: i64 = 3 * 60;
/// Schedules closer together than this keep their exact minute.
const SPREAD_GAP: i64 = 15 * 60;
/// How late past its grace a run may still start: a tick to reach it, and one for jitter.
const LATE_START: i64 = 2 * 60;

/// How long after `at` the scheduled run of the automation `name` starts, the same each time.
pub fn spread(name: &str, schedule: &str, at: i64, zone: &TimeZone) -> i64 {
    let next = Schedule::parse(schedule)
        .ok()
        .and_then(|schedule| schedule.next(at, zone));
    if next.is_none_or(|next| next - at < SPREAD_GAP) {
        return 0;
    }
    (i64::from(id_hash(name)) * SPREAD) >> 32
}

/// FNV-1a of the name with the finalizer of murmur3, so that names that differ in one character still spread.
fn id_hash(name: &str) -> u32 {
    let mut hash = name.encode_utf16().fold(0x811c_9dc5_u32, |hash, unit| {
        (hash ^ u32::from(unit)).wrapping_mul(0x0100_0193)
    });
    hash ^= hash >> 16;
    hash = hash.wrapping_mul(0x85eb_ca6b);
    hash ^= hash >> 13;
    hash = hash.wrapping_mul(0xc2b2_ae35);
    hash ^ (hash >> 16)
}

/// How much of what a check printed is kept, the newest of each stream, in characters.
const CHECK_OUTPUT: usize = 4000;

/// What the check before a run gave.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checked {
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    /// Why it did not run at all.
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub stdout: String,
    #[serde(default)]
    pub stderr: String,
}

impl Checked {
    /// Whether the run may go on.
    pub fn passed(&self) -> bool {
        !self.timed_out && self.error.is_none() && self.exit_code == Some(0)
    }

    /// Why the run was skipped, in Orca's words.
    pub fn failure(&self, seconds: u32) -> String {
        if self.timed_out {
            return trf("Precheck timed out after {}s.", &[&seconds.to_string()]);
        }
        if let Some(error) = &self.error {
            return trf("Precheck failed: {}", &[error]);
        }
        let code = self.exit_code.map(|code| code.to_string());
        let code = code.as_deref().unwrap_or_else(|| tr("unknown"));
        trf("Precheck exited with code {}.", &[code])
    }

    /// The exit code and the last line of what it said as an error; none when it said nothing there.
    pub fn detail(&self) -> Option<(Option<i32>, &str)> {
        let line = self.stderr.lines().rev().map(str::trim);
        let line = line.into_iter().find(|line| !line.is_empty())?;
        Some((self.exit_code, line))
    }
}

/// Read a stream to its end on a thread of its own, keeping its newest part.
fn keep_tail(mut stream: impl Read + Send + 'static) -> (Arc<Mutex<Vec<u8>>>, Receiver<()>) {
    let kept = Arc::new(Mutex::new(Vec::new()));
    let (done, over) = mpsc::channel();
    let into = Arc::clone(&kept);
    thread::spawn(move || {
        let mut chunk = [0; 4096];
        while let Ok(read @ 1..) = stream.read(&mut chunk) {
            let mut kept = into.lock().unwrap_or_else(PoisonError::into_inner);
            kept.extend_from_slice(&chunk[..read]);
            // A character takes four bytes at most.
            let extra = kept.len().saturating_sub(CHECK_OUTPUT * 4);
            kept.drain(..extra);
        }
        // Nobody waits any longer when this fails.
        let _ = done.send(());
    });
    (kept, over)
}

/// What a stream printed, once it is closed or has had a moment to be.
fn tail((kept, over): (Arc<Mutex<Vec<u8>>>, Receiver<()>)) -> String {
    // Something that the check left running can hold the stream open.
    let _ = over.recv_timeout(Duration::from_millis(500));
    let kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    let text = String::from_utf8_lossy(&kept).into_owned();
    drop(kept);
    let skip = text.chars().count().saturating_sub(CHECK_OUTPUT);
    text.chars().skip(skip).collect()
}

/// Run the check before a run.
pub fn check(precheck: &str, directory: &Path, seconds: u32) -> Checked {
    let child = Command::new("sh")
        .args(["-c", precheck])
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(error) => {
            return Checked {
                error: Some(error.to_string()),
                ..Checked::default()
            };
        }
    };
    let stdout = child.stdout.take().map(keep_tail);
    let stderr = child.stderr.take().map(keep_tail);
    let deadline = Instant::now() + Duration::from_secs(seconds.into());
    let mut checked = Checked::default();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                checked.exit_code = status.code();
                break;
            }
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            ended => {
                match ended {
                    Err(error) => checked.error = Some(error.to_string()),
                    Ok(_) => checked.timed_out = true,
                }
                // It is gone either way, and what it started with it.
                let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
                drop(child.wait());
                break;
            }
        }
    }
    checked.stdout = stdout.map_or_default(tail);
    checked.stderr = stderr.map_or_default(tail);
    checked
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Monday 2026-01-05 09:30:00 UTC.
    const MONDAY: i64 = 1_767_605_400;

    #[test]
    fn the_next_time_is_the_first_one_after_now() {
        let next = |text: &str| {
            Schedule::parse(text)
                .expect("schedule")
                .next(MONDAY, &TimeZone::UTC)
        };
        assert_eq!(next("31 9 * * *"), Some(MONDAY + 60));
        assert_eq!(next("30 9 * * *"), Some(MONDAY + 24 * 3600));
        assert_eq!(next("0 9 * * 1-5"), Some(MONDAY + 24 * 3600 - 30 * 60));
        assert_eq!(next("15 * * * *"), Some(MONDAY + 45 * 60));
        assert_eq!(next("0 0 30 2 *"), None);
    }

    #[test]
    fn a_schedule_says_when_it_was_due() {
        let utc = TimeZone::UTC;
        let due =
            |text: &str, after, now| Schedule::parse(text).expect("valid").due(after, now, &utc);
        assert_eq!(
            due("30 9 * * 1-5", MONDAY - 3600, MONDAY + 30),
            Some(MONDAY)
        );
        assert_eq!(due("30 9 * * 1-5", MONDAY, MONDAY + 3600), None);
        assert_eq!(
            due("*/15 * * * *", MONDAY, MONDAY + 1000),
            Some(MONDAY + 900)
        );
        assert_eq!(
            due("30 9 * * 7", MONDAY - 2 * 86400, MONDAY),
            Some(MONDAY - 86400)
        );
        // Either the fifth of the month or a Friday.
        assert_eq!(due("30 9 5 * 5", MONDAY - 1, MONDAY), Some(MONDAY));
        for bad in [
            "* * * *",
            "60 * * * *",
            "*/0 * * * *",
            "5-1 * * * *",
            "a * * * *",
        ] {
            assert!(Schedule::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn what_is_due_is_taken_once_and_what_is_too_late_is_missed() {
        let root = std::env::temp_dir().join(format!("orcxide-auto-{}", std::process::id()));
        let store = Store::new(root.clone());
        let one = |name: &str, grace_minutes| Automation {
            runs_in: RunsIn::New,
            results_to: ResultsTo::Chat,
            send_to: None,
            once: None,
            subject: None,
            places: ListenedIn::default(),
            contains: None,
            label: None,
            filters: Vec::new(),
            signature: None,
            old_key: None,
            name: name.to_owned(),
            schedule: "30 9 * * *".to_owned(),
            agent: "claude".to_owned(),
            directory: "/".into(),
            prompt: "hello".to_owned(),
            precheck: None,
            grace_minutes,
            reuse: false,
            paused: false,
            on: None,
            anyone: false,
            from: Vec::new(),
            except_from: Vec::new(),
            token: None,
            since: MONDAY - 3600,
            options: RunOptions::default(),
        };
        store
            .change(|all| {
                all.extend([one("patient", 60), one("strict", 1)]);
                Ok(())
            })
            .expect("write");
        let utc = TimeZone::UTC;
        let due = store.take_due(MONDAY + 600, &utc).expect("due");
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].name, "patient");
        assert_eq!(store.take_due(MONDAY + 660, &utc).expect("due"), []);
        let history = store.history().expect("history");
        assert_eq!(history.runs["strict"][0].outcome, Outcome::Missed);
        let event = |key: &str| Event {
            key: key.to_owned(),
            url: key.to_owned(),
            ..Event::default()
        };
        let new = |events| store.take_new("watch", "here", events).expect("new");
        assert_eq!(new(vec![event("a")]), []);
        assert_eq!(new(vec![event("a"), event("b")]), [event("b")]);
        assert_eq!(new(vec![event("b")]), []);
        // Another repository: what is there already is not run.
        let elsewhere = |events| store.take_new("watch", "there", events).expect("new");
        assert_eq!(elsewhere(vec![event("c")]), []);
        assert_eq!(elsewhere(vec![event("c"), event("d")]), [event("d")]);
        // Nor after it was removed and made again.
        store
            .change(|all| {
                all.push(one("watch", 1));
                Ok(())
            })
            .expect("added");
        store
            .change(|all| {
                all.retain(|a| a.name != "watch");
                Ok(())
            })
            .expect("removed");
        assert_eq!(elsewhere(vec![event("e")]), []);
        let run = |line, seconds| check(line, Path::new("/"), seconds);
        assert!(run("true", 60).passed());
        let failed = run("echo seen; echo first >&2; echo 'no work' >&2; exit 3", 60);
        assert!(!failed.passed());
        assert_eq!(failed.stdout, "seen\n");
        assert_eq!(failed.detail(), Some((Some(3), "no work")));
        assert_eq!(failed.failure(60), "Precheck exited with code 3.");
        let late = run("sleep 5", 1);
        assert!(late.timed_out && !late.passed());
        assert_eq!(late.failure(1), "Precheck timed out after 1s.");
        // Only the newest of what was printed is kept.
        let long = run("seq 1 3000; exit 1", 60);
        assert_eq!(long.stdout.chars().count(), CHECK_OUTPUT);
        assert!(long.stdout.ends_with("3000\n"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_hourly_one_starts_a_little_after_its_hour_and_a_frequent_one_on_it() {
        let zone = TimeZone::UTC;
        let late = spread("nightly", "0 * * * *", 3600, &zone);
        assert!((1..SPREAD).contains(&late), "{late}");
        assert_eq!(late, spread("nightly", "0 * * * *", 7200, &zone));
        assert_ne!(late, spread("nightly2", "0 * * * *", 3600, &zone));
        assert_eq!(spread("nightly", "*/10 * * * *", 600, &zone), 0);

        let root = std::env::temp_dir().join(format!("orcxide-spread-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let store = Store::new(root.clone());
        let automation: Automation = serde_json::from_str(
            r#"{"name":"nightly","schedule":"0 * * * *","agent":"claude","directory":"/x","prompt":"p",
                "precheck":null,"grace_minutes":0,"reuse":false,"since":0}"#,
        )
        .expect("an automation");
        store
            .change(|all| {
                all.push(automation);
                Ok(())
            })
            .expect("added");
        assert_eq!(store.take_due(3600, &zone).expect("early"), []);
        assert_eq!(store.take_due(3600 + late, &zone).expect("due").len(), 1);
        assert_eq!(store.take_due(3600 + SPREAD, &zone).expect("once"), []);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_paused_one_is_not_due_and_one_renamed_keeps_its_runs() {
        let root = std::env::temp_dir().join(format!("orcxide-pause-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let store = Store::new(root.clone());
        let automation: Automation = serde_json::from_str(
            r#"{"name":"a","schedule":"* * * * *","agent":"claude","directory":"/x","prompt":"p",
                "precheck":null,"grace_minutes":60,"reuse":false,"since":0}"#,
        )
        .expect("an automation");
        store
            .change(|all| {
                all.push(automation.clone());
                Ok(())
            })
            .expect("added");
        let zone = TimeZone::UTC;
        store.pause("a", true, 0).expect("paused");
        assert_eq!(store.take_due(3600, &zone).expect("none"), []);
        store.pause("a", false, 7200).expect("resumed");
        // What was due while it was paused is past.
        assert_eq!(store.take_due(7200, &zone).expect("none"), []);
        assert_eq!(store.take_due(7260, &zone).expect("due").len(), 1);
        let run = Run::new(7260, Outcome::Skipped, Cause::Manual);
        store.record("a", run.clone()).expect("recorded");
        let mut renamed = automation;
        renamed.name = "b".to_owned();
        store.replace("a", renamed).expect("renamed");
        assert_eq!(
            store.history().expect("history").runs.get("b"),
            Some(&vec![run])
        );
        assert!(store.pause("a", true, 0).is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
