//! `orcxide linear` beyond one issue at a time: relations, custom views, the filtered list, `save-issue` and
//! `connect`.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917b: `src/cli/specs/linear-mcp.ts`,
//! `src/cli/linear/linear-connect.ts`, `src/cli/linear/linear-format.ts`, `src/cli/linear/linear-view-format.ts`,
//! `src/cli/linear/linear-relation-write.ts` and `src/main/linear/issues/mcp-issue-list-filter.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;
use std::io::Read as _;

use orcxide_core::SecretTools;
use serde_json::{Value, json};

use super::super::{Call, Failure, Reply, confirmed, environment, safe, text_or_file};
use super::{
    array, ask, found, id_of, identifier, label_ids, made, me, number, of_team, or, priority_name,
    priority_of, reply, string, team_of, update,
};
use crate::github::forges::Env;
use crate::github::trackers::{Tracker, configured, graphql};
use crate::integrations::{self, SignIn};

fn row(issue: &Value) -> String {
    format!(
        "{:<10} {:<14} {:<18} {}",
        string(&issue["identifier"]),
        or(&issue["state"]["name"], "unknown"),
        or(&issue["assignee"]["displayName"], "unassigned"),
        string(&issue["title"]),
    )
}

fn truncation(mut text: String, shown: usize, truncated: bool) -> String {
    if truncated {
        let _ = write!(text, "\ntruncated: showing {shown}");
    }
    text
}

/// The id of a project, given as its id or its exact name.
pub(super) fn project_id(env: Env, wanted: &str) -> Result<Value, Failure> {
    let filter = if is_uuid(wanted) {
        json!({"id": {"eq": wanted}})
    } else {
        json!({"name": {"eqIgnoreCase": wanted}})
    };
    let answer = ask(
        env,
        "query($filter: ProjectFilter) { projects(filter: $filter, first: 2) { nodes { id name } } }",
        &json!({ "filter": filter }),
    )?;
    match &array(&answer["projects"]["nodes"])[..] {
        [one] => Ok(one["id"].clone()),
        [] => Err(Failure::argument(format!("No Linear project {wanted}."))),
        _ => Err(Failure::argument(format!(
            "Several Linear projects are named {wanted}: give the id."
        ))),
    }
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.char_indices().all(|(at, c)| match at {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// Orca's `--type`, as what it is called in a reply.
fn relationship(word: &str) -> Result<&'static str, Failure> {
    match word {
        "blocks" => Ok("blocks"),
        "blocked-by" => Ok("blockedBy"),
        "related" => Ok("relatedTo"),
        "duplicate-of" => Ok("duplicateOf"),
        _ => Err(Failure::argument(
            "--type must be blocks, blocked-by, related, or duplicate-of",
        )),
    }
}

const RELATIONS: &str = "relations(first: 100) { nodes { id type relatedIssue { id } } } inverseRelations(first: 100) { nodes { id type issue { id } } }";

/// The relation of `kind` from `issue` to `other`, if there is one.
fn relation_between(issue: &Value, kind: &str, other: &Value) -> Option<Value> {
    let outward = |of: &str| {
        array(&issue["relations"]["nodes"])
            .into_iter()
            .find(|r| r["type"] == of && r["relatedIssue"]["id"] == *other)
    };
    let inward = |of: &str| {
        array(&issue["inverseRelations"]["nodes"])
            .into_iter()
            .find(|r| r["type"] == of && r["issue"]["id"] == *other)
    };
    match kind {
        "blocks" => outward("blocks"),
        "blockedBy" => inward("blocks"),
        "duplicateOf" => outward("duplicate"),
        _ => outward("related").or_else(|| inward("related")),
    }
}

fn relation(call: &Call, env: Env, adding: bool) -> Result<Reply, Failure> {
    let kind = relationship(call.required("type")?)?;
    let related = call.required("related")?;
    let issue = found(env, &identifier(call)?, RELATIONS)?;
    let other = found(env, related, "")?;
    let existing = relation_between(&issue, kind, &other["id"]);
    let already = existing.is_some() == adding;
    let (name, theirs) = (string(&issue["identifier"]), string(&other["identifier"]));
    if !already && adding {
        let (from, to) = if kind == "blockedBy" {
            (&other["id"], &issue["id"])
        } else {
            (&issue["id"], &other["id"])
        };
        let of = match kind {
            "blocks" | "blockedBy" => "blocks",
            "duplicateOf" => "duplicate",
            _ => "related",
        };
        let answer = ask(
            env,
            "mutation($input: IssueRelationCreateInput!) { issueRelationCreate(input: $input) { success } }",
            &json!({"input": {"issueId": from, "relatedIssueId": to, "type": of}}),
        )?;
        made(&answer, "issueRelationCreate")?;
    } else if let Some(existing) = existing.filter(|_| !adding) {
        confirmed(call, &format!("the relation {name} {kind} {theirs}"))?;
        let answer = ask(
            env,
            "mutation($id: String!) { issueRelationDelete(id: $id) { success } }",
            &json!({"id": existing["id"]}),
        )?;
        made(&answer, "issueRelationDelete")?;
    }
    let verb = if adding { "Added" } else { "Removed" };
    let suffix = match (already, adding) {
        (false, _) => "",
        (true, true) => " (already present)",
        (true, false) => " (already absent)",
    };
    Ok(reply(
        json!({"issue": {"identifier": name}, "relatedIssue": {"identifier": theirs},
            "relation": {"relationship": kind}, "meta": {"alreadySet": already}}),
        format!("{verb} {name} {kind} {theirs}{suffix}."),
    ))
}

pub(super) fn add_relation(call: &Call, env: Env) -> Result<Reply, Failure> {
    relation(call, env, true)
}

pub(super) fn remove_relation(call: &Call, env: Env) -> Result<Reply, Failure> {
    relation(call, env, false)
}

const VIEW: &str =
    "id name description modelName shared slugId team { id key name } owner { displayName }";

fn view_model(view: &Value) -> String {
    string(&view["modelName"]).to_ascii_lowercase()
}

fn model_wanted<'a>(call: &'a Call) -> Result<Option<&'a str>, Failure> {
    match call.optional("model") {
        None | Some("all") => Ok(None),
        Some(model @ ("issue" | "project")) => Ok(Some(model)),
        Some(_) => Err(Failure::argument("--model must be issue, project, or all")),
    }
}

fn view_record(view: &Value) -> Value {
    let mut record = view.clone();
    record["model"] = json!(view_model(view));
    record
}

pub(super) fn views(call: &Call, env: Env) -> Result<Reply, Failure> {
    let model = model_wanted(call)?;
    let limit = call.positive("limit")?.unwrap_or(50).min(50);
    let answer = ask(
        env,
        &format!(
            "query {{ customViews(first: 100, orderBy: updatedAt) {{ nodes {{ {VIEW} }} pageInfo {{ hasNextPage }} }} }}"
        ),
        &json!({}),
    )?;
    let mut found: Vec<Value> = array(&answer["customViews"]["nodes"])
        .iter()
        .map(view_record)
        .filter(|view| model.is_none_or(|model| view["model"] == model))
        .collect();
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let truncated = found.len() > limit || answer["customViews"]["pageInfo"]["hasNextPage"] == true;
    found.truncate(limit);
    let text = if found.is_empty() {
        "No Linear custom views found.".to_owned()
    } else {
        let rows = found.iter().map(|view| {
            let team = view["team"]["key"]
                .as_str()
                .map_or_else(String::new, |key| format!(" [{}]", safe(key)));
            format!(
                "{:<8} {:<32} {}{team}",
                string(&view["model"]),
                string(&view["name"]),
                string(&view["id"])
            )
        });
        truncation(rows.collect::<Vec<_>>().join("\n"), found.len(), truncated)
    };
    Ok(reply(json!({"views": found, "truncated": truncated}), text))
}

/// The view that `<id|url>` names, with `more` of it.
fn view(call: &Call, env: Env, more: &str) -> Result<Value, Failure> {
    let given = call.required("id")?;
    let id = given.split_once("/view/").map_or(given, |(_, rest)| {
        rest.split(['/', '?', '#']).next().unwrap_or(rest)
    });
    let query = format!("query($id: String!) {{ customView(id: $id) {{ {VIEW} {more} }} }}");
    let mut answer = ask(env, &query, &json!({ "id": id }))?;
    let view = answer["customView"].take();
    if view["id"].is_null() {
        return Err(Failure::new(
            "linear_view_not_found",
            format!("No Linear custom view {id}."),
        ));
    }
    Ok(view)
}

pub(super) fn view_show(call: &Call, env: Env) -> Result<Reply, Failure> {
    let model = model_wanted(call)?;
    let view = view_record(&view(call, env, "")?);
    if model.is_some_and(|model| view["model"] != model) {
        return Err(Failure::new(
            "linear_view_not_found",
            "The custom view is of the other model.",
        ));
    }
    let mut text = format!(
        "{} ({})\nID: {}",
        string(&view["name"]),
        string(&view["model"]),
        string(&view["id"])
    );
    if let Some(description) = view["description"].as_str().filter(|d| !d.is_empty()) {
        let _ = write!(text, "\nDescription: {}", safe(description));
    }
    let team = &view["team"];
    if let Some(key) = team["key"].as_str() {
        let _ = write!(text, "\nTeam: {} ({})", safe(key), string(&team["name"]));
    }
    if let Some(owner) = view["owner"]["displayName"].as_str() {
        let _ = write!(text, "\nOwner: {}", safe(owner));
    }
    if let Some(shared) = view["shared"].as_bool() {
        let _ = write!(text, "\nShared: {}", if shared { "yes" } else { "no" });
    }
    Ok(reply(json!({ "view": view }), text))
}

/// The issues or projects of a view: what they are, whether more are left, and the view.
fn held(
    call: &Call,
    env: Env,
    what: &str,
    fields: &str,
    most: u64,
) -> Result<(Vec<Value>, bool, Value), Failure> {
    let limit = call.positive("limit")?.unwrap_or(most).min(most);
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let mut after = Value::Null;
    let mut found = Vec::new();
    loop {
        let page = (limit - found.len()).min(100);
        let more = format!(
            "{what}(first: {page}, after: $after) {{ nodes {{ {fields} }} pageInfo {{ hasNextPage endCursor }} }}"
        );
        let given = call.required("id")?;
        let id = given.split_once("/view/").map_or(given, |(_, rest)| {
            rest.split(['/', '?', '#']).next().unwrap_or(rest)
        });
        let query = format!(
            "query($id: String!, $after: String) {{ customView(id: $id) {{ id {more} }} }}"
        );
        let answer = ask(env, &query, &json!({"id": id, "after": after}))?;
        let view = &answer["customView"];
        if view["id"].is_null() {
            return Err(Failure::new(
                "linear_view_not_found",
                format!("No Linear custom view {id}."),
            ));
        }
        found.extend(array(&view[what]["nodes"]));
        let next = view[what]["pageInfo"]["hasNextPage"] == true;
        if !next || found.len() >= limit {
            return Ok((found, next, view["id"].clone()));
        }
        after = view[what]["pageInfo"]["endCursor"].clone();
    }
}

pub(super) fn view_issues(call: &Call, env: Env) -> Result<Reply, Failure> {
    const FIELDS: &str = "identifier title url priority state { name } assignee { displayName }";
    let (mut issues, truncated, view) = held(call, env, "issues", FIELDS, 216)?;
    for issue in &mut issues {
        issue["priorityLabel"] = json!(priority_name(issue["priority"].as_u64().unwrap_or(0)));
    }
    let text = if issues.is_empty() {
        "No Linear issues found in custom view.".to_owned()
    } else {
        let rows = issues.iter().map(|issue| {
            format!(
                "{:<10} {:<14} {:<8} {:<16} {}",
                string(&issue["identifier"]),
                string(&issue["state"]["name"]),
                string(&issue["priorityLabel"]),
                or(&issue["assignee"]["displayName"], "unassigned"),
                string(&issue["title"]),
            )
        });
        truncation(rows.collect::<Vec<_>>().join("\n"), issues.len(), truncated)
    };
    Ok(reply(
        json!({"viewId": view, "issues": issues, "truncated": truncated}),
        text,
    ))
}

pub(super) fn view_projects(call: &Call, env: Env) -> Result<Reply, Failure> {
    const FIELDS: &str = "id name url status { name }";
    let (projects, truncated, view) = held(call, env, "projects", FIELDS, 50)?;
    let text = if projects.is_empty() {
        "No Linear projects found in custom view.".to_owned()
    } else {
        let rows = projects.iter().map(|project| {
            format!(
                "{:<32} {:<14} {}",
                string(&project["name"]),
                string(&project["status"]["name"]),
                string(&project["id"])
            )
        });
        truncation(
            rows.collect::<Vec<_>>().join("\n"),
            projects.len(),
            truncated,
        )
    };
    Ok(reply(
        json!({"viewId": view, "projects": projects, "truncated": truncated}),
        text,
    ))
}

/// A filter by the name of something, or by its id; `key` and `version` name it too.
fn named(value: &str, key: bool, version: bool) -> Vec<Value> {
    let mut any = Vec::new();
    if is_uuid(value) {
        any.push(json!({"id": {"eq": value}}));
    }
    any.push(json!({"name": {"eqIgnoreCase": value}}));
    if key {
        any.push(json!({"key": {"eqIgnoreCase": value}}));
    }
    if version {
        any.push(json!({"version": {"eqIgnoreCase": value}}));
    }
    any
}

fn user_filter(value: &str) -> Value {
    if value == "null" {
        return json!({"null": true});
    }
    if value.eq_ignore_ascii_case("me") {
        return json!({"isMe": {"eq": true}});
    }
    let mut any = Vec::new();
    if is_uuid(value) {
        any.push(json!({"id": {"eq": value}}));
    }
    for field in ["displayName", "name", "email"] {
        any.push(json!({ field: {"eqIgnoreCase": value} }));
    }
    json!({ "or": any })
}

/// The filter of `list-issues`.
fn issue_filter(call: &Call) -> Result<Value, Failure> {
    let mut filter = json!({});
    if let Some(team) = call.optional("team") {
        filter["team"] = json!({"or": named(team, true, false)});
    }
    if let Some(cycle) = call.optional("cycle") {
        filter["cycle"] = if cycle == "null" {
            json!({"null": true})
        } else {
            json!({"or": named(cycle, false, false)})
        };
    }
    if let Some(label) = call.optional("label") {
        filter["labels"] = json!({"some": {"or": named(label, false, false)}});
    }
    if let Some(query) = call.optional("query") {
        filter["searchableContent"] = json!({ "contains": query });
    }
    if let Some(state) = call.optional("state") {
        filter["state"] = if state.eq_ignore_ascii_case("open") {
            json!({"type": {"nin": ["completed", "canceled"]}})
        } else {
            let mut any = named(state, false, false);
            any.push(json!({"type": {"eqIgnoreCase": state}}));
            json!({ "or": any })
        };
    }
    if let Some(project) = call.optional("project") {
        filter["project"] = if project == "null" {
            json!({"null": true})
        } else {
            let mut any = named(project, false, false);
            any.push(json!({"slugId": {"eqIgnoreCase": project}}));
            json!({ "or": any })
        };
    }
    if let Some(release) = call.optional("release") {
        filter["releases"] = json!({"some": {"or": named(release, false, true)}});
    }
    for flag in ["assignee", "delegate"] {
        if let Some(user) = call.optional(flag) {
            filter[flag] = user_filter(user);
        }
    }
    if let Some(parent) = call.optional("parent-id") {
        filter["parent"] = if parent == "null" {
            json!({"null": true})
        } else {
            json!({"id": {"eq": parent}})
        };
    }
    if let Some(priority) = call.optional("priority") {
        let priority: u8 = priority
            .parse()
            .ok()
            .filter(|&priority| priority <= 4)
            .ok_or_else(|| Failure::argument("--priority must be 0-4"))?;
        filter["priority"] = json!({ "eq": priority });
    }
    for (flag, field) in [("created-at", "createdAt"), ("updated-at", "updatedAt")] {
        if let Some(since) = call.optional(flag) {
            filter[field] = json!({ "gte": since });
        }
    }
    Ok(filter)
}

pub(super) fn list_issues(call: &Call, env: Env) -> Result<Reply, Failure> {
    let filter = issue_filter(call)?;
    let order = match call.optional("order-by") {
        None => "updatedAt",
        Some(order @ ("createdAt" | "updatedAt")) => order,
        Some(_) => {
            return Err(Failure::argument(
                "--order-by must be createdAt or updatedAt",
            ));
        }
    };
    let limit = call
        .positive("limit")?
        .map(|limit| usize::try_from(limit).unwrap_or(usize::MAX));
    let archived = call.has("include-archived");
    let mut after = json!(call.optional("cursor"));
    let mut issues: Vec<Value> = Vec::new();
    let (more, cursor) = loop {
        let page = limit.map_or(100, |limit| (limit - issues.len()).min(100));
        let query = format!(
            "query($filter: IssueFilter, $first: Int!, $after: String, $archived: Boolean) {{ issues(filter: $filter, first: $first, after: $after, includeArchived: $archived, orderBy: {order}) {{ nodes {{ identifier title url priority state {{ id name type }} assignee {{ id displayName }} team {{ id key }} }} pageInfo {{ hasNextPage endCursor }} }} }}"
        );
        let answer = ask(
            env,
            &query,
            &json!({"filter": filter, "first": page, "after": after, "archived": archived}),
        )?;
        issues.extend(array(&answer["issues"]["nodes"]));
        let next = answer["issues"]["pageInfo"]["hasNextPage"] == true;
        after = answer["issues"]["pageInfo"]["endCursor"].clone();
        if !next || limit.is_some_and(|limit| issues.len() >= limit) {
            break (next, after);
        }
    };
    for issue in &mut issues {
        issue["priorityLabel"] = json!(priority_name(issue["priority"].as_u64().unwrap_or(0)));
    }
    let text = if issues.is_empty() {
        "No Linear issues found.".to_owned()
    } else {
        let rows = issues.iter().map(row).collect::<Vec<_>>().join("\n");
        truncation(rows, issues.len(), more)
    };
    let cursor = if more { cursor } else { Value::Null };
    Ok(reply(
        json!({"issues": issues, "truncated": more,
            "meta": {"limit": limit, "returned": issues.len(), "hasMore": more, "cursor": cursor}}),
        text,
    ))
}

const SAVED: &str = "title description estimate dueDate priority project { id name } parent { id identifier } assignee { id displayName } state { id name } labels { nodes { id name } } team { id key }";

/// The text of `--description`, or of `--body` and `--body-file`.
fn description(call: &Call) -> Result<Option<String>, Failure> {
    match (
        call.allowing_empty("description"),
        text_or_file(call, "body")?,
    ) {
        (Some(_), Some(_)) => Err(Failure::argument("Pass --description or --body, not both.")),
        (Some(text), None) => Ok(Some(text.to_owned())),
        (None, body) => Ok(body),
    }
}

/// What the flags of `save-issue` set on an issue of `team`. The word `null` clears.
fn saved_input(call: &Call, env: Env, team: &str) -> Result<Value, Failure> {
    let mut input = json!({});
    let optional = |value: &str| (value != "null").then(|| value.to_owned());
    if let Some(title) = call.optional("title") {
        input["title"] = json!(title);
    }
    if let Some(text) = description(call)? {
        input["description"] = json!(text);
    }
    if let Some(wanted) = call.optional("state") {
        let (_, states) = of_team(env, team, "states", "id name type")?;
        input["stateId"] = id_of(&states, wanted, "state")?;
    }
    if let Some(user) = call.optional("assignee") {
        input["assigneeId"] = match user {
            "null" => Value::Null,
            "me" => me(env)?,
            user => json!(user),
        };
    }
    if let Some(priority) = call.optional("priority") {
        input["priority"] = json!(priority_of(priority)?);
    }
    if let Some(estimate) = call.optional("estimate") {
        input["estimate"] = json!(optional(estimate).map(|text| number(&text)).transpose()?);
    }
    if let Some(date) = call.optional("due-date") {
        input["dueDate"] = json!(optional(date));
    }
    if !call.all("label").is_empty() {
        input["labelIds"] = json!(label_ids(env, team, &call.all("label"))?);
    }
    if let Some(project) = call.optional("project") {
        input["projectId"] = match project {
            "null" => Value::Null,
            project => project_id(env, project)?,
        };
    }
    if let Some(parent) = call.optional("parent-id") {
        input["parentId"] = match parent {
            "null" => Value::Null,
            parent => found(env, parent, "")?["id"].take(),
        };
    }
    Ok(input)
}

/// What of `issue` is written over by `input`.
fn overwritten(issue: &Value, input: &Value) -> Vec<String> {
    let mut lost = Vec::new();
    let text = |value: &Value| value.as_str().filter(|text| !text.is_empty()).map(safe);
    for (field, what, before) in [
        ("title", "title", &issue["title"]),
        ("description", "description", &issue["description"]),
        ("dueDate", "due date", &issue["dueDate"]),
        ("assigneeId", "assignee", &issue["assignee"]["id"]),
        ("projectId", "project", &issue["project"]["id"]),
        ("parentId", "parent", &issue["parent"]["id"]),
    ] {
        if let Some(new) = input.get(field)
            && new != before
            && let Some(before) = text(before)
        {
            let shown = match field {
                "assigneeId" => string(&issue["assignee"]["displayName"]),
                "projectId" => string(&issue["project"]["name"]),
                "parentId" => string(&issue["parent"]["identifier"]),
                _ => before,
            };
            lost.push(format!("the {what} {shown}"));
        }
    }
    if let Some(new) = input.get("estimate")
        && !issue["estimate"].is_null()
        && new.as_f64() != issue["estimate"].as_f64()
    {
        lost.push(format!("the estimate {}", issue["estimate"]));
    }
    if let Some(new) = input.get("labelIds") {
        let dropped: Vec<String> = array(&issue["labels"]["nodes"])
            .iter()
            .filter(|label| !array(new).contains(&label["id"]))
            .map(|label| string(&label["name"]))
            .collect();
        if !dropped.is_empty() {
            lost.push(format!("the labels {}", dropped.join(", ")));
        }
    }
    lost
}

pub(super) fn save_issue(call: &Call, env: Env) -> Result<Reply, Failure> {
    let update_of = if call.has("id") || call.has("current") {
        Some(found(env, &identifier(call)?, SAVED)?)
    } else {
        None
    };
    let answer_fields = "issue { identifier title url parent { identifier } project { name } }";
    if let Some(issue) = update_of {
        let team = issue["team"]["id"].as_str().unwrap_or_default();
        let input = saved_input(call, env, team)?;
        if input.as_object().is_some_and(serde_json::Map::is_empty) {
            return Err(Failure::argument("Nothing to change was given."));
        }
        let lost = overwritten(&issue, &input);
        if !lost.is_empty() {
            confirmed(call, &lost.join(", "))?;
        }
        update(env, &issue["id"], &input)?;
        let identifier = string(&issue["identifier"]);
        let title = string(input.get("title").unwrap_or_else(|| &issue["title"]));
        return Ok(reply(
            json!({"issue": {"identifier": identifier, "title": title}, "meta": {"created": false}}),
            format!("Saved {identifier}: {title}."),
        ));
    }
    let (Some(team), Some(_)) = (call.optional("team"), call.optional("title")) else {
        return Err(Failure::argument(
            "A new issue requires --team and --title.",
        ));
    };
    let team = team_of(env, team)?;
    let team = team["id"].as_str().unwrap_or_default();
    let mut input = saved_input(call, env, team)?;
    input["teamId"] = json!(team);
    if let Some(write) = call.optional("write-id") {
        input["id"] = json!(write);
    }
    let query = format!(
        "mutation($input: IssueCreateInput!) {{ issueCreate(input: $input) {{ success {answer_fields} }} }}"
    );
    let mut answer = ask(env, &query, &json!({ "input": input }))?;
    made(&answer, "issueCreate")?;
    let issue = answer["issueCreate"]["issue"].take();
    let parent = issue["parent"]["identifier"]
        .as_str()
        .map_or_else(String::new, |parent| format!(" under {}", safe(parent)));
    let project = issue["project"]["name"]
        .as_str()
        .map_or_else(String::new, |project| format!(" in {}", safe(project)));
    let text = format!(
        "Created {}{parent}{project}: {}.",
        string(&issue["identifier"]),
        string(&issue["title"])
    );
    Ok(reply(
        json!({"issue": issue, "meta": {"created": true}}),
        text,
    ))
}

/// Read a key from the standard input, ask Linear whose it is, and keep it as the window does.
pub(super) fn connect(_call: &Call) -> Result<Reply, Failure> {
    let usage = "Pipe a Linear API key into the command: orcxide linear connect < key-file";
    let input = std::io::stdin();
    if std::io::IsTerminal::is_terminal(&input) {
        return Err(Failure::argument(usage));
    }
    let mut key = String::new();
    input
        .lock()
        .take(1025)
        .read_to_string(&mut key)
        .map_err(Failure::runtime)?;
    let key = key.trim();
    if key.is_empty() || key.len() > 1024 || key.contains(char::is_whitespace) {
        return Err(Failure::argument(usage));
    }
    let viewer = viewer_of(key, &environment)?;
    let file = integrations::file_of_user()
        .ok_or_else(|| Failure::runtime("there is no home directory"))?;
    integrations::connect(
        &file,
        &SecretTools::default(),
        &SignIn::Linear(key.to_owned()),
    )
    .map_err(|error| Failure::new("linear_connect_failed", error))?;
    let name = string(&viewer["organization"]["name"]);
    let account = or(
        &viewer["email"],
        viewer["displayName"].as_str().unwrap_or_default(),
    );
    Ok(reply(
        json!({"ok": true, "viewer": {"organizationName": name, "email": viewer["email"],
            "displayName": viewer["displayName"]}}),
        format!("Connected Linear workspace {name} as {account}."),
    ))
}

/// Whom Linear says `key` is of. The key is taken out of what Linear says of a failure.
fn viewer_of(key: &str, env: Env) -> Result<Value, Failure> {
    let with_key = |name: &str| {
        if name == "ORCXIDE_LINEAR_API_KEY" {
            Some(key.to_owned())
        } else {
            env(name)
        }
    };
    let failed = |error: String| {
        Failure::new(
            "linear_connect_failed",
            format!("Could not connect Linear: {}", error.replace(key, "<key>")),
        )
    };
    let service = configured(Tracker::Linear, &with_key).map_err(failed)?;
    let mut answer = graphql(
        &service,
        "query { viewer { displayName email organization { name } } }",
        &json!({}),
    )
    .map_err(failed)?;
    let viewer = answer["viewer"].take();
    if viewer["organization"]["name"].is_null() {
        return Err(failed("Linear did not say whose the key is".to_owned()));
    }
    Ok(viewer)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::super::test_call;
    use super::*;
    use crate::github::trackers::tests::{answering, env};

    #[test]
    fn a_relation_is_found_in_the_direction_of_its_type() {
        let issue = json!({"relations": {"nodes": [{"id": "r1", "type": "blocks", "relatedIssue": {"id": "b"}}]},
            "inverseRelations": {"nodes": [{"id": "r2", "type": "blocks", "issue": {"id": "c"}},
                {"id": "r3", "type": "related", "issue": {"id": "d"}}]}});
        let id = |kind, other: &str| {
            relation_between(&issue, kind, &json!(other)).map(|found| found["id"].clone())
        };
        assert_eq!(id("blocks", "b"), Some(json!("r1")));
        assert_eq!(id("blockedBy", "b"), None);
        assert_eq!(id("blockedBy", "c"), Some(json!("r2")));
        assert_eq!(id("relatedTo", "d"), Some(json!("r3")));
        assert_eq!(id("duplicateOf", "b"), None);
    }

    #[test]
    fn the_filter_of_a_list_says_what_the_flags_say() {
        let words = [
            "--state",
            "open",
            "--assignee",
            "me",
            "--priority",
            "1",
            "--cycle",
            "null",
        ];
        let call = test_call("linear list-issues", Path::new("/"), &words);
        assert_eq!(
            issue_filter(&call).expect("filter"),
            json!({"state": {"type": {"nin": ["completed", "canceled"]}}, "assignee": {"isMe": {"eq": true}},
                "priority": {"eq": 1}, "cycle": {"null": true}})
        );
        let call = test_call("linear list-issues", Path::new("/"), &["--priority", "7"]);
        assert!(issue_filter(&call).is_err());
    }

    #[test]
    fn what_save_issue_writes_over_is_not_lost_without_force() {
        const ISSUE: &str = r#"{"data":{"issue":{"id":"i1","identifier":"ENG-2","title":"Go","description":"old words","team":{"id":"t1"},"labels":{"nodes":[]}}}}"#;
        let (address, asked) = answering(&[ISSUE]);
        let pairs = [
            ("ORCXIDE_LINEAR_API_KEY", "k"),
            ("ORCXIDE_LINEAR_API_URL", address.as_str()),
        ];
        let words = ["ENG-2", "--description", "new words"];
        let call = test_call("linear save-issue", Path::new("/"), &words);
        let said = save_issue(&call, &env(&pairs))
            .map(drop)
            .expect_err("refused");
        assert!(
            said.message.ends_with("the description old words"),
            "{}",
            said.message
        );
        let asked = asked.join().expect("stand-in");
        assert!(!asked[0].contains("mutation"), "{asked:?}");
    }
}
