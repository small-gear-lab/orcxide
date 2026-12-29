//! How much of the usage limits of an account is used, asked for as Orca asks: with the login or the key that each
//! service has here, at its endpoint or through its own command.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit f1b336028,
//! `src/shared/agent-usage/rate-limits/rate-limit-types.ts`, `src/main/rate-limits/service/service-result-policy.ts`,
//! `service-types.ts`, `service-poll-scheduler.ts` and `src/main/rate-limits/providers/claude/claude-usage-window.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

pub mod antigravity;
pub mod claude;
pub mod codex;
mod codex_backend;
pub mod copilot;
pub mod cursor;
pub mod deepseek;
pub mod gemini;
pub mod grok;
pub mod kimi;
pub mod minimax;
pub mod mistral;
pub mod muse;
pub mod opencode_go;
pub mod zcode;

use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process_group};

use serde_json::Value;

use crate::limits::Limit;

/// How often the usage is read by itself, in seconds.
pub const POLL_EVERY: u64 = 15 * 60;
/// A reading this new is not asked for again, unless the user asks.
pub const FRESH_FOR: u64 = 5 * 60;
/// How long the last good figures stay over a failure.
const STALE_AFTER: u64 = 30 * 60;
/// The same for failures that end by themselves.
const LONG_STALE_AFTER: u64 = 24 * 60 * 60;
/// The longest wait that an answer of a service can ask for.
const LONGEST_WAIT: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Ok,
    Error,
    /// There is nothing to show: not signed in, or no subscription.
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    MissingCredentials,
    /// The token has lapsed; the agent renews it when it next runs.
    StaleToken,
    MissingScope,
    RateLimited,
    Network,
    Server,
    Parse,
    CliUnavailable,
    UsageUnavailable,
}

/// What can be spent beyond the windows of a plan.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extra {
    /// Money with this code, or credits without it.
    pub currency: Option<String>,
    pub enabled: bool,
    pub balance: Option<f64>,
    pub spent: Option<f64>,
    pub limit: Option<f64>,
    pub spent_percent: Option<f64>,
    pub unlimited: bool,
}

/// Money that was paid in ahead.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Balance {
    pub currency: String,
    pub total: f64,
    pub granted: f64,
    pub topped_up: f64,
}

/// One answer about one account.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reading {
    pub status: Status,
    /// The window of five hours.
    pub session: Option<Limit>,
    pub weekly: Option<Limit>,
    /// The week of the model Fable alone.
    pub fable: Option<Limit>,
    pub monthly: Option<Limit>,
    /// The windows that have names of their own, as those of single models.
    pub buckets: Vec<(String, Limit)>,
    pub balances: Vec<Balance>,
    pub extra: Option<Extra>,
    pub plan: Option<String>,
    /// Resets that Codex lets the user spend.
    pub reset_credits: Option<u64>,
    /// When the first of them lapses.
    pub reset_expires: Option<u64>,
    /// When the figures were got, in seconds since 1970.
    pub updated: u64,
    /// In English; the window translates what it has a translation for.
    pub error: Option<String>,
    pub failure: Option<Failure>,
    /// Not to be asked again before this, unless the user asks.
    pub retry_at: Option<u64>,
}

impl Reading {
    pub(crate) fn failed(
        status: Status,
        failure: Failure,
        error: impl Into<String>,
        now: u64,
    ) -> Self {
        Self {
            status,
            failure: Some(failure),
            error: Some(error.into()),
            updated: now,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn has_data(&self) -> bool {
        self.windows().next().is_some()
            || !self.buckets.is_empty()
            || !self.balances.is_empty()
            || self.extra.as_ref().is_some_and(|extra| {
                extra.currency.is_some()
                    && extra.enabled
                    && extra.spent.is_some()
                    && extra.limit.is_none()
                    && extra.balance.is_none()
            })
    }

    /// The windows that are told of, the shortest first.
    pub fn windows(&self) -> impl Iterator<Item = &Limit> {
        [&self.session, &self.weekly, &self.fable, &self.monthly]
            .into_iter()
            .flatten()
    }

    /// What is shown after this answer: a passing failure leaves the figures of `before` for a while.
    #[must_use]
    pub fn after(self, before: Option<&Self>, now: u64) -> Self {
        if self.status != Status::Error || self.failure == Some(Failure::MissingCredentials) {
            return self;
        }
        let Some(before) = before else {
            return self;
        };
        let kept = if matches!(
            self.failure,
            Some(Failure::RateLimited | Failure::StaleToken)
        ) {
            LONG_STALE_AFTER
        } else {
            STALE_AFTER
        };
        if now.saturating_sub(before.updated) > kept {
            return self;
        }
        // A window that has started again since says nothing about the new one.
        let running = |limit: Option<Limit>| limit.filter(|l| l.resets.is_none_or(|at| at > now));
        let shown = Self {
            status: Status::Error,
            session: running(before.session),
            weekly: running(before.weekly),
            fable: running(before.fable),
            monthly: running(before.monthly),
            buckets: before
                .buckets
                .iter()
                .filter(|(_, limit)| running(Some(*limit)).is_some())
                .cloned()
                .collect(),
            balances: before.balances.clone(),
            extra: before.extra.clone(),
            plan: before.plan.clone(),
            reset_credits: before.reset_credits,
            reset_expires: before.reset_expires,
            updated: before.updated,
            error: self.error.clone(),
            failure: self.failure,
            retry_at: self.retry_at,
        };
        if shown.has_data() { shown } else { self }
    }

    /// Take the windows that the status line of Claude Code told of, which are newer than what was asked for.
    pub fn take_told(&mut self, told: &[Limit], now: u64) {
        let mut taken = false;
        for limit in told {
            let slot = match limit.minutes {
                300 => &mut self.session,
                10080 => &mut self.weekly,
                _ => continue,
            };
            if !is_stale(slot.as_ref(), limit, now) {
                taken |= *slot != Some(*limit);
                *slot = Some(*limit);
            }
        }
        if taken {
            self.updated = now;
            self.status = Status::Ok;
            self.error = None;
            self.failure = None;
        }
    }
}

/// Use only grows within a window, so a lower figure or an earlier reset is that of an idle session.
fn is_stale(before: Option<&Limit>, told: &Limit, now: u64) -> bool {
    // The two sources round the reset differently; windows apart are hours apart.
    const SAME: u64 = 60;
    let (Some(before), Some(resets)) = (before, told.resets) else {
        return false;
    };
    let Some(old) = before.resets.filter(|at| *at > now) else {
        return false;
    };
    if resets + SAME < old {
        return true;
    }
    resets.abs_diff(old) <= SAME && told.used_percent < before.used_percent
}

/// How long to wait before a failing account is asked again, after `failures` in a row.
#[must_use]
pub fn wait_after(failures: u32) -> u64 {
    (30_u64 << failures.saturating_sub(1).min(8)).min(POLL_EVERY)
}

/// The seconds that a `Retry-After` header asks for, or longer the more often it was refused.
pub(crate) fn rate_limit_wait(retry_after: &str, refusals: u32) -> u64 {
    const FLOORS: [u64; 4] = [300, 900, 1800, 3600];
    let floor = FLOORS[usize::try_from(refusals).map_or(3, |at| at.min(3))];
    let asked = retry_after.trim().parse::<u64>().unwrap_or(0);
    asked.max(floor).min(LONGEST_WAIT)
}

pub(crate) const fn percent(value: f64) -> f64 {
    value.clamp(0.0, 100.0)
}

/// `value` inside quotes of a configuration of `curl`.
pub(crate) fn quoted(value: &str) -> Option<String> {
    (!value.chars().any(char::is_control)).then(|| value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Run `curl` with `config` on its input, where a token is in no list of processes. The answer: its status, what it
/// says in `Retry-After`, and its body.
pub(crate) fn curl(curl: &[&str], config: &str) -> Option<(u16, String, String)> {
    let (program, before) = curl.split_first()?;
    let mut child = Command::new(program)
        .args(before)
        // No redirect is followed, so the token stays with the host it is for.
        .args(["-q", "--silent", "--globoff", "--max-time", "10"])
        .args(["--proto", "=https", "--write-out"])
        .arg("\n%{http_code} %header{retry-after}")
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(config.as_bytes()).ok()?;
    let output = child.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let (body, last) = text.rsplit_once('\n')?;
    let (code, wait) = last.split_once(' ').unwrap_or((last, ""));
    Some((code.parse().ok()?, wait.to_owned(), body.to_owned()))
}

/// [`curl`] for `url` with the headers, and with `body` in a POST.
fn send(
    with: &[&str],
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Option<(u16, String, String)> {
    let mut config = format!("url = \"{}\"\n", quoted(url)?);
    for (header, value) in headers {
        let line = quoted(&format!("{header}: {value}"))?;
        let _ = writeln!(config, "header = \"{line}\"");
    }
    if let Some(body) = body {
        let _ = writeln!(config, "data = \"{}\"", quoted(body)?);
    }
    curl(with, &config)
}

/// What a command of an agent came to.
struct Ran {
    /// None when it did not end in time.
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// Run `program` with `args` and `input`, for `seconds` at most; none when it can not be started. It and what it
/// started are ended afterwards.
fn run(
    program: &[&str],
    args: &[&str],
    env: &[(&str, &str)],
    input: &str,
    seconds: u64,
) -> Option<Ran> {
    /// What is more than this is not read.
    const MOST: u64 = 512 * 1024;
    let (program, before) = program.split_first()?;
    let mut child = Command::new(program)
        .args(before)
        .args(args)
        .envs(env.iter().copied())
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let reader = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            if let Some(pipe) = pipe {
                let _ = pipe.take(MOST).read_to_end(&mut text);
            }
            String::from_utf8_lossy(&text).into_owned()
        })
    };
    let stdout = reader(child.stdout.take().map(|p| Box::new(p) as _));
    let stderr = reader(child.stderr.take().map(|p| Box::new(p) as _));
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status.code().unwrap_or(-1)),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => break None,
        }
    };
    if let Some(group) = i32::try_from(child.id()).ok().and_then(Pid::from_raw) {
        let _ = kill_process_group(group, Signal::KILL);
    }
    let _ = child.wait();
    Some(Ran {
        code,
        stdout: stdout.join().unwrap_or_default(),
        stderr: stderr.join().unwrap_or_default(),
    })
}

/// Ask `url` with the headers, and read the JSON of a good answer. A failure is told in the words of Orca, about the
/// service `name`.
fn get_json(
    with: &[&str],
    url: &str,
    headers: &[(&str, &str)],
    name: &str,
    refusals: u32,
    now: u64,
) -> Result<Value, Box<Reading>> {
    let failed =
        |failure, error: String| Box::new(Reading::failed(Status::Error, failure, error, now));
    let unsent = || failed(Failure::Network, format!("{name} usage request failed"));
    let mut config = format!("url = \"{}\"\n", quoted(url).ok_or_else(unsent)?);
    for (header, value) in headers {
        let line = quoted(&format!("{header}: {value}")).ok_or_else(unsent)?;
        let _ = writeln!(config, "header = \"{line}\"");
    }
    let (code, wait, body) = curl(with, &config).ok_or_else(unsent)?;
    let refused = |said: &str| format!("{name} usage request {said} (HTTP {code})");
    match code {
        200..300 => serde_json::from_str(&body)
            .map_err(|_| failed(Failure::Parse, format!("{name} usage request failed"))),
        401 | 403 => Err(failed(Failure::UsageUnavailable, refused("unauthorized"))),
        429 => {
            let mut reading = failed(Failure::RateLimited, refused("failed"));
            reading.retry_at = Some(now + rate_limit_wait(&wait, refusals));
            Err(reading)
        }
        500.. => Err(failed(Failure::Server, refused("failed"))),
        _ => Err(failed(Failure::UsageUnavailable, refused("failed"))),
    }
}

/// A moment as seconds since 1970, from seconds, milliseconds or a date.
fn moment(value: &Value) -> Option<u64> {
    let number = value
        .as_u64()
        .or_else(|| value.as_str()?.trim().parse().ok());
    if let Some(number) = number {
        return Some(if number > 10_000_000_000 {
            number / 1000
        } else {
            number
        });
    }
    let stamp: jiff::Timestamp = value.as_str()?.parse().ok()?;
    u64::try_from(stamp.as_second()).ok()
}

/// A number that a service writes as a number or as text.
fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|n: &f64| n.is_finite())
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    use super::*;

    /// A `curl` that is a script: it keeps what it was given, and answers the next of `answers`.
    pub struct StandIn {
        pub root: PathBuf,
        script: String,
    }

    impl StandIn {
        pub fn curl(&self) -> [&str; 2] {
            ["sh", &self.script]
        }

        pub fn asked(&self) -> String {
            std::fs::read_to_string(self.root.join("asked")).unwrap_or_default()
        }
    }

    impl Drop for StandIn {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    pub fn stand_in(name: &str, answers: &[(&str, &str)]) -> StandIn {
        let root =
            std::env::temp_dir().join(format!("orcxide-limits-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        for (at, (code, body)) in answers.iter().enumerate() {
            let answer = format!("{body}\n{code} ");
            std::fs::write(root.join(format!("answer-{at}")), answer).expect("write");
        }
        let script = root.join("curl.sh");
        let text = format!(
            "cd '{}'\ncat >>asked\nn=$(cat count 2>/dev/null || echo 0)\necho $((n + 1)) >count\ncat answer-$n\n",
            root.display()
        );
        std::fs::write(&script, text).expect("write");
        StandIn {
            script: script.display().to_string(),
            root,
        }
    }

    fn limit(used: f64, resets: u64) -> Limit {
        Limit {
            minutes: 300,
            used_percent: used,
            resets: Some(resets),
        }
    }

    #[test]
    fn a_passing_failure_keeps_the_last_figures_for_a_while() {
        let before = Reading {
            session: Some(limit(40.0, 10_000)),
            updated: 1000,
            ..Reading::default()
        };
        let failed = |failure, now| {
            Reading::failed(Status::Error, failure, "no", now).after(Some(&before), now)
        };
        let kept = failed(Failure::Network, 1100);
        assert_eq!(kept.session, before.session);
        assert_eq!((kept.status, kept.updated), (Status::Error, 1000));
        // Old figures go, later for failures that end by themselves.
        assert_eq!(failed(Failure::Network, 3000).session, None);
        assert_eq!(failed(Failure::RateLimited, 3000).session, before.session);
        // Signed out means there is nothing of this account any more.
        assert_eq!(failed(Failure::MissingCredentials, 1100).session, None);
        // So does a window that has started again.
        assert_eq!(failed(Failure::RateLimited, 20_000).session, None);
    }

    #[test]
    fn a_status_line_is_taken_unless_it_is_behind() {
        let mut reading = Reading {
            session: Some(limit(40.0, 10_000)),
            status: Status::Error,
            ..Reading::default()
        };
        reading.take_told(&[limit(30.0, 10_010)], 100);
        assert_eq!(reading.session, Some(limit(40.0, 10_000)));
        reading.take_told(&[limit(45.0, 10_010)], 100);
        assert_eq!(reading.session, Some(limit(45.0, 10_010)));
        assert_eq!((reading.status, reading.updated), (Status::Ok, 100));
    }

    #[test]
    fn waits_grow() {
        assert_eq!([1, 2, 3, 20].map(wait_after), [30, 60, 120, POLL_EVERY]);
        assert_eq!(rate_limit_wait("", 0), 300);
        assert_eq!(rate_limit_wait("1000", 0), 1000);
        assert_eq!(rate_limit_wait("999999999", 9), LONGEST_WAIT);
    }
}
