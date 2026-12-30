//! GitLab, asked with `glab`.
//!
//! The first line of a comment on several is read as Orca (<https://github.com/stablyai/orca>, commit f1b33602821c)
//! reads it: src/main/gitlab/merge-requests/mr-discussion-notes.ts.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use serde_json::Value;
use std::collections::BTreeMap;

use super::{Found, NewReview, Place, line, web};
use crate::github::branch::{Check, Details, State, Thread};
use crate::github::check_log;
use crate::github::forges::Failure;
use crate::github::item::{Entry, EntryKind, clean};
use crate::github::merge_request;

/// `group/name` as the API of GitLab takes it in a path.
pub(super) fn encoded(text: &str) -> String {
    use std::fmt::Write as _;
    let mut said = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.".contains(&byte) {
            said.push(char::from(byte));
        } else {
            let _ = write!(said, "%{byte:02X}");
        }
    }
    said
}

/// What `glab` answers to `rest` under the project, as it says it.
pub fn raw(place: &Place, rest: &str) -> Result<Vec<u8>, String> {
    let path = format!("projects/{}{rest}", encoded(&place.path));
    place
        .glab
        .run(&["api", "--hostname", &place.host, &path], None)
}

pub fn get(place: &Place, rest: &str) -> Result<Value, String> {
    serde_json::from_slice(&raw(place, rest)?).map_err(|error| error.to_string())
}

fn found(value: &Value) -> Option<Found> {
    let state = match value["state"].as_str()? {
        "merged" => "MERGED",
        "closed" => "CLOSED",
        _ => "OPEN",
    };
    let source = &value["source_project_id"];
    Some(Found {
        number: value["iid"].as_u64()?,
        title: line(&value["title"]),
        url: web(value["web_url"].as_str()?),
        state,
        draft: value["draft"] == true || value["work_in_progress"] == true,
        branch: value["source_branch"].as_str()?.to_owned(),
        fork: !source.is_null() && *source != value["target_project_id"],
        head: line(&value["sha"]),
    })
}

/// The review of this number.
pub(super) fn one(place: &Place, number: u64) -> Result<Option<Found>, String> {
    Ok(found(&get(place, &format!("/merge_requests/{number}"))?))
}

/// What was said on a merge request: what can be resolved as conversations, the rest one by one.
pub(super) fn conversations(
    place: &Place,
    number: u64,
) -> Result<(Vec<Thread>, Vec<Entry>), String> {
    let asked = format!("/merge_requests/{number}/discussions?per_page=100");
    let answer = get(place, &asked)?;
    let (mut threads, mut comments) = (Vec::new(), Vec::new());
    for discussion in answer.as_array().into_iter().flatten() {
        let notes: Vec<&Value> = discussion["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|note| note["system"] != true)
            .collect();
        let Some(first) = notes.first() else {
            continue;
        };
        let author = |note: &Value| line(&note["author"]["username"]);
        let body = |note: &Value| clean(note["body"].as_str().unwrap_or_default());
        let resolvable: Vec<&&Value> = notes.iter().filter(|n| n["resolvable"] == true).collect();
        // The id goes into a path, so it is to be what it says it is.
        let id = discussion["id"]
            .as_str()
            .filter(|id| id.chars().all(|c| c.is_ascii_alphanumeric()));
        let (false, Some(id)) = (resolvable.is_empty(), id) else {
            comments.extend(notes.iter().map(|note| Entry {
                author: author(note),
                when: line(&note["created_at"]),
                kind: EntryKind::Comment,
                hidden: None,
                body: body(note),
                subject: String::new(),
                url: String::new(),
            }));
            continue;
        };
        let position = &first["position"];
        let at = position["new_line"]
            .as_u64()
            .or_else(|| position["old_line"].as_u64());
        threads.push(Thread {
            subjects: Vec::new(),
            id: id.to_owned(),
            resolved: resolvable.iter().all(|n| n["resolved"] == true),
            outdated: false,
            path: line(&position["new_path"]),
            line: at.unwrap_or_default(),
            start: range_start(position).unwrap_or_default(),
            root: 0,
            bots: Vec::new(),
            when: line(&first["created_at"]),
            last: notes.last().map_or_default(|n| line(&n["created_at"])),
            comments: notes.iter().map(|n| (author(n), body(n))).collect(),
            hidden: BTreeMap::new(),
            urls: Vec::new(),
        });
    }
    Ok((threads, comments))
}

/// The first line of a comment on several lines of the new side, as Orca's `newSideRangeStart`.
pub(super) fn range_start(position: &Value) -> Option<u64> {
    let line = position["new_line"].as_u64()?;
    let range = &position["line_range"];
    // An older GitLab moves `new_line` to a new head but leaves `line_range` on the old lines.
    if range["end"]["new_line"].as_u64() != Some(line) || range["start"]["type"] == "old" {
        return None;
    }
    range["start"]["new_line"]
        .as_u64()
        .filter(|start| *start < line)
}

pub(super) fn reviews(place: &Place, branch: Option<&str>) -> Result<Vec<Found>, String> {
    let of = branch.map_or_else(String::new, |branch| {
        format!("source_branch={}&", encoded(branch))
    });
    let asked = format!("/merge_requests?{of}state=all&order_by=updated_at&sort=desc&per_page=100");
    let list = get(place, &asked)?;
    Ok(list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(found)
        .collect())
}

/// How a job or a pipeline with this status is.
pub fn state_of(status: &str) -> State {
    match status {
        "success" => State::Passed,
        "failed" => State::Failed,
        "canceled" | "canceling" => State::Cancelled,
        "created"
        | "pending"
        | "running"
        | "scheduled"
        | "waiting_for_callback"
        | "waiting_for_resource"
        | "preparing" => State::Running,
        // Skipped, and jobs that wait for a person.
        _ => State::Neutral,
    }
}

/// The pipeline and then its jobs.
pub(super) fn checks(place: &Place, number: u64) -> Result<Vec<Check>, String> {
    let merge = get(place, &format!("/merge_requests/{number}"))?;
    let pipeline = if merge["head_pipeline"].is_object() {
        &merge["head_pipeline"]
    } else {
        &merge["pipeline"]
    };
    let Some(id) = pipeline["id"].as_u64() else {
        return Ok(Vec::new());
    };
    let jobs = get(place, &format!("/pipelines/{id}/jobs?per_page=100"))?;
    let status = pipeline["status"].as_str().unwrap_or_default();
    let mut checks = vec![Check {
        name: format!("Pipeline #{id}"),
        state: state_of(status),
        url: web(&line(&pipeline["web_url"])),
        job: None,
        run: None,
    }];
    checks.extend(jobs.as_array().into_iter().flatten().map(|job| {
        let (stage, name) = (line(&job["stage"]), line(&job["name"]));
        let status = job["status"].as_str().unwrap_or_default();
        // A job that may fail does not fail the whole.
        let allowed = status == "failed" && job["allow_failure"] == true;
        Check {
            name: if stage.is_empty() {
                name
            } else {
                format!("{stage}: {name}")
            },
            state: if allowed {
                State::Neutral
            } else {
                state_of(status)
            },
            url: web(&line(&job["web_url"])),
            job: job["id"].as_u64(),
            run: None,
        }
    }));
    Ok(checks)
}

/// Whether the merge request `number` can be merged, and the commit that was read.
pub(super) fn standing(
    place: &Place,
    number: u64,
    draft: bool,
) -> Result<(merge_request::Kind, String), String> {
    let merge = get(place, &format!("/merge_requests/{number}"))?;
    Ok((merge_request::resolve(&merge, draft), line(&merge["sha"])))
}

/// The end of the log of the job `job`.
pub fn job_log(place: &Place, job: u64) -> Result<String, String> {
    let log = raw(place, &format!("/jobs/{job}/trace"))?;
    Ok(check_log::tail(&String::from_utf8_lossy(&log)))
}

pub(super) fn details(place: &Place, job: u64) -> Result<Details, String> {
    let said = get(place, &format!("/jobs/{job}"))?;
    let status = line(&said["status"]);
    let log = job_log(place, job).ok().filter(|log| !log.is_empty());
    Ok(Details {
        title: line(&said["failure_reason"]),
        summary: String::new(),
        text: String::new(),
        annotations: Vec::new(),
        failed_steps: Vec::new(),
        log,
        status,
    })
}

pub(super) fn default_branch(place: &Place) -> Result<String, String> {
    Ok(line(&get(place, "")?["default_branch"]))
}

/// The address of the repository as `--repo` of `glab` takes it.
pub fn repository(place: &Place) -> String {
    format!("https://{}/{}", place.host, place.path)
}

/// The words that make a merge request. Each text is joined to its option, so that none is taken for one.
pub fn creation(repository: &str, new: NewReview) -> Vec<String> {
    let mut words: Vec<String> = [
        "mr".to_owned(),
        "create".to_owned(),
        format!("--repo={repository}"),
        format!("--target-branch={}", new.base),
        format!("--source-branch={}", new.head),
        format!("--title={}", new.title),
        format!("--description={}", new.body),
        "--yes".to_owned(),
    ]
    .into();
    if new.draft {
        words.push("--draft".to_owned());
    }
    words
}

/// The address of a merge request or issue in what was answered.
pub fn address_in(said: &str) -> Option<String> {
    let mut words = said.split_whitespace();
    words
        .find(|word| {
            word.starts_with("http")
                && (word.contains("/merge_requests/") || word.contains("/issues/"))
        })
        .map(clean)
}

pub(super) fn create(place: &Place, new: NewReview) -> Result<String, Failure> {
    let words = creation(&repository(place), new);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let answer = place.glab.run(&words, None)?;
    if let Some(url) = address_in(&String::from_utf8_lossy(&answer)) {
        return Ok(url);
    }
    // It did not say where: look for it.
    let found = reviews(place, Some(new.head))?;
    let found = found.into_iter().find(|one| one.state == "OPEN");
    found.map(|one| one.url).ok_or_else(|| Failure {
        status: None,
        unconfirmed: true,
        message: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn a_comment_on_several_lines_names_the_first_of_them() {
        let range = |line: u64, start: u64, kind: &str| {
            super::range_start(&json!({"new_line": line, "line_range": {
                "start": {"new_line": start, "type": kind}, "end": {"new_line": 9}}}))
        };
        assert_eq!(range(9, 4, "new"), Some(4));
        assert_eq!(range(9, 9, "new"), None);
        assert_eq!(range(9, 4, "old"), None);
        // `line_range` that stayed on the lines of an older head says nothing.
        assert_eq!(range(12, 4, "new"), None);
    }
}
