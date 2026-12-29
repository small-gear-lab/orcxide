//! The balance of a `DeepSeek` account, asked with an API key.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit 9e2ada721b08,
//! `src/main/rate-limits/providers/deepseek/`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;

use serde_json::Value;

use super::{Balance, Failure, Reading, Status, number, rate_limit_wait, send};

const URL: &str = "https://api.deepseek.com/user/balance";
const INVALID: &str = "DeepSeek returned an invalid balance payload";

pub struct Ask<'a> {
    pub curl: &'a [&'a str],
    /// The key of the settings; empty when there is none.
    pub key: &'a str,
    pub env: &'a dyn Fn(&str) -> Option<String>,
    pub refusals: u32,
}

#[must_use]
pub fn read(ask: &Ask, now: u64) -> Reading {
    let set = Some(ask.key.trim().to_owned()).filter(|key| !key.is_empty());
    let key = set.or_else(|| {
        (ask.env)("DEEPSEEK_API_KEY")
            .map(|key| key.trim().to_owned())
            .filter(|key| !key.is_empty())
    });
    let Some(key) = key else {
        return Reading {
            status: Status::Unavailable,
            failure: Some(Failure::MissingCredentials),
            updated: now,
            ..Reading::default()
        };
    };
    let failed = |failure, error: String| Reading::failed(Status::Error, failure, error, now);
    let bearer = format!("Bearer {key}");
    let headers = [
        ("Authorization", bearer.as_str()),
        ("Accept", "application/json"),
    ];
    let Some((code, wait, body)) = send(ask.curl, URL, &headers, None) else {
        return failed(
            Failure::Network,
            "DeepSeek balance request failed".to_owned(),
        );
    };
    let status = || format!("DeepSeek balance service returned HTTP {code}");
    match code {
        200..300 => balances(&body).map_or_else(
            || failed(Failure::Parse, INVALID.to_owned()),
            |balances| Reading {
                balances,
                updated: now,
                ..Reading::default()
            },
        ),
        401 | 403 => failed(
            Failure::StaleToken,
            "DeepSeek rejected the API key".to_owned(),
        ),
        429 => {
            let mut reading = failed(
                Failure::RateLimited,
                "DeepSeek balance request was rate-limited".to_owned(),
            );
            reading.retry_at = Some(now + rate_limit_wait(&wait, ask.refusals));
            reading
        }
        500.. => failed(Failure::Server, status()),
        _ => failed(Failure::UsageUnavailable, status()),
    }
}

/// The balances, dollars first and yuan next; none when the answer is not what it should be.
fn balances(body: &str) -> Option<Vec<Balance>> {
    let value: Value = serde_json::from_str(body).ok()?;
    let available = value["is_available"].as_bool()?;
    let rows = value["balance_infos"].as_array().filter(|r| r.len() <= 8)?;
    let mut seen = BTreeSet::new();
    let mut balances = Vec::new();
    for row in rows {
        let currency = row["currency"]
            .as_str()
            .filter(|c| c.len() == 3 && c.bytes().all(|b| b.is_ascii_uppercase()))?;
        if !seen.insert(currency) {
            return None;
        }
        balances.push(Balance {
            currency: currency.to_owned(),
            total: number(&row["total_balance"])?,
            granted: number(&row["granted_balance"])?,
            topped_up: number(&row["topped_up_balance"])?,
        });
    }
    if available && balances.is_empty() {
        return None;
    }
    balances.sort_by_key(|b| match b.currency.as_str() {
        "USD" => 0,
        "CNY" => 1,
        _ => 2,
    });
    Some(balances)
}

#[cfg(test)]
mod tests {
    use super::super::tests::stand_in;
    use super::*;

    #[test]
    fn the_balances_are_read_with_the_key() {
        let body = r#"{"is_available":true,"balance_infos":[
            {"currency":"CNY","total_balance":"10.00","granted_balance":"1.00","topped_up_balance":"9.00"},
            {"currency":"USD","total_balance":"2.50","granted_balance":"0","topped_up_balance":"2.50"}]}"#;
        let service = stand_in("deepseek", &[("200", body), ("401", "{}")]);
        let curl = service.curl();
        let env = |name: &str| (name == "DEEPSEEK_API_KEY").then(|| "sk-env".to_owned());
        let mut ask = Ask {
            curl: &curl,
            key: "",
            env: &env,
            refusals: 0,
        };
        let reading = read(&ask, 100);
        assert_eq!(reading.balances[0].currency, "USD");
        assert_eq!(reading.balances[1].topped_up.to_string(), "9");
        assert!(service.asked().contains("Bearer sk-env"));
        ask.key = "sk-set";
        let refused = read(&ask, 100);
        assert_eq!(
            refused.error.as_deref(),
            Some("DeepSeek rejected the API key")
        );
        assert!(service.asked().contains("Bearer sk-set"));
        let none = |_: &str| None;
        let ask = Ask {
            env: &none,
            key: " ",
            ..ask
        };
        assert_eq!(read(&ask, 100).status, Status::Unavailable);
    }
}
