//! A new issue of Linear or Jira: what can be chosen for it, and its creation.
//!
//! The choices, the required fields of Jira and how their values are sent follow Orca
//! (<https://github.com/stablyai/orca>) at commit f1b33602821c: `src/renderer/src/components/task-page/linear/creation/`,
//! `src/renderer/src/components/task-page/jira/creation/` and `src/shared/jira/jira-create-adf.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use super::forges::Env;
use super::tickets::{Choice, choices, line, list};
use super::trackers::{Service, Tracker, account_id, ask, checked, configured, graphql};
use crate::i18n::{tr, trf};

/// A field that Jira asks for beyond the ones every issue has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extra {
    pub key: String,
    pub name: String,
    kind: String,
    items: String,
    custom: String,
    /// The values it can take, when Jira says them; a field of one person takes those who can be assigned.
    pub allowed: Vec<Choice>,
    /// The name the value of each of those is sent under.
    by: &'static str,
}

impl Extra {
    /// Whether one person is chosen for it, who is searched for.
    pub fn takes_person(&self) -> bool {
        self.kind == "user"
    }

    /// What its empty line says.
    pub fn placeholder(&self) -> String {
        if self.kind == "array" {
            tr("Comma-separated values").to_owned()
        } else {
            trf("Enter {}", &[&self.name])
        }
    }

    pub fn takes_many(&self) -> bool {
        self.kind == "array"
    }
}

/// What can be chosen for a new issue in one team or project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// The teams of Linear or the projects of Jira, and the one the rest is of.
    pub places: Vec<Choice>,
    pub place: String,
    /// The issue types of Jira, and the one the fields are of.
    pub kinds: Vec<Choice>,
    pub kind: String,
    pub states: Vec<Choice>,
    pub people: Vec<Choice>,
    pub labels: Vec<Choice>,
    pub projects: Vec<Choice>,
    pub extras: Vec<Extra>,
    /// Whether the screen of Jira that creates it takes an assignee.
    pub assignable: bool,
    /// Who the token of Jira belongs to.
    pub me: Option<Choice>,
}

/// What a new issue is to be.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub title: String,
    pub description: String,
    pub state: Option<String>,
    pub assignee: Option<String>,
    /// Linear's number for it; 0 is none.
    pub priority: u8,
    pub project: Option<String>,
    pub labels: Vec<String>,
    /// What was typed or chosen for the extra fields, by their keys.
    pub extras: HashMap<String, String>,
}

/// The one that was asked for, or else the first.
fn chosen(all: &[Choice], wanted: Option<&str>) -> Result<String, String> {
    all.iter()
        .find(|one| Some(one.id.as_str()) == wanted)
        .or_else(|| all.first())
        .map(|one| one.id.clone())
        .ok_or_else(|| tr("There is no team or project to create it in").to_owned())
}

fn linear(service: &Service, place: Option<&str>) -> Result<Options, String> {
    let teams = graphql(
        service,
        "query { teams(first: 100) { nodes { id key name } } }",
        &json!({}),
    )?;
    let places: Vec<Choice> = list(&teams["teams"]["nodes"])
        .iter()
        .filter_map(|team| {
            Some(Choice {
                id: team["id"].as_str()?.to_owned(),
                name: format!("{} — {}", line(&team["key"]), line(&team["name"])),
            })
        })
        .collect();
    let place = chosen(&places, place)?;
    let found = graphql(
        service,
        "query($id: String!) { team(id: $id) { states { nodes { id name } } \
         members(first: 100) { nodes { id displayName } } labels(first: 100) { nodes { id name } } \
         projects(first: 100) { nodes { id name } } } }",
        &json!({ "id": place }),
    )?;
    let team = &found["team"];
    Ok(Options {
        places,
        place,
        kinds: Vec::new(),
        kind: String::new(),
        states: choices(&team["states"]["nodes"], "id", "name"),
        people: choices(&team["members"]["nodes"], "id", "displayName"),
        labels: choices(&team["labels"]["nodes"], "id", "name"),
        projects: choices(&team["projects"]["nodes"], "id", "name"),
        extras: Vec::new(),
        assignable: true,
        me: None,
    })
}

pub(super) fn extra(field: &Value, people: &[Choice]) -> Option<Extra> {
    let schema = &field["schema"];
    let kind = line(&schema["type"]);
    let by = ["id", "value", "name"]
        .into_iter()
        .find(|by| field["allowedValues"][0][*by].is_string())
        .unwrap_or("id");
    let values = || {
        list(&field["allowedValues"])
            .iter()
            .filter_map(|value| {
                let shown = ["name", "value", "id"]
                    .iter()
                    .find_map(|by| value[*by].as_str())?;
                Some(Choice {
                    id: value[by].as_str()?.to_owned(),
                    name: line(&json!(shown)),
                })
            })
            .collect()
    };
    let allowed = if kind == "user" {
        people.to_vec()
    } else {
        values()
    };
    Some(Extra {
        key: field["key"].as_str()?.to_owned(),
        name: line(&field["name"]),
        kind,
        items: line(&schema["items"]),
        custom: line(&schema["custom"]),
        allowed,
        by,
    })
}

fn jira(service: &Service, place: Option<&str>, kind: Option<&str>) -> Result<Options, String> {
    let get = |path: &str| ask(service, "GET", &service.url(path), None);
    let found = get(if service.server {
        "/rest/api/3/project"
    } else {
        "/rest/api/3/project/search?maxResults=100"
    })?;
    let places: Vec<Choice> = list(if service.server {
        &found
    } else {
        &found["values"]
    })
    .iter()
    .filter_map(|project| {
        Some(Choice {
            id: project["key"].as_str()?.to_owned(),
            name: format!("{} — {}", line(&project["key"]), line(&project["name"])),
        })
    })
    .collect();
    let place = chosen(&places, place)?;
    let project = checked(&place)?;
    let found = get(&format!(
        "/rest/api/3/issue/createmeta/{project}/issuetypes"
    ))?;
    // Server answers a page of `values`.
    let kinds = choices(
        found.get("issueTypes").unwrap_or_else(|| &found["values"]),
        "id",
        "name",
    );
    let kind = chosen(&kinds, kind)?;
    let fields = get(&format!(
        "/rest/api/3/issue/createmeta/{project}/issuetypes/{}",
        checked(&kind)?
    ))?;
    let fields = list(fields.get("fields").unwrap_or_else(|| &fields["values"]));
    // People are searched for as they are typed; only the one of the token is offered without that.
    let me = get("/rest/api/3/myself").ok().and_then(|me| {
        Some(Choice {
            id: account_id(&me)?.to_owned(),
            name: line(&me["displayName"]),
        })
    });
    let system = ["project", "issuetype", "summary", "description", "assignee"];
    let extras = fields
        .iter()
        .filter(|field| field["required"] == true)
        .filter(|field| !system.iter().any(|key| field["key"] == *key))
        .filter_map(|field| extra(field, &[]))
        .collect();
    let assignable = fields.iter().any(|field| field["key"] == "assignee");
    Ok(Options {
        places,
        place,
        kinds,
        kind,
        states: Vec::new(),
        people: Vec::new(),
        labels: Vec::new(),
        projects: Vec::new(),
        extras,
        assignable,
        me,
    })
}

/// What can be chosen in `place`, the first team or project when none is named.
pub fn options(
    tracker: Tracker,
    place: Option<&str>,
    kind: Option<&str>,
    env: Env,
) -> Result<Options, String> {
    let service = configured(tracker, env)?;
    match tracker {
        Tracker::Linear => linear(&service, place),
        Tracker::Jira => jira(&service, place, kind),
    }
}

/// What Jira is sent for what was typed or chosen for a field; nothing for an empty one.
pub(super) fn value_of(service: &Service, field: &Extra, typed: &str) -> Option<Value> {
    let typed = typed.trim();
    if typed.is_empty() {
        return None;
    }
    if field.kind == "user" {
        return Some(service.person(&json!(typed)));
    }
    // Jira rejects a bare issue key, which a sub-task needs for its parent.
    if field.kind == "issuelink" {
        return Some(json!({ "key": typed }));
    }
    let option = |part: &str| {
        field
            .allowed
            .iter()
            .find(|one| one.id == part || one.name == part)
            .map_or_else(|| json!(part), |one| json!({ field.by: one.id }))
    };
    if field.takes_many() {
        let parts = typed
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty());
        return Some(Value::Array(
            parts
                .map(|part| {
                    if field.items == "user" {
                        service.person(&json!(part))
                    } else if field.allowed.is_empty() {
                        json!(part)
                    } else {
                        option(part)
                    }
                })
                .collect(),
        ));
    }
    if !field.allowed.is_empty() {
        return Some(option(typed));
    }
    if field.kind == "number" {
        let number = typed.parse::<i64>().map(Value::from).ok();
        let number = number.or_else(|| {
            let real = typed.parse::<f64>().ok()?;
            serde_json::Number::from_f64(real).map(Value::Number)
        });
        return Some(number.unwrap_or_else(|| json!(typed)));
    }
    if field.custom.contains(":textarea") || field.kind == "textarea" {
        return Some(service.body(typed));
    }
    Some(json!(typed))
}

/// Create the issue that `draft` says in the team or project of `options`, and give its key.
pub fn create(
    tracker: Tracker,
    options: &Options,
    draft: &Draft,
    env: Env,
) -> Result<String, String> {
    let service = configured(tracker, env)?;
    let title = draft.title.trim();
    if title.is_empty() {
        return Err(tr("Write a title first").to_owned());
    }
    let key = match tracker {
        Tracker::Linear => {
            let mut input =
                json!({ "teamId": options.place, "title": title, "priority": draft.priority });
            if !draft.description.trim().is_empty() {
                input["description"] = json!(draft.description);
            }
            for (name, value) in [
                ("stateId", &draft.state),
                ("assigneeId", &draft.assignee),
                ("projectId", &draft.project),
            ] {
                if let Some(value) = value {
                    input[name] = json!(value);
                }
            }
            if !draft.labels.is_empty() {
                input["labelIds"] = json!(draft.labels);
            }
            let query = "mutation($input: IssueCreateInput!) { issueCreate(input: $input) { success issue { identifier } } }";
            let answer = graphql(&service, query, &json!({ "input": input }))?;
            answer["issueCreate"]["issue"]["identifier"]
                .as_str()
                .map(str::to_owned)
        }
        Tracker::Jira => {
            let mut fields = Map::new();
            for extra in &options.extras {
                let typed = draft.extras.get(&extra.key).map_or("", String::as_str);
                let value = value_of(&service, extra, typed)
                    .ok_or_else(|| trf("Fill in {} first", &[&extra.name]))?;
                fields.insert(extra.key.clone(), value);
            }
            fields.insert("project".to_owned(), json!({ "key": options.place }));
            fields.insert("issuetype".to_owned(), json!({ "id": options.kind }));
            fields.insert("summary".to_owned(), json!(title));
            if !draft.description.trim().is_empty() {
                fields.insert("description".to_owned(), service.body(&draft.description));
            }
            if let Some(person) = draft.assignee.as_ref().filter(|_| options.assignable) {
                fields.insert("assignee".to_owned(), service.person(&json!(person)));
            }
            let url = service.url("/rest/api/3/issue");
            let made = ask(&service, "POST", &url, Some(&json!({ "fields": fields })))?;
            made["key"].as_str().map(str::to_owned)
        }
    };
    key.ok_or_else(|| tr("Failed to create issue.").to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::trackers::tests::{answering, env};

    #[test]
    fn jira_is_asked_for_its_required_fields_and_sent_them_in_its_shapes() {
        let (url, served) = answering(&[
            r#"{"values":[{"key":"AB","name":"Board"}]}"#,
            r#"{"issueTypes":[{"id":"10","name":"Task"},{"id":"11","name":"Bug"}]}"#,
            r#"{"fields":[{"key":"summary","required":true},{"key":"assignee","required":false},
                {"key":"c1","name":"Severity","required":true,"schema":{"type":"option"},"allowedValues":[{"id":"2","value":"Major"}]},
                {"key":"c2","name":"Points","required":true,"schema":{"type":"number"}},
                {"key":"parent","name":"Parent","required":true,"schema":{"type":"issuelink"}}]}"#,
            r#"{"accountId":"a1","displayName":"C"}"#,
            r#"{"key":"AB-7"}"#,
        ]);
        let pairs = [
            ("ORCXIDE_JIRA_URL", url.as_str()),
            ("ORCXIDE_JIRA_EMAIL", "a@b.example"),
            ("ORCXIDE_JIRA_API_TOKEN", "t"),
        ];
        let env = env(&pairs);
        let found = options(Tracker::Jira, None, Some("11"), &env).expect("options");
        assert_eq!((found.place.as_str(), found.kind.as_str()), ("AB", "11"));
        let names: Vec<&str> = found.extras.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Severity", "Points", "Parent"]);
        let mut draft = Draft {
            title: " New ".to_owned(),
            assignee: Some("a1".to_owned()),
            ..Draft::default()
        };
        // Nothing is sent while a required field is empty.
        assert!(create(Tracker::Jira, &found, &draft, &env).is_err());
        for (key, typed) in [("c1", "2"), ("c2", "3"), ("parent", "AB-1")] {
            draft.extras.insert(key.to_owned(), typed.to_owned());
        }
        assert_eq!(
            create(Tracker::Jira, &found, &draft, &env),
            Ok("AB-7".to_owned())
        );
        let asked = served.join().expect("served");
        for part in [
            r#""c1":{"id":"2"}"#,
            r#""c2":3"#,
            r#""parent":{"key":"AB-1"}"#,
            r#""summary":"New""#,
            r#""assignee":{"accountId":"a1"}"#,
        ] {
            assert!(asked[4].contains(part), "{part}: {}", asked[4]);
        }
    }

    #[test]
    fn linear_is_sent_what_was_chosen() {
        let (url, served) = answering(&[
            r#"{"data":{"teams":{"nodes":[{"id":"t1","key":"EN","name":"Eng"}]}}}"#,
            r#"{"data":{"team":{"states":{"nodes":[{"id":"s1","name":"Todo"}]},"projects":{"nodes":[]}}}}"#,
            r#"{"data":{"issueCreate":{"success":true,"issue":{"identifier":"EN-9"}}}}"#,
        ]);
        let pairs = [
            ("ORCXIDE_LINEAR_API_KEY", "k"),
            ("ORCXIDE_LINEAR_API_URL", url.as_str()),
        ];
        let env = env(&pairs);
        let found = options(Tracker::Linear, None, None, &env).expect("options");
        let draft = Draft {
            title: "New".to_owned(),
            state: Some("s1".to_owned()),
            priority: 2,
            ..Draft::default()
        };
        assert_eq!(
            create(Tracker::Linear, &found, &draft, &env),
            Ok("EN-9".to_owned())
        );
        let asked = served.join().expect("served");
        assert!(
            asked[2]
                .contains(r#""input":{"teamId":"t1","title":"New","priority":2,"stateId":"s1"}"#),
            "{}",
            asked[2]
        );
    }
}
