// What is asked about the pull request of a branch, its checks and its conversations follows Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/main/github/client/check/get-pr-check-details.ts
//   src/main/github/client/fetch/pr-review-threads-query.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The pull request of the branch that is checked out, for the Checks panel.

use serde_json::Value;

use super::hosted::Provider;
use super::item::{self, Entry, Target, clean};
use super::{Gh, check_log};
use crate::i18n::tr;

const THREADS: &str = "query($owner: String!, $repo: String!, $pr: Int!) { \
     repository(owner: $owner, name: $repo) { pullRequest(number: $pr) { \
     reviewThreads(first: 100) { pageInfo { hasNextPage } nodes { \
     id isResolved isOutdated path line originalLine \
     comments(first: 100) { pageInfo { hasNextPage } nodes { \
     databaseId author { login } body } } } } } } }";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Failed,
    Running,
    Cancelled,
    /// Skipped, or neither passed nor failed.
    Neutral,
    Passed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub state: State,
    pub url: String,
    /// The job of Actions, or the check run, that there is more to read about.
    pub job: Option<u64>,
    /// The run of Actions that the job is of, which is run again as a whole.
    pub run: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    /// What GitHub resolves it by.
    pub id: String,
    pub resolved: bool,
    pub outdated: bool,
    pub path: String,
    pub line: u64,
    /// The comment an answer goes to.
    pub root: u64,
    /// Who said what, the oldest first.
    pub comments: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pull {
    pub provider: Provider,
    pub target: Target,
    pub title: String,
    pub state: String,
    pub draft: bool,
    pub url: String,
    /// The commit that was read, which a merge is held to.
    pub head_commit: String,
    /// The ways the repository allows to merge, as `gh` names them; empty when that is not known.
    pub merge_methods: Vec<&'static str>,
    /// The worst first.
    pub checks: Vec<Check>,
    pub threads: Vec<Thread>,
    /// What was said about it as a whole.
    pub comments: Vec<Entry>,
    /// What could not be read.
    pub problems: Vec<String>,
}

/// What is known of one check.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Details {
    pub status: String,
    pub title: String,
    pub summary: String,
    pub annotations: Vec<String>,
    pub failed_steps: Vec<String>,
    pub log: Option<String>,
}

fn line(value: &Value) -> String {
    clean(value.as_str().unwrap_or_default()).replace(['\n', '\t'], " ")
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// The number at the end of the address of a job or a check run of this repository.
fn job_of(url: &str, target: &Target) -> Option<u64> {
    let home = format!("https://{}/{}/{}/", target.host, target.owner, target.name);
    let rest = url.strip_prefix(&home)?.split(['?', '#']).next()?;
    let parts: Vec<&str> = rest.split('/').collect();
    match parts.as_slice() {
        ["actions", "runs", _, "job", job] | ["runs", job] => job.parse().ok(),
        _ => None,
    }
}

/// The run of Actions in the address of a job of this repository.
fn run_of(url: &str, target: &Target) -> Option<u64> {
    let home = format!("https://{}/{}/{}/", target.host, target.owner, target.name);
    let rest = url.strip_prefix(&home)?.strip_prefix("actions/runs/")?;
    rest.split(['/', '?', '#']).next()?.parse().ok()
}

fn check(value: &Value, target: &Target) -> Check {
    let named = |one: &str, other: &str| {
        line(if value[one].is_string() {
            &value[one]
        } else {
            &value[other]
        })
    };
    // A check run says `conclusion`, a status of a commit says `state`.
    let said = value["conclusion"]
        .as_str()
        .filter(|said| !said.is_empty())
        .or_else(|| value["state"].as_str());
    let state = match said {
        Some("SUCCESS") => State::Passed,
        None | Some("PENDING" | "EXPECTED") => State::Running,
        Some("CANCELLED") => State::Cancelled,
        Some("NEUTRAL" | "SKIPPED" | "STALE") => State::Neutral,
        Some(_) => State::Failed,
    };
    let url = named("detailsUrl", "targetUrl");
    Check {
        name: named("name", "context"),
        state,
        job: job_of(&url, target),
        run: run_of(&url, target),
        url,
    }
}

fn thread(value: &Value) -> Option<Thread> {
    let comments: Vec<&Value> = list(&value["comments"]["nodes"]).collect();
    Some(Thread {
        id: value["id"].as_str()?.to_owned(),
        resolved: value["isResolved"] == true,
        outdated: value["isOutdated"] == true,
        path: line(&value["path"]),
        line: value["line"]
            .as_u64()
            .or_else(|| value["originalLine"].as_u64())
            .unwrap_or_default(),
        root: comments.first()?["databaseId"].as_u64()?,
        comments: comments
            .iter()
            .map(|said| {
                let body = clean(said["body"].as_str().unwrap_or_default());
                (line(&said["author"]["login"]), body)
            })
            .collect(),
    })
}

/// The threads of the answer, and whether there are more than it holds.
fn threads(answer: &Value) -> (Vec<Thread>, bool) {
    let found = &answer["data"]["repository"]["pullRequest"]["reviewThreads"];
    let more = |value: &Value| value["pageInfo"]["hasNextPage"] == true;
    let cut = more(found) || list(&found["nodes"]).any(|one| more(&one["comments"]));
    (list(&found["nodes"]).filter_map(thread).collect(), cut)
}

/// The pull request at `linked`, or else of the branch that is checked out; none when there is none.
pub fn read(gh: &Gh, linked: Option<&str>) -> Result<Option<Pull>, String> {
    let fields =
        "title,body,state,isDraft,url,author,comments,reviews,statusCheckRollup,headRefOid";
    let mut arguments = vec!["pr", "view"];
    arguments.extend(linked);
    arguments.extend(["--json", fields]);
    let view = match gh.json(&arguments) {
        Ok(view) => view,
        Err(error) if error.contains("no pull requests found") => return Ok(None),
        Err(error) => return Err(clean(&error)),
    };
    let detail = item::viewed(&view);
    let target = Target::of(&detail.url)
        .filter(|target| target.pull)
        .ok_or_else(|| tr("This repository is not on GitHub").to_owned())?;
    let mut checks: Vec<Check> = list(&view["statusCheckRollup"])
        .map(|value| check(value, &target))
        .collect();
    checks.sort_by_key(|check| check.state);
    let mut pull = Pull {
        provider: Provider::GitHub,
        title: detail.title,
        state: detail.state,
        draft: detail.draft,
        url: detail.url,
        head_commit: detail.head_commit,
        merge_methods: Vec::new(),
        checks,
        threads: Vec::new(),
        comments: detail.entries,
        problems: Vec::new(),
        target,
    };
    if pull.state == "OPEN" {
        pull.merge_methods = item::merge_methods(gh, &pull.target);
    }
    pull.comments.retain(|said| !said.body.trim().is_empty());
    pull.comments.sort_by(|a, b| a.when.cmp(&b.when));
    let target = &pull.target;
    let asked = [
        format!("query={THREADS}"),
        format!("owner={}", target.owner),
        format!("repo={}", target.name),
        format!("pr={}", target.number),
    ];
    let [query, owner, repo, number] = asked.each_ref().map(String::as_str);
    let answer = gh.json(&[
        "api",
        "--hostname",
        &target.host,
        "graphql",
        "-f",
        query,
        "-f",
        owner,
        "-f",
        repo,
        "-F",
        number,
    ]);
    match answer {
        Ok(answer) => {
            let (found, cut) = threads(&answer);
            pull.threads = found;
            if cut {
                let said = tr("Showing first 100 comments per source");
                pull.problems.push(said.to_owned());
            }
        }
        Err(error) => pull.problems.push(clean(&error)),
    }
    Ok(Some(pull))
}

/// What there is to know of the check run or the job `job`, and the end of its log when it failed.
pub fn details(gh: &Gh, target: &Target, job: u64) -> Result<Details, String> {
    let api = |path: &str| {
        let path = target.api(path);
        gh.json(&["api", "--hostname", &target.host, &path])
    };
    // A check of an app has a check run; a job of Actions has both.
    let run = api(&format!("check-runs/{job}"));
    let steps = api(&format!("actions/jobs/{job}"));
    if let (Err(error), Err(_)) = (&run, &steps) {
        return Err(clean(error));
    }
    let run = run.unwrap_or_default();
    let steps = steps.unwrap_or_default();
    let said = |key: &str| {
        let found = run[key].as_str().or_else(|| steps[key].as_str());
        found.unwrap_or_default().to_owned()
    };
    let conclusion = said("conclusion");
    let failed = matches!(conclusion.as_str(), "failure" | "timed_out" | "cancelled");
    let mut details = Details {
        status: clean(&if conclusion.is_empty() {
            said("status")
        } else {
            conclusion
        }),
        title: line(&run["output"]["title"]),
        summary: clean(run["output"]["summary"].as_str().unwrap_or_default()),
        failed_steps: list(&steps["steps"])
            .filter(|step| step["conclusion"] == "failure")
            .map(|step| line(&step["name"]))
            .collect(),
        ..Details::default()
    };
    if run["output"]["annotations_count"].as_u64() > Some(0)
        && let Ok(found) = api(&format!("check-runs/{job}/annotations?per_page=20"))
    {
        details.annotations = list(&found)
            .map(|one| {
                let at = one["start_line"].as_u64().unwrap_or_default();
                format!("{}:{at} {}", line(&one["path"]), line(&one["message"]))
            })
            .collect();
    }
    if failed && steps["id"].is_u64() {
        let path = target.api(&format!("actions/jobs/{job}/logs"));
        // A log that has expired leaves the rest to be read.
        let log = gh.run(&["api", "--hostname", &target.host, &path], None);
        details.log = log
            .ok()
            .map(|log| check_log::tail(&String::from_utf8_lossy(&log)));
    }
    Ok(details)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn checks_and_threads_are_read_from_the_answers_of_github() {
        let target = Target::of("https://github.com/o/n/pull/7").expect("a pull request");
        let run = check(
            &json!({"name": "build", "conclusion": "FAILURE",
                    "detailsUrl": "https://github.com/o/n/actions/runs/1/job/22?pr=7"}),
            &target,
        );
        assert_eq!((run.state, run.job), (State::Failed, Some(22)));
        let status = check(
            &json!({"context": "ci", "state": "PENDING",
                    "targetUrl": "https://elsewhere.test/o/n/runs/3"}),
            &target,
        );
        assert_eq!((status.state, status.job), (State::Running, None));
        let answer = json!({"data": {"repository": {"pullRequest": {"reviewThreads": {
            "pageInfo": {"hasNextPage": false},
            "nodes": [{"id": "T1", "isResolved": true, "path": "f", "line": null, "originalLine": 4,
                       "comments": {"nodes": [{"databaseId": 5, "author": {"login": "a"},
                                               "body": "x\u{1b}"}]}}]}}}}});
        let (found, cut) = threads(&answer);
        assert!(!cut && found[0].resolved);
        assert_eq!((found[0].line, found[0].root), (4, 5));
        assert_eq!(found[0].comments, [("a".to_owned(), "x".to_owned())]);
    }
}
