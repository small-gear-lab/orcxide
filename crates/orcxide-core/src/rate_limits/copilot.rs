//! The quota of GitHub Copilot: the account is that of Copilot CLI, asked through `gh`, else what Copilot CLI kept.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit 9e2ada721b08,
//! `src/main/rate-limits/providers/copilot/`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{Failure, Reading, Status, moment, run};
use crate::limits::Limit;
use crate::setup_imports::without_comments;

const MONTH: u64 = 43_200;
/// What Copilot CLI kept is not shown once it is older.
const CACHE_AGE: u64 = 7 * 24 * 60 * 60;

pub struct Ask<'a> {
    pub home: &'a Path,
    pub gh: &'a [&'a str],
    pub env: &'a dyn Fn(&str) -> Option<String>,
}

impl Ask<'_> {
    fn folder(&self, variable: &str) -> Option<PathBuf> {
        (self.env)(variable)
            .map(|value| PathBuf::from(value.trim()))
            .filter(|path| path.is_absolute())
    }

    fn configs(&self) -> Vec<PathBuf> {
        if let Some(own) = self.folder("COPILOT_HOME") {
            return vec![own.join("config.json")];
        }
        let mut paths = vec![self.home.join(".copilot/config.json")];
        paths.extend(
            self.folder("XDG_CONFIG_HOME")
                .map(|config| config.join("copilot/config.json")),
        );
        paths
    }

    fn caches(&self) -> Vec<PathBuf> {
        let cache = self
            .folder("XDG_CACHE_HOME")
            .unwrap_or_else(|| self.home.join(".cache"));
        self.folder("COPILOT_HOME")
            .into_iter()
            .chain([cache.join("copilot")])
            .map(|folder| folder.join("copilot-user-cache.json"))
            .collect()
    }

    /// Whether Copilot CLI has left anything of a sign-in here.
    #[must_use]
    pub fn signed_in(&self) -> bool {
        self.configs()
            .iter()
            .chain(&self.caches())
            .any(|path| path.is_file())
    }
}

fn file(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&without_comments(text.trim_start_matches('\u{feff}'))?).ok()
}

/// The host of an address, `github.com` when there is none.
fn host_of(address: &str) -> String {
    let address = address.trim();
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#', ':']).next().unwrap_or_default();
    if host.is_empty() {
        "github.com".to_owned()
    } else {
        host.to_lowercase()
    }
}

/// The user that Copilot CLI is signed in as, and the host.
fn login(ask: &Ask) -> Option<(String, String)> {
    ask.configs().iter().find_map(|path| {
        let config = file(path)?;
        let user = [
            &config["lastLoggedInUser"],
            &config["loggedInUsers"][0],
            &config["logged_in_users"][0],
        ]
        .into_iter()
        .find(|user| user["login"].is_string())?;
        let login = user["login"].as_str()?.trim();
        (!login.is_empty()).then(|| {
            (
                login.to_owned(),
                host_of(user["host"].as_str().unwrap_or_default()),
            )
        })
    })
}

fn matches_host(response: &Value, host: &str) -> bool {
    let Some(api) = response["endpoints"]["api"]
        .as_str()
        .filter(|api| !api.trim().is_empty())
    else {
        return true;
    };
    let api = host_of(api);
    let under = |domain: &str| api == domain || api.ends_with(&format!(".{domain}"));
    if host == "github.com" {
        under("githubcopilot.com") || under("github.com")
    } else {
        under(host)
    }
}

/// The newest answer that Copilot CLI kept about `user`, or about the only user that it knows.
fn cached(ask: &Ask, user: Option<&str>, host: Option<&str>, now: u64) -> Option<(Value, u64)> {
    let mut newest: Option<(Value, u64)> = None;
    let mut logins = std::collections::BTreeSet::new();
    for path in ask.caches() {
        let entries = file(&path).map(|mut f| f["copilotUserCache"].take());
        let Some(Value::Object(entries)) = entries else {
            continue;
        };
        for (_, mut entry) in entries {
            let response = entry["response"].take();
            let Some(login) = response["login"].as_str().map(str::to_lowercase) else {
                continue;
            };
            if user.is_some_and(|user| user.to_lowercase() != login)
                || host.is_some_and(|host| !matches_host(&response, host))
            {
                continue;
            }
            logins.insert(login);
            let Some(at) = moment(&entry["retrievedAt"]) else {
                continue;
            };
            if now.saturating_sub(at) > CACHE_AGE || reset(&response).is_some_and(|r| r <= now) {
                continue;
            }
            if newest.as_ref().is_none_or(|(_, last)| at >= *last) {
                newest = Some((response, at));
            }
        }
        if newest.is_some() {
            break;
        }
    }
    newest.filter(|_| user.is_some() || logins.len() <= 1)
}

fn reset(response: &Value) -> Option<u64> {
    let date = if response["quota_reset_date_utc"].is_string() {
        &response["quota_reset_date_utc"]
    } else {
        &response["quota_reset_date"]
    };
    // A date without a time is the start of that day.
    moment(date).or_else(|| moment(&Value::from(format!("{}T00:00:00Z", date.as_str()?))))
}

fn used(quota: &Value) -> Option<f64> {
    if quota["unlimited"] == true {
        return Some(0.0);
    }
    let entitlement = quota["entitlement"].as_f64();
    if entitlement.is_some_and(|e| e <= 0.0) {
        return None;
    }
    let used = quota["percent_remaining"]
        .as_f64()
        .map(|left| 100.0 - left)
        .or_else(|| {
            let entitlement = entitlement?;
            Some((entitlement - quota["remaining"].as_f64()?) / entitlement * 100.0)
        })?;
    Some((used.clamp(0.0, 100.0) * 10.0).round() / 10.0)
}

fn plan(response: &Value) -> Option<String> {
    if response["access_type_sku"] == "free_limited_copilot" {
        return Some("Free".to_owned());
    }
    let raw = response["copilot_plan"].as_str()?.trim();
    let named = match raw.to_lowercase().as_str() {
        "" => return None,
        "individual_max" | "copilot_max" => "Max",
        "individual_pro" | "individual" | "copilot_pro" => "Pro",
        "individual_pro_plus" | "copilot_pro_plus" => "Pro+",
        "individual_free" | "free" => "Free",
        "business" | "copilot_for_business" => "Business",
        "enterprise" | "copilot_for_enterprise" => "Enterprise",
        _ => raw,
    };
    Some(named.to_owned())
}

fn mapped(response: &Value, updated: u64) -> Reading {
    let resets = reset(response);
    let quotas = &response["quota_snapshots"];
    let premium = &quotas["premium_interactions"];
    // No quota at all for AI credits is all of it used.
    let credits = if premium["unlimited"] == true && premium["has_quota"] == false {
        Some(100.0)
    } else {
        used(premium)
    };
    let buckets: Vec<(String, Limit)> = [
        ("AIC", credits),
        ("Chat", used(&quotas["chat"])),
        ("Completions", used(&quotas["completions"])),
    ]
    .into_iter()
    .filter_map(|(name, used)| {
        let limit = Limit {
            minutes: MONTH,
            used_percent: used?,
            resets,
        };
        Some((name.to_owned(), limit))
    })
    .collect();
    if buckets.is_empty() {
        return Reading::failed(
            Status::Unavailable,
            Failure::UsageUnavailable,
            "Copilot returned no quota allowance for this account.",
            updated,
        );
    }
    Reading {
        buckets,
        plan: plan(response),
        updated,
        ..Reading::default()
    }
}

/// What `gh` says of the account that it is signed in as, or why it says nothing.
fn through_gh(ask: &Ask, host: &str) -> Result<(Value, String), Failure> {
    let mut args = vec!["api", "/copilot_internal/user"];
    if host != "github.com" {
        args.extend(["--hostname", host]);
    }
    let ran =
        run(ask.gh, &args, &[("GH_PROMPT_DISABLED", "1")], "", 8).ok_or(Failure::CliUnavailable)?;
    if ran.code != Some(0) {
        let said = ran.stderr.to_lowercase();
        return Err(
            if said.contains("http 401")
                || said.contains("not logged")
                || said.contains("auth login")
            {
                Failure::MissingCredentials
            } else if said.contains("429") || said.contains("rate limit") {
                Failure::RateLimited
            } else {
                Failure::UsageUnavailable
            },
        );
    }
    let response: Value = serde_json::from_str(&ran.stdout).map_err(|_| Failure::Parse)?;
    let user = response["login"].as_str().ok_or(Failure::Parse)?.to_owned();
    Ok((response, user))
}

#[must_use]
pub fn read(ask: &Ask, now: u64) -> Reading {
    let signed = login(ask);
    let host = signed.as_ref().map_or("github.com", |(_, host)| host);
    let kept = cached(
        ask,
        signed.as_ref().map(|(user, _)| user.as_str()),
        signed.as_ref().map(|_| host),
        now,
    );
    let user = signed
        .as_ref()
        .map(|(user, _)| user.clone())
        .or_else(|| kept.as_ref()?.0["login"].as_str().map(str::to_owned));
    let Some(user) = user else {
        return Reading::failed(
            Status::Unavailable,
            Failure::MissingCredentials,
            "No GitHub Copilot CLI sign-in found on this computer — run `copilot login` in a terminal.",
            now,
        );
    };
    let from_cache = |response: &Value, at, hint: String| {
        let mut reading = mapped(response, at);
        if reading.status == Status::Ok {
            reading.error = Some(hint);
        }
        reading
    };
    let unavailable =
        |failure, error: String| Reading::failed(Status::Unavailable, failure, error, now);
    match through_gh(ask, host) {
        Ok((response, other)) if other.eq_ignore_ascii_case(&user) => mapped(&response, now),
        Ok((_, other)) => match &kept {
            Some((response, at)) => from_cache(
                response,
                *at,
                format!(
                    "Showing Copilot CLI's cached usage for @{user}. GitHub CLI is signed in as @{other}."
                ),
            ),
            None => unavailable(
                Failure::UsageUnavailable,
                format!("GitHub CLI is signed in as @{other}, while Copilot CLI uses @{user}."),
            ),
        },
        Err(failure) => match &kept {
            Some((response, at)) => {
                let hint = match failure {
                    Failure::MissingCredentials => {
                        "Showing Copilot CLI's cached usage. Sign in with `gh auth login` to refresh."
                    }
                    Failure::CliUnavailable => {
                        "Showing Copilot CLI's cached usage. Install GitHub CLI and sign in to refresh."
                    }
                    _ => "GitHub CLI could not refresh Copilot CLI's cached usage.",
                };
                from_cache(response, *at, hint.to_owned())
            }
            None => unavailable(
                failure,
                "Copilot CLI login found, but AI credits could not be read yet. Run a Copilot CLI command or sign in to the same account with `gh auth login`.".to_owned(),
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gh_is_asked_about_the_account_of_copilot_and_the_cache_is_the_rest() {
        let home =
            std::env::temp_dir().join(format!("orcxide-limits-copilot-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".copilot")).expect("directory");
        std::fs::create_dir_all(home.join(".cache/copilot")).expect("directory");
        std::fs::write(
            home.join(".copilot/config.json"),
            "// kept by Copilot\n{\"lastLoggedInUser\": {\"login\": \"Me\"},}",
        )
        .expect("write");
        let gh = home.join("gh.sh");
        std::fs::write(
            &gh,
            "echo '{\"login\":\"me\",\"copilot_plan\":\"individual_pro\",\"quota_reset_date\":\"2027-01-01\",\"quota_snapshots\":{\"premium_interactions\":{\"percent_remaining\":75},\"chat\":{\"unlimited\":true},\"completions\":{\"entitlement\":0}}}'\n",
        )
        .expect("write");
        let gh = gh.display().to_string();
        let env = |_: &str| None;
        let mut ask = Ask {
            home: &home,
            gh: &["sh", &gh],
            env: &env,
        };
        assert!(ask.signed_in());
        let reading = read(&ask, 1_800_000_000);
        let names: Vec<&str> = reading.buckets.iter().map(|b| b.0.as_str()).collect();
        assert_eq!(
            (names, reading.plan.as_deref()),
            (vec!["AIC", "Chat"], Some("Pro"))
        );
        assert_eq!(reading.buckets[0].1.used_percent.to_string(), "25");
        // Without `gh` it is what Copilot CLI kept.
        std::fs::write(
            home.join(".cache/copilot/copilot-user-cache.json"),
            r#"{"copilotUserCache":{"k":{"retrievedAt":"2027-01-14T00:00:00Z","response":{"login":"me","quota_snapshots":{"chat":{"percent_remaining":50}}}}}}"#,
        )
        .expect("write");
        ask.gh = &["/nonexistent/gh"];
        let kept = read(&ask, 1_799_900_000);
        assert_eq!(kept.buckets.len(), 1);
        assert!(kept.error.is_some_and(|e| e.contains("Install GitHub CLI")));
        std::fs::remove_file(home.join(".copilot/config.json")).expect("remove");
        std::fs::remove_file(home.join(".cache/copilot/copilot-user-cache.json")).expect("remove");
        assert_eq!(read(&ask, 100).failure, Some(Failure::MissingCredentials));
        let _ = std::fs::remove_dir_all(&home);
    }
}
