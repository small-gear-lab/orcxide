//! The usage of a Grok account, with the token that the `grok` program keeps, from the billing endpoint it uses. The
//! token is never renewed: only `grok` does that.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit 482c3f763, in
//! `src/main/rate-limits/providers/grok/`: `grok-auth.ts`, `grok-fetcher.ts` and `grok-usage-result.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde_json::Value;

use super::{Failure, Reading, Status, get_json, moment, number, percent};
use crate::limits::Limit;

const PROXY: &str = "https://cli-chat-proxy.grok.com/v1";
const ISSUER: &str = "https://auth.x.ai";
const WEEK: u64 = 7 * 24 * 60;
const MONTH: u64 = 30 * 24 * 60;
/// A token that lapses sooner than this is as good as lapsed.
const SKEW: u64 = 5 * 60;
const EXPIRED: &str = "Grok sign-in expired — run grok on the computer running orcxide; sign in if prompted. \
                       No chat message is needed.";

/// What is asked with.
pub struct Ask<'a> {
    /// The folder of Grok, as `~/.grok`.
    pub directory: &'a Path,
    /// `curl` and arguments that go before its own.
    pub curl: &'a [&'a str],
    /// The environment of the process.
    pub env: &'a dyn Fn(&str) -> Option<String>,
    pub refusals: u32,
}

struct Session {
    token: String,
    user: Option<String>,
    expires: Option<u64>,
}

impl Session {
    fn fresh(&self, now: u64) -> bool {
        self.expires.is_none_or(|at| at > now + SKEW)
    }
}

enum Login {
    /// A sign-in of xAI.
    Own(Session),
    /// Only the sign-in through Cursor, whose token the billing endpoint refuses.
    Cursor,
    Missing,
}

/// The sign-in to use: that of xAI, the fresh one first, else another issuer's when there is none of xAI.
fn login(auth: &Value, now: u64) -> Login {
    let (mut lapsed, mut other, mut cursor, mut preferred) = (None, None, false, false);
    for (key, entry) in auth.as_object().into_iter().flatten() {
        let own = key == ISSUER || key.starts_with(&format!("{ISSUER}::"));
        preferred |= own;
        let Some(token) = entry["key"].as_str().filter(|t| !t.is_empty()) else {
            continue;
        };
        if key == "cursor::session" {
            cursor = true;
            continue;
        }
        let session = Session {
            token: token.to_owned(),
            user: entry["user_id"].as_str().map(str::to_owned),
            expires: moment(&entry["expires_at"]),
        };
        if own {
            if session.fresh(now) {
                return Login::Own(session);
            }
            lapsed.get_or_insert(session);
        } else {
            other.get_or_insert(session);
        }
    }
    match lapsed.or_else(|| other.filter(|_| !preferred)) {
        Some(session) => Login::Own(session),
        None if cursor => Login::Cursor,
        None => Login::Missing,
    }
}

fn money(config: &Value, key: &str) -> Option<f64> {
    number(&config[key]["val"])
}

fn scalars(config: &Value) -> [Option<f64>; 5] {
    [
        "onDemandCap",
        "onDemandUsed",
        "prepaidBalance",
        "monthlyLimit",
        "used",
    ]
    .map(|key| money(config, key))
}

fn spent(config: &Value) -> bool {
    ["onDemandUsed", "used"]
        .iter()
        .any(|key| money(config, key).is_some_and(|v| v > 0.0))
}

fn period_end(config: &Value) -> Option<u64> {
    let end = &config["currentPeriod"]["end"];
    moment(if end.is_null() {
        &config["billingPeriodEnd"]
    } else {
        end
    })
}

fn monthly(config: &Value) -> Option<Limit> {
    let limit = money(config, "monthlyLimit").filter(|l| *l > 0.0)?;
    Some(Limit {
        minutes: MONTH,
        used_percent: percent(money(config, "used")? / limit * 100.0),
        resets: period_end(config),
    })
}

/// Whether a percentage that is left out says nothing, rather than that nothing is used.
fn unreported(config: &Value) -> bool {
    if money(config, "onDemandCap") == Some(0.0) {
        return spent(config);
    }
    scalars(config).contains(&Some(0.0))
}

/// Whether the period is a week, by what the answer says twice.
fn whole_week(config: &Value) -> bool {
    let period = &config["currentPeriod"];
    let same = |a: &Value, b: &Value| moment(a).is_some() && moment(a) == moment(b);
    period["type"] == "USAGE_PERIOD_TYPE_WEEKLY"
        && same(&period["start"], &config["billingPeriodStart"])
        && same(&period["end"], &config["billingPeriodEnd"])
}

fn free(tier: &str) -> bool {
    let tier = tier.to_lowercase();
    tier.strip_prefix("subscription_tier_").unwrap_or(&tier) == "free"
}

fn tier(config: &Value) -> Option<&str> {
    config["subscriptionTier"]
        .as_str()
        .map(str::trim)
        .filter(|t| !t.is_empty())
}

fn weekly(config: &Value, tier: Option<&str>) -> Option<Limit> {
    let used = match config.get("creditUsagePercent") {
        Some(said) => said.as_f64()?,
        None if tier.is_some_and(free) || unreported(config) || monthly(config).is_some() => {
            return None;
        }
        None if whole_week(config) => 0.0,
        None => return None,
    };
    Some(Limit {
        minutes: WEEK,
        used_percent: percent(used),
        resets: period_end(config),
    })
}

/// The billing figures of an answer, which are in `config` or at its top.
fn config(data: &Value) -> Option<&Value> {
    if data["config"].is_object() {
        return Some(&data["config"]);
    }
    let flat = [
        "creditUsagePercent",
        "currentPeriod",
        "billingPeriodStart",
        "billingPeriodEnd",
        "subscriptionTier",
        "monthlyLimit",
        "used",
        "onDemandCap",
        "onDemandUsed",
        "prepaidBalance",
    ];
    flat.iter()
        .any(|key| data.get(key).is_some())
        .then_some(data)
}

fn found(weekly: Option<Limit>, monthly: Option<Limit>, plan: Option<&str>, now: u64) -> Reading {
    Reading {
        status: Status::Ok,
        weekly,
        monthly,
        plan: plan.map(str::to_owned),
        updated: now,
        ..Reading::default()
    }
}

fn nothing(said: &str, now: u64) -> Reading {
    Reading::failed(Status::Unavailable, Failure::UsageUnavailable, said, now)
}

fn billing(ask: &Ask, session: &Session, now: u64) -> Result<Reading, Box<Reading>> {
    let base = (ask.env)("GROK_CLI_CHAT_PROXY_BASE_URL")
        .map(|url| url.trim().trim_end_matches('/').to_owned())
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| PROXY.to_owned());
    let bearer = format!("Bearer {}", session.token);
    let mut headers = vec![
        ("Authorization", bearer.as_str()),
        ("X-XAI-Token-Auth", "xai-grok-cli"),
        ("Accept", "application/json"),
    ];
    headers.extend(session.user.as_deref().map(|user| ("x-userid", user)));
    let get = |url: String| get_json(ask.curl, &url, &headers, "Grok", ask.refusals, now);
    let data = get(format!("{base}/billing?format=credits"))?;
    let Some(credits) = config(&data) else {
        return Ok(nothing("Grok billing response did not include config", now));
    };
    let plan = tier(credits);
    let explicit = credits["creditUsagePercent"].is_number();
    if let Some(week) = (explicit || plan.is_some())
        .then(|| weekly(credits, plan))
        .flatten()
    {
        return Ok(found(Some(week), None, plan, now));
    }
    if let Some(month) = monthly(credits) {
        return Ok(found(None, Some(month), plan, now));
    }
    // The default view can have a monthly budget that the view of credits leaves out.
    let data = get(format!("{base}/billing"))?;
    let other = if data["config"].is_object() {
        &data["config"]
    } else {
        &data
    };
    let month = monthly(other);
    let plan = plan.or_else(|| tier(other));
    let zero = (month.is_none() && !spent(other))
        .then(|| {
            let mut merged = other.as_object().cloned().unwrap_or_default();
            merged.retain(|key, _| key == "onDemandCap" || key == "used");
            merged.extend(credits.as_object().cloned().unwrap_or_default());
            weekly(&Value::Object(merged), plan)
        })
        .flatten();
    if month.is_some() || zero.is_some() {
        return Ok(found(zero, month, plan, now));
    }
    let reported = |c: &Value| scalars(c).iter().any(Option::is_some);
    Ok(nothing(
        if reported(credits) || reported(other) {
            "Grok did not report a usage percentage for this account"
        } else {
            "Grok billing response did not include credit usage"
        },
        now,
    ))
}

/// Ask how much of the limits of the Grok account is used.
#[must_use]
pub fn read(ask: &Ask, now: u64) -> Reading {
    let failed = |failure, error: &str| Reading::failed(Status::Error, failure, error, now);
    let signed_out = || {
        let said = "Not signed in to Grok — run grok login";
        Reading::failed(Status::Unavailable, Failure::MissingCredentials, said, now)
    };
    let text = match fs::read_to_string(ask.directory.join("auth.json")) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return signed_out(),
        Err(_) => {
            return failed(
                Failure::UsageUnavailable,
                &crate::words::said("Unable to read Grok auth file", &[]),
            );
        }
    };
    let Ok(auth) = serde_json::from_str::<Value>(&text) else {
        return failed(
            Failure::Parse,
            &crate::words::said("Grok auth file is invalid", &[]),
        );
    };
    match login(&auth, now) {
        Login::Missing => signed_out(),
        Login::Cursor => nothing(
            "Grok usage is not available yet for Grok Build 2.0 sign-ins",
            now,
        ),
        Login::Own(session) if !session.fresh(now) => failed(Failure::StaleToken, EXPIRED),
        Login::Own(session) => billing(ask, &session, now).unwrap_or_else(|reading| *reading),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rate_limits::tests::stand_in;

    #[test]
    fn a_week_comes_from_the_credits_and_a_month_from_the_default_view() {
        let credits = r#"{"config":{"creditUsagePercent":12.5,"subscriptionTier":"SuperGrok"}}"#;
        let bare = r#"{"config":{"currentPeriod":{}}}"#;
        let budget = r#"{"config":{"monthlyLimit":{"val":200},"used":{"val":"50"}}}"#;
        let stand = stand_in(
            "grok",
            &[
                ("200", credits),
                ("200", bare),
                ("200", budget),
                ("401", ""),
            ],
        );
        let ask = Ask {
            directory: &stand.root,
            curl: &stand.curl(),
            env: &|_| None,
            refusals: 0,
        };
        assert_eq!(read(&ask, 100).status, Status::Unavailable);
        let auth = |key: &str| {
            let entry = serde_json::json!({ key: {"key": "stand-in", "user_id": "u-1"} });
            fs::write(stand.root.join("auth.json"), entry.to_string()).expect("write");
        };
        auth("cursor::session");
        assert_eq!(read(&ask, 100).status, Status::Unavailable);
        assert_eq!(stand.asked(), "");
        auth("https://auth.x.ai::client");
        let reading = read(&ask, 100);
        assert_eq!(
            reading.weekly.map(|l| format!("{:.1}", l.used_percent)),
            Some("12.5".to_owned())
        );
        assert_eq!(reading.plan.as_deref(), Some("SuperGrok"));
        assert!(stand.asked().contains("x-userid: u-1"));
        let reading = read(&ask, 100);
        assert_eq!(
            reading.monthly.map(|l| format!("{:.0}", l.used_percent)),
            Some("25".to_owned())
        );
        let refused = read(&ask, 100);
        assert_eq!(
            refused.error.as_deref(),
            Some("Grok usage request unauthorized (HTTP 401)")
        );
    }
}
