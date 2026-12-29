//! The usage of an `OpenCode` Go subscription, asked with its API key, else with the cookie of the console.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit 9e2ada721b08,
//! `src/main/rate-limits/providers/opencode-go/`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::path::Path;

use serde_json::Value;

use super::{Extra, Failure, Reading, Status, moment, number, percent, send};
use crate::limits::Limit;

const USAGE: &str = "https://opencode.ai/zen/go/v1/usage";
const CONSOLE: &str = "https://opencode.ai";
const REJECTED: &str = "Usage fetch failed (401) — paste the full Cookie header including __Host-console_session (auth alone is not enough)";

pub struct Ask<'a> {
    pub curl: &'a [&'a str],
    /// The key of the settings.
    pub key: &'a str,
    /// The `Cookie` header of the console.
    pub cookie: &'a str,
    /// The workspace to ask about, in place of the ones of the account.
    pub workspace: &'a str,
    /// `XDG_DATA_HOME`, else `~/.local/share`.
    pub data: &'a Path,
    pub env: &'a dyn Fn(&str) -> Option<String>,
}

impl Ask<'_> {
    /// The key of the settings, else the one that `OpenCode` was given, else the variable.
    fn found_key(&self) -> Option<String> {
        let trimmed = |text: &str| Some(text.trim().to_owned()).filter(|t| !t.is_empty());
        let of_opencode = |text: String| {
            let auth: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
            let entry = &auth["opencode-go"];
            trimmed(entry["key"].as_str().filter(|_| entry["type"] == "api")?)
        };
        trimmed(self.key)
            .or_else(|| {
                (self.env)("OPENCODE_AUTH_CONTENT")
                    .or_else(|| std::fs::read_to_string(self.data.join("opencode/auth.json")).ok())
                    .and_then(of_opencode)
            })
            .or_else(|| (self.env)("OPENCODE_API_KEY").and_then(|key| trimmed(&key)))
    }

    /// Whether there is anything to ask with.
    #[must_use]
    pub fn signed_in(&self) -> bool {
        !self.cookie.trim().is_empty() || self.found_key().is_some()
    }
}

#[must_use]
pub fn read(ask: &Ask, now: u64) -> Reading {
    let cookie = cookie(ask.cookie);
    let Some(key) = ask.found_key() else {
        return if cookie.is_empty() {
            Reading::failed(
                Status::Unavailable,
                Failure::MissingCredentials,
                "No OpenCode Go API key or session cookie configured",
                now,
            )
        } else {
            console(ask, &cookie, now)
        };
    };
    let with_key = keyed(ask, &key, now);
    // The cookie is another way to the same figures.
    if with_key.status != Status::Ok && !cookie.is_empty() {
        let other = console(ask, &cookie, now);
        if other.status == Status::Ok {
            return other;
        }
    }
    with_key
}

fn window(meter: &Value, minutes: u64) -> Option<Limit> {
    let of_micro_cents = || {
        let limit = number(&meter["limitMicroCents"]).filter(|l| *l > 0.0)?;
        Some(number(&meter["usedMicroCents"])? / limit * 100.0)
    };
    let used = meter["percent"].as_f64().or_else(of_micro_cents)?;
    Some(Limit {
        minutes,
        used_percent: percent(used),
        resets: meter["resetsAt"]
            .as_str()
            .and_then(|_| moment(&meter["resetsAt"])),
    })
}

/// The windows of five hours, a week and a month; the first two must be there.
fn windows(meters: &Value, five_hours: &str, week: &str, month: &str, now: u64) -> Option<Reading> {
    Some(Reading {
        session: Some(window(&meters[five_hours], 300)?),
        weekly: Some(window(&meters[week], 10_080)?),
        monthly: window(&meters[month], 43_200),
        updated: now,
        ..Reading::default()
    })
}

fn keyed(ask: &Ask, key: &str, now: u64) -> Reading {
    let failed = |failure, error: String| Reading::failed(Status::Error, failure, error, now);
    let bearer = format!("Bearer {key}");
    let headers = [
        ("Authorization", bearer.as_str()),
        ("Accept", "application/json"),
    ];
    let Some((code, _, body)) = send(ask.curl, USAGE, &headers, None) else {
        return failed(
            Failure::Network,
            "OpenCode Go usage request failed (network error)".to_owned(),
        );
    };
    let value: Value = serde_json::from_str(&body).unwrap_or_default();
    let kind = value["error"]["type"].as_str();
    if (200..300).contains(&code) {
        if let Some(reading) = windows(&value["usage"], "rolling", "weekly", "monthly", now) {
            return reading;
        }
        // A page in place of the figures is a key that is not taken.
        if !body.trim_start().starts_with('<') {
            return failed(
                Failure::Parse,
                "Could not parse OpenCode Go usage response".to_owned(),
            );
        }
    } else if kind == Some("EntitlementError") {
        return failed(
            Failure::UsageUnavailable,
            "This OpenCode account has no OpenCode Go subscription. Subscribe at opencode.ai to see Go usage.".to_owned(),
        );
    } else if kind != Some("AuthError") && code != 401 {
        return failed(
            Failure::Server,
            format!("OpenCode Go usage request failed ({code})"),
        );
    }
    failed(
        Failure::StaleToken,
        "The OpenCode Go API key was rejected. Run /connect in OpenCode, or replace the key in Settings.".to_owned(),
    )
}

/// What was pasted as a header of cookies: a lone value is given the name that it has.
fn cookie(pasted: &str) -> String {
    let text = pasted.trim();
    let named = ["auth=", "__Host-auth=", "__Host-console_session="]
        .iter()
        .any(|name| text.to_lowercase().starts_with(&name.to_lowercase()));
    let plain = |b: u8| b.is_ascii_alphanumeric() || b".-_".contains(&b);
    if text.is_empty() || text.contains(';') || named {
        text.to_owned()
    } else if text.starts_with("Fe26.2**") {
        format!("auth={text}")
    } else if text.bytes().all(plain) {
        format!("__Host-console_session={text}")
    } else {
        text.to_owned()
    }
}

fn console(ask: &Ask, pasted: &str, now: u64) -> Reading {
    let failed =
        |error: String| Reading::failed(Status::Error, Failure::UsageUnavailable, error, now);
    // Only the cookies of the sign-in are sent.
    let cookie = pasted
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .filter(|(name, value)| {
            ["auth", "__Host-auth", "__Host-console_session"].contains(&name.trim())
                && !value.trim().is_empty()
        })
        .map(|(name, value)| format!("{}={}", name.trim(), value.trim()))
        .collect::<Vec<_>>()
        .join("; ");
    if cookie.is_empty() {
        return failed(
            "No auth cookie found — paste the full Cookie header from opencode.ai DevTools"
                .to_owned(),
        );
    }
    let asked = |path: &str, referer: &str, workspace: Option<&str>| {
        let referer = format!("{CONSOLE}{referer}");
        let mut headers = vec![
            ("Accept", "application/json"),
            ("Origin", CONSOLE),
            ("Referer", referer.as_str()),
            ("Cookie", cookie.as_str()),
        ];
        headers.extend(workspace.map(|id| ("x-org-id", id)));
        send(ask.curl, &format!("{CONSOLE}{path}"), &headers, None)
    };
    let workspace_id = |id: &str| {
        ["org_", "wrk_", "wk_"].iter().any(|prefix| {
            id.strip_prefix(prefix).is_some_and(|rest| {
                !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric())
            })
        })
    };
    let chosen = ask.workspace.trim();
    let ids: Vec<String> = if chosen.is_empty() {
        let Some((code, _, body)) = asked("/console/api/orgs", "/console", None) else {
            return failed("Workspaces fetch failed".to_owned());
        };
        match code {
            200..300 => {}
            401 => return failed(REJECTED.to_owned()),
            _ => return failed(format!("Workspaces fetch failed ({code})")),
        }
        let value: Value = serde_json::from_str(&body).unwrap_or_default();
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|w| w["id"].as_str())
            .filter(|id| workspace_id(id))
            .map(str::to_owned)
            .collect()
    } else if workspace_id(chosen) {
        vec![chosen.to_owned()]
    } else {
        return failed(
            "Invalid workspace ID format: must match ^(org|wrk|wk)_[A-Za-z0-9]+$".to_owned(),
        );
    };
    if ids.is_empty() {
        return failed("No workspace found for this cookie — add an OpenCode Go API key (or run /connect in OpenCode), or set a Workspace ID override".to_owned());
    }
    let mut failure = None;
    for id in &ids {
        let referer = format!("/console/{id}/go");
        let Some((code, _, body)) = asked("/console/api/go/status", &referer, Some(id)) else {
            failure = Some(failed("Usage fetch failed".to_owned()));
            continue;
        };
        if !(200..300).contains(&code) {
            failure = Some(failed(if code == 401 {
                REJECTED.to_owned()
            } else {
                format!("Usage fetch failed ({code})")
            }));
            continue;
        }
        let value: Value = serde_json::from_str(&body).unwrap_or_default();
        let meters = &value["access"]["meters"];
        let billing = format!("/console/{id}/billing");
        let balance = asked("/console/api/billing/status", &billing, Some(id))
            .filter(|(code, ..)| (200..300).contains(code))
            .and_then(|(_, _, body)| balance(&body));
        let money = balance.map(|balance| Extra {
            currency: Some("USD".to_owned()),
            enabled: true,
            balance: Some(balance),
            ..Extra::default()
        });
        if let Some(mut reading) = windows(meters, "fiveHour", "week", "month", now) {
            reading.extra = money;
            return reading;
        }
        // A workspace without Go may still have money.
        failure = Some(failed("Could not parse usage data".to_owned()));
    }
    failure.unwrap_or_default()
}

/// The money that a pay-as-you-go workspace has, in dollars.
fn balance(body: &str) -> Option<f64> {
    let value: Value = serde_json::from_str(body).ok()?;
    if value["billingMode"] != "prepaid" || value["mode"] != "pay-as-you-go" {
        return None;
    }
    let micro: f64 = value["balanceMicroCents"].as_str()?.parse().ok()?;
    Some(micro / 100_000_000.0)
}

#[cfg(test)]
mod tests {
    use super::super::tests::stand_in;
    use super::*;

    #[test]
    fn the_key_of_opencode_is_used_and_the_cookie_is_the_other_way() {
        let usage = r#"{"usage":{"rolling":{"percent":10},"weekly":{"percent":20,"resetsAt":"2027-01-01T00:00:00Z"}}}"#;
        let meters = r#"{"access":{"meters":{"fiveHour":{"usedMicroCents":"1","limitMicroCents":"4"},"week":{"usedMicroCents":1,"limitMicroCents":2}}}}"#;
        let service = stand_in(
            "opencode-go",
            &[
                ("200", usage),
                ("401", "{}"),
                ("200", r#"[{"id":"wrk_1"}]"#),
                ("200", meters),
                (
                    "200",
                    r#"{"billingMode":"prepaid","mode":"pay-as-you-go","balanceMicroCents":"250000000"}"#,
                ),
            ],
        );
        std::fs::create_dir_all(service.root.join("opencode")).expect("directory");
        std::fs::write(
            service.root.join("opencode/auth.json"),
            r#"{"opencode-go":{"type":"api","key":"from-opencode"}}"#,
        )
        .expect("write");
        let curl = service.curl();
        let env = |_: &str| None;
        let mut ask = Ask {
            curl: &curl,
            key: "",
            cookie: "",
            workspace: "",
            data: &service.root,
            env: &env,
        };
        let reading = read(&ask, 1);
        assert_eq!(
            reading.weekly.map(|w| w.used_percent.to_string()),
            Some("20".to_owned())
        );
        assert!(service.asked().contains("Bearer from-opencode"));
        ask.cookie = "abc.def";
        let other = read(&ask, 1);
        assert_eq!(
            other.session.map(|s| s.used_percent.to_string()),
            Some("25".to_owned())
        );
        assert_eq!(
            other.extra.and_then(|e| e.balance).map(|b| b.to_string()),
            Some("2.5".to_owned())
        );
        assert!(
            service
                .asked()
                .contains("Cookie: __Host-console_session=abc.def")
        );
    }
}
