// Moving a server out of the settings of an agent follows Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/main/mcp-servers/agent-configs/agent-mcp-import.ts
//   src/main/mcp-servers/agent-configs/agent-mcp-config-removal.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Move to orcxide": a server that Claude Code or Codex has for the user is read whole, values and all, and then
//! taken out of the agent's file, which is copied beside itself first. A file of a repository is never edited, as it
//! is shared, and neither is an entry that says more than orcxide can keep.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use serde_json::Value;
use toml_edit::DocumentMut;

use crate::bot_tools::Values;
use crate::i18n::{tr, trf};
use crate::mcp::McpServer;
use orcxide_core::Roots;

/// A server of an agent that can be moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Movable {
    /// The file that holds it.
    pub file: PathBuf,
    /// The agent whose file it is.
    pub agent: &'static str,
    pub server: McpServer,
    /// The values of its variables or headers.
    pub values: Values,
    /// The keys down to the table of servers in the file.
    at: Vec<String>,
    /// The entry as it was read, so that one that was changed since is left alone.
    entry: Value,
}

/// Whether a server from `source` can be moved: one in a file of the user, not of a repository.
pub fn movable_from(source: &str) -> bool {
    matches!(source, "claude" | "claude-project" | "codex")
}

fn unsupported() -> String {
    tr("It has settings that orcxide does not keep. Copy it instead.").to_owned()
}

/// The names and words of `value`, when it is a table of words.
fn words_of(value: Option<&Value>) -> Result<BTreeMap<String, String>, String> {
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let table = value.as_object().ok_or_else(unsupported)?;
    table
        .iter()
        .map(|(name, value)| match value.as_str() {
            // Claude Code puts a variable in such a place; orcxide would hand the words as they are.
            Some(value) if !value.contains("${") => Ok((name.clone(), value.to_owned())),
            _ => Err(unsupported()),
        })
        .collect()
}

fn list_of(value: Option<&Value>) -> Result<Vec<String>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let list = value.as_array().ok_or_else(unsupported)?;
    list.iter()
        .map(|word| {
            let word = word.as_str().filter(|word| !word.contains("${"));
            word.map(str::to_owned).ok_or_else(unsupported)
        })
        .collect()
}

/// The server and the kept values that `entry` of `agent` says.
fn read_entry(agent: &str, name: &str, entry: &Value) -> Result<(McpServer, Values), String> {
    let table = entry.as_object().ok_or_else(unsupported)?;
    let known: &[&str] = if agent == "claude" {
        &["type", "command", "args", "env", "url", "headers"]
    } else {
        &["command", "args", "env", "env_vars", "url", "http_headers"]
    };
    if table.keys().any(|key| !known.contains(&key.as_str())) {
        return Err(unsupported());
    }
    let text = |key: &str| {
        table
            .get(key)
            .map_or(Ok(None), |value| match value.as_str() {
                Some(value) if !value.contains("${") => Ok(Some(value.to_owned())),
                _ => Err(unsupported()),
            })
    };
    // The older kind of server at an address is not one that orcxide speaks to.
    if text("type")?.is_some_and(|kind| !["stdio", "http"].contains(&kind.as_str())) {
        return Err(unsupported());
    }
    let (command, url) = (text("command")?, text("url")?);
    let headers = if agent == "claude" {
        "headers"
    } else {
        "http_headers"
    };
    let values = words_of(table.get(if url.is_some() { headers } else { "env" }))?;
    let mut env_vars = list_of(table.get("env_vars"))?;
    if command.is_some() {
        env_vars.extend(values.keys().cloned());
        env_vars.sort();
        env_vars.dedup();
    }
    let server = McpServer {
        name: name.to_owned(),
        command,
        args: list_of(table.get("args"))?,
        url,
        env_vars,
        ..McpServer::default()
    };
    server.check()?;
    Ok((server, values))
}

fn read_text(file: &Path) -> Result<String, String> {
    fs::read_to_string(file).map_err(|error| format!("{}: {error}", file.display()))
}

/// The whole of `file` as JSON, whatever it is written in.
fn parsed(file: &Path, text: &str) -> Result<Value, String> {
    let failed = |line: usize| format!("{}: line {line}", file.display());
    if file
        .extension()
        .is_some_and(|extension| extension == "toml")
    {
        toml::from_str(text).map_err(|_| failed(1))
    } else {
        serde_json::from_str(text).map_err(|error| failed(error.line()))
    }
}

fn entry_at<'a>(whole: &'a Value, at: &[String], name: &str) -> Option<&'a Value> {
    let servers = at.iter().try_fold(whole, |value, key| value.get(key))?;
    servers.get(name)
}

/// The server `name` that stands in the files of `source`, for the workspace at `directory`.
pub fn movable(
    roots: &Roots,
    claude_file: &Path,
    directory: &Path,
    source: &str,
    name: &str,
) -> Result<Movable, String> {
    let project = directory.to_string_lossy().into_owned();
    let (agent, file, at) = match source {
        "claude" => (
            "claude",
            claude_file.to_owned(),
            vec!["mcpServers".to_owned()],
        ),
        "claude-project" => (
            "claude",
            claude_file.to_owned(),
            vec!["projects".to_owned(), project, "mcpServers".to_owned()],
        ),
        "codex" => (
            "codex",
            roots.codex.join("config.toml"),
            vec!["mcp_servers".to_owned()],
        ),
        _ => return Err(unsupported()),
    };
    let whole = parsed(&file, &read_text(&file)?)?;
    let entry = entry_at(&whole, &at, name).ok_or_else(|| trf("there is no tool {}", &[name]))?;
    let (mut server, values) = read_entry(agent, name, entry)?;
    if source == "claude-project" {
        server.directories = vec![directory.to_owned()];
    }
    Ok(Movable {
        file,
        agent,
        server,
        values,
        entry: entry.clone(),
        at,
    })
}

/// The file without the entry, with all else as it was.
fn without(moved: &Movable, text: &str) -> Result<String, String> {
    let name = &moved.server.name;
    let failed = || {
        trf(
            "{} could not be edited",
            &[&moved.file.display().to_string()],
        )
    };
    if moved.agent == "codex" {
        let mut document: DocumentMut = text.parse().map_err(|_| failed())?;
        let servers = document
            .get_mut("mcp_servers")
            .and_then(toml_edit::Item::as_table_like_mut)
            .ok_or_else(failed)?;
        servers.remove(name).ok_or_else(failed)?;
        return Ok(document.to_string());
    }
    let mut whole: Value = serde_json::from_str(text).map_err(|_| failed())?;
    let servers = moved
        .at
        .iter()
        .try_fold(&mut whole, |value, key| value.get_mut(key))
        .and_then(Value::as_object_mut)
        .ok_or_else(failed)?;
    servers.shift_remove(name).ok_or_else(failed)?;
    let mut written = serde_json::to_string_pretty(&whole).map_err(|_| failed())?;
    if text.ends_with('\n') {
        written.push('\n');
    }
    Ok(written)
}

fn beside(file: &Path, ending: &str) -> PathBuf {
    let mut name: OsString = file.as_os_str().to_owned();
    name.push(ending);
    name.into()
}

fn write_private(file: &Path, text: &str, mode: u32) -> std::io::Result<()> {
    let mut open = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode)
        .open(file)?;
    open.set_permissions(fs::Permissions::from_mode(mode))?;
    open.write_all(text.as_bytes())
}

/// Take the moved server out of the agent's file, after copying the file to `<name>.bak` beside it. A file whose
/// entry changed since it was read is left as it is.
pub fn remove_entry(moved: &Movable) -> Result<(), String> {
    // A link is followed, so that it stays one.
    let file = fs::canonicalize(&moved.file)
        .map_err(|error| format!("{}: {error}", moved.file.display()))?;
    let failed = |error: std::io::Error| format!("{}: {error}", file.display());
    let text = read_text(&file)?;
    let whole = parsed(&moved.file, &text)?;
    let same =
        entry_at(&whole, &moved.at, &moved.server.name).is_some_and(|entry| *entry == moved.entry);
    if !same {
        return Err(trf(
            "{} could not be edited",
            &[&moved.file.display().to_string()],
        ));
    }
    let written = without(moved, &text)?;
    let mode = fs::metadata(&file).map_err(failed)?.permissions().mode() & 0o777;
    write_private(&beside(&file, ".bak"), &text, mode).map_err(failed)?;
    let new = beside(&file, ".orcxide-new");
    write_private(&new, &written, mode).map_err(failed)?;
    // The agent may have written it meanwhile; what it wrote is not undone.
    if read_text(&file)? != text {
        let _ = fs::remove_file(&new);
        return Err(trf(
            "{} could not be edited",
            &[&moved.file.display().to_string()],
        ));
    }
    fs::rename(&new, &file).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_read_whole_and_taken_out_with_the_rest_left_and_copied() {
        let root = std::env::temp_dir().join(format!("orcxide-mcpmove-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join(".codex")).expect("directory");
        let mut roots = Roots::under(&root);
        roots.codex = root.join(".codex");
        let claude = root.join(".claude.json");
        let project = root.join("repo");
        let text = format!(
            r#"{{"z": 1, "mcpServers": {{"a": {{"type": "http", "url": "https://h/mcp", "headers": {{"X-Key": "v"}}}},
            "odd": {{"command": "run", "timeout": 5}}, "var": {{"command": "run", "env": {{"K": "${{K}}"}}}}}},
            "projects": {{"{}": {{"mcpServers": {{"p": {{"command": "run", "env": {{"K": "v"}}}}}}}}}}}}"#,
            project.display()
        );
        fs::write(&claude, &text).expect("write");
        let codex = "# mine\nmodel = \"m\"\n\n[mcp_servers.c]\ncommand = \"run\"\nargs = [\"x\"]\n";
        fs::write(roots.codex.join("config.toml"), codex).expect("write");
        let read = |source, name| movable(&roots, &claude, &project, source, name);
        assert!(read("claude", "odd").is_err(), "a setting that is not kept");
        assert!(read("claude", "var").is_err(), "a variable in a value");
        assert!(read("project", "a").is_err(), "a shared file");

        let a = read("claude", "a").expect("movable");
        assert_eq!(a.values["X-Key"], "v");
        remove_entry(&a).expect("removed");
        let left: Value = parsed(&claude, &read_text(&claude).expect("read")).expect("valid");
        assert!(left["mcpServers"]["a"].is_null() && left["mcpServers"]["odd"].is_object());
        assert_eq!(left["z"], 1);
        assert_eq!(
            read_text(&root.join(".claude.json.bak")).expect("copy"),
            text
        );
        assert!(remove_entry(&a).is_err(), "gone already");

        let p = read("claude-project", "p").expect("movable");
        assert_eq!(p.server.directories, std::slice::from_ref(&project));
        assert_eq!(p.server.env_vars, ["K"]);
        remove_entry(&p).expect("removed");

        let c = read("codex", "c").expect("movable");
        // Changed since it was read.
        let changed = codex.replace("\"x\"", "\"y\"");
        fs::write(roots.codex.join("config.toml"), &changed).expect("write");
        assert!(remove_entry(&c).is_err());
        assert_eq!(
            read_text(&roots.codex.join("config.toml")).expect("read"),
            changed
        );
        fs::write(roots.codex.join("config.toml"), codex).expect("write");
        remove_entry(&c).expect("removed");
        let left = read_text(&roots.codex.join("config.toml")).expect("read");
        assert!(
            left.contains("# mine") && left.contains("model = \"m\""),
            "{left}"
        );
        assert!(!left.contains("mcp_servers.c"), "{left}");
        let _ = fs::remove_dir_all(&root);
    }
}
