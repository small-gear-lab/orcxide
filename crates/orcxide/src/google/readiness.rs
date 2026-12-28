// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-readiness.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! One small, harmless read of each API, so that `google status` can say which services work and what to do about the
//! rest.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Host;
use super::scopes::{Choice, Service, checked};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    Ready,
    /// Not allowed on Google's page; signing in again asks again.
    NeedsPermission,
    /// The API is off in the project of the client.
    ApiDisabled,
    BlockedByAdmin,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Readiness {
    pub service: Service,
    pub state: State,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub enable_url: Option<String>,
}

/// Made-up id: Docs and Sheets have no list within their scopes, and answer 404 once their API is on.
const ABSENT: &str = "orcxide-readiness-check";
const MAX_DETAIL: usize = 200;

/// What a refusal of an API means.
pub fn classify(service: Service, status: u16, body: &Value, project: Option<&str>) -> Readiness {
    let error = &body["error"];
    let entries: Vec<&Value> = ["details", "errors"]
        .iter()
        .flat_map(|name| error[name].as_array().into_iter().flatten())
        .collect();
    let reasons: Vec<&str> = entries
        .iter()
        .filter_map(|entry| entry["reason"].as_str())
        .chain(error["status"].as_str())
        .collect();
    let said: String = error["message"]
        .as_str()
        .map_or_else(|| format!("HTTP {status}"), str::to_owned)
        .chars()
        .take(MAX_DETAIL)
        .collect();
    let has = |names: [&str; 2]| reasons.iter().any(|reason| names.contains(reason));
    let made = |state, detail, enable_url| Readiness {
        service,
        state,
        detail,
        enable_url,
    };
    if has(["SERVICE_DISABLED", "accessNotConfigured"]) {
        let console = |url: &&str| {
            url.starts_with("https://console.developers.google.com/")
                || url.starts_with("https://console.cloud.google.com/")
        };
        let url = entries
            .iter()
            .filter_map(|entry| entry["metadata"]["activationUrl"].as_str())
            .find(console)
            .map_or_else(|| service.enable_url(project), str::to_owned);
        let detail = format!(
            "The {} API is turned off in your Google project.",
            service.label()
        );
        return made(State::ApiDisabled, Some(detail), Some(url));
    }
    if has(["ACCESS_TOKEN_SCOPE_INSUFFICIENT", "insufficientPermissions"]) {
        return made(State::NeedsPermission, None, None);
    }
    let lower = said.to_lowercase();
    let by_admin = [
        "admin",
        "domain policy",
        "not enabled for this user",
        "not enabled for the user",
        "not enabled for this domain",
        "not enabled for the domain",
        "mail service not enabled",
    ];
    if (status == 403 || status == 400) && by_admin.iter().any(|one| lower.contains(one)) {
        return made(State::BlockedByAdmin, Some(said), None);
    }
    made(State::Error, Some(said), None)
}

fn probe(host: &Host, service: Service, token: &str, project: Option<&str>) -> Readiness {
    let ends = &host.ends;
    let (url, absent_is_ready) = match service {
        Service::Gmail => (format!("{}/profile", ends.gmail), false),
        Service::Calendar => (
            format!("{}/users/me/calendarList?maxResults=1", ends.calendar),
            false,
        ),
        Service::Drive => (format!("{}/about?fields=user", ends.drive), false),
        Service::Docs => (format!("{}/{ABSENT}", ends.docs), true),
        Service::Sheets => (format!("{}/{ABSENT}", ends.sheets), true),
        Service::Contacts => (
            format!(
                "{}/people/me/connections?pageSize=1&personFields=names",
                ends.people
            ),
            false,
        ),
    };
    let ready = Readiness {
        service,
        state: State::Ready,
        detail: None,
        enable_url: None,
    };
    match host.bearer_get(&url, token) {
        Ok((status, _)) if (200..300).contains(&status) => ready,
        Ok((400 | 404, _)) if absent_is_ready => ready,
        Ok((status, body)) => classify(service, status, &body, project),
        Err(_) => Readiness {
            state: State::Error,
            detail: Some("Couldn't reach Google.".to_owned()),
            ..ready
        },
    }
}

/// The states of the picked services: one that was not allowed is known without a call.
pub fn check(
    host: &Host,
    token: &str,
    granted: &[String],
    choices: &[Choice],
    project: Option<&str>,
) -> Vec<Readiness> {
    std::thread::scope(|scope| {
        let mut each = Vec::new();
        for service in checked(choices) {
            each.push(scope.spawn(move || {
                if service.granted(granted) {
                    probe(host, service, token, project)
                } else {
                    Readiness {
                        service,
                        state: State::NeedsPermission,
                        detail: None,
                        enable_url: None,
                    }
                }
            }));
        }
        each.into_iter().filter_map(|one| one.join().ok()).collect()
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_refusal_says_what_to_do_about_it() {
        let off = json!({"error": {"message": "off", "details": [
            {"reason": "SERVICE_DISABLED", "metadata": {"activationUrl": "https://evil.example/"}}]}});
        let off = classify(Service::Drive, 403, &off, Some("p-1"));
        assert_eq!(off.state, State::ApiDisabled);
        assert_eq!(
            off.enable_url.as_deref(),
            Some("https://console.cloud.google.com/apis/library/drive.googleapis.com?project=p-1")
        );
        let scope = json!({"error": {"errors": [{"reason": "insufficientPermissions"}]}});
        let scope = classify(Service::Gmail, 403, &scope, None);
        assert_eq!(scope.state, State::NeedsPermission);
        let admin = json!({"error": {"message": "Blocked by your domain admin"}});
        assert_eq!(
            classify(Service::Gmail, 403, &admin, None).state,
            State::BlockedByAdmin
        );
        assert_eq!(
            classify(Service::Gmail, 500, &Value::Null, None).state,
            State::Error
        );
    }
}
