//! The quota of Antigravity, asked of its own command once a sign-in of it is known to be there.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit 9e2ada721b08,
//! `src/main/rate-limits/providers/antigravity/` and `src/main/antigravity/login/agy-credential-presence.ts`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::path::Path;

use serde_json::Value;

use super::{Failure, Ran, Reading, Status, moment, percent, run};
use crate::limits::Limit;

const FIRST: [u64; 3] = [1, 1, 11];
/// The first with `agy usage`; before it `/usage` is given as a prompt.
const WITH_SUBCOMMAND: [u64; 3] = [1, 5, 22];
/// The first that knows the sign-in of a unified session.
const WITH_UNIFIED: [u64; 3] = [1, 5, 30];
const ENV: [(&str, &str); 1] = [("AGY_CLI_DISABLE_AUTO_UPDATE", "true")];
const UNAVAILABLE: &str = "Antigravity usage is not available.";

pub struct Ask<'a> {
    pub agy: &'a Path,
    pub home: &'a Path,
    pub secret_tool: &'a [&'a str],
    pub env: &'a dyn Fn(&str) -> Option<String>,
}

#[must_use]
pub fn read(ask: &Ask, now: u64) -> Reading {
    let unavailable =
        |failure, error: String| Reading::failed(Status::Unavailable, failure, error, now);
    let failed = |failure, error: String| Reading::failed(Status::Error, failure, error, now);
    let unified = match presence(ask) {
        Ok(unified) => unified,
        Err((failure, error)) => return unavailable(failure, error.to_owned()),
    };
    let program = ask.agy.display().to_string();
    let agy = |args: &[&str], seconds| run(&[&program], args, &ENV, "", seconds);
    let version = agy(&["--version"], 5).filter(|ran| ran.code == Some(0));
    let version = match gate(version, unified, now) {
        Ok(version) => version,
        Err(reading) => return *reading,
    };
    let args: &[&str] = if version >= WITH_SUBCOMMAND {
        &["usage", "--output-format", "json"]
    } else {
        &[
            "-p",
            "/usage",
            "--output-format",
            "json",
            "--print-timeout",
            "20s",
        ]
    };
    let Some(ran) = agy(args, 30) else {
        return failed(
            Failure::CliUnavailable,
            format!("{UNAVAILABLE} The Antigravity CLI could not be started."),
        );
    };
    answer(&ran, now)
}

/// The version of `agy` when it can answer, else why it is not asked.
fn gate(ran: Option<Ran>, unified: bool, now: u64) -> Result<[u64; 3], Box<Reading>> {
    let unavailable = |error: String| {
        let failure = Failure::UsageUnavailable;
        Err(Box::new(Reading::failed(
            Status::Unavailable,
            failure,
            error,
            now,
        )))
    };
    let version = ran.and_then(|ran| {
        let said = if ran.stdout.trim().is_empty() {
            ran.stderr
        } else {
            ran.stdout
        };
        said.split_whitespace().find_map(numbers)
    });
    let needed = if unified { WITH_UNIFIED } else { FIRST };
    let dotted = needed.map(|n| n.to_string()).join(".");
    let Some(version) = version else {
        return unavailable(format!(
            "Antigravity usage is unavailable because the agy CLI version could not be read. Update agy to {dotted} or newer."
        ));
    };
    if version >= needed {
        return Ok(version);
    }
    let found = version.map(|n| n.to_string()).join(".");
    unavailable(if unified {
        format!(
            "Antigravity usage needs agy {dotted} or newer for the active unified session (found {found}). Run `agy update` to show accurate quota."
        )
    } else {
        format!(
            "Antigravity usage needs agy {dotted} or newer (found {found}). Update the agy CLI to show quota in the status bar."
        )
    })
}

/// What `agy` wrote when it was asked.
fn answer(ran: &Ran, now: u64) -> Reading {
    let unavailable =
        |failure, error: String| Reading::failed(Status::Unavailable, failure, error, now);
    let failed = |failure, error: String| Reading::failed(Status::Error, failure, error, now);
    let envelopes: Vec<Value> = ran
        .stdout
        .lines()
        .filter(|line| line.trim_start().starts_with('{'))
        .filter_map(|line| serde_json::from_str(line.trim()).ok())
        .collect();
    if let Some(reading) = envelopes.iter().find_map(|value| usage(value, now)) {
        return reading;
    }
    let turned = envelopes.iter().any(|value| {
        value["num_turns"].as_u64().is_some_and(|n| n > 0) || value["conversation_id"].is_string()
    });
    if turned {
        return unavailable(
            Failure::UsageUnavailable,
            format!(
                "{UNAVAILABLE} This version of the Antigravity CLI answers `/usage` as a prompt instead of a command. Update `agy`."
            ),
        );
    }
    if ran
        .stderr
        .contains("Authentication required. Please visit the URL")
    {
        return unavailable(
            Failure::MissingCredentials,
            format!("{UNAVAILABLE} Sign in with `agy`, then refresh usage."),
        );
    }
    if ran.code.is_none() {
        return failed(
            Failure::UsageUnavailable,
            format!("{UNAVAILABLE} The Antigravity CLI did not answer in time."),
        );
    }
    let said = envelopes.iter().find_map(|v| {
        (v["status"] == "ERROR")
            .then(|| v["error"].as_str())
            .flatten()
    });
    let detail = said.map_or_else(
        || "The Antigravity CLI did not report a quota.".to_owned(),
        |said| {
            let line: String = said.split_whitespace().collect::<Vec<_>>().join(" ");
            format!(
                "agy reported: {}",
                line.chars().take(160).collect::<String>()
            )
        },
    );
    failed(Failure::Parse, format!("{UNAVAILABLE} {detail}"))
}

/// The first `1.2.3` of a word.
fn numbers(word: &str) -> Option<[u64; 3]> {
    let word = word.trim_start_matches('v');
    let word = word.split(['-', '+']).next()?;
    let mut parts = word.split('.').map(|part| part.parse().ok());
    Some([parts.next()??, parts.next()??, parts.next()??])
}

/// Whether there is a sign-in, and whether it is that of a unified session. `agy` is not started without one, as it
/// would open a browser.
fn presence(ask: &Ask) -> Result<bool, (Failure, &'static str)> {
    let folder = ask.home.join(".gemini/antigravity-cli");
    let allowed = (ask.env)("AGY_UNIFIED_LOGIN").is_none_or(|value| {
        ["", "1", "true", "on"].contains(&value.trim().to_lowercase().as_str())
    });
    let unified = allowed
        && folder
            .join("antigravity-oauth-token-unified-session")
            .exists();
    let (file, account) = if unified {
        ("antigravity-oauth-token-unified", "antigravity-unified")
    } else {
        ("antigravity-oauth-token", "antigravity")
    };
    if folder.join(file).is_file() {
        return Ok(unified);
    }
    let args = ["search", "service", "gemini", "username", account];
    let Some(ran) = run(ask.secret_tool, &args, &[], "", 5) else {
        return Err((
            Failure::UsageUnavailable,
            "Antigravity usage is not available on Linux without `secret-tool`. Install `libsecret-tools` (or your distribution’s equivalent), then refresh usage.",
        ));
    };
    if ran.code == Some(0) && ran.stdout.lines().any(|l| l.starts_with("secret = ")) {
        Ok(unified)
    } else if ran.stdout.lines().any(|l| l.starts_with('[')) || ran.code.is_none() {
        Err((
            Failure::UsageUnavailable,
            "Antigravity usage is not available while the system keyring is locked. Unlock it, then refresh usage.",
        ))
    } else {
        Err((
            Failure::MissingCredentials,
            "Antigravity usage is not available. Sign in with `agy` to report this account’s quota.",
        ))
    }
}

/// The answer to `usage`: groups of pools, each with its windows.
fn usage(value: &Value, now: u64) -> Option<Reading> {
    let command = &value["command"];
    if value["status"] != "SUCCESS" || command["name"] != "usage" {
        return None;
    }
    let groups = command["data"]["groups"].as_array()?;
    let mut buckets = Vec::new();
    let mut notes = Vec::new();
    for group in groups {
        let Some(name) = group["name"].as_str().filter(|n| !n.is_empty()) else {
            continue;
        };
        let enabled: Vec<&Value> = group["buckets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|bucket| bucket["disabled"] != true)
            .collect();
        if enabled.is_empty()
            && let Some(note) = group["description"].as_str()
        {
            notes.push(format!("{name}: {note}"));
        }
        for bucket in &enabled {
            let (Some(_), Some(left)) =
                (bucket["id"].as_str(), bucket["remaining_fraction"].as_f64())
            else {
                continue;
            };
            let window = bucket["name"]
                .as_str()
                .map(str::trim)
                .filter(|w| enabled.len() > 1 && !w.is_empty());
            let title = window.map_or_else(|| name.to_owned(), |w| format!("{name} · {w}"));
            let minutes = match bucket["window"].as_str() {
                Some("weekly") => 10_080,
                Some("5h") => 300,
                _ => 0,
            };
            let limit = Limit {
                minutes,
                used_percent: percent(((1.0 - left) * 100.0).round()),
                resets: moment(&bucket["reset_time"]),
            };
            buckets.push((title, limit));
        }
    }
    if buckets.is_empty() {
        let note = notes.join(" ");
        let error = if note.is_empty() {
            "Antigravity usage is not available. agy reported no quota for this account.".to_owned()
        } else {
            note
        };
        return (groups.is_empty() || !notes.is_empty())
            .then(|| Reading::failed(Status::Unavailable, Failure::UsageUnavailable, error, now));
    }
    let most = |minutes| {
        buckets
            .iter()
            .map(|(_, limit)| *limit)
            .filter(|limit| limit.minutes == minutes)
            .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
    };
    Some(Reading {
        session: most(300),
        weekly: most(10_080),
        buckets,
        updated: now,
        ..Reading::default()
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn agy_is_asked_only_with_a_sign_in_and_a_version_that_answers() {
        let root = std::env::temp_dir().join(format!("orcxide-limits-agy-{}", std::process::id()));
        let folder = root.join(".gemini/antigravity-cli");
        std::fs::create_dir_all(&folder).expect("directory");
        let agy = root.join("agy");
        std::fs::write(
            &agy,
            "#!/bin/sh\ncase \"$1\" in\n--version) cat \"$(dirname \"$0\")/version\";;\nusage) echo '{\"status\":\"SUCCESS\",\"command\":{\"name\":\"usage\",\"data\":{\"groups\":[{\"name\":\"Gemini\",\"buckets\":[{\"id\":\"a\",\"name\":\"5h\",\"window\":\"5h\",\"remaining_fraction\":0.4},{\"id\":\"b\",\"name\":\"Weekly\",\"window\":\"weekly\",\"remaining_fraction\":0.9}]}]}}}';;\nesac\n",
        )
        .expect("write");
        std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o755)).expect("mode");
        std::fs::write(root.join("version"), "1.5.30\n").expect("write");
        let env = |_: &str| None;
        let ask = Ask {
            agy: &agy,
            home: &root,
            secret_tool: &["false"],
            env: &env,
        };
        assert_eq!(read(&ask, 1).failure, Some(Failure::MissingCredentials));
        std::fs::write(folder.join("antigravity-oauth-token"), "t").expect("write");
        let reading = read(&ask, 1);
        assert_eq!(
            reading.session.map(|s| s.used_percent.to_string()),
            Some("60".to_owned())
        );
        assert_eq!(reading.buckets[1].0, "Gemini · Weekly");
        std::fs::write(root.join("version"), "1.0.0\n").expect("write");
        assert!(
            read(&ask, 1)
                .error
                .is_some_and(|e| e.contains("1.1.11 or newer (found 1.0.0)"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
