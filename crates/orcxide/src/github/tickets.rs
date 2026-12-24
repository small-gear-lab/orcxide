//! One issue of Linear or Jira: what is read of it for its page, and what is changed there.
//!
//! The fields and the changes follow Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/task-page/linear/issue-workspace/` and
//! `src/renderer/src/components/task-page/jira/issue-workspace/`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use serde_json::{Value, json};

use super::forges::Env;
use super::item::clean;
use super::trackers::{self, Change, Service, Tracker, ask, configured, graphql};
use crate::i18n::{tr, trf};

/// One of the values a property can be given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remark {
    pub author: String,
    pub when: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detail {
    pub tracker: Tracker,
    pub key: String,
    /// What the tracker itself calls it: a change in Linear names this.
    pub id: String,
    pub title: String,
    pub url: String,
    pub state: String,
    pub priority: String,
    pub assignee: String,
    pub labels: Vec<String>,
    pub project: String,
    pub description: String,
    pub comments: Vec<Remark>,
    pub states: Vec<Choice>,
    pub priorities: Vec<Choice>,
    pub people: Vec<Choice>,
    /// The labels of the team in Linear; Jira takes any word.
    pub team_labels: Vec<Choice>,
    /// What of it could not be read.
    pub problems: Vec<String>,
}

/// A change made on the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    Title(String),
    /// The name of the state to move it to.
    State(String),
    /// The id of the priority; none takes it away.
    Priority(Option<String>),
    Assignee(Option<String>),
    /// The ids of the labels in Linear, the labels themselves in Jira.
    Labels(Vec<String>),
    Comment(String),
}

/// The priorities of Linear, by the number it has for each.
pub const PRIORITIES: [&str; 5] = ["No priority", "Urgent", "High", "Medium", "Low"];

pub(super) fn line(value: &Value) -> String {
    clean(value.as_str().unwrap_or_default()).replace(['\n', '\t'], " ")
}

fn prose(value: &Value) -> String {
    clean(value.as_str().unwrap_or_default())
}

pub(super) fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

pub(super) fn choices(value: &Value, id: &str, name: &str) -> Vec<Choice> {
    list(value)
        .iter()
        .filter_map(|one| {
            Some(Choice {
                id: one[id].as_str()?.to_owned(),
                name: line(&one[name]),
            })
        })
        .collect()
}

fn walk(node: &Value, out: &mut String) {
    if let Some(text) = node["text"].as_str() {
        out.push_str(text);
    } else if node["type"] == "hardBreak" {
        out.push('\n');
    }
    for child in list(&node["content"]) {
        walk(child, out);
    }
    if ["paragraph", "heading", "codeBlock"].contains(&node["type"].as_str().unwrap_or_default()) {
        out.push('\n');
    }
}

/// The words of a document in Atlassian's format, a line for each block.
pub fn plain_text(node: &Value) -> String {
    let mut out = String::new();
    walk(node, &mut out);
    out.truncate(out.trim_end().len());
    out
}

/// A document of Atlassian's format that holds `text`, a paragraph for each of its lines.
pub fn document(text: &str) -> Value {
    let paragraphs: Vec<Value> = text
        .trim_end()
        .lines()
        .map(|line| {
            if line.is_empty() {
                json!({"type": "paragraph"})
            } else {
                json!({"type": "paragraph", "content": [{"type": "text", "text": line}]})
            }
        })
        .collect();
    json!({"type": "doc", "version": 1, "content": paragraphs})
}

fn linear(service: &Service, key: &str) -> Result<Detail, String> {
    let query = "query($id: String!) { issue(id: $id) { id identifier title url description priority \
        state { name } assignee { displayName } project { name } labels { nodes { name } } \
        comments(first: 50) { nodes { body createdAt user { displayName } } } \
        team { states { nodes { id name } } members(first: 100) { nodes { id displayName } } \
        labels(first: 100) { nodes { id name } } } } }";
    let answer = graphql(service, query, &json!({ "id": key }))?;
    let issue = &answer["issue"];
    let id = issue["id"]
        .as_str()
        .ok_or_else(|| trf("the answer has no {}", &["id"]))?;
    let url = line(&issue["url"]);
    let priority = issue["priority"]
        .as_u64()
        .and_then(|at| usize::try_from(at).ok())
        .and_then(|at| PRIORITIES.get(at))
        .unwrap_or(&PRIORITIES[0]);
    let comments = list(&issue["comments"]["nodes"])
        .iter()
        .map(|comment| Remark {
            author: line(&comment["user"]["displayName"]),
            when: line(&comment["createdAt"]),
            body: prose(&comment["body"]),
        })
        .collect();
    let priorities = PRIORITIES
        .iter()
        .enumerate()
        .map(|(at, name)| Choice {
            id: at.to_string(),
            name: tr(name).to_owned(),
        })
        .collect();
    Ok(Detail {
        tracker: Tracker::Linear,
        key: line(&issue["identifier"]),
        id: id.to_owned(),
        title: line(&issue["title"]),
        url,
        state: line(&issue["state"]["name"]),
        priority: tr(priority).to_owned(),
        assignee: line(&issue["assignee"]["displayName"]),
        labels: list(&issue["labels"]["nodes"])
            .iter()
            .map(|label| line(&label["name"]))
            .collect(),
        project: line(&issue["project"]["name"]),
        description: prose(&issue["description"]),
        comments,
        states: choices(&issue["team"]["states"]["nodes"], "id", "name"),
        priorities,
        people: choices(&issue["team"]["members"]["nodes"], "id", "displayName"),
        team_labels: choices(&issue["team"]["labels"]["nodes"], "id", "name"),
        problems: Vec::new(),
    })
}

/// What of a part of the page could be read; what could not be is said on it.
fn part(found: Result<Value, String>, problems: &mut Vec<String>) -> Value {
    found.unwrap_or_else(|error| {
        problems.push(error);
        Value::Null
    })
}

fn jira(service: &Service, key: &str) -> Result<Detail, String> {
    let get = |path: &str| ask(service, "GET", &format!("{}{path}", service.base), None);
    let found = get(&format!(
        "/rest/api/3/issue/{key}?fields=summary,status,priority,assignee,labels,project,description"
    ))?;
    let fields = &found["fields"];
    let mut problems = Vec::new();
    let comments = part(
        get(&format!("/rest/api/3/issue/{key}/comment?maxResults=100")),
        &mut problems,
    );
    let transitions = part(
        get(&format!("/rest/api/3/issue/{key}/transitions")),
        &mut problems,
    );
    let priorities = part(get("/rest/api/3/priority"), &mut problems);
    let people = part(
        get(&format!(
            "/rest/api/3/user/assignable/search?issueKey={key}"
        )),
        &mut problems,
    );
    let states = list(&transitions["transitions"])
        .iter()
        .filter_map(|one| {
            Some(Choice {
                id: one["id"].as_str()?.to_owned(),
                name: line(&one["to"]["name"]),
            })
        })
        .collect();
    Ok(Detail {
        tracker: Tracker::Jira,
        key: key.to_owned(),
        id: key.to_owned(),
        title: line(&fields["summary"]),
        url: format!("{}/browse/{key}", service.base),
        state: line(&fields["status"]["name"]),
        priority: line(&fields["priority"]["name"]),
        assignee: line(&fields["assignee"]["displayName"]),
        labels: list(&fields["labels"]).iter().map(line).collect(),
        project: line(&fields["project"]["name"]),
        description: clean(&plain_text(&fields["description"])),
        comments: list(&comments["comments"])
            .iter()
            .map(|comment| Remark {
                author: line(&comment["author"]["displayName"]),
                when: line(&comment["created"]),
                body: clean(&plain_text(&comment["body"])),
            })
            .collect(),
        states,
        priorities: choices(&priorities, "id", "name"),
        people: choices(&people, "accountId", "displayName"),
        team_labels: Vec::new(),
        problems,
    })
}

pub fn read(tracker: Tracker, key: &str, env: Env) -> Result<Detail, String> {
    let service = configured(tracker, env)?;
    let key = trackers::checked(key)?;
    match tracker {
        Tracker::Linear => linear(&service, key),
        Tracker::Jira => jira(&service, key),
    }
}

/// Make `edit` to the issue that `id` names in Linear and `key` in Jira.
pub fn edit(tracker: Tracker, key: &str, id: &str, edit: &Edit, env: Env) -> Result<(), String> {
    match edit {
        Edit::Title(title) => return trackers::change(tracker, key, Change::Title(title), env),
        Edit::State(name) => return trackers::change(tracker, key, Change::State(name), env),
        _ => {}
    }
    let service = configured(tracker, env)?;
    match tracker {
        Tracker::Linear => {
            if let Edit::Comment(body) = edit {
                return trackers::change(tracker, key, Change::Comment(body), env);
            }
            let input = match edit {
                Edit::Priority(priority) => json!({ "priority": priority
                    .as_deref()
                    .and_then(|at| at.parse::<u8>().ok())
                    .unwrap_or(0) }),
                Edit::Assignee(person) => json!({ "assigneeId": person }),
                Edit::Labels(labels) => json!({ "labelIds": labels }),
                Edit::Title(_) | Edit::State(_) | Edit::Comment(_) => return Ok(()),
            };
            let query = "mutation($id: String!, $input: IssueUpdateInput!) { issueUpdate(id: $id, input: $input) { success } }";
            let answer = graphql(&service, query, &json!({ "id": id, "input": input }))?;
            (answer["issueUpdate"]["success"] == true)
                .then_some(())
                .ok_or_else(|| tr("Linear did not make the change").to_owned())
        }
        Tracker::Jira => {
            let issue = format!(
                "{}/rest/api/3/issue/{}",
                service.base,
                trackers::checked(key)?
            );
            let (method, url, body) = match edit {
                Edit::Comment(said) => (
                    "POST",
                    format!("{issue}/comment"),
                    json!({ "body": document(said) }),
                ),
                Edit::Priority(priority) => (
                    "PUT",
                    issue,
                    json!({"fields": {"priority": priority.as_ref().map(|id| json!({ "id": id }))}}),
                ),
                Edit::Assignee(person) => (
                    "PUT",
                    format!("{issue}/assignee"),
                    json!({ "accountId": person }),
                ),
                Edit::Labels(labels) => ("PUT", issue, json!({"fields": {"labels": labels}})),
                Edit::Title(_) | Edit::State(_) => return Ok(()),
            };
            ask(&service, method, &url, Some(&body)).map(drop)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::trackers::tests::{answering, env};

    #[test]
    fn a_linear_issue_is_read_whole_and_changed_by_its_own_id() {
        let (url, served) = answering(&[
            r#"{"data":{"issue":{"id":"u-1","identifier":"EN-1","title":"Add","url":"https://l/EN-1",
                "description":"a\r\n\u001b[31mb","priority":2,"state":{"name":"Todo"},"assignee":null,
                "project":{"name":"P"},"labels":{"nodes":[{"name":"bug"}]},
                "comments":{"nodes":[{"body":"hi","createdAt":"2026-01-02T03:04:05Z","user":{"displayName":"A"}}]},
                "team":{"states":{"nodes":[{"id":"s","name":"Done"}]},"members":{"nodes":[{"id":"m","displayName":"B"}]},
                "labels":{"nodes":[{"id":"l","name":"bug"}]}}}}}"#,
            r#"{"data":{"issueUpdate":{"success":true}}}"#,
        ]);
        let pairs = [
            ("ORCXIDE_LINEAR_API_KEY", "k"),
            ("ORCXIDE_LINEAR_API_URL", url.as_str()),
        ];
        let env = env(&pairs);
        let detail = read(Tracker::Linear, "EN-1", &env).expect("read");
        assert_eq!(
            (detail.priority.as_str(), detail.assignee.as_str()),
            ("High", "")
        );
        assert_eq!(detail.description, "a\n[31mb");
        assert_eq!(detail.comments[0].body, "hi");
        assert_eq!(detail.people[0].id, "m");
        edit(
            Tracker::Linear,
            "EN-1",
            "u-1",
            &Edit::Assignee(Some("m".to_owned())),
            &env,
        )
        .expect("assigned");
        let asked = served.join().expect("served");
        assert!(
            asked[1].contains(r#""id":"u-1","input":{"assigneeId":"m"}"#),
            "{}",
            asked[1]
        );
    }

    #[test]
    fn a_jira_issue_is_read_and_commented_in_paragraphs() {
        let (url, served) = answering(&[
            r#"{"fields":{"summary":"Fix","status":{"name":"To Do"},"priority":{"name":"Low"},"labels":["a"],
                "description":{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"one"}]},
                {"type":"paragraph","content":[{"type":"text","text":"two"}]}]}}}"#,
            r#"{"comments":[]}"#,
            r#"{"transitions":[{"id":"3","to":{"name":"Done"}}]}"#,
            r#"[{"id":"1","name":"High"}]"#,
            r#"[{"accountId":"a1","displayName":"C"}]"#,
            "{}",
            "",
        ]);
        let pairs = [
            ("ORCXIDE_JIRA_URL", url.as_str()),
            ("ORCXIDE_JIRA_EMAIL", "a@b.example"),
            ("ORCXIDE_JIRA_API_TOKEN", "t"),
        ];
        let env = env(&pairs);
        let detail = read(Tracker::Jira, "AB-1", &env).expect("read");
        assert_eq!(detail.description, "one\ntwo");
        assert_eq!(detail.states[0].name, "Done");
        assert_eq!(detail.problems, Vec::<String>::new());
        let said = Edit::Comment("x\ny".to_owned());
        edit(Tracker::Jira, "AB-1", "AB-1", &said, &env).expect("said");
        edit(Tracker::Jira, "AB-1", "AB-1", &Edit::Priority(None), &env).expect("cleared");
        let asked = served.join().expect("served");
        assert!(
            asked[5].contains(r#""text":"x""#) && asked[5].contains(r#""text":"y""#),
            "{}",
            asked[5]
        );
        assert!(
            asked[6].ends_with(r#"{"fields":{"priority":null}}"#),
            "{}",
            asked[6]
        );
        assert!(read(Tracker::Jira, "../x", &env).is_err());
    }
}
