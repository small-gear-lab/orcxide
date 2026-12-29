//! The monthly budget of Mistral Vibe, asked with the key or the sign-in that Vibe itself uses.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit 9e2ada721b08,
//! `src/main/rate-limits/providers/mistral-vibe/`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::path::Path;

use serde_json::Value;

use super::{Failure, Reading, Status, moment, number, percent, rate_limit_wait, run, send};
use crate::limits::Limit;

const BUDGET: &str = "https://api.mistral.ai/v1/billing/budget";
const MONTH: u64 = 43_200;
const RUN_VIBE: &str = "Mistral Vibe session expired — run vibe, then retry usage.";
const NO_BUDGET: &str = "No Mistral Vibe budget on this account";

pub struct Ask<'a> {
    pub curl: &'a [&'a str],
    /// `VIBE_HOME`, else `~/.vibe`.
    pub home: &'a Path,
    pub secret_tool: &'a [&'a str],
    pub env: &'a dyn Fn(&str) -> Option<String>,
    pub refusals: u32,
}

enum Credential {
    Key(String),
    Session {
        token: String,
        organization: String,
        workspace: String,
    },
    Lapsed,
}

#[must_use]
pub fn read(ask: &Ask, now: u64) -> Reading {
    let failed = |failure, error: &str| Reading::failed(Status::Error, failure, error, now);
    let unavailable =
        |failure, error: &str| Reading::failed(Status::Unavailable, failure, error, now);
    let credential = match credential(ask, now) {
        Ok(Some(credential)) => credential,
        Ok(None) => {
            return unavailable(Failure::MissingCredentials, "Not signed in to Mistral Vibe");
        }
        Err(()) => {
            return unavailable(
                Failure::UsageUnavailable,
                "Unable to read the Mistral Vibe keyring",
            );
        }
    };
    let by_session = matches!(credential, Credential::Session { .. });
    let mut headers = vec![("Accept", "application/json".to_owned())];
    match credential {
        Credential::Key(key) => headers.push(("Authorization", format!("Bearer {key}"))),
        Credential::Session {
            token,
            organization,
            workspace,
        } => {
            headers.push(("Authorization", format!("Bearer {token}")));
            headers.push(("x-external-organization-id", organization));
            headers.push(("x-external-workspace-id", workspace));
        }
        Credential::Lapsed => return failed(Failure::StaleToken, RUN_VIBE),
    }
    let headers: Vec<(&str, &str)> = headers.iter().map(|(n, v)| (*n, v.as_str())).collect();
    let Some((code, wait, body)) = send(ask.curl, BUDGET, &headers, None) else {
        return failed(Failure::Network, "Mistral Vibe usage request failed");
    };
    let said = format!("Mistral Vibe usage request failed (HTTP {code})");
    match code {
        200..300 => budget(&body, now),
        401 if by_session => failed(Failure::StaleToken, RUN_VIBE),
        401 => failed(
            Failure::StaleToken,
            "Mistral API key was rejected (HTTP 401)",
        ),
        403 => failed(
            Failure::MissingScope,
            "Mistral Vibe usage needs permission to view organization usage",
        ),
        404 => unavailable(Failure::UsageUnavailable, NO_BUDGET),
        429 => {
            let mut reading = failed(
                Failure::RateLimited,
                "Mistral Vibe usage request was rate limited",
            );
            reading.retry_at = Some(now + rate_limit_wait(&wait, ask.refusals));
            reading
        }
        500.. => failed(Failure::Server, &said),
        _ => failed(Failure::UsageUnavailable, &said),
    }
}

fn budget(body: &str, now: u64) -> Reading {
    let invalid = || {
        Reading::failed(
            Status::Error,
            Failure::Parse,
            "Mistral Vibe usage response was invalid",
            now,
        )
    };
    let none = || {
        Reading::failed(
            Status::Unavailable,
            Failure::UsageUnavailable,
            NO_BUDGET,
            now,
        )
    };
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return invalid();
    };
    let budget = &value["vibe_budget"];
    if value.is_object() && budget.is_null() {
        return none();
    }
    let (Some(used), Some(initial)) = (
        budget["usage_percentage"].as_f64(),
        budget["initial_budget"].as_f64(),
    ) else {
        return invalid();
    };
    if initial <= 0.0 {
        return none();
    }
    Reading {
        monthly: Some(Limit {
            minutes: MONTH,
            used_percent: percent(used),
            resets: moment(&budget["reset_at"]),
        }),
        updated: now,
        ..Reading::default()
    }
}

/// What Vibe would sign in with: the variable, then its `.env`, then the keyring; the browser sign-in last.
fn credential(ask: &Ask, now: u64) -> Result<Option<Credential>, ()> {
    let trimmed = |value: String| Some(value.trim().to_owned()).filter(|v| !v.is_empty());
    if let Some(key) = (ask.env)("MISTRAL_API_KEY").and_then(trimmed) {
        return Ok(Some(Credential::Key(key)));
    }
    let dotenv = std::fs::read_to_string(ask.home.join(".env")).unwrap_or_default();
    let written = dotenv.lines().find_map(|line| {
        let line = line.trim();
        let line = line.strip_prefix("export ").unwrap_or(line);
        let (name, value) = line.split_once('=')?;
        let value = value.trim().trim_matches(['"', '\'']);
        (name.trim() == "MISTRAL_API_KEY" && !value.is_empty()).then(|| value.to_owned())
    });
    if let Some(key) = written {
        return Ok(Some(Credential::Key(key)));
    }
    // Without the folder of Vibe the keyring is left alone.
    if !ask.home.is_dir() {
        return Ok(None);
    }
    for service in ["ai.mistral.vibe", "vibe"] {
        if let Some(key) = kept(ask, service, "MISTRAL_API_KEY")? {
            let key = key.trim();
            if (20..=200).contains(&key.len())
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Ok(Some(Credential::Key(key.to_owned())));
            }
        }
    }
    let Some(tokens) = kept(ask, "ai.mistral.vibe.oidc", "cli-oidc:v1:tokens")? else {
        return Ok(None);
    };
    let value: Value = serde_json::from_str(&tokens).unwrap_or_default();
    let text = |value: &Value| value.as_str().map(str::to_owned).and_then(trimmed);
    let Some(token) = text(&value["id_token"]) else {
        return Ok(None);
    };
    let tenant = &value["tenant"];
    let (Some(organization), Some(workspace)) = (
        text(&tenant["organization_id"]),
        text(&tenant["workspace_id"]),
    ) else {
        return Ok(Some(Credential::Lapsed));
    };
    let lapsed = number(&value["id_token_expires_at"])
        .is_some_and(|at| at - f64::from(u32::try_from(now).unwrap_or(u32::MAX)) <= 30.0);
    Ok(Some(if lapsed {
        Credential::Lapsed
    } else {
        Credential::Session {
            token,
            organization,
            workspace,
        }
    }))
}

/// The value that the keyring keeps; `search` never asks to unlock it. A machine without `secret-tool` has none.
fn kept(ask: &Ask, service: &str, user: &str) -> Result<Option<String>, ()> {
    let args = ["search", "service", service, "username", user];
    let Some(ran) = run(ask.secret_tool, &args, &[], "", 5) else {
        return Ok(None);
    };
    if ran.code != Some(0) {
        return Err(());
    }
    let secret = ran
        .stdout
        .lines()
        .find_map(|line| line.strip_prefix("secret = "))
        .filter(|secret| !secret.is_empty());
    // An item that is listed without its secret is in a locked keyring.
    if secret.is_none() && ran.stdout.lines().any(|line| line.starts_with('[')) {
        return Err(());
    }
    Ok(secret.map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::super::tests::stand_in;
    use super::*;

    #[test]
    fn the_budget_is_asked_with_the_key_of_vibe() {
        let body = r#"{"vibe_budget":{"usage_percentage":41.5,"initial_budget":100,"reset_at":"2027-01-01T00:00:00Z"}}"#;
        let service = stand_in(
            "mistral",
            &[("200", body), ("200", r#"{"vibe_budget":null}"#)],
        );
        std::fs::write(
            service.root.join(".env"),
            "export MISTRAL_API_KEY='from-dotenv'\n",
        )
        .expect("write");
        let curl = service.curl();
        let env = |_: &str| None;
        let ask = Ask {
            curl: &curl,
            home: &service.root,
            secret_tool: &["false"],
            env: &env,
            refusals: 0,
        };
        let reading = read(&ask, 100);
        assert_eq!(
            reading
                .monthly
                .map(|m| (m.minutes, m.used_percent.to_string())),
            Some((MONTH, "41.5".to_owned()))
        );
        assert!(service.asked().contains("Bearer from-dotenv"));
        assert_eq!(read(&ask, 100).status, Status::Unavailable);
    }

    #[test]
    fn the_browser_sign_in_of_the_keyring_is_used_last() {
        let body = r#"{"vibe_budget":{"usage_percentage":1,"initial_budget":1}}"#;
        let service = stand_in("mistral-oidc", &[("200", body)]);
        let tool = service.root.join("secret-tool.sh");
        std::fs::write(
            &tool,
            "if [ \"$3\" = ai.mistral.vibe.oidc ]; then echo '[/1]'; echo 'secret = {\"id_token\":\"tok\",\"tenant\":{\"organization_id\":\"o\",\"workspace_id\":\"w\"}}'; fi\n",
        )
        .expect("write");
        let tool = tool.display().to_string();
        let curl = service.curl();
        let env = |_: &str| None;
        let ask = Ask {
            curl: &curl,
            home: &service.root,
            secret_tool: &["sh", &tool],
            env: &env,
            refusals: 0,
        };
        assert!(read(&ask, 100).monthly.is_some());
        let asked = service.asked();
        assert!(asked.contains("Bearer tok") && asked.contains("x-external-workspace-id: w"));
        // Without the folder of Vibe nothing is looked for.
        let gone = service.root.join("gone");
        let ask = Ask { home: &gone, ..ask };
        assert_eq!(read(&ask, 100).failure, Some(Failure::MissingCredentials));
    }
}
