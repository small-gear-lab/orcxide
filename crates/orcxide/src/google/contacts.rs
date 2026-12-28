// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-contacts-read.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A person's address by name, from the contacts of the account, those it has emailed and the company directory.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::api::Api;
use super::mail::read;
use super::scopes::Service;

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Name {
    display_name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Email {
    value: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Organization {
    title: Option<String>,
    name: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Person {
    names: Vec<Name>,
    email_addresses: Vec<Email>,
    organizations: Vec<Organization>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Hit {
    person: Person,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Hits {
    results: Vec<Hit>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Directory {
    people: Vec<Person>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Contacts,
    Other,
    Directory,
}

impl Source {
    pub const fn said(self) -> &'static str {
        match self {
            Self::Contacts => "contacts",
            Self::Other => "emailed before",
            Self::Directory => "company directory",
        }
    }
}

fn url(api: &Api, path: &str, query: &str, mask: &str, sources: &[&str]) -> Result<String, String> {
    let at = format!("{}/{path}", api.host.ends.people);
    let mut url = url::Url::parse(&at).map_err(|error| error.to_string())?;
    url.query_pairs_mut()
        .append_pair("query", query)
        .append_pair("readMask", mask)
        .append_pair("pageSize", "10")
        .extend_pairs(sources.iter().map(|source| ("sources", source)));
    Ok(url.into())
}

fn search(api: &Api, source: Source, query: &str) -> Result<Vec<Person>, String> {
    let get = |path: &str, query: &str, mask: &str, sources: &[&str]| {
        api.get(Service::Contacts, &url(api, path, query, mask, sources)?)
    };
    // Google asks for an empty query first, so that the search sees fresh contacts.
    let hits = |path: &str, mask: &str| -> Result<Vec<Person>, String> {
        get(path, "", "names", &[])?;
        let hits: Hits = read(get(path, query, mask, &[])?)?;
        Ok(hits.results.into_iter().map(|hit| hit.person).collect())
    };
    match source {
        Source::Contacts => hits(
            "people:searchContacts",
            "names,emailAddresses,organizations",
        ),
        Source::Other => hits("otherContacts:search", "names,emailAddresses"),
        Source::Directory => {
            let sources = [
                "DIRECTORY_SOURCE_TYPE_DOMAIN_PROFILE",
                "DIRECTORY_SOURCE_TYPE_DOMAIN_CONTACT",
            ];
            let path = "people:searchDirectoryPeople";
            let found = get(path, query, "names,emailAddresses,organizations", &sources)?;
            Ok(read::<Directory>(found)?.people)
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Contact {
    pub name: String,
    pub emails: Vec<String>,
    pub source: Source,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Skipped {
    pub source: Source,
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct Found {
    pub account: String,
    pub query: String,
    pub people: Vec<Contact>,
    pub skipped: Vec<Skipped>,
}

pub fn find(api: &Api, query: &str) -> Result<Found, String> {
    let wanted = query.trim();
    if wanted.is_empty() {
        return Err("Name someone to look up.".to_owned());
    }
    let sources = [Source::Contacts, Source::Other, Source::Directory];
    let (mut people, mut skipped) = (Vec::new(), Vec::new());
    let mut seen = HashSet::new();
    let mut first_failure = None;
    for source in sources {
        match search(api, source, wanted) {
            // A personal account has no directory; one source that fails never hides the others.
            Err(reason) => {
                first_failure.get_or_insert_with(|| reason.clone());
                skipped.push(Skipped { source, reason });
            }
            Ok(found) => {
                for person in found {
                    let emails: Vec<String> = person
                        .email_addresses
                        .iter()
                        .filter_map(|e| e.value.as_ref().map(|v| v.to_lowercase()))
                        .filter(|email| !email.is_empty() && seen.insert(email.clone()))
                        .collect();
                    let Some(first) = emails.first() else {
                        continue;
                    };
                    let name = person.names.first().and_then(|n| n.display_name.clone());
                    let organization = person.organizations.first();
                    let title = organization.map(|o| {
                        let parts = [o.title.as_deref(), o.name.as_deref()];
                        let parts: Vec<&str> = parts.into_iter().flatten().collect();
                        parts.join(", ")
                    });
                    people.push(Contact {
                        name: name.unwrap_or_else(|| first.clone()),
                        emails,
                        source,
                        title: title.filter(|t| !t.is_empty()),
                    });
                }
            }
        }
    }
    if let Some(reason) = first_failure.filter(|_| skipped.len() == sources.len()) {
        return Err(reason);
    }
    Ok(Found {
        account: api.email.clone(),
        query: wanted.to_owned(),
        people,
        skipped,
    })
}
