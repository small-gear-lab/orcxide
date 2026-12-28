//! The projects and the custom views of Linear, and the issues in them.
//!
//! The queries follow Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/main/linear/projects/linear-project-graphql.ts`, `linear-project-queries.ts`, `linear-project-issue-queries.ts`,
//! `src/main/linear/custom-views/linear-custom-view-graphql.ts` and `linear-custom-view-queries.ts`; the fields of a
//! new project follow `src/renderer/src/components/task-page/linear/creation/use-task-page-linear-project-creation.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use serde_json::{Value, json};

use super::forges::Env;
use super::trackers::{Preset, Service, Ticket, Tracker, configured, graphql, linear_ticket, list};
use crate::i18n::tr;

/// How much of a list is read, as Orca does.
const PROJECTS: usize = 50;
const ISSUES: usize = 100;

const PROJECT_FIELDS: &str = "id name url description health priorityLabel targetDate status { name } \
                              lead { displayName }";
const ISSUE_FIELDS: &str = "identifier title url state { name }";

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
    /// The issues of a preset.
    Preset(Preset),
    /// The projects with these words; without any, the last changed.
    Projects(String),
    ProjectIssues(String),
    Views,
    ViewIssues(String),
    ViewProjects(String),
    /// The issues with these identifiers: those that have a workspace.
    Keys(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Got {
    Tickets(Vec<Ticket>),
    Projects(Vec<Project>),
    Views(Vec<View>),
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

fn projects(value: &Value) -> Result<Vec<Project>, String> {
    Ok(nodes(value)?
        .iter()
        .map(|one| Project {
            id: text(&one["id"]),
            name: text(&one["name"]),
            url: web(&one["url"]),
            description: text(&one["description"]),
            status: text(&one["status"]["name"]),
            health: text(&one["health"]),
            priority: text(&one["priorityLabel"]),
            lead: text(&one["lead"]["displayName"]),
            target: text(&one["targetDate"]),
        })
        .collect())
}

fn tickets(value: &Value) -> Result<Vec<Ticket>, String> {
    Ok(nodes(value)?.iter().filter_map(linear_ticket).collect())
}

fn asked(service: &Service, what: &Ask) -> Result<Got, String> {
    let with_id = |id: &str| json!({ "id": id });
    match what {
        Ask::Preset(_) => Ok(Got::default()),
        Ask::Projects(term) if term.trim().is_empty() => {
            let query = format!(
                "query {{ projects(first: {PROJECTS}, orderBy: updatedAt) {{ nodes {{ {PROJECT_FIELDS} }} }} }}"
            );
            let answer = graphql(service, &query, &json!({}))?;
            projects(&answer["projects"]).map(Got::Projects)
        }
        Ask::Projects(term) => {
            let query = format!(
                "query($term: String!) {{ searchProjects(term: $term, first: {PROJECTS}) \
                 {{ nodes {{ {PROJECT_FIELDS} }} }} }}"
            );
            let answer = graphql(service, &query, &json!({ "term": term.trim() }))?;
            projects(&answer["searchProjects"]).map(Got::Projects)
        }
        Ask::ProjectIssues(id) => {
            let query = format!(
                "query($id: String!) {{ project(id: $id) {{ issues(first: {ISSUES}, orderBy: updatedAt) \
                 {{ nodes {{ {ISSUE_FIELDS} }} }} }} }}"
            );
            let answer = graphql(service, &query, &with_id(id))?;
            tickets(&answer["project"]["issues"]).map(Got::Tickets)
        }
        Ask::Views => {
            let query = format!(
                "query {{ customViews(first: {PROJECTS}, orderBy: updatedAt) {{ nodes \
                 {{ id name modelName shared updatedAt owner {{ displayName }} }} }} }}"
            );
            let answer = graphql(service, &query, &json!({}))?;
            Ok(Got::Views(
                nodes(&answer["customViews"])?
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
            ))
        }
        Ask::ViewIssues(id) => {
            let query = format!(
                "query($id: String!) {{ customView(id: $id) {{ issues(first: {ISSUES}, orderBy: updatedAt) \
                 {{ nodes {{ {ISSUE_FIELDS} }} }} }} }}"
            );
            let answer = graphql(service, &query, &with_id(id))?;
            tickets(&answer["customView"]["issues"]).map(Got::Tickets)
        }
        Ask::ViewProjects(id) => {
            let query = format!(
                "query($id: String!) {{ customView(id: $id) {{ projects(first: {PROJECTS}, orderBy: updatedAt) \
                 {{ nodes {{ {PROJECT_FIELDS} }} }} }} }}"
            );
            let answer = graphql(service, &query, &with_id(id))?;
            projects(&answer["customView"]["projects"]).map(Got::Projects)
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
                return Ok(Got::default());
            }
            let query = format!(
                "query($filter: IssueFilter) {{ issues(first: {ISSUES}, filter: $filter) \
                 {{ nodes {{ {ISSUE_FIELDS} }} }} }}"
            );
            let filter = json!({ "filter": { "or": wanted } });
            let answer = graphql(service, &query, &filter)?;
            tickets(&answer["issues"]).map(Got::Tickets)
        }
    }
}

/// What Linear answers, and what went wrong; nothing when it is not set up.
pub fn ask(env: Env, what: &Ask) -> (Got, Vec<String>) {
    if env("ORCXIDE_LINEAR_API_KEY").is_none() {
        return (Got::default(), Vec::new());
    }
    if let Ask::Preset(preset) = what {
        let (tickets, errors) = list(env, *preset);
        return (Got::Tickets(tickets), errors);
    }
    match configured(Tracker::Linear, env).and_then(|service| asked(&service, what)) {
        Ok(got) => (got, Vec::new()),
        Err(error) => (Got::default(), vec![error]),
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
