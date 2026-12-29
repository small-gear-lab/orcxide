//! The quota of Gemini, asked with the Google sign-in of Gemini CLI or of `OpenCode`, once the settings allow it.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit 9e2ada721b08,
//! `src/main/rate-limits/providers/gemini/`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{Failure, Reading, Status, moment, percent, send};
use crate::limits::Limit;

const TOKEN: &str = "https://oauth2.googleapis.com/token";
const PROJECT: &str = "https://cloudcode-pa.googleapis.com/v1internal:loadCodeAssist";
const QUOTA: &str = "https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuota";

/// Models that have a short name; a shorter list of one quota is told by these.
const NAMES: [(&str, &str); 15] = [
    ("gemini-3.1-pro", "3.1 Pro"),
    ("gemini-3.1-flash", "3.1 Flash"),
    ("gemini-3.1-flash-lite", "3.1 Flash Lite"),
    ("gemini-3.0-pro", "3.0 Pro"),
    ("gemini-3.0-flash", "3.0 Flash"),
    ("gemini-2.5-pro", "Pro"),
    ("gemini-2.5-flash", "Flash"),
    ("gemini-2.5-flash-lite", "Flash Lite"),
    ("gemini-2.0-pro", "2.0 Pro"),
    ("gemini-2.0-flash", "2.0 Flash"),
    ("gemini-2.0-flash-lite", "2.0 Flash Lite"),
    ("gemini-1.5-pro", "1.5 Pro"),
    ("gemini-1.5-flash", "1.5 Flash"),
    ("gemini-exp", "Exp"),
    ("gemini-experimental", "Exp"),
];

pub struct Ask<'a> {
    pub curl: &'a [&'a str],
    pub home: &'a Path,
    /// `XDG_DATA_HOME`, else `~/.local/share`.
    pub data: &'a Path,
    /// The `gemini` of the `PATH`, whose own client signs in again.
    pub gemini: Option<&'a Path>,
    /// Whether the settings allow the sign-in to be used.
    pub allowed: bool,
}

#[must_use]
pub fn read(ask: &Ask, now: u64) -> Reading {
    if !ask.allowed {
        return Reading::failed(
            Status::Unavailable,
            Failure::UsageUnavailable,
            "Gemini CLI OAuth is disabled in settings",
            now,
        );
    }
    let failed =
        |error: &str| Reading::failed(Status::Error, Failure::UsageUnavailable, error, now);
    let opencode = std::fs::read_to_string(ask.data.join("opencode/auth.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .map(|mut auth| auth["google"].take())
        .filter(|google| google["type"] == "oauth");
    let path = ask.home.join(".gemini/oauth_creds.json");
    let own = std::fs::read_to_string(&path).ok();
    let mut own_values = own
        .as_deref()
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .unwrap_or_default();
    // What is signed in with, when it lapses, what renews it, and the project that goes with it.
    let (mut access, expires, refresh, fallback) = if let Some(google) = &opencode {
        let refresh = google["refresh"].as_str().unwrap_or_default();
        let mut parts = refresh.split('|');
        let token = parts.next().unwrap_or_default().to_owned();
        let project = parts.find(|p| !p.is_empty()).unwrap_or_default().to_owned();
        (
            google["access"].as_str().unwrap_or_default().to_owned(),
            moment(&google["expires"]),
            token,
            project,
        )
    } else {
        let (Some(access), Some(refresh)) = (
            own_values["access_token"].as_str(),
            own_values["refresh_token"].as_str(),
        ) else {
            return Reading::failed(
                Status::Unavailable,
                Failure::MissingCredentials,
                "Gemini CLI credentials not found",
                now,
            );
        };
        (
            access.to_owned(),
            moment(&own_values["expiry_date"]),
            refresh.to_owned(),
            String::new(),
        )
    };
    let renew = || renewed(ask, &refresh);
    let mut renewals = 0;
    if access.is_empty() || expires.is_none_or(|at| at < now) {
        let Some((token, lasts)) = renew() else {
            return failed("Token refresh failed");
        };
        renewals += 1;
        if opencode.is_none() {
            keep(&path, own.as_deref(), &mut own_values, &token, now + lasts);
        }
        access = token;
    }
    loop {
        let project = project(ask, &access).unwrap_or_else(|| fallback.clone());
        if project.is_empty() {
            return failed("Gemini project ID not found");
        }
        let body = json!({ "project": project }).to_string();
        let Some((code, _, answer)) = posted(ask, QUOTA, &access, &body) else {
            return Reading::failed(Status::Error, Failure::Network, "Quota fetch failed", now);
        };
        if code == 401
            && renewals == 0
            && let Some((token, lasts)) = renew()
        {
            renewals += 1;
            if opencode.is_none() {
                keep(&path, own.as_deref(), &mut own_values, &token, now + lasts);
            }
            access = token;
            continue;
        }
        if !(200..300).contains(&code) {
            return failed(&format!("Quota fetch failed ({code})"));
        }
        let Ok(value) = serde_json::from_str::<Value>(&answer) else {
            return Reading::failed(Status::Error, Failure::Parse, "Quota fetch failed", now);
        };
        return quota(&value, now);
    }
}

fn posted(ask: &Ask, url: &str, access: &str, body: &str) -> Option<(u16, String, String)> {
    let bearer = format!("Bearer {access}");
    let headers = [
        ("Content-Type", "application/json"),
        ("Authorization", bearer.as_str()),
    ];
    send(ask.curl, url, &headers, Some(body))
}

fn project(ask: &Ask, access: &str) -> Option<String> {
    let body = json!({"metadata": {"ideType": "GEMINI_CLI", "pluginType": "GEMINI"}}).to_string();
    let (code, _, answer) = posted(ask, PROJECT, access, &body)?;
    let value: Value = serde_json::from_str(&answer).ok()?;
    let project = value["cloudaicompanionProject"].as_str()?;
    ((200..300).contains(&code) && !project.is_empty()).then(|| project.to_owned())
}

/// A new token from the refresh token, with the client that the installed Gemini CLI has, and how long it lasts.
fn renewed(ask: &Ask, refresh: &str) -> Option<(String, u64)> {
    let (id, secret) = client(ask.gemini?)?;
    let encoded = |value: &str| {
        value
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                    char::from(b).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect::<String>()
    };
    let body = format!(
        "client_id={}&client_secret={}&refresh_token={}&grant_type=refresh_token",
        encoded(&id),
        encoded(&secret),
        encoded(refresh)
    );
    let headers = [("Content-Type", "application/x-www-form-urlencoded")];
    let (code, _, answer) = send(ask.curl, TOKEN, &headers, Some(&body))?;
    let value: Value = serde_json::from_str(&answer).ok()?;
    let token = value["access_token"].as_str()?.to_owned();
    (200..300)
        .contains(&code)
        .then(|| (token, value["expires_in"].as_u64().unwrap_or(0)))
}

/// Keep the new token where Gemini CLI reads it, unless the file changed since it was read.
fn keep(path: &Path, read: Option<&str>, values: &mut Value, access: &str, expires: u64) {
    values["access_token"] = access.into();
    values["expiry_date"] = (expires * 1000).into();
    let Ok(text) = serde_json::to_string_pretty(values) else {
        return;
    };
    let new = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)
        .and_then(|mut file| file.write_all(text.as_bytes()));
    if written.is_err()
        || std::fs::read_to_string(path).ok().as_deref() != read
        || std::fs::rename(&new, path).is_err()
    {
        let _ = std::fs::remove_file(&new);
    }
}

/// `OAUTH_CLIENT_ID` and `OAUTH_CLIENT_SECRET` as a script of Gemini CLI writes them.
fn constants(file: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(file).ok()?;
    let value = |name: &str| {
        text.match_indices(name).find_map(|(at, _)| {
            let rest = text[at + name.len()..].trim_start().strip_prefix('=')?;
            let rest = rest.trim_start();
            let quote = rest.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
            let value = rest[1..].split(quote).next()?;
            (!value.is_empty()).then(|| value.to_owned())
        })
    };
    Some((value("OAUTH_CLIENT_ID")?, value("OAUTH_CLIENT_SECRET")?))
}

/// The client of the installed Gemini CLI: in its core package, else in its bundle.
fn client(gemini: &Path) -> Option<(String, String)> {
    let real = gemini.canonicalize().ok()?;
    let core = "node_modules/@google/gemini-cli-core/dist/src/code_assist/oauth2.js";
    let base: PathBuf = real.parent()?.parent()?.to_owned();
    let known = [
        format!("libexec/lib/node_modules/@google/gemini-cli/{core}"),
        format!("lib/node_modules/@google/gemini-cli/{core}"),
        format!("share/gemini-cli/{core}"),
        "../gemini-cli-core/dist/src/code_assist/oauth2.js".to_owned(),
        core.to_owned(),
    ];
    if let Some(found) = known.iter().find_map(|path| constants(&base.join(path))) {
        return Some(found);
    }
    let package = real.ancestors().skip(1).take(9).find(|folder| {
        std::fs::read_to_string(folder.join("package.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .is_some_and(|package| package["name"] == "@google/gemini-cli")
    })?;
    constants(&package.join(core)).or_else(|| {
        std::fs::read_dir(package.join("bundle"))
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|e| e == "js"))
            .find_map(|path| constants(&path))
    })
}

/// A window of an hour for each quota; the models of one quota are told once, by the shortest known name.
fn quota(value: &Value, now: u64) -> Reading {
    let rows = value.as_array().or_else(|| value["buckets"].as_array());
    // Name, whether it is a known one, and the window.
    let mut buckets: Vec<(String, bool, Limit)> = Vec::new();
    for row in rows.into_iter().flatten() {
        let (Some(left), Some(model), true) = (
            row["remainingFraction"].as_f64(),
            row["modelId"].as_str(),
            row["resetTime"].is_string(),
        ) else {
            continue;
        };
        let known = NAMES
            .iter()
            .find(|(id, _)| *id == model)
            .map(|(_, name)| *name);
        let name = known.map_or_else(|| humanized(model), str::to_owned);
        let limit = Limit {
            minutes: 60,
            used_percent: percent(((1.0 - left) * 100.0).round()),
            resets: moment(&row["resetTime"]),
        };
        let same = buckets.iter_mut().find(|(_, _, other)| *other == limit);
        match same {
            Some(there) => {
                let shorter = name.len() < there.0.len();
                if (known.is_some() && !there.1) || (known.is_some() == there.1 && shorter) {
                    *there = (name, known.is_some(), limit);
                }
            }
            None => buckets.push((name, known.is_some(), limit)),
        }
    }
    let session = buckets
        .iter()
        .map(|(_, _, limit)| *limit)
        .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent));
    Reading {
        session,
        buckets: buckets
            .into_iter()
            .map(|(name, _, limit)| (name, limit))
            .collect(),
        updated: now,
        ..Reading::default()
    }
}

fn humanized(model: &str) -> String {
    model
        .strip_prefix("gemini-")
        .unwrap_or(model)
        .split('-')
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::super::tests::stand_in;
    use super::*;

    #[test]
    fn a_lapsed_sign_in_is_renewed_with_the_client_of_the_cli_and_kept() {
        let quotas = r#"{"buckets":[{"remainingFraction":0.25,"resetTime":"2027-01-02T00:00:00Z","modelId":"gemini-2.5-pro-preview"},
            {"remainingFraction":0.25,"resetTime":"2027-01-02T00:00:00Z","modelId":"gemini-2.5-pro"},
            {"remainingFraction":1,"resetTime":"2027-01-02T00:00:00Z","modelId":"gemini-9-new"}]}"#;
        let service = stand_in(
            "gemini",
            &[
                ("200", r#"{"access_token":"fresh","expires_in":3600}"#),
                ("200", r#"{"cloudaicompanionProject":"p"}"#),
                ("200", quotas),
            ],
        );
        let root = &service.root;
        std::fs::create_dir_all(root.join(".gemini")).expect("directory");
        std::fs::write(
            root.join(".gemini/oauth_creds.json"),
            r#"{"access_token":"old","refresh_token":"r/1","expiry_date":50,"scope":"s"}"#,
        )
        .expect("write");
        // Gemini CLI installed with its bundle.
        let package = root.join("pkg");
        std::fs::create_dir_all(package.join("bundle")).expect("directory");
        std::fs::write(
            package.join("package.json"),
            r#"{"name":"@google/gemini-cli"}"#,
        )
        .expect("write");
        std::fs::write(
            package.join("bundle/gemini.js"),
            "var OAUTH_CLIENT_ID = \"id\";var OAUTH_CLIENT_SECRET = 'sec';",
        )
        .expect("write");
        let curl = service.curl();
        let program = package.join("bundle/gemini.js");
        let ask = Ask {
            curl: &curl,
            home: root,
            data: root,
            gemini: Some(&program),
            allowed: true,
        };
        let reading = read(&ask, 100);
        let names: Vec<&str> = reading.buckets.iter().map(|b| b.0.as_str()).collect();
        assert_eq!(names, ["Pro", "9 New"]);
        assert_eq!(
            reading.session.map(|s| s.used_percent.to_string()),
            Some("75".to_owned())
        );
        let kept = std::fs::read_to_string(root.join(".gemini/oauth_creds.json")).expect("read");
        assert!(kept.contains("fresh") && kept.contains("\"scope\""));
        assert!(service.asked().contains("refresh_token=r%2F1"));
        assert_eq!(
            read(
                &Ask {
                    allowed: false,
                    ..ask
                },
                100
            )
            .status,
            Status::Unavailable
        );
    }
}
