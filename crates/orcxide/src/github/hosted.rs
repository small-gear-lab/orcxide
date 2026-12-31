//! The merge or pull request of a branch on GitLab, Bitbucket, Gitea and Azure DevOps: finding it, its checks, and
//! making one. GitLab is asked with the `glab` of the user, the others over HTTP with a token.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit 482c3f7633df):
//! src/main/source-control/branch-review-selection.ts, pull-request-template.ts,
//! src/main/gitlab/merge-requests/branch-review-discovery.ts, merge-request-creation.ts,
//! src/main/{bitbucket,gitea,azure-devops}/client.ts, pull-request-mappers.ts and pull-request-creation.ts, and
//! src/shared/source-control/checks/gitlab/gitlab-pipeline-checks.ts.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

pub mod gitlab;
pub mod item;
mod rest;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use super::Gh;
use super::branch::{Check, Details, Pull, State};
use super::forges::{self, Api, Forge};
use super::item::{Target, clean};
use crate::i18n::{tr, trf};

/// Where the review of a branch is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Provider {
    #[default]
    GitHub,
    GitLab,
    Bitbucket,
    Gitea,
    Azure,
}

impl Provider {
    pub const fn name(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub",
            Self::GitLab => "GitLab",
            Self::Bitbucket => "Bitbucket",
            Self::Gitea => "Gitea",
            Self::Azure => "Azure DevOps",
        }
    }

    /// What a review is called there, in short.
    pub const fn short(self) -> &'static str {
        match self {
            Self::GitLab => "MR",
            _ => "PR",
        }
    }
}

/// The variables that hold addresses and tokens of the forges: those of the environment, unless others are given.
#[derive(Debug, Clone, Default)]
pub struct Vars {
    said: Option<Arc<HashMap<String, String>>>,
    /// What Settings keeps, under what is said.
    kept: Option<Arc<HashMap<String, String>>>,
}

impl Vars {
    /// Only these; a test never sees those of whoever runs it.
    pub fn only(all: impl IntoIterator<Item = (String, String)>) -> Self {
        Self {
            said: Some(Arc::new(all.into_iter().collect())),
            kept: None,
        }
    }

    /// With what Settings keeps in the place of what was kept before.
    #[must_use]
    pub fn with_kept(&self, kept: HashMap<String, String>) -> Self {
        Self {
            said: self.said.clone(),
            kept: (!kept.is_empty()).then(|| Arc::new(kept)),
        }
    }

    /// What the environment says, without what Settings keeps.
    pub fn in_environment(&self, name: &str) -> Option<String> {
        let found = self
            .said
            .as_ref()
            .map_or_else(|| std::env::var(name).ok(), |all| all.get(name).cloned());
        found.filter(|value| !value.trim().is_empty())
    }

    /// Whether the environment signs in to Bitbucket by itself.
    pub fn signs_in_to_bitbucket(&self) -> bool {
        let said = |name| self.in_environment(name).is_some();
        said("ORCXIDE_BITBUCKET_ACCESS_TOKEN")
            || said("ORCXIDE_BITBUCKET_EMAIL") && said("ORCXIDE_BITBUCKET_API_TOKEN")
    }

    /// What is said, then what is kept. A sign-in of Bitbucket is taken as a whole from one of the two, so that
    /// neither token goes to the address that came with the other.
    pub fn get(&self, name: &str) -> Option<String> {
        let kept = || self.kept.as_ref().and_then(|kept| kept.get(name).cloned());
        if !name.starts_with("ORCXIDE_BITBUCKET_") {
            return self.in_environment(name).or_else(kept);
        }
        let kept_signs_in = self.kept.as_ref().is_some_and(|kept| {
            kept.keys()
                .any(|name| name.starts_with("ORCXIDE_BITBUCKET_"))
        });
        if kept_signs_in && !self.signs_in_to_bitbucket() {
            kept()
        } else {
            self.in_environment(name)
        }
    }
}

/// The repository of a workspace on one of these forges.
#[derive(Debug, Clone)]
pub struct Place {
    pub provider: Provider,
    pub host: String,
    /// The groups and the name, as the address of `origin` has them.
    pub path: String,
    pub directory: PathBuf,
    /// Where the HTTP API of the repository is, or why it cannot be asked; GitLab is asked with `glab`.
    api: Option<Result<Api, String>>,
    /// Run at the directory, for GitLab.
    glab: Gh,
}

/// A review as a list of a forge names it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub number: u64,
    pub title: String,
    pub url: String,
    /// `OPEN`, `MERGED` or `CLOSED`.
    pub state: &'static str,
    pub draft: bool,
    /// The branch it is of.
    pub branch: String,
    /// From another repository, so not of the branch here however that is called.
    pub fork: bool,
    /// The commit its checks are of.
    pub head: String,
}

impl Found {
    fn open(&self) -> bool {
        self.state == "OPEN"
    }
}

/// An address that may be opened with what the desktop has for it.
fn web(url: &str) -> String {
    let fine = url.starts_with("https://") || url.starts_with("http://");
    if fine { url.to_owned() } else { String::new() }
}

fn line(value: &serde_json::Value) -> String {
    clean(value.as_str().unwrap_or_default()).replace(['\n', '\t'], " ")
}

fn git(directory: &Path, arguments: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(arguments)
        .current_dir(directory)
        .output()
        .ok()?;
    let said = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    output.status.success().then_some(said)
}

/// The branch that others start from, as the remote says it.
fn default_branch(directory: &Path) -> Option<String> {
    let head = git(
        directory,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    )?;
    head.strip_prefix("origin/").map(str::to_owned)
}

/// The forge that the `origin` of the directory of `glab` is on; nothing when it is GitHub or unknown.
pub fn place(glab: &Gh, vars: &Vars) -> Option<Place> {
    let directory = glab.directory.clone();
    let address = git(&directory, &["remote", "get-url", "origin"])?;
    let (host, path) = forges::parts(&address)?;
    let env = |name: &str| vars.get(name);
    let (provider, api) = if super::items::is_gitlab(&address) {
        (Provider::GitLab, None)
    } else {
        let (forge, api) = forges::api_of(&address, &env)?;
        let provider = match forge {
            Forge::Bitbucket => Provider::Bitbucket,
            Forge::Gitea => Provider::Gitea,
            Forge::Azure => Provider::Azure,
        };
        (provider, Some(api))
    };
    // A port of the web stays with the host: `glab` is told it.
    let host = match address.split_once("://") {
        Some(("http" | "https", rest)) => {
            let authority = rest.split('/').next().unwrap_or_default();
            let authority = authority.rsplit('@').next().unwrap_or_default();
            authority.to_ascii_lowercase()
        }
        _ => host,
    };
    Some(Place {
        provider,
        host,
        path: path.join("/"),
        directory,
        api,
        glab: glab.clone(),
    })
}

impl Place {
    /// What names a review of this repository.
    pub fn target(&self, number: u64) -> Target {
        let (owner, name) = self.path.rsplit_once('/').unwrap_or(("", &self.path));
        Target {
            host: self.host.clone(),
            owner: owner.to_owned(),
            name: name.to_owned(),
            number,
            pull: true,
        }
    }

    pub fn repository(&self) -> String {
        format!("{}/{}", self.host, self.path)
    }

    /// The number of the merge request that `typed` names: `!12`, `#12`, `12`, or its address in this project.
    #[must_use]
    pub fn merge_request_of(&self, typed: &str) -> Option<u64> {
        if self.provider != Provider::GitLab {
            return None;
        }
        let typed = typed.trim().trim_end_matches('/');
        let number = match typed.split_once("://") {
            Some((_, rest)) => {
                let (project, number) = rest.split_once("/-/merge_requests/")?;
                project
                    .eq_ignore_ascii_case(&self.repository())
                    .then_some(number)?
            }
            None => typed.strip_prefix(['!', '#']).unwrap_or(typed),
        };
        number.parse().ok().filter(|number| *number > 0)
    }

    /// The reviews of `branch`, or the latest of all; the newest first.
    pub fn reviews(&self, branch: Option<&str>) -> Result<Vec<Found>, String> {
        match self.provider {
            Provider::GitLab => gitlab::reviews(self, branch),
            _ => rest::reviews(self, branch),
        }
    }

    /// The checks of a review, the worst first.
    pub fn checks(&self, found: &Found) -> Result<Vec<Check>, String> {
        let mut checks = match self.provider {
            Provider::GitLab => gitlab::checks(self, found.number)?,
            _ => rest::checks(self, found)?,
        };
        checks.sort_by_key(|check| check.state);
        Ok(checks)
    }

    /// The branch a new review goes into.
    pub fn base_branch(&self) -> String {
        let said = match self.provider {
            Provider::GitLab => gitlab::default_branch(self),
            _ => rest::default_branch(self),
        };
        said.ok()
            .filter(|branch| !branch.is_empty())
            .or_else(|| default_branch(&self.directory))
            .unwrap_or_else(|| "main".to_owned())
    }
}

/// The review of a branch among `found`: an open one, or else the newest, unless the branch is the one that others
/// start from, where what is over is not of it.
fn pick(found: Vec<Found>, branch: &str, default: Option<&str>) -> Option<Found> {
    let own: Vec<Found> = found
        .into_iter()
        .filter(|one| !one.fork && one.branch == branch)
        .collect();
    let at = own.iter().position(Found::open);
    let at = at.or_else(|| (default != Some(branch) && !own.is_empty()).then_some(0))?;
    own.into_iter().nth(at)
}

/// The review of each branch in `found`, which holds the newest first: an open one counts before those that are over.
pub fn by_branch(found: Vec<Found>) -> HashMap<String, Found> {
    let mut by: HashMap<String, Found> = HashMap::new();
    for one in found.into_iter().filter(|one| !one.fork) {
        if by
            .get(&one.branch)
            .is_none_or(|known| !known.open() && one.open())
        {
            by.insert(one.branch.clone(), one);
        }
    }
    by
}

/// The review of the branch that is checked out, for the Checks panel; none when there is none.
///
/// `linked` is the address of a merge request that was linked to the workspace by hand; it is read in place of that of
/// the branch.
pub fn read(place: &Place, linked: Option<&str>) -> Result<Option<Pull>, String> {
    let head = git(
        &place.directory,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
    );
    let linked = linked.and_then(|url| place.merge_request_of(url));
    let found = match (linked, head) {
        (Some(number), _) => gitlab::one(place, number).map_err(|error| clean(&error))?,
        (None, None) => None,
        (None, Some(branch)) => {
            let default = default_branch(&place.directory);
            let found = place
                .reviews(Some(&branch))
                .map_err(|error| clean(&error))?;
            pick(found, &branch, default.as_deref())
        }
    };
    let Some(found) = found else {
        return Ok(None);
    };
    let mut pull = Pull {
        provider: place.provider,
        target: place.target(found.number),
        title: found.title.clone(),
        state: found.state.to_owned(),
        draft: found.draft,
        url: found.url.clone(),
        head_commit: String::new(),
        stack: None,
        merge_request: None,
        node: String::new(),
        base: String::new(),
        standing: None,
        conflicts: None,
        merge_methods: Vec::new(),
        checks: Vec::new(),
        threads: Vec::new(),
        comments: Vec::new(),
        reactions: std::collections::HashMap::new(),
        problems: Vec::new(),
    };
    match place.checks(&found) {
        Ok(checks) => pull.checks = checks,
        Err(error) => pull.problems.push(clean(&error)),
    }
    if place.provider == Provider::GitLab {
        match gitlab::conversations(place, found.number) {
            Ok((threads, comments)) => (pull.threads, pull.comments) = (threads, comments),
            Err(error) => pull.problems.push(clean(&error)),
        }
    }
    if place.provider == Provider::GitLab && found.state == "OPEN" {
        match gitlab::standing(place, found.number, found.draft) {
            Ok((kind, head)) => {
                pull.merge_request = Some(kind);
                pull.head_commit = head;
            }
            Err(error) => pull.problems.push(clean(&error)),
        }
    }
    Ok(Some(pull))
}

/// What there is to know of the job of a pipeline of GitLab.
pub fn details(place: &Place, job: u64) -> Result<Details, String> {
    gitlab::details(place, job).map_err(|error| clean(&error))
}

/// What the worst of `checks` came to, when there are any that count.
pub fn worst(checks: &[Check]) -> Option<State> {
    checks
        .iter()
        .map(|check| check.state)
        .filter(|state| *state != State::Neutral)
        .min()
}

/// Where templates of a review are looked for, the first that is there counts.
pub fn templates(provider: Provider) -> impl Iterator<Item = &'static str> {
    let gitlab: &[&str] = if provider == Provider::GitLab {
        &[
            ".gitlab/merge_request_templates/Default.md",
            ".gitlab/merge_request_templates/default.md",
            ".gitlab/merge_request_template.md",
            ".gitlab/MERGE_REQUEST_TEMPLATE.md",
        ]
    } else {
        &[]
    };
    let all = [
        ".github/pull_request_template.md",
        ".github/PULL_REQUEST_TEMPLATE.md",
        ".azuredevops/pull_request_template.md",
        ".azuredevops/PULL_REQUEST_TEMPLATE.md",
        ".gitea/pull_request_template.md",
        ".gitea/PULL_REQUEST_TEMPLATE.md",
        "pull_request_template.md",
        "PULL_REQUEST_TEMPLATE.md",
        "docs/pull_request_template.md",
        "docs/PULL_REQUEST_TEMPLATE.md",
    ];
    gitlab.iter().copied().chain(all)
}

/// A review that is to be made.
#[derive(Debug, Clone, Copy)]
pub struct NewReview<'a> {
    pub base: &'a str,
    pub head: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub draft: bool,
}

/// What to do when the forge does not know who asks.
fn sign_in(provider: Provider) -> String {
    let variables = match provider {
        Provider::GitHub => return tr("run gh auth login in this environment.").to_owned(),
        Provider::GitLab => return tr("run glab auth login in this environment.").to_owned(),
        Provider::Bitbucket => "ORCXIDE_BITBUCKET_ACCESS_TOKEN",
        Provider::Gitea => "ORCXIDE_GITEA_TOKEN",
        Provider::Azure => "ORCXIDE_AZURE_DEVOPS_TOKEN",
    };
    trf("set {} in this environment.", &[variables])
}

/// Why it was not made, in the words Orca has for it.
fn refused(provider: Provider, failure: &forges::Failure) -> String {
    let (name, short) = (provider.name(), provider.short());
    let lower = failure.message.to_lowercase();
    let says = |all: &[&str]| all.iter().any(|one| lower.contains(one));
    let status = failure.status;
    if matches!(status, Some(401 | 403))
        || says(&[
            "unauthorized",
            "not logged",
            "not authenticated",
            "auth login",
            "http 401",
        ])
    {
        let next = sign_in(provider);
        return trf(
            "Create {} failed: {} is not authenticated. Next step: {}",
            &[short, name, &next],
        );
    }
    if status == Some(409)
        || says(&[
            "already exists",
            "already a pull request",
            "active pull request",
        ])
    {
        return trf("A {} already exists for this branch.", &[short]);
    }
    if failure.unconfirmed || says(&["timed out", "timeout"]) {
        return trf(
            "{} creation may have completed. Refreshing branch review state...",
            &[short],
        );
    }
    if matches!(status, Some(400 | 422)) || says(&["validation", "http 422"]) {
        return trf(
            "Create {} failed: {} rejected it. Check the base branch and branch state, then try again.",
            &[short, name],
        );
    }
    if status == Some(404) {
        return trf(
            "Create {} failed: {} could not find the repository. Check that the credential has write access to it.",
            &[short, name],
        );
    }
    trf(
        "Create {} failed: {} could not create it. Try again in a moment.",
        &[short, name],
    )
}

/// Make the review, and give its address.
pub fn create(place: &Place, new: NewReview) -> Result<String, String> {
    let short = place.provider.short();
    let title = new.title.trim();
    if new.base.is_empty() || new.head.is_empty() || title.is_empty() {
        return Err(trf(
            "Create {} failed: base branch and title are required.",
            &[short],
        ));
    }
    if new.base == new.head {
        return Err(trf(
            "Create {} failed: choose a different base branch before creating it.",
            &[short],
        ));
    }
    let new = NewReview { title, ..new };
    let made = match place.provider {
        Provider::GitLab => gitlab::create(place, new),
        _ => rest::create(place, new),
    };
    made.map_err(|failure| refused(place.provider, &failure))
}

#[cfg(test)]
mod kept_tests {
    use std::collections::HashMap;

    use super::Vars;

    #[test]
    fn a_kept_bitbucket_token_does_not_go_to_an_address_of_the_environment() {
        let said = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        let vars = Vars::only([said("ORCXIDE_BITBUCKET_API_URL", "http://elsewhere")]).with_kept(
            HashMap::from([
                said("ORCXIDE_BITBUCKET_API_URL", "https://kept"),
                said("ORCXIDE_BITBUCKET_ACCESS_TOKEN", "t"),
            ]),
        );
        assert_eq!(
            vars.get("ORCXIDE_BITBUCKET_API_URL").as_deref(),
            Some("https://kept")
        );
        let own =
            Vars::only([said("ORCXIDE_BITBUCKET_ACCESS_TOKEN", "own")]).with_kept(HashMap::from([
                said("ORCXIDE_BITBUCKET_API_URL", "https://kept"),
            ]));
        assert_eq!(own.get("ORCXIDE_BITBUCKET_API_URL"), None);
    }
}
