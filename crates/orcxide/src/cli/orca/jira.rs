//! `orcxide jira ...`. The token is read from the environment, or is that of the window (in the keyring).
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c: `src/cli/specs/jira.ts`,
//! `src/cli/jira/jira-format.ts`, `src/cli/jira/jira-write.ts` and `src/shared/jira/jira-preset-jql.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;

use serde_json::{Map, Value, json};

use super::{Call, Failure, Reply, SPEC, Spec, body, confirmed, environment, safe};
use crate::github::forges::Env;
use crate::github::tickets::plain_text;
use crate::github::trackers::{Service, Tracker, account_id, ask, configured};

macro_rules! jira {
    ($path:literal, $summary:literal, $usage:literal, $flags:literal, $positional:expr, $run:ident) => {
        Spec {
            path: $path,
            summary: $summary,
            usage: $usage,
            flags: $flags,
            switches: "force",
            positional: $positional,
            run: |call| $run(call, &environment),
            ..SPEC
        }
    };
}

const KEY: &[&str] = &["key"];

pub const SPECS: &[Spec] = &[
    jira!(
        "jira connection",
        "List saved Jira site connections",
        "jira connection [--json]",
        "",
        &[],
        connection
    ),
    jira!(
        "jira issue",
        "Read a Jira issue",
        "jira issue <key> [--json]",
        "key",
        KEY,
        issue
    ),
    jira!(
        "jira list",
        "List Jira issues for task triage",
        "jira list [--filter assigned|reported|all|done] [--limit <n>] [--json]",
        "filter limit",
        &[],
        list
    ),
    jira!(
        "jira search",
        "Search Jira issues with JQL",
        "jira search <jql> [--limit <n>] [--json]",
        "jql limit",
        &["jql"],
        search
    ),
    jira!(
        "jira create",
        "Create a Jira issue",
        "jira create --project <idOrKey> --type <issueTypeId> --title <text> [--body <text> | --body-file <path|->] [--fields-json <json>] [--user-field <key>...] [--json]",
        "project type title body body-file fields-json user-field",
        &[],
        create
    ),
    jira!(
        "jira project list",
        "List Jira projects",
        "jira project list [--json]",
        "",
        &[],
        projects
    ),
    jira!(
        "jira project types",
        "List Jira issue types for a project",
        "jira project types --project <idOrKey> [--json]",
        "project",
        &[],
        types
    ),
    jira!(
        "jira project fields",
        "List create fields for a Jira project and issue type",
        "jira project fields --project <idOrKey> --type <id> [--json]",
        "project type",
        &[],
        fields
    ),
    jira!(
        "jira comment list",
        "List comments on a Jira issue",
        "jira comment list <key> [--json]",
        "key",
        KEY,
        comments
    ),
    jira!(
        "jira comment add",
        "Comment on a Jira issue",
        "jira comment add <key> (--body <text> | --body-file <path|->) [--json]",
        "key body body-file",
        KEY,
        comment
    ),
    jira!(
        "jira status list",
        "List available transitions for a Jira issue",
        "jira status list <key> [--json]",
        "key",
        KEY,
        transitions
    ),
    jira!(
        "jira status set",
        "Transition a Jira issue",
        "jira status set <key> (--to <name> | --to-id <transitionId>) [--json]",
        "key to to-id",
        KEY,
        transition
    ),
    jira!(
        "jira assignee list",
        "List assignable users for a Jira issue",
        "jira assignee list <key> [--query <text>] [--json]",
        "key query",
        KEY,
        assignable
    ),
    jira!(
        "jira assignee set",
        "Assign a Jira issue",
        "jira assignee set <key> --to-id <accountId> [--json]",
        "key to-id",
        KEY,
        assign
    ),
    jira!(
        "jira assignee clear",
        "Clear a Jira issue assignee",
        "jira assignee clear <key> [--force] [--json]",
        "key force",
        KEY,
        unassign
    ),
    jira!(
        "jira priority list",
        "List Jira priorities",
        "jira priority list [--json]",
        "",
        &[],
        priorities
    ),
    jira!(
        "jira priority set",
        "Set a Jira issue priority",
        "jira priority set <key> --to-id <priorityId> [--json]",
        "key to-id",
        KEY,
        prioritize
    ),
    jira!(
        "jira priority clear",
        "Clear a Jira issue priority",
        "jira priority clear <key> [--force] [--json]",
        "key force",
        KEY,
        deprioritize
    ),
    jira!(
        "jira label set",
        "Replace the labels on a Jira issue",
        "jira label set <key> --label <name> [--label <name>...] [--force] [--json]",
        "key label force",
        KEY,
        set_labels
    ),
    jira!(
        "jira label add",
        "Add labels to a Jira issue",
        "jira label add <key> --label <name>... [--json]",
        "key label",
        KEY,
        add_labels
    ),
    jira!(
        "jira label remove",
        "Remove labels from a Jira issue",
        "jira label remove <key> --label <name>... [--force] [--json]",
        "key label force",
        KEY,
        remove_labels
    ),
];

fn service(env: Env) -> Result<Service, Failure> {
    configured(Tracker::Jira, env).map_err(|error| Failure::new("jira_not_connected", error))
}

fn request(env: Env, method: &str, path: &str, sent: Option<&Value>) -> Result<Value, Failure> {
    let service = service(env)?;
    ask(&service, method, &service.url(path), sent)
        .map_err(|error| Failure::new("jira_error", error))
}

fn get(env: Env, path: &str) -> Result<Value, Failure> {
    request(env, "GET", path, None)
}

/// What goes into the query of an address.
fn encoded(text: &str) -> String {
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

/// A key or an id, which is put into the address that is asked.
fn plain<'a>(word: &'a str, what: &str) -> Result<&'a str, Failure> {
    let fits = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    fits.then_some(word)
        .ok_or_else(|| Failure::argument(format!("{word}: not a {what}")))
}

fn key_of<'a>(call: &'a Call) -> Result<&'a str, Failure> {
    plain(call.required("key")?, "key of an issue")
}

fn string(value: &Value) -> String {
    safe(value.as_str().unwrap_or_default())
}

fn or<'a>(value: &'a Value, absent: &'a str) -> &'a str {
    value.as_str().unwrap_or(absent)
}

fn text_of(node: &Value) -> String {
    safe(&plain_text(node))
}

const fn reply(result: Value, text: String) -> Reply {
    Reply { result, text }
}

/// `empty` when there is nothing, else a line for each.
fn lines(found: &[Value], empty: &str, line: impl Fn(&Value) -> String) -> String {
    if found.is_empty() {
        return empty.to_owned();
    }
    found.iter().map(line).collect::<Vec<_>>().join("\n")
}

fn array(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

fn connection(_: &Call, env: Env) -> Result<Reply, Failure> {
    // A token without the rest of what is needed is told as what it is.
    if env("ORCXIDE_JIRA_API_TOKEN").is_some() {
        service(env)?;
    }
    let url = env("ORCXIDE_JIRA_URL").filter(|_| service(env).is_ok());
    let text = url.as_ref().map_or_else(
        || "Jira is not connected: set ORCXIDE_JIRA_URL, ORCXIDE_JIRA_EMAIL and ORCXIDE_JIRA_API_TOKEN.".to_owned(),
        |url| format!("Connected: {url}"),
    );
    Ok(reply(json!({"connected": url.is_some(), "url": url}), text))
}

const FIELDS: &str =
    "summary,status,issuetype,project,assignee,reporter,priority,labels,updated,description";

/// An issue as Orca tells it.
/// The address of the issue `key`, which Jira has to know. orcxide keeps one site, which `site` has to be.
pub(super) fn browse_url(env: Env, key: &str, site: Option<&str>) -> Result<String, Failure> {
    let base = service(env)?.site;
    let base = base.trim_end_matches('/');
    let own = env("ORCXIDE_JIRA_URL").unwrap_or_default();
    let own = own.trim_end_matches('/');
    if let Some(site) = site.filter(|site| site.trim_end_matches('/') != own) {
        return Err(Failure::argument(format!(
            "orcxide has one Jira site: --reference-site {site} is not {own}."
        )));
    }
    let found = get(env, &format!("/rest/api/3/issue/{key}?fields=summary"))?;
    let title = found["fields"]["summary"].as_str().unwrap_or_default();
    if found["key"].as_str() != Some(key) || title.trim().is_empty() {
        return Err(Failure::new(
            "jira_issue_unavailable",
            format!("Jira did not return issue {key} with a title on the selected site."),
        ));
    }
    let site = if own.is_empty() { base } else { own };
    Ok(format!("{site}/browse/{key}"))
}

fn record(env: Env, issue: &Value) -> Value {
    let fields = &issue["fields"];
    let base = env("ORCXIDE_JIRA_URL").unwrap_or_default();
    let key = issue["key"].as_str().unwrap_or_default();
    json!({
        "key": key,
        "title": fields["summary"],
        "url": format!("{}/browse/{key}", base.trim_end_matches('/')),
        "status": {"name": fields["status"]["name"], "categoryName": fields["status"]["statusCategory"]["name"]},
        "issueType": {"name": fields["issuetype"]["name"]},
        "project": {"key": fields["project"]["key"], "name": fields["project"]["name"]},
        "assignee": fields["assignee"],
        "reporter": fields["reporter"],
        "priority": fields["priority"],
        "labels": fields["labels"],
        "updatedAt": fields["updated"],
        "description": text_of(&fields["description"]),
    })
}

fn issue(call: &Call, env: Env) -> Result<Reply, Failure> {
    let key = key_of(call)?;
    let found = get(env, &format!("/rest/api/3/issue/{key}?fields={FIELDS}"))?;
    let issue = record(env, &found);
    let mut text = format!(
        "{} {}\nURL: {}\nStatus: {} ({})\nType: {}\nProject: {} {}\nAssignee: {}\nReporter: {}\nPriority: {}",
        string(&issue["key"]),
        string(&issue["title"]),
        string(&issue["url"]),
        string(&issue["status"]["name"]),
        string(&issue["status"]["categoryName"]),
        string(&issue["issueType"]["name"]),
        string(&issue["project"]["key"]),
        string(&issue["project"]["name"]),
        or(&issue["assignee"]["displayName"], "unassigned"),
        or(&issue["reporter"]["displayName"], "unknown"),
        or(&issue["priority"]["name"], "none"),
    );
    let labels: Vec<String> = array(&issue["labels"]).iter().map(string).collect();
    if !labels.is_empty() {
        let _ = write!(text, "\nLabels: {}", labels.join(", "));
    }
    let _ = write!(text, "\nUpdated: {}", string(&issue["updatedAt"]));
    let description = issue["description"].as_str().unwrap_or_default();
    if !description.is_empty() {
        let _ = write!(text, "\n\n{description}");
    }
    Ok(reply(issue, text))
}

fn found(call: &Call, env: Env, jql: &str) -> Result<Reply, Failure> {
    let limit = call.positive("limit")?.unwrap_or(30).min(100);
    let answer = get(
        env,
        &format!(
            "{}?jql={}&maxResults={limit}&fields={FIELDS}",
            if service(env)?.server {
                "/rest/api/3/search"
            } else {
                "/rest/api/3/search/jql"
            },
            encoded(jql)
        ),
    )?;
    let issues: Vec<Value> = array(&answer["issues"])
        .iter()
        .map(|issue| record(env, issue))
        .collect();
    let text = lines(&issues, "No issues.", |issue| {
        format!(
            "{}\t{}\t{}\t{}",
            string(&issue["key"]),
            string(&issue["status"]["name"]),
            or(&issue["assignee"]["displayName"], "unassigned"),
            string(&issue["title"])
        )
    });
    Ok(reply(json!(issues), text))
}

fn list(call: &Call, env: Env) -> Result<Reply, Failure> {
    let clauses = match call.optional("filter").unwrap_or("assigned") {
        "assigned" => "assignee = currentUser() AND statusCategory != Done",
        "reported" => "reporter = currentUser() AND statusCategory != Done",
        "all" => "statusCategory != Done",
        "done" => "assignee = currentUser() AND statusCategory = Done",
        _ => {
            return Err(Failure::argument(
                "--filter must be assigned, reported, all or done",
            ));
        }
    };
    found(call, env, &format!("{clauses} ORDER BY updated DESC"))
}

fn search(call: &Call, env: Env) -> Result<Reply, Failure> {
    let jql = call.required("jql")?;
    found(call, env, jql)
}

fn create(call: &Call, env: Env) -> Result<Reply, Failure> {
    let project = call.required("project")?;
    let by = if project.chars().all(|c| c.is_ascii_digit()) {
        "id"
    } else {
        "key"
    };
    let mut fields = match call.optional("fields-json") {
        None => Map::new(),
        Some(text) => serde_json::from_str(text)
            .map_err(|_| Failure::argument("--fields-json must be a JSON object"))?,
    };
    let user = if call.all("user-field").is_empty() || !service(env)?.server {
        "accountId"
    } else {
        "name"
    };
    for key in call.all("user-field") {
        let Some(value) = fields.get_mut(key) else {
            return Err(Failure::argument(format!(
                "--user-field {key} is not in --fields-json."
            )));
        };
        *value = match value.take() {
            Value::Array(users) => users.into_iter().map(|one| json!({ user: one })).collect(),
            one => json!({ user: one }),
        };
    }
    fields.insert("project".to_owned(), json!({ by: project }));
    fields.insert(
        "issuetype".to_owned(),
        json!({"id": call.required("type")?}),
    );
    fields.insert("summary".to_owned(), json!(call.required("title")?));
    if let Some(body) = body(call)? {
        fields.insert("description".to_owned(), service(env)?.body(&body));
    }
    let made = request(
        env,
        "POST",
        "/rest/api/3/issue",
        Some(&json!({ "fields": fields })),
    )?;
    let key = string(&made["key"]);
    let base = env("ORCXIDE_JIRA_URL").unwrap_or_default();
    let url = format!("{}/browse/{key}", base.trim_end_matches('/'));
    let text = format!("Created {key}\nURL: {url}");
    Ok(reply(
        json!({"ok": true, "id": made["id"], "key": key, "url": url}),
        text,
    ))
}

fn projects(_: &Call, env: Env) -> Result<Reply, Failure> {
    let found = if service(env)?.server {
        array(&get(env, "/rest/api/3/project")?)
    } else {
        array(&get(env, "/rest/api/3/project/search?maxResults=100")?["values"])
    };
    let text = lines(&found, "No projects.", |p| {
        format!(
            "{}\t{}\t{}",
            string(&p["key"]),
            string(&p["id"]),
            string(&p["name"])
        )
    });
    Ok(reply(json!(found), text))
}

fn types(call: &Call, env: Env) -> Result<Reply, Failure> {
    let project = plain(call.required("project")?, "project")?;
    let answer = get(
        env,
        &format!("/rest/api/3/issue/createmeta/{project}/issuetypes"),
    )?;
    let found = array(
        answer
            .get("issueTypes")
            .unwrap_or_else(|| &answer["values"]),
    );
    let text = lines(&found, "No issue types.", |t| {
        let sub = if t["subtask"] == true {
            "\t(subtask)"
        } else {
            ""
        };
        format!("{}\t{}{sub}", string(&t["id"]), string(&t["name"]))
    });
    Ok(reply(json!(found), text))
}

fn fields(call: &Call, env: Env) -> Result<Reply, Failure> {
    let project = plain(call.required("project")?, "project")?;
    let kind = plain(call.required("type")?, "type")?;
    let answer = get(
        env,
        &format!("/rest/api/3/issue/createmeta/{project}/issuetypes/{kind}"),
    )?;
    let found = array(answer.get("fields").unwrap_or_else(|| &answer["values"]));
    let text = lines(&found, "No fields.", |f| {
        let required = if f["required"] == true {
            "required"
        } else {
            "optional"
        };
        format!("{}\t{}\t{required}", string(&f["key"]), string(&f["name"]))
    });
    Ok(reply(json!(found), text))
}

fn comments(call: &Call, env: Env) -> Result<Reply, Failure> {
    let key = key_of(call)?;
    let answer = get(
        env,
        &format!("/rest/api/3/issue/{key}/comment?maxResults=100"),
    )?;
    let found: Vec<Value> = array(&answer["comments"])
        .iter()
        .map(|c| json!({"id": c["id"], "user": c["author"], "createdAt": c["created"], "body": text_of(&c["body"])}))
        .collect();
    let text = if found.is_empty() {
        "No comments.".to_owned()
    } else {
        found
            .iter()
            .map(|c| {
                format!(
                    "{} — {}\n{}",
                    or(&c["user"]["displayName"], "unknown"),
                    string(&c["createdAt"]),
                    c["body"].as_str().unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    Ok(reply(json!(found), text))
}

/// The fields of the issue as they are, for what a change replaces.
fn now(env: Env, key: &str) -> Result<Value, Failure> {
    let path = format!("/rest/api/3/issue/{key}?fields=status,assignee,priority,labels");
    Ok(get(env, &path)?["fields"].take())
}

/// `changed`, telling what was there before, if anything was.
fn replaced(key: &str, said: &str, before: &Value) -> Reply {
    let mut reply = changed(key, said);
    if let Some(before) = before.as_str() {
        let before = safe(before);
        let _ = write!(reply.text, " (was {before})");
        reply.result["was"] = json!(before);
    }
    reply
}

/// What a change of an issue answers.
fn changed(key: &str, said: &str) -> Reply {
    reply(json!({"ok": true, "key": key}), format!("{said} {key}"))
}

fn comment(call: &Call, env: Env) -> Result<Reply, Failure> {
    let key = key_of(call)?;
    let body = body(call)?
        .filter(|body| !body.trim().is_empty())
        .ok_or_else(|| Failure::argument("Missing required --body or --body-file"))?;
    let path = format!("/rest/api/3/issue/{key}/comment");
    let said = service(env)?.body(&body);
    request(env, "POST", &path, Some(&json!({ "body": said })))?;
    Ok(changed(key, "Commented on"))
}

fn transitions_of(env: Env, key: &str) -> Result<Vec<Value>, Failure> {
    let answer = get(env, &format!("/rest/api/3/issue/{key}/transitions"))?;
    Ok(array(&answer["transitions"]))
}

fn transitions(call: &Call, env: Env) -> Result<Reply, Failure> {
    let found = transitions_of(env, key_of(call)?)?;
    let text = lines(&found, "No available transitions.", |t| {
        format!(
            "{}\t{}\t→ {}",
            string(&t["id"]),
            string(&t["name"]),
            string(&t["to"]["name"])
        )
    });
    Ok(reply(json!(found), text))
}

fn transition(call: &Call, env: Env) -> Result<Reply, Failure> {
    let key = key_of(call)?;
    let (to, id) = (call.optional("to"), call.optional("to-id"));
    if to.is_some() == id.is_some() {
        return Err(Failure::argument("Pass --to or --to-id."));
    }
    let before = now(env, key)?["status"]["name"].take();
    let id = if let Some(id) = id {
        id.to_owned()
    } else {
        let wanted = to.unwrap_or_default();
        let found = transitions_of(env, key)?;
        let matching: Vec<&Value> = found
            .iter()
            .filter(|t| {
                [&t["name"], &t["to"]["name"]].iter().any(|name| {
                    name.as_str()
                        .is_some_and(|n| n.eq_ignore_ascii_case(wanted))
                })
            })
            .collect();
        let [only] = matching[..] else {
            let all: Vec<String> = found
                .iter()
                .map(|t| {
                    format!(
                        "{} ({} → {})",
                        string(&t["id"]),
                        string(&t["name"]),
                        string(&t["to"]["name"])
                    )
                })
                .collect();
            return Err(Failure::argument(format!(
                "Expected one available transition. Choose --to-id from: {}",
                if all.is_empty() {
                    "none".to_owned()
                } else {
                    all.join(", ")
                }
            )));
        };
        string(&only["id"])
    };
    let path = format!("/rest/api/3/issue/{key}/transitions");
    request(env, "POST", &path, Some(&json!({"transition": {"id": id}})))?;
    Ok(replaced(key, "Transitioned", &before))
}

fn assignable(call: &Call, env: Env) -> Result<Reply, Failure> {
    let key = key_of(call)?;
    let query = encoded(call.optional("query").unwrap_or_default());
    let by = service(env)?.people_query();
    let found = array(&get(
        env,
        &format!("/rest/api/3/user/assignable/search?issueKey={key}&{by}={query}"),
    )?);
    let text = lines(&found, "No assignable users.", |u| {
        format!(
            "{}\t{}",
            safe(account_id(u).unwrap_or_default()),
            string(&u["displayName"])
        )
    });
    Ok(reply(json!(found), text))
}

fn assignee(call: &Call, env: Env, id: &Value) -> Result<Reply, Failure> {
    let key = key_of(call)?;
    let before = now(env, key)?["assignee"]["displayName"].take();
    if let Some(name) = before.as_str().filter(|_| id.is_null()) {
        confirmed(call, &format!("the assignee {} of {key}", safe(name)))?;
    }
    let path = format!("/rest/api/3/issue/{key}/assignee");
    let person = service(env)?.person(id);
    request(env, "PUT", &path, Some(&person))?;
    Ok(replaced(key, "Updated", &before))
}

fn assign(call: &Call, env: Env) -> Result<Reply, Failure> {
    let id = json!(call.required("to-id")?);
    assignee(call, env, &id)
}

fn unassign(call: &Call, env: Env) -> Result<Reply, Failure> {
    assignee(call, env, &Value::Null)
}

fn priorities(_: &Call, env: Env) -> Result<Reply, Failure> {
    let found = array(&get(env, "/rest/api/3/priority")?);
    let text = lines(&found, "No priorities.", |p| {
        format!("{}\t{}", string(&p["id"]), string(&p["name"]))
    });
    Ok(reply(json!(found), text))
}

fn update(call: &Call, env: Env, change: &Value) -> Result<Reply, Failure> {
    let key = key_of(call)?;
    request(
        env,
        "PUT",
        &format!("/rest/api/3/issue/{key}"),
        Some(change),
    )?;
    Ok(changed(key, "Updated"))
}

fn prioritize(call: &Call, env: Env) -> Result<Reply, Failure> {
    let id = call.required("to-id")?;
    let key = key_of(call)?;
    let before = now(env, key)?["priority"]["name"].take();
    update(call, env, &json!({"fields": {"priority": {"id": id}}}))?;
    Ok(replaced(key, "Updated", &before))
}

fn deprioritize(call: &Call, env: Env) -> Result<Reply, Failure> {
    let key = key_of(call)?;
    let before = now(env, key)?["priority"]["name"].take();
    if let Some(name) = before.as_str() {
        confirmed(call, &format!("the priority {} of {key}", safe(name)))?;
    }
    update(call, env, &json!({"fields": {"priority": null}}))?;
    Ok(replaced(key, "Updated", &before))
}

/// Refuse to take off the labels of the issue that are among those that `dropped` picks.
fn keep_labels(call: &Call, env: Env, dropped: impl Fn(&str) -> bool) -> Result<(), Failure> {
    let key = key_of(call)?;
    let lost: Vec<String> = array(&now(env, key)?["labels"])
        .iter()
        .filter_map(Value::as_str)
        .filter(|label| dropped(label))
        .map(safe)
        .collect();
    if lost.is_empty() {
        return Ok(());
    }
    confirmed(call, &format!("the labels {} of {key}", lost.join(", ")))
}

fn labels<'a>(call: &'a Call) -> Result<Vec<&'a str>, Failure> {
    let labels = call.all("label");
    if labels.is_empty() {
        return Err(Failure::argument("Missing required --label"));
    }
    Ok(labels)
}

fn set_labels(call: &Call, env: Env) -> Result<Reply, Failure> {
    let labels = labels(call)?;
    keep_labels(call, env, |old| !labels.contains(&old))?;
    update(call, env, &json!({"fields": {"labels": labels}}))
}

fn relabel(call: &Call, env: Env, how: &str) -> Result<Reply, Failure> {
    let changes: Vec<Value> = labels(call)?.iter().map(|l| json!({ how: l })).collect();
    update(call, env, &json!({"update": {"labels": changes}}))
}

fn add_labels(call: &Call, env: Env) -> Result<Reply, Failure> {
    relabel(call, env, "add")
}

fn remove_labels(call: &Call, env: Env) -> Result<Reply, Failure> {
    let wanted = labels(call)?;
    keep_labels(call, env, |old| wanted.contains(&old))?;
    relabel(call, env, "remove")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::test_call;
    use super::*;
    use crate::github::trackers::tests::{answering, env};

    const ANSWERS: &[&str] = &[
        r#"{"key":"ENG-1","fields":{"summary":"Fix it","status":{"name":"To Do","statusCategory":{"name":"To Do"}},"description":{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Why"}]}]}}}"#,
        r#"{"fields":{"status":{"name":"To Do"}}}"#,
        r#"{"transitions":[{"id":"31","name":"Finish","to":{"name":"Done"}}]}"#,
        "",
        "",
        r#"{"fields":{"labels":["old"]}}"#,
    ];

    #[test]
    fn issues_are_read_moved_and_labeled_at_a_stand_in() {
        let (address, asked) = answering(ANSWERS);
        let pairs = [
            ("ORCXIDE_JIRA_URL", address.as_str()),
            ("ORCXIDE_JIRA_EMAIL", "a@example.com"),
            ("ORCXIDE_JIRA_API_TOKEN", "t"),
        ];
        let env = env(&pairs);
        let read = issue_of(&env);
        assert!(read.starts_with("ENG-1 Fix it\nURL: "), "{read}");
        assert!(
            read.contains("Assignee: unassigned") && read.ends_with("\n\nWhy"),
            "{read}"
        );
        let set = test_call(
            "jira status set",
            Path::new("/"),
            &["ENG-1", "--to", "done"],
        );
        assert_eq!(
            transition(&set, &env).expect("set").text,
            "Transitioned ENG-1 (was To Do)"
        );
        let label = test_call(
            "jira label add",
            Path::new("/"),
            &["ENG-1", "--label", "a", "--label", "b"],
        );
        assert_eq!(
            add_labels(&label, &env).expect("labels").text,
            "Updated ENG-1"
        );
        let remove = test_call(
            "jira label remove",
            Path::new("/"),
            &["ENG-1", "--label", "old"],
        );
        let refused = remove_labels(&remove, &env).map(drop).expect_err("refused");
        assert!(
            refused.message.contains("the labels old of ENG-1"),
            "{}",
            refused.message
        );
        let asked = asked.join().expect("stand-in");
        assert!(
            asked[0].starts_with("GET /rest/api/3/issue/ENG-1?"),
            "{asked:?}"
        );
        assert!(
            asked[3].ends_with(r#"{"transition":{"id":"31"}}"#),
            "{asked:?}"
        );
        assert!(
            asked[4].ends_with(r#"{"update":{"labels":[{"add":"a"},{"add":"b"}]}}"#),
            "{asked:?}"
        );
    }

    fn issue_of(env: Env) -> String {
        super::issue(&test_call("jira issue", Path::new("/"), &["ENG-1"]), env)
            .expect("issue")
            .text
    }

    #[test]
    fn nothing_is_asked_without_a_token_or_for_what_is_no_key() {
        let none = |_: &str| None;
        let read = test_call("jira issue", Path::new("/"), &["ENG-1"]);
        assert_eq!(
            super::issue(&read, &none).map(|_| ()).map_err(|f| f.code),
            Err("jira_not_connected")
        );
        let read = test_call("jira issue", Path::new("/"), &["../x"]);
        assert!(super::issue(&read, &none).is_err());
    }

    #[test]
    fn a_value_is_not_cleared_or_labels_replaced_without_force() {
        const HELD: &str = r#"{"fields":{"assignee":{"displayName":"Ann"},"priority":{"name":"High"},"labels":["old"]}}"#;
        let (address, asked) = answering(&[HELD, HELD, HELD]);
        let pairs = [
            ("ORCXIDE_JIRA_URL", address.as_str()),
            ("ORCXIDE_JIRA_EMAIL", "a@example.com"),
            ("ORCXIDE_JIRA_API_TOKEN", "t"),
        ];
        let env = env(&pairs);
        let refused = |done: Result<Reply, Failure>| done.map(drop).expect_err("refused").message;
        let call =
            |command: &str, words: &[&str]| super::super::test_call(command, Path::new("/"), words);
        let said = refused(unassign(&call("jira assignee clear", &["ENG-1"]), &env));
        assert!(said.contains("the assignee Ann of ENG-1"), "{said}");
        let said = refused(deprioritize(&call("jira priority clear", &["ENG-1"]), &env));
        assert!(said.contains("the priority High of ENG-1"), "{said}");
        let set = call("jira label set", &["ENG-1", "--label", "new"]);
        let said = refused(set_labels(&set, &env));
        assert!(said.contains("the labels old of ENG-1"), "{said}");
        // Each was only read.
        let asked = asked.join().expect("stand-in");
        assert!(
            asked.iter().all(|request| request.starts_with("GET ")),
            "{asked:?}"
        );
    }
}
