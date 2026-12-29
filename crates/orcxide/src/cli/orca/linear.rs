//! `orcxide linear ...`. The API key is read from the environment, or is that of the window (in the keyring).
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit f1b33602821c: `src/cli/specs/linear.ts` and
//! `src/cli/linear/linear-format.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;

use serde_json::{Map, Value, json};

use super::{Call, Failure, Reply, SPEC, Spec, body, confirmed, environment, safe, worktree};
use crate::github::forges::Env;
use crate::github::trackers::{Service, Tracker, configured, graphql};

mod more;

macro_rules! linear {
    ($path:literal, $summary:literal, $usage:literal, $flags:literal, $positional:expr, $run:ident) => {
        Spec {
            path: $path,
            summary: $summary,
            usage: $usage,
            flags: $flags,
            switches: "comments children attachments relations activity full current parent-current \
                       include-archived me force",
            positional: $positional,
            run: |call| $run(call, &environment),
            ..SPEC
        }
    };
}

const ID: &[&str] = &["id"];

pub const SPECS: &[Spec] = &[
    linear!(
        "linear issue",
        "Read Linear issue context for agents",
        "linear issue [<id>] [--current] [--comments] [--children] [--depth <n>] [--attachments] [--relations] [--activity] [--full] [--json]",
        "id current comments children depth attachments relations activity full",
        ID,
        issue
    ),
    linear!(
        "linear search",
        "Search connected Linear workspaces",
        "linear search <query> [--limit <n>] [--json]",
        "query limit",
        &["query"],
        search
    ),
    linear!(
        "linear list",
        "List Linear issues for task triage",
        "linear list [--filter assigned|created|all|completed|open] [--team <key|id>] [--limit <n>] [--json]",
        "filter team limit",
        &[],
        list
    ),
    linear!(
        "linear team list",
        "List connected Linear teams",
        "linear team list [--json]",
        "",
        &[],
        teams
    ),
    linear!(
        "linear team members",
        "List Linear team members",
        "linear team members --team <key|id> [--json]",
        "team",
        &[],
        members
    ),
    linear!(
        "linear team states",
        "List Linear team workflow states",
        "linear team states --team <key|id> [--json]",
        "team",
        &[],
        states
    ),
    linear!(
        "linear team labels",
        "List Linear team labels",
        "linear team labels --team <key|id> [--json]",
        "team",
        &[],
        team_labels
    ),
    linear!(
        "linear project list",
        "List connected Linear projects",
        "linear project list [--query <text>] [--limit <n>] [--json]",
        "query limit",
        &[],
        projects
    ),
    linear!(
        "linear status set",
        "Set a Linear issue status",
        "linear status set [<id>] [--current] --to <state> [--json]",
        "id current to",
        ID,
        set_status
    ),
    linear!(
        "linear assignee set",
        "Assign a Linear issue",
        "linear assignee set [<id>] [--current] (--me | --to-id <userId>) [--json]",
        "id current me to-id",
        ID,
        set_assignee
    ),
    linear!(
        "linear assignee clear",
        "Clear a Linear issue assignee",
        "linear assignee clear [<id>] [--current] [--force] [--json]",
        "id current force",
        ID,
        clear_assignee
    ),
    linear!(
        "linear priority set",
        "Set a Linear issue priority",
        "linear priority set [<id>] [--current] --to none|low|medium|high|urgent [--json]",
        "id current to",
        ID,
        set_priority
    ),
    linear!(
        "linear priority clear",
        "Clear a Linear issue priority",
        "linear priority clear [<id>] [--current] [--force] [--json]",
        "id current force",
        ID,
        clear_priority
    ),
    linear!(
        "linear estimate set",
        "Set a Linear issue estimate",
        "linear estimate set [<id>] [--current] --to <number> [--json]",
        "id current to",
        ID,
        set_estimate
    ),
    linear!(
        "linear estimate clear",
        "Clear a Linear issue estimate",
        "linear estimate clear [<id>] [--current] [--force] [--json]",
        "id current force",
        ID,
        clear_estimate
    ),
    linear!(
        "linear due-date set",
        "Set a Linear issue due date",
        "linear due-date set [<id>] [--current] --to <yyyy-mm-dd> [--json]",
        "id current to",
        ID,
        set_due
    ),
    linear!(
        "linear due-date clear",
        "Clear a Linear issue due date",
        "linear due-date clear [<id>] [--current] [--force] [--json]",
        "id current force",
        ID,
        clear_due
    ),
    linear!(
        "linear label add",
        "Add labels to a Linear issue",
        "linear label add [<id>] [--current] --label <labelId-or-exact-name>... [--json]",
        "id current label",
        ID,
        add_labels
    ),
    linear!(
        "linear label remove",
        "Remove labels from a Linear issue",
        "linear label remove [<id>] [--current] --label <labelId-or-exact-name>... [--force] [--json]",
        "id current label force",
        ID,
        remove_labels
    ),
    linear!(
        "linear label set",
        "Replace labels on a Linear issue",
        "linear label set [<id>] [--current] --label <labelId-or-exact-name>... [--force] [--json]",
        "id current label force",
        ID,
        set_labels
    ),
    linear!(
        "linear comment add",
        "Add a comment to a Linear issue",
        "linear comment add [<id>] [--current] (--body <text> | --body-file <path|->) [--reply-to <commentId>] [--write-id <uuid>] [--json]",
        "id current body body-file reply-to write-id",
        ID,
        add_comment
    ),
    linear!(
        "linear comment edit",
        "Replace the body of a Linear comment",
        "linear comment edit <commentId> (--body <text> | --body-file <path|->) [--force] [--json]",
        "id body body-file force",
        ID,
        edit_comment
    ),
    Spec {
        path: "linear comment delete",
        aliases: &["linear comment rm"],
        summary: "Delete a Linear comment",
        usage: "linear comment delete <commentId> --force [--json]",
        flags: "id force",
        switches: "force",
        positional: ID,
        notes: &[
            "Comment ids come from `comment add` output or `orcxide linear issue <id> --comments --json`.",
        ],
        run: |call| delete_comment(call, &environment),
        ..SPEC
    },
    linear!(
        "linear attach",
        "Attach a link to a Linear issue",
        "linear attach [<id>] [--current] --url <url> [--title <title>] [--json]",
        "id current url title",
        ID,
        attach
    ),
    linear!(
        "linear create",
        "Create a Linear issue",
        "linear create --title <title> [--body <text> | --body-file <path|->] [--team <key|id>] [--project <projectId-or-exact-name>] [--state <stateId|exact-name>] [--assignee me|<userId>] [--priority none|low|medium|high|urgent] [--estimate <number>] [--due-date <yyyy-mm-dd>] [--label <labelId-or-exact-name>]... [--parent <id> | --parent-current] [--write-id <uuid>] [--json]",
        "title body body-file team state assignee priority estimate due-date label parent parent-current project write-id",
        &[],
        create
    ),
    Spec {
        path: "linear connect",
        summary: "Connect a Linear workspace with an API key read from standard input",
        usage: "linear connect [--json] < key-file",
        notes: &[
            "The key is kept in the keyring, as the window keeps it. It is never taken as an argument.",
        ],
        run: more::connect,
        ..SPEC
    },
    linear!(
        "linear save-issue",
        "Create or update a Linear issue",
        "linear save-issue [<id>] [--current] [--team <key|id>] [--title <title>] [--description <text> | --body-file <path|->] [--state <state>] [--assignee me|<user>|null] [--priority none|low|medium|high|urgent] [--estimate <number>|null] [--due-date <yyyy-mm-dd>|null] [--label <label>...] [--project <project>|null] [--parent-id <issue>|null] [--write-id <uuid>] [--force] [--json]",
        "id current team title description body body-file state assignee priority estimate due-date label project parent-id write-id force",
        ID,
        save_more
    ),
    linear!(
        "linear list-issues",
        "List Linear issues with MCP-compatible filters",
        "linear list-issues [--team <team>] [--cycle <cycle>] [--label <label>] [--limit <n>] [--query <text>] [--state <state>] [--cursor <cursor>] [--order-by createdAt|updatedAt] [--project <project>] [--release <release>] [--assignee <user|me|null>] [--delegate <user|me|null>] [--parent-id <issue|null>] [--priority <0-4>] [--created-at <datetime|duration>] [--updated-at <datetime|duration>] [--include-archived] [--json]",
        "team cycle label limit query state cursor order-by project release assignee delegate parent-id priority created-at updated-at include-archived",
        &[],
        list_more
    ),
    linear!(
        "linear relation add",
        "Add a Linear issue relation",
        "linear relation add [<id>] [--current] --related <issue> --type blocks|blocked-by|related|duplicate-of [--json]",
        "id current related type",
        ID,
        add_relation
    ),
    Spec {
        path: "linear relation remove",
        aliases: &["linear relation rm"],
        summary: "Remove a Linear issue relation",
        usage: "linear relation remove [<id>] [--current] --related <issue> --type blocks|blocked-by|related|duplicate-of --force [--json]",
        flags: "id current related type force",
        switches: "current force",
        positional: ID,
        run: |call| more::remove_relation(call, &environment),
        ..SPEC
    },
    linear!(
        "linear view list",
        "List Linear custom views",
        "linear view list [--model issue|project|all] [--limit <n>] [--json]",
        "model limit",
        &[],
        view_list
    ),
    linear!(
        "linear view show",
        "Show details for a Linear custom view",
        "linear view show <id|url> [--model issue|project] [--json]",
        "id model",
        ID,
        view_show
    ),
    linear!(
        "linear view issues",
        "List issues in a Linear custom view",
        "linear view issues <id|url> [--limit <n>] [--json]",
        "id limit",
        ID,
        view_issues
    ),
    linear!(
        "linear view projects",
        "List projects in a Linear custom view",
        "linear view projects <id|url> [--limit <n>] [--json]",
        "id limit",
        ID,
        view_projects
    ),
];

use more::{
    add_relation, list_issues as list_more, save_issue as save_more, view_issues, view_projects,
    view_show, views as view_list,
};

fn service(env: Env) -> Result<Service, Failure> {
    configured(Tracker::Linear, env).map_err(|error| {
        Failure::new("linear_not_connected", error)
            .next("Set ORCXIDE_LINEAR_API_KEY to a personal API key of Linear.")
    })
}

fn ask(env: Env, query: &str, variables: &Value) -> Result<Value, Failure> {
    graphql(&service(env)?, query, variables).map_err(|error| Failure::new("linear_error", error))
}

fn array(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

fn string(value: &Value) -> String {
    safe(value.as_str().unwrap_or_default())
}

fn or(value: &Value, absent: &str) -> String {
    safe(value.as_str().unwrap_or(absent))
}

const fn reply(result: Value, text: String) -> Reply {
    Reply { result, text }
}

/// The issue that `<id>` names: a key, an id, or the address of one.
fn identifier(call: &Call) -> Result<String, Failure> {
    if call.has("current") && !call.has("id") {
        return worktree::linked_linear(call.here);
    }
    let given = call.required("id")?;
    Ok(given
        .split_once("/issue/")
        .and_then(|(_, rest)| rest.split('/').next())
        .unwrap_or(given)
        .to_owned())
}

const ROW: &str = "identifier title url priority estimate dueDate state { id name type } assignee { id displayName } team { id key }";

/// The issue, by the fields `more` besides those of a row.
fn found(env: Env, id: &str, more: &str) -> Result<Value, Failure> {
    let query = format!("query($id: String!) {{ issue(id: $id) {{ id {ROW} {more} }} }}");
    let mut answer = ask(env, &query, &json!({ "id": id }))?;
    let issue = answer["issue"].take();
    if issue["id"].is_null() {
        return Err(Failure::new(
            "linear_issue_not_found",
            format!("No Linear issue {id}."),
        ));
    }
    Ok(issue)
}

const fn priority_name(priority: u64) -> &'static str {
    match priority {
        1 => "urgent",
        2 => "high",
        3 => "medium",
        4 => "low",
        _ => "none",
    }
}

fn priority_of(name: &str) -> Result<u64, Failure> {
    (0..5)
        .find(|&at| priority_name(at).eq_ignore_ascii_case(name))
        .ok_or_else(|| Failure::argument("The priority is none, low, medium, high or urgent."))
}

/// The parts of an issue that the flags ask for, in the order they are counted.
const SECTIONS: [(&str, &str); 4] = [
    ("children", "Children"),
    ("attachments", "Attachments"),
    ("relations", "Relations"),
    ("activity", "Activity"),
];

/// The deepest children that are asked for: Linear refuses a query that is too complex.
const DEPTH: u64 = 4;

fn children(depth: u64) -> String {
    let below = if depth > 1 {
        children(depth - 1)
    } else {
        String::new()
    };
    format!("children(first: 50) {{ nodes {{ identifier title url state {{ name }} {below} }} }}")
}

fn issue(call: &Call, env: Env) -> Result<Reply, Failure> {
    let full = call.has("full");
    let comments = full || call.has("comments");
    let depth = call.positive("depth")?;
    let asked = |part: &str| full || call.has(part) || (part == "children" && depth.is_some());
    let mut more = "description project { name } labels { nodes { id name } }".to_owned();
    if comments {
        more += " comments(first: 50) { nodes { id body createdAt user { displayName } } }";
    }
    if asked("children") {
        let _ = write!(more, " {}", children(depth.unwrap_or(1).min(DEPTH)));
    }
    if asked("attachments") {
        more += " attachments(first: 50) { nodes { id title url } }";
    }
    if asked("relations") {
        more += " relations(first: 50) { nodes { id type relatedIssue { identifier title } } } inverseRelations(first: 50) { nodes { id type issue { identifier title } } }";
    }
    if asked("activity") {
        more += " history(first: 50) { nodes { createdAt actor { displayName } fromState { name } toState { name } } }";
    }
    let more = more.as_str();
    let issue = found(env, &identifier(call)?, more)?;
    let mut text = format!(
        "{} {}\nURL: {}\nState: {}\nAssignee: {}\nProject: {}\nPriority: {}\nEstimate: {}",
        string(&issue["identifier"]),
        string(&issue["title"]),
        string(&issue["url"]),
        or(&issue["state"]["name"], "unknown"),
        or(&issue["assignee"]["displayName"], "unassigned"),
        or(&issue["project"]["name"], "none"),
        priority_name(issue["priority"].as_u64().unwrap_or(0)),
        if issue["estimate"].is_null() {
            "none".to_owned()
        } else {
            issue["estimate"].to_string()
        },
    );
    let labels: Vec<String> = array(&issue["labels"]["nodes"])
        .iter()
        .map(|label| string(&label["name"]))
        .collect();
    if !labels.is_empty() {
        let _ = write!(text, "\nLabels: {}", labels.join(", "));
    }
    for (part, name) in SECTIONS {
        if !asked(part) {
            continue;
        }
        let count = |field: &str| array(&issue[field]["nodes"]).len();
        let count = match part {
            "relations" => count("relations") + count("inverseRelations"),
            "activity" => count("history"),
            part => count(part),
        };
        let _ = write!(text, "\n{name}: {count}");
    }
    if let Some(due) = issue["dueDate"].as_str() {
        let _ = write!(text, "\nDue: {}", safe(due));
    }
    if comments {
        let found = array(&issue["comments"]["nodes"]);
        let _ = write!(text, "\nComments: {}", found.len());
    }
    Ok(reply(json!({ "issue": issue }), text))
}

fn rows(issues: &[Value]) -> String {
    if issues.is_empty() {
        return "No Linear issues found.".to_owned();
    }
    issues
        .iter()
        .map(|issue| {
            format!(
                "{:<10} {:<14} {:<18} {}",
                string(&issue["identifier"]),
                or(&issue["state"]["name"], "unknown"),
                or(&issue["assignee"]["displayName"], "unassigned"),
                string(&issue["title"])
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn issues(mut answer: Value) -> Reply {
    let more = answer["pageInfo"]["hasNextPage"] == true;
    let issues = array(&answer["nodes"].take());
    let mut text = rows(&issues);
    if more {
        let _ = write!(
            text,
            "\nwarning: showing first {} Linear issues",
            issues.len()
        );
    }
    reply(json!({"issues": issues, "truncated": more}), text)
}

fn search(call: &Call, env: Env) -> Result<Reply, Failure> {
    let term = call.required("query")?;
    let first = call.positive("limit")?.unwrap_or(20).min(100);
    let query = format!(
        "query($term: String!, $first: Int!) {{ searchIssues(term: $term, first: $first) {{ nodes {{ id {ROW} }} pageInfo {{ hasNextPage }} }} }}"
    );
    let mut answer = ask(env, &query, &json!({"term": term, "first": first}))?;
    Ok(issues(answer["searchIssues"].take()))
}

fn list(call: &Call, env: Env) -> Result<Reply, Failure> {
    let mut filter = match call.optional("filter").unwrap_or("assigned") {
        "assigned" => json!({"assignee": {"isMe": {"eq": true}}}),
        "created" => json!({"creator": {"isMe": {"eq": true}}}),
        "all" => json!({}),
        "completed" => json!({"state": {"type": {"eq": "completed"}}}),
        "open" => json!({"state": {"type": {"nin": ["completed", "canceled"]}}}),
        _ => {
            return Err(Failure::argument(
                "--filter must be assigned, created, all, completed or open",
            ));
        }
    };
    if let Some(team) = call.optional("team") {
        filter["team"] = json!({"id": {"eq": team_of(env, team)?["id"]}});
    }
    let first = call.positive("limit")?.unwrap_or(30).min(100);
    let query = format!(
        "query($filter: IssueFilter, $first: Int!) {{ issues(filter: $filter, first: $first) {{ nodes {{ id {ROW} }} pageInfo {{ hasNextPage }} }} }}"
    );
    let mut answer = ask(env, &query, &json!({"filter": filter, "first": first}))?;
    Ok(issues(answer["issues"].take()))
}

fn all_teams(env: Env) -> Result<Vec<Value>, Failure> {
    let answer = ask(
        env,
        "query { teams(first: 100) { nodes { id key name } } }",
        &json!({}),
    )?;
    Ok(array(&answer["teams"]["nodes"]))
}

fn team_of(env: Env, wanted: &str) -> Result<Value, Failure> {
    all_teams(env)?
        .into_iter()
        .find(|team| {
            team["id"] == wanted
                || team["key"]
                    .as_str()
                    .is_some_and(|k| k.eq_ignore_ascii_case(wanted))
        })
        .ok_or_else(|| {
            Failure::new("linear_team_not_found", format!("No Linear team {wanted}."))
                .next("Run `orcxide linear team list`.")
        })
}

fn teams(_: &Call, env: Env) -> Result<Reply, Failure> {
    let teams = all_teams(env)?;
    let text = if teams.is_empty() {
        "No Linear teams found.".to_owned()
    } else {
        teams
            .iter()
            .map(|t| format!("{:<10} {}", string(&t["key"]), string(&t["name"])))
            .collect::<Vec<_>>()
            .join("\n")
    };
    Ok(reply(json!({ "teams": teams }), text))
}

/// The team that `--team` names, and what it has of one kind.
fn of_team(
    env: Env,
    wanted: &str,
    what: &str,
    fields: &str,
) -> Result<(Value, Vec<Value>), Failure> {
    let team = team_of(env, wanted)?;
    let query = format!(
        "query($id: String!) {{ team(id: $id) {{ {what}(first: 250) {{ nodes {{ {fields} }} }} }} }}"
    );
    let answer = ask(env, &query, &json!({"id": team["id"]}))?;
    Ok((team, array(&answer["team"][what]["nodes"])))
}

fn team_part(
    call: &Call,
    env: Env,
    (what, fields, named): (&str, &str, &str),
    line: impl Fn(&Value) -> String,
) -> Result<Reply, Failure> {
    let (team, found) = of_team(env, call.required("team")?, what, fields)?;
    let text = if found.is_empty() {
        format!("No Linear {named} found for {}.", string(&team["key"]))
    } else {
        found.iter().map(line).collect::<Vec<_>>().join("\n")
    };
    let mut result = Map::new();
    result.insert("team".to_owned(), team);
    result.insert(what.to_owned(), json!(found));
    Ok(reply(Value::Object(result), text))
}

fn members(call: &Call, env: Env) -> Result<Reply, Failure> {
    team_part(
        call,
        env,
        ("members", "id displayName name email", "members"),
        |m| {
            let mut line = format!("{:<24} {}", string(&m["displayName"]), string(&m["id"]));
            if m["name"].is_string() && m["name"] != m["displayName"] {
                let _ = write!(line, "  {}", string(&m["name"]));
            }
            if m["email"].is_string() {
                let _ = write!(line, "  <{}>", string(&m["email"]));
            }
            line
        },
    )
}

fn states(call: &Call, env: Env) -> Result<Reply, Failure> {
    team_part(
        call,
        env,
        ("states", "id name type", "workflow states"),
        |s| {
            format!(
                "{:<24} {:<12} {}",
                string(&s["name"]),
                string(&s["type"]),
                string(&s["id"])
            )
        },
    )
}

fn team_labels(call: &Call, env: Env) -> Result<Reply, Failure> {
    team_part(call, env, ("labels", "id name", "labels"), |l| {
        format!("{:<24} {}", string(&l["name"]), string(&l["id"]))
    })
}

fn projects(call: &Call, env: Env) -> Result<Reply, Failure> {
    let first = call.positive("limit")?.unwrap_or(30).min(100);
    let filter = call
        .optional("query")
        .map(|query| json!({"name": {"containsIgnoreCase": query}}));
    let answer = ask(
        env,
        "query($filter: ProjectFilter, $first: Int!) { projects(filter: $filter, first: $first) { nodes { id name state url } } }",
        &json!({"filter": filter, "first": first}),
    )?;
    let found = array(&answer["projects"]["nodes"]);
    let text = if found.is_empty() {
        "No Linear projects found.".to_owned()
    } else {
        found
            .iter()
            .map(|p| {
                format!(
                    "{:<32} {:<10} {}",
                    string(&p["name"]),
                    string(&p["state"]),
                    string(&p["id"])
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    Ok(reply(json!({ "projects": found }), text))
}

/// Whether a mutation says that it was made.
fn made(answer: &Value, name: &str) -> Result<(), Failure> {
    if answer[name]["success"] == true {
        Ok(())
    } else {
        Err(Failure::new(
            "linear_error",
            "Linear did not make the change",
        ))
    }
}

fn update(env: Env, id: &Value, input: &Value) -> Result<(), Failure> {
    let answer = ask(
        env,
        "mutation($id: String!, $input: IssueUpdateInput!) { issueUpdate(id: $id, input: $input) { success } }",
        &json!({"id": id, "input": input}),
    )?;
    made(&answer, "issueUpdate")
}

/// What the issue has of what `operation` sets.
fn former(issue: &Value, operation: &str) -> Option<String> {
    match operation {
        "assignee" => issue["assignee"]["displayName"].as_str().map(safe),
        "priority" => issue["priority"]
            .as_u64()
            .filter(|&priority| priority > 0)
            .map(|priority| priority_name(priority).to_owned()),
        "estimate" => (!issue["estimate"].is_null()).then(|| issue["estimate"].to_string()),
        "due date" => issue["dueDate"].as_str().map(safe),
        _ => None,
    }
}

/// Refuse to clear what `operation` names of the issue, if it has it and `--force` is not given.
fn keep(call: &Call, issue: &Value, operation: &str) -> Result<(), Failure> {
    former(issue, operation).map_or(Ok(()), |before| {
        let identifier = string(&issue["identifier"]);
        confirmed(call, &format!("the {operation} {before} of {identifier}"))
    })
}

/// Change the issue of `<id>` and say what of it was.
fn change(
    call: &Call,
    env: Env,
    operation: &str,
    input: impl FnOnce(&Value) -> Result<Value, Failure>,
) -> Result<Reply, Failure> {
    let issue = found(env, &identifier(call)?, "labels { nodes { id name } }")?;
    let input = input(&issue)?;
    update(env, &issue["id"], &input)?;
    let identifier = string(&issue["identifier"]);
    let before = former(&issue, operation);
    let was = before
        .as_ref()
        .map_or_else(String::new, |before| format!(" (was {before})"));
    Ok(reply(
        json!({"issue": {"identifier": identifier}, "operation": operation, "input": input, "was": before}),
        format!("Updated {identifier} {operation}{was}."),
    ))
}

/// The one of `found` whose id or name is `wanted`.
fn id_of(found: &[Value], wanted: &str, what: &str) -> Result<Value, Failure> {
    let matching: Vec<&Value> = found
        .iter()
        .filter(|one| {
            one["id"] == wanted
                || one["name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(wanted))
        })
        .collect();
    match matching[..] {
        [only] => Ok(only["id"].clone()),
        _ => Err(Failure::argument(format!(
            "Expected one {what} named {wanted}. Choose from: {}",
            found
                .iter()
                .map(|one| string(&one["name"]))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn set_status(call: &Call, env: Env) -> Result<Reply, Failure> {
    let wanted = call.required("to")?;
    let issue = found(env, &identifier(call)?, "")?;
    let team = issue["team"]["id"].as_str().unwrap_or_default();
    let before = or(&issue["state"]["name"], "unknown");
    let (_, states) = of_team(env, team, "states", "id name type")?;
    let state = id_of(&states, wanted, "state")?;
    update(env, &issue["id"], &json!({ "stateId": state }))?;
    let identifier = string(&issue["identifier"]);
    let name = states
        .iter()
        .find(|s| s["id"] == state)
        .map_or_else(|| safe(wanted), |s| string(&s["name"]));
    Ok(reply(
        json!({"issue": {"identifier": identifier}, "state": {"id": state, "name": name}}),
        format!("Set {identifier} to {name} (was {before})."),
    ))
}

fn me(env: Env) -> Result<Value, Failure> {
    Ok(ask(env, "query { viewer { id } }", &json!({}))?["viewer"]["id"].take())
}

fn set_assignee(call: &Call, env: Env) -> Result<Reply, Failure> {
    let to = call.optional("to-id");
    if to.is_some() == call.has("me") {
        return Err(Failure::argument("Pass --me or --to-id."));
    }
    change(call, env, "assignee", |_| {
        let user = to.map_or_else(|| me(env), |id| Ok(json!(id)))?;
        Ok(json!({ "assigneeId": user }))
    })
}

fn clear_assignee(call: &Call, env: Env) -> Result<Reply, Failure> {
    change(call, env, "assignee", |issue| {
        keep(call, issue, "assignee")?;
        Ok(json!({"assigneeId": null}))
    })
}

fn set_priority(call: &Call, env: Env) -> Result<Reply, Failure> {
    let priority = priority_of(call.required("to")?)?;
    change(call, env, "priority", |_| {
        Ok(json!({ "priority": priority }))
    })
}

fn clear_priority(call: &Call, env: Env) -> Result<Reply, Failure> {
    change(call, env, "priority", |issue| {
        keep(call, issue, "priority")?;
        Ok(json!({"priority": 0}))
    })
}

fn number(text: &str) -> Result<u32, Failure> {
    text.parse()
        .map_err(|_| Failure::argument("The estimate is a whole number."))
}

fn set_estimate(call: &Call, env: Env) -> Result<Reply, Failure> {
    let estimate = number(call.required("to")?)?;
    change(call, env, "estimate", |_| {
        Ok(json!({ "estimate": estimate }))
    })
}

fn clear_estimate(call: &Call, env: Env) -> Result<Reply, Failure> {
    change(call, env, "estimate", |issue| {
        keep(call, issue, "estimate")?;
        Ok(json!({"estimate": null}))
    })
}

fn set_due(call: &Call, env: Env) -> Result<Reply, Failure> {
    let date = call.required("to")?;
    change(call, env, "due date", |_| Ok(json!({ "dueDate": date })))
}

fn clear_due(call: &Call, env: Env) -> Result<Reply, Failure> {
    change(call, env, "due date", |issue| {
        keep(call, issue, "due date")?;
        Ok(json!({"dueDate": null}))
    })
}

/// The ids of the labels that `--label` names, among those of the team.
fn label_ids(env: Env, team: &str, wanted: &[&str]) -> Result<Vec<Value>, Failure> {
    let (_, labels) = of_team(env, team, "labels", "id name")?;
    wanted
        .iter()
        .map(|name| id_of(&labels, name, "label"))
        .collect()
}

#[derive(Clone, Copy)]
enum Labels {
    Add,
    Remove,
    Set,
}

fn labels(call: &Call, env: Env, how: Labels) -> Result<Reply, Failure> {
    let wanted = call.all("label");
    if wanted.is_empty() {
        return Err(Failure::argument("Missing required --label"));
    }
    change(call, env, "labels", |issue| {
        let team = issue["team"]["id"].as_str().unwrap_or_default();
        let named = label_ids(env, team, &wanted)?;
        let lost: Vec<String> = array(&issue["labels"]["nodes"])
            .iter()
            .filter(|label| match how {
                Labels::Add => false,
                Labels::Remove => named.contains(&label["id"]),
                Labels::Set => !named.contains(&label["id"]),
            })
            .map(|label| string(&label["name"]))
            .collect();
        if !lost.is_empty() {
            let identifier = string(&issue["identifier"]);
            confirmed(
                call,
                &format!("the labels {} of {identifier}", lost.join(", ")),
            )?;
        }
        let mut ids: Vec<Value> = match how {
            Labels::Set => Vec::new(),
            Labels::Add | Labels::Remove => array(&issue["labels"]["nodes"])
                .iter()
                .map(|label| label["id"].clone())
                .collect(),
        };
        ids.retain(|id| !named.contains(id));
        if !matches!(how, Labels::Remove) {
            ids.extend(named);
        }
        Ok(json!({ "labelIds": ids }))
    })
}

fn add_labels(call: &Call, env: Env) -> Result<Reply, Failure> {
    labels(call, env, Labels::Add)
}

fn remove_labels(call: &Call, env: Env) -> Result<Reply, Failure> {
    labels(call, env, Labels::Remove)
}

fn set_labels(call: &Call, env: Env) -> Result<Reply, Failure> {
    labels(call, env, Labels::Set)
}

fn comment_body(call: &Call) -> Result<String, Failure> {
    body(call)?
        .filter(|body| !body.trim().is_empty())
        .ok_or_else(|| Failure::argument("Missing required --body or --body-file"))
}

fn add_comment(call: &Call, env: Env) -> Result<Reply, Failure> {
    let body = comment_body(call)?;
    let issue = found(env, &identifier(call)?, "")?;
    let mut input = json!({"issueId": issue["id"], "body": body});
    if let Some(parent) = call.optional("reply-to") {
        input["parentId"] = json!(parent);
    }
    if let Some(write) = call.optional("write-id") {
        input["id"] = json!(write);
    }
    let answer = ask(
        env,
        "mutation($input: CommentCreateInput!) { commentCreate(input: $input) { success comment { id } } }",
        &json!({ "input": input }),
    )?;
    made(&answer, "commentCreate")?;
    let id = string(&answer["commentCreate"]["comment"]["id"]);
    let identifier = string(&issue["identifier"]);
    Ok(reply(
        json!({"comment": {"id": id}, "issue": {"identifier": identifier}}),
        format!("Added comment {id} to {identifier}."),
    ))
}

/// The issue and the body of a comment.
fn comment(env: Env, id: &str) -> Result<Value, Failure> {
    let mut answer = ask(
        env,
        "query($id: String!) { comment(id: $id) { body issue { identifier } } }",
        &json!({ "id": id }),
    )?;
    Ok(answer["comment"].take())
}

fn lost_comment(found: &Value, id: &str) -> String {
    format!(
        "the comment {} on {}, which says:\n{}",
        safe(id),
        string(&found["issue"]["identifier"]),
        string(&found["body"])
    )
}

fn edit_comment(call: &Call, env: Env) -> Result<Reply, Failure> {
    let (id, body) = (call.required("id")?, comment_body(call)?);
    let found = comment(env, id)?;
    if found["body"] != body.as_str() {
        confirmed(call, &lost_comment(&found, id))?;
    }
    let answer = ask(
        env,
        "mutation($id: String!, $input: CommentUpdateInput!) { commentUpdate(id: $id, input: $input) { success } }",
        &json!({"id": id, "input": {"body": body}}),
    )?;
    made(&answer, "commentUpdate")?;
    let identifier = string(&found["issue"]["identifier"]);
    Ok(reply(
        json!({"comment": {"id": id}, "issue": {"identifier": identifier}}),
        format!("Edited comment {} on {identifier}.", safe(id)),
    ))
}

fn delete_comment(call: &Call, env: Env) -> Result<Reply, Failure> {
    let id = call.required("id")?;
    // Read first, to say what is lost.
    let found = comment(env, id)?;
    confirmed(call, &lost_comment(&found, id))?;
    let answer = ask(
        env,
        "mutation($id: String!) { commentDelete(id: $id) { success } }",
        &json!({ "id": id }),
    )?;
    made(&answer, "commentDelete")?;
    let identifier = string(&found["issue"]["identifier"]);
    let body = string(&found["body"]);
    Ok(reply(
        json!({"comment": {"id": id, "body": body}, "issue": {"identifier": identifier}}),
        format!(
            "Deleted comment {} from {identifier}. It said:\n{body}",
            safe(id)
        ),
    ))
}

fn attach(call: &Call, env: Env) -> Result<Reply, Failure> {
    let url = call.required("url")?;
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err(Failure::argument("--url must be an absolute http(s) link"));
    }
    let title = call.optional("title").unwrap_or(url);
    let issue = found(env, &identifier(call)?, "")?;
    let answer = ask(
        env,
        "mutation($id: String!, $url: String!, $title: String) { attachmentLinkURL(issueId: $id, url: $url, title: $title) { success } }",
        &json!({"id": issue["id"], "url": url, "title": title}),
    )?;
    made(&answer, "attachmentLinkURL")?;
    let identifier = string(&issue["identifier"]);
    Ok(reply(
        json!({"attachment": {"title": title, "url": url}, "issue": {"identifier": identifier}}),
        format!("Attached {} to {identifier}.", safe(title)),
    ))
}

/// The team of a new issue: the one of `--team`, or the only one there is.
fn team_of_new(call: &Call, env: Env) -> Result<Value, Failure> {
    if let Some(team) = call.optional("team") {
        return team_of(env, team);
    }
    match <[Value; 1]>::try_from(all_teams(env)?) {
        Ok([only]) => Ok(only),
        Err(_) => Err(Failure::argument("Missing required --team")),
    }
}

/// What `--state`, `--assignee`, `--label` and the like say of a new issue.
fn new_issue(call: &Call, env: Env, team: &str, title: &str) -> Result<Value, Failure> {
    let mut input = json!({"teamId": team, "title": title});
    if let Some(body) = body(call)? {
        input["description"] = json!(body);
    }
    if let Some(wanted) = call.optional("state") {
        let (_, states) = of_team(env, team, "states", "id name type")?;
        input["stateId"] = id_of(&states, wanted, "state")?;
    }
    if let Some(user) = call.optional("assignee") {
        input["assigneeId"] = if user == "me" { me(env)? } else { json!(user) };
    }
    if let Some(priority) = call.optional("priority") {
        input["priority"] = json!(priority_of(priority)?);
    }
    if let Some(estimate) = call.optional("estimate") {
        input["estimate"] = json!(number(estimate)?);
    }
    if let Some(date) = call.optional("due-date") {
        input["dueDate"] = json!(date);
    }
    if !call.all("label").is_empty() {
        input["labelIds"] = json!(label_ids(env, team, &call.all("label"))?);
    }
    let parent = match (call.optional("parent"), call.has("parent-current")) {
        (Some(_), true) => {
            return Err(Failure::argument(
                "Pass --parent or --parent-current, not both.",
            ));
        }
        (Some(parent), false) => Some(parent.to_owned()),
        (None, true) => Some(worktree::linked_linear(call.here)?),
        (None, false) => None,
    };
    if let Some(parent) = parent {
        input["parentId"] = found(env, &parent, "")?["id"].take();
    }
    if let Some(project) = call.optional("project") {
        input["projectId"] = more::project_id(env, project)?;
    }
    if let Some(write) = call.optional("write-id") {
        input["id"] = json!(write);
    }
    Ok(input)
}

fn create(call: &Call, env: Env) -> Result<Reply, Failure> {
    let title = call.required("title")?;
    let team = team_of_new(call, env)?;
    let team = team["id"].as_str().unwrap_or_default();
    let input = new_issue(call, env, team, title)?;
    let mut answer = ask(
        env,
        "mutation($input: IssueCreateInput!) { issueCreate(input: $input) { success issue { identifier title url } } }",
        &json!({ "input": input }),
    )?;
    made(&answer, "issueCreate")?;
    let issue = answer["issueCreate"]["issue"].take();
    let text = format!(
        "Created {}: {}.",
        string(&issue["identifier"]),
        string(&issue["title"])
    );
    Ok(reply(json!({ "issue": issue }), text))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::super::test_call;
    use super::*;
    use crate::github::trackers::tests::{answering, env};

    const ISSUE: &str = r#"{"data":{"issue":{"id":"i1","identifier":"ENG-2","title":"Go","team":{"id":"t1"},"labels":{"nodes":[{"id":"l1","name":"Old"}]}}}}"#;
    const TEAMS: &str =
        r#"{"data":{"teams":{"nodes":[{"id":"t1","key":"ENG","name":"Engineering"}]}}}"#;
    const LABELS: &str = r#"{"data":{"team":{"labels":{"nodes":[{"id":"l1","name":"Old"},{"id":"l2","name":"Bug"}]}}}}"#;
    const ANSWERS: &[&str] = &[
        ISSUE,
        TEAMS,
        LABELS,
        r#"{"data":{"issueUpdate":{"success":true}}}"#,
        r#"{"data":{"comment":{"body":"old words","issue":{"identifier":"ENG-2"}}}}"#,
        r#"{"data":{"comment":{"body":"old words","issue":{"identifier":"ENG-2"}}}}"#,
        r#"{"data":{"commentDelete":{"success":true}}}"#,
    ];

    #[test]
    fn a_label_is_added_and_a_deleted_comment_is_told_at_a_stand_in() {
        let (address, asked) = answering(ANSWERS);
        let pairs = [
            ("ORCXIDE_LINEAR_API_KEY", "k"),
            ("ORCXIDE_LINEAR_API_URL", address.as_str()),
        ];
        let env = env(&pairs);
        let url = "https://linear.app/acme/issue/ENG-2/go";
        let call = test_call("linear label add", Path::new("/"), &[url, "--label", "bug"]);
        assert_eq!(
            add_labels(&call, &env).expect("labels").text,
            "Updated ENG-2 labels."
        );
        let call = test_call("linear comment delete", Path::new("/"), &["c1"]);
        let refused = delete_comment(&call, &env).map(drop).expect_err("refused");
        assert!(
            refused
                .message
                .ends_with("the comment c1 on ENG-2, which says:\nold words"),
            "{}",
            refused.message
        );
        let call = test_call("linear comment delete", Path::new("/"), &["c1", "--force"]);
        assert_eq!(
            delete_comment(&call, &env).expect("delete").text,
            "Deleted comment c1 from ENG-2. It said:\nold words"
        );
        let asked = asked.join().expect("stand-in");
        assert!(
            asked[0].contains(r#""variables":{"id":"ENG-2"}"#),
            "{asked:?}"
        );
        assert!(asked[3].contains(r#""labelIds":["l1","l2"]"#), "{asked:?}");
    }

    #[test]
    fn nothing_is_asked_without_a_key() {
        let none = |_: &str| None;
        let call = test_call("linear team list", Path::new("/"), &[]);
        assert_eq!(
            teams(&call, &none).map(|_| ()).map_err(|f| f.code),
            Err("linear_not_connected")
        );
    }

    #[test]
    fn what_an_issue_has_is_not_cleared_without_force() {
        let issue = json!({"identifier": "ENG-2", "priority": 2, "estimate": 3, "dueDate": "2027-01-01",
            "assignee": {"displayName": "Ann"}});
        let call = test_call("linear estimate clear", Path::new("/"), &["ENG-2"]);
        for (operation, said) in [
            ("assignee", "Ann"),
            ("priority", "high"),
            ("estimate", "3"),
            ("due date", "2027-01-01"),
        ] {
            let refused = keep(&call, &issue, operation).expect_err("refused");
            assert!(refused.message.contains(said), "{}", refused.message);
            assert!(keep(&call, &json!({"priority": 0}), operation).is_ok());
        }
    }

    #[test]
    fn a_label_or_the_text_of_a_comment_is_not_lost_without_force() {
        const COMMENT: &str =
            r#"{"data":{"comment":{"body":"old words","issue":{"identifier":"ENG-2"}}}}"#;
        let (address, asked) = answering(&[ISSUE, TEAMS, LABELS, COMMENT]);
        let pairs = [
            ("ORCXIDE_LINEAR_API_KEY", "k"),
            ("ORCXIDE_LINEAR_API_URL", address.as_str()),
        ];
        let env = env(&pairs);
        let call = |command: &str, words: &[&str]| test_call(command, Path::new("/"), words);
        let remove = call("linear label remove", &["ENG-2", "--label", "old"]);
        let said = remove_labels(&remove, &env)
            .map(drop)
            .expect_err("refused")
            .message;
        assert!(said.contains("the labels Old of ENG-2"), "{said}");
        let edit = call("linear comment edit", &["c1", "--body", "new words"]);
        let said = edit_comment(&edit, &env)
            .map(drop)
            .expect_err("refused")
            .message;
        assert!(said.ends_with("which says:\nold words"), "{said}");
        let asked = asked.join().expect("stand-in");
        assert!(
            asked.iter().all(|request| !request.contains("mutation")),
            "{asked:?}"
        );
    }
}
