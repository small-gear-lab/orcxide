//! What Codex's own service is asked over HTTP: the usage when the app server cannot tell it, and the resets of a
//! limit that an account holds.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit ac959917b), in
//! `src/main/rate-limits/providers/codex/`: `codex-backend-auth.ts`, `codex-backend-usage-client.ts`,
//! `codex-reset-credit-client.ts`, and `src/main/codex-accounts/credentials/codex-account-identity.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;
use std::path::Path;

use serde_json::{Value, json};

use super::codex::{ResetOutcome, classify, credits, monthly_cap};
use super::{Failure, Reading, Status, curl, moment, quoted, rate_limit_wait};

const USAGE: &str = "https://chatgpt.com/backend-api/wham/usage";
const RESETS: &str = "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits";
const CONSUME: &str = "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits/consume";

/// The token of a `ChatGPT` login in `auth.json`, and its account. None for a login with a key, or without a token.
fn tokens(directory: &Path) -> Option<(String, Option<String>)> {
    let text = std::fs::read_to_string(directory.join("auth.json")).ok()?;
    let auth: Value = serde_json::from_str(&text).ok()?;
    let subscription = match &auth["auth_mode"] {
        Value::Null => [
            "personal_access_token",
            "bedrock_api_key",
            "bedrock_access_keys",
            "OPENAI_API_KEY",
        ]
        .iter()
        .all(|key| auth[key].is_null()),
        mode => matches!(mode.as_str(), Some("chatgpt" | "chatgptAuthTokens")),
    };
    let text = |value: &Value| value.as_str().filter(|t| !t.is_empty()).map(str::to_owned);
    let token = text(&auth["tokens"]["access_token"])?;
    subscription.then(|| (token, text(&auth["tokens"]["account_id"])))
}

/// Ask `url`, sending `body` if there is one: the status, what `Retry-After` says, and the answer.
fn ask(
    with: &[&str],
    directory: &Path,
    url: &str,
    body: Option<&str>,
) -> Option<(u16, String, String)> {
    let (token, account) = tokens(directory)?;
    let mut headers = vec![
        format!("Authorization: Bearer {token}"),
        "User-Agent: orcxide".to_owned(),
        "OpenAI-Beta: codex-1".to_owned(),
        "originator: orcxide".to_owned(),
    ];
    headers.extend(account.map(|id| format!("ChatGPT-Account-Id: {id}")));
    let mut config = format!("url = \"{url}\"\n");
    if let Some(body) = body {
        headers.push("Content-Type: application/json".to_owned());
        let _ = writeln!(config, "max-time = 30\ndata = \"{}\"", quoted(body)?);
    }
    for header in headers {
        let _ = writeln!(config, "header = \"{}\"", quoted(&header)?);
    }
    curl(with, &config)
}

/// The resets that the service tells of: how many can be spent, and when the first of them lapses.
pub(super) fn resets(told: &Value) -> Option<(u64, Option<u64>)> {
    let listed = told["credits"].as_array();
    let available = |credit: &&Value| {
        credit["status"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case("available"))
    };
    let count = told["available_count"]
        .as_u64()
        .or_else(|| told["availableCount"].as_u64())
        .or_else(|| listed.map(|all| all.iter().filter(available).count() as u64))?;
    let first = listed.and_then(|all| {
        all.iter()
            .filter(available)
            .filter_map(|c| {
                let at = if c["expires_at"].is_null() {
                    &c["expiresAt"]
                } else {
                    &c["expires_at"]
                };
                moment(at)
            })
            .min()
    });
    Some((count, moment(&told["nextExpiresAt"]).or(first)))
}

fn window(told: &Value) -> Value {
    let minutes = told["limit_window_seconds"]
        .as_u64()
        .filter(|s| *s > 0)
        .map(|seconds| seconds.div_ceil(60));
    json!({"usedPercent": told["used_percent"], "windowDurationMins": minutes, "resetsAt": told["reset_at"]})
}

/// The usage as the service tells it. None when it says nothing that can be used.
pub(super) fn usage(with: &[&str], directory: &Path, now: u64) -> Option<Reading> {
    let (code, wait, body) = ask(with, directory, USAGE, None)?;
    let failed = |failure, error: String| Reading::failed(Status::Error, failure, error, now);
    match code {
        200..300 => {}
        429 => {
            let mut reading = failed(
                Failure::RateLimited,
                "Codex usage is temporarily rate limited.".to_owned(),
            );
            reading.retry_at = Some(now + rate_limit_wait(&wait, 0));
            return Some(reading);
        }
        401 => {
            return Some(failed(
                Failure::StaleToken,
                format!("GET {USAGE} failed: 401 Unauthorized"),
            ));
        }
        _ => return None,
    }
    let told: Value = serde_json::from_str(&body).ok()?;
    let plan = told["plan_type"].as_str()?.to_owned();
    let limits = &told["rate_limit"];
    let (session, weekly) = classify(&json!({
        "primary": window(&limits["primary_window"]),
        "secondary": window(&limits["secondary_window"]),
    }));
    let cap = &told["spend_control"]["individual_limit"];
    let monthly = (session.is_none() && weekly.is_none())
        .then(|| monthly_cap(&cap["remaining_percent"], &cap["reset_at"]))
        .flatten();
    let spent = &told["credits"];
    let resets = resets(&told["rate_limit_reset_credits"]);
    Some(Reading {
        status: Status::Ok,
        session,
        weekly,
        monthly,
        extra: credits(&json!({
            "hasCredits": spent["has_credits"],
            "unlimited": spent["unlimited"],
            "balance": spent["balance"],
        })),
        plan: Some(plan),
        reset_credits: resets.map(|r| r.0),
        reset_expires: resets.and_then(|r| r.1),
        updated: now,
        ..Reading::default()
    })
}

/// What the app server left out is asked of the service: the windows of a seat that only caps what is spent, and
/// when the resets lapse.
pub(super) fn supplement(
    mut reading: Reading,
    with: &[&str],
    directory: &Path,
    now: u64,
) -> Reading {
    if reading.status != Status::Ok {
        return reading;
    }
    if reading.session.is_none()
        && reading.monthly.is_none()
        && let Some(more) = usage(with, directory, now).filter(|m| m.status == Status::Ok)
    {
        reading.reset_credits = more.reset_credits.or(reading.reset_credits);
        reading.reset_expires = more.reset_expires.or(reading.reset_expires);
        reading.plan = more.plan.or(reading.plan);
        if more.session.is_some() {
            reading.session = more.session;
            reading.weekly = more.weekly.or(reading.weekly);
        } else if reading.weekly.is_none() {
            reading.monthly = more.monthly;
        }
    }
    let complete = reading
        .reset_credits
        .is_some_and(|count| count == 0 || reading.reset_expires.is_some());
    if !complete
        && let Some((200..300, _, body)) = ask(with, directory, RESETS, None)
        && let Some((count, expires)) = serde_json::from_str(&body).ok().as_ref().and_then(resets)
    {
        reading.reset_credits = Some(count);
        reading.reset_expires = expires;
    }
    reading
}

/// Spend a reset over HTTP. `key` names the attempt, so that asking again does not spend a second one.
pub(super) fn consume(with: &[&str], directory: &Path, key: &str) -> Result<ResetOutcome, String> {
    let body = json!({ "redeem_request_id": key }).to_string();
    if tokens(directory).is_none() {
        return Err("Codex not signed in".to_owned());
    }
    let (code, _, said) = ask(with, directory, CONSUME, Some(&body))
        .ok_or_else(|| "Codex reset failed".to_owned())?;
    if !(200..300).contains(&code) {
        return Err(format!("Codex reset failed: HTTP {code}"));
    }
    let told: Value = serde_json::from_str(&said).unwrap_or_default();
    match told["code"].as_str() {
        Some("reset") => Ok(ResetOutcome::Reset),
        Some("nothing_to_reset") => Ok(ResetOutcome::NothingToReset),
        Some("no_credit") => Ok(ResetOutcome::NoCredit),
        Some("already_redeemed") => Ok(ResetOutcome::AlreadyRedeemed),
        other => Err(format!(
            "Unknown Codex reset outcome: {}",
            other.unwrap_or("missing")
        )),
    }
}
