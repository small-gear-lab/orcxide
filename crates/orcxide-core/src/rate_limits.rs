//! How much of the usage limits of an account is used, asked for as Orca asks: Claude with the token of its own login
//! at the endpoint of Anthropic, Codex through its app server.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit f1b336028,
//! `src/shared/agent-usage/rate-limits/rate-limit-types.ts`, `src/main/rate-limits/service/service-result-policy.ts`,
//! `service-types.ts`, `service-poll-scheduler.ts` and `src/main/rate-limits/providers/claude/claude-usage-window.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

pub mod claude;
pub mod codex;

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
    pub extra: Option<Extra>,
    pub plan: Option<String>,
    /// Resets that Codex lets the user spend.
    pub reset_credits: Option<u64>,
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
            extra: before.extra.clone(),
            plan: before.plan.clone(),
            reset_credits: before.reset_credits,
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

#[cfg(test)]
mod tests {
    use super::*;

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
