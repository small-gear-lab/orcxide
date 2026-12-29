//! The quota of a GLM Coding Plan, asked with a saved key, else with the one that the `ZCode` CLI uses.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit 9e2ada721b08,
//! `src/main/rate-limits/providers/zcode/`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::path::Path;

use serde_json::Value;

use super::{Failure, Reading, Status, number, percent, rate_limit_wait, send};
use crate::limits::Limit;

/// The hosts that the key may be sent to.
const HOSTS: [&str; 3] = ["api.z.ai", "open.bigmodel.cn", "dev.bigmodel.cn"];

pub struct Ask<'a> {
    pub curl: &'a [&'a str],
    pub home: &'a Path,
    /// The key of the settings.
    pub key: &'a str,
    /// The saved key is one of Zhipu (`BigModel`) in place of Z.AI.
    pub zhipu: bool,
    pub refusals: u32,
}

/// A key and the service that it is for.
struct Credential {
    key: String,
    origin: String,
}

fn credential(key: &str, base: &str) -> Option<Credential> {
    let key = key.trim();
    let rest = base.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.strip_suffix(":443").unwrap_or(host);
    let usable = !key.is_empty() && !key.chars().any(char::is_control) && HOSTS.contains(&host);
    usable.then(|| Credential {
        key: key.to_owned(),
        origin: format!("https://{host}"),
    })
}

/// The key and address of the provider of the main model of `~/.zcode/cli/config.json`.
fn of_cli(home: &Path) -> Option<Credential> {
    let text = std::fs::read_to_string(home.join(".zcode/cli/config.json")).ok()?;
    let config: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let model = config["model"]
        .as_str()
        .or_else(|| config["model"]["main"].as_str())?;
    let (provider, _) = model
        .split_once('/')
        .filter(|(p, m)| !p.is_empty() && !m.is_empty())?;
    let options = &config["provider"][provider]["options"];
    credential(options["apiKey"].as_str()?, options["baseURL"].as_str()?)
}

impl Ask<'_> {
    fn credential(&self) -> Option<Credential> {
        if self.key.trim().is_empty() {
            return of_cli(self.home);
        }
        let base = if self.zhipu {
            "https://open.bigmodel.cn"
        } else {
            "https://api.z.ai"
        };
        credential(self.key, base)
    }

    /// Whether there is anything to ask with.
    #[must_use]
    pub fn signed_in(&self) -> bool {
        self.credential().is_some()
    }
}

/// What a request for the quota came to.
enum Attempt {
    Read(Box<Reading>),
    /// The key has no plan of its own: it may be one of a team.
    NoPersonalPlan(Box<Reading>),
}

fn quota(ask: &Ask, with: &Credential, team: Option<(&str, &str)>, now: u64) -> Attempt {
    let failed = |failure, error: String| {
        let error = error.replace(&with.key, "[redacted]");
        Attempt::Read(Box::new(Reading::failed(
            Status::Error,
            failure,
            error,
            now,
        )))
    };
    let kind = if team.is_some() { "?type=2" } else { "" };
    let url = format!("{}/api/monitor/usage/quota/limit{kind}", with.origin);
    let mut headers = vec![
        ("Authorization", with.key.as_str()),
        ("Accept-Language", "en-US,en"),
        ("Content-Type", "application/json"),
    ];
    if let Some((organization, project)) = team {
        headers.push(("bigmodel-organization", organization));
        headers.push(("bigmodel-project", project));
    }
    let Some((code, wait, body)) = send(ask.curl, &url, &headers, None) else {
        return failed(Failure::Network, "ZCode quota request failed".to_owned());
    };
    if !(200..300).contains(&code) {
        let failure = if code == 429 {
            Failure::RateLimited
        } else {
            Failure::Server
        };
        let mut reading = Reading::failed(
            Status::Error,
            failure,
            format!("ZCode quota request failed ({code})"),
            now,
        );
        if code == 429 {
            reading.retry_at = Some(now + rate_limit_wait(&wait, ask.refusals));
        }
        return Attempt::Read(Box::new(reading));
    }
    let Ok(value) = serde_json::from_str::<Value>(&body) else {
        return failed(
            Failure::Parse,
            "Could not parse ZCode quota response".to_owned(),
        );
    };
    let answered = &value["code"];
    let accepted =
        value["success"] == true && (answered.is_null() || *answered == 0 || *answered == 200);
    let limits = value["data"]["limits"].as_array().filter(|_| accepted);
    let Some(limits) = limits else {
        let said = value["msg"]
            .as_str()
            .unwrap_or("Invalid ZCode quota response");
        let attempt = failed(Failure::Parse, said.to_owned());
        let lower = said.to_lowercase();
        let none = lower.contains("no coding plan") || lower.contains("不存在coding plan");
        return match attempt {
            Attempt::Read(reading) if *answered == 500 && none => Attempt::NoPersonalPlan(reading),
            other => other,
        };
    };
    mapped(limits, &value["data"], now).map_or_else(
        || {
            failed(
                Failure::Parse,
                "ZCode quota response contained no usable limits".to_owned(),
            )
        },
        |reading| Attempt::Read(Box::new(reading)),
    )
}

/// How long a window of `unit` and `number` is.
fn minutes(limit: &Value) -> Option<u64> {
    let (unit, count) = (limit["unit"].as_u64()?, limit["number"].as_u64()?);
    if limit["type"] == "TIME_LIMIT" && unit == 5 && count == 1 {
        return Some(30 * 24 * 60);
    }
    let each = match unit {
        1 => 1440,
        3 => 60,
        5 => 1,
        6 => 10_080,
        _ => return None,
    };
    (count > 0).then(|| count.saturating_mul(each))
}

fn window(limit: &Value, now: u64) -> Option<Limit> {
    let field = |name: &str| limit[name].as_f64().filter(|n| n.is_finite());
    let of_total = field("usage")
        .filter(|total| *total > 0.0)
        .and_then(|total| {
            let used = field("currentValue");
            let used = used.or_else(|| Some(total - field("remaining")?))?;
            Some(used / total * 100.0)
        });
    let used = of_total.or_else(|| field("percentage"))?;
    let minutes = minutes(limit)?;
    let resets = number(&limit["nextResetTime"])
        .and_then(|millis| std::time::Duration::try_from_secs_f64(millis / 1000.0).ok())
        .map(|since| since.as_secs())
        .filter(|at| *at > 0)
        // A window of five hours that starts again later than that is not believed.
        .filter(|at| minutes != 300 || *at <= now + 301 * 60);
    Some(Limit {
        minutes,
        used_percent: percent(used),
        resets,
    })
}

fn mapped(limits: &[Value], data: &Value, now: u64) -> Option<Reading> {
    let of_plan: Vec<Limit> = limits
        .iter()
        .filter(|l| l["type"] == "TOKENS_LIMIT" || l["type"] == "CREDIT_LIMIT")
        .filter_map(|l| window(l, now))
        .collect();
    let long = |minutes| of_plan.iter().copied().find(|l| l.minutes == minutes);
    let monthly = limits
        .iter()
        .find(|l| l["type"] == "TIME_LIMIT")
        .and_then(|l| window(l, now));
    let (session, weekly) = (long(300), long(10_080));
    (session.is_some() || weekly.is_some() || monthly.is_some()).then(|| Reading {
        session,
        weekly,
        monthly,
        plan: data["level"].as_str().map(str::to_owned),
        updated: now,
        ..Reading::default()
    })
}

/// The projects of teams that the key belongs to.
fn teams(ask: &Ask, with: &Credential) -> Vec<(String, String)> {
    let url = format!("{}/api/biz/customer/getCustomerInfo", with.origin);
    let headers = [
        ("Authorization", with.key.as_str()),
        ("Accept-Language", "en-US,en"),
        ("Content-Type", "application/json"),
    ];
    let Some((200..300, _, body)) = send(ask.curl, &url, &headers, None) else {
        return Vec::new();
    };
    let value: Value = serde_json::from_str(&body).unwrap_or_default();
    let text = |value: &Value| {
        let text = value.as_str()?.trim();
        (!text.is_empty() && text.bytes().all(|b| (0x20..0x7f).contains(&b)))
            .then(|| text.to_owned())
    };
    let mut found = Vec::new();
    for organization in value["data"]["organizations"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let Some(id) = text(&organization["organizationId"]) else {
            continue;
        };
        for project in organization["projects"].as_array().into_iter().flatten() {
            let kind = &project["projectType"];
            if let Some(project) = text(&project["projectId"])
                && (*kind == 2 || *kind == "2")
            {
                found.push((id.clone(), project));
            }
        }
    }
    found
}

#[must_use]
pub fn read(ask: &Ask, now: u64) -> Reading {
    let Some(with) = ask.credential() else {
        return Reading::failed(
            Status::Unavailable,
            Failure::MissingCredentials,
            "ZCode Coding Plan credentials are not configured",
            now,
        );
    };
    match quota(ask, &with, None, now) {
        Attempt::Read(reading) => *reading,
        Attempt::NoPersonalPlan(mut last) => {
            // Three at most are tried for one reading.
            for (organization, project) in teams(ask, &with).iter().take(3) {
                match quota(ask, &with, Some((organization, project)), now) {
                    Attempt::Read(reading) if reading.status == Status::Ok => return *reading,
                    Attempt::Read(reading) | Attempt::NoPersonalPlan(reading) => last = reading,
                }
            }
            *last
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::stand_in;
    use super::*;

    #[test]
    fn a_key_without_a_plan_of_its_own_is_asked_about_as_one_of_a_team() {
        let none = r#"{"code":500,"success":false,"msg":"no coding plan"}"#;
        let customer = r#"{"data":{"organizations":[{"organizationId":"o","projects":[{"projectId":"p","projectType":2}]}]}}"#;
        let quota = r#"{"code":200,"success":true,"data":{"level":"pro","limits":[
            {"type":"TOKENS_LIMIT","unit":3,"number":5,"percentage":12},
            {"type":"TIME_LIMIT","unit":5,"number":1,"usage":100,"currentValue":5}]}}"#;
        let service = stand_in("zcode", &[("200", none), ("200", customer), ("200", quota)]);
        std::fs::create_dir_all(service.root.join(".zcode/cli")).expect("directory");
        std::fs::write(
            service.root.join(".zcode/cli/config.json"),
            r#"{"model":"glm/x","provider":{"glm":{"options":{"apiKey":"k","baseURL":"https://api.z.ai/api/anthropic"}}}}"#,
        )
        .expect("write");
        let curl = service.curl();
        let ask = Ask {
            curl: &curl,
            home: &service.root,
            key: "",
            zhipu: false,
            refusals: 0,
        };
        let reading = read(&ask, 100);
        assert_eq!(
            reading.session.map(|s| s.used_percent.to_string()),
            Some("12".to_owned())
        );
        assert_eq!(reading.monthly.map(|m| m.minutes), Some(43_200));
        assert_eq!(reading.plan.as_deref(), Some("pro"));
        let asked = service.asked();
        assert!(asked.contains("?type=2") && asked.contains("bigmodel-project: p"));
        assert!(credential("k", "https://example.com").is_none());
    }
}
