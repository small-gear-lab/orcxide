// What is asked about the pull request of a branch, its checks and its conversations follows Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/main/github/client/check/get-pr-check-details.ts
//   src/main/github/client/fetch/pr-review-threads-query.ts
//   src/main/github/client/detect/repository-merge-metadata.ts
//   src/shared/source-control/checks/provider-check-summary.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The pull request of the branch that is checked out, for the Checks panel.

use orcxide_core::merge_preview::{self, Conflicts};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};

use super::hosted::Provider;
use super::item::{self, Entry, Reaction, Target, clean};
use super::merge_request;
use super::merge_state::{self, Standing};
use super::stack;
use super::{Gh, check_log};
use crate::i18n::tr;

const THREADS: &str = "query($owner: String!, $repo: String!, $pr: Int!, $cursor: String) { \
     repository(owner: $owner, name: $repo) { pullRequest(number: $pr) { \
     reviewThreads(first: 100, after: $cursor) { pageInfo { hasNextPage endCursor } nodes { \
     id isResolved isOutdated path line originalLine startLine originalStartLine \
     comments(first: 100) { pageInfo { hasNextPage endCursor } nodes { \
     id databaseId createdAt url author { __typename login } body isMinimized minimizedReason \
     reactionGroups { content viewerHasReacted reactors { totalCount } } } } } } } } }";

/// The further comments of one thread.
const REPLIES: &str = "query($thread: ID!, $cursor: String) { node(id: $thread) { \
     ... on PullRequestReviewThread { comments(first: 100, after: $cursor) { \
     pageInfo { hasNextPage endCursor } nodes { id databaseId createdAt url author { __typename login } body \
     isMinimized minimizedReason reactionGroups { content viewerHasReacted reactors { totalCount } } } } } } }";

/// What the repository says about merging into a branch.
const MERGING: &str = "query($owner: String!, $repo: String!, $branch: String!, $qualified: String!) { \
     repository(owner: $owner, name: $repo) { viewerDefaultMergeMethod viewerPermission \
     mergeCommitAllowed rebaseMergeAllowed squashMergeAllowed autoMergeAllowed \
     mergeQueue(branch: $branch) { id } ref(qualifiedName: $qualified) { rules(first: 50) { \
     nodes { type parameters { ... on PullRequestParameters { allowedMergeMethods } } } } } } }";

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
    /// The first line of a comment on several; 0 for one line.
    pub start: u64,
    /// The comment an answer goes to.
    pub root: u64,
    /// Who said what, the oldest first.
    pub comments: Vec<(String, String)>,
    /// The page of each of `comments`; empty where the forge is not asked for them.
    pub urls: Vec<String>,
    /// What a reaction to each of `comments` is given to; empty where the forge takes none.
    pub subjects: Vec<String>,
    /// Why those of `comments` that are hidden on GitHub were hidden, by their place in it.
    pub hidden: BTreeMap<usize, String>,
    /// The logins among them that the forge calls bots.
    pub bots: Vec<String>,
    /// When the first and the last of them were written, as the forge writes it, which sorts by time.
    pub when: String,
    pub last: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pull {
    pub provider: Provider,
    pub target: Target,
    pub title: String,
    pub state: String,
    pub draft: bool,
    pub url: String,
    /// What GraphQL names it by; empty for the other forges.
    pub node: String,
    /// The branch it goes into; empty for the other forges.
    pub base: String,
    /// Whether it can be merged; nothing for the other forges.
    pub standing: Option<Standing>,
    /// What conflicts, where it does and `git` here can tell.
    pub conflicts: Option<Conflicts>,
    /// The commit that was read, which a merge is held to.
    pub head_commit: String,
    /// The stack it is in, on github.com.
    pub stack: Option<stack::Stack>,
    /// Of an open merge request of GitLab: whether it can be merged.
    pub merge_request: Option<merge_request::Kind>,
    /// The ways the repository allows to merge, as `gh` names them; empty when that is not known.
    pub merge_methods: Vec<&'static str>,
    /// The worst first.
    pub checks: Vec<Check>,
    pub threads: Vec<Thread>,
    /// What was said about it as a whole.
    pub comments: Vec<Entry>,
    /// The reactions to the comments of the threads and of the whole, by what each is given to.
    pub reactions: HashMap<String, Vec<Reaction>>,
    /// What could not be read.
    pub problems: Vec<String>,
}

/// What a check says of one place of a file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Annotation {
    /// From the root of the repository; empty when it names no file.
    pub path: String,
    /// The line it starts at; 0 when it names none.
    pub line: u64,
    pub level: String,
    pub title: String,
    pub message: String,
    pub raw: String,
}

/// What is known of one check.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Details {
    pub status: String,
    pub title: String,
    pub summary: String,
    /// What the output says beside its summary.
    pub text: String,
    pub annotations: Vec<Annotation>,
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

pub(super) fn check(value: &Value, target: &Target) -> Check {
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
        // A skipped check does not apply, and counts as passed.
        Some("SUCCESS" | "SKIPPED") => State::Passed,
        // One that waits to be let run has not run yet.
        None | Some("PENDING" | "EXPECTED" | "ACTION_REQUIRED") => State::Running,
        Some("CANCELLED") => State::Cancelled,
        Some("FAILURE" | "ERROR" | "STARTUP_FAILURE" | "TIMED_OUT" | "STALE") => State::Failed,
        Some(_) => State::Neutral,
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

/// The reactions to the comments of the threads of an answer, of all threads or of one.
fn reactions_in(answer: &Value) -> HashMap<String, Vec<Reaction>> {
    let data = &answer["data"];
    let threads = list(&data["repository"]["pullRequest"]["reviewThreads"]["nodes"]);
    let nodes: Vec<&Value> = threads
        .chain(std::iter::once(&data["node"]))
        .flat_map(|thread| list(&thread["comments"]["nodes"]))
        .collect();
    item::reactions(&serde_json::json!({"data": {"nodes": nodes}}))
}

fn thread(value: &Value) -> Option<Thread> {
    let comments: Vec<&Value> = list(&value["comments"]["nodes"]).collect();
    // A line that a later commit moved away is named as it was made, start and end alike.
    let (at, start) = value["line"].as_u64().map_or_else(
        || {
            let original = value["originalLine"].as_u64().unwrap_or_default();
            (original, value["originalStartLine"].as_u64())
        },
        |at| (at, value["startLine"].as_u64()),
    );
    Some(Thread {
        id: value["id"].as_str()?.to_owned(),
        resolved: value["isResolved"] == true,
        outdated: value["isOutdated"] == true,
        path: line(&value["path"]),
        line: at,
        start: start.filter(|start| *start != at).unwrap_or_default(),
        root: comments.first()?["databaseId"].as_u64()?,
        hidden: (comments.iter().enumerate())
            .filter(|(_, said)| said["isMinimized"] == true)
            .map(|(at, said)| (at, item::reason(said)))
            .collect(),
        bots: comments
            .iter()
            .filter(|said| said["author"]["__typename"] == "Bot")
            .map(|said| line(&said["author"]["login"]))
            .collect(),
        when: line(&comments.first()?["createdAt"]),
        last: line(&comments.last()?["createdAt"]),
        urls: comments.iter().map(|said| line(&said["url"])).collect(),
        subjects: comments.iter().map(|said| line(&said["id"])).collect(),
        comments: comments
            .iter()
            .map(|said| {
                let body = clean(said["body"].as_str().unwrap_or_default());
                (line(&said["author"]["login"]), body)
            })
            .collect(),
    })
}

/// The cursor of the page after `connection`, if it has one that moves on from those `seen`.
fn next_page(connection: &Value, seen: &mut HashSet<String>) -> Result<Option<String>, ()> {
    if connection["pageInfo"]["hasNextPage"] != true {
        return Ok(None);
    }
    let cursor = connection["pageInfo"]["endCursor"].as_str().ok_or(())?;
    if !seen.insert(cursor.to_owned()) {
        return Err(());
    }
    Ok(Some(cursor.to_owned()))
}

/// Every thread of the pull request with all of its comments, as Orca reads them, and whether some could not be
/// read. `ask` puts a question with its variables to GraphQL.
fn every_thread(
    target: &Target,
    ask: impl Fn(&str, &[(&str, &str)]) -> Result<Value, String>,
) -> Result<(Vec<Thread>, bool), String> {
    let number = target.number.to_string();
    let mut nodes: Vec<Value> = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor: Option<String> = None;
    let mut cut = false;
    loop {
        let mut variables = vec![
            ("owner", target.owner.as_str()),
            ("repo", target.name.as_str()),
            ("pr", number.as_str()),
        ];
        variables.extend(cursor.as_deref().map(|cursor| ("cursor", cursor)));
        let answer = match ask(THREADS, &variables) {
            Ok(answer) => answer,
            // What the first pages hold is still shown.
            Err(_) if !nodes.is_empty() => {
                cut = true;
                break;
            }
            Err(error) => return Err(error),
        };
        let found = &answer["data"]["repository"]["pullRequest"]["reviewThreads"];
        nodes.extend(list(&found["nodes"]).cloned());
        match next_page(found, &mut seen) {
            Ok(Some(next)) => cursor = Some(next),
            Ok(None) => break,
            Err(()) => {
                cut = true;
                break;
            }
        }
    }
    for node in &mut nodes {
        let id = node["id"].as_str().unwrap_or_default().to_owned();
        let mut seen = HashSet::new();
        let mut page = next_page(&node["comments"], &mut seen);
        while let Ok(Some(cursor)) = &page {
            let Ok(answer) = ask(REPLIES, &[("thread", &id), ("cursor", cursor)]) else {
                page = Err(());
                break;
            };
            let found = &answer["data"]["node"]["comments"];
            let more: Vec<Value> = list(&found["nodes"]).cloned().collect();
            if let Some(held) = node["comments"]["nodes"].as_array_mut() {
                held.extend(more);
            }
            page = next_page(found, &mut seen);
        }
        cut |= page.is_err();
    }
    Ok((nodes.iter().filter_map(thread).collect(), cut))
}

/// What `pr view` tells about merging.
pub(super) fn standing(view: &Value) -> Standing {
    let said = |key: &str| line(&view[key]);
    Standing {
        mergeable: said("mergeable"),
        status: said("mergeStateStatus"),
        review_decision: said("reviewDecision"),
        auto_merge: view["autoMergeRequest"].is_object(),
        ..Standing::default()
    }
}

/// What the repository says of merging, into `standing`; the ways to merge, the default first.
fn metadata(answer: &Value, standing: &mut Standing) -> Vec<&'static str> {
    let repository = &answer["data"]["repository"];
    if repository.is_null() {
        return Vec::new();
    }
    let rules: Vec<&Value> = list(&repository["ref"]["rules"]["nodes"]).collect();
    standing.auto_merge_allowed = repository["autoMergeAllowed"].as_bool();
    standing.merge_queue = repository["mergeQueue"].is_object()
        || rules.iter().any(|rule| rule["type"] == "MERGE_QUEUE");
    standing.viewer_can_merge = match repository["viewerPermission"].as_str() {
        Some("ADMIN" | "MAINTAIN" | "WRITE") => Some(true),
        Some("READ" | "TRIAGE") => Some(false),
        _ => None,
    };
    // A method has to pass every rule for pull requests of the branch.
    let allows = |method: &str| {
        rules
            .iter()
            .filter(|rule| rule["type"] == "PULL_REQUEST")
            .filter_map(|rule| rule["parameters"]["allowedMergeMethods"].as_array())
            .all(|allowed| allowed.iter().any(|one| one == method))
    };
    let allowed: Vec<&'static str> = [
        ("MERGE", "mergeCommitAllowed"),
        ("SQUASH", "squashMergeAllowed"),
        ("REBASE", "rebaseMergeAllowed"),
    ]
    .into_iter()
    .filter(|(method, key)| repository[*key] == true && allows(method))
    .map(|(method, _)| method)
    .collect();
    if allowed.is_empty() {
        return Vec::new();
    }
    merge_state::methods(&allowed, repository["viewerDefaultMergeMethod"].as_str())
}

/// What the repository of `target` says of merging into `base`, into `standing`; the ways to merge, the default first.
/// What it did not say stays unknown, and GitHub answers the merge itself.
pub fn merging_into(
    gh: &Gh,
    target: &Target,
    base: &str,
    standing: &mut Standing,
) -> Vec<&'static str> {
    let asked = [
        format!("query={MERGING}"),
        format!("owner={}", target.owner),
        format!("repo={}", target.name),
        format!("branch={base}"),
        format!("qualified=refs/heads/{base}"),
    ];
    let mut arguments = vec!["api", "--hostname", &target.host, "graphql"];
    arguments.extend(asked.iter().flat_map(|one| ["-f", one]));
    metadata(&gh.json(&arguments).unwrap_or_default(), standing)
}

/// The pull request at `linked`, or else of the branch that is checked out; none when there is none.
pub fn read(gh: &Gh, linked: Option<&str>) -> Result<Option<Pull>, String> {
    let fields = "id,title,body,state,isDraft,url,author,comments,reviews,statusCheckRollup,headRefOid,\
         mergeable,mergeStateStatus,reviewDecision,autoMergeRequest,baseRefName,baseRefOid";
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
        node: line(&view["id"]),
        base: line(&view["baseRefName"]),
        standing: Some(standing(&view)),
        conflicts: None,
        head_commit: detail.head_commit,
        stack: None,
        merge_request: None,
        merge_methods: Vec::new(),
        checks,
        threads: Vec::new(),
        comments: detail.entries,
        reactions: HashMap::new(),
        problems: Vec::new(),
        target,
    };
    if pull.state == "OPEN"
        && let Some(standing) = &mut pull.standing
    {
        pull.merge_methods = merging_into(gh, &pull.target, &pull.base, standing);
        pull.stack = stack::read(gh, &pull.target);
        if standing.conflicting() {
            pull.conflicts = merge_preview::conflicts(
                &gh.directory,
                &merge_preview::remote_of(
                    &gh.directory,
                    &pull.target.host,
                    &format!("{}/{}", pull.target.owner, pull.target.name),
                ),
                &pull.base,
                view["baseRefOid"].as_str().unwrap_or_default(),
                &pull.head_commit,
            );
        }
    }
    pull.comments.retain(|said| !said.body.trim().is_empty());
    pull.comments.sort_by(|a, b| a.when.cmp(&b.when));
    pull.reactions = item::reactions_of(gh, &pull.target, &pull.comments);
    let target = &pull.target;
    let found_reactions = RefCell::new(HashMap::new());
    let answer = every_thread(target, |query, variables| {
        let query = format!("query={query}");
        let variables: Vec<(&str, String)> = variables
            .iter()
            .map(|(name, value)| (*name, format!("{name}={value}")))
            .collect();
        let mut arguments = vec!["api", "--hostname", &target.host, "graphql", "-f", &query];
        for (name, variable) in &variables {
            // Only the number is not text.
            arguments.extend([if *name == "pr" { "-F" } else { "-f" }, variable]);
        }
        let answer = gh.json(&arguments);
        if let Ok(answer) = &answer {
            found_reactions.borrow_mut().extend(reactions_in(answer));
        }
        answer
    });
    pull.reactions.extend(found_reactions.into_inner());
    match answer {
        Ok((found, cut)) => {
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
        text: clean(run["output"]["text"].as_str().unwrap_or_default()),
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
            .map(|one| Annotation {
                path: line(&one["path"]),
                line: one["start_line"].as_u64().unwrap_or_default(),
                level: line(&one["annotation_level"]),
                title: line(&one["title"]),
                message: clean(one["message"].as_str().unwrap_or_default()),
                raw: clean(one["raw_details"].as_str().unwrap_or_default()),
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
    fn the_reactions_of_thread_comments_are_read_from_both_questions() {
        let said = |id: &str| {
            serde_json::json!({"comments": {"nodes": [{"id": id, "reactionGroups": [
                {"content": "HEART", "viewerHasReacted": true, "reactors": {"totalCount": 2}}]}]}})
        };
        let all = serde_json::json!({"data": {"repository": {"pullRequest": {"reviewThreads": {
            "nodes": [said("C_1")]}}}}});
        let one = serde_json::json!({"data": {"node": said("C_2")}});
        assert!(reactions_in(&all).contains_key("C_1"));
        assert_eq!(reactions_in(&one)["C_2"][0].count, 2);
    }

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
        let target = Target::of("https://github.com/o/n/pull/7").expect("a pull request");
        let (found, cut) = every_thread(&target, |_, _| Ok(answer.clone())).expect("the threads");
        assert!(!cut && found[0].resolved);
        assert_eq!((found[0].line, found[0].start, found[0].root), (4, 0, 5));
        assert_eq!(found[0].comments, [("a".to_owned(), "x".to_owned())]);
    }

    #[test]
    fn every_page_of_threads_and_of_their_comments_is_read() {
        let said = |id: u64| json!({"databaseId": id, "author": {"login": "a"}, "body": "x"});
        let page = |nodes: Vec<Value>, next: Option<&str>| json!({"pageInfo": {"hasNextPage": next.is_some(), "endCursor": next}, "nodes": nodes});
        let thread =
            |id: &str, comments: Value| json!({"id": id, "path": "f", "comments": comments});
        let threads = |found: Value| json!({"data": {"repository": {"pullRequest": {"reviewThreads": found}}}});
        let target = Target::of("https://github.com/o/n/pull/7").expect("a pull request");
        let ask = |query: &str, variables: &[(&str, &str)]| {
            let cursor = variables.iter().find(|(name, _)| *name == "cursor");
            Ok(
                match (query == REPLIES, cursor.map(|(_, cursor)| *cursor)) {
                    (false, None) => threads(page(
                        vec![thread("T1", page(vec![said(1)], Some("more")))],
                        Some("next"),
                    )),
                    (false, Some("next")) => {
                        threads(page(vec![thread("T2", page(vec![said(3)], None))], None))
                    }
                    (true, Some("more")) => {
                        json!({"data": {"node": {"comments": page(vec![said(2)], None)}}})
                    }
                    _ => return Err("asked again".to_owned()),
                },
            )
        };
        let (found, cut) = every_thread(&target, ask).expect("the threads");
        assert!(!cut);
        assert_eq!(
            found
                .iter()
                .map(|one| one.comments.len())
                .collect::<Vec<_>>(),
            [2, 1]
        );
    }
}
