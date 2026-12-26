//! Bitbucket, Gitea and Azure DevOps, asked over HTTP.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::{Found, NewReview, Place, Provider, line, web};
use crate::github::branch::{Check, State};
use crate::github::forges::{self, Failure};
use crate::i18n::tr;

/// What Azure DevOps has to be told it is asked in.
const AZURE: &str = "api-version=7.1";

/// How many pages of pull requests of Gitea are looked through for one of a branch.
const PAGES: usize = 5;

/// Ask `rest` under the repository; `body` is sent with `POST`.
fn ask(place: &Place, rest: &str, body: Option<&Value>) -> Result<Value, Failure> {
    let api = match &place.api {
        Some(Ok(api)) => api,
        Some(Err(problem)) => return Err(Failure::from(problem.clone())),
        None => {
            return Err(Failure::from(
                tr("the address of origin names no repository").to_owned(),
            ));
        }
    };
    let mut url = format!("{}{rest}", api.base);
    if place.provider == Provider::Azure {
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str(AZURE);
    }
    let body = body.map(Value::to_string);
    forges::call(&url, &api.authorization, body.as_deref())
}

fn get(place: &Place, rest: &str) -> Result<Value, String> {
    ask(place, rest, None).map_err(|failure| failure.message)
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn bitbucket(value: &Value) -> Option<Found> {
    let state = match value["state"].as_str() {
        Some("MERGED") => "MERGED",
        Some("DECLINED" | "SUPERSEDED") => "CLOSED",
        _ => "OPEN",
    };
    let source = &value["source"]["repository"]["full_name"];
    let into = &value["destination"]["repository"]["full_name"];
    Some(Found {
        number: value["id"].as_u64()?,
        title: line(&value["title"]),
        url: web(value["links"]["html"]["href"].as_str()?),
        state,
        draft: value["draft"] == true,
        branch: value["source"]["branch"]["name"].as_str()?.to_owned(),
        fork: !into.is_null() && source != into,
        head: line(&value["source"]["commit"]["hash"]),
    })
}

fn gitea(value: &Value) -> Option<Found> {
    let state = if value["merged"] == true {
        "MERGED"
    } else if value["state"] == "closed" {
        "CLOSED"
    } else {
        "OPEN"
    };
    let title = line(&value["title"]);
    let lower = title.to_lowercase();
    let into = &value["base"]["repo"]["full_name"];
    Some(Found {
        number: value["number"].as_u64()?,
        url: web(value["html_url"].as_str()?),
        state,
        draft: value["draft"] == true || lower.starts_with("wip:") || lower.starts_with("[wip]"),
        branch: value["head"]["ref"].as_str()?.to_owned(),
        fork: !into.is_null() && value["head"]["repo"]["full_name"] != *into,
        head: line(&value["head"]["sha"]),
        title,
    })
}

fn azure(value: &Value, base: &str) -> Option<Found> {
    let number = value["pullRequestId"].as_u64()?;
    let state = match value["status"].as_str() {
        Some("completed") => "MERGED",
        Some("abandoned") => "CLOSED",
        _ => "OPEN",
    };
    let named = value["_links"]["web"]["href"].as_str().map(str::to_owned);
    let url = named.or_else(|| {
        let (organization, rest) = base.split_once("/_apis/git/repositories/")?;
        let name = rest.split('/').next()?;
        Some(format!("{organization}/_git/{name}/pullrequest/{number}"))
    })?;
    let branch = value["sourceRefName"].as_str()?;
    Some(Found {
        number,
        title: line(&value["title"]),
        url: web(&url),
        state,
        draft: value["isDraft"] == true,
        branch: branch
            .strip_prefix("refs/heads/")
            .unwrap_or(branch)
            .to_owned(),
        fork: !value["forkSource"].is_null(),
        head: line(&value["lastMergeSourceCommit"]["commitId"]),
    })
}

/// `text` as a value in the query of an address.
fn encoded(text: &str) -> String {
    super::gitlab::encoded(text)
}

pub(super) fn reviews(place: &Place, branch: Option<&str>) -> Result<Vec<Found>, String> {
    match place.provider {
        Provider::Bitbucket => {
            let states = ["OPEN", "MERGED", "DECLINED", "SUPERSEDED"];
            let filter = branch.map_or_else(
                || states.map(|state| format!("&state={state}")).concat(),
                |branch| {
                    let branch = branch.replace('\\', "\\\\").replace('"', "\\\"");
                    let states = states
                        .map(|state| format!("state = \"{state}\""))
                        .join(" OR ");
                    let query = format!("source.branch.name = \"{branch}\" AND ({states})");
                    format!("&q={}", encoded(&query))
                },
            );
            let asked = format!("/pullrequests?pagelen=50&sort=-updated_on{filter}");
            let answer = get(place, &asked)?;
            Ok(list(&answer["values"]).filter_map(bitbucket).collect())
        }
        Provider::Gitea => {
            // There is no filter by branch that every server heeds, so the pages are looked through.
            let mut all: Vec<Found> = Vec::new();
            for page in 1..=PAGES {
                let asked = format!("/pulls?state=all&sort=recentupdate&limit=50&page={page}");
                let answer = get(place, &asked)?;
                let count = list(&answer).count();
                all.extend(list(&answer).filter_map(gitea));
                let there = branch.is_none_or(|branch| all.iter().any(|one| one.branch == branch));
                if count < 50 || there {
                    break;
                }
            }
            Ok(all)
        }
        _ => {
            let of = branch.map_or_else(String::new, |branch| {
                let name = encoded(&format!("refs/heads/{branch}"));
                format!("&searchCriteria.sourceRefName={name}")
            });
            let asked = format!("/pullRequests?searchCriteria.status=all&$top=100{of}");
            let answer = get(place, &asked)?;
            let base = place.api.as_ref().and_then(|api| api.as_ref().ok());
            let base = base.map_or("", |api| api.base.as_str());
            let found = list(&answer["value"]).filter_map(|value| azure(value, base));
            Ok(found.collect())
        }
    }
}

fn state_of(said: &str) -> State {
    match said.to_lowercase().as_str() {
        "successful" | "success" | "succeeded" => State::Passed,
        "failed" | "failure" | "error" | "warning" | "rejected" => State::Failed,
        "stopped" | "canceled" | "cancelled" => State::Cancelled,
        "inprogress" | "in_progress" | "pending" | "queued" | "running" => State::Running,
        _ => State::Neutral,
    }
}

fn check(name: String, state: &Value, url: &Value) -> Check {
    Check {
        name,
        state: state_of(state.as_str().unwrap_or_default()),
        url: web(&line(url)),
        job: None,
        run: None,
    }
}

/// The newest status of each context of Azure DevOps.
fn latest(statuses: &Value) -> Vec<Check> {
    let mut found: HashMap<String, (u64, Check)> = HashMap::new();
    let mut order = Vec::new();
    for status in list(&statuses["value"]) {
        let context = &status["context"];
        let (genre, name) = (line(&context["genre"]), line(&context["name"]));
        let key = if genre.is_empty() {
            name
        } else {
            format!("{genre}/{name}")
        };
        let id = status["id"].as_u64().unwrap_or_default();
        if found.get(&key).is_none_or(|(known, _)| id >= *known) {
            let check = check(key.clone(), &status["state"], &status["targetUrl"]);
            if found.insert(key.clone(), (id, check)).is_none() {
                order.push(key);
            }
        }
    }
    let checks = order.iter().filter_map(|key| found.remove(key));
    checks.map(|(_, check)| check).collect()
}

pub(super) fn checks(place: &Place, found: &Found) -> Result<Vec<Check>, String> {
    // It goes into the path, so it is to be what it says it is.
    let commit = Some(found.head.as_str())
        .filter(|head| !head.is_empty() && head.chars().all(|c| c.is_ascii_hexdigit()));
    match (place.provider, commit) {
        (Provider::Azure, _) => {
            let number = found.number;
            let checks = latest(&get(place, &format!("/pullRequests/{number}/statuses"))?);
            match commit {
                Some(commit) if checks.is_empty() => {
                    let asked = format!("/commits/{commit}/statuses?latestOnly=true");
                    Ok(latest(&get(place, &asked)?))
                }
                _ => Ok(checks),
            }
        }
        (Provider::Bitbucket, Some(commit)) => {
            let answer = get(place, &format!("/commit/{commit}/statuses?pagelen=100"))?;
            Ok(list(&answer["values"])
                .map(|status| {
                    let name = line(&status["name"]);
                    let name = if name.is_empty() {
                        line(&status["key"])
                    } else {
                        name
                    };
                    check(name, &status["state"], &status["url"])
                })
                .collect())
        }
        (Provider::Gitea, Some(commit)) => {
            let answer = get(place, &format!("/commits/{commit}/status"))?;
            Ok(list(&answer["statuses"])
                .map(|status| {
                    let state = if status["status"].is_string() {
                        &status["status"]
                    } else {
                        &status["state"]
                    };
                    check(line(&status["context"]), state, &status["target_url"])
                })
                .collect())
        }
        _ => Ok(Vec::new()),
    }
}

pub(super) fn default_branch(place: &Place) -> Result<String, String> {
    let repository = get(place, "")?;
    let said = match place.provider {
        Provider::Bitbucket => &repository["mainbranch"]["name"],
        Provider::Gitea => &repository["default_branch"],
        _ => &repository["defaultBranch"],
    };
    let said = line(said);
    Ok(said.strip_prefix("refs/heads/").unwrap_or(&said).to_owned())
}

pub(super) fn create(place: &Place, new: NewReview) -> Result<String, Failure> {
    let NewReview {
        base,
        head,
        title,
        body,
        draft,
    } = new;
    let (rest, asked) = match place.provider {
        Provider::Bitbucket => (
            "/pullrequests",
            json!({"title": title, "description": body,
                   "source": {"branch": {"name": head}},
                   "destination": {"branch": {"name": base}}}),
        ),
        Provider::Gitea => {
            let lower = title.to_lowercase();
            let marked = lower.starts_with("wip:") || lower.starts_with("[wip]");
            let title = if draft && !marked {
                format!("WIP: {title}")
            } else {
                title.to_owned()
            };
            (
                "/pulls",
                json!({"base": base, "head": head, "title": title, "body": body}),
            )
        }
        _ => (
            "/pullRequests",
            json!({"sourceRefName": format!("refs/heads/{head}"),
                   "targetRefName": format!("refs/heads/{base}"),
                   "title": title, "description": body, "isDraft": draft}),
        ),
    };
    let answer = ask(place, rest, Some(&asked))?;
    let made = match place.provider {
        Provider::Bitbucket => bitbucket(&answer),
        Provider::Gitea => gitea(&answer),
        _ => {
            let api = place.api.as_ref().and_then(|api| api.as_ref().ok());
            azure(&answer, api.map_or("", |api| api.base.as_str()))
        }
    };
    made.map(|made| made.url).ok_or_else(|| Failure {
        status: None,
        unconfirmed: true,
        message: String::new(),
    })
}
