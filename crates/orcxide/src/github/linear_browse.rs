//! The projects and the custom views of Linear, and the issues in them.
//!
//! The queries follow Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/main/linear/projects/linear-project-graphql.ts`, `linear-project-queries.ts`, `linear-project-issue-queries.ts`,
//! `src/main/linear/custom-views/linear-custom-view-graphql.ts` and `linear-custom-view-queries.ts`; the fields of a
//! new project follow `src/renderer/src/components/task-page/linear/creation/use-task-page-linear-project-creation.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use serde_json::{Value, json};

use super::forges::Env;
use super::trackers::{
    self, LINEAR_ISSUE_FIELDS, Preset, Service, Ticket, Tracker, configured, graphql, linear_ticket,
};
use crate::i18n::tr;

/// How many projects, views and issues are read and shown at once, as Orca does.
pub const PAGE: usize = 36;
/// How many issues of one list are read at most, as Orca does.
pub const MOST: usize = 216;
/// How many of the issues that have a workspace are read.
const KEYS: usize = 100;

const PROJECT_FIELDS: &str = "id name url description health priorityLabel targetDate status { name } \
                              lead { displayName } teams(first: 10) { nodes { id } }";
/// What the overview of a project shows besides.
const DETAIL_FIELDS: &str = "content progress scope startDate teams(first: 10) { nodes { id name } } \
                             members(first: 10) { nodes { displayName } } labels(first: 20) { nodes { name } } \
                             projectMilestones(first: 20) { nodes { name } } \
                             externalLinks(first: 20) { nodes { label url } } lastUpdate { body }";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub url: String,
    pub description: String,
    pub status: String,
    pub health: String,
    pub priority: String,
    pub lead: String,
    pub target: String,
    /// The id of its first team; an issue made in it starts there.
    pub team: String,
}

/// What the overview of a project shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Detail {
    pub project: Project,
    /// What is written about it at length.
    pub content: String,
    /// In percent.
    pub progress: Option<u32>,
    /// How many issues are in it, as Linear counts them.
    pub scope: Option<u64>,
    pub start: String,
    pub teams: Vec<String>,
    pub members: Vec<String>,
    pub labels: Vec<String>,
    pub milestones: Vec<String>,
    pub resources: Vec<String>,
    pub update: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub id: String,
    pub name: String,
    /// It is a view of projects, not of issues.
    pub of_projects: bool,
    pub shared: bool,
    pub owner: String,
    /// The day it was last changed.
    pub updated: String,
}

/// What is asked of Linear.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// The issues of a preset, and of those the ones that an `IssueFilter` of Linear keeps; all with `null`.
    Preset(Preset, Value),
    /// The projects with these words; without any, the last changed.
    Projects(String),
    ProjectIssues(String),
    /// What the overview of a project shows.
    Project(String),
    Views,
    ViewIssues(String),
    ViewProjects(String),
    /// The issues with these identifiers: those that have a workspace.
    Keys(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Got {
    Tickets(Vec<Ticket>),
    /// The issues that a filter keeps, and the first ones without it.
    Filtered {
        tickets: Vec<Ticket>,
        offered: Vec<Ticket>,
    },
    Projects(Vec<Project>),
    Views(Vec<View>),
    Project(Box<Detail>),
}

impl Default for Got {
    fn default() -> Self {
        Self::Tickets(Vec::new())
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// An address that the desktop may be given.
fn web(url: &Value) -> String {
    let url = text(url);
    if url.starts_with("https://") || url.starts_with("http://") {
        url
    } else {
        String::new()
    }
}

fn nodes(value: &Value) -> Result<&Vec<Value>, String> {
    value["nodes"]
        .as_array()
        .ok_or_else(|| tr("Linear did not answer with a list").to_owned())
}

fn project(one: &Value) -> Project {
    Project {
        id: text(&one["id"]),
        name: text(&one["name"]),
        url: web(&one["url"]),
        description: text(&one["description"]),
        status: text(&one["status"]["name"]),
        health: text(&one["health"]),
        priority: text(&one["priorityLabel"]),
        lead: text(&one["lead"]["displayName"]),
        target: text(&one["targetDate"]),
        team: text(&one["teams"]["nodes"][0]["id"]),
    }
}

fn projects(value: &Value) -> Result<Vec<Project>, String> {
    Ok(nodes(value)?.iter().map(project).collect())
}

/// The names in a list of an answer, without those that have none.
fn names(value: &Value, field: &str) -> Vec<String> {
    let nodes = value["nodes"].as_array().into_iter().flatten();
    nodes
        .map(|one| text(&one[field]))
        .filter(|name| !name.is_empty())
        .collect()
}

fn detail(one: &Value) -> Detail {
    // Linear says it as a part of 1.
    let progress = one["progress"]
        .as_f64()
        .filter(|progress| progress.is_finite());
    let progress = progress.map(|progress| {
        let percent = if progress <= 1. {
            progress * 100.
        } else {
            progress
        };
        // Between 0 and 100.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let percent = percent.round().clamp(0., 100.) as u32;
        percent
    });
    let links = one["externalLinks"]["nodes"]
        .as_array()
        .into_iter()
        .flatten();
    let resources = links
        .map(|link| {
            let label = text(&link["label"]);
            if label.is_empty() {
                text(&link["url"])
            } else {
                label
            }
        })
        .filter(|one| !one.is_empty())
        .collect();
    Detail {
        project: project(one),
        content: text(&one["content"]),
        progress,
        scope: one["scope"].as_f64().map(|scope| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let scope = scope.max(0.).round() as u64;
            scope
        }),
        start: text(&one["startDate"]),
        teams: names(&one["teams"], "name"),
        members: names(&one["members"], "displayName"),
        labels: names(&one["labels"], "name"),
        milestones: names(&one["projectMilestones"], "name"),
        resources,
        update: text(&one["lastUpdate"]["body"]),
    }
}

/// Whether there is more of a list than was read.
fn more(value: &Value) -> bool {
    value["pageInfo"]["hasNextPage"] == true
}

fn tickets(value: &Value) -> Result<Vec<Ticket>, String> {
    Ok(nodes(value)?.iter().filter_map(linear_ticket).collect())
}

fn views(service: &Service) -> Result<(Got, bool), String> {
    let query = format!(
        "query {{ customViews(first: {PAGE}, orderBy: updatedAt) {{ nodes \
         {{ id name modelName shared updatedAt owner {{ displayName }} }} \
         pageInfo {{ hasNextPage }} }} }}"
    );
    let answer = graphql(service, &query, &json!({}))?;
    let found = &answer["customViews"];
    let views = Got::Views(
        nodes(found)?
            .iter()
            // Views of other things, as of initiatives, are not offered.
            .filter(|one| matches!(one["modelName"].as_str(), Some("Issue" | "Project")))
            .map(|one| View {
                id: text(&one["id"]),
                name: text(&one["name"]),
                of_projects: one["modelName"] == "Project",
                shared: one["shared"] == true,
                owner: text(&one["owner"]["displayName"]),
                updated: text(&one["updatedAt"]).chars().take(10).collect(),
            })
            .collect(),
    );
    Ok((views, more(found)))
}

fn preset_issues(
    service: &Service,
    preset: Preset,
    filter: &Value,
    limit: usize,
) -> Result<(Got, bool), String> {
    let (tickets, more) = trackers::linear_page(service, preset, filter, limit)?;
    if filter.is_null() {
        return Ok((Got::Tickets(tickets), more));
    }
    // Without them only the values of what is filtered for could be chosen.
    let (offered, _) = trackers::linear_page(service, preset, &Value::Null, PAGE)?;
    Ok((Got::Filtered { tickets, offered }, more))
}

fn asked(service: &Service, what: &Ask, limit: usize) -> Result<(Got, bool), String> {
    let with_id = |id: &str| json!({ "id": id });
    match what {
        Ask::Preset(preset, filter) => preset_issues(service, *preset, filter, limit),
        Ask::Project(id) => {
            let query = format!(
                "query($id: String!) {{ project(id: $id) {{ {PROJECT_FIELDS} {DETAIL_FIELDS} }} }}"
            );
            let answer = graphql(service, &query, &with_id(id))?;
            let found = &answer["project"];
            if !found.is_object() {
                return Err(tr("Linear did not answer with a project").to_owned());
            }
            Ok((Got::Project(Box::new(detail(found))), false))
        }
        Ask::Projects(term) if term.trim().is_empty() => {
            let query = format!(
                "query {{ projects(first: {PAGE}, orderBy: updatedAt) \
                 {{ nodes {{ {PROJECT_FIELDS} }} pageInfo {{ hasNextPage }} }} }}"
            );
            let answer = graphql(service, &query, &json!({}))?;
            let found = &answer["projects"];
            projects(found).map(|list| (Got::Projects(list), more(found)))
        }
        Ask::Projects(term) => {
            let query = format!(
                "query($term: String!) {{ searchProjects(term: $term, first: {PAGE}) \
                 {{ nodes {{ {PROJECT_FIELDS} }} pageInfo {{ hasNextPage }} }} }}"
            );
            let answer = graphql(service, &query, &json!({ "term": term.trim() }))?;
            let found = &answer["searchProjects"];
            projects(found).map(|list| (Got::Projects(list), more(found)))
        }
        Ask::ProjectIssues(id) => {
            let query = format!(
                "query($id: String!) {{ project(id: $id) {{ issues(first: {limit}, orderBy: updatedAt) \
                 {{ nodes {{ {LINEAR_ISSUE_FIELDS} }} pageInfo {{ hasNextPage }} }} }} }}"
            );
            let answer = graphql(service, &query, &with_id(id))?;
            let found = &answer["project"]["issues"];
            tickets(found).map(|list| (Got::Tickets(list), more(found)))
        }
        Ask::Views => views(service),
        Ask::ViewIssues(id) => {
            let query = format!(
                "query($id: String!) {{ customView(id: $id) {{ issues(first: {limit}, orderBy: updatedAt) \
                 {{ nodes {{ {LINEAR_ISSUE_FIELDS} }} pageInfo {{ hasNextPage }} }} }} }}"
            );
            let answer = graphql(service, &query, &with_id(id))?;
            let found = &answer["customView"]["issues"];
            tickets(found).map(|list| (Got::Tickets(list), more(found)))
        }
        Ask::ViewProjects(id) => {
            let query = format!(
                "query($id: String!) {{ customView(id: $id) {{ projects(first: {PAGE}, orderBy: updatedAt) \
                 {{ nodes {{ {PROJECT_FIELDS} }} pageInfo {{ hasNextPage }} }} }} }}"
            );
            let answer = graphql(service, &query, &with_id(id))?;
            let found = &answer["customView"]["projects"];
            projects(found).map(|list| (Got::Projects(list), more(found)))
        }
        Ask::Keys(keys) => {
            // `EN-12` is the issue with the number 12 of the team with the key `EN`.
            let wanted: Vec<Value> = keys
                .iter()
                .filter_map(|key| {
                    let (team, number) = key.rsplit_once('-')?;
                    let number: u64 = number.parse().ok()?;
                    Some(json!({"team": {"key": {"eq": team}}, "number": {"eq": number}}))
                })
                .collect();
            if wanted.is_empty() {
                return Ok((Got::default(), false));
            }
            let query = format!(
                "query($filter: IssueFilter) {{ issues(first: {KEYS}, filter: $filter) \
                 {{ nodes {{ {LINEAR_ISSUE_FIELDS} }} }} }}"
            );
            let filter = json!({ "filter": { "or": wanted } });
            let answer = graphql(service, &query, &filter)?;
            tickets(&answer["issues"]).map(|list| (Got::Tickets(list), false))
        }
    }
}

/// What Linear answered.
#[derive(Debug, Default)]
pub struct Answer {
    pub got: Got,
    pub errors: Vec<String>,
    /// There is more of the list than was read.
    pub more: bool,
}

/// What Linear answers, with at most `limit` issues; nothing when it is not set up.
pub fn ask(env: Env, what: &Ask, limit: usize) -> Answer {
    if env("ORCXIDE_LINEAR_API_KEY").is_none() {
        return Answer::default();
    }
    let answered = configured(Tracker::Linear, env)
        .and_then(|service| asked(&service, what, limit.clamp(1, MOST)));
    match answered {
        Ok((got, more)) => Answer {
            got,
            errors: Vec::new(),
            more,
        },
        Err(error) => Answer {
            errors: vec![error],
            ..Answer::default()
        },
    }
}

/// What a new project is to be.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NewProject {
    pub name: String,
    /// The short summary, and what is written about it at length.
    pub summary: String,
    pub content: String,
    pub team: String,
    pub lead: Option<String>,
    pub members: Vec<String>,
    pub labels: Vec<String>,
    /// Linear's number for it; 0 is none.
    pub priority: u8,
    /// Days, as `2026-01-31`; empty for none.
    pub start: String,
    pub target: String,
}

fn project_input(new: &NewProject) -> Value {
    let mut input = json!({
        "name": new.name.trim(),
        "teamIds": [new.team],
        "priority": new.priority,
    });
    let texts = [
        ("description", new.summary.trim()),
        ("content", new.content.trim()),
        ("leadId", new.lead.as_deref().unwrap_or_default()),
        ("startDate", new.start.trim()),
        ("targetDate", new.target.trim()),
    ];
    for (name, value) in texts {
        if !value.is_empty() {
            input[name] = json!(value);
        }
    }
    for (name, ids) in [("memberIds", &new.members), ("labelIds", &new.labels)] {
        if !ids.is_empty() {
            input[name] = json!(ids);
        }
    }
    input
}

/// Make a project, and give it as Linear has it.
pub fn create_project(new: &NewProject, env: Env) -> Result<Project, String> {
    let service = configured(Tracker::Linear, env)?;
    let query = format!(
        "mutation($input: ProjectCreateInput!) {{ projectCreate(input: $input) \
         {{ success project {{ {PROJECT_FIELDS} }} }} }}"
    );
    let answer = graphql(&service, &query, &json!({ "input": project_input(new) }))?;
    let made = &answer["projectCreate"];
    if made["success"] != true || made["project"]["id"].as_str().is_none() {
        return Err(tr("Failed to create project.").to_owned());
    }
    let mut all = projects(&json!({ "nodes": [made["project"].clone()] }))?;
    Ok(all.remove(0))
}
