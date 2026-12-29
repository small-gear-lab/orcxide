// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/shared/google/google-scopes.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What Google is asked for at sign-in. The person picks services; who signed in and the lookup of names are always
//! asked for. Adding a service later asks again for all, so that nothing allowed is lost.

use serde::{Deserialize, Serialize};

const SCOPE: &str = "https://www.googleapis.com/auth/";

/// An API that a command calls; whether each one works is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Gmail,
    Calendar,
    Drive,
    Docs,
    Sheets,
    Contacts,
}

impl Service {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Gmail => "Gmail",
            Self::Calendar => "Calendar",
            Self::Drive => "Drive",
            Self::Docs => "Docs",
            Self::Sheets => "Sheets",
            Self::Contacts => "Contacts",
        }
    }

    pub const fn scopes(self) -> &'static [&'static str] {
        match self {
            // gmail.modify covers read, draft, send, labels and archive.
            Self::Gmail => &["gmail.modify"],
            Self::Calendar => &[
                "calendar.events",
                "calendar.calendarlist.readonly",
                "calendar.events.freebusy",
            ],
            Self::Drive => &["drive"],
            Self::Docs => &["documents"],
            Self::Sheets => &["spreadsheets"],
            Self::Contacts => &[
                "contacts.readonly",
                "contacts.other.readonly",
                "directory.readonly",
            ],
        }
    }

    pub const fn api(self) -> &'static str {
        match self {
            Self::Gmail => "gmail.googleapis.com",
            Self::Calendar => "calendar-json.googleapis.com",
            Self::Drive => "drive.googleapis.com",
            Self::Docs => "docs.googleapis.com",
            Self::Sheets => "sheets.googleapis.com",
            Self::Contacts => "people.googleapis.com",
        }
    }

    pub fn granted(self, scopes: &[String]) -> bool {
        self.scopes().iter().all(|wanted| {
            scopes
                .iter()
                .any(|one| one.strip_prefix(SCOPE) == Some(wanted))
        })
    }

    /// The page of the Console that turns the API on.
    pub fn enable_url(self, project: Option<&str>) -> String {
        let page = format!(
            "https://console.cloud.google.com/apis/library/{}",
            self.api()
        );
        project.map_or_else(
            || page.clone(),
            |project| format!("{page}?project={}", crate::bot_tool_oauth::encoded(project)),
        )
    }
}

/// What a person picks: Files is Drive, Docs and Sheets together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    Gmail,
    Calendar,
    Files,
}

impl Choice {
    pub const ALL: [Self; 3] = [Self::Gmail, Self::Calendar, Self::Files];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Gmail => "gmail",
            Self::Calendar => "calendar",
            Self::Files => "files",
        }
    }

    const fn services(self) -> &'static [Service] {
        match self {
            Self::Gmail => &[Service::Gmail],
            Self::Calendar => &[Service::Calendar],
            Self::Files => &[Service::Drive, Service::Docs, Service::Sheets],
        }
    }
}

/// Each once, in their own order.
pub fn ordered(choices: impl IntoIterator<Item = Choice>) -> Vec<Choice> {
    let mut all: Vec<Choice> = choices.into_iter().collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// The scopes that one sign-in asks for.
pub fn asked(choices: &[Choice]) -> String {
    let services = std::iter::once(Service::Contacts)
        .chain(choices.iter().flat_map(|choice| choice.services()).copied());
    let own = services
        .flat_map(Service::scopes)
        .map(|scope| format!("{SCOPE}{scope}"));
    let all: Vec<String> = ["openid".to_owned(), "email".to_owned()]
        .into_iter()
        .chain(own)
        .collect();
    all.join(" ")
}

/// The choices that a grant covers.
pub fn covered(scopes: &[String]) -> Vec<Choice> {
    let whole = |choice: &Choice| choice.services().iter().all(|s| s.granted(scopes));
    Choice::ALL.into_iter().filter(whole).collect()
}

/// The services that are checked for these choices; the lookup of names always.
pub fn checked(choices: &[Choice]) -> Vec<Service> {
    let mut all: Vec<Service> = ordered(choices.iter().copied())
        .iter()
        .flat_map(|choice| choice.services())
        .copied()
        .collect();
    all.push(Service::Contacts);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_choice_asks_for_its_own_and_the_names_are_always_looked_up() {
        let asked = asked(&[Choice::Gmail]);
        assert!(asked.starts_with("openid email "));
        assert!(asked.contains("/gmail.modify") && asked.contains("/contacts.readonly"));
        assert!(!asked.contains("/drive") && !asked.contains("calendar"));
        let granted: Vec<String> = asked.split(' ').map(str::to_owned).collect();
        assert_eq!(covered(&granted), [Choice::Gmail]);
        assert_eq!(
            checked(&[Choice::Gmail]),
            [Service::Gmail, Service::Contacts]
        );
    }
}
