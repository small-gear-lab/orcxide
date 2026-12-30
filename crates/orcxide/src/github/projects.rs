// What is asked of GitHub about projects, and how the rows of a view are grouped and sorted, follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/main/github/project-view/project-view-config.ts
//   src/main/github/project-view/project-view-discovery.ts
//   src/main/github/project-view/project-view-item-page.ts
//   src/main/github/project-view/project-view-query-fragments.ts
//   src/main/github/project-view/project-view-reference.ts
//   src/main/github/project-view/project-field-mutations.ts
//   src/shared/github/projects/project-gh-auth-commands.ts
//   src/shared/github/projects/project-group-sort.ts
// and, for issue types and parent issues (commit 9e2ada721b08):
//   src/main/github/project-view/issue-type-mutation.ts
//   src/main/github/project-view/repository-field-options.ts
//   src/main/github/project-view/project-view-item-normalization.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! GitHub Projects, asked with the `gh` of the user: the projects, the views of one, the items of a view, and the
//! change of a field.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use super::Gh;
use crate::i18n::{tr, trf};

/// How many pages of a hundred items are read.
const PAGES: usize = 5;
/// The column that says what an item is; a project has no field for it.
pub const TYPE: &str = "__TYPE__";
/// The fields of a view that GitHub fills from the issue itself.
pub const ISSUE_TYPE: &str = "ISSUE_TYPE";
pub const PARENT_ISSUE: &str = "PARENT_ISSUE";

const FIELD: &str = "fragment FieldConfig on ProjectV2FieldConfiguration {
  ... on ProjectV2Field { id name dataType }
  ... on ProjectV2SingleSelectField { id name dataType options { id name color } }
  ... on ProjectV2IterationField { id name dataType configuration {
    iterations { id title } completedIterations { id title } } }
}";

const NAMED: &str = "field { ... on ProjectV2Field { id } ... on ProjectV2SingleSelectField { id } \
    ... on ProjectV2IterationField { id } }";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reference {
    pub owner: String,
    /// Not said by `owner/number`.
    pub organization: Option<bool>,
    pub number: u32,
    pub view: Option<u32>,
}

/// A name of a user or an organization, which is put into a query.
fn is_slug(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 100
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The project that an address of one, or `owner/number`, names.
pub fn parse(text: &str) -> Option<Reference> {
    let text = text.trim();
    let address = text
        .strip_prefix("https://github.com/")
        .or_else(|| text.strip_prefix("http://github.com/"));
    let (organization, rest) = match address {
        Some(path) => {
            let path = path.split(['?', '#']).next().unwrap_or_default();
            let (kind, rest) = path.split_once('/')?;
            let organization = match kind {
                "orgs" => true,
                "users" => false,
                _ => return None,
            };
            (Some(organization), rest)
        }
        None => (None, text),
    };
    let mut parts = rest.trim_end_matches('/').split('/');
    let owner = parts.next().filter(|owner| is_slug(owner))?.to_owned();
    let mut number = parts.next()?;
    if organization.is_some() {
        if number != "projects" {
            return None;
        }
        number = parts.next()?;
    }
    let number = number.parse().ok().filter(|&number| number > 0)?;
    let view = match (parts.next(), parts.next()) {
        (Some("views"), Some(view)) if organization.is_some() => Some(view.parse().ok()?),
        (None, _) => None,
        _ => return None,
    };
    Some(Reference {
        owner,
        organization,
        number,
        view,
    })
}

/// What `gh` said, as what is to be done about it.
fn said(error: &str) -> String {
    let lower = error.to_lowercase();
    if lower.contains("required scopes")
        || lower.contains("insufficient_scopes")
        || lower.contains("missing required scope")
    {
        trf(
            "GitHub project access needs additional scopes. Run `{}`.",
            &["gh auth refresh -s project -s read:org -s repo"],
        )
    } else if lower.contains("could not resolve to a") {
        tr("Project or view not found.").to_owned()
    } else {
        error.to_owned()
    }
}

fn graphql(gh: &Gh, query: &str, variables: &Value) -> Result<Value, String> {
    let body = json!({ "query": query, "variables": variables }).to_string();
    let answer = gh
        .run(&["api", "graphql", "--input", "-"], Some(&body))
        .map_err(|error| said(&error))?;
    let mut answer: Value = serde_json::from_slice(&answer).map_err(|error| error.to_string())?;
    if let Some(error) = answer["errors"].get(0) {
        return Err(said(error["message"].as_str().unwrap_or_default()));
    }
    Ok(answer["data"].take())
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn nodes(value: &Value) -> impl Iterator<Item = &Value> {
    value["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|node| !node.is_null())
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Summary {
    pub owner: String,
    pub organization: bool,
    pub number: u32,
    pub title: String,
}

fn number(value: &Value) -> u32 {
    value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or_default()
}

/// The projects of the account that is signed in, and of its organizations.
pub fn list(gh: &Gh) -> Result<Vec<Summary>, String> {
    let data = graphql(
        gh,
        "query { viewer { login projectsV2(first: 50) { nodes { number title } }
           organizations(first: 50) { nodes { login projectsV2(first: 50) { nodes { number title } } } } } }",
        &json!({}),
    )?;
    let viewer = &data["viewer"];
    let of = |account: &Value, organization| {
        nodes(&account["projectsV2"])
            .map(|project| Summary {
                owner: text(&account["login"]),
                organization,
                number: number(&project["number"]),
                title: text(&project["title"]),
            })
            .collect::<Vec<_>>()
    };
    let mut found = of(viewer, false);
    for organization in nodes(&viewer["organizations"]) {
        found.extend(of(organization, true));
    }
    Ok(found)
}

/// The items of a list that is not one of GraphQL's.
fn nodes_of(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// How a view is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Table,
    Board,
    Roadmap,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub id: String,
    pub name: String,
    /// As GitHub names it: `TITLE`, `SINGLE_SELECT`, `NUMBER` and others.
    pub data_type: String,
    /// What a single select or an iteration can be, in order: the number and the name of each.
    pub choices: Vec<(String, String)>,
    /// The color of each choice of a single select, as GitHub names it, by its number.
    pub colors: BTreeMap<String, String>,
}

impl Field {
    fn of(node: &Value) -> Option<Self> {
        let choices = |list: &Value, name: &str| -> Vec<(String, String)> {
            list.as_array()
                .into_iter()
                .flatten()
                .map(|choice| (text(&choice["id"]), text(&choice[name])))
                .collect()
        };
        let configuration = &node["configuration"];
        let mut offered = choices(&node["options"], "name");
        offered.extend(choices(&configuration["completedIterations"], "title"));
        offered.extend(choices(&configuration["iterations"], "title"));
        let colors = nodes_of(&node["options"])
            .map(|choice| (text(&choice["id"]), text(&choice["color"])))
            .filter(|(_, color)| !color.is_empty())
            .collect();
        Some(Self {
            id: node["id"].as_str()?.to_owned(),
            name: text(&node["name"]),
            data_type: text(&node["dataType"]),
            choices: offered,
            colors,
        })
    }

    /// Whether a value of it can be given here.
    pub fn editable(&self) -> bool {
        matches!(
            self.data_type.as_str(),
            "SINGLE_SELECT" | "ITERATION" | "TEXT" | "NUMBER" | "DATE" | ISSUE_TYPE
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub number: u32,
    pub name: String,
    pub layout: Layout,
    /// The field whose choices a board view says its columns are.
    pub column: Option<Field>,
    pub filter: String,
    pub fields: Vec<Field>,
    pub group: Option<Field>,
    /// The fields that it is sorted by, and whether from the last.
    pub sort: Vec<(Field, bool)>,
}

impl View {
    fn of(node: &Value) -> Self {
        let mut fields: Vec<Field> = nodes(&node["fields"]).filter_map(Field::of).collect();
        let after_title = fields
            .iter()
            .position(|field| field.data_type == "TITLE")
            .map_or(0, |at| at + 1);
        fields.insert(
            after_title,
            Field {
                id: TYPE.to_owned(),
                name: tr("Type").to_owned(),
                data_type: TYPE.to_owned(),
                choices: Vec::new(),
                colors: BTreeMap::new(),
            },
        );
        Self {
            number: number(&node["number"]),
            name: text(&node["name"]),
            layout: match node["layout"].as_str() {
                Some("BOARD_LAYOUT") => Layout::Board,
                Some("ROADMAP_LAYOUT") => Layout::Roadmap,
                _ => Layout::Table,
            },
            column: nodes(&node["verticalGroupByFields"]).find_map(Field::of),
            filter: text(&node["filter"]),
            fields,
            group: nodes(&node["groupByFields"]).find_map(Field::of),
            sort: nodes(&node["sortByFields"])
                .filter_map(|sort| Some((Field::of(&sort["field"])?, sort["direction"] == "DESC")))
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub title: String,
    pub url: String,
    pub views: Vec<View>,
}

/// The project that `reference` names, with its views.
pub fn open(gh: &Gh, reference: &Reference) -> Result<Project, String> {
    let asked_with = |root: &str, board: &str| {
        let query = format!(
            "query($owner: String!, $number: Int!) {{ {root}(login: $owner) {{ projectV2(number: $number) {{
               id title url views(first: 20) {{ nodes {{ number name layout filter
                 fields(first: 50) {{ nodes {{ ...FieldConfig }} }}
                 groupByFields(first: 10) {{ nodes {{ ...FieldConfig }} }} {board}
                 sortByFields(first: 10) {{ nodes {{ direction field {{ ...FieldConfig }} }} }} }} }} }} }} }} {FIELD}"
        );
        let variables = json!({ "owner": reference.owner, "number": reference.number });
        let mut data = graphql(gh, &query, &variables)?;
        Ok::<_, String>(data[root]["projectV2"].take())
    };
    let ask = |root: &str| {
        let board = "verticalGroupByFields(first: 10) { nodes { ...FieldConfig } }";
        asked_with(root, board).or_else(|error| {
            if error.contains("verticalGroupByFields") {
                asked_with(root, "")
            } else {
                Err(error)
            }
        })
    };
    let found = match reference.organization {
        Some(true) => ask("organization")?,
        Some(false) => ask("user")?,
        // It is not said whose it is.
        None => ask("organization").or_else(|_| ask("user"))?,
    };
    if found.is_null() {
        return Err(tr("Project or view not found.").to_owned());
    }
    Ok(Project {
        id: text(&found["id"]),
        title: text(&found["title"]),
        url: text(&found["url"]),
        views: nodes(&found["views"]).map(View::of).collect(),
    })
}

/// What an item has in one field.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub text: String,
    /// The number of the choice, for a single select or an iteration.
    pub choice: Option<String>,
    pub number: Option<f64>,
    /// The first day and the length of an iteration.
    pub iteration: Option<(String, u64)>,
}

impl Cell {
    fn words(text: String) -> Option<Self> {
        (!text.is_empty()).then_some(Self {
            text,
            choice: None,
            number: None,
            iteration: None,
        })
    }

    fn of(value: &Value) -> Option<Self> {
        let choice = value["optionId"]
            .as_str()
            .or_else(|| value["iterationId"].as_str());
        if let Some(number) = value["number"].as_f64() {
            return Some(Self {
                text: number.to_string(),
                choice: None,
                number: Some(number),
                iteration: None,
            });
        }
        let said = ["name", "title", "text", "date"]
            .iter()
            .find_map(|key| value[*key].as_str())?;
        Self::words(said.to_owned()).map(|cell| Self {
            choice: choice.map(str::to_owned),
            iteration: value["startDate"]
                .as_str()
                .map(|start| (start.to_owned(), value["duration"].as_u64().unwrap_or(1))),
            ..cell
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: String,
    /// Where it stands in the order of the project.
    position: usize,
    /// `ISSUE`, `PULL_REQUEST`, `DRAFT_ISSUE` or `REDACTED`.
    pub kind: String,
    pub title: String,
    pub number: Option<u64>,
    /// Empty for a draft.
    pub url: String,
    /// What GitHub knows the issue or pull request by.
    pub content: String,
    /// Where the parent issue is; empty when it has none.
    pub parent: String,
    /// By the number of the field, and by the type of a field that the content gives.
    cells: HashMap<String, Cell>,
}

impl Row {
    fn of(node: &Value, position: usize) -> Self {
        let content = &node["content"];
        let mut cells = HashMap::new();
        let list = |value: &Value, key: &str| {
            let all: Vec<String> = nodes(value).map(|each| text(&each[key])).collect();
            all.join(", ")
        };
        for (data_type, said) in [
            ("ASSIGNEES", list(&content["assignees"], "login")),
            ("LABELS", list(&content["labels"], "name")),
            ("REPOSITORY", text(&content["repository"]["nameWithOwner"])),
            ("MILESTONE", text(&content["milestone"]["title"])),
        ] {
            if let Some(cell) = Cell::words(said) {
                cells.insert(data_type.to_owned(), cell);
            }
        }
        let kind_of = &content["issueType"];
        if let Some(cell) = Cell::words(text(&kind_of["name"])) {
            let choice = kind_of["id"].as_str().map(str::to_owned);
            cells.insert(ISSUE_TYPE.to_owned(), Cell { choice, ..cell });
        }
        let parent = &content["parent"];
        if let Some(number) = parent["number"].as_u64() {
            let said = format!("#{number} {}", text(&parent["title"]));
            if let Some(cell) = Cell::words(said) {
                cells.insert(PARENT_ISSUE.to_owned(), cell);
            }
        }
        for value in nodes(&node["fieldValues"]) {
            if let (Some(field), Some(cell)) = (value["field"]["id"].as_str(), Cell::of(value)) {
                cells.insert(field.to_owned(), cell);
            }
        }
        let kind = text(&node["type"]);
        let named = match kind.as_str() {
            "ISSUE" => tr("Issue"),
            "PULL_REQUEST" => "PR",
            "DRAFT_ISSUE" => tr("Draft"),
            _ => "",
        };
        if let Some(cell) = Cell::words(named.to_owned()) {
            cells.insert(TYPE.to_owned(), cell);
        }
        Self {
            id: text(&node["id"]),
            position,
            kind,
            title: text(&content["title"]),
            number: content["number"].as_u64(),
            url: text(&content["url"]),
            content: text(&content["id"]),
            parent: text(&parent["url"]),
            cells,
        }
    }

    /// What the content of the item gives for a kind of field, such as `REPOSITORY`.
    pub fn field_text(&self, data_type: &str) -> Option<&str> {
        self.cells.get(data_type).map(|cell| cell.text.as_str())
    }

    pub fn cell(&self, field: &Field) -> Option<&Cell> {
        self.cells
            .get(&field.id)
            .or_else(|| self.cells.get(&field.data_type))
    }
}

/// The items of `project` that `filter` lets through, in its order, and how many there are.
pub fn rows(gh: &Gh, project: &str, filter: &str) -> Result<(Vec<Row>, u64), String> {
    rows_with(
        gh,
        project,
        filter,
        "issueType { id name } parent { number title url }",
    )
    .or_else(|error| {
        // Not every GitHub has issue types and parent issues; the rows are still listed without them.
        if error.contains("issueType") || error.contains("parent") {
            rows_with(gh, project, filter, "")
        } else {
            Err(error)
        }
    })
}

#[allow(non_snake_case)]
fn rows_with(
    gh: &Gh,
    project: &str,
    filter: &str,
    ISSUE_PARTS: &str,
) -> Result<(Vec<Row>, u64), String> {
    let query = format!(
        "query($project: ID!, $filter: String!, $after: String) {{ node(id: $project) {{ ... on ProjectV2 {{
           items(first: 100, after: $after, query: $filter, orderBy: {{ field: POSITION, direction: ASC }}) {{
             totalCount pageInfo {{ hasNextPage endCursor }}
             nodes {{ id type content {{
                 ... on DraftIssue {{ title }}
                 ... on Issue {{ id {ISSUE_PARTS} title number url repository {{ nameWithOwner }} milestone {{ title }}
                   assignees(first: 10) {{ nodes {{ login }} }} labels(first: 20) {{ nodes {{ name }} }} }}
                 ... on PullRequest {{ id title number url repository {{ nameWithOwner }} milestone {{ title }}
                   assignees(first: 10) {{ nodes {{ login }} }} labels(first: 20) {{ nodes {{ name }} }} }} }}
               fieldValues(first: 50) {{ nodes {{
                 ... on ProjectV2ItemFieldSingleSelectValue {{ optionId name {NAMED} }}
                 ... on ProjectV2ItemFieldIterationValue {{ iterationId title startDate duration {NAMED} }}
                 ... on ProjectV2ItemFieldTextValue {{ text {NAMED} }}
                 ... on ProjectV2ItemFieldNumberValue {{ number {NAMED} }}
                 ... on ProjectV2ItemFieldDateValue {{ date {NAMED} }} }} }} }} }} }} }} }}"
    );
    let mut found = Vec::new();
    let mut after = Value::Null;
    let mut total = 0;
    for _ in 0..PAGES {
        let variables = json!({ "project": project, "filter": filter, "after": after });
        let data = graphql(gh, &query, &variables)?;
        let items = &data["node"]["items"];
        total = items["totalCount"].as_u64().unwrap_or_default();
        for node in nodes(items) {
            found.push(Row::of(node, found.len()));
        }
        if items["pageInfo"]["hasNextPage"] != true {
            break;
        }
        after = items["pageInfo"]["endCursor"].clone();
    }
    Ok((found, total))
}

/// Give the field of an item what was typed or chosen: the number of a choice for a single select or an iteration.
/// Nothing takes its value away.
pub fn set(gh: &Gh, project: &str, item: &str, field: &Field, new: &str) -> Result<(), String> {
    let new = new.trim();
    let mut variables = json!({ "project": project, "item": item, "field": field.id });
    let query = if new.is_empty() {
        "mutation($project: ID!, $item: ID!, $field: ID!) { clearProjectV2ItemFieldValue(input: {
           projectId: $project, itemId: $item, fieldId: $field }) { projectV2Item { id } } }"
            .to_owned()
    } else {
        let (of, key, value) = match field.data_type.as_str() {
            "SINGLE_SELECT" => ("String!", "singleSelectOptionId", json!(new)),
            "ITERATION" => ("String!", "iterationId", json!(new)),
            "TEXT" => ("String!", "text", json!(new)),
            "DATE" => ("Date!", "date", json!(new)),
            "NUMBER" => {
                let number: f64 = new
                    .parse()
                    .ok()
                    .filter(|n: &f64| n.is_finite())
                    .ok_or_else(|| trf("Not a number: {}", &[new]))?;
                ("Float!", "number", json!(number))
            }
            _ => return Err(tr("This field cannot be changed here").to_owned()),
        };
        variables["value"] = value;
        format!(
            "mutation($project: ID!, $item: ID!, $field: ID!, $value: {of}) {{ updateProjectV2ItemFieldValue(input: {{
               projectId: $project, itemId: $item, fieldId: $field, value: {{ {key}: $value }} }}) {{
               projectV2Item {{ id }} }} }}"
        )
    };
    graphql(gh, &query, &variables).map(drop)
}

/// The types that the issues of `repository` (`owner/name`) can have.
pub fn issue_types(gh: &Gh, repository: &str) -> Result<Vec<(String, String)>, String> {
    let (owner, name) = repository
        .split_once('/')
        .ok_or_else(|| tr("Project or view not found.").to_owned())?;
    let query = "query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) {
        issueTypes(first: 50) { nodes { id name } } } }";
    let data = graphql(gh, query, &json!({ "owner": owner, "name": name }))?;
    Ok(nodes(&data["repository"]["issueTypes"])
        .map(|one| (text(&one["id"]), text(&one["name"])))
        .collect())
}

/// Give an issue a type; nothing takes its type away.
pub fn set_type(gh: &Gh, issue: &str, new: &str) -> Result<(), String> {
    let query = "mutation($issue: ID!, $type: ID) { updateIssueIssueType(input: {
        issueId: $issue, issueTypeId: $type }) { issue { id } } }";
    let new = (!new.is_empty()).then_some(new);
    graphql(gh, query, &json!({ "issue": issue, "type": new })).map(drop)
}

/// Add to `project` the issue or pull request at this address, or else a draft of this title.
pub fn add(gh: &Gh, project: &str, what: &str) -> Result<(), String> {
    if !what.starts_with("https://") {
        let query = "mutation($project: ID!, $title: String!) { addProjectV2DraftIssue(input: {
            projectId: $project, title: $title }) { projectItem { id } } }";
        return graphql(gh, query, &json!({ "project": project, "title": what })).map(drop);
    }
    let query = "query($url: URI!) { resource(url: $url) {
        ... on Issue { id } ... on PullRequest { id } } }";
    let data = graphql(gh, query, &json!({ "url": what }))?;
    let content = data["resource"]["id"]
        .as_str()
        .ok_or_else(|| tr("No issue or pull request is at that address").to_owned())?;
    let query = "mutation($project: ID!, $content: ID!) { addProjectV2ItemById(input: {
        projectId: $project, contentId: $content }) { item { id } } }";
    graphql(
        gh,
        query,
        &json!({ "project": project, "content": content }),
    )
    .map(drop)
}

/// Where a row stands by one field: by the order of the choices, by the number, or by the words. None is empty.
fn place<'a>(row: &'a Row, field: &Field) -> Option<(f64, &'a str)> {
    let cell = row.cell(field)?;
    let choice = cell.choice.as_ref().map(|choice| {
        let at = field.choices.iter().position(|(id, _)| id == choice);
        at.map_or(f64::MAX, |at| {
            f64::from(u32::try_from(at).unwrap_or(u32::MAX))
        })
    });
    Some(
        choice
            .or(cell.number)
            .map_or((0.0, cell.text.as_str()), |order| (order, "")),
    )
}

fn compare(a: (f64, &str), b: (f64, &str)) -> std::cmp::Ordering {
    let words = || a.1.to_lowercase().cmp(&b.1.to_lowercase());
    a.0.total_cmp(&b.0).then_with(words)
}

/// The rows as the view orders them. What has nothing in a field comes last, from either end.
pub(super) fn sorted<'a>(view: &View, rows: &'a [Row]) -> Vec<&'a Row> {
    use std::cmp::Ordering;
    let mut out: Vec<&Row> = rows.iter().collect();
    out.sort_by(|a, b| {
        view.sort
            .iter()
            .map(
                |(field, from_last)| match (place(a, field), place(b, field)) {
                    (Some(a), Some(b)) if *from_last => compare(b, a),
                    (Some(a), Some(b)) => compare(a, b),
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    (None, None) => Ordering::Equal,
                },
            )
            .find(|order| order.is_ne())
            .unwrap_or_else(|| a.position.cmp(&b.position))
    });
    out
}

/// Where a group stands, and its rows.
type Group<'a> = (Option<(f64, &'a str)>, Vec<&'a Row>);

/// The rows under the headings of the view, in its order; one group without a heading when it has none.
pub fn grouped<'a>(view: &View, rows: &'a [Row]) -> Vec<(Option<String>, Vec<&'a Row>)> {
    let rows = sorted(view, rows);
    let Some(field) = &view.group else {
        return vec![(None, rows)];
    };
    let mut groups: Vec<Group> = Vec::new();
    for row in rows {
        let at = place(row, field);
        let text = row.cell(field).map(|cell| cell.text.as_str());
        let held = groups
            .iter_mut()
            .find(|(_, rows)| rows[0].cell(field).map(|cell| cell.text.as_str()) == text);
        match held {
            Some((_, rows)) => rows.push(row),
            None => groups.push((at, vec![row])),
        }
    }
    groups.sort_by(|a, b| match (a.0, b.0) {
        (Some(a), Some(b)) => compare(a, b),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    groups
        .into_iter()
        .map(|(_, rows)| {
            let heading = rows[0]
                .cell(field)
                .map_or_else(|| trf("No {}", &[&field.name]), |cell| cell.text.clone());
            (Some(heading), rows)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_is_named_by_its_address_or_by_owner_and_number() {
        let found = parse("https://github.com/orgs/acme/projects/3/views/2?x=1").expect("address");
        let numbers = (found.owner.as_str(), found.number, found.view);
        assert_eq!(numbers, ("acme", 3, Some(2)));
        assert_eq!(found.organization, Some(true));
        let user = parse("https://github.com/users/someone/projects/1/").expect("address");
        assert_eq!(user.organization, Some(false));
        assert_eq!(parse(" acme/7 ").expect("short").organization, None);
        for wrong in [
            "acme",
            "acme/0",
            "a b/1",
            "https://github.com/acme/repo",
            "acme/1/views/2",
        ] {
            assert_eq!(parse(wrong), None, "{wrong}");
        }
    }

    fn field(id: &str, data_type: &str, choices: &[&str]) -> Field {
        Field {
            id: id.to_owned(),
            name: id.to_owned(),
            data_type: data_type.to_owned(),
            choices: choices
                .iter()
                .map(|c| ((*c).to_owned(), (*c).to_owned()))
                .collect(),
            colors: BTreeMap::new(),
        }
    }

    fn row(position: usize, status: Option<&str>, size: Option<f64>) -> Row {
        let mut cells = HashMap::new();
        if let Some(status) = status {
            let value = json!({ "optionId": status, "name": status });
            cells.extend(Cell::of(&value).map(|cell| ("status".to_owned(), cell)));
        }
        if let Some(size) = size {
            let value = json!({ "number": size });
            cells.extend(Cell::of(&value).map(|cell| ("size".to_owned(), cell)));
        }
        Row {
            content: String::new(),
            parent: String::new(),
            id: position.to_string(),
            position,
            kind: "ISSUE".to_owned(),
            title: String::new(),
            number: None,
            url: String::new(),
            cells,
        }
    }

    #[test]
    fn rows_are_grouped_and_sorted_as_the_view_says() {
        let status = field("status", "SINGLE_SELECT", &["Todo", "Done"]);
        let view = View {
            number: 1,
            name: String::new(),
            layout: Layout::Table,
            column: None,
            filter: String::new(),
            fields: Vec::new(),
            group: Some(status),
            sort: vec![(field("size", "NUMBER", &[]), true)],
        };
        let rows = [
            row(0, None, Some(1.0)),
            row(1, Some("Done"), Some(2.0)),
            row(2, Some("Todo"), None),
            row(3, Some("Todo"), Some(2.0)),
            row(4, Some("Todo"), Some(10.0)),
        ];
        let shown: Vec<(Option<String>, Vec<&str>)> = grouped(&view, &rows)
            .into_iter()
            .map(|(heading, rows)| (heading, rows.iter().map(|r| r.id.as_str()).collect()))
            .collect();
        let group = |name: &str, ids: Vec<&'static str>| (Some(name.to_owned()), ids);
        assert_eq!(
            shown,
            [
                group("Todo", vec!["4", "3", "2"]),
                group("Done", vec!["1"]),
                group("No status", vec!["0"]),
            ]
        );
    }

    #[test]
    fn a_missing_scope_is_said_with_the_command() {
        let told =
            said("gh: Your token has not been granted the required scopes to execute this query.");
        assert!(told.contains("gh auth refresh -s project"), "{told}");
        assert_eq!(said("boom"), "boom");
    }
}
