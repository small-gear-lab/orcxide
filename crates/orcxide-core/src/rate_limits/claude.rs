//! The usage of a Claude account, from the endpoint of Anthropic, with the token that Claude Code keeps.
//!
//! The token is sent to that endpoint only, through the proxy that the settings of Claude name if they name one, and
//! is handed to `curl` on its input, so that it is in no list of processes. It is never renewed: only Claude Code does
//! that.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit f1b336028, in `src/main/rate-limits/providers/claude/`:
//! `claude-oauth-credentials.ts`, `claude-oauth-usage-request.ts`, `claude-oauth-usage-error.ts`,
//! `claude-usage-window.ts`, `claude-usage-credits.ts`, `claude-active-usage-fetch.ts`,
//! `claude-usage-error-classification.ts`, `claude-usage-result.ts` and `claude-settings-proxy.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;

use super::{Extra, Failure, Reading, Status, percent, rate_limit_wait};
use crate::limits::Limit;

/// The only address the token is sent to.
const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const NO_PLAN: &str = "No subscription plan — API key billing";
const UNAVAILABLE: &str = "Claude usage is unavailable.";
const WAITING: &str = "Claude usage updates the next time Claude runs.";
const SIGN_IN: &str = "Sign in again to use this account.";

/// What is asked with.
pub struct Ask<'a> {
    /// The folder of the account, as `~/.claude`.
    pub directory: &'a Path,
    /// `curl` and arguments that go before its own.
    pub curl: &'a [&'a str],
    /// The environment of the process.
    pub env: &'a dyn Fn(&str) -> Option<String>,
    /// How often in a row the service has refused, which makes the wait longer.
    pub refusals: u32,
}

#[derive(Default)]
struct Login {
    token: Option<String>,
    renewable: bool,
    /// When the token that renews lapses, in milliseconds.
    renewable_until: Option<u64>,
    plan: Option<String>,
}

fn login(directory: &Path) -> Result<Login, ()> {
    let text = match fs::read_to_string(directory.join(".credentials.json")) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Login::default()),
        Err(_) => return Err(()),
    };
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| ())?;
    let oauth = &value["claudeAiOauth"];
    let text_of = |key: &str| {
        oauth[key]
            .as_str()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
    };
    Ok(Login {
        token: text_of("accessToken"),
        renewable: text_of("refreshToken").is_some(),
        renewable_until: oauth["refreshTokenExpiresAt"].as_u64(),
        plan: text_of("subscriptionType"),
    })
}

/// The proxy that the settings of Claude name for its own requests, and the hosts it is not for.
fn proxy(directory: &Path, env: &dyn Fn(&str) -> Option<String>) -> Option<(String, String)> {
    const PROXIES: [&str; 4] = ["https_proxy", "HTTPS_PROXY", "http_proxy", "HTTP_PROXY"];
    let managed = env("ORCXIDE_CLAUDE_MANAGED_SETTINGS")
        .unwrap_or_else(|| "/etc/claude-code/managed-settings.json".to_owned());
    let mut found: Vec<Value> = Vec::new();
    for file in [directory.join("settings.json"), managed.into()] {
        let value: Value = fs::read_to_string(file)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        found.push(value["env"].clone());
    }
    // The managed settings are the last word.
    let said = |key: &str| {
        found
            .iter()
            .rev()
            .find_map(|settings| settings[key].as_str())
            .map(str::to_owned)
    };
    let address = PROXIES
        .iter()
        .find_map(|key| said(key).filter(|v| !v.trim().is_empty()))?;
    let none = said("no_proxy")
        .or_else(|| said("NO_PROXY"))
        .or_else(|| env("no_proxy"))
        .or_else(|| env("NO_PROXY"))
        .unwrap_or_default();
    Some((address, none))
}

/// `value` inside quotes of a configuration of `curl`.
fn quoted(value: &str) -> Option<String> {
    (!value.chars().any(char::is_control)).then(|| value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The answer of the endpoint: its status, what it says in `Retry-After`, and its body.
fn request(ask: &Ask, token: &str) -> Option<(u16, String, String)> {
    let mut config = format!(
        "url = \"{USAGE_URL}\"\nheader = \"Authorization: Bearer {}\"\n\
         header = \"anthropic-beta: oauth-2025-04-20\"\nheader = \"Accept: application/json\"\n",
        quoted(token)?
    );
    if let Some((address, none)) = proxy(ask.directory, ask.env) {
        // Never around a proxy that the settings ask for.
        for line in [("proxy", address), ("noproxy", none)] {
            let _ = writeln!(config, "{} = \"{}\"", line.0, quoted(&line.1)?);
        }
    }
    let (program, before) = ask.curl.split_first()?;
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

fn window(value: &Value, minutes: u64) -> Option<Limit> {
    let used = value["utilization"]
        .as_f64()
        .or_else(|| value["used_percentage"].as_f64())?;
    Some(Limit {
        minutes,
        used_percent: percent(used),
        resets: moment(&value["resets_at"]),
    })
}

fn fable(data: &Value) -> Option<Limit> {
    const WEEK: u64 = 7 * 24 * 60;
    let scoped = data["limits"].as_array().and_then(|limits| {
        limits.iter().find(|limit| {
            limit["kind"] == "weekly_scoped"
                && limit
                    .pointer("/scope/model/display_name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.trim().eq_ignore_ascii_case("fable"))
        })
    });
    scoped
        .and_then(|limit| {
            Some(Limit {
                minutes: WEEK,
                used_percent: percent(limit["percent"].as_f64()?),
                resets: moment(&limit["resets_at"]),
            })
        })
        .or_else(|| {
            ["fable_weekly", "fable_seven_day", "seven_day_fable"]
                .iter()
                .find_map(|key| window(&data[*key], WEEK))
        })
}

/// Money in minor units, as 200000 with two places for 2000.
fn money(amount: &Value, places: Option<u64>) -> Option<f64> {
    let places = i32::try_from(places.unwrap_or(2))
        .ok()
        .filter(|p| *p <= 6)?;
    Some(amount.as_f64()? / 10_f64.powi(places))
}

fn major(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| money(&value["amount_minor"], value["exponent"].as_u64()))
}

fn share(spent: Option<f64>, limit: Option<f64>) -> Option<f64> {
    let limit = limit.filter(|l| *l > 0.0)?;
    Some(percent(spent? / limit * 100.0))
}

fn spend(data: &Value) -> Option<Extra> {
    let spend = &data["spend"];
    if !spend.is_object() {
        return None;
    }
    let used = major(&spend["used"]);
    let limit = major(&spend["limit"]).or_else(|| major(&spend["cap"]["money"]));
    let balance = major(&spend["balance"]);
    if limit.is_none() && balance.is_none() {
        return None;
    }
    let currency = [
        &spend["used"],
        &spend["limit"],
        &spend["cap"]["money"],
        &spend["balance"],
    ]
    .iter()
    .find_map(|money| money["currency"].as_str())
    .unwrap_or("USD");
    Some(Extra {
        currency: Some(currency.to_owned()),
        enabled: spend["enabled"] == true,
        balance,
        spent: used,
        limit,
        spent_percent: spend["percent"]
            .as_f64()
            .map(percent)
            .or_else(|| share(used, limit)),
        unlimited: false,
    })
}

/// What older answers say instead of `spend`.
fn extra_usage(data: &Value) -> Option<Extra> {
    let extra = &data["extra_usage"];
    let places = extra["decimal_places"].as_u64();
    let limit = money(&extra["monthly_limit"], places)?;
    let spent = money(&extra["used_credits"], places);
    Some(Extra {
        currency: Some(
            extra["currency"]
                .as_str()
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .unwrap_or("USD")
                .to_owned(),
        ),
        enabled: extra["is_enabled"] == true,
        balance: None,
        spent,
        limit: Some(limit),
        // The amounts first: `utilization` has been seen as a fraction as well as a percentage.
        spent_percent: share(spent, Some(limit))
            .or_else(|| extra["utilization"].as_f64().map(percent)),
        unlimited: false,
    })
}

/// An Enterprise seat without caps says only what was spent.
fn spend_without_cap(data: &Value) -> Option<Extra> {
    let spend = &data["spend"];
    let no_caps = ["limit", "cap", "balance"]
        .iter()
        .all(|key| spend.get(*key).is_some_and(Value::is_null));
    let extra = &data["extra_usage"];
    let capped = extra.is_object()
        && !(extra["is_enabled"] == true && extra.get("monthly_limit").is_some_and(Value::is_null));
    if spend["enabled"] != true || !no_caps || capped {
        return None;
    }
    Some(Extra {
        currency: Some(
            spend["used"]["currency"]
                .as_str()
                .unwrap_or("USD")
                .to_owned(),
        ),
        enabled: true,
        spent: Some(major(&spend["used"]).filter(|s| *s >= 0.0)?),
        ..Extra::default()
    })
}

fn reading(data: &Value, plan: Option<String>, now: u64) -> Reading {
    let session = window(&data["five_hour"], 5 * 60);
    let weekly = window(&data["seven_day"], 7 * 24 * 60);
    let windows = session.is_some() || weekly.is_some();
    let balance = spend(data).or_else(|| extra_usage(data));
    // With windows, what was spent is what goes beyond them; without, it is the limit.
    let monthly = if windows {
        None
    } else {
        [spend(data), extra_usage(data)]
            .into_iter()
            .flatten()
            .find(|extra| extra.limit.is_some_and(|l| l > 0.0))
            .and_then(|extra| {
                Some(Limit {
                    minutes: 30 * 24 * 60,
                    used_percent: extra.spent_percent?,
                    resets: None,
                })
            })
    };
    let enterprise = plan
        .as_deref()
        .is_some_and(|p| p.eq_ignore_ascii_case("enterprise"));
    Reading {
        status: Status::Ok,
        session,
        weekly,
        fable: fable(data),
        monthly,
        extra: balance.or_else(|| {
            (enterprise && !windows)
                .then(|| spend_without_cap(data))
                .flatten()
        }),
        plan,
        updated: now,
        ..Reading::default()
    }
}

/// The failure that an answer other than 200 stands for.
fn refused(ask: &Ask, login: &Login, code: u16, wait: &str, body: &str, now: u64) -> Reading {
    let said: Value = serde_json::from_str(body).unwrap_or_default();
    let said = said["error"]["message"].as_str().unwrap_or_default().trim();
    let failed = |failure, error: &str| Reading::failed(Status::Error, failure, error, now);
    match code {
        429 => {
            let mut reading = failed(
                Failure::RateLimited,
                "Claude usage is rate limited right now.",
            );
            reading.retry_at = Some(now + rate_limit_wait(wait, ask.refusals));
            reading
        }
        403 if said.contains("user:profile") => failed(
            Failure::MissingScope,
            "OAuth token is missing the required user:profile scope.",
        ),
        401 | 403 => {
            let renewable = login.renewable
                && login.renewable_until.is_none_or(|at| at / 1000 > now)
                && !said.to_lowercase().contains("revoked");
            if renewable {
                failed(Failure::StaleToken, WAITING)
            } else {
                failed(Failure::MissingCredentials, SIGN_IN)
            }
        }
        500.. => failed(Failure::Server, UNAVAILABLE),
        _ => failed(Failure::UsageUnavailable, UNAVAILABLE),
    }
}

/// Ask how much of the limits of the account in `ask.directory` is used.
#[must_use]
pub fn read(ask: &Ask, now: u64) -> Reading {
    let Ok(login) = login(ask.directory) else {
        return Reading::failed(Status::Error, Failure::UsageUnavailable, UNAVAILABLE, now);
    };
    let Some(token) = &login.token else {
        if login.renewable || login.plan.is_some() {
            return Reading::failed(Status::Error, Failure::MissingCredentials, SIGN_IN, now);
        }
        if (ask.env)("CLAUDE_CODE_OAUTH_TOKEN").is_some_and(|t| !t.trim().is_empty()) {
            return Reading::failed(Status::Error, Failure::MissingScope, WAITING, now);
        }
        return Reading::failed(
            Status::Unavailable,
            Failure::MissingCredentials,
            NO_PLAN,
            now,
        );
    };
    let Some((code, wait, body)) = request(ask, token) else {
        return Reading::failed(Status::Error, Failure::Network, UNAVAILABLE, now);
    };
    if code != 200 {
        return refused(ask, &login, code, &wait, &body, now);
    }
    match serde_json::from_str::<Value>(&body) {
        Ok(data) => reading(&data, login.plan, now),
        Err(_) => Reading::failed(Status::Error, Failure::Parse, UNAVAILABLE, now),
    }
}

#[cfg(test)]
mod tests;
