//! The usage of a Kimi Code account, with the token that the `kimi` program keeps. The token is never renewed: only
//! `kimi` does that.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit 482c3f763, `src/main/kimi/kimi-code-runtime-auth.ts`
//! and, in `src/main/rate-limits/providers/kimi/`, `kimi-fetcher.ts` and `kimi-usage-mapping.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::{Failure, Reading, Status, get_json, moment, number, percent};
use crate::limits::Limit;

const OAUTH_HOST: &str = "https://auth.kimi.com";
const BASE_URL: &str = "https://api.kimi.com/coding/v1";
const SESSION: u64 = 5 * 60;
const WEEK: u64 = 7 * 24 * 60;
const MONTH: u64 = 30 * 24 * 60;
const EXPIRED: &str =
    "Kimi session expired — run kimi on the computer running orcxide, then retry usage.";

/// What is asked with.
pub struct Ask<'a> {
    /// The folder of Kimi Code, as `~/.kimi-code`.
    pub directory: &'a Path,
    /// `curl` and arguments that go before its own.
    pub curl: &'a [&'a str],
    /// The environment of the process.
    pub env: &'a dyn Fn(&str) -> Option<String>,
    pub refusals: u32,
}

/// Which file holds the token and where the usage is asked, as `kimi` chooses them.
fn endpoint(config: &str, env: &dyn Fn(&str) -> Option<String>) -> (String, String) {
    let config: toml::Value = toml::from_str(config).unwrap_or(toml::Value::Boolean(false));
    let provider = config
        .get("providers")
        .and_then(|p| p.get("managed:kimi-code"));
    let said = |value: Option<&toml::Value>| value.and_then(|v| v.as_str()).map(str::to_owned);
    let set = |name: &str| env(name).filter(|v| !v.trim().is_empty());
    let env_base = set("KIMI_CODE_BASE_URL");
    let env_host = set("KIMI_CODE_OAUTH_HOST").or_else(|| set("KIMI_OAUTH_HOST"));
    let overridden = env_base.is_some() || env_host.is_some();
    let base = env_base.or_else(|| said(provider.and_then(|p| p.get("base_url"))));
    let host = if overridden {
        env_host
    } else {
        said(
            provider
                .and_then(|p| p.get("oauth"))
                .and_then(|o| o.get("oauth_host")),
        )
    };
    let host = host
        .as_deref()
        .unwrap_or(OAUTH_HOST)
        .trim()
        .trim_end_matches('/')
        .to_owned();
    let base = base
        .as_deref()
        .unwrap_or(BASE_URL)
        .trim_end_matches('/')
        .to_owned();
    let name = if host == OAUTH_HOST && base == BASE_URL {
        "kimi-code".to_owned()
    } else {
        // `kimi` hashes this very text.
        let scope = format!(
            "{{\"oauthHost\":{},\"baseUrl\":{}}}",
            Value::from(host),
            Value::from(base.clone())
        );
        let mut name = "kimi-code-env-".to_owned();
        for byte in &Sha256::digest(scope.as_bytes())[..8] {
            let _ = write!(name, "{byte:02x}");
        }
        name
    };
    (name, format!("{base}/usages"))
}

fn window(detail: &Value, minutes: u64) -> Option<Limit> {
    let limit = number(&detail["limit"]).filter(|l| *l > 0.0)?;
    let used = number(&detail["used"]).or_else(|| Some(limit - number(&detail["remaining"])?))?;
    let reset = if detail["resetTime"].is_null() {
        &detail["resetAt"]
    } else {
        &detail["resetTime"]
    };
    Some(Limit {
        minutes,
        used_percent: percent(used / limit * 100.0),
        resets: moment(reset),
    })
}

fn minutes(window: &Value) -> Option<u64> {
    let duration = number(&window["duration"]).filter(|d| *d > 0.0)?;
    let unit = window["timeUnit"]
        .as_str()
        .unwrap_or_default()
        .to_uppercase();
    let of_one = [
        ("MINUTE", 1.0),
        ("HOUR", 60.0),
        ("DAY", 1440.0),
        ("SECOND", 1.0 / 60.0),
    ]
    .iter()
    .find(|(name, _)| unit.contains(name))
    .map_or(1.0, |(_, minutes)| *minutes);
    format!("{:.0}", duration * of_one).parse().ok()
}

fn reading(data: &Value, now: u64) -> Reading {
    // The usage at the top is the week's; `limits` has the shorter windows, of which the closest to 5 hours counts.
    let session = data["limits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| window(&l["detail"], minutes(&l["window"]).unwrap_or(SESSION)))
        .min_by_key(|l| l.minutes.abs_diff(SESSION));
    let month = &data["usages"]["limit_month_total"];
    let monthly = number(&month["used_ratio"]).map(|ratio| Limit {
        minutes: MONTH,
        used_percent: percent(ratio * 100.0),
        resets: moment(&month["reset_time"]),
    });
    let reading = Reading {
        status: Status::Ok,
        session,
        weekly: window(&data["usage"], WEEK),
        monthly,
        updated: now,
        ..Reading::default()
    };
    if reading.has_data() {
        return reading;
    }
    let said = "Kimi usage response did not include quota windows";
    Reading::failed(Status::Error, Failure::Parse, said, now)
}

/// Ask how much of the limits of the Kimi Code account is used.
#[must_use]
pub fn read(ask: &Ask, now: u64) -> Reading {
    let failed = |failure, error: &str| Reading::failed(Status::Error, failure, error, now);
    let config = fs::read_to_string(ask.directory.join("config.toml")).unwrap_or_default();
    let (name, url) = endpoint(&config, ask.env);
    let file = ask
        .directory
        .join("credentials")
        .join(format!("{name}.json"));
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let said = crate::words::said("Not signed in to Kimi Code", &[]);
            return Reading::failed(Status::Unavailable, Failure::MissingCredentials, said, now);
        }
        Err(_) => {
            return failed(
                Failure::UsageUnavailable,
                &crate::words::said("Unable to read Kimi credentials", &[]),
            );
        }
    };
    let Ok(credentials) = serde_json::from_str::<Value>(&text) else {
        return failed(Failure::Parse, "Kimi credentials file is invalid");
    };
    let Some(token) = credentials["access_token"]
        .as_str()
        .filter(|t| !t.is_empty())
    else {
        let said = "Kimi credentials file is missing an access token";
        return failed(Failure::UsageUnavailable, said);
    };
    // Five seconds to spare for the request on its way.
    let fresh = number(&credentials["expires_at"])
        .is_some_and(|at| moment(&Value::from(format!("{at:.0}"))).is_some_and(|at| at > now + 5));
    if !fresh {
        return failed(Failure::StaleToken, EXPIRED);
    }
    let bearer = format!("Bearer {token}");
    let headers = [
        ("Authorization", bearer.as_str()),
        ("Accept", "application/json"),
    ];
    match get_json(ask.curl, &url, &headers, "Kimi", ask.refusals, now) {
        Ok(data) => reading(&data, now),
        Err(reading) => *reading,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rate_limits::tests::stand_in;

    #[test]
    fn the_token_file_follows_the_config_as_kimi_does() {
        let none = |_: &str| None;
        assert_eq!(
            endpoint("", &none),
            ("kimi-code".to_owned(), format!("{BASE_URL}/usages"))
        );
        let other = "[providers.\"managed:kimi-code\"]\nbase_url = \"https://example.test/v1\"\n";
        let (name, url) = endpoint(other, &none);
        assert!(
            name.starts_with("kimi-code-env-") && name.len() == 30,
            "{name}"
        );
        assert_eq!(url, "https://example.test/v1/usages");
    }

    #[test]
    fn the_windows_are_read_with_the_token_on_the_input() {
        let body = r#"{"usage":{"limit":"100","remaining":"75","resetTime":"2030-01-01T00:00:00Z"},
            "limits":[{"window":{"duration":5,"timeUnit":"TIME_UNIT_HOUR"},"detail":{"limit":50,"used":5}}],
            "usages":{"limit_month_total":{"used_ratio":0.5}}}"#;
        let stand = stand_in("kimi", &[("200", body)]);
        let directory = &stand.root;
        let ask = Ask {
            directory,
            curl: &stand.curl(),
            env: &|_| None,
            refusals: 0,
        };
        assert_eq!(read(&ask, 100).status, Status::Unavailable);
        fs::create_dir_all(directory.join("credentials")).expect("directory");
        let file = directory.join("credentials/kimi-code.json");
        fs::write(&file, r#"{"access_token":"stand-in","expires_at":50}"#).expect("write");
        assert_eq!(read(&ask, 100).failure, Some(Failure::StaleToken));
        assert_eq!(stand.asked(), "");
        fs::write(&file, r#"{"access_token":"stand-in","expires_at":5000}"#).expect("write");
        let reading = read(&ask, 100);
        let used = |l: Option<Limit>| l.map(|l| (l.minutes, format!("{:.0}", l.used_percent)));
        assert_eq!(used(reading.session), Some((300, "10".to_owned())));
        assert_eq!(used(reading.weekly), Some((WEEK, "25".to_owned())));
        assert_eq!(used(reading.monthly), Some((MONTH, "50".to_owned())));
        assert!(stand.asked().contains("Authorization: Bearer stand-in"));
    }
}
