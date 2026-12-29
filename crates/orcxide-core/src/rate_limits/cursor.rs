//! The usage of a Cursor account, asked of its dashboard with the sign-in of Cursor CLI or of the IDE.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit 9e2ada721b08,
//! `src/main/rate-limits/providers/cursor/` and `src/main/foreign-sqlite-readers/readers/cursor-profile.ts`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;

use super::{Failure, Reading, Status, moment, number, percent, rate_limit_wait, run, send};
use crate::limits::Limit;

const SUMMARY: &str = "https://cursor.com/api/usage-summary";
const PERIOD: &str = "https://cursor.com/api/dashboard/get-current-period-usage";
const LEGACY: &str = "https://cursor.com/api/usage";
const MONTH: u64 = 43_200;
const ON_DEMAND: &str = "On-demand";
const SIGNED_OUT: &str =
    "No Cursor sign-in on this computer — sign in with Cursor IDE or `cursor-agent login`";
const EXPIRED: &str =
    "Cursor sign-in expired — sign in with Cursor IDE or run `cursor-agent login` again";

pub struct Ask<'a> {
    pub curl: &'a [&'a str],
    /// `XDG_CONFIG_HOME`, else `~/.config`.
    pub config: &'a Path,
    pub secret_tool: &'a [&'a str],
    pub refusals: u32,
}

impl Ask<'_> {
    /// Whether Cursor has left anything of a sign-in here.
    #[must_use]
    pub fn signed_in(&self) -> bool {
        self.config.join("cursor/auth.json").is_file()
            || self
                .config
                .join("Cursor/User/globalStorage/state.vscdb")
                .is_file()
    }
}

/// A token, and whose it is.
struct Session {
    token: String,
    subject: String,
    expires: Option<u64>,
}

fn session(raw: &str) -> Option<Session> {
    let token = raw.trim();
    let payload = token.split('.').nth(1)?.trim_end_matches('=');
    let payload = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let payload: Value = serde_json::from_slice(&payload).ok()?;
    let subject = payload["sub"].as_str()?.trim();
    (!subject.is_empty()).then(|| Session {
        token: token.to_owned(),
        subject: subject.to_owned(),
        expires: payload["exp"].as_u64(),
    })
}

/// The token in the text of the credentials, or whether it is kept in the keyring.
fn credentials(text: &str) -> Result<Option<String>, ()> {
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| ())?;
    let token = value["accessToken"].as_str().filter(|t| !t.is_empty());
    Ok(token.map(str::to_owned))
}

fn kept_in_keyring(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|v| v["storedIn"] == "os-secret-store")
}

/// The sign-ins that there are, the one of the keyring first, then that of the CLI, then that of the IDE; and why one
/// could not be read.
fn sessions(ask: &Ask) -> (Vec<Session>, Option<&'static str>) {
    let mut found = Vec::new();
    let mut error = None;
    let auth = std::fs::read_to_string(ask.config.join("cursor/auth.json"));
    match &auth {
        Ok(text) if kept_in_keyring(text) => {
            let args = [
                "search",
                "service",
                "cursor-credentials",
                "account",
                "cursor-user",
            ];
            match run(ask.secret_tool, &args, &[], "", 10) {
                Some(ran) if ran.code == Some(0) => {
                    let secret = ran.stdout.lines().find_map(|l| l.strip_prefix("secret = "));
                    match secret {
                        Some(secret) => found.extend(
                            credentials(secret)
                                .ok()
                                .flatten()
                                .and_then(|token| session(&token)),
                        ),
                        None if ran.stdout.lines().any(|l| l.starts_with('[')) => {
                            error = Some(
                                "orcxide couldn't read the Cursor login from your Linux keyring (locked or access not granted).",
                            );
                        }
                        None => {}
                    }
                }
                _ => error = Some("Unable to read the Cursor login from the Linux keyring"),
            }
        }
        Ok(text) => match credentials(text) {
            Ok(token) => found.extend(token.and_then(|token| session(&token))),
            Err(()) => error = Some("Cursor CLI auth file is invalid"),
        },
        Err(failed) if failed.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => error = Some("Unable to read the Cursor CLI auth file"),
    }
    match desktop(&ask.config.join("Cursor/User/globalStorage/state.vscdb")) {
        // A token that the IDE has encrypted is not read here.
        Some(token) if token.starts_with("cursor-safe-storage:") => {
            error = Some("Unable to decrypt the Cursor IDE login");
        }
        token => found.extend(token.and_then(|token| session(&token))),
    }
    (found, error)
}

/// The token that the IDE keeps in its database, which is only read.
fn desktop(database: &Path) -> Option<String> {
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
    let database = rusqlite::Connection::open_with_flags(database, flags).ok()?;
    database
        .query_row(
            "SELECT value FROM ItemTable WHERE key = 'cursorAuth/accessToken'",
            [],
            |row| row.get::<_, String>(0),
        )
        .ok()
}

/// What an address of the dashboard answered.
enum Answer {
    Data(Value),
    Status(u16, Box<Reading>),
}

fn asked(ask: &Ask, url: &str, session: &Session, post: bool, now: u64) -> Answer {
    let failed =
        |failure, error: String| Box::new(Reading::failed(Status::Error, failure, error, now));
    let subject = encoded(&session.subject);
    let cookie = format!("WorkosCursorSessionToken={subject}%3A%3A{}", session.token);
    let mut headers = vec![
        ("Accept", "application/json"),
        ("Origin", "https://cursor.com"),
        ("Referer", "https://cursor.com/dashboard"),
        ("Cookie", cookie.as_str()),
    ];
    if post {
        headers.push(("Content-Type", "application/json"));
    }
    let Some((code, wait, body)) = send(ask.curl, url, &headers, post.then_some("{}")) else {
        return Answer::Status(
            0,
            failed(Failure::Network, "Cursor usage request failed".to_owned()),
        );
    };
    match code {
        200..300 => serde_json::from_str(&body).map_or_else(
            |_| {
                let error = "Cursor usage response could not be parsed".to_owned();
                Answer::Status(code, failed(Failure::Parse, error))
            },
            Answer::Data,
        ),
        401 => Answer::Status(code, failed(Failure::StaleToken, EXPIRED.to_owned())),
        429 => {
            let error = "Cursor usage is rate limited right now".to_owned();
            let mut reading = failed(Failure::RateLimited, error);
            reading.retry_at = Some(now + rate_limit_wait(&wait, ask.refusals));
            Answer::Status(code, reading)
        }
        _ => Answer::Status(
            code,
            failed(
                Failure::Server,
                format!("Cursor usage request failed (HTTP {code})"),
            ),
        ),
    }
}

fn encoded(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// What a summary of the usage says.
struct Mapped {
    monthly: Option<Limit>,
    buckets: Vec<(String, Limit)>,
    plan: Option<String>,
    unlimited: bool,
    minutes: u64,
}

impl Mapped {
    const fn anything(&self) -> bool {
        self.monthly.is_some() || !self.buckets.is_empty()
    }

    fn used(&self) -> bool {
        self.monthly.is_some_and(|m| m.used_percent > 0.0)
            || self
                .buckets
                .iter()
                .any(|(name, l)| name != ON_DEMAND && l.used_percent > 0.0)
    }
}

/// How much of a pool is used, from its figures, else from what it says.
fn pool(pool: &Value, field: &str) -> Option<f64> {
    match (number(&pool["used"]), number(&pool["limit"])) {
        (Some(used), Some(limit)) if limit > 0.0 => Some(used / limit * 100.0),
        _ => number(&pool[field]),
    }
}

fn mapped(start: &Value, end: &Value, usage: &Value, value: &Value) -> Mapped {
    let (start, end) = (moment(start), moment(end));
    let minutes = match (start, end) {
        (Some(start), Some(end)) if end > start => ((end - start + 30) / 60).max(1),
        _ => MONTH,
    };
    let limit = |used: f64| Limit {
        minutes,
        used_percent: percent(used),
        resets: end,
    };
    let (first, other) = (&usage["plan"], &usage["overall"]);
    let plan = if first["enabled"] == false && other["enabled"] == true || first.is_null() {
        other
    } else {
        first
    };
    let enabled = plan["enabled"] != false;
    let mut buckets = Vec::new();
    for (name, field) in [
        ("Cursor Models", "autoPercentUsed"),
        ("Other Models", "apiPercentUsed"),
    ] {
        if let Some(used) = enabled.then(|| number(&plan[field])).flatten() {
            buckets.push((name.to_owned(), limit(used)));
        }
    }
    let on_demand = &usage["onDemand"];
    if on_demand["enabled"] == true
        && let Some(used) = pool(on_demand, "totalPercentUsed")
    {
        buckets.push((ON_DEMAND.to_owned(), limit(used)));
    }
    let total = enabled
        .then(|| number(&plan["totalPercentUsed"]).or_else(|| pool(plan, "totalPercentUsed")))
        .flatten();
    Mapped {
        monthly: total.map(limit),
        buckets,
        plan: value["membershipType"]
            .as_str()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned),
        unlimited: value["isUnlimited"] == true,
        minutes,
    }
}

impl Mapped {
    fn reading(self, now: u64) -> Reading {
        Reading {
            monthly: self.monthly,
            buckets: self.buckets,
            plan: self.plan,
            updated: now,
            ..Reading::default()
        }
    }
}

/// The quota counted in requests that older plans have: that of `gpt-4`, else the largest.
fn legacy(value: &Value) -> Option<Limit> {
    let quota = |entry: &Value| {
        let limit = number(&entry["maxRequestUsage"]).filter(|l| *l > 0.0)?;
        Some((number(&entry["numRequests"])?, limit))
    };
    let (used, limit) = quota(&value["gpt-4"]).or_else(|| {
        value
            .as_object()?
            .values()
            .filter_map(quota)
            .max_by(|a, b| a.1.total_cmp(&b.1))
    })?;
    // A month after the start, or the last day of a shorter month.
    let resets = moment(&value["startOfMonth"]).and_then(|start| {
        let start = jiff::Timestamp::from_second(i64::try_from(start).ok()?).ok()?;
        let month = jiff::Span::new().months(1);
        let zone = jiff::tz::TimeZone::UTC;
        let end = zone.to_datetime(start).checked_add(month).ok()?;
        let end = zone.to_timestamp(end).ok()?;
        u64::try_from(end.as_second()).ok()
    });
    Some(Limit {
        minutes: MONTH,
        used_percent: percent(used / limit * 100.0),
        resets,
    })
}

#[must_use]
pub fn read(ask: &Ask, now: u64) -> Reading {
    let (sessions, error) = sessions(ask);
    let live: Vec<&Session> = sessions
        .iter()
        .filter(|s| s.expires.is_none_or(|at| at > now))
        .collect();
    if live.is_empty() {
        return match (error, sessions.is_empty()) {
            (_, false) => Reading::failed(Status::Error, Failure::StaleToken, EXPIRED, now),
            (Some(error), true) => {
                Reading::failed(Status::Error, Failure::MissingCredentials, error, now)
            }
            (None, true) => Reading::failed(
                Status::Unavailable,
                Failure::MissingCredentials,
                SIGNED_OUT,
                now,
            ),
        };
    }
    // Another sign-in is tried when one is refused.
    let mut refused = None;
    for session in live {
        match asked(ask, SUMMARY, session, false, now) {
            Answer::Data(summary) => return usage(ask, session, &summary, now),
            Answer::Status(401, reading) => {
                refused.get_or_insert(reading);
            }
            Answer::Status(_, reading) => return *reading,
        }
    }
    refused.map_or_else(Reading::default, |reading| *reading)
}

fn usage(ask: &Ask, session: &Session, summary: &Value, now: u64) -> Reading {
    let of_summary = mapped(
        &summary["billingCycleStart"],
        &summary["billingCycleEnd"],
        &summary["individualUsage"],
        summary,
    );
    let unified = of_summary
        .plan
        .as_deref()
        .is_some_and(|p| p.starts_with("unified_"));
    let pools = of_summary.monthly.is_some()
        || of_summary.buckets.iter().any(|(name, _)| name != ON_DEMAND);
    let idle = !of_summary.unlimited && pools && !of_summary.used();
    // The summary of these plans lags; the current period says more.
    if unified || idle {
        match asked(ask, PERIOD, session, true, now) {
            Answer::Data(current) => {
                let start = &current["billingCycleStart"];
                let end = &current["billingCycleEnd"];
                if moment(start).zip(moment(end)).is_some_and(|(s, e)| e > s) {
                    let plan = serde_json::json!({ "plan": current["planUsage"] });
                    let mut period = mapped(start, end, &plan, &Value::Null);
                    if period.anything()
                        && (unified || period.minutes < 27 * 24 * 60 || period.used())
                    {
                        period.plan.clone_from(&of_summary.plan);
                        period.buckets.extend(
                            of_summary
                                .buckets
                                .iter()
                                .filter(|(n, _)| n == ON_DEMAND)
                                .cloned(),
                        );
                        return period.reading(now);
                    }
                }
            }
            Answer::Status(code, reading) => {
                let retired =
                    [404, 405, 501].contains(&code) || reading.failure == Some(Failure::Parse);
                if unified && !retired {
                    return *reading;
                }
            }
        }
    }
    if of_summary.unlimited {
        return Reading {
            plan: of_summary.plan,
            updated: now,
            ..Reading::default()
        };
    }
    if of_summary.anything() {
        return of_summary.reading(now);
    }
    let url = format!("{LEGACY}?user={}", encoded(&session.subject));
    match asked(ask, &url, session, false, now) {
        Answer::Data(value) => match legacy(&value) {
            Some(monthly) => Reading {
                monthly: Some(monthly),
                plan: of_summary.plan,
                updated: now,
                ..Reading::default()
            },
            None => Reading::failed(
                Status::Unavailable,
                Failure::UsageUnavailable,
                "Cursor reported no usage allowance for this account",
                now,
            ),
        },
        Answer::Status(_, reading) => *reading,
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::stand_in;
    use super::*;

    #[test]
    fn the_sign_in_of_the_cli_is_asked_about_and_an_expired_one_is_said() {
        let summary = r#"{"membershipType":"pro","billingCycleStart":"2027-01-01T00:00:00Z","billingCycleEnd":"2027-02-01T00:00:00Z",
            "individualUsage":{"plan":{"totalPercentUsed":12,"autoPercentUsed":3},"onDemand":{"enabled":true,"used":1,"limit":4}}}"#;
        let service = stand_in("cursor", &[("200", summary)]);
        std::fs::create_dir_all(service.root.join("cursor")).expect("directory");
        let claims = URL_SAFE_NO_PAD.encode(r#"{"sub":"user|1","exp":2000000000}"#);
        let token = format!("h.{claims}.s");
        std::fs::write(
            service.root.join("cursor/auth.json"),
            format!(r#"{{"accessToken":"{token}"}}"#),
        )
        .expect("write");
        let curl = service.curl();
        let ask = Ask {
            curl: &curl,
            config: &service.root,
            secret_tool: &["false"],
            refusals: 0,
        };
        let reading = read(&ask, 1_800_000_000);
        assert_eq!(
            reading.monthly.map(|m| m.used_percent.to_string()),
            Some("12".to_owned())
        );
        let names: Vec<&str> = reading.buckets.iter().map(|b| b.0.as_str()).collect();
        assert_eq!(names, ["Cursor Models", ON_DEMAND]);
        assert!(
            service
                .asked()
                .contains("WorkosCursorSessionToken=user%7C1%3A%3Ah.")
        );
        assert_eq!(read(&ask, 2_000_000_001).error.as_deref(), Some(EXPIRED));
        let empty = service.root.join("none");
        let ask = Ask {
            config: &empty,
            ..ask
        };
        assert_eq!(read(&ask, 1).status, Status::Unavailable);
    }
}
