//! The issues and reviews that a workspace references: what an address of one says, and when two name the same.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 482c3f763:
//! `src/shared/workspace-attachments/workspace-reference-identity.ts`, `src/shared/jira/jira-issue-url.ts` and the
//! address forms of `src/shared/linear/links.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use serde_json::json;
use url::Url;

use crate::details::{Link, LinkSource};

/// `ENG-12`, as Jira and Linear name an issue.
#[must_use]
pub fn is_issue_key(text: &str) -> bool {
    text.rsplit_once('-').is_some_and(|(project, number)| {
        project.starts_with(|c: char| c.is_ascii_alphabetic())
            && project
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !number.is_empty()
            && number.chars().all(|c| c.is_ascii_digit())
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Provider {
    Github,
    Gitlab,
    Gitea,
    Bitbucket,
    AzureDevops,
    Linear,
    Jira,
}

impl Provider {
    const fn name(self) -> &'static str {
        match self {
            Self::Github => "github",
            Self::Gitlab => "gitlab",
            Self::Gitea => "gitea",
            Self::Bitbucket => "bitbucket",
            Self::AzureDevops => "azure-devops",
            Self::Linear => "linear",
            Self::Jira => "jira",
        }
    }

    fn of_public_host(host: &str) -> Option<Self> {
        Some(match host {
            "linear.app" => Self::Linear,
            "github.com" => Self::Github,
            "gitlab.com" => Self::Gitlab,
            "codeberg.org" => Self::Gitea,
            "bitbucket.org" => Self::Bitbucket,
            "dev.azure.com" => Self::AzureDevops,
            _ => return None,
        })
    }
}

struct Parsed {
    provider: Provider,
    link: Link,
}

/// The address without what does not name the thing: the query, the fragment, closing slashes and `www.`.
fn address(input: &str) -> Result<Url, String> {
    let mut url = Url::parse(input.trim())
        .map_err(|_| crate::words::said("Expected a full reference URL (https://…).", &[]))?;
    if !["https", "http"].contains(&url.scheme())
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(crate::words::said(
            "Reference URLs must use HTTP or HTTPS and must not contain credentials.",
            &[],
        ));
    }
    url.set_query(None);
    url.set_fragment(None);
    let path = url.path().trim_end_matches('/').to_owned();
    url.set_path(&path);
    let bare = url.host_str().and_then(|h| h.strip_prefix("www."));
    if let Some(bare) = bare.filter(|bare| Provider::of_public_host(bare).is_some()) {
        let bare = bare.to_owned();
        url.set_host(Some(&bare))
            .map_err(|error| error.to_string())?;
    }
    Ok(url)
}

fn numbered(
    mut url: Url,
    provider: Provider,
    review: bool,
    path: &str,
    number: &str,
) -> Result<Parsed, String> {
    let number = number
        .parse::<u64>()
        .ok()
        .filter(|&n| n > 0)
        .ok_or_else(|| {
            crate::words::said("Reference numbers must be positive safe integers.", &[])
        })?;
    url.set_path(&format!("{path}/{number}"));
    let mark = if review && provider == Provider::Gitlab {
        '!'
    } else {
        '#'
    };
    let source = if review {
        LinkSource::Pull
    } else {
        LinkSource::Issue
    };
    Ok(Parsed {
        provider,
        link: Link {
            source,
            key: format!("{mark}{number}"),
            url: url.into(),
        },
    })
}

fn issue(mut url: Url, provider: Provider, key: String, path: &str) -> Parsed {
    url.set_path(path);
    let source = if provider == Provider::Jira {
        LinkSource::Jira
    } else {
        LinkSource::Linear
    };
    Parsed {
        provider,
        link: Link {
            source,
            key,
            url: url.into(),
        },
    }
}

fn linear(url: &Url, segments: &[&str]) -> Option<Parsed> {
    let ["", organization, "issue", key, ..] = *segments else {
        return None;
    };
    (url.host_str() == Some("linear.app") && is_issue_key(key)).then(|| {
        let key = key.to_ascii_uppercase();
        let path = format!("/{}/issue/{key}", organization.to_ascii_lowercase());
        issue(url.clone(), Provider::Linear, key, &path)
    })
}

/// The key of a Jira issue page and the path that the site is under.
fn jira_route(url: &Url, segments: &[&str]) -> Option<(String, String)> {
    let joined = |parts: &[&str]| parts.join("/");
    let selected = || {
        url.query_pairs()
            .find(|(name, _)| name == "selectedIssue")
            .map(|(_, value)| value.into_owned())
    };
    let key_and_path = match *segments {
        [ref site @ .., "browse", key] => Some((key.to_owned(), joined(site))),
        [ref site @ .., "servicedesk", "customer", "portal", _, key] => {
            Some((key.to_owned(), joined(site)))
        }
        // The navigator: at the root or under one context path; deeper paths are views of a git tree.
        ["", "issues", key] => Some((key.to_owned(), String::new())),
        ["", context, "issues", key] => Some((key.to_owned(), format!("/{context}"))),
        ["", "issues"] => selected().map(|key| (key, String::new())),
        ["", context, "issues"] => selected().map(|key| (key, format!("/{context}"))),
        // Board, list and queue views of Cloud and of Server.
        _ => {
            let start = segments
                .iter()
                .position(|&s| s == "jira" || s == "secure" || s == "projects")?;
            let key = match segments[start..] {
                [.., "projects", _, "issues", key]
                | [.., "projects", _, "queues", "custom", _, key]
                | [.., "projects", _, "queues", "issue", key] => Some(key.to_owned()),
                _ => selected(),
            }?;
            Some((key, joined(&segments[..start])))
        }
    };
    key_and_path.filter(|(key, _)| is_issue_key(key))
}

/// Forges that serve `/owner/repo/pull|pulls|issues/N`.
fn owned(url: &Url, segments: &[&str], hint: Option<Provider>) -> Option<Result<Parsed, String>> {
    let [
        "",
        owner,
        repository,
        kind @ ("pull" | "pulls" | "issues"),
        number,
        ..,
    ] = *segments
    else {
        return None;
    };
    let host = url.host_str()?;
    if host == "linear.app" || host == "gitlab.com" || number.parse::<u64>().is_err() {
        return None;
    }
    let provider = if host == "github.com" || kind == "pull" {
        Some(Provider::Github)
    } else if host == "codeberg.org" || kind == "pulls" {
        Some(Provider::Gitea)
    } else if host == "bitbucket.org" {
        Some(Provider::Bitbucket)
    } else {
        hint
    };
    let provider = provider
        .filter(|p| matches!(p, Provider::Github | Provider::Gitea | Provider::Bitbucket))?;
    if (kind == "pulls" && provider != Provider::Gitea)
        || (kind == "pull" && provider != Provider::Github)
    {
        return Some(Err(crate::words::said(
            "The reference URL does not match its provider.",
            &[],
        )));
    }
    let path = format!("/{owner}/{repository}/{kind}");
    Some(numbered(
        url.clone(),
        provider,
        kind != "issues",
        &path,
        number,
    ))
}

fn route(url: Url, hint: Option<Provider>, input: &str) -> Result<Parsed, String> {
    let path = url.path().to_owned();
    let segments: Vec<&str> = path.split('/').collect();
    if let Some(found) = linear(&url, &segments) {
        return Ok(found);
    }
    // Git hosts, and the file views of Bitbucket Server, also serve `/browse/KEY-1` paths.
    if hint.is_none_or(|h| h == Provider::Jira) && !segments.contains(&"repos") {
        // The query of the address as it was given may say which issue is open.
        let given = Url::parse(input.trim()).map_err(|error| error.to_string())?;
        let parts: Vec<&str> = given.path().trim_end_matches('/').split('/').collect();
        if let Some((key, site)) = jira_route(&given, &parts) {
            let key = key.to_ascii_uppercase();
            let path = format!("{site}/browse/{key}");
            return Ok(issue(url, Provider::Jira, key, &path));
        }
    }
    let host = url.host_str().unwrap_or_default().to_owned();
    let gitlab = segments.windows(3).position(|w| {
        w[0] == "-"
            && matches!(w[1], "merge_requests" | "issues" | "work_items")
            && w[2].parse::<u64>().is_ok()
    });
    if let Some(at) = gitlab.filter(|_| host != "github.com" && host != "linear.app") {
        let review = segments[at + 1] == "merge_requests";
        // `/-/work_items/N` is GitLab's newer route for issues.
        let kind = if review { "merge_requests" } else { "issues" };
        let under = format!("{}/-/{kind}", segments[..at].join("/"));
        return numbered(url, Provider::Gitlab, review, &under, segments[at + 2]);
    }
    let marked = |mark: &str| {
        let at = segments.iter().position(|&s| s == mark)?;
        let number = segments.get(at + 1).copied()?;
        number.parse::<u64>().ok().map(|_| (at, number))
    };
    if let Some((at, number)) =
        marked("pullrequest").filter(|&(at, _)| at > 1 && segments[at - 2] == "_git")
    {
        let under = segments[..=at].join("/");
        return numbered(url, Provider::AzureDevops, true, &under, number);
    }
    if let Some((at, number)) = marked("pull-requests") {
        let server = at >= 4
            && segments[at - 2] == "repos"
            && matches!(segments[at - 4], "projects" | "users");
        if host == "bitbucket.org" || server || hint == Some(Provider::Bitbucket) {
            let under = segments[..=at].join("/");
            return numbered(url, Provider::Bitbucket, true, &under, number);
        }
    }
    owned(&url, &segments, hint).unwrap_or_else(|| {
        Err(
            crate::words::said("Unsupported reference URL. Use a PR, MR or issue URL with an identifiable provider route.", &[]),
        )
    })
}

fn parsed(input: &str, hint: Option<Provider>) -> Result<Parsed, String> {
    let url = address(input)?;
    let known = url.host_str().and_then(Provider::of_public_host);
    let found = route(url, known.or(hint), input)?;
    if [known, hint]
        .into_iter()
        .flatten()
        .any(|expected| expected != found.provider)
    {
        return Err(crate::words::said(
            "The reference URL does not match its provider.",
            &[],
        ));
    }
    Ok(found)
}

/// What the full address of an issue or a review names.
///
/// # Errors
///
/// When it is no such address.
pub fn parse_reference(input: &str) -> Result<Link, String> {
    parsed(input, None).map(|found| found.link)
}

fn host_of(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    let port = url.port().map_or_default(|port| format!(":{port}"));
    Some(format!("{host}{port}"))
}

/// The parts that make two addresses name one thing, or nothing when the address says too little.
fn proven(link: &Link) -> Option<(Provider, &'static str, String, String)> {
    let found = parsed(&link.url, None).ok()?;
    // A merge request was noted with `#` by the list of tasks, and is read here with `!`.
    let number = |key: &str| key.trim_start_matches(['#', '!']).to_owned();
    if found.link.source != link.source || number(&found.link.key) != number(&link.key) {
        return None;
    }
    let url = Url::parse(&found.link.url).ok()?;
    let host = host_of(&url)?;
    // These route without regard to case; what is kept has the case it was given in.
    let path = if matches!(
        found.provider,
        Provider::Github | Provider::Gitlab | Provider::Gitea
    ) {
        url.path().to_lowercase()
    } else {
        url.path().to_owned()
    };
    let kind = match (link.source, found.provider) {
        (LinkSource::Pull, Provider::Gitlab) => "mr",
        (LinkSource::Pull, _) => "pr",
        _ => "issue",
    };
    Some((found.provider, kind, host, path))
}

/// The key of a reference: equal for two that name the same.
#[must_use]
pub fn reference_identity(link: &Link) -> String {
    match proven(link) {
        Some((provider, kind, host, path)) => json!([provider.name(), kind, host, path]),
        None => json!(["legacy", link.source, link.key, link.url]),
    }
    .to_string()
}

/// What `reference find` looks for.
#[derive(Debug, PartialEq, Eq)]
pub enum ReferenceQuery {
    Identity(String),
    /// `/owner/repo/issues/N` on a host of its own says not whether it is GitHub or Gitea.
    Route(String, String),
    Key(String),
}

impl ReferenceQuery {
    /// # Errors
    ///
    /// When `input` is neither the address of an issue or review nor the key of an issue.
    pub fn parse(input: &str) -> Result<Self, String> {
        let value = input.trim();
        if is_issue_key(value) {
            return Ok(Self::Key(value.to_ascii_uppercase()));
        }
        match parse_reference(value) {
            Ok(link) => Ok(Self::Identity(reference_identity(&link))),
            Err(error) => parsed(value, Some(Provider::Github))
                .ok()
                .filter(|found| found.link.source == LinkSource::Issue)
                .and_then(|found| Url::parse(&found.link.url).ok())
                .and_then(|url| Some(Self::Route(host_of(&url)?, url.path().to_lowercase())))
                .ok_or(error),
        }
    }

    #[must_use]
    pub fn matches(&self, link: &Link) -> bool {
        match self {
            Self::Identity(identity) => *identity == reference_identity(link),
            Self::Route(host, path) => proven(link).is_some_and(|(provider, kind, h, p)| {
                matches!(provider, Provider::Github | Provider::Gitea)
                    && kind == "issue"
                    && h == *host
                    && p == *path
            }),
            Self::Key(key) => link.source != LinkSource::Pull && link.key.eq_ignore_ascii_case(key),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ReferenceQuery, parse_reference, reference_identity};
    use crate::details::LinkSource::{self, Issue, Jira, Linear, Pull};

    fn read(input: &str) -> (LinkSource, String, String) {
        let link = parse_reference(input).expect(input);
        (link.source, link.key, link.url)
    }

    #[test]
    fn the_addresses_of_the_services_are_read() {
        for (input, source, key, url) in [
            (
                "https://www.github.com/Acme/Api/pull/5/files?w=1#x",
                Pull,
                "#5",
                "https://github.com/Acme/Api/pull/5",
            ),
            (
                "https://git.example.com/a/b/pulls/3/",
                Pull,
                "#3",
                "https://git.example.com/a/b/pulls/3",
            ),
            (
                "https://gitlab.example.com/g/s/p/-/work_items/7",
                Issue,
                "#7",
                "https://gitlab.example.com/g/s/p/-/issues/7",
            ),
            (
                "https://gitlab.com/g/p/-/merge_requests/8/diffs",
                Pull,
                "!8",
                "https://gitlab.com/g/p/-/merge_requests/8",
            ),
            (
                "https://dev.azure.com/o/p/_git/r/pullrequest/9",
                Pull,
                "#9",
                "https://dev.azure.com/o/p/_git/r/pullrequest/9",
            ),
            (
                "https://bitbucket.org/w/r/pull-requests/2",
                Pull,
                "#2",
                "https://bitbucket.org/w/r/pull-requests/2",
            ),
            (
                "https://linear.app/Acme/issue/sta-12/a-title",
                Linear,
                "STA-12",
                "https://linear.app/acme/issue/STA-12",
            ),
            (
                "https://x.atlassian.net/jira/software/projects/ENG/boards/1?selectedIssue=eng-4",
                Jira,
                "ENG-4",
                "https://x.atlassian.net/browse/ENG-4",
            ),
            (
                "https://jira.example.com/ctx/browse/ENG-5",
                Jira,
                "ENG-5",
                "https://jira.example.com/ctx/browse/ENG-5",
            ),
        ] {
            assert_eq!(read(input), (source, key.to_owned(), url.to_owned()));
        }
        for bad in [
            "ENG-1",
            "ftp://github.com/a/b/pull/1",
            "https://me:pw@github.com/a/b/pull/1",
            "https://github.com/a/b",
            "https://github.com/a/b/pull/0",
            "https://git.example.com/a/b/issues/1",
        ] {
            assert!(parse_reference(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn what_names_the_same_is_one_reference() {
        let link = |input| parse_reference(input).expect("a reference");
        let one = link("https://github.com/Acme/Api/pull/5");
        assert_eq!(
            reference_identity(&one),
            r#"["github","pr","github.com","/acme/api/pull/5"]"#
        );
        let query = |text| ReferenceQuery::parse(text).expect("a query");
        assert!(query("https://github.com/acme/api/pull/5/files").matches(&one));
        assert!(!query("https://github.com/acme/api/pull/6").matches(&one));
        let ticket = link("https://linear.app/acme/issue/STA-12");
        assert!(query("sta-12").matches(&ticket));
        assert!(!query("STA-1").matches(&ticket));
        assert!(ReferenceQuery::parse("12").is_err());
        assert!(matches!(
            query("https://git.example.com/a/b/issues/1"),
            ReferenceQuery::Route(..)
        ));
    }
}
