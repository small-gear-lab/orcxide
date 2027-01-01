//! Issues of Linear and Jira assigned to the user. As with [`super::forges`], a token is read from the environment
//! and kept nowhere, and `curl` is given it on its standard input.

use crate::i18n::{tr, trf};
use std::fmt::Write as _;
use std::io::Write as _;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::config::KeyCasing;

use super::forges::{Env, basic, host_of, quoted};
use super::{Event, Trigger};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tracker {
    Linear,
    Jira,
}

impl Tracker {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::Jira => "jira",
        }
    }

    pub fn of(name: &str) -> Result<Self, String> {
        match name {
            "linear" => Ok(Self::Linear),
            "jira" => Ok(Self::Jira),
            _ => Err(trf("{}: the trackers are linear and jira", &[name])),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    pub tracker: Tracker,
    /// As `ENG-12`.
    pub key: String,
    pub title: String,
    pub url: String,
    pub state: String,
    /// The key of the category of the state in Jira: `new`, `indeterminate` or `done`.
    pub category: String,
    /// The id of the state in Jira, which the columns of a board are of.
    pub status: String,
    /// What the other columns of the list of Jira show.
    pub cells: Cells,
    pub linear: LinearFields,
}

/// What a row of the list of Linear shows besides, and is grouped and sorted by; empty for Jira.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinearFields {
    /// From 1, urgent, to 4, low; 0 for none.
    pub priority: u8,
    pub assignee_id: String,
    pub assignee: String,
    pub team_id: String,
    pub team: String,
    pub labels: Vec<String>,
    /// The kind of the state in its workflow, as `started`.
    pub state_kind: String,
    pub updated: String,
}

/// What Linear is asked of an issue of a list.
pub(super) const LINEAR_ISSUE_FIELDS: &str = "identifier title url state { name type } priority \
     assignee { id displayName } team { id name } labels { nodes { name } } updatedAt";

fn linear_fields(issue: &Value) -> LinearFields {
    let said = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    LinearFields {
        priority: issue["priority"]
            .as_u64()
            .and_then(|priority| u8::try_from(priority).ok())
            .unwrap_or_default(),
        assignee_id: said(&issue["assignee"]["id"]),
        assignee: said(&issue["assignee"]["displayName"]),
        team_id: said(&issue["team"]["id"]),
        team: said(&issue["team"]["name"]),
        labels: (issue["labels"]["nodes"].as_array().into_iter().flatten())
            .filter_map(|label| label["name"].as_str().map(ToOwned::to_owned))
            .collect(),
        state_kind: said(&issue["state"]["type"]),
        updated: said(&issue["updatedAt"]),
    }
}

/// What a row of the list of Jira shows besides; empty where Jira has nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cells {
    pub priority: String,
    pub assignee: String,
    /// The title of the parent.
    pub parent: String,
    pub sprint: String,
    pub points: String,
    /// The estimates, in seconds.
    pub original: Option<u64>,
    pub remaining: Option<u64>,
    /// When it was last changed, as Jira writes it.
    pub updated: String,
}

fn cells(fields: &Value) -> Cells {
    let said = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    Cells {
        priority: said(&fields["priority"]["name"]),
        assignee: said(&fields["assignee"]["displayName"]),
        parent: fields["parent"]["fields"]["summary"]
            .as_str()
            .or_else(|| fields["parent"]["key"].as_str())
            .unwrap_or_default()
            .to_owned(),
        sprint: String::new(),
        points: String::new(),
        original: fields["timeoriginalestimate"].as_u64(),
        remaining: fields["timeestimate"].as_u64(),
        updated: said(&fields["updated"]),
    }
}

impl Ticket {
    /// What a workspace for it is called.
    pub fn workspace_name(&self, casing: KeyCasing) -> String {
        let words: Vec<&str> = self.title.split_whitespace().take(6).collect();
        let key = match (self.tracker, casing) {
            (Tracker::Jira, KeyCasing::Lowercase) => self.key.to_lowercase(),
            _ => self.key.clone(),
        };
        format!("{key} {}", words.join(" "))
    }
}

/// What can be changed about an issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change<'a> {
    /// The name of the state to move it to.
    State(&'a str),
    Comment(&'a str),
    Title(&'a str),
}

/// Where a tracker is, and the `Authorization` that goes only there.
pub struct Service {
    pub base: String,
    authorization: String,
    /// Where the pages of the site are, which a scoped token of Jira Cloud is not asked at.
    pub site: String,
    /// A Jira Server or Data Center, which speaks version 2 of the REST API.
    pub server: bool,
}

impl Service {
    /// What the tracker is shown to be asked by the user.
    pub fn authorization(&self) -> &str {
        &self.authorization
    }

    /// The address of `path` of Jira, given as Cloud names it.
    pub fn url(&self, path: &str) -> String {
        if self.server
            && let Some(rest) = path.strip_prefix("/rest/api/3/")
        {
            return format!("{}/rest/api/2/{rest}", self.base);
        }
        format!("{}{path}", self.base)
    }

    /// Where a JQL is searched: Server has only the classic resource.
    pub fn search_url(&self) -> String {
        self.url(if self.server {
            "/rest/api/3/search"
        } else {
            "/rest/api/3/search/jql"
        })
    }

    /// The first `limit` issues that the JQL finds, with these fields of each.
    ///
    /// # Errors
    ///
    /// What Jira answered.
    pub fn search(&self, jql: &str, fields: &[&str], limit: usize) -> Result<Value, String> {
        let asked = json!({"jql": jql, "maxResults": limit, "fields": fields});
        ask(self, "POST", &self.search_url(), Some(&asked))
    }

    /// A body of what was typed as Markdown: wiki markup for Server, a document of Atlassian's format for Cloud.
    pub fn body(&self, text: &str) -> Value {
        if self.server {
            json!(super::jira_markup::wiki(text))
        } else {
            super::jira_markup::adf(text)
        }
    }

    /// The reference to a person, whom Server names by the login.
    pub fn person(&self, id: &Value) -> Value {
        if self.server {
            json!({ "name": id })
        } else {
            json!({ "accountId": id })
        }
    }

    /// By what Jira is asked for people with some words in their name.
    pub const fn people_query(&self) -> &'static str {
        if self.server { "username" } else { "query" }
    }
}

/// What a record of a person of Jira is told apart by: Server has no `accountId`.
pub fn account_id(person: &Value) -> Option<&str> {
    ["accountId", "name", "key"]
        .iter()
        .find_map(|key| person[*key].as_str())
}

fn service(tracker: Tracker, env: Env) -> Option<Result<Service, String>> {
    match tracker {
        Tracker::Linear => {
            let authorization = env("ORCXIDE_LINEAR_API_KEY")?;
            let base = env("ORCXIDE_LINEAR_API_URL")
                .unwrap_or_else(|| "https://api.linear.app/graphql".to_owned());
            Some(Ok(Service {
                site: base.clone(),
                base,
                authorization,
                server: false,
            }))
        }
        Tracker::Jira => jira_service(env),
    }
}

/// A sign-in of Jira, as the variables say it. With no email the token is sent as a bearer: a personal access token
/// of a Server, or a scoped token of Cloud that is asked at Atlassian's gateway.
fn jira_service(env: Env) -> Option<Result<Service, String>> {
    let token = env("ORCXIDE_JIRA_API_TOKEN")?;
    let url = env("ORCXIDE_JIRA_URL").filter(|url| host_of(url).is_some());
    let server = env("ORCXIDE_JIRA_AUTH_TYPE").is_some_and(|kind| kind == "server");
    let gateway = env("ORCXIDE_JIRA_API_URL").filter(|url| !server && is_gateway(url));
    let email = env("ORCXIDE_JIRA_EMAIL").filter(|email| !email.is_empty());
    let Some(url) = url.filter(|_| email.is_some() || server || gateway.is_some()) else {
        return Some(Err("Jira: set ORCXIDE_JIRA_URL and ORCXIDE_JIRA_EMAIL \
            as well as ORCXIDE_JIRA_API_TOKEN"
            .to_owned()));
    };
    let site = url.trim_end_matches('/').to_owned();
    Some(Ok(Service {
        base: gateway.unwrap_or_else(|| site.clone()),
        authorization: jira_authorization(email.as_deref(), &token),
        site,
        server,
    }))
}

pub fn jira_authorization(email: Option<&str>, token: &str) -> String {
    email.map_or_else(|| format!("Bearer {token}"), |email| basic(email, token))
}

/// Whether `url` is a site of Atlassian's gateway. As Orca's `isJiraGatewayBaseUrl`; a test has its own stand-in.
pub fn is_gateway(url: &str) -> bool {
    if cfg!(test) && url.starts_with("http://127.0.0.1:") {
        return true;
    }
    url.strip_prefix("https://api.atlassian.com/ex/jira/")
        .is_some_and(|id| {
            !id.is_empty()
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
}

pub fn configured(tracker: Tracker, env: Env) -> Result<Service, String> {
    service(tracker, env).unwrap_or_else(|| {
        Err(match tracker {
            Tracker::Linear => "Linear: set ORCXIDE_LINEAR_API_KEY",
            Tracker::Jira => {
                "Jira: set ORCXIDE_JIRA_URL, ORCXIDE_JIRA_EMAIL and ORCXIDE_JIRA_API_TOKEN"
            }
        }
        .to_owned())
    })
}

/// The scheme and the host of an address, with no user and no path.
pub fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split('/').next()?.rsplit('@').next()?;
    (!authority.is_empty()).then(|| format!("{scheme}://{authority}"))
}

/// Ask with `method`; an empty answer, as of a change in Jira, is `null`.
pub fn ask(
    service: &Service,
    method: &str,
    url: &str,
    body: Option<&Value>,
) -> Result<Value, String> {
    let mut config = format!(
        "url = \"{}\"\nrequest = \"{method}\"\nheader = \"Authorization: {}\"\nheader = \"Accept: application/json\"\n",
        quoted(url)?,
        quoted(&service.authorization)?
    );
    if let Some(body) = body {
        // JSON as written has no control characters.
        config.push_str("header = \"Content-Type: application/json\"\n");
        let _ = writeln!(config, "data-raw = \"{}\"", quoted(&body.to_string())?);
    }
    let failed = |error: std::io::Error| format!("curl: {error}");
    let mut curl = Command::new("curl")
        .args([
            "-q",
            "--silent",
            "--show-error",
            "--fail-with-body",
            "--globoff",
        ])
        .args([
            "--max-time",
            "20",
            "--proto",
            "=http,https",
            "--config",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    if let Some(mut input) = curl.stdin.take() {
        input.write_all(config.as_bytes()).map_err(failed)?;
    }
    let output = curl.wait_with_output().map_err(failed)?;
    if !output.status.success() {
        let mut said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        // Jira says in the body why it refused.
        let body: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
        let reasons = body["errorMessages"].as_array().into_iter().flatten();
        let reasons: Vec<&str> = reasons.filter_map(Value::as_str).collect();
        if !reasons.is_empty() {
            let _ = write!(said, ": {}", reasons.join(" "));
        }
        return Err(said);
    }
    if output.stdout.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&output.stdout).map_err(|_| tr("the answer is not JSON").to_owned())
}

/// A question to Linear, and what it answers under `data`.
pub fn graphql(service: &Service, query: &str, variables: &Value) -> Result<Value, String> {
    let body = json!({ "query": query, "variables": variables });
    let mut answer = ask(service, "POST", &service.base, Some(&body))?;
    if let Some(error) = answer["errors"][0]["message"].as_str() {
        return Err(format!("Linear: {error}"));
    }
    Ok(answer["data"].take())
}

/// What happened in Linear that can start an automation. The owner's own changes are left out: a bot works as the
/// owner there, and would start on its own work.
pub fn events(trigger: Trigger, env: Env) -> Result<Vec<Event>, String> {
    let service = configured(Tracker::Linear, env)?;
    let query = match trigger {
        Trigger::LinearAssigned => {
            "query { viewer { assignedIssues(first: 50, orderBy: updatedAt) \
             { nodes { identifier url title project { id name } } } } }"
        }
        Trigger::LinearMentioned => {
            "query { notifications(first: 50) { nodes { id type ... on IssueNotification { \
             issue { identifier url title project { id name } } comment { body } } } } }"
        }
        Trigger::LinearCreated => {
            "query { viewer { id } issues(first: 50, orderBy: createdAt) \
             { nodes { identifier url title project { id name } creator { id } } } }"
        }
        _ => {
            "query { viewer { id } issues(first: 50, orderBy: updatedAt) { nodes { identifier url title project { id name } \
             history(first: 10) { nodes { id actorId fromState { id } toState { id } } } } } }"
        }
    };
    let answer = graphql(&service, query, &json!({}))?;
    Ok(linear_events(trigger, &answer))
}

fn projects_of(issue: &Value) -> Vec<String> {
    ["name", "id"]
        .iter()
        .filter_map(|part| issue["project"][part].as_str().map(str::to_owned))
        .collect()
}

/// The comments that name the owner, out of their notifications: nobody is told of naming themselves.
fn mentions(answer: &Value) -> Vec<Event> {
    let nodes = answer["notifications"]["nodes"].as_array();
    let mention = |one: &Value| {
        if !matches!(
            one["type"].as_str(),
            Some("issueMention" | "issueCommentMention")
        ) {
            return None;
        }
        let issue = &one["issue"];
        let said = one["comment"]["body"].as_str();
        Some(Event {
            key: one["id"].as_str()?.to_owned(),
            url: issue["url"].as_str()?.to_owned(),
            text: said
                .or_else(|| issue["title"].as_str())
                .unwrap_or_default()
                .to_owned(),
            label: None,
            projects: projects_of(issue),
        })
    };
    nodes.into_iter().flatten().filter_map(mention).collect()
}

fn linear_events(trigger: Trigger, answer: &Value) -> Vec<Event> {
    if trigger == Trigger::LinearMentioned {
        return mentions(answer);
    }
    let owner = answer["viewer"]["id"].as_str();
    let nodes = if trigger == Trigger::LinearAssigned {
        &answer["viewer"]["assignedIssues"]["nodes"]
    } else {
        &answer["issues"]["nodes"]
    };
    let mut found = Vec::new();
    for issue in nodes.as_array().into_iter().flatten() {
        let (Some(url), Some(key)) = (issue["url"].as_str(), issue["identifier"].as_str()) else {
            continue;
        };
        let mut add = |key: String| {
            found.push(Event {
                key,
                url: url.to_owned(),
                text: issue["title"].as_str().unwrap_or_default().to_owned(),
                label: None,
                projects: projects_of(issue),
            });
        };
        match trigger {
            Trigger::LinearAssigned => add(key.to_owned()),
            Trigger::LinearCreated => {
                if owner.is_none() || issue["creator"]["id"].as_str() != owner {
                    add(key.to_owned());
                }
            }
            _ => {
                let history = issue["history"]["nodes"].as_array().into_iter().flatten();
                for one in history {
                    let moved = !one["toState"].is_null() && !one["fromState"].is_null();
                    let by_owner = owner.is_some() && one["actorId"].as_str() == owner;
                    if let Some(id) = one["id"].as_str().filter(|_| moved && !by_owner) {
                        add(id.to_owned());
                    }
                }
            }
        }
    }
    found
}

/// A key is put into the address that is asked.
pub(super) fn checked(key: &str) -> Result<&str, String> {
    let fits = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    fits.then_some(key)
        .ok_or_else(|| trf("{}: not the key of an issue", &[key]))
}

fn text<'a>(value: &'a Value, what: &str) -> Result<&'a str, String> {
    value
        .as_str()
        .ok_or_else(|| trf("the answer has no {}", &[what]))
}

/// The open issues of the user in one tracker.
/// Which issues of the trackers are listed, as the presets of Orca.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Preset {
    /// Open and assigned to the user.
    #[default]
    Assigned,
    /// Open and reported by the user.
    Reported,
    /// Every open one.
    All,
    /// Done and assigned to the user.
    Done,
}

impl Preset {
    /// What Linear is asked, with its variables, and where in the answer the issues are. `filter` is an
    /// `IssueFilter` that narrows the preset, or `null`.
    fn linear(self, filter: &Value, limit: usize) -> (String, Value, &'static [&'static str]) {
        let states = if self == Self::Done { "in" } else { "nin" };
        let mut wanted = match filter {
            Value::Object(filter) => filter.clone(),
            _ => serde_json::Map::new(),
        };
        // A status that is chosen narrows the states of the preset, not in their place.
        let state = wanted.entry("state").or_insert_with(|| json!({}));
        state["type"] = json!({ states: ["completed", "canceled"] });
        let variables = json!({ "filter": wanted });
        let of = format!(
            "(first: {limit}, filter: $filter) \
             {{ nodes {{ {LINEAR_ISSUE_FIELDS} }} pageInfo {{ hasNextPage }} }}"
        );
        let (field, path): (&str, &'static [&'static str]) = match self {
            Self::Assigned | Self::Done => ("assignedIssues", &["viewer", "assignedIssues"]),
            Self::Reported => ("createdIssues", &["viewer", "createdIssues"]),
            Self::All => ("issues", &["issues"]),
        };
        let asked = match self {
            Self::All => format!("{field}{of}"),
            _ => format!("viewer {{ {field}{of} }}"),
        };
        let query = format!("query($filter: IssueFilter) {{ {asked} }}");
        (query, variables, path)
    }

    /// The JQL of Jira. Ported from Orca's `buildJiraPresetJql`.
    const fn jira(self) -> &'static str {
        match self {
            Self::Assigned => "assignee = currentUser() AND statusCategory != Done",
            Self::Reported => "reporter = currentUser() AND statusCategory != Done",
            Self::All => "statusCategory != Done",
            Self::Done => "assignee = currentUser() AND statusCategory = Done",
        }
    }
}

fn open(tracker: Tracker, service: &Service, preset: Preset) -> Result<Vec<Ticket>, String> {
    let found = match tracker {
        Tracker::Linear => {
            return linear_page(service, preset, &Value::Null, 50).map(|(found, _)| found);
        }
        Tracker::Jira => {
            let jql = format!("{} ORDER BY updated DESC", preset.jira());
            service.search(&jql, &["summary", "status"], 50)?["issues"].take()
        }
    };
    let found = found
        .as_array()
        .ok_or_else(|| tr("the answer has no list of issues"))?;
    Ok(found
        .iter()
        .filter_map(|issue| jira_ticket(service, issue))
        .collect())
}

/// The first `limit` issues of `preset` in Linear, and whether there are more.
pub(super) fn linear_page(
    service: &Service,
    preset: Preset,
    filter: &Value,
    limit: usize,
) -> Result<(Vec<Ticket>, bool), String> {
    let (query, variables, path) = preset.linear(filter, limit);
    let answer = graphql(service, &query, &variables)?;
    let list = path.iter().fold(&answer, |at, key| &at[*key]);
    let found = list["nodes"]
        .as_array()
        .ok_or_else(|| tr("the answer has no list of issues"))?;
    let more = list["pageInfo"]["hasNextPage"] == true;
    Ok((found.iter().filter_map(linear_ticket).collect(), more))
}

/// An issue as Jira says it.
pub(super) fn jira_ticket(service: &Service, issue: &Value) -> Option<Ticket> {
    let key = issue["key"].as_str()?;
    let url = format!("{}/browse/{key}", service.site);
    // It is opened with the program the desktop has for the address.
    (url.starts_with("https://") || url.starts_with("http://")).then_some(())?;
    let status = &issue["fields"]["status"];
    Some(Ticket {
        tracker: Tracker::Jira,
        key: key.to_owned(),
        title: issue["fields"]["summary"].as_str()?.to_owned(),
        url,
        state: status["name"].as_str().unwrap_or_default().to_owned(),
        category: status["statusCategory"]["key"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        status: status["id"].as_str().unwrap_or_default().to_owned(),
        cells: cells(&issue["fields"]),
        linear: LinearFields::default(),
    })
}

/// An issue as Linear says it.
pub(super) fn linear_ticket(issue: &Value) -> Option<Ticket> {
    let url = issue["url"].as_str()?;
    // It is opened with the program the desktop has for the address.
    (url.starts_with("https://") || url.starts_with("http://")).then_some(())?;
    Some(Ticket {
        tracker: Tracker::Linear,
        key: issue["identifier"].as_str()?.to_owned(),
        title: issue["title"].as_str()?.to_owned(),
        url: url.to_owned(),
        state: issue["state"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        category: String::new(),
        status: String::new(),
        cells: Cells::default(),
        linear: linear_fields(issue),
    })
}

/// The issues of `preset` in the trackers that are configured, and what went wrong with the others.
pub fn list(env: Env, preset: Preset) -> (Vec<Ticket>, Vec<String>) {
    let mut tickets = Vec::new();
    let mut errors = Vec::new();
    for tracker in [Tracker::Linear, Tracker::Jira] {
        let Some(service) = service(tracker, env) else {
            continue;
        };
        match service.and_then(|service| open(tracker, &service, preset)) {
            Ok(found) => tickets.extend(found),
            Err(error) => errors.push(error),
        }
    }
    (tickets, errors)
}

/// The states an issue can be moved to: the name of each, and the id that moves it there.
fn states_of(
    tracker: Tracker,
    service: &Service,
    key: &str,
) -> Result<Vec<(String, String)>, String> {
    let key = checked(key)?;
    let (found, id_of_name) = match tracker {
        Tracker::Linear => (
            graphql(
                service,
                "query($id: String!) { issue(id: $id) { team { states { nodes { id name } } } } }",
                &json!({ "id": key }),
            )?["issue"]["team"]["states"]["nodes"]
                .take(),
            "name",
        ),
        Tracker::Jira => {
            let url = service.url(&format!("/rest/api/3/issue/{key}/transitions"));
            (ask(service, "GET", &url, None)?["transitions"].take(), "to")
        }
    };
    let found = found
        .as_array()
        .ok_or_else(|| tr("the answer has no states"))?;
    Ok(found
        .iter()
        .filter_map(|state| {
            let name = match id_of_name {
                "to" => state["to"]["name"].as_str()?,
                _ => state["name"].as_str()?,
            };
            Some((name.to_owned(), state["id"].as_str()?.to_owned()))
        })
        .collect())
}

pub fn states(tracker: Tracker, key: &str, env: Env) -> Result<Vec<String>, String> {
    let service = configured(tracker, env)?;
    Ok(states_of(tracker, &service, key)?
        .into_iter()
        .map(|(name, _)| name)
        .collect())
}

pub fn change(tracker: Tracker, key: &str, change: Change, env: Env) -> Result<(), String> {
    let service = configured(tracker, env)?;
    let key = checked(key)?;
    let state = |name: &str| {
        states_of(tracker, &service, key)?
            .into_iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(name))
            .map(|(_, id)| id)
            .ok_or_else(|| trf("{} cannot be moved to {}", &[key, name]))
    };
    match tracker {
        Tracker::Linear => {
            // A comment and an update name the issue by its own id, not by the key.
            let found = graphql(
                &service,
                "query($id: String!) { issue(id: $id) { id } }",
                &json!({ "id": key }),
            )?;
            let id = text(&found["issue"]["id"], "id")?;
            let (query, variables, done) = match change {
                Change::Comment(body) => (
                    "mutation($id: String!, $body: String!) { commentCreate(input: {issueId: $id, body: $body}) { success } }",
                    json!({ "id": id, "body": body }),
                    "commentCreate",
                ),
                Change::State(name) => (
                    "mutation($id: String!, $state: String!) { issueUpdate(id: $id, input: {stateId: $state}) { success } }",
                    json!({ "id": id, "state": state(name)? }),
                    "issueUpdate",
                ),
                Change::Title(title) => (
                    "mutation($id: String!, $title: String!) { issueUpdate(id: $id, input: {title: $title}) { success } }",
                    json!({ "id": id, "title": title }),
                    "issueUpdate",
                ),
            };
            let answer = graphql(&service, query, &variables)?;
            (answer[done]["success"] == true)
                .then_some(())
                .ok_or_else(|| tr("Linear did not make the change").to_owned())
        }
        Tracker::Jira => {
            let issue = service.url(&format!("/rest/api/3/issue/{key}"));
            let (method, url, body) = match change {
                Change::Comment(said) => (
                    "POST",
                    format!("{issue}/comment"),
                    json!({ "body": if service.server {
                        json!(said)
                    } else {
                        json!({"type": "doc", "version": 1, "content": [
                            {"type": "paragraph", "content": [{"type": "text", "text": said}]}]})
                    }}),
                ),
                Change::State(name) => (
                    "POST",
                    format!("{issue}/transitions"),
                    json!({"transition": {"id": state(name)?}}),
                ),
                Change::Title(title) => ("PUT", issue, json!({"fields": {"summary": title}})),
            };
            ask(&service, method, &url, Some(&body)).map(drop)
        }
    }
}

#[cfg(test)]
pub mod tests {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn a_filter_narrows_the_states_of_a_preset() {
        let filter = json!({ "state": { "name": { "in": ["Todo"] } }, "priority": { "in": [1] } });
        let (query, variables, path) = Preset::Done.linear(&filter, 20);
        assert!(query.starts_with(
            "query($filter: IssueFilter) { viewer { assignedIssues(first: 20, filter: $filter)"
        ));
        assert_eq!(path, ["viewer", "assignedIssues"]);
        assert_eq!(
            variables["filter"],
            json!({
                "state": { "name": { "in": ["Todo"] }, "type": { "in": ["completed", "canceled"] } },
                "priority": { "in": [1] },
            })
        );
        let (query, variables, _) = Preset::All.linear(&Value::Null, 50);
        assert!(query.starts_with("query($filter: IssueFilter) { issues(first: 50"));
        assert_eq!(
            variables["filter"],
            json!({ "state": { "type": { "nin": ["completed", "canceled"] } } })
        );
    }

    pub fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        let all: HashMap<_, _> = pairs.iter().copied().collect();
        move |name| all.get(name).map(|&v| v.to_owned())
    }

    /// Answers one request with each of `bodies`, and gives back what was asked: the head, then the body.
    pub fn answering(
        bodies: &'static [&'static str],
    ) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let served = std::thread::spawn(move || {
            bodies
                .iter()
                .map(|body| {
                    let (mut stream, _) = listener.accept().expect("accept");
                    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                    let mut asked = String::new();
                    let mut length = 0;
                    loop {
                        let mut line = String::new();
                        reader.read_line(&mut line).expect("line");
                        if line.trim().is_empty() {
                            break;
                        }
                        if let Some((name, value)) = line.split_once(':')
                            && name.eq_ignore_ascii_case("content-length")
                        {
                            length = value.trim().parse().expect("length");
                        }
                        asked.push_str(&line);
                    }
                    let mut sent = vec![0; length];
                    reader.read_exact(&mut sent).expect("body");
                    asked.push_str(&String::from_utf8_lossy(&sent));
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .expect("answer");
                    asked
                })
                .collect()
        });
        (url, served)
    }

    #[test]
    fn a_jira_server_is_asked_in_version_two_with_a_bearer_token() {
        let (url, served) = answering(&[
            r#"{"issues":[{"key":"AB-1","fields":{"summary":"Fix it","status":{"name":"To Do"}}}]}"#,
            "{}",
        ]);
        let pairs = [
            ("ORCXIDE_JIRA_URL", url.as_str()),
            ("ORCXIDE_JIRA_API_TOKEN", "pat"),
            ("ORCXIDE_JIRA_AUTH_TYPE", "server"),
        ];
        let env = env(&pairs);
        let (found, errors) = list(&env, Preset::Assigned);
        assert_eq!((found.len(), errors), (1, Vec::new()));
        change(Tracker::Jira, "AB-1", Change::Comment("*done*"), &env).expect("comment");
        let asked = served.join().expect("served");
        assert!(
            asked[0].starts_with("POST /rest/api/2/search "),
            "{}",
            asked[0]
        );
        assert!(asked[0].contains(r#""jql":"assignee = "#), "{}", asked[0]);
        assert!(
            asked[0].contains("Authorization: Bearer pat"),
            "{}",
            asked[0]
        );
        assert!(
            asked[1].starts_with("POST /rest/api/2/issue/AB-1/comment "),
            "{}",
            asked[1]
        );
        assert!(asked[1].ends_with(r#"{"body":"*done*"}"#), "{}", asked[1]);
    }

    #[test]
    fn jira_issues_are_listed_moved_and_commented() {
        let (url, served) = answering(&[
            r#"{"issues":[{"key":"AB-1","fields":{"summary":"Fix it","status":{"name":"To Do"}}}]}"#,
            r#"{"transitions":[{"id":"31","to":{"name":"Done"}}]}"#,
            "",
            "{}",
        ]);
        let pairs = [
            ("ORCXIDE_JIRA_URL", url.as_str()),
            ("ORCXIDE_JIRA_EMAIL", "a@b.example"),
            ("ORCXIDE_JIRA_API_TOKEN", "t"),
        ];
        let env = env(&pairs);
        let (tickets, errors) = list(&env, Preset::Assigned);
        assert_eq!(errors, Vec::<String>::new());
        assert_eq!(tickets.len(), 1);
        assert_eq!(tickets[0].url, format!("{url}/browse/AB-1"));
        assert_eq!(
            tickets[0].workspace_name(KeyCasing::Lowercase),
            "ab-1 Fix it"
        );
        assert_eq!(
            tickets[0].workspace_name(KeyCasing::Preserve),
            "AB-1 Fix it"
        );
        change(Tracker::Jira, "AB-1", Change::State("done"), &env).expect("moved");
        change(
            Tracker::Jira,
            "AB-1",
            Change::Comment("say \"hi\"\nthere"),
            &env,
        )
        .expect("said");
        assert!(change(Tracker::Jira, "../x", Change::Title("t"), &env).is_err());
        let asked = served.join().expect("served");
        assert!(
            asked[0].starts_with("POST /rest/api/3/search/jql "),
            "{}",
            asked[0]
        );
        assert!(
            asked[2].starts_with("POST /rest/api/3/issue/AB-1/transitions "),
            "{}",
            asked[2]
        );
        assert!(
            asked[2].ends_with(r#"{"transition":{"id":"31"}}"#),
            "{}",
            asked[2]
        );
        assert!(
            asked[3].contains(r#""text":"say \"hi\"\nthere""#),
            "{}",
            asked[3]
        );
    }

    #[test]
    fn linear_events_leave_out_what_the_owner_did() {
        let answer = serde_json::json!({
            "viewer": {"id": "me"},
            "issues": {"nodes": [
                {"identifier":"EN-1","url":"u/EN-1","title":"Crash","creator":{"id":"kim"},"history":{"nodes":[
                    {"id":"h1","actorId":"kim","fromState":{"id":"a"},"toState":{"id":"b"}},
                    {"id":"h2","actorId":"me","fromState":{"id":"b"},"toState":{"id":"c"}},
                    {"id":"h3","actorId":"kim","fromState":null,"toState":null}]}},
                {"identifier":"EN-2","url":"u/EN-2","title":"Mine","creator":{"id":"me"}}
            ]}
        });
        let keys = |trigger| -> Vec<String> {
            let found = linear_events(trigger, &answer);
            found.into_iter().map(|event| event.key).collect()
        };
        assert_eq!(keys(Trigger::LinearCreated), ["EN-1"]);
        assert_eq!(keys(Trigger::LinearMoved), ["h1"]);
    }

    #[test]
    fn linear_issues_are_listed_and_renamed() {
        let (url, served) = answering(&[
            r#"{"data":{"viewer":{"assignedIssues":{"nodes":[
                {"identifier":"EN-2","title":"Add","url":"https://linear.app/x/issue/EN-2","state":{"name":"Todo"}},
                {"identifier":"EN-3","title":"Bad","url":"file:///etc/passwd","state":{"name":"Todo"}}]}}}}"#,
            r#"{"data":{"issue":{"id":"uuid-2"}}}"#,
            r#"{"data":{"issueUpdate":{"success":true}}}"#,
        ]);
        let pairs = [
            ("ORCXIDE_LINEAR_API_KEY", "lin_key"),
            ("ORCXIDE_LINEAR_API_URL", url.as_str()),
        ];
        let env = env(&pairs);
        let (tickets, _) = list(&env, Preset::Assigned);
        assert_eq!(
            tickets.iter().map(|t| t.key.as_str()).collect::<Vec<_>>(),
            ["EN-2"]
        );
        change(Tracker::Linear, "EN-2", Change::Title("New"), &env).expect("renamed");
        let asked = served.join().expect("served");
        assert!(
            asked[0].contains("Authorization: lin_key\r\n"),
            "{}",
            asked[0]
        );
        assert!(
            asked[2].contains(r#""id":"uuid-2","title":"New""#),
            "{}",
            asked[2]
        );
    }

    #[test]
    fn nothing_is_asked_without_a_token() {
        assert_eq!(list(&env(&[]), Preset::Assigned), (Vec::new(), Vec::new()));
        assert!(states(Tracker::Linear, "A-1", &env(&[])).is_err());
        let (_, errors) = list(&env(&[("ORCXIDE_JIRA_API_TOKEN", "t")]), Preset::Assigned);
        assert!(errors[0].contains("ORCXIDE_JIRA_URL"), "{errors:?}");
    }

    #[test]
    fn a_mention_in_linear_is_a_notification_of_it() {
        let answer = serde_json::json!({"notifications": {"nodes": [
            {"id": "n1", "type": "issueCommentMention", "comment": {"body": "@me look"},
             "issue": {"identifier": "EN-1", "url": "https://linear.app/a/issue/EN-1/t", "title": "T",
                 "project": {"id": "p1", "name": "Apollo"}}},
            {"id": "n2", "type": "issueAssignedToYou", "issue": {"url": "u", "identifier": "EN-2"}}]}});
        let found = linear_events(Trigger::LinearMentioned, &answer);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].key, "n1");
        assert_eq!(found[0].text, "@me look");
        assert_eq!(found[0].projects, ["Apollo", "p1"]);
    }
}
