// The pages of Google Cloud that a setup goes through. Ported from Orca (https://github.com/stablyai/orca), commit
// 7873f6ff7:
//   src/shared/google/google-console-setup.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use super::Step;
use crate::bot_tool_oauth::encoded;
use crate::google::scopes::{self, Choice, Service};

/// What a personal app's Branding page gets so that Publish unlocks; Google does not check them before verification.
/// Orca's own pages: orcxide has none of its own yet.
pub const HOME_PAGE: &str = "https://www.onorca.dev";
pub const PRIVACY_POLICY: &str = "https://www.onorca.dev/privacy";
pub const AUTHORIZED_DOMAIN: &str = "onorca.dev";

const CONSOLE: &str = "https://console.cloud.google.com";

/// The page that `step` is done on, in the project once it is known.
pub fn step_url(step: Step, choices: &[Choice], project: Option<&str>) -> Option<String> {
    let path = match step {
        Step::Account | Step::Connect => return None,
        Step::Project => return Some(format!("{CONSOLE}/projectcreate")),
        Step::Apis => return Some(enable_apis_url(choices, project)),
        Step::Branding => "/auth/overview",
        Step::Links => "/auth/branding",
        Step::Publish => "/auth/audience",
        Step::Client => "/auth/clients/create",
    };
    Some(project.map_or_else(
        || format!("{CONSOLE}{path}"),
        |project| format!("{CONSOLE}{path}?project={}", encoded(project)),
    ))
}

/// One link that turns on only the APIs of `choices`; the lookup of names always comes first.
pub fn enable_apis_url(choices: &[Choice], project: Option<&str>) -> String {
    let services = scopes::checked(choices);
    let apis: Vec<&str> = std::iter::once(Service::Contacts)
        .chain(services.into_iter().filter(|s| *s != Service::Contacts))
        .map(Service::api)
        .collect();
    let mut url = format!(
        "{CONSOLE}/apis/enableflow?apiid={}",
        encoded(&apis.join(","))
    );
    if let Some(project) = project {
        url.push_str("&project=");
        url.push_str(&encoded(project));
    }
    url
}

/// `url` opened as the account `email`.
pub fn as_account(url: &str, email: Option<&str>) -> String {
    let Some(email) = email else {
        return url.to_owned();
    };
    let joined = if url.contains('?') { '&' } else { '?' };
    format!("{url}{joined}authuser={}", encoded(email))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_apis_of_the_choices_are_turned_on_after_the_names() {
        assert_eq!(
            enable_apis_url(&[Choice::Files], Some("p-1")),
            "https://console.cloud.google.com/apis/enableflow?apiid=people.googleapis.com%2Cdrive.googleapis.com\
             %2Cdocs.googleapis.com%2Csheets.googleapis.com&project=p-1"
        );
        assert_eq!(
            step_url(Step::Client, &[], Some("p-1")).as_deref(),
            Some("https://console.cloud.google.com/auth/clients/create?project=p-1")
        );
        assert_eq!(
            as_account("https://x/?a=1", Some("me@example.org")),
            "https://x/?a=1&authuser=me%40example.org"
        );
    }
}
