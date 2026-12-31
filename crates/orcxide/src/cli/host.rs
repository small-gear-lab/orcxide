//! `status`, `open`, `account select`, `agent models`, `agent hooks`, `file open-changed` and `diagnostics memory`.
//!
//! The commands, their flags and what they say follow Orca (<https://github.com/stablyai/orca>) at commit
//! f1b33602821c: `src/cli/specs/core.ts`, `src/cli/specs/account.ts`, `src/cli/specs/agent-launch.ts`,
//! `src/cli/specs/agent-hooks.ts`, `src/cli/specs/file.ts` and `src/cli/specs/diagnostics.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use orcxide_core::{Scope, changed_files, models, running};
use orcxide_protocol::{connect, runtime_directory};
use serde_json::{Value, json};
use toml_edit::{DocumentMut, Item, Table, value};

use super::orca::window_target::{self, Target};
use super::orca::worktree_path;
use super::orca::{Call, Failure, Reply, SPEC, Spec, confirmed};
use super::repositories;
use crate::agent_hooks::{self, Places};
use crate::cli::accounts;
use crate::config::{Account, Config};
use crate::requests::{self, Asked};

/// How long `open` waits for the window.
const OPENING: Duration = Duration::from_secs(30);

pub const SPECS: &[Spec] = &[
    Spec {
        path: "status",
        summary: "Show app/runtime readiness",
        usage: "status [--json]",
        run: status,
        ..SPEC
    },
    Spec {
        path: "open",
        summary: "Launch orcxide, or open a project, workspace, or bot in a new window",
        usage: "open [--new-window [<project|workspace> | --bot <bot>]] [--host <host>] [--json]",
        flags: "new-window target project worktree bot host",
        switches: "new-window",
        positional: &["target"],
        notes: &[
            "Without --new-window, starts orcxide without taking the foreground and does nothing when a window is already open. Agents should run it only when the user asks or `orcxide status` says it is not running.",
            "With --new-window <project|workspace> or --new-window --bot <bot>, opens that project, workspace, or bot in its own window (starting orcxide first if needed). Pass --project, --worktree, or --bot to disambiguate.",
        ],
        examples: &[
            "orcxide open",
            "orcxide open --new-window acme-api",
            "orcxide open --new-window branch:fix-login",
            "orcxide open --new-window --bot layout-owner",
        ],
        run: open,
        ..SPEC
    },
    Spec {
        path: "account select",
        summary: "Select the account new agent launches use on this host",
        usage: "account select <name|email|system> --agent claude|codex [--force] [--json]",
        flags: "agent account force",
        switches: "force",
        positional: &["account"],
        notes: &[
            "The account is its name or its e-mail address from `orcxide account list`, or `system` for the agent's own sign-in.",
            "The selection applies to agents launched after it.",
            "Another account that was selected is replaced only with --force.",
        ],
        run: select,
        ..SPEC
    },
    Spec {
        path: "agent models",
        summary: "List the models an agent can be started with",
        usage: "agent models [--agent <agent>] [--worktree <selector>] [--json]",
        flags: "agent worktree",
        run: listed_models,
        ..SPEC
    },
    Spec {
        path: "agent hooks status",
        summary: "Show whether the agent status hooks are enabled",
        usage: "agent hooks status [--json]",
        run: hooks_status,
        ..SPEC
    },
    Spec {
        path: "agent hooks on",
        summary: "Enable the agent status hooks",
        usage: "agent hooks on [--json]",
        notes: &["Writes the hooks of orcxide into the settings of the agents that are installed."],
        run: hooks_on,
        ..SPEC
    },
    Spec {
        path: "agent hooks off",
        summary: "Disable the agent status hooks and remove their entries",
        usage: "agent hooks off [--force] [--json]",
        flags: "force",
        switches: "force",
        run: hooks_off,
        ..SPEC
    },
    Spec {
        path: "file open-changed",
        summary: "Open all git-changed files as tabs without changing your view; --focus brings you to them",
        usage: "file open-changed [--mode edit|diff|both] [--worktree <selector>] [--focus] [--json]",
        flags: "mode worktree focus",
        switches: "focus",
        notes: &[
            "The files open as tabs in that worktree without changing what you are looking at, even in the worktree on screen. --focus brings you to them; agents should pass --focus only when the user asked to see the files.",
            "Changed files come from git status of the selected worktree, or of the one here. --mode is diff without one.",
            "A deleted file is not opened to edit, and one with a conflict has no diff to open.",
        ],
        run: open_changed,
        ..SPEC
    },
    Spec {
        path: "diagnostics memory",
        summary: "Collect a memory snapshot for orcxide and managed terminals",
        usage: "diagnostics memory [--json]",
        run: memory,
        ..SPEC
    },
];

fn window_open(socket: &Path) -> bool {
    UnixStream::connect(socket).is_ok()
}

fn status(_: &Call) -> Result<Reply, Failure> {
    let socket =
        requests::socket().ok_or_else(|| Failure::runtime("there is no runtime directory"))?;
    let daemon = runtime_directory().is_some_and(|directory| connect(&directory).is_ok());
    Ok(readiness(window_open(&socket), daemon))
}

fn readiness(app: bool, daemon: bool) -> Reply {
    let runtime = if daemon { "ready" } else { "not_running" };
    Reply {
        result: json!({"app": {"running": app}, "runtime": {"state": runtime}}),
        text: format!("appRunning: {app}\nruntimeState: {runtime}"),
    }
}

fn open(call: &Call) -> Result<Reply, Failure> {
    // What is named is found before anything is started, so that a mistake opens no window.
    let target = if call.has("new-window") {
        let repositories = crate::cli::repositories().map_err(Failure::runtime)?;
        Some(window_target::of(call, &repositories)?)
    } else if ["target", "project", "worktree", "bot", "host"]
        .iter()
        .any(|flag| call.has(flag))
    {
        return Err(Failure::argument(
            "Pass --new-window to open a project, workspace, or bot in a new window. Usage: orcxide open --new-window [<project|workspace> | --bot <bot>]",
        ));
    } else {
        None
    };
    let socket =
        requests::socket().ok_or_else(|| Failure::runtime("there is no runtime directory"))?;
    let program = std::env::current_exe().map_err(Failure::runtime)?;
    let opened = open_with(&socket, &program, OPENING)?;
    target.map_or_else(|| Ok(opened), |target| claim(&socket, target))
}

/// Ask the window to give what is named a window of its own.
fn claim(socket: &Path, target: Target) -> Result<Reply, Failure> {
    let (kind, label) = (target.kind(), target.label);
    requests::tell(socket, &Asked::NewWindow(target.claim)).map_err(Failure::runtime)?;
    Ok(Reply {
        result: json!({"ok": true, "kind": kind, "label": label}),
        text: format!("Asked orcxide to open {kind} \"{label}\" in a new window."),
    })
}

/// Start `program`, which is to listen on `socket`, unless something does already.
fn open_with(socket: &Path, program: &Path, limit: Duration) -> Result<Reply, Failure> {
    let reply = |opened: bool, text: &str| Reply {
        result: json!({"opened": opened, "app": {"running": true}}),
        text: text.to_owned(),
    };
    if window_open(socket) {
        return Ok(reply(false, "orcxide is already open."));
    }
    // It stays when the terminal it was started from goes.
    let mut child = Command::new(program)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(Failure::runtime)?;
    let deadline = Instant::now() + limit;
    loop {
        if window_open(socket) {
            return Ok(reply(true, "Opened orcxide."));
        }
        if let Some(status) = child.try_wait().map_err(Failure::runtime)? {
            return Err(Failure::runtime(format!("orcxide ended: {status}")));
        }
        if Instant::now() > deadline {
            return Err(Failure::new("timeout", "no window opened in time"));
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn config_file() -> Result<PathBuf, Failure> {
    Config::user_file().ok_or_else(|| Failure::runtime("there is no home directory"))
}

/// Change the configuration file; the rest of it, comments too, stays.
fn configure(file: &Path, change: impl FnOnce(&mut Table)) -> Result<(), Failure> {
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(Failure::runtime(error)),
    };
    let mut document: DocumentMut = text.parse().map_err(Failure::runtime)?;
    let agents = document
        .entry("agents")
        .or_insert_with(|| {
            let mut table = Table::new();
            table.set_implicit(true);
            Item::Table(table)
        })
        .as_table_mut()
        .ok_or_else(|| Failure::runtime("agents is not a table"))?;
    change(agents);
    if let Some(directory) = file.parent() {
        fs::create_dir_all(directory).map_err(Failure::runtime)?;
    }
    fs::write(file, document.to_string()).map_err(Failure::runtime)
}

fn read_config(file: &Path) -> Result<Config, Failure> {
    match fs::read_to_string(file) {
        Ok(text) => Config::parse(&text).map_err(Failure::runtime),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(error) => Err(Failure::runtime(error)),
    }
}

fn select(call: &Call) -> Result<Reply, Failure> {
    select_in(call, &config_file()?)
}

fn select_in(call: &Call, file: &Path) -> Result<Reply, Failure> {
    let agent = call.required("agent")?;
    let wanted = call.required("account")?;
    if Account::variable(agent).is_none() {
        return Err(Failure::argument(format!(
            "{agent} has no accounts: claude or codex"
        )));
    }
    let agents = read_config(file)?.agents;
    let wanted = if wanted == "system" {
        wanted
    } else {
        accounts::resolve(&agents, agent, wanted, |account| {
            accounts::signed_in_as(agent, &account.directory)
        })?
    };
    let now = agents.selected.get(agent).map_or("system", String::as_str);
    if now != wanted && now != "system" {
        confirmed(
            call,
            &format!("that {now} is the selected account of {agent}"),
        )?;
    }
    configure(file, |agents| {
        let selected = agents
            .entry("selected")
            .or_insert_with(|| Item::Table(Table::new()));
        if let Some(selected) = selected.as_table_like_mut() {
            if wanted == "system" {
                selected.remove(agent);
            } else {
                selected.insert(agent, value(wanted));
            }
        }
    })?;
    Ok(Reply {
        result: json!({"agent": agent, "selected": wanted, "previous": now}),
        text: format!("{agent} uses {wanted} from now on; it used {now}."),
    })
}

fn listed_models(call: &Call) -> Result<Reply, Failure> {
    // A workspace runs its agents on this computer, so it has the catalog of this computer.
    if let Some(selector) = call.optional("worktree") {
        crate::cli::orca::worktree_path(call.here, selector)?;
    }
    let agents = call
        .optional("agent")
        .map_or_else(|| vec!["claude", "codex"], |a| vec![a]);
    let found: Vec<(&str, _)> = agents.iter().map(|&agent| (agent, models(agent))).collect();
    if found.iter().all(|(_, models)| models.is_empty()) {
        return Err(Failure::argument(
            "The models of this agent are not known beforehand.",
        ));
    }
    let text: Vec<String> = found
        .iter()
        .flat_map(|(agent, models)| {
            models
                .iter()
                .map(move |m| format!("{agent}\t{}\t{}", m.id, m.name))
        })
        .collect();
    let result: Vec<Value> = found
        .iter()
        .map(|(agent, models)| {
            let models: Vec<Value> = models
                .iter()
                .map(|m| json!({"id": m.id, "name": m.name}))
                .collect();
            json!({"agent": agent, "models": models})
        })
        .collect();
    Ok(Reply {
        result: json!({"agents": result}),
        text: text.join("\n"),
    })
}

fn hooks_status(_: &Call) -> Result<Reply, Failure> {
    let on = read_config(&config_file()?)?.agents.status_hooks;
    Ok(hooks_said(on, &[]))
}

fn hooks_said(on: bool, failed: &[String]) -> Reply {
    let mut text = format!("Agent status hooks are {}.", if on { "on" } else { "off" });
    for failure in failed {
        text.push_str("\nfailed: ");
        text.push_str(failure);
    }
    Reply {
        result: json!({"enabled": on, "failed": failed}),
        text,
    }
}

fn places() -> Result<Places, Failure> {
    Places::of_user().ok_or_else(|| Failure::runtime("there is no home directory"))
}

fn search() -> std::ffi::OsString {
    std::env::var_os("PATH").unwrap_or_default()
}

fn hooks_on(call: &Call) -> Result<Reply, Failure> {
    switch_hooks(call, true, &places()?, &search(), &config_file()?)
}

fn hooks_off(call: &Call) -> Result<Reply, Failure> {
    switch_hooks(call, false, &places()?, &search(), &config_file()?)
}

fn switch_hooks(
    call: &Call,
    on: bool,
    places: &Places,
    search: &OsStr,
    file: &Path,
) -> Result<Reply, Failure> {
    if !on {
        confirmed(
            call,
            "the hook entries of orcxide in the settings of the agents, and with them the live status of agents",
        )?;
    }
    configure(file, |agents| {
        agents.insert("status_hooks", value(on));
    })?;
    let managed = Path::new(crate::config::MANAGED);
    let disabled =
        Config::load_from(Some(file), managed).map_or_default(|config| config.agents.disabled);
    let failed = agent_hooks::install(places, search, on, &disabled);
    Ok(hooks_said(on, &failed))
}

fn open_changed(call: &Call) -> Result<Reply, Failure> {
    let socket =
        requests::socket().ok_or_else(|| Failure::runtime("there is no runtime directory"))?;
    open_changed_in(call, &socket)
}

fn open_changed_in(call: &Call, socket: &Path) -> Result<Reply, Failure> {
    let mode = call.optional("mode").unwrap_or("diff");
    if !matches!(mode, "edit" | "diff" | "both") {
        return Err(Failure::argument(
            "Invalid --mode. Use edit, diff, or both.",
        ));
    }
    let top = match call.optional("worktree") {
        Some(selector) => worktree_path(call.here, selector)?,
        None => top_of(call.here)?,
    };
    let focus = call.has("focus");
    let changed = changed_files(&top, Scope::Uncommitted).map_err(Failure::runtime)?;
    let unmerged = unmerged_of(&top)?;
    let mut opened = Vec::new();
    for file in changed {
        let path = top.join(&file.path);
        let edit = mode != "diff" && path.is_file();
        let diff = mode != "edit" && !unmerged.contains(&file.path);
        if edit {
            let asked = Asked::Open {
                workspace: Some(top.clone()),
                path,
                line: None,
                column: None,
                focus,
            };
            requests::tell(socket, &asked).map_err(Failure::runtime)?;
        }
        if diff {
            let asked = Asked::Diff {
                workspace: top.clone(),
                path: file.path.clone(),
                focus,
            };
            requests::tell(socket, &asked).map_err(Failure::runtime)?;
        }
        if edit || diff {
            opened.push(file.path);
        }
    }
    let text = format!("Opened {} changed files.", opened.len());
    Ok(Reply {
        result: json!({"mode": mode, "opened": opened}),
        text,
    })
}

/// The files of the worktree at `top` whose conflict is not resolved.
fn unmerged_of(top: &Path) -> Result<Vec<String>, Failure> {
    let found = Command::new("git")
        .current_dir(top)
        .args(["diff", "--name-only", "-z", "--diff-filter=U"])
        .output()
        .map_err(Failure::runtime)?;
    let names = String::from_utf8_lossy(&found.stdout);
    let names = names.split('\0').filter(|name| !name.is_empty());
    Ok(names.map(str::to_owned).collect())
}

/// The top of the worktree that `directory` is in.
fn top_of(directory: &Path) -> Result<PathBuf, Failure> {
    let found = Command::new("git")
        .current_dir(directory)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .map_err(Failure::runtime)?;
    if !found.status.success() {
        return Err(Failure::argument("This is no git worktree."));
    }
    Ok(PathBuf::from(
        String::from_utf8_lossy(&found.stdout).trim_end(),
    ))
}

/// The resident memory of each process of this program, by its number.
fn own_processes(proc: &Path, name: &str) -> Vec<(u32, u64)> {
    let entries = fs::read_dir(proc).into_iter().flatten();
    let mut found: Vec<(u32, u64)> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let process = entry.file_name().to_str()?.parse().ok()?;
            let status = fs::read_to_string(entry.path().join("status")).ok()?;
            let value = |key: &str| status.lines().find_map(|line| line.strip_prefix(key));
            if value("Name:")?.trim() != name {
                return None;
            }
            let kilobytes: u64 = value("VmRSS:")?.split_whitespace().next()?.parse().ok()?;
            Some((process, kilobytes * 1024))
        })
        .collect();
    found.sort_unstable();
    found
}

fn memory(_: &Call) -> Result<Reply, Failure> {
    let worktrees: Vec<PathBuf> = repositories()
        .map_err(Failure::runtime)?
        .list()
        .into_iter()
        .flat_map(|p| p.worktrees.into_iter().map(|w| w.path))
        .collect();
    let mut used: Vec<(PathBuf, usize, u64)> = running(&worktrees)
        .into_iter()
        .map(|(path, r)| (path, r.processes, r.memory))
        .collect();
    used.sort();
    Ok(measured(
        &own_processes(Path::new("/proc"), "orcxide"),
        &used,
    ))
}

fn measured(own: &[(u32, u64)], worktrees: &[(PathBuf, usize, u64)]) -> Reply {
    let megabytes = |bytes: u64| format!("{} MB", bytes / (1024 * 1024));
    let lines: Vec<String> = own
        .iter()
        .map(|(process, bytes)| format!("orcxide {process}\t{}", megabytes(*bytes)))
        .chain(worktrees.iter().map(|(path, processes, bytes)| {
            format!(
                "{}\t{}\t{processes} processes",
                path.display(),
                megabytes(*bytes)
            )
        }))
        .collect();
    Reply {
        result: json!({
            "app": own.iter().map(|(pid, bytes)| json!({"pid": pid, "memory": bytes})).collect::<Vec<_>>(),
            "worktrees": worktrees
                .iter()
                .map(|(path, processes, bytes)| json!({"worktree": path, "processes": processes, "memory": bytes}))
                .collect::<Vec<_>>(),
        }),
        text: lines.join("\n"),
    }
}

#[cfg(test)]
mod tests;
