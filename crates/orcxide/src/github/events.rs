// The events a bot's automation can start on, and their names, follow Orca (https://github.com/stablyai/orca),
// commit 2d3012bf3:
//   src/shared/automation-event-triggers.ts
//   src/cli/automations/automation-event-words.ts
//   src/renderer/src/components/bots/automations/bot-automation-when.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What `gh` answers for the events beyond new issues, new pull requests and failed checks. Orca is told of these by
//! its cloud; here `gh` is asked.

use serde_json::Value;

use super::{Askers, Event, Gh, Trigger};
use crate::i18n::trf;

/// The newest deployments and how each ended.
pub const DEPLOYMENTS: &str = "query=query($owner:String!,$name:String!){repository(owner:$owner,name:$name){url \
     deployments(last:30){nodes{id environment latestStatus{state}}}}}";

/// The open pull requests and their last commit.
pub const PUSHES: &str = "query=query($owner:String!,$name:String!){repository(owner:$owner,name:$name){\
     pullRequests(states:OPEN,first:50,orderBy:{field:UPDATED_AT,direction:DESC}){nodes{url title body createdAt \
     headRefOid isCrossRepository author{login} commits(last:1){nodes{commit{committedDate author{user{login}}}}}}}}}";

/// The kinds of alerts of GitHub. What each holds is not read, only its address: one of a leaked secret holds it.
const ALERTS: [&str; 3] = [
    "repos/{owner}/{repo}/dependabot/alerts?state=open&per_page=50",
    "repos/{owner}/{repo}/code-scanning/alerts?state=open&per_page=50",
    "repos/{owner}/{repo}/secret-scanning/alerts?state=open&per_page=50",
];

/// The title and body of an issue, a pull request or a comment.
pub(super) fn text_of(item: &Value) -> String {
    let part = |name: &str| item[name].as_str().unwrap_or_default();
    format!("{}\n{}", part("title"), part("body"))
}

fn trusted(association: &Value) -> bool {
    matches!(
        association.as_str(),
        Some("OWNER" | "MEMBER" | "COLLABORATOR")
    )
}

fn event(key: String, url: &str, text: String) -> Event {
    Event {
        key,
        url: url.to_owned(),
        text,
        label: None,
        projects: Vec::new(),
    }
}

pub(super) fn of(trigger: Trigger, answer: &str, askers: Askers) -> Result<Vec<Event>, String> {
    let answer: Value = serde_json::from_str(answer).map_err(|error| error.to_string())?;
    if trigger == Trigger::DeployFinished {
        return Ok(deployments(&answer));
    }
    if trigger == Trigger::PrPushed {
        return Ok(pushes(&answer, askers));
    }
    if trigger == Trigger::WorkflowFinished {
        return Ok(workflow_runs(&answer, askers));
    }
    let list = answer.as_array();
    let list = list.ok_or_else(|| trf("the answer has no {}", &["list"]))?;
    Ok(list
        .iter()
        .flat_map(|item| one(trigger, item, askers))
        .collect())
}

fn one(trigger: Trigger, item: &Value, askers: Askers) -> Vec<Event> {
    match trigger {
        Trigger::Merged | Trigger::PrClosed => {
            let merged = !item["merged_at"].is_null();
            let Some(url) = item["html_url"].as_str() else {
                return Vec::new();
            };
            // The list does not say who merged or closed it: the one who opened it is asked about.
            let counts = askers.counts(
                item["user"]["login"].as_str(),
                trusted(&item["author_association"]),
            );
            let wanted = merged == (trigger == Trigger::Merged);
            (wanted && counts)
                .then(|| event(url.to_owned(), url, text_of(item)))
                .into_iter()
                .collect()
        }
        Trigger::IssueClosed => {
            let Some(url) = item["html_url"].as_str() else {
                return Vec::new();
            };
            let counts = askers.counts(
                item["user"]["login"].as_str(),
                trusted(&item["author_association"]),
            );
            (item["pull_request"].is_null() && counts)
                .then(|| event(url.to_owned(), url, text_of(item)))
                .into_iter()
                .collect()
        }
        Trigger::Comment | Trigger::ReviewComment => {
            let Some(url) = item["html_url"].as_str() else {
                return Vec::new();
            };
            let body = item["body"].as_str().unwrap_or_default();
            let counts = askers.counts(
                item["user"]["login"].as_str(),
                trusted(&item["author_association"]),
            );
            // What a bot posted never starts one: it would answer itself.
            (counts && !body.contains(orcxide_core::GITHUB_REPLY_MARK))
                .then(|| event(url.to_owned(), url, body.to_owned()))
                .into_iter()
                .collect()
        }
        Trigger::Review => reviews(item, askers),
        Trigger::ChecksPassed => passed_checks(item, askers),
        Trigger::Labeled => labeled(item, askers),
        Trigger::Mentioned => mentioned(item, askers),
        Trigger::ReviewRequested | Trigger::Assigned | Trigger::PrReady => {
            asked_of(trigger, item, askers)
        }
        Trigger::Conflicted => conflicted(item, askers),
        Trigger::ChecksFinished => finished_checks(item, askers),
        _ => Vec::new(),
    }
}

/// Whether `body` names `login` with an `@`, as a whole name.
fn names(body: &str, login: &str) -> bool {
    let body = body.to_ascii_lowercase();
    let at = format!("@{}", login.to_ascii_lowercase());
    body.match_indices(&at).any(|(from, _)| {
        let after = body[from + at.len()..].chars().next();
        after.is_none_or(|c| !c.is_ascii_alphanumeric() && c != '-')
    })
}

fn mentioned(item: &Value, askers: Askers) -> Vec<Event> {
    let (Some(url), Some(own)) = (item["html_url"].as_str(), askers.own) else {
        return Vec::new();
    };
    let body = item["body"].as_str().unwrap_or_default();
    let counts = askers.counts(
        item["user"]["login"].as_str(),
        trusted(&item["author_association"]),
    );
    (counts && names(body, own) && !body.contains(orcxide_core::GITHUB_REPLY_MARK))
        .then(|| event(url.to_owned(), url, body.to_owned()))
        .into_iter()
        .collect()
}

/// A review requested of the owner, an issue or pull request assigned to them, or one that was marked ready, out of
/// the events of the issues. Only who can triage the repository, and the author, can do these.
fn asked_of(trigger: Trigger, item: &Value, askers: Askers) -> Vec<Event> {
    let (kind, by, of) = match trigger {
        Trigger::ReviewRequested => ("review_requested", "review_requester", "requested_reviewer"),
        Trigger::Assigned => ("assigned", "assigner", "assignee"),
        _ => ("ready_for_review", "actor", ""),
    };
    let (Some(url), Some(id)) = (item["issue"]["html_url"].as_str(), item["id"].as_u64()) else {
        return Vec::new();
    };
    let of_owner = of.is_empty()
        || askers.own.is_some_and(|own| {
            item[of]["login"]
                .as_str()
                .is_some_and(|login| login.eq_ignore_ascii_case(own))
        });
    let counts = askers.counts(item[by]["login"].as_str(), true);
    (item["event"] == kind && of_owner && counts)
        .then(|| event(format!("{kind}@{id}"), url, text_of(&item["issue"])))
        .into_iter()
        .collect()
}

/// The state of a pull request that cannot be merged, once for each head.
fn conflicted(item: &Value, askers: Askers) -> Vec<Event> {
    state_of(item, askers, item["mergeable"] == "CONFLICTING", "conflict")
}

fn finished_checks(item: &Value, askers: Askers) -> Vec<Event> {
    let checks = item["statusCheckRollup"].as_array();
    let finished = |check: &Value| {
        check["status"].as_str().is_none_or(|s| s == "COMPLETED")
            && !matches!(check["state"].as_str(), Some("PENDING" | "EXPECTED"))
    };
    let done = checks.is_some_and(|checks| !checks.is_empty() && checks.iter().all(finished));
    state_of(item, askers, done, "finished")
}

/// Nobody does a pull request's state: it counts for one of this repository, whoever opened it.
fn state_of(item: &Value, askers: Askers, holds: bool, what: &str) -> Vec<Event> {
    let (Some(url), Some(head)) = (item["url"].as_str(), item["headRefOid"].as_str()) else {
        return Vec::new();
    };
    let counts = askers.counts(
        item["author"]["login"].as_str(),
        item["isCrossRepository"] == false,
    );
    (holds && counts)
        .then(|| event(format!("{url}@{head}@{what}"), url, text_of(item)))
        .into_iter()
        .collect()
}

fn reviews(item: &Value, askers: Askers) -> Vec<Event> {
    let Some(url) = item["url"].as_str() else {
        return Vec::new();
    };
    let reviews = item["latestReviews"].as_array().into_iter().flatten();
    reviews
        .filter(|review| review["state"] != "PENDING")
        .filter(|review| {
            askers.counts(
                review["author"]["login"].as_str(),
                trusted(&review["authorAssociation"]),
            )
        })
        .filter_map(|review| {
            let at = review["submittedAt"].as_str()?;
            let by = review["author"]["login"].as_str().unwrap_or_default();
            let body = review["body"].as_str().unwrap_or_default();
            Some(event(format!("{url}@{by}@{at}"), url, body.to_owned()))
        })
        .collect()
}

fn passed_checks(item: &Value, askers: Askers) -> Vec<Event> {
    let checks = item["statusCheckRollup"].as_array();
    let checks = checks.map_or(&[][..], Vec::as_slice);
    let passed = |check: &Value| {
        matches!(
            check["conclusion"]
                .as_str()
                .filter(|c| !c.is_empty())
                .or_else(|| check["state"].as_str()),
            Some("SUCCESS" | "SKIPPED" | "NEUTRAL")
        )
    };
    let (Some(url), Some(head)) = (item["url"].as_str(), item["headRefOid"].as_str()) else {
        return Vec::new();
    };
    let counts = askers.counts(
        item["author"]["login"].as_str(),
        item["isCrossRepository"] == false,
    );
    (!checks.is_empty() && checks.iter().all(passed) && counts)
        .then(|| event(format!("{url}@{head}"), url, text_of(item)))
        .into_iter()
        .collect()
}

fn labeled(item: &Value, askers: Askers) -> Vec<Event> {
    let (Some(url), Some(id), Some(label)) = (
        item["issue"]["html_url"].as_str(),
        item["id"].as_u64(),
        item["label"]["name"].as_str(),
    ) else {
        return Vec::new();
    };
    // Only who can triage the repository can label.
    let counts = askers.counts(item["actor"]["login"].as_str(), true);
    (item["event"] == "labeled" && counts)
        .then(|| Event {
            label: Some(label.to_owned()),
            ..event(format!("labeled@{id}"), url, text_of(&item["issue"]))
        })
        .into_iter()
        .collect()
}

fn deployments(answer: &Value) -> Vec<Event> {
    let repository = &answer["data"]["repository"];
    let Some(url) = repository["url"].as_str() else {
        return Vec::new();
    };
    let page = format!("{url}/deployments");
    let nodes = repository["deployments"]["nodes"].as_array();
    nodes
        .into_iter()
        .flatten()
        .filter_map(|node| {
            let state = node["latestStatus"]["state"].as_str()?;
            if !matches!(state, "SUCCESS" | "FAILURE" | "ERROR") {
                return None;
            }
            let id = node["id"].as_str()?;
            let environment = node["environment"].as_str().unwrap_or_default();
            Some(event(
                format!("deploy@{id}@{state}"),
                &page,
                format!("{environment}\n{}", state.to_ascii_lowercase()),
            ))
        })
        .collect()
}

/// The pull requests whose head was committed after they were opened, by who committed it.
fn pushes(answer: &Value, askers: Askers) -> Vec<Event> {
    let nodes = answer["data"]["repository"]["pullRequests"]["nodes"].as_array();
    let pushed = |item: &Value| {
        let (url, head) = (item["url"].as_str()?, item["headRefOid"].as_str()?);
        let commit = &item["commits"]["nodes"][0]["commit"];
        // Both are written the same way, so they compare as text.
        if commit["committedDate"].as_str()? <= item["createdAt"].as_str()? {
            return None;
        }
        let by = commit["author"]["user"]["login"].as_str();
        let by = by.or_else(|| item["author"]["login"].as_str());
        askers
            .counts(by, item["isCrossRepository"] == false)
            .then(|| event(format!("{url}@{head}@pushed"), url, text_of(item)))
    };
    nodes.into_iter().flatten().filter_map(pushed).collect()
}

/// The runs of GitHub Actions that are over, each attempt once.
fn workflow_runs(answer: &Value, askers: Askers) -> Vec<Event> {
    let runs = answer["workflow_runs"].as_array();
    let run = |item: &Value| {
        let (url, id) = (item["html_url"].as_str()?, item["id"].as_u64()?);
        let ours = item["head_repository"]["full_name"] == item["repository"]["full_name"];
        let part = |name: &str| item[name].as_str().unwrap_or_default();
        let text = format!(
            "{}\n{}\n{}",
            part("name"),
            part("display_title"),
            part("conclusion")
        );
        let attempt = item["run_attempt"].as_u64().unwrap_or(1);
        askers
            .counts(item["actor"]["login"].as_str(), ours)
            .then(|| event(format!("run@{id}@{attempt}"), url, text))
    };
    runs.into_iter().flatten().filter_map(run).collect()
}

/// The open alerts of every kind that the repository has turned on.
pub(super) fn alerts(gh: &Gh) -> Result<Vec<Event>, String> {
    let mut found = Vec::new();
    let mut refused = Vec::new();
    for question in ALERTS {
        match gh.json(&["api", question]) {
            Ok(answer) => {
                found.extend(answer.as_array().into_iter().flatten().filter_map(|alert| {
                    let url = alert["html_url"].as_str()?;
                    Some(event(url.to_owned(), url, String::new()))
                }));
            }
            Err(error) => refused.push(error),
        }
    }
    // With none of them answered nothing is known: saying "no alerts" would make the old ones new later.
    if refused.len() == ALERTS.len() {
        return Err(refused.remove(0));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::super::{Only, events};
    use super::*;

    fn keys(trigger: Trigger, answer: &str, own: Option<&str>) -> Vec<String> {
        let askers = Askers {
            own,
            ..Askers::default()
        };
        let found = events(trigger, answer, askers).expect("json");
        found.into_iter().map(|event| event.key).collect()
    }

    #[test]
    fn every_trigger_has_a_name_and_is_found_by_both_names() {
        for (trigger, ours, orca, words) in Trigger::ALL {
            assert_eq!(Trigger::named(ours), Some(trigger));
            assert_eq!(Trigger::named(orca), Some(trigger));
            assert_eq!(trigger.name(), ours);
            assert_ne!(words, "");
            let stored = serde_json::to_string(&trigger).expect("kept");
            assert_eq!(serde_json::from_str::<Trigger>(&stored).ok(), Some(trigger));
        }
    }

    #[test]
    fn merged_and_closed_ones_are_told_apart_and_strangers_do_not_count() {
        let pulls = r#"[
            {"html_url":"p/1","merged_at":"x","author_association":"MEMBER","user":{"login":"kim"}},
            {"html_url":"p/2","merged_at":null,"author_association":"OWNER","user":{"login":"me"}},
            {"html_url":"p/3","merged_at":"x","author_association":"NONE","user":{"login":"eve"}}
        ]"#;
        assert_eq!(keys(Trigger::Merged, pulls, Some("me")), ["p/1"]);
        // A close by the owner counts: only what the bot would do itself is left out.
        assert_eq!(keys(Trigger::PrClosed, pulls, None), ["p/2"]);
        let issues = r#"[
            {"html_url":"i/1","author_association":"OWNER","user":{"login":"me"}},
            {"html_url":"p/1","author_association":"OWNER","user":{"login":"me"},"pull_request":{}}
        ]"#;
        assert_eq!(keys(Trigger::IssueClosed, issues, None), ["i/1"]);
    }

    #[test]
    fn comments_and_reviews_of_the_owner_and_of_bots_start_nothing() {
        let comments = format!(
            r#"[
            {{"html_url":"c/1","author_association":"MEMBER","user":{{"login":"kim"}},"body":"go"}},
            {{"html_url":"c/2","author_association":"OWNER","user":{{"login":"Me"}},"body":"x"}},
            {{"html_url":"c/3","author_association":"MEMBER","user":{{"login":"kim"}},"body":"done {}"}},
            {{"html_url":"c/4","author_association":"NONE","user":{{"login":"eve"}},"body":"x"}}
        ]"#,
            orcxide_core::GITHUB_REPLY_MARK
        );
        assert_eq!(keys(Trigger::Comment, &comments, Some("me")), ["c/1"]);
        assert_eq!(keys(Trigger::ReviewComment, &comments, Some("me")), ["c/1"]);
        let reviews = r#"[{"url":"p/1","latestReviews":[
            {"state":"APPROVED","authorAssociation":"MEMBER","author":{"login":"kim"},"submittedAt":"t1"},
            {"state":"COMMENTED","authorAssociation":"OWNER","author":{"login":"me"},"submittedAt":"t2"},
            {"state":"PENDING","authorAssociation":"MEMBER","author":{"login":"al"},"submittedAt":null}
        ]}]"#;
        assert_eq!(keys(Trigger::Review, reviews, Some("me")), ["p/1@kim@t1"]);
    }

    #[test]
    fn what_is_asked_of_the_owner_is_told_apart_from_what_is_asked_of_others() {
        let comments = r#"[
            {"html_url":"c/1","author_association":"MEMBER","user":{"login":"kim"},"body":"see @Me."},
            {"html_url":"c/2","author_association":"MEMBER","user":{"login":"kim"},"body":"@mee and @me-too"},
            {"html_url":"c/3","author_association":"NONE","user":{"login":"eve"},"body":"@me"},
            {"html_url":"c/4","author_association":"OWNER","user":{"login":"me"},"body":"@me"}
        ]"#;
        assert_eq!(keys(Trigger::Mentioned, comments, Some("me")), ["c/1"]);
        assert_eq!(
            keys(Trigger::Mentioned, comments, None),
            Vec::<String>::new()
        );
        let events = r#"[
            {"id":1,"event":"review_requested","review_requester":{"login":"kim"},
             "requested_reviewer":{"login":"Me"},"issue":{"html_url":"p/1"}},
            {"id":2,"event":"review_requested","review_requester":{"login":"kim"},
             "requested_reviewer":{"login":"al"},"issue":{"html_url":"p/2"}},
            {"id":3,"event":"assigned","assigner":{"login":"kim"},"assignee":{"login":"me"},
             "issue":{"html_url":"i/3"}},
            {"id":4,"event":"assigned","assigner":{"login":"me"},"assignee":{"login":"me"},
             "issue":{"html_url":"i/4"}},
            {"id":5,"event":"ready_for_review","actor":{"login":"kim"},"issue":{"html_url":"p/5"}}
        ]"#;
        let of = |trigger| keys(trigger, events, Some("me"));
        assert_eq!(of(Trigger::ReviewRequested), ["review_requested@1"]);
        assert_eq!(of(Trigger::Assigned), ["assigned@3"]);
        assert_eq!(of(Trigger::PrReady), ["ready_for_review@5"]);
    }

    #[test]
    fn conflicts_and_finished_checks_are_told_once_for_each_head() {
        let pulls = r#"[
            {"url":"p/1","headRefOid":"a","isCrossRepository":false,"mergeable":"CONFLICTING",
             "statusCheckRollup":[{"status":"COMPLETED","conclusion":"FAILURE"},{"state":"SUCCESS"}]},
            {"url":"p/2","headRefOid":"b","isCrossRepository":false,"mergeable":"MERGEABLE",
             "statusCheckRollup":[{"status":"IN_PROGRESS","conclusion":""}]},
            {"url":"p/3","headRefOid":"c","isCrossRepository":false,"mergeable":"UNKNOWN",
             "statusCheckRollup":[{"state":"PENDING"}]}
        ]"#;
        assert_eq!(
            keys(Trigger::Conflicted, pulls, Some("me")),
            ["p/1@a@conflict"]
        );
        assert_eq!(
            keys(Trigger::ChecksFinished, pulls, None),
            ["p/1@a@finished"]
        );
    }

    #[test]
    fn ci_passes_only_when_every_check_did() {
        let pulls = r#"[
            {"url":"p/1","headRefOid":"a","isCrossRepository":false,"statusCheckRollup":
                [{"conclusion":"SUCCESS"},{"conclusion":"SKIPPED"},{"state":"SUCCESS"}]},
            {"url":"p/2","headRefOid":"b","isCrossRepository":false,"statusCheckRollup":
                [{"conclusion":"SUCCESS"},{"conclusion":"","status":"IN_PROGRESS"}]},
            {"url":"p/3","headRefOid":"c","isCrossRepository":false,"statusCheckRollup":[]}
        ]"#;
        assert_eq!(keys(Trigger::ChecksPassed, pulls, None), ["p/1@a"]);
    }

    #[test]
    fn labels_and_deployments_are_read_and_filtered() {
        let labels = r#"[
            {"id":7,"event":"labeled","actor":{"login":"kim"},"label":{"name":"Bug"},
             "issue":{"html_url":"https://github.com/o/r/issues/3","title":"Crash on start"}},
            {"id":8,"event":"assigned","actor":{"login":"kim"},"issue":{"html_url":"u"}}
        ]"#;
        let found = events(Trigger::Labeled, labels, Askers::default()).expect("json");
        assert_eq!(found.len(), 1);
        let passes = |contains, label, subject| {
            Only {
                contains,
                label,
                subject,
            }
            .passes(&found[0])
        };
        assert!(passes(Some("CRASH"), Some("bug"), Some("o/r#3")));
        assert!(!passes(Some("hang"), None, None));
        assert!(!passes(None, Some("feature"), None));
        assert!(!passes(None, None, Some("o/r#33")));

        let deployed = r#"{"data":{"repository":{"url":"https://github.com/o/r","deployments":{"nodes":[
            {"id":"a","environment":"production","latestStatus":{"state":"SUCCESS"}},
            {"id":"b","environment":"staging","latestStatus":{"state":"IN_PROGRESS"}}
        ]}}}}"#;
        let found = events(Trigger::DeployFinished, deployed, Askers::default()).expect("json");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].url, "https://github.com/o/r/deployments");
        assert_eq!(found[0].key, "deploy@a@SUCCESS");
    }

    #[test]
    fn a_push_is_a_commit_after_the_pull_request_was_opened() {
        let node = |url: &str, committed: &str, by: &str| {
            format!(
                r#"{{"url":"{url}","headRefOid":"h","createdAt":"2026-05-02T00:00:00Z","isCrossRepository":false,
                "author":{{"login":"kim"}},"commits":{{"nodes":[{{"commit":{{"committedDate":"{committed}",
                "author":{{"user":{{"login":"{by}"}}}}}}}}]}}}}"#
            )
        };
        let answer = format!(
            r#"{{"data":{{"repository":{{"pullRequests":{{"nodes":[{},{},{}]}}}}}}}}"#,
            node("p/1", "2026-05-03T00:00:00Z", "kim"),
            node("p/2", "2026-05-01T00:00:00Z", "kim"),
            node("p/3", "2026-05-03T00:00:00Z", "me"),
        );
        assert_eq!(
            keys(Trigger::PrPushed, &answer, Some("me")),
            ["p/1@h@pushed"]
        );
    }

    #[test]
    fn each_attempt_of_a_workflow_run_is_one_event() {
        let answer = r#"{"workflow_runs":[
            {"id":7,"run_attempt":2,"html_url":"r/7","actor":{"login":"me"},"conclusion":"failure",
             "head_repository":{"full_name":"o/r"},"repository":{"full_name":"o/r"}},
            {"id":8,"html_url":"r/8","actor":{"login":"kim"},
             "head_repository":{"full_name":"fork/r"},"repository":{"full_name":"o/r"}}]}"#;
        assert_eq!(keys(Trigger::WorkflowFinished, answer, None), ["run@7@2"]);
    }
}
