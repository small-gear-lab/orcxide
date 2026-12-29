//! `orcxide ports`: what listens for a workspace.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917b: `src/cli/specs/ports.ts`,
//! `src/cli/workspace-ports/ports.ts`, `src/cli/workspace-ports/ports-format.ts` and
//! `src/main/ports/local-workspace-port-attribution.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;
use std::path::PathBuf;

use orcxide_core::{Listener, Seen, scan};
use serde_json::{Value, json};

use super::worktree::{Found, listed, select};
use super::{Call, Failure, Reply, SPEC, Spec, repo};
use crate::cli::repositories;

pub const SPECS: &[Spec] = &[Spec {
    path: "ports",
    summary: "List the listening ports orcxide detected for a workspace",
    usage: "ports [--worktree <selector>] [--all] [--json]",
    flags: "worktree all",
    switches: "all",
    notes: &[
        "Defaults to the orcxide workspace that contains the current directory.",
        "Lists the ports of this computer that orcxide tied to the workspace, by process working directory (match=cwd) or command line (match=command).",
        "--all lists every listener found on this computer, including other workspaces and processes orcxide could not tie to one. A native folder workspace needs --all, because orcxide does not tie ports to folders.",
        "JSON rows have port, connectHost, protocol and kind (workspace or external), and pid and processName when orcxide knows them. Only workspace rows have owner, whose confidence is cwd or command.",
    ],
    examples: &[
        "orcxide ports",
        "orcxide ports --worktree branch:feature/login --json",
        "orcxide ports --all",
        "orcxide ports --json | jq -r '.result.ports[0].port'",
    ],
    run,
    ..SPEC
}];

/// What a port is taken to speak, by its number.
const fn protocol(port: u16) -> &'static str {
    match port {
        80 | 3000 | 3001 | 4200 | 5000 | 5173 | 5174 | 8000 | 8080 | 8888 => "http",
        443 | 8443 => "https",
        _ => "unknown",
    }
}

fn run(call: &Call) -> Result<Reply, Failure> {
    let repositories = repositories().map_err(Failure::runtime)?;
    let all = call.has("all");
    let selector = call.optional("worktree").unwrap_or("active");
    // --all scans the whole computer, but a workspace that is named has to be one there is.
    let target = match select(&repositories, call.here, selector) {
        Ok(found) => Some(found),
        Err(failure) if !all || call.has("worktree") => return Err(failure),
        Err(_) => None,
    };
    let folders: Vec<PathBuf> = repositories
        .list()
        .into_iter()
        .filter(|project| project.repository.folder)
        .map(|project| project.repository.path)
        .collect();
    if !all
        && target
            .as_ref()
            .is_some_and(|f| folders.iter().any(|folder| folder == f.repository()))
    {
        return Err(Failure::argument(format!(
            "orcxide does not tie ports to native folder workspaces yet. Run `orcxide ports --all --worktree {selector}` to list every listener on the host."
        )));
    }
    let workspaces: Vec<Found> = listed(&repositories)
        .into_iter()
        .filter(|f| !folders.iter().any(|folder| folder == f.repository()))
        .collect();
    let paths: Vec<PathBuf> = workspaces.iter().map(|f| f.path().to_owned()).collect();
    let only = target.as_ref().filter(|_| !all).map(Found::path);
    let rows = rows(&scan(&paths), &workspaces, only);
    Ok(Reply {
        text: text(&rows, only.is_none()),
        result: json!({"executionHostId": "local", "ports": rows}),
    })
}

/// A record for each port, in Orca's order; only those of `only` when it is given.
fn rows(seen: &Seen, workspaces: &[Found], only: Option<&std::path::Path>) -> Vec<Value> {
    let record = |listener: &Listener, owner: Option<&Found>| {
        let pid = listener
            .pid
            .map_or_else(|| "unknown".to_owned(), |pid| pid.to_string());
        let mut row = json!({
            "id": format!("{}:{}:{pid}", listener.host, listener.port),
            "connectHost": listener.host,
            "port": listener.port,
            "protocol": protocol(listener.port),
            "kind": if owner.is_some() { "workspace" } else { "external" },
        });
        if let Some(pid) = listener.pid {
            row["pid"] = pid.into();
        }
        if !listener.process.is_empty() {
            row["processName"] = listener.process.clone().into();
        }
        if let Some(owner) = owner {
            let by_command = listener.pid.is_some_and(|p| seen.by_command.contains(&p));
            row["owner"] = json!({
                "worktreeId": owner.id(),
                "repoId": repo::id(owner.repository()),
                "displayName": owner.name(),
                "path": owner.path(),
                "confidence": if by_command { "command" } else { "cwd" },
            });
        }
        row
    };
    let mut found: Vec<Value> = workspaces
        .iter()
        .filter(|w| only.is_none_or(|path| w.path() == path))
        .flat_map(|w| {
            let listeners = seen.running.get(w.path()).map(|r| r.listeners.as_slice());
            listeners
                .unwrap_or_default()
                .iter()
                .map(move |l| record(l, Some(w)))
        })
        .collect();
    if only.is_none() {
        found.extend(seen.external.iter().map(|l| record(l, None)));
    }
    found.sort_by_key(|row| {
        let name = row["processName"].as_str().unwrap_or_default().to_owned();
        (row["port"].as_u64(), name)
    });
    found
}

fn text(rows: &[Value], show_owner: bool) -> String {
    if rows.is_empty() {
        return "No listening ports found.\nhost=local".to_owned();
    }
    let field = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    // Two workspaces can share a display name; only their ids tell the rows apart.
    let ambiguous: BTreeSet<String> = rows
        .iter()
        .filter_map(|row| row["owner"]["displayName"].as_str())
        .filter(|name| {
            rows.iter()
                .filter(|row| row["owner"]["displayName"].as_str() == Some(name))
                .map(|row| field(&row["owner"]["worktreeId"]))
                .collect::<BTreeSet<_>>()
                .len()
                > 1
        })
        .map(str::to_owned)
        .collect();
    let lines: Vec<String> = rows
        .iter()
        .map(|row| {
            let owner = &row["owner"];
            let mut columns = vec![row["port"].to_string()];
            if show_owner {
                let name = field(&owner["displayName"]);
                columns.push(if owner.is_null() {
                    "workspace=(none)".to_owned()
                } else if ambiguous.contains(&name) {
                    format!("workspace={name} ({})", field(&owner["worktreeId"]))
                } else {
                    format!("workspace={name}")
                });
            }
            let pid = row["pid"].as_u64().map(|pid| pid.to_string());
            columns.push(format!("pid={}", pid.as_deref().unwrap_or("?")));
            let process = row["processName"].as_str();
            columns.push(process.unwrap_or("(unknown process)").to_owned());
            columns.push(field(&row["connectHost"]));
            columns.push(field(&row["protocol"]));
            if !owner.is_null() {
                columns.push(format!("match={}", field(&owner["confidence"])));
            }
            columns.join("  ")
        })
        .collect();
    format!("{}\n\nhost=local", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rows_read_as_those_of_orca() {
        let rows = [
            json!({"port": 3000, "pid": 7, "processName": "node", "connectHost": "localhost",
                "protocol": "http",
                "owner": {"worktreeId": "a::/w", "displayName": "main", "confidence": "cwd"}}),
            json!({"port": 5432, "connectHost": "127.0.0.1", "protocol": "unknown"}),
        ];
        assert_eq!(
            text(&rows, true),
            "3000  workspace=main  pid=7  node  localhost  http  match=cwd\n\
             5432  workspace=(none)  pid=?  (unknown process)  127.0.0.1  unknown\n\nhost=local"
        );
        assert_eq!(text(&[], false), "No listening ports found.\nhost=local");
        assert_eq!(protocol(8443), "https");
    }
}
