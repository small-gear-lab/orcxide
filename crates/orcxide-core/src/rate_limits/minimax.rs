//! The limits of a `MiniMax` plan, asked with an API key, else with the cookie of its web console.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit 9e2ada721b08,
//! `src/main/rate-limits/providers/minimax/`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use serde_json::Value;

use super::{Failure, Reading, Status, number, percent, send};
use crate::limits::Limit;

const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:152.0) Gecko/20100101 Firefox/152.0";
const LEGACY: &str = "/v1/api/openplatform/coding_plan/remains";

pub struct Ask<'a> {
    pub curl: &'a [&'a str],
    pub key: &'a str,
    /// The `Cookie` header of the console, as it was pasted.
    pub cookie: &'a str,
    pub group: &'a str,
    /// The models whose figures are shown, the first that there is; `general` when empty.
    pub models: &'a str,
    /// The service of mainland China in place of the one for abroad.
    pub mainland: bool,
}

/// The pairs of a pasted header: `a=1; b=2`, with or without `Cookie:`.
fn cookies(pasted: &str) -> Vec<(&str, &str)> {
    pasted
        .split([';', '\n'])
        .filter_map(|part| {
            let part = part.trim();
            let part = part
                .get(..7)
                .filter(|start| start.eq_ignore_ascii_case("cookie:"))
                .map_or(part, |_| part[7..].trim_start());
            let (name, value) = part.split_once('=')?;
            let (name, value) = (name.trim(), value.trim());
            let token =
                |b: u8| b.is_ascii_alphanumeric() || "!#$%&'*+.^_`|~-".bytes().any(|t| t == b);
            (!name.is_empty() && !value.is_empty() && name.bytes().all(token))
                .then_some((name, value))
        })
        .collect()
}

#[must_use]
pub fn read(ask: &Ask, now: u64) -> Reading {
    let key = ask.key.trim();
    let base = if ask.mainland {
        "https://www.minimaxi.com"
    } else {
        "https://platform.minimax.io"
    };
    if !key.is_empty() {
        let bearer = format!("Bearer {key}");
        let headers = [
            ("Authorization", bearer.as_str()),
            ("Accept", "application/json"),
        ];
        return asked(ask, &format!("{base}{LEGACY}"), &headers, "API key", now);
    }
    let pasted = ask.cookie.trim();
    if pasted.is_empty() {
        return Reading::failed(
            Status::Unavailable,
            Failure::MissingCredentials,
            "MiniMax session cookie not configured",
            now,
        );
    }
    let pairs = cookies(pasted);
    let value = |name: &str| pairs.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
    if value("_token").is_none() {
        return Reading::failed(
            Status::Error,
            Failure::MissingCredentials,
            "MiniMax auth cookie not found — paste a Cookie header with _token",
            now,
        );
    }
    let group = Some(ask.group.trim())
        .filter(|group| !group.is_empty())
        .or_else(|| value("minimax_group_id_v2"));
    let cookie = pairs
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ");
    // The address and the console that it says it comes from.
    let ends: &[(&str, &str)] = if ask.mainland {
        &[
            (
                "https://www.minimax.cn/backend/account/token_plan/remains_percent",
                "https://platform.minimax.cn",
            ),
            (
                "https://www.minimaxi.com/v1/api/openplatform/coding_plan/remains",
                "https://platform.minimaxi.com",
            ),
        ]
    } else {
        &[(
            "https://platform.minimax.io/v1/api/openplatform/coding_plan/remains",
            "https://platform.minimax.io",
        )]
    };
    let mut failure: Option<Reading> = None;
    for (url, console) in ends {
        let referer = format!("{console}/console/usage");
        let mut headers = vec![
            ("Accept", "application/json, text/plain, */*"),
            ("Accept-Language", "en-US,en;q=0.9"),
            ("Referer", referer.as_str()),
            ("User-Agent", USER_AGENT),
            ("Cookie", cookie.as_str()),
        ];
        headers.extend(group.map(|group| ("X-Group-Id", group)));
        let reading = asked(ask, url, &headers, "session cookie", now);
        if reading.status == Status::Ok {
            return reading;
        }
        // A failure that says more than "expired" stands.
        if failure
            .as_ref()
            .is_none_or(|f| f.failure == Some(Failure::StaleToken))
        {
            failure = Some(reading);
        }
    }
    failure.unwrap_or_default()
}

fn asked(ask: &Ask, url: &str, headers: &[(&str, &str)], with: &str, now: u64) -> Reading {
    let failed = |failure, error: String| Reading::failed(Status::Error, failure, error, now);
    let expired = || {
        failed(
            Failure::StaleToken,
            format!("MiniMax {with} expired. Replace it in Settings."),
        )
    };
    let Some((code, _, body)) = send(ask.curl, url, headers, None) else {
        return failed(Failure::Network, "MiniMax usage fetch failed".to_owned());
    };
    match code {
        200..300 => {}
        401 | 403 => return expired(),
        _ => {
            return failed(
                Failure::Server,
                format!("MiniMax usage fetch failed ({code})"),
            );
        }
    }
    let invalid = || failed(Failure::Parse, "Invalid MiniMax usage response".to_owned());
    let Ok(value) = serde_json::from_str::<Value>(&body) else {
        return invalid();
    };
    if !value.is_object() {
        return invalid();
    }
    let status = &value["base_resp"]["status_code"];
    if !status.is_null() && *status != 0 {
        if *status == 1004 || *status == 1016 {
            return expired();
        }
        let said = value["base_resp"]["status_msg"]
            .as_str()
            .unwrap_or("MiniMax returned an error");
        return failed(Failure::UsageUnavailable, said.to_owned());
    }
    let items: Vec<(&str, Limit, Option<Limit>)> = value["model_remains"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| parsed(item, now))
        .collect();
    let mut wanted: Vec<&str> = ask
        .models
        .split(',')
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .collect();
    if wanted.is_empty() {
        wanted.push("general");
    }
    let chosen = wanted
        .iter()
        .find_map(|model| items.iter().find(|(name, ..)| name == model))
        .or_else(|| items.first().filter(|_| items.len() == 1));
    let Some((_, session, weekly)) = chosen else {
        return failed(
            Failure::UsageUnavailable,
            "MiniMax usage data for the configured model was not found".to_owned(),
        );
    };
    Reading {
        session: Some(*session),
        weekly: *weekly,
        updated: now,
        ..Reading::default()
    }
}

/// How much of a window is used, from what is left of it or what is used of its total.
fn used(item: &Value, prefix: &str) -> Option<f64> {
    let read = |name: &str| {
        let value = &item[format!("{prefix}{name}_percent")];
        value
            .as_str()
            .map_or_else(
                || number(value),
                |text| text.trim().trim_end_matches('%').parse().ok(),
            )
            .filter(|n: &f64| n.is_finite())
    };
    if let Some(left) = read("remaining").filter(|left| *left >= 0.0) {
        return Some(percent((100.0 - left).round()));
    }
    let used = read("used").filter(|used| *used >= 0.0)?;
    let total = read("total").unwrap_or(100.0);
    (total >= 0.0).then(|| {
        let total = if total > 0.0 { total } else { 100.0 };
        percent((used / total * 100.0).round())
    })
}

/// One model: its name, the window of five hours and that of the week. The times are in milliseconds.
fn parsed(item: &Value, now: u64) -> Option<(&str, Limit, Option<Limit>)> {
    let name = item["model_name"]
        .as_str()
        .filter(|name| !name.is_empty())?;
    number(&item["start_time"])?;
    let millis = |key: &str| number(&item[key]).filter(|at| *at >= 0.0);
    let seconds = |millis: f64| {
        std::time::Duration::try_from_secs_f64(millis / 1000.0)
            .ok()
            .map(|d| d.as_secs())
    };
    let session = Limit {
        minutes: 300,
        used_percent: used(item, "current_interval_")?,
        resets: seconds(number(&item["end_time"])?),
    };
    let weekly = used(item, "current_weekly_").map(|used_percent| Limit {
        minutes: 10_080,
        used_percent,
        resets: millis("weekly_end_time")
            .filter(|at| *at > 0.0)
            .and_then(seconds)
            .or_else(|| Some(now + seconds(millis("weekly_remains_time")?)?)),
    });
    Some((name, session, weekly))
}

#[cfg(test)]
mod tests {
    use super::super::tests::stand_in;
    use super::*;

    const BODY: &str = r#"{"base_resp":{"status_code":0},"model_remains":[
        {"model_name":"video","current_interval_remaining_percent":1,"start_time":1,"end_time":2},
        {"model_name":"general","current_interval_remaining_percent":"70%","start_time":1,"end_time":9000000,
         "current_weekly_used_percent":5,"weekly_remains_time":60000}]}"#;

    #[test]
    fn a_key_is_used_before_the_cookie_and_an_expired_one_is_named() {
        let service = stand_in(
            "minimax",
            &[
                ("200", BODY),
                ("200", r#"{"base_resp":{"status_code":1004}}"#),
            ],
        );
        let curl = service.curl();
        let mut ask = Ask {
            curl: &curl,
            key: "key",
            cookie: "Cookie: _token=t; minimax_group_id_v2=7",
            group: "",
            models: "",
            mainland: false,
        };
        let reading = read(&ask, 100);
        assert_eq!(
            reading
                .session
                .map(|s| (s.used_percent.to_string(), s.resets)),
            Some(("30".to_owned(), Some(9000)))
        );
        assert_eq!(reading.weekly.and_then(|w| w.resets), Some(160));
        assert!(!service.asked().contains("Cookie"));
        ask.key = "";
        let expired = read(&ask, 100);
        assert_eq!(
            expired.error.as_deref(),
            Some("MiniMax session cookie expired. Replace it in Settings.")
        );
        let asked = service.asked();
        assert!(
            asked.contains("Cookie: _token=t; minimax_group_id_v2=7")
                && asked.contains("X-Group-Id: 7")
        );
        ask.cookie = "other=1";
        assert_eq!(read(&ask, 100).failure, Some(Failure::MissingCredentials));
    }
}
