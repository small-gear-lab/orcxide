//! The list of the issues of Jira: the views of Orca, a search by text or JQL, and the filters.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a: `src/shared/jira/jira-preset-jql.ts`,
//! `jira-jql-predicate.ts`, `jira-project-reference.ts`, `jira-search-input-jql.ts`, `jira-issue-input-search.ts`,
//! `jira-saved-filters.ts`, `jira-favourite-filters.ts` and
//! `src/renderer/src/components/task-page/jira/listing/task-page-jira-scoped-search.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::forges::Env;
use super::new_ticket::{Extra, extra, value_of};
use super::trackers::{Preset, Ticket, Tracker, ask, checked, configured, jira_ticket};
use crate::i18n::{tr, trf};

/// As `JIRA_ITEM_LIMIT` of Orca.
const LIMIT: usize = 50;
const MAX_SAVED: usize = 50;
const MAX_NAME: usize = 80;
const MAX_JQL: usize = 8 * 1024;
const MAX_FAVOURITES: usize = 100;
/// How often a lookup of keys is asked again without the one Jira does not know.
const MAX_KEY_LOOKUPS: usize = 5;

/// What is listed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub preset: Preset,
    /// What was typed: a key, text or JQL. It takes the place of the view.
    pub search: String,
    /// The search is JQL as it is, as of a saved filter or a favourite.
    pub jql: bool,
    pub statuses: Vec<String>,
    pub current_sprint: bool,
    /// The id and the key of the project the list is of.
    pub project: Option<(String, String)>,
    /// The keys of the projects, for a search by a bare number.
    pub projects: Vec<String>,
    /// Only the issues with these keys: those that have a workspace.
    pub only: Option<Vec<String>>,
    /// The sprint and the story points are wanted, which each site keeps in fields of its own.
    pub agile: bool,
}

/// Why the search shows the issues that have the words in place of the answer to the JQL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    pub reason: String,
    /// The input was written as JQL, so the reason matters more than what was found.
    pub likely_typo: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub tickets: Vec<Ticket>,
    pub rejection: Option<Rejection>,
}

/// The place of the first `ORDER BY` that is not in quotes or in brackets.
fn order_by(jql: &str) -> Option<usize> {
    static ORDER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^order\s+by\b").expect("a pattern"));
    let (mut quote, mut escaped, mut depth, mut space) = (None, false, 0_i32, true);
    for (index, one) in jql.char_indices() {
        if let Some(open) = quote {
            if escaped {
                escaped = false;
            } else if one == '\\' {
                escaped = true;
            } else if one == open {
                quote = None;
            }
        } else if one == '"' || one == '\'' {
            quote = Some(one);
        } else if one == '(' {
            depth += 1;
        } else if one == ')' {
            depth -= 1;
        } else if depth == 0 && space && ORDER.is_match(&jql[index..]) {
            return Some(index);
        }
        space = one.is_whitespace();
    }
    None
}

/// The condition and the ordering of `jql`.
fn parts(jql: &str) -> (&str, &str) {
    let jql = jql.trim();
    let at = order_by(jql).unwrap_or(jql.len());
    (jql[..at].trim(), &jql[at..])
}

fn joined(condition: &str, order: &str) -> String {
    format!("{condition} {order}").trim().to_owned()
}

fn with_current_sprint(jql: &str) -> String {
    let sprint = "sprint in openSprints()";
    let (condition, order) = parts(jql);
    let condition = if condition.is_empty() {
        sprint.to_owned()
    } else {
        format!("({condition}) AND {sprint}")
    };
    joined(&condition, order)
}

fn quoted_jql(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn restricted_to(jql: &str, project: &str) -> String {
    let (condition, order) = parts(jql);
    let only = format!("project = {}", quoted_jql(project));
    if condition.is_empty() {
        joined(&only, order)
    } else {
        joined(&format!("{only} AND ({condition})"), order)
    }
}

/// The JQL of a view. Older Jira Server has no `statusCategory`, and is asked with `resolution`.
pub fn preset_jql(preset: Preset, statuses: &[String], sprint: bool, resolution: bool) -> String {
    let mut clauses = Vec::new();
    match preset {
        Preset::Assigned | Preset::Done => clauses.push("assignee = currentUser()".to_owned()),
        Preset::Reported => clauses.push("reporter = currentUser()".to_owned()),
        Preset::All => {}
    }
    let done = preset == Preset::Done;
    clauses.push(
        match (resolution, done) {
            (true, true) => "resolution IS NOT EMPTY",
            (true, false) => "resolution = Unresolved",
            (false, true) => "statusCategory = Done",
            (false, false) => "statusCategory != Done",
        }
        .to_owned(),
    );
    if !statuses.is_empty() {
        let names: Vec<String> = statuses.iter().map(|name| quoted_jql(name)).collect();
        clauses.push(format!("status in ({})", names.join(", ")));
    }
    if sprint {
        clauses.push("sprint in openSprints()".to_owned());
    }
    format!("{} ORDER BY updated DESC", clauses.join(" AND "))
}

/// Without an operator of JQL or a leading `ORDER BY`, what is typed is text.
pub fn may_be_jql(input: &str) -> bool {
    static OPERATOR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)[=~<>]",
            r"|(?:^|[^\w-])(?:was|changed)(?:$|[^\w-])",
            r#"|(?:^|[^\w-])in(?:\s+[a-z_][\w.]*|\s*"[^"]+"|\s*'[^']+')?\s*\("#,
            r"|(?:^|[^\w-])is\s+(?:not\s+)?(?:empty|null)(?:$|[^\w-])",
            r"|^order\s+by\b",
        ))
        .expect("a pattern")
    });
    OPERATOR.is_match(input.trim())
}

fn is_number(input: &str) -> bool {
    let input = input.trim();
    !input.is_empty() && input.bytes().all(|byte| byte.is_ascii_digit())
}

/// The keys that the input names: itself when it looks like one, or a bare number within each of the projects.
fn key_candidates(input: &str, projects: &[String]) -> Vec<String> {
    static KEY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^[a-z][a-z0-9_]*-\d+$").expect("a pattern"));
    let input = input.trim();
    let candidates: Vec<String> = if is_number(input) {
        projects
            .iter()
            .map(|key| format!("{key}-{input}"))
            .collect()
    } else {
        vec![input.to_owned()]
    };
    let mut keys: Vec<String> = Vec::new();
    for key in candidates.iter().filter(|key| KEY.is_match(key)) {
        let key = key.to_uppercase();
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

fn keys_jql(keys: &[String]) -> String {
    let names: Vec<String> = keys.iter().map(|key| format!("\"{key}\"")).collect();
    match names.as_slice() {
        [one] => format!("key = {one}"),
        _ => format!("key in ({})", names.join(", ")),
    }
}

/// A search of the text of the issues; empty when no word is left.
fn text_jql(input: &str) -> String {
    // Jira's index drops the signs of Lucene, so spaces keep what matches as it is.
    let cleaned: String = input
        .chars()
        .map(|one| {
            if "+-&|!(){}[]^\"~*?:\\/".contains(one) {
                ' '
            } else {
                one
            }
        })
        .collect();
    let words = cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if words.is_empty() {
        return words;
    }
    // Jira does not split a term with a wildcard into words, so only a plain last word gets one.
    let last = words.rsplit(' ').next().unwrap_or_default();
    let plain = last.chars().all(|one| one.is_alphanumeric() || one == '\'');
    format!("text ~ \"{words}{}\"", if plain { "*" } else { "" })
}

/// Jira's reason when it refused a request as not well formed; `None` for other failures.
fn bad_request(error: &str) -> Option<&str> {
    let rest = error.split_once("returned error: 400")?.1;
    Some(rest.trim_start_matches([':', ' ']))
}

pub(super) fn encoded(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// What a search is asked with: the answer to one JQL.
type Search<'a> = dyn Fn(&str) -> Result<Vec<Ticket>, String> + 'a;

/// The issues with these keys. Server refuses all of `key in (…)` over one that it does not have, and names it; the
/// others are asked for again.
fn by_keys(mut keys: Vec<String>, search: &Search) -> Result<Vec<Ticket>, String> {
    for _ in 0..MAX_KEY_LOOKUPS {
        if keys.is_empty() {
            break;
        }
        match search(&keys_jql(&keys)) {
            Ok(found) => return Ok(found),
            Err(error) => {
                let Some(reason) = bad_request(&error) else {
                    return Err(error);
                };
                let before = keys.len();
                keys.retain(|key| !reason.contains(&format!("'{key}'")));
                if keys.len() == before {
                    break;
                }
            }
        }
    }
    Ok(Vec::new())
}

fn by_key_or_text(
    query: &str,
    projects: &[String],
    search: &Search,
) -> Result<Vec<Ticket>, String> {
    let mut found = by_keys(key_candidates(query, projects), search)?;
    let text = text_jql(query);
    if found.is_empty() {
        return if text.is_empty() {
            Ok(found)
        } else {
            search(&text)
        };
    }
    // A number may be a key and a word.
    if is_number(query) {
        for one in search(&text).unwrap_or_default() {
            if !found.iter().any(|there| there.url == one.url) {
                found.push(one);
            }
        }
    }
    Ok(found)
}

/// Search what was typed: a key or text, or JQL, which falls back to the text when Jira refuses it.
fn by_input(query: &str, projects: &[String], search: &Search) -> Result<Found, String> {
    let plain = |tickets| Found {
        tickets,
        rejection: None,
    };
    if !may_be_jql(query) {
        return by_key_or_text(query, projects, search).map(plain);
    }
    let error = match search(query) {
        Ok(found) => return Ok(plain(found)),
        Err(error) => error,
    };
    let text = text_jql(query);
    let Some(reason) = bad_request(&error).filter(|_| !text.is_empty()) else {
        return Err(error);
    };
    match search(&text) {
        Ok(tickets) => Ok(Found {
            tickets,
            rejection: Some(Rejection {
                reason: reason.to_owned(),
                likely_typo: query.contains('='),
            }),
        }),
        // When Jira refuses the text too, the reason for the JQL is the useful one.
        Err(other) if bad_request(&other).is_some() => Err(error),
        Err(other) => Err(other),
    }
}

/// The issues of Jira that `query` lists.
///
/// The fields of a site for the sprint and the story points, as Orca's `jira-agile-fields.ts` picks them.
#[derive(Debug, Default, PartialEq, Eq)]
struct AgileFields {
    sprint: Option<String>,
    points: Vec<String>,
}

impl AgileFields {
    fn of(fields: &Value) -> Self {
        let mut found = Self::default();
        for field in fields.as_array().into_iter().flatten() {
            let Some(id) = field["id"].as_str() else {
                continue;
            };
            let kind = field["schema"]["custom"].as_str().unwrap_or_default();
            if found.sprint.is_none() && kind == "com.pyxis.greenhopper.jira:gh-sprint" {
                found.sprint = Some(id.to_owned());
            }
            let number = "com.atlassian.jira.plugin.system.customfieldtypes:float";
            let named = || {
                let name = field["name"].as_str().unwrap_or_default();
                name.to_lowercase().contains("story point")
            };
            if kind == "com.pyxis.greenhopper.jira:jsw-story-points" || (kind == number && named())
            {
                found.points.push(id.to_owned());
            }
        }
        found
    }

    /// The sprint that is running, and else the last of them.
    fn sprint_of(&self, fields: &Value) -> String {
        let Some(value) = self.sprint.as_ref().map(|id| &fields[id.as_str()]) else {
            return String::new();
        };
        let sprints: Vec<&Value> = match value {
            Value::Array(all) => all.iter().collect(),
            Value::Null => Vec::new(),
            one => vec![one],
        };
        let running = |one: &&&Value| {
            let state = one["state"].as_str().unwrap_or_default();
            state.eq_ignore_ascii_case("active")
        };
        let chosen = sprints.iter().find(running).or_else(|| sprints.last());
        chosen
            .and_then(|one| one["name"].as_str())
            .unwrap_or_default()
            .to_owned()
    }

    fn points_of(&self, fields: &Value) -> String {
        self.points
            .iter()
            .find_map(|id| fields[id.as_str()].as_f64())
            .map_or_default(|points| points.to_string())
    }
}

/// # Errors
///
/// What is missing to ask Jira, or what it answered.
pub fn list(env: Env, query: &Query) -> Result<Found, String> {
    let service = configured(Tracker::Jira, env)?;
    // Without the list of fields the two columns stay empty, and the rest is listed.
    let agile = if query.agile {
        ask(&service, "GET", &service.url("/rest/api/3/field"), None)
            .map_or_default(|fields| AgileFields::of(&fields))
    } else {
        AgileFields::default()
    };
    let asked = |jql: &str| -> Result<Vec<Ticket>, String> {
        let mut url = format!(
            "{}?jql={}&fields=summary,status,priority,assignee,parent,updated,\
             timeoriginalestimate,timeestimate",
            service.search_url(),
            encoded(jql)
        );
        for field in agile.sprint.iter().chain(&agile.points) {
            let _ = write!(url, ",{}", encoded(field));
        }
        let _ = write!(url, "&maxResults={LIMIT}");
        let answer = ask(&service, "GET", &url, None)?;
        let issues = answer["issues"]
            .as_array()
            .ok_or_else(|| tr("the answer has no list of issues"))?;
        Ok(issues
            .iter()
            .filter_map(|issue| {
                let mut ticket = jira_ticket(&service, issue)?;
                ticket.cells.sprint = agile.sprint_of(&issue["fields"]);
                ticket.cells.points = agile.points_of(&issue["fields"]);
                Some(ticket)
            })
            .collect())
    };
    let project = query.project.as_ref();
    let scoped = |jql: &str| {
        let jql = match project {
            Some((id, _)) => restricted_to(jql, id),
            None => jql.to_owned(),
        };
        asked(&jql)
    };
    let plain = |tickets| Found {
        tickets,
        rejection: None,
    };
    if let Some(keys) = &query.only {
        return by_keys(keys.clone(), &asked).map(plain);
    }
    let search = query.search.trim();
    if search.is_empty() {
        let view = |resolution| {
            scoped(&preset_jql(
                query.preset,
                &query.statuses,
                query.current_sprint,
                resolution,
            ))
        };
        return match view(false) {
            Err(error) if error.contains("statusCategory") => view(true),
            other => other,
        }
        .map(plain);
    }
    let sprint = |jql: &str| {
        if query.current_sprint {
            scoped(&with_current_sprint(jql))
        } else {
            scoped(jql)
        }
    };
    if query.jql {
        return sprint(search).map(plain);
    }
    let projects = project.map_or_else(|| query.projects.clone(), |(_, key)| vec![key.clone()]);
    by_input(search, &projects, &sprint)
}

/// A filter that the user named.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub id: String,
    pub name: String,
    pub jql: String,
}

/// Keep `filter` among `saved`: in the place of the one with its id, or at the end.
///
/// # Errors
///
/// When it has no name or no JQL, the name is taken, or there is no room.
pub fn save(saved: &mut Vec<Saved>, filter: Saved) -> Result<(), &'static str> {
    let filter = Saved {
        id: filter.id,
        name: filter.name.trim().to_owned(),
        jql: filter.jql.trim().to_owned(),
    };
    let fits = !filter.name.is_empty()
        && filter.name.chars().count() <= MAX_NAME
        && !filter.jql.is_empty()
        && filter.jql.len() <= MAX_JQL;
    if !fits {
        return Err("Invalid saved Jira filter.");
    }
    let name = filter.name.to_lowercase();
    if saved
        .iter()
        .any(|one| one.id != filter.id && one.name.to_lowercase() == name)
    {
        return Err("A saved filter with this name already exists.");
    }
    if let Some(there) = saved.iter_mut().find(|one| one.id == filter.id) {
        *there = filter;
    } else if saved.len() >= MAX_SAVED {
        return Err("Saved Jira filter limit reached.");
    } else {
        saved.push(filter);
    }
    Ok(())
}

/// A filter that the user marked as a favourite in Jira.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Favourite {
    pub id: String,
    pub name: String,
    pub jql: String,
}

/// The favourites of the user, and whether some were left out.
///
/// # Errors
///
/// What is missing to ask Jira, or what it answered.
pub fn favourites(env: Env) -> Result<(Vec<Favourite>, bool), String> {
    let service = configured(Tracker::Jira, env)?;
    let url = service.url("/rest/api/3/filter/favourite?expand=jql");
    let answer = ask(&service, "GET", &url, None)?;
    let listed = answer
        .as_array()
        .ok_or_else(|| tr("Jira returned an invalid favourite filter list."))?;
    let text = |value: &Value| value.as_str().unwrap_or_default().trim().to_owned();
    let mut found: Vec<Favourite> = Vec::new();
    let mut truncated = false;
    for one in listed {
        let id = one["id"]
            .as_u64()
            .map_or_else(|| text(&one["id"]), |id| id.to_string());
        let favourite = Favourite {
            id,
            name: text(&one["name"]),
            jql: text(&one["jql"]),
        };
        if favourite.id.is_empty() || favourite.name.is_empty() || favourite.jql.is_empty() {
            truncated = true;
        } else if found.len() == MAX_FAVOURITES {
            truncated = true;
            break;
        } else if !found.iter().any(|there| there.id == favourite.id) {
            found.push(favourite);
        }
    }
    Ok((found, truncated))
}

/// The projects of Jira, each as its id, its key and its name.
///
/// # Errors
///
/// What is missing to ask Jira, or what it answered.
pub fn projects(env: Env) -> Result<Vec<(String, String, String)>, String> {
    let service = configured(Tracker::Jira, env)?;
    // Server has the classic resource, which gives them all at once.
    let url = service.url(if service.server {
        "/rest/api/3/project"
    } else {
        "/rest/api/3/project/search?maxResults=100&orderBy=name"
    });
    let answer = ask(&service, "GET", &url, None)?;
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let listed = if service.server {
        &answer
    } else {
        &answer["values"]
    };
    Ok(listed
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|one| Some((text(&one["id"])?, text(&one["key"])?, text(&one["name"])?)))
        .collect())
}

/// The statuses of these issues: those to do first, then those in progress, then those done, each by name.
pub fn statuses(tickets: &[Ticket]) -> Vec<String> {
    let place = |category: &str| match category {
        "new" => 0,
        "indeterminate" => 1,
        "done" => 2,
        _ => 3,
    };
    let mut found: Vec<(usize, String, String)> = tickets
        .iter()
        .filter(|ticket| ticket.tracker == Tracker::Jira && !ticket.state.is_empty())
        .map(|ticket| {
            let name = ticket.state.clone();
            (place(&ticket.category), name.to_lowercase(), name)
        })
        .collect();
    found.sort();
    found.dedup_by(|a, b| a.2 == b.2);
    found.into_iter().map(|(_, _, name)| name).collect()
}

/// A column of the board of a project, and the ids of the statuses it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    pub statuses: Vec<String>,
}

/// The columns of the board of the project with `key`. Without a picker of boards, a project that has not exactly
/// one board has none.
///
/// # Errors
///
/// What is missing to ask Jira, or what it answered.
pub fn columns(env: Env, key: &str) -> Result<Vec<Column>, String> {
    let service = configured(Tracker::Jira, env)?;
    let get = |path: String| ask(&service, "GET", &service.url(&path), None);
    let boards = get(format!(
        "/rest/agile/1.0/board?projectKeyOrId={}&maxResults=2",
        encoded(key)
    ))?;
    let listed = boards["values"].as_array().map_or(0, Vec::len);
    let total = boards["total"].as_u64();
    let single = listed == 1
        && boards["isLast"] != false
        && (total == Some(1) || (total.is_none() && boards["isLast"] == true));
    let id = boards["values"][0]["id"].as_u64();
    let Some(id) = id.filter(|_| single) else {
        return Ok(Vec::new());
    };
    let board = get(format!("/rest/agile/1.0/board/{id}/configuration"))?;
    let mut seen: Vec<String> = Vec::new();
    Ok(board["columnConfig"]["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|column| {
            let name = column["name"].as_str()?.trim().to_owned();
            let statuses: Vec<String> = column["statuses"]
                .as_array()?
                .iter()
                .filter_map(|status| status["id"].as_str().map(str::to_owned))
                .filter(|id| !seen.contains(id))
                .collect();
            seen.extend(statuses.iter().cloned());
            (!name.is_empty()).then_some(Column { name, statuses })
        })
        .collect())
}

/// One lane of the board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// Names the lane across changes of the board.
    pub key: String,
    pub name: String,
    pub statuses: Vec<String>,
    /// It is a column of the board in Jira, not a status that no column holds.
    pub from_board: bool,
    pub tickets: Vec<Ticket>,
}

/// The lanes of these issues: the columns of the board, with a lane for each status that none holds; without a board,
/// a lane for each status. A column without issues stays, to drop onto.
pub fn sections(tickets: &[Ticket], columns: &[Column]) -> Vec<Section> {
    let mut sections: Vec<Section> = Vec::new();
    for column in columns {
        let mut statuses = column.statuses.clone();
        statuses.sort();
        let mut key = if statuses.is_empty() {
            format!("column:{}:{}", sections.len(), column.name)
        } else {
            format!("column:{}", statuses.join(","))
        };
        if sections.iter().any(|section| section.key == key) {
            key = format!("{key}#{}", sections.len());
        }
        sections.push(Section {
            key,
            name: column.name.clone(),
            statuses: column.statuses.clone(),
            from_board: true,
            tickets: Vec::new(),
        });
    }
    let jira = || tickets.iter().filter(|one| one.tracker == Tracker::Jira);
    let mut extras: Vec<Section> = self::statuses(tickets)
        .into_iter()
        .map(|name| Section {
            key: format!("status:{name}"),
            name,
            statuses: Vec::new(),
            from_board: false,
            tickets: Vec::new(),
        })
        .collect();
    if !columns.is_empty() {
        extras.sort_by_key(|section| section.name.to_lowercase());
    }
    for ticket in jira() {
        let held = sections
            .iter_mut()
            .find(|section| section.statuses.contains(&ticket.status));
        if let Some(section) = held {
            section.tickets.push(ticket.clone());
        } else if let Some(extra) = extras.iter_mut().find(|extra| extra.name == ticket.state) {
            if !extra.statuses.contains(&ticket.status) {
                extra.statuses.push(ticket.status.clone());
            }
            extra.tickets.push(ticket.clone());
        }
    }
    extras.retain(|extra| !extra.tickets.is_empty());
    sections.extend(extras);
    sections
}

/// A change of status that Jira offers for an issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transition {
    pub id: String,
    pub name: String,
    /// The id and the name of the status it leads to.
    pub to: (String, String),
    /// What has to be said with it.
    pub required: Vec<Extra>,
    /// The required fields that cannot be asked for here, by name.
    pub unsupported: Vec<String>,
}

/// The changes of status that Jira offers for the issue `key`.
///
/// # Errors
///
/// What is missing to ask Jira, or what it answered.
pub fn transitions(env: Env, key: &str) -> Result<Vec<Transition>, String> {
    let service = configured(Tracker::Jira, env)?;
    let key = checked(key)?;
    let url = service.url(&format!(
        "/rest/api/3/issue/{key}/transitions?expand=transitions.fields"
    ));
    let answer = ask(&service, "GET", &url, None)?;
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    Ok(answer["transitions"]
        .as_array()
        .ok_or_else(|| tr("the answer has no states"))?
        .iter()
        .map(|one| {
            let (mut required, mut unsupported) = (Vec::new(), Vec::new());
            for (field_key, field) in one["fields"].as_object().into_iter().flatten() {
                if field["required"] != true || field["hasDefaultValue"] == true {
                    continue;
                }
                let mut field = field.clone();
                field["key"] = Value::from(field_key.clone());
                // Orca cannot collect a person here.
                let person = field["schema"]["type"] == "user";
                match extra(&field, &[]).filter(|_| !person) {
                    Some(extra) => required.push(extra),
                    None => unsupported.push(text(&field["name"])),
                }
            }
            Transition {
                id: text(&one["id"]),
                name: text(&one["name"]),
                to: (text(&one["to"]["id"]), text(&one["to"]["name"])),
                required,
                unsupported,
            }
        })
        .collect())
}

/// Those of `transitions` that lead into `section`.
pub fn into_section(transitions: Vec<Transition>, section: &Section) -> Vec<Transition> {
    let mut statuses: Vec<&String> = section.tickets.iter().map(|one| &one.status).collect();
    if section.from_board {
        statuses.extend(&section.statuses);
    }
    let by_id = transitions.iter().any(|one| statuses.contains(&&one.to.0));
    transitions
        .into_iter()
        .filter(|one| {
            if by_id || section.from_board {
                statuses.contains(&&one.to.0)
            } else {
                one.to.1 == section.name
            }
        })
        .collect()
}

/// Move the issue `key` through the transition `id`, with what was typed for its fields.
///
/// # Errors
///
/// What is missing to ask Jira, or what it answered.
pub fn transition(env: Env, key: &str, id: &str, fields: &[(Extra, String)]) -> Result<(), String> {
    let service = configured(Tracker::Jira, env)?;
    let key = checked(key)?;
    let url = service.url(&format!("/rest/api/3/issue/{key}/transitions"));
    let mut body = json!({"transition": {"id": id}});
    for (field, typed) in fields {
        let Some(value) = value_of(&service, field, typed) else {
            return Err(trf("Fill in {}", &[&field.name]));
        };
        body["fields"][&field.key] = value;
    }
    ask(&service, "POST", &url, Some(&body)).map(|_| ())
}

#[cfg(test)]
#[path = "jira_search/tests.rs"]
mod tests;
