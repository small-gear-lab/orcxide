// What a new bot's first turn found follows Orca (https://github.com/stablyai/orca), commit e00f8a7b6:
//   src/shared/bots/look-around/bot-first-look.ts
//   src/shared/bots/look-around/bot-first-look-words.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! One row for each area a new bot read in its first turn, built from its calls of tools and their output, never
//! from its words.

use orcxide_core::{Message, ToolCall};
use serde_json::Value;

use crate::i18n::{tr, trf};

/// Shown by name; more are counted.
const NAMES_SHOWN: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Area {
    Projects,
    Github,
    Linear,
    Workspaces,
    Tools,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum State {
    Running,
    Done,
    /// The turn ended while the read was still running.
    Stopped,
}

/// What the output of a read counted: none where it cannot be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Found {
    count: Option<usize>,
    /// The list stopped at its limit.
    more: bool,
    names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Row {
    pub area: Area,
    pub state: State,
    pub found: Found,
}

/// Which area a command reads; each part of a chain is looked at, without its settings of variables.
fn area_of_command(command: &str) -> Option<Area> {
    for segment in command.split(['&', '|', ';']) {
        let mut words = segment.split_whitespace().skip_while(|word| {
            word.split_once('=')
                .is_some_and(|(name, _)| name.chars().all(|c| c.is_alphanumeric() || c == '_'))
        });
        let first = words.next().unwrap_or_default();
        let (second, third) = (words.next(), words.next());
        let program = first.rsplit('/').next().unwrap_or(first);
        let own = program.contains("orcxide") || program.contains("orca");
        match (program, second, third) {
            ("gh", ..) => return Some(Area::Github),
            ("claude" | "codex", Some("mcp"), _) => return Some(Area::Tools),
            (_, Some("repo"), Some("list")) if own => return Some(Area::Projects),
            (_, Some("linear"), _) if own => return Some(Area::Linear),
            (_, Some("worktree"), Some("ps")) if own => return Some(Area::Workspaces),
            _ => {}
        }
    }
    None
}

fn area_of(call: &ToolCall) -> Option<Area> {
    call.command.as_deref().and_then(area_of_command)
}

/// The list under `key`, in the answer itself or in the `result` of its envelope.
fn listed<'a>(value: &'a Value, key: &str) -> Option<(&'a Vec<Value>, &'a Value)> {
    let within = [value.get("result"), Some(value)];
    within
        .into_iter()
        .flatten()
        .find_map(|value| Some((value.get(key)?.as_array()?, value)))
}

fn named(list: &[Value]) -> Vec<String> {
    list.iter()
        .filter_map(|one| one.get("name").or_else(|| one.get("displayName")))
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn lines(output: &str) -> impl Iterator<Item = &str> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
}

/// `repo list` prints `id  name  path`.
fn repo_names(output: &str) -> Option<Vec<String>> {
    if output.starts_with("No repos found.") {
        return Some(Vec::new());
    }
    lines(output)
        .map(|line| {
            let mut parts = line.split("  ").filter(|part| !part.is_empty());
            parts.nth(1).map(|name| name.trim().to_owned())
        })
        .collect()
}

/// `linear list-issues` prints an issue a line, then `truncated: showing N` at its limit.
fn issues(output: &str) -> Found {
    if output.starts_with("No Linear issues found.") {
        return Found {
            count: Some(0),
            ..Found::default()
        };
    }
    let (cut, issues): (Vec<&str>, Vec<&str>) =
        lines(output).partition(|line| line.starts_with("truncated: showing "));
    Found {
        count: Some(issues.len()),
        more: !cut.is_empty(),
        ..Found::default()
    }
}

/// `worktree ps` prints a block for each workspace, with a line for each terminal that names its agent.
fn workspaces_with_agents(output: &str) -> Option<usize> {
    if output.starts_with("No worktrees found.") {
        return Some(0);
    }
    let at_work = |block: &str| {
        block.lines().any(|line| {
            let mut words = line.split_whitespace();
            line.starts_with("  ")
                && words.next().is_some_and(|w| w.starts_with("term_"))
                && words.next().is_some()
        })
    };
    let blocks = output
        .split("\n\n")
        .filter(|block| !block.starts_with("truncated:"));
    let count = blocks.filter(|block| at_work(block)).count();
    output.contains("  ").then_some(count)
}

/// `claude mcp list` prints `name: command - status` for each server.
fn server_names(output: &str) -> Option<Vec<String>> {
    let names: Vec<String> = lines(output)
        .filter_map(|line| {
            let (name, _) = line.split_once(": ")?;
            let fits = |c: char| c.is_alphanumeric() || "_.@-".contains(c);
            (!name.is_empty() && name.chars().all(fits)).then(|| name.to_owned())
        })
        .collect();
    let none = output.to_lowercase().contains("no mcp servers");
    (!names.is_empty() || none).then_some(names)
}

fn counted(names: Option<Vec<String>>) -> Found {
    names.map_or_default(|names| Found {
        count: Some(names.len()),
        names,
        ..Found::default()
    })
}

fn count(count: Option<usize>) -> Found {
    Found {
        count,
        ..Found::default()
    }
}

fn found(area: Area, call: &ToolCall) -> Found {
    // A long output is kept in part and cannot be counted.
    let Some(output) = call
        .output
        .as_deref()
        .filter(|_| call.output_bytes.is_none())
    else {
        return Found::default();
    };
    let output = output.trim();
    let value: Option<Value> = serde_json::from_str(output).ok();
    let value = value.as_ref();
    match area {
        Area::Projects => counted(
            value
                .and_then(|v| listed(v, "repos"))
                .map(|(list, _)| named(list))
                .or_else(|| repo_names(output)),
        ),
        Area::Linear => value.map_or_else(
            || issues(output),
            |value| {
                listed(value, "issues").map_or_default(|(list, holder)| Found {
                    count: Some(list.len()),
                    more: holder.get("truncated") == Some(&Value::Bool(true)),
                    ..Found::default()
                })
            },
        ),
        Area::Github => count(value.map_or_else(
            || {
                let command = call.command.as_deref().unwrap_or_default();
                let lists = ["gh search prs", "gh pr list"];
                let prs = lists.iter().any(|list| command.contains(list));
                prs.then(|| lines(output).count())
            },
            |value| value.as_array().map(Vec::len),
        )),
        Area::Workspaces => count(
            value
                .and_then(|v| listed(v, "worktrees"))
                .map(|(list, _)| {
                    let agent = |terminal: &Value| !terminal["agent"].is_null();
                    list.iter()
                        .filter(|one| {
                            let terminals = one["terminals"].as_array();
                            terminals.is_some_and(|all| all.iter().any(agent))
                        })
                        .count()
                })
                .or_else(|| workspaces_with_agents(output)),
        ),
        Area::Tools => counted(
            value
                .and_then(|v| v.as_array().or_else(|| listed(v, "servers").map(|l| l.0)))
                .map(|list| named(list))
                .or_else(|| server_names(output)),
        ),
    }
}

/// The rows for the messages of a first turn, in the order each area was first read.
pub(super) fn rows(messages: &[Message], ended: bool) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for call in messages.iter().filter_map(|m| m.call.as_deref()) {
        let Some(area) = area_of(call) else {
            continue;
        };
        if call.failed {
            continue;
        }
        let at = rows.iter().position(|row| row.area == area);
        let done = at.is_some_and(|at| rows[at].state == State::Done);
        let row = if call.output.is_none() {
            if done {
                continue;
            }
            let state = if ended {
                State::Stopped
            } else {
                State::Running
            };
            Row {
                area,
                state,
                found: Found::default(),
            }
        } else {
            let found = found(area, call);
            // A later read that counted nothing keeps what an earlier one counted.
            if found.count.is_none() && at.is_some_and(|at| done && rows[at].found.count.is_some())
            {
                continue;
            }
            Row {
                area,
                state: State::Done,
                found,
            }
        };
        match at {
            Some(at) => rows[at] = row,
            None => rows.push(row),
        }
    }
    rows
}

fn names_text(names: &[String]) -> String {
    let shown = names[..names.len().min(NAMES_SHOWN)].join(", ");
    match names.len().checked_sub(NAMES_SHOWN) {
        Some(more) if more > 0 => trf("{} and {} more", &[&shown, &more.to_string()]),
        _ => shown,
    }
}

/// The line of a row, from what was found so far.
pub(super) fn text(row: &Row) -> String {
    let done = row.state == State::Done;
    let count = row.found.count;
    let said = count.map_or_default(|count| count.to_string());
    match row.area {
        Area::Projects => match count {
            _ if !done => tr("Projects: looking at what you have in orcxide…").to_owned(),
            None => tr("Looked at your projects").to_owned(),
            Some(0) => tr("No projects in orcxide yet").to_owned(),
            Some(1) => trf("Found 1 project: {}", &[&names_text(&row.found.names)]),
            Some(_) => trf(
                "Found {} projects: {}",
                &[&said, &names_text(&row.found.names)],
            ),
        },
        Area::Github => match count {
            _ if !done => tr("GitHub: reading your open PRs…").to_owned(),
            None => tr("GitHub: looked at your work").to_owned(),
            Some(1) => tr("GitHub: 1 open PR of yours").to_owned(),
            Some(_) => trf("GitHub: {} open PRs of yours", &[&said]),
        },
        Area::Linear => match count {
            _ if !done => tr("Linear: reading your open issues…").to_owned(),
            None => tr("Linear: looked at your issues").to_owned(),
            Some(_) if row.found.more => trf("Linear: {}+ open issues assigned to you", &[&said]),
            Some(1) => tr("Linear: 1 open issue assigned to you").to_owned(),
            Some(_) => trf("Linear: {} open issues assigned to you", &[&said]),
        },
        Area::Workspaces => match count {
            _ if !done => tr("Workspaces: looking at what your agents are doing…").to_owned(),
            None => tr("Looked at your workspaces").to_owned(),
            Some(0) => tr("No workspaces with an agent open").to_owned(),
            Some(1) => tr("Workspaces: 1 with an agent open").to_owned(),
            Some(_) => trf("Workspaces: {} with an agent open", &[&said]),
        },
        Area::Tools => match count {
            _ if !done => tr("Your tools: MCP servers…").to_owned(),
            None => tr("Looked at your MCP servers").to_owned(),
            Some(0) => tr("No MCP servers yet").to_owned(),
            Some(1) => trf("1 MCP server: {}", &[&names_text(&row.found.names)]),
            Some(_) => trf(
                "{} MCP servers: {}",
                &[&said, &names_text(&row.found.names)],
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::{Message, ToolCall};

    use super::{State, rows, text};

    fn ran(command: &str, output: Option<&str>) -> Message {
        Message {
            from_user: false,
            text: String::new(),
            tool: true,
            call: Some(Box::new(ToolCall {
                command: Some(command.to_owned()),
                output: output.map(str::to_owned),
                ..ToolCall::default()
            })),
            pictures: Vec::new(),
            at: None,
            aside: None,
            record: None,
        }
    }

    #[test]
    fn what_was_read_is_counted_from_the_output_of_the_calls() {
        let repos = "a  one  /a\nb  two  /b\nc  three  /c\nd  four  /d";
        let messages = [
            ran("cd /tmp && A=1 orcxide repo list", Some(repos)),
            ran("gh pr list --author @me --json number", Some("[{},{}]")),
            ran(
                "orcxide worktree ps",
                Some("p  one  main\n  term_1  claude  working\n\np  two  topic\n  term_2"),
            ),
            ran("claude mcp list", None),
            ran("ls", Some("x")),
        ];
        let said: Vec<String> = rows(&messages, false).iter().map(text).collect();
        assert_eq!(
            said,
            [
                "Found 4 projects: one, two, three and 1 more",
                "GitHub: 2 open PRs of yours",
                "Workspaces: 1 with an agent open",
                "Your tools: MCP servers…",
            ]
        );
        assert_eq!(rows(&messages, true)[3].state, State::Stopped);
    }
}
