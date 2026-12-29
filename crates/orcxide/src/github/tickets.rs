//! One issue of Linear or Jira: what is read of it for its page, and what is changed there.
//!
//! The fields and the changes follow Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c:
//! `src/renderer/src/components/task-page/linear/issue-workspace/`,
//! `src/renderer/src/components/task-page/linear/item-drawer/`,
//! `src/renderer/src/components/task-page/jira/issue-workspace/`, `src/main/linear/issues/linear-issue-detail.ts` and
//! `src/main/jira/jira-issue-mutations.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use serde_json::{Value, json};

use super::forges::Env;
use super::item::clean;
use super::trackers::{self, Change, Service, Tracker, account_id, ask, configured, graphql};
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
    /// Where the picture of the author is; empty when they have none.
    pub avatar: String,
    pub when: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubIssue {
    pub key: String,
    pub title: String,
    pub url: String,
    pub state: String,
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
    /// When it was last changed.
    pub updated: String,
    /// The kind of the state in Linear, as `started`.
    pub state_type: String,
    /// The number Linear has for the priority.
    pub priority_number: u8,
    pub estimate: Option<u32>,
    /// A calendar day, `2026-01-31`.
    pub due: String,
    /// The branch Linear proposes.
    pub branch: String,
    pub team_id: String,
    pub team_name: String,
    pub team_key: String,
    pub project_id: String,
    pub project_url: String,
    /// What the workspace of Linear is called.
    pub organization: String,
    pub sub_issues: Vec<SubIssue>,
    /// The account of the user in Jira.
    pub me: Option<Choice>,
}

impl Detail {
    /// An issue of which only the key is known.
    pub fn empty(tracker: Tracker, key: &str) -> Self {
        Self {
            tracker,
            key: key.to_owned(),
            id: key.to_owned(),
            title: String::new(),
            url: String::new(),
            state: String::new(),
            priority: String::new(),
            assignee: String::new(),
            labels: Vec::new(),
            project: String::new(),
            description: String::new(),
            comments: Vec::new(),
            states: Vec::new(),
            priorities: Vec::new(),
            people: Vec::new(),
            team_labels: Vec::new(),
            problems: Vec::new(),
            updated: String::new(),
            state_type: String::new(),
            priority_number: 0,
            estimate: None,
            due: String::new(),
            branch: String::new(),
            team_id: String::new(),
            team_name: String::new(),
            team_key: String::new(),
            project_id: String::new(),
            project_url: String::new(),
            organization: String::new(),
            sub_issues: Vec::new(),
            me: None,
        }
    }
}

/// A change made on the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    Title(String),
    /// The description of Linear, and what it was when the typing began: nothing is written over one that someone
    /// else has changed since.
    Description {
        text: String,
        was: String,
    },
    /// The name of the state to move it to.
    State(String),
    /// The id of the priority; none takes it away.
    Priority(Option<String>),
    Assignee(Option<String>),
    /// The labels to put on and to take off: their ids in Linear, the labels themselves in Jira. What someone else
    /// adds meanwhile stays.
    Labels {
        add: Vec<String>,
        remove: Vec<String>,
    },
    Estimate(Option<u32>),
    /// The id of the project of Linear.
    Project(String),
    /// A new issue of Linear under this one.
    SubIssue {
        title: String,
        team: String,
        project: Option<String>,
    },
    Comment(String),
}

/// What came of a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    Sent,
    /// The key of the issue that was made.
    Created(String),
    /// Nothing was written: the description is now this.
    Changed(String),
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

fn people_of(service: &Service, found: &Value) -> Vec<Choice> {
    let by = if service.server { "name" } else { "accountId" };
    choices(found, by, "displayName")
}

/// The attached pictures of a Jira issue that the media of its documents are matched with, those that the text
/// shows first. As Orca: by the name of the file, and else in the order that they are left in.
struct Pictures {
    base: String,
    /// The address of the bytes of each, as the issue names it.
    content: Vec<(String, String)>,
    /// The id and the file name of each that is not yet placed.
    left: Vec<(String, String)>,
}

impl Pictures {
    fn of(service: &Service, attachments: &Value, shown: &str) -> Self {
        let mut left: Vec<(String, String)> = list(attachments)
            .iter()
            .filter(|one| {
                one["mimeType"]
                    .as_str()
                    .is_some_and(|kind| kind.starts_with("image/"))
            })
            .filter_map(|one| Some((one["id"].as_str()?.to_owned(), line(&one["filename"]))))
            .collect();
        // Where an id stands in the HTML that Jira made of the text.
        left.sort_by_key(|(id, _)| {
            ["content/", "thumbnail/", "attachment/"]
                .iter()
                .filter_map(|part| shown.find(&format!("/{part}{id}")))
                .min()
                .unwrap_or(usize::MAX)
        });
        // Server gives the bytes only at the address that it names.
        let content: Vec<(String, String)> = list(attachments)
            .iter()
            .filter(|_| service.server)
            .filter_map(|one| Some((one["id"].as_str()?, one["content"].as_str()?)))
            .filter(|(_, url)| {
                url.starts_with(&format!("{}/", service.base)) && !url.contains([')', ' ', '\n'])
            })
            .map(|(id, url)| (id.to_owned(), url.to_owned()))
            .collect();
        if service.server {
            left.retain(|(id, _)| content.iter().any(|(held, _)| held == id));
        }
        Self {
            base: service.base.clone(),
            content,
            left,
        }
    }

    /// The Markdown of the picture of a media node.
    fn place(&mut self, node: &Value) -> Option<String> {
        let attributes = &node["attrs"];
        let alt = line(&attributes["alt"]).replace([']', '['], "");
        if let Some(url) = attributes["url"].as_str()
            && (url.starts_with("https://") || url.starts_with("http://"))
            && !url.contains([')', ' ', '\n'])
        {
            return Some(format!("![{alt}]({url})"));
        }
        let named = self.left.iter().position(|(_, name)| *name == alt);
        let at = named.or_else(|| (!self.left.is_empty()).then_some(0))?;
        let (id, name) = self.left.remove(at);
        let name = name.replace([']', '['], "");
        if let Some((_, url)) = self.content.iter().find(|(held, _)| *held == id) {
            return Some(format!("![{name}]({url})"));
        }
        Some(format!(
            "![{name}]({}/rest/api/3/attachment/content/{id})",
            self.base
        ))
    }
}

fn walk(node: &Value, out: &mut String, pictures: &mut Option<&mut Pictures>) {
    if ["media", "mediaInline"].contains(&node["type"].as_str().unwrap_or_default())
        && let Some(picture) = pictures.as_mut().and_then(|held| held.place(node))
    {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&picture);
        out.push('\n');
    } else if let Some(text) = node["text"].as_str() {
        out.push_str(text);
    } else if node["type"] == "hardBreak" {
        out.push('\n');
    }
    for child in list(&node["content"]) {
        walk(child, out, pictures);
    }
    if ["paragraph", "heading", "codeBlock"].contains(&node["type"].as_str().unwrap_or_default()) {
        out.push('\n');
    }
}

/// The words of a document in Atlassian's format, a line for each block.
pub fn plain_text(node: &Value) -> String {
    shown_text(node, None)
}

/// The same, with a line of Markdown for each attached picture.
fn shown_text(node: &Value, mut pictures: Option<&mut Pictures>) -> String {
    // A body of a Server is wiki markup, which is shown as it is.
    if let Some(text) = node.as_str() {
        return text.trim_end().to_owned();
    }
    let mut out = String::new();
    walk(node, &mut out, &mut pictures);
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
    let query = "query($id: String!) { issue(id: $id) { id identifier title url description priority estimate \
        dueDate updatedAt branchName state { name type } assignee { displayName } project { id name url } \
        labels { nodes { id name } } organization { name } \
        children(first: 50) { nodes { identifier title url state { name } } } \
        comments(first: 50) { nodes { body createdAt user { displayName avatarUrl } } } \
        team { id key name states { nodes { id name } } members(first: 100) { nodes { id displayName } } \
        labels(first: 100) { nodes { id name } } } } }";
    let answer = graphql(service, query, &json!({ "id": key }))?;
    let issue = &answer["issue"];
    let id = issue["id"]
        .as_str()
        .ok_or_else(|| trf("the answer has no {}", &["id"]))?;
    let url = line(&issue["url"]);
    let number = issue["priority"]
        .as_u64()
        .and_then(|at| u8::try_from(at).ok())
        .filter(|&at| usize::from(at) < PRIORITIES.len())
        .unwrap_or(0);
    let priority = PRIORITIES[usize::from(number)];
    let sub_issues = list(&issue["children"]["nodes"])
        .iter()
        .filter_map(|child| {
            Some(SubIssue {
                key: child["identifier"].as_str()?.to_owned(),
                title: line(&child["title"]),
                url: line(&child["url"]),
                state: line(&child["state"]["name"]),
            })
        })
        .collect();
    let comments = list(&issue["comments"]["nodes"])
        .iter()
        .map(|comment| Remark {
            author: line(&comment["user"]["displayName"]),
            avatar: line(&comment["user"]["avatarUrl"]),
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
        updated: line(&issue["updatedAt"]),
        state_type: line(&issue["state"]["type"]),
        priority_number: number,
        estimate: issue["estimate"].as_f64().and_then(whole),
        due: line(&issue["dueDate"]),
        branch: line(&issue["branchName"]),
        team_id: line(&issue["team"]["id"]),
        team_name: line(&issue["team"]["name"]),
        team_key: line(&issue["team"]["key"]),
        project_id: line(&issue["project"]["id"]),
        project_url: line(&issue["project"]["url"]),
        organization: line(&issue["organization"]["name"]),
        sub_issues,
        me: None,
    })
}

/// A number of points, which Linear writes as a fraction.
fn whole(points: f64) -> Option<u32> {
    format!("{points:.0}").parse().ok()
}

/// What of a part of the page could be read; what could not be is said on it.
fn part(found: Result<Value, String>, problems: &mut Vec<String>) -> Value {
    found.unwrap_or_else(|error| {
        problems.push(error);
        Value::Null
    })
}

fn jira(service: &Service, key: &str) -> Result<Detail, String> {
    let get = |path: &str| ask(service, "GET", &service.url(path), None);
    let found = get(&format!(
        "/rest/api/3/issue/{key}?fields=summary,status,priority,assignee,labels,project,description,updated,attachment&expand=renderedFields"
    ))?;
    let fields = &found["fields"];
    let mut problems = Vec::new();
    let comments = part(
        get(&format!(
            "/rest/api/3/issue/{key}/comment?maxResults=100&expand=renderedBody"
        )),
        &mut problems,
    );
    let transitions = part(
        get(&format!("/rest/api/3/issue/{key}/transitions")),
        &mut problems,
    );
    let priorities = part(get("/rest/api/3/priority"), &mut problems);
    // Server filters with `username`, which may be left out.
    let people = part(
        get(&format!(
            "/rest/api/3/user/assignable/search?issueKey={key}"
        )),
        &mut problems,
    );
    let myself = part(get("/rest/api/3/myself"), &mut problems);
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
        title: line(&fields["summary"]),
        url: format!("{}/browse/{key}", service.site),
        state: line(&fields["status"]["name"]),
        priority: line(&fields["priority"]["name"]),
        assignee: line(&fields["assignee"]["displayName"]),
        labels: list(&fields["labels"]).iter().map(line).collect(),
        project: line(&fields["project"]["name"]),
        description: clean(&shown_text(
            &fields["description"],
            Some(&mut Pictures::of(
                service,
                &fields["attachment"],
                found["renderedFields"]["description"]
                    .as_str()
                    .unwrap_or_default(),
            )),
        )),
        comments: list(&comments["comments"])
            .iter()
            .map(|comment| Remark {
                author: line(&comment["author"]["displayName"]),
                avatar: line(&comment["author"]["avatarUrls"]["48x48"]),
                when: line(&comment["created"]),
                body: clean(&shown_text(
                    &comment["body"],
                    Some(&mut Pictures::of(
                        service,
                        &fields["attachment"],
                        comment["renderedBody"].as_str().unwrap_or_default(),
                    )),
                )),
            })
            .collect(),
        states,
        priorities: choices(&priorities, "id", "name"),
        people: people_of(service, &people),
        problems,
        updated: line(&fields["updated"]),
        me: account_id(&myself).map(|id| Choice {
            id: id.to_owned(),
            name: line(&myself["displayName"]),
        }),
        project_id: line(&fields["project"]["key"]),
        ..Detail::empty(Tracker::Jira, key)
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

const UPDATE: &str = "mutation($id: String!, $input: IssueUpdateInput!) { issueUpdate(id: $id, input: $input) { success } }";

fn made(answer: &Value, by: &str) -> Result<(), String> {
    (answer[by]["success"] == true)
        .then_some(())
        .ok_or_else(|| tr("Linear did not make the change").to_owned())
}

fn edit_linear(service: &Service, id: &str, edit: &Edit) -> Result<Done, String> {
    let input = match edit {
        Edit::Priority(priority) => json!({ "priority": priority
            .as_deref()
            .and_then(|at| at.parse::<u8>().ok())
            .unwrap_or(0) }),
        Edit::Assignee(person) => json!({ "assigneeId": person }),
        Edit::Labels { add, remove } => {
            json!({ "addedLabelIds": add, "removedLabelIds": remove })
        }
        Edit::Estimate(points) => json!({ "estimate": points }),
        Edit::Project(project) => json!({ "projectId": project }),
        Edit::Description { text, was } => {
            let query = "query($id: String!) { issue(id: $id) { description } }";
            let answer = graphql(service, query, &json!({ "id": id }))?;
            if !answer["issue"].is_object() {
                return Err(trf("the answer has no {}", &["issue"]));
            }
            let now = prose(&answer["issue"]["description"]);
            if now.trim_end() != was.trim_end() && now.trim_end() != text.trim_end() {
                return Ok(Done::Changed(now));
            }
            json!({ "description": text })
        }
        Edit::SubIssue {
            title,
            team,
            project,
        } => {
            let query = "mutation($input: IssueCreateInput!) { issueCreate(input: $input) \
                         { success issue { identifier } } }";
            let mut input = json!({ "parentId": id, "teamId": team, "title": title });
            if let Some(project) = project {
                input["projectId"] = json!(project);
            }
            let answer = graphql(service, query, &json!({ "input": input }))?;
            made(&answer, "issueCreate")?;
            return Ok(Done::Created(line(
                &answer["issueCreate"]["issue"]["identifier"],
            )));
        }
        Edit::Title(_) | Edit::State(_) | Edit::Comment(_) => return Ok(Done::Sent),
    };
    let answer = graphql(service, UPDATE, &json!({ "id": id, "input": input }))?;
    made(&answer, "issueUpdate")?;
    Ok(Done::Sent)
}

/// Make `edit` to the issue that `id` names in Linear and `key` in Jira.
pub fn edit(tracker: Tracker, key: &str, id: &str, edit: &Edit, env: Env) -> Result<Done, String> {
    let sent = |()| Done::Sent;
    match edit {
        Edit::Title(title) => {
            return trackers::change(tracker, key, Change::Title(title), env).map(sent);
        }
        Edit::State(name) => {
            return trackers::change(tracker, key, Change::State(name), env).map(sent);
        }
        Edit::Comment(body) if tracker == Tracker::Linear => {
            return trackers::change(tracker, key, Change::Comment(body), env).map(sent);
        }
        _ => {}
    }
    let service = configured(tracker, env)?;
    if tracker == Tracker::Linear {
        return edit_linear(&service, id, edit);
    }
    let issue = service.url(&format!("/rest/api/3/issue/{}", trackers::checked(key)?));
    let (method, url, body) = match edit {
        Edit::Comment(said) => (
            "POST",
            format!("{issue}/comment"),
            json!({ "body": service.body(said) }),
        ),
        Edit::Priority(priority) => (
            "PUT",
            issue,
            json!({"fields": {"priority": priority.as_ref().map(|id| json!({ "id": id }))}}),
        ),
        Edit::Assignee(person) => (
            "PUT",
            format!("{issue}/assignee"),
            service.person(&json!(person)),
        ),
        Edit::Labels { add, remove } => {
            let added = add.iter().map(|label| json!({ "add": label }));
            let removed = remove.iter().map(|label| json!({ "remove": label }));
            let changes: Vec<Value> = added.chain(removed).collect();
            ("PUT", issue, json!({"update": {"labels": changes}}))
        }
        // Orca changes none of these of an issue of Jira.
        Edit::Title(_)
        | Edit::State(_)
        | Edit::Description { .. }
        | Edit::Estimate(_)
        | Edit::Project(_)
        | Edit::SubIssue { .. } => return Ok(Done::Sent),
    };
    ask(&service, method, &url, Some(&body)).map(|_| Done::Sent)
}

/// What the people of Jira are assignable to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Assigned {
    Issue(String),
    /// An issue that is yet to be made in the project with this key.
    Project(String),
}

/// Those of Jira who can be assigned whose name or address has `words`; `me` first, then by name.
pub fn assignable(
    of: &Assigned,
    words: &str,
    me: Option<&str>,
    env: Env,
) -> Result<Vec<Choice>, String> {
    let service = configured(Tracker::Jira, env)?;
    let (by, key) = match of {
        Assigned::Issue(key) => ("issueKey", key),
        Assigned::Project(key) => ("project", key),
    };
    let url = service.url(&format!(
        "/rest/api/3/user/assignable/search?{by}={}&{}={}",
        trackers::checked(key)?,
        service.people_query(),
        super::jira_search::encoded(words.trim())
    ));
    let found = ask(&service, "GET", &url, None)?;
    let mut people = people_of(&service, &found);
    people.sort_by_key(|one| (Some(one.id.as_str()) != me, one.name.to_lowercase()));
    Ok(people)
}

/// The projects of Linear with `words`, at most twenty of them.
pub fn projects(words: &str, env: Env) -> Result<Vec<Choice>, String> {
    let service = configured(Tracker::Linear, env)?;
    let query =
        "query($term: String!) { searchProjects(term: $term, first: 20) { nodes { id name } } }";
    let answer = graphql(&service, query, &json!({ "term": words.trim() }))?;
    Ok(choices(&answer["searchProjects"]["nodes"], "id", "name"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::trackers::tests::{answering, env};

    #[test]
    fn the_attached_pictures_of_a_jira_document_stand_where_its_media_are() {
        let media = |alt: &str| json!({"type":"mediaSingle","content":[{"type":"media","attrs":{"alt":alt}}]});
        let attached = json!([
            {"id":"1","filename":"a.png","mimeType":"image/png"},
            {"id":"2","filename":"notes.txt","mimeType":"text/plain"},
            {"id":"3","filename":"b.png","mimeType":"image/png"},
            {"id":"4","filename":"c.png","mimeType":"image/png"},
        ]);
        let shown = r#"<img src="/rest/api/3/attachment/content/4"/>"#;
        let document = json!({"type":"doc","content":[media("b.png"), media("")]});
        let mut pictures = super::Pictures::of(
            &configured(
                Tracker::Jira,
                &env(&[
                    ("ORCXIDE_JIRA_URL", "https://j"),
                    ("ORCXIDE_JIRA_EMAIL", "a@b.c"),
                    ("ORCXIDE_JIRA_API_TOKEN", "t"),
                ]),
            )
            .expect("service"),
            &attached,
            shown,
        );
        assert_eq!(
            super::shown_text(&document, Some(&mut pictures)),
            "![b.png](https://j/rest/api/3/attachment/content/3)\n![c.png](https://j/rest/api/3/attachment/content/4)"
        );
        assert_eq!(super::plain_text(&document), "");
    }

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
            r#"{"accountId":"me","displayName":"Me"}"#,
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
            asked[6].contains(r#""text":"x""#) && asked[6].contains(r#""text":"y""#),
            "{}",
            asked[6]
        );
        assert!(
            asked[7].ends_with(r#"{"fields":{"priority":null}}"#),
            "{}",
            asked[7]
        );
        assert!(read(Tracker::Jira, "../x", &env).is_err());
    }

    #[test]
    fn a_description_that_someone_else_changed_is_not_written_over() {
        let (url, served) = answering(&[
            r#"{"data":{"issue":{"description":"theirs"}}}"#,
            r#"{"data":{"issue":{"description":"mine before"}}}"#,
            r#"{"data":{"issueUpdate":{"success":true}}}"#,
            r#"{"data":{"issueCreate":{"success":true,"issue":{"identifier":"EN-5"}}}}"#,
        ]);
        let pairs = [
            ("ORCXIDE_LINEAR_API_KEY", "k"),
            ("ORCXIDE_LINEAR_API_URL", url.as_str()),
        ];
        let env = env(&pairs);
        let typed = Edit::Description {
            text: "mine".to_owned(),
            was: "mine before".to_owned(),
        };
        let send = |what: &Edit| edit(Tracker::Linear, "EN-1", "u-1", what, &env).expect("sent");
        assert_eq!(send(&typed), Done::Changed("theirs".to_owned()));
        assert_eq!(send(&typed), Done::Sent);
        let under = Edit::SubIssue {
            title: "Part".to_owned(),
            team: "t".to_owned(),
            project: None,
        };
        assert_eq!(send(&under), Done::Created("EN-5".to_owned()));
        let asked = served.join().expect("served");
        assert!(asked[2].contains(r#""description":"mine""#), "{}", asked[2]);
        assert!(
            asked[3].contains(r#""parentId":"u-1","teamId":"t","title":"Part""#),
            "{}",
            asked[3]
        );
    }
}
