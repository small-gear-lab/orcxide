// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/main/github/issues/issue-timeline.ts
//   src/main/github/issues/issue-details-query.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What happened to an issue of GitHub besides what was said on it: who was assigned, what mentioned it, who closed
//! it and by which pull request.

use std::collections::HashMap;

use serde_json::Value;

use super::Gh;
use super::item::{Target, clean};

/// As Orca: no more than this many events are kept.
const MOST: usize = 300;
/// The most one page of the API holds.
const PAGE: usize = 100;

const CLOSERS_QUERY: &str = "query($owner: String!, $repo: String!, $number: Int!) { \
     repository(owner: $owner, name: $repo) { issue(number: $number) { \
     timelineItems(itemTypes: [CLOSED_EVENT], last: 50) { nodes { ... on ClosedEvent { \
     id stateReason closer { ... on PullRequest { number title url } } } } } } } }";

/// The issue or pull request that an event points to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linked {
    pub pull: bool,
    pub number: u64,
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Happened {
    Assigned(Option<String>),
    Unassigned(Option<String>),
    CrossReferenced(Option<Linked>),
    Closed {
        /// `completed`, `not_planned` or nothing.
        reason: Option<String>,
        by: Option<Linked>,
    },
    Reopened,
    Moved {
        from: Option<String>,
        to: Option<String>,
        project: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub id: String,
    pub actor: String,
    /// As GitHub writes it, which sorts by time.
    pub when: String,
    pub what: Happened,
}

fn line(value: &Value) -> String {
    clean(value.as_str().unwrap_or_default()).replace(['\n', '\t'], " ")
}

fn said(value: &Value) -> Option<String> {
    Some(line(value)).filter(|text| !text.is_empty())
}

fn linked(issue: &Value, pull: bool) -> Option<Linked> {
    Some(Linked {
        pull,
        number: issue["number"].as_u64()?,
        title: line(&issue["title"]),
        // The API of the events says `html_url`, the other question `url`.
        url: said(&issue["html_url"]).or_else(|| said(&issue["url"]))?,
    })
}

/// The event of one entry of the timeline of the API; nothing for the kinds that are not shown.
///
/// "mentioned" is not: its actor is the person who was mentioned, and the comment itself is already shown.
fn event(value: &Value) -> Option<Event> {
    let name = value["event"].as_str()?;
    let assignee = || said(&value["assignee"]["login"]);
    // A move says its columns beside the event or on the card.
    let column =
        |one: &str, other: &str| said(&value[one]).or_else(|| said(&value["project_card"][other]));
    let what = match name {
        "assigned" => Happened::Assigned(assignee()),
        "unassigned" => Happened::Unassigned(assignee()),
        "cross-referenced" => {
            let issue = &value["source"]["issue"];
            Happened::CrossReferenced(linked(issue, !issue["pull_request"].is_null()))
        }
        "closed" => Happened::Closed {
            reason: said(&value["state_reason"]),
            by: None,
        },
        "reopened" => Happened::Reopened,
        "moved_columns_in_project" => Happened::Moved {
            from: column("previous_column_name", "previous_column_name"),
            to: column("project_column_name", "column_name"),
            project: said(&value["project"]["name"]),
        },
        _ => return None,
    };
    let when = said(&value["created_at"])?;
    let actor = if value["actor"].is_object() {
        &value["actor"]
    } else {
        &value["user"]
    };
    let id = said(&value["node_id"])
        .or_else(|| value["id"].as_u64().map(|id| id.to_string()))
        .unwrap_or_else(|| format!("{name}:{when}"));
    Some(Event {
        id,
        actor: said(&actor["login"]).unwrap_or_else(|| "ghost".to_owned()),
        when,
        what,
    })
}

/// REST never says which pull request closed an issue, and leaves the reason empty for "completed".
fn with_closers(events: &mut [Event], answer: &Value) {
    let nodes = &answer["data"]["repository"]["issue"]["timelineItems"]["nodes"];
    let closed: HashMap<&str, &Value> = (nodes.as_array().into_iter().flatten())
        .filter_map(|node| Some((node["id"].as_str()?, node)))
        .collect();
    for event in events {
        let Happened::Closed { reason, by } = &mut event.what else {
            continue;
        };
        let Some(node) = closed.get(event.id.as_str()) else {
            continue;
        };
        if reason.is_none() {
            *reason = said(&node["stateReason"]).map(|said| said.to_lowercase());
        }
        *by = linked(&node["closer"], true);
    }
}

/// The events of the issue at `target`, the oldest first. What cannot be read is left out, as in Orca: the issue is
/// whole without them.
pub fn read(gh: &Gh, target: &Target) -> Vec<Event> {
    let mut events = Vec::new();
    for page in 1.. {
        let path = target.api(&format!(
            "issues/{}/timeline?per_page={PAGE}&page={page}",
            target.number
        ));
        let Ok(answer) = gh.json(&["api", "--hostname", &target.host, &path]) else {
            return Vec::new();
        };
        let found = answer.as_array().map_or(&[][..], Vec::as_slice);
        events.extend(found.iter().filter_map(event));
        if found.len() < PAGE || events.len() >= MOST {
            break;
        }
    }
    events.truncate(MOST);
    if events
        .iter()
        .any(|event| matches!(event.what, Happened::Closed { .. }))
    {
        let asked = [
            format!("query={CLOSERS_QUERY}"),
            format!("owner={}", target.owner),
            format!("repo={}", target.name),
        ];
        let number = format!("number={}", target.number);
        let mut arguments = vec!["api", "--hostname", &target.host, "graphql"];
        arguments.extend(asked.iter().flat_map(|one| ["-f", one]));
        arguments.extend(["-F", &number]);
        // The pull request can be in a repository this account cannot read: the events stand without it.
        if let Ok(answer) = gh.json(&arguments) {
            with_closers(&mut events, &answer);
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_events_that_orca_shows_are_read_and_the_others_left() {
        let mentioned = json!({"event": "mentioned", "created_at": "2026-01-01T00:00:00Z"});
        assert_eq!(event(&mentioned), None);
        let undated = json!({"event": "reopened"});
        assert_eq!(event(&undated), None);
        let referenced = event(&json!({
            "event": "cross-referenced", "created_at": "2026-01-01T00:00:00Z",
            "actor": {"login": "ann"},
            "source": {"issue": {"number": 4, "title": "Fix it", "html_url": "https://github.com/o/n/pull/4",
                "pull_request": {}}}
        }))
        .expect("a reference");
        assert_eq!(referenced.actor, "ann");
        assert_eq!(
            referenced.what,
            Happened::CrossReferenced(Some(Linked {
                pull: true,
                number: 4,
                title: "Fix it".to_owned(),
                url: "https://github.com/o/n/pull/4".to_owned(),
            }))
        );
        let moved = event(&json!({
            "event": "moved_columns_in_project", "created_at": "2026-01-01T00:00:00Z", "id": 9,
            "project_card": {"column_name": "Done", "previous_column_name": "Doing"}
        }))
        .expect("a move");
        assert_eq!((moved.id.as_str(), moved.actor.as_str()), ("9", "ghost"));
        assert_eq!(
            moved.what,
            Happened::Moved {
                from: Some("Doing".to_owned()),
                to: Some("Done".to_owned()),
                project: None,
            }
        );
    }

    #[test]
    fn who_closed_it_and_why_come_from_the_other_question() {
        let mut events = vec![
            event(
                &json!({"event": "closed", "node_id": "CE_1", "created_at": "2026-01-01T00:00:00Z",
                "state_reason": null}),
            )
            .expect("closed"),
        ];
        with_closers(
            &mut events,
            &json!({"data": {"repository": {"issue": {"timelineItems": {"nodes": [{
                "id": "CE_1", "stateReason": "COMPLETED",
                "closer": {"number": 7, "title": "Do it", "url": "https://github.com/o/n/pull/7"}
            }]}}}}}),
        );
        let Happened::Closed { reason, by } = &events[0].what else {
            panic!("closed");
        };
        assert_eq!(reason.as_deref(), Some("completed"));
        assert_eq!(by.as_ref().map(|by| by.number), Some(7));
    }
}
