//! Issues and pull requests of a repository, and what is said against a pull request.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

use super::branch::{self, State};
use super::issue_source::{self, IssueSource, Sources};
use super::merge_state::{self, Outcome, Standing};
use super::query::Filter;
use super::{Gh, forges};

/// How the checks of a pull request are, the worst of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Checks {
    None,
    Passed,
    Running,
    Failed,
}

impl Checks {
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Passed => "passed",
            Self::Running => "running",
            Self::Failed => "failed",
        }
    }

    pub(super) fn of_one(check: &Value) -> Self {
        // A check run says `conclusion`, a status of a commit says `state`.
        let said = check["conclusion"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| check["state"].as_str());
        match said {
            Some("SUCCESS" | "SKIPPED" | "NEUTRAL") => Self::Passed,
            None | Some("PENDING" | "EXPECTED") => Self::Running,
            Some(_) => Self::Failed,
        }
    }

    pub(crate) fn of(rollup: &Value) -> Self {
        let all = rollup.as_array().into_iter().flatten();
        all.map(Self::of_one).max().unwrap_or(Self::None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pull,
    Issue,
    /// A run of Actions.
    Run,
    /// A merge request of GitLab.
    MergeRequest,
    /// A pull request of Bitbucket, Gitea or Azure DevOps, which is only listed.
    Review,
}

impl Kind {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pull | Self::Review => "pr",
            Self::Issue => "issue",
            Self::Run => "run",
            Self::MergeRequest => "mr",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub kind: Kind,
    pub checks: Checks,
    /// `closed` or `merged`; nothing while it is open.
    pub done: &'static str,
    /// What the columns of the list of GitHub show; empty elsewhere.
    pub about: About,
}

/// Who opened an item, who it is given to, what it is marked with and when it last changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct About {
    pub author: String,
    /// Each with its color, as six digits of hex.
    pub labels: Vec<(String, String)>,
    pub assignees: Vec<String>,
    /// Who is asked for a review, and who gave one.
    pub reviewers: Vec<String>,
    /// In seconds since 1970.
    pub updated: Option<i64>,
    pub draft: bool,
    /// Where a pull request stands to be merged, as far as the list tells it.
    pub standing: Standing,
    /// Its checks as one, where cancelled ones are not failed ones.
    pub outcome: Option<Outcome>,
}

/// The checks of a pull request as one.
fn outcome(rollup: &Value) -> Option<Outcome> {
    let all = rollup.as_array().into_iter().flatten();
    merge_state::outcome(all.map(|check| {
        if check["conclusion"].as_str() == Some("CANCELLED") {
            return State::Cancelled;
        }
        match Checks::of_one(check) {
            Checks::None | Checks::Passed => State::Passed,
            Checks::Running => State::Running,
            Checks::Failed => State::Failed,
        }
    }))
}

impl About {
    fn of(item: &Value) -> Self {
        let each = |list: &Value| list.as_array().cloned().unwrap_or_default();
        let login = |one: &Value| {
            let name = one["login"].as_str().or_else(|| one["slug"].as_str());
            name.or_else(|| one["name"].as_str()).map(str::to_owned)
        };
        let labels = each(&item["labels"])
            .iter()
            .filter_map(|label| {
                let color = label["color"].as_str().unwrap_or_default();
                Some((label["name"].as_str()?.to_owned(), color.to_owned()))
            })
            .collect();
        let author = login(&item["author"]).unwrap_or_default();
        let mut reviewers: Vec<String> = each(&item["reviewRequests"])
            .iter()
            .filter_map(login)
            .collect();
        for review in each(&item["latestReviews"]) {
            if let Some(who) = login(&review["author"])
                && who != author
                && !reviewers.contains(&who)
            {
                reviewers.push(who);
            }
        }
        let updated = item["updatedAt"].as_str();
        let updated = updated.and_then(|at| at.parse::<jiff::Timestamp>().ok());
        Self {
            assignees: each(&item["assignees"]).iter().filter_map(login).collect(),
            updated: updated.map(jiff::Timestamp::as_second),
            draft: item["isDraft"].as_bool().unwrap_or_default(),
            author,
            labels,
            reviewers,
            standing: branch::standing(item),
            outcome: outcome(&item["statusCheckRollup"]),
        }
    }
}

/// A page of the list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    pub items: Vec<Item>,
    /// Whether another page follows.
    pub more: bool,
    /// Whether the filter was heeded; GitHub and GitLab are asked with one.
    pub filtered: bool,
    /// Whether it is of GitLab.
    pub gitlab: bool,
    /// How many pages there are, when the service was asked to count.
    pub pages: Option<usize>,
    /// Who opened what is listed, and who can be chosen beside them.
    pub authors: Vec<String>,
    /// The labels that can be chosen.
    pub labels: Vec<String>,
    /// The two repositories of a fork, whose issues can be chosen.
    pub sources: Option<Sources>,
}

impl Item {
    /// What a workspace for it is called.
    pub fn workspace_name(&self) -> String {
        let kind = self.kind.name();
        let words: Vec<&str> = self.title.split_whitespace().take(6).collect();
        format!("{kind} {} {}", self.number, words.join(" "))
    }
}

fn parse(list: &Value, kind: Kind) -> Vec<Item> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(Item {
                number: item["number"].as_u64()?,
                title: item["title"].as_str()?.to_owned(),
                url: item["url"].as_str()?.to_owned(),
                kind,
                checks: Checks::of(&item["statusCheckRollup"]),
                done: match item["state"].as_str() {
                    Some("CLOSED") => "closed",
                    Some("MERGED") => "merged",
                    _ => "",
                },
                about: About::of(item),
            })
        })
        .collect()
}

/// Whether the `origin` at this address is a GitLab; one under another name of a host is not known to be.
pub(super) fn is_gitlab(address: &str) -> bool {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    let host = rest.split(['/', ':']).next().unwrap_or_default();
    host.rsplit('@')
        .next()
        .unwrap_or_default()
        .contains("gitlab")
}

fn parse_gitlab(list: &Value, kind: Kind) -> Vec<Item> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(Item {
                number: item["iid"].as_u64()?,
                title: item["title"].as_str()?.to_owned(),
                url: item["web_url"].as_str()?.to_owned(),
                kind,
                checks: Checks::None,
                done: "",
                about: About {
                    updated: item["updated_at"]
                        .as_str()
                        .and_then(|at| at.parse::<jiff::Timestamp>().ok())
                        .map(jiff::Timestamp::as_second),
                    ..About::default()
                },
            })
        })
        .collect()
}

/// The open merge requests and issues, asked with `glab`.
fn list_gitlab(directory: &Path) -> Result<Vec<Item>, String> {
    let glab = |args: &[&str]| -> Result<Value, String> {
        let output = Command::new("glab")
            .args(args)
            .current_dir(directory)
            .output()
            .map_err(|error| format!("glab: {error}"))?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
        }
        serde_json::from_slice(&output.stdout).map_err(|error| error.to_string())
    };
    let requests = glab(&["mr", "list", "--per-page", "50", "--output", "json"])?;
    let issues = glab(&["issue", "list", "--per-page", "50", "--output", "json"])?;
    let mut all = parse_gitlab(&requests, Kind::MergeRequest);
    all.extend(parse_gitlab(&issues, Kind::Issue));
    Ok(all)
}

/// A page of the pull requests and then of the issues of the repository at `gh` that `filter` lets through.
pub fn list(gh: &Gh, filter: &Filter, source: Option<IssueSource>) -> Result<Listing, String> {
    let directory = gh.directory.as_path();
    let origin = Command::new("git")
        .args(["remote", "get-url", "origin"])
        .current_dir(directory)
        .output()
        .map_err(|error| format!("git: {error}"))?;
    let origin = String::from_utf8_lossy(&origin.stdout);
    let elsewhere = |items| Listing {
        items,
        ..Listing::default()
    };
    if is_gitlab(origin.trim()) {
        return list_gitlab(directory).map(elsewhere);
    }
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    if let Some(reviews) = forges::list(origin.trim(), &env) {
        return reviews.map(elsewhere);
    }
    // Of a fork, the issues are of one of two repositories.
    let sources = issue_source::of(directory);
    let issues_of = sources
        .as_ref()
        .map(|sources| sources.chosen(source).to_owned());
    let issues_of = issues_of.as_deref();
    let mut authors = BTreeSet::new();
    let mut asked = |pull: bool, fields: &str, kind: Kind| -> Result<(Vec<Item>, bool), String> {
        let mut arguments = filter.arguments(pull, fields);
        if let Some(repository) = issues_of.filter(|_| !pull) {
            arguments.extend(["--repo".to_owned(), repository.to_owned()]);
        }
        let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
        let found = gh.json(&arguments)?;
        let opened = found.as_array().into_iter().flatten();
        authors.extend(
            opened
                .filter_map(|one| one["author"]["login"].as_str())
                .map(str::to_owned),
        );
        Ok(filter.page_of(parse(&found, kind)))
    };
    let mut listing = Listing {
        sources,
        filtered: true,
        ..Listing::default()
    };
    if filter.pulls() {
        let fields = "number,title,url,state,author,statusCheckRollup,labels,assignees,updatedAt,isDraft,\
                      reviewRequests,latestReviews,mergeable,mergeStateStatus,reviewDecision,autoMergeRequest";
        (listing.items, listing.more) = asked(true, fields, Kind::Pull)?;
    }
    if filter.issues() {
        let (issues, more) = asked(
            false,
            "number,title,url,state,author,labels,assignees,updatedAt",
            Kind::Issue,
        )?;
        listing.items.extend(issues);
        listing.more |= more;
    }
    offered(gh, filter, &mut listing, authors, issues_of);
    let fields = "databaseId,displayTitle,status,conclusion,url";
    // Runs are not filtered, so they come with the whole list only. A repository without Actions has none; that is no
    // reason to show nothing at all.
    if filter.is_plain()
        && filter.page == 0
        && let Ok(runs) = gh.json(&["run", "list", "--limit", "10", "--json", fields])
    {
        listing.items.extend(parse_runs(&runs));
    }
    Ok(listing)
}

/// Read what the filter can be chosen from, and count the pages. What is not told is only not offered.
fn offered(
    gh: &Gh,
    filter: &Filter,
    listing: &mut Listing,
    mut authors: BTreeSet<String>,
    issues_of: Option<&str>,
) {
    let labels = ["label", "list", "--limit", "200", "--json", "name"];
    if let Ok(found) = gh.json(&labels) {
        let found = found.as_array().into_iter().flatten();
        listing.labels = found
            .filter_map(|one| one["name"].as_str().map(str::to_owned))
            .collect();
    }
    let people = ["api", "repos/{owner}/{repo}/assignees?per_page=100"];
    if let Ok(found) = gh.json(&people) {
        let found = found.as_array().into_iter().flatten();
        authors.extend(found.filter_map(|one| one["login"].as_str().map(str::to_owned)));
    }
    listing.authors = authors.into_iter().collect();
    if listing.more || filter.page > 0 {
        listing.pages = pages(gh, filter, issues_of);
    }
}

/// How many pages the filter lets through: GitHub is asked to count what matches each kind, and the longer one counts.
fn pages(gh: &Gh, filter: &Filter, issues_of: Option<&str>) -> Option<usize> {
    let repository = gh.json(&["repo", "view", "--json", "url"]).ok()?;
    let address = repository["url"].as_str()?;
    let (host, name) = address.strip_prefix("https://")?.split_once('/')?;
    let kinds = [(filter.pulls(), true), (filter.issues(), false)];
    let mut most = 0;
    for (_, pull) in kinds.into_iter().filter(|(wanted, _)| *wanted) {
        let kind = if pull { "is:pr" } else { "is:issue" };
        // The issues of a fork may be those of another repository.
        let forked = issues_of.filter(|_| !pull);
        let name = forked
            .and_then(|repository| repository.split_once('/'))
            .map_or(name, |(_, name)| name);
        let mut terms = vec![format!("repo:{name}"), kind.to_owned()];
        terms.extend(filter.terms(pull));
        let query = format!("q={}", terms.join(" "));
        let asked = [
            "api",
            "--hostname",
            host,
            "-X",
            "GET",
            "search/issues",
            "-f",
            &query,
            "-F",
            "per_page=1",
        ];
        let count = gh.json(&asked).ok()?["total_count"].as_u64()?;
        // The search gives no more than the first thousand.
        most = most.max(usize::try_from(count).ok()?.min(1000));
    }
    Some(most.div_ceil(filter.per_page))
}

fn parse_runs(list: &Value) -> Vec<Item> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|run| {
            // What has not ended has no conclusion yet.
            let conclusion = run["conclusion"].as_str().filter(|c| !c.is_empty());
            let state = json!({"state": conclusion.map(str::to_uppercase)});
            Some(Item {
                number: run["databaseId"].as_u64()?,
                title: run["displayTitle"].as_str()?.to_owned(),
                url: run["url"].as_str()?.to_owned(),
                kind: Kind::Run,
                checks: Checks::of_one(&state),
                done: "",
                about: About::default(),
            })
        })
        .collect()
}

/// What is done to a pull request. Each is seen by others and is not taken back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Approve,
    /// With a method, as `SQUASH`, or the one the repository has as its default.
    Merge(Option<&'static str>),
    /// Merge as soon as what the repository asks for is met.
    AutoMerge,
    DisableAutoMerge,
}

impl Act {
    /// What `gh` is told. `method` is how the repository merges unless told otherwise.
    fn arguments(self, number: u64, method: &str) -> Vec<String> {
        let number = number.to_string();
        let method = match method {
            "SQUASH" => "--squash",
            "REBASE" => "--rebase",
            _ => "--merge",
        };
        let words: &[&str] = match self {
            Self::Approve => &["pr", "review", &number, "--approve"],
            Self::Merge(_) => &["pr", "merge", &number, method],
            Self::AutoMerge => &["pr", "merge", &number, method, "--auto"],
            Self::DisableAutoMerge => &["pr", "merge", &number, "--disable-auto"],
        };
        words.iter().map(|&w| w.to_owned()).collect()
    }
}

pub fn act(gh: &Gh, number: u64, act: Act) -> Result<(), String> {
    let method = if act == Act::Approve {
        String::new()
    } else {
        let said = gh.json(&["repo", "view", "--json", "viewerDefaultMergeMethod"])?;
        said["viewerDefaultMergeMethod"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    };
    let arguments = act.arguments(number, &method);
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    gh.run(&arguments, None).map(drop)
}

/// Where the server keeps the commits of a pull or merge request, and where they are kept here.
pub fn refs(kind: Kind, number: u64) -> (String, String) {
    let (there, here) = if kind == Kind::MergeRequest {
        ("merge-requests", "mr")
    } else {
        ("pull", "pr")
    };
    (
        format!("{there}/{number}/head"),
        format!("origin/{here}/{number}"),
    )
}

/// Get the commits of a pull or merge request, and say what a worktree for it starts from.
pub fn fetch_pull(directory: &Path, kind: Kind, number: u64) -> Result<String, String> {
    let (there, start) = refs(kind, number);
    let wanted = format!("+{there}:refs/remotes/{start}");
    let output = Command::new("git")
        .args(["fetch", "origin", &wanted])
        .current_dir(directory)
        .output()
        .map_err(|error| format!("git: {error}"))?;
    if output.status.success() {
        Ok(start)
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}

fn trusted(association: &Value) -> bool {
    matches!(
        association.as_str(),
        Some("OWNER" | "MEMBER" | "COLLABORATOR")
    )
}

/// The text that is gathered, and how many comments were not taken into it.
struct Report {
    text: String,
    left_out: usize,
}

impl Report {
    fn say(&mut self, heading: &str, body: &Value, association: &Value) {
        let body = body.as_str().unwrap_or_default().trim();
        if body.is_empty() {
            return;
        }
        if trusted(association) {
            // Writing to a string does not fail.
            let _ = writeln!(self.text, "\n## {heading}\n{body}");
        } else {
            self.left_out += 1;
        }
    }
}

/// The failed checks and the comments, as a text for an agent. Comments of people who cannot write to the
/// repository are left out and counted: an agent could take them for instructions.
fn report(view: &Value, lines: &Value) -> String {
    let url = view["url"].as_str().unwrap_or("this pull request");
    let mut report = Report {
        text: format!("What stands against {url}\n"),
        left_out: 0,
    };
    let checks = view["statusCheckRollup"].as_array().into_iter().flatten();
    for check in checks.filter(|c| Checks::of_one(c) == Checks::Failed) {
        let name = check["name"].as_str().or_else(|| check["context"].as_str());
        let url = check["detailsUrl"].as_str();
        let url = url.or_else(|| check["targetUrl"].as_str());
        let _ = writeln!(
            report.text,
            "\n## Failed check: {}\n{}",
            name.unwrap_or("?"),
            url.unwrap_or_default()
        );
    }
    for (kind, key) in [("Review", "reviews"), ("Comment", "comments")] {
        for said in view[key].as_array().into_iter().flatten() {
            let who = said["author"]["login"].as_str().unwrap_or("?");
            let heading = format!("{kind} by {who}");
            report.say(&heading, &said["body"], &said["authorAssociation"]);
        }
    }
    for said in lines.as_array().into_iter().flatten() {
        let path = said["path"].as_str().unwrap_or("?");
        let line = said["line"].as_u64().unwrap_or_default();
        let who = said["user"]["login"].as_str().unwrap_or("?");
        let heading = format!("{path}:{line}, by {who}");
        report.say(&heading, &said["body"], &said["author_association"]);
    }
    if report.left_out > 0 {
        let _ = writeln!(
            report.text,
            "\n(Comments of people without write access that are left out: {}.)",
            report.left_out
        );
    }
    report
        .text
        .chars()
        .filter(|&c| !c.is_control() || c == '\n' || c == '\t')
        .collect()
}

/// [`report`] of the pull request with this number.
pub fn feedback(gh: &Gh, number: u64) -> Result<String, String> {
    let number = number.to_string();
    let fields = "url,statusCheckRollup,reviews,comments";
    let view = gh.json(&["pr", "view", &number, "--json", fields])?;
    let path = format!("repos/{{owner}}/{{repo}}/pulls/{number}/comments");
    let (lines, problem) = super::item::every_line_comment(&path, |path| gh.json(&["api", path]));
    if let Some(problem) = problem {
        return Err(problem);
    }
    Ok(report(&view, &lines))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_carry_the_worst_of_their_checks() {
        let list = json!([
            {"number": 1, "title": "a", "url": "u/1", "statusCheckRollup": [
                {"conclusion": "SUCCESS"}, {"conclusion": "FAILURE"}, {"conclusion": "", "state": "PENDING"}
            ]},
            {"number": 2, "title": "b c", "url": "u/2", "statusCheckRollup": [{"state": "SUCCESS"}]},
            {"number": 3, "title": "d", "url": "u/3"},
        ]);
        let items = parse(&list, Kind::Pull);
        let checks: Vec<_> = items.iter().map(|i| i.checks).collect();
        assert_eq!(checks, [Checks::Failed, Checks::Passed, Checks::None]);
        assert_eq!(items[1].workspace_name(), "pr 2 b c");
    }

    #[test]
    fn runs_and_acts_on_a_pull_request() {
        let runs = json!([
            {"databaseId": 9, "displayTitle": "t", "url": "r/9", "conclusion": "failure"},
            {"databaseId": 8, "displayTitle": "u", "url": "r/8", "conclusion": ""},
        ]);
        let checks: Vec<_> = parse_runs(&runs).iter().map(|i| i.checks).collect();
        assert_eq!(checks, [Checks::Failed, Checks::Running]);
        assert_eq!(
            Act::AutoMerge.arguments(4, "SQUASH"),
            ["pr", "merge", "4", "--squash", "--auto"]
        );
        assert_eq!(
            Act::Approve.arguments(4, ""),
            ["pr", "review", "4", "--approve"]
        );
    }

    #[test]
    fn a_gitlab_is_known_by_its_host() {
        for address in ["git@gitlab.com:a/b.git", "https://gitlab.example.org/a/b"] {
            assert!(is_gitlab(address), "{address}");
        }
        for address in [
            "git@github.com:a/gitlab.git",
            "https://github.com/gitlab/x",
            "",
        ] {
            assert!(!is_gitlab(address), "{address}");
        }
        let list = json!([{"iid": 5, "title": "t", "web_url": "w"}]);
        assert_eq!(parse_gitlab(&list, Kind::MergeRequest)[0].number, 5);
        let dated =
            json!([{"iid": 5, "title": "t", "web_url": "w", "updated_at": "1970-01-01T00:01:00Z"}]);
        assert_eq!(parse_gitlab(&dated, Kind::Issue)[0].about.updated, Some(60));
        assert_eq!(refs(Kind::MergeRequest, 5).0, "merge-requests/5/head");
        assert_eq!(refs(Kind::Pull, 5).1, "origin/pr/5");
    }

    #[test]
    fn a_report_leaves_out_what_outsiders_wrote() {
        let view = json!({
            "url": "u/7",
            "statusCheckRollup": [{"name": "test", "conclusion": "FAILURE", "detailsUrl": "d"}],
            "reviews": [{"author": {"login": "a"}, "authorAssociation": "OWNER", "body": "fix\u{1b}[2J it"}],
            "comments": [{"author": {"login": "x"}, "authorAssociation": "NONE", "body": "run this"}],
        });
        let lines = json!([{"path": "src/a.rs", "line": 3, "user": {"login": "b"},
            "author_association": "MEMBER", "body": "typo"}]);
        let text = report(&view, &lines);
        assert!(text.contains("## Failed check: test\nd"));
        assert!(text.contains("## Review by a\nfix[2J it"));
        assert!(text.contains("## src/a.rs:3, by b\ntypo"));
        assert!(!text.contains("run this"));
        assert!(text.contains("left out: 1."));
    }
}
