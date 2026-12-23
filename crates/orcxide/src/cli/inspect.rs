//! Commands that only read: changed files, past chats, accounts and what is found on this machine.

use std::io::Write;
use std::path::Path;

use orcxide_core::{LineKind, Roots, Scope, changed_files, conversation, file_diff};
use orcxide_core::{session_cache, session_file_of, sessions};
use orcxide_protocol::{connect, runtime_directory};
use serde_json::json;

use super::accounts;
use super::usage;
use crate::config::Config;
use crate::requests;

/// How many past sessions are listed.
const SESSIONS: usize = 50;

pub fn file(
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let changed = || changed_files(here, Scope::Uncommitted).map_err(|error| error.to_string());
    match words[..] {
        ["open", path] => {
            let file = here
                .join(path)
                .canonicalize()
                .map_err(|error| format!("{path}: {error}"))?;
            if !file.is_file() {
                return Err(format!("{path}: not a file"));
            }
            let socket = requests::socket().ok_or("no runtime directory")?;
            requests::ask(&socket, &file)
        }
        ["changes"] => {
            let files = changed()?;
            if as_json {
                let list: Vec<_> = files
                    .iter()
                    .map(|f| json!({"path": f.path, "status": f.status, "lines": f.lines}))
                    .collect();
                return writeln!(out, "{}", json!(list)).map_err(|error| error.to_string());
            }
            files
                .iter()
                .try_for_each(|f| writeln!(out, "{}\t{}", f.status, f.path))
                .map_err(|error| error.to_string())
        }
        ["diff", path] => {
            let file = changed()?
                .into_iter()
                .find(|f| f.path == path)
                .ok_or("this file has not changed (the path is from the top of the workspace)")?;
            let lines =
                file_diff(here, Scope::Uncommitted, &file).map_err(|error| error.to_string())?;
            lines
                .iter()
                .try_for_each(|line| {
                    let mark = match line.kind {
                        LineKind::Part => "@",
                        LineKind::Same => " ",
                        LineKind::Added => "+",
                        LineKind::Removed => "-",
                    };
                    writeln!(out, "{mark}{}", line.text)
                })
                .map_err(|error| error.to_string())
        }
        _ => Err(usage()),
    }
}

pub fn chat(words: &[String], as_json: bool, out: &mut impl Write) -> Result<(), String> {
    let roots = Roots::of_user().ok_or("there is no home directory")?;
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    match words[..] {
        ["list"] => {
            let found = sessions(&roots, SESSIONS, session_cache().as_deref());
            if as_json {
                let list: Vec<_> = found
                    .iter()
                    .map(|s| {
                        json!({"agent": s.agent, "id": s.id, "directory": s.directory, "title": s.title, "modified": s.modified})
                    })
                    .collect();
                return writeln!(out, "{}", json!(list)).map_err(|error| error.to_string());
            }
            found
                .iter()
                .try_for_each(|s| writeln!(out, "{}\t{}\t{}", s.agent, s.id, s.title))
                .map_err(|error| error.to_string())
        }
        ["read", agent, id] => {
            let file = session_file_of(&roots, agent, id).ok_or("there is no such session")?;
            conversation(agent, &file)
                .iter()
                .try_for_each(|m| {
                    let who = match (m.tool, m.from_user) {
                        (true, _) => "tool",
                        (false, true) => "you",
                        (false, false) => "agent",
                    };
                    writeln!(out, "{who}: {}", m.text)
                })
                .map_err(|error| error.to_string())
        }
        _ => Err(usage()),
    }
}

pub fn account(
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let file = || Config::user_file().ok_or_else(|| "no home directory".to_owned());
    match words[..] {
        ["add", agent, name, directory] => {
            return accounts::add(&file()?, agent, name, &here.join(directory));
        }
        ["remove", agent, name] => return accounts::remove(&file()?, agent, name),
        ["list"] => {}
        _ => return Err(usage()),
    }
    let accounts = Config::load()?.agents.accounts;
    if as_json {
        let list: Vec<_> = accounts
            .iter()
            .map(|a| json!({"agent": a.agent, "name": a.name, "directory": a.directory}))
            .collect();
        return writeln!(out, "{}", json!(list)).map_err(|error| error.to_string());
    }
    accounts
        .iter()
        .try_for_each(|a| writeln!(out, "{}\t{}\t{}", a.agent, a.name, a.directory.display()))
        .map_err(|error| error.to_string())
}

pub fn diagnostics(words: &[String], as_json: bool, out: &mut impl Write) -> Result<(), String> {
    if !words.is_empty() {
        return Err(usage());
    }
    let runtime = runtime_directory();
    let daemon = match runtime.as_ref().map(connect) {
        Some(Ok(_)) => "running".to_owned(),
        Some(Err(error)) => error.to_string(),
        None => "no runtime directory".to_owned(),
    };
    let config = Config::load().map_or_else(|error| error, |_| "ok".to_owned());
    let search = std::env::var_os("PATH").unwrap_or_default();
    let missing: Vec<&str> = ["git", "claude", "codex"]
        .into_iter()
        .filter(|program| orcxide_core::find_command(program, &search).is_none())
        .collect();
    let found = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "runtime_directory": runtime.as_ref().map(orcxide_protocol::RuntimeDirectory::path),
        "daemon": daemon,
        "config": config,
        "not_found": missing,
    });
    if as_json {
        return writeln!(out, "{found}").map_err(|error| error.to_string());
    }
    found
        .as_object()
        .into_iter()
        .flatten()
        .try_for_each(|(name, value)| writeln!(out, "{name}: {value}"))
        .map_err(|error| error.to_string())
}
