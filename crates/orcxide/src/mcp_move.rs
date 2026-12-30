// Moving a server out of the settings of an agent follows Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/main/mcp-servers/agent-configs/agent-mcp-import.ts
//   src/main/mcp-servers/agent-configs/agent-mcp-config-removal.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Move to orcxide": the copies that Claude Code and Codex have of a server for the user are taken out of their
//! files, each of which is copied beside itself first. A file of a repository is never edited, as it is shared.

use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use serde_json::Value;
use toml_edit::DocumentMut;

use crate::i18n::{tr, trf};
use crate::mcp_agents::{Dialect, Discovered, Source, read_entry};

/// A copy of a server in the file of an agent, as it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Movable {
    /// The file that holds it.
    pub file: PathBuf,
    /// The agent whose file it is.
    pub agent: &'static str,
    /// The key of the entry.
    pub key: String,
    /// The keys down to the table of servers in the file.
    at: Vec<String>,
    /// The entry as it was read, so that one that was changed since is left alone.
    entry: Value,
}

/// Whether the copies that `agent` keeps are taken out: of the agents that are given the servers of orcxide. Any
/// other one would lose a server that works.
pub fn reached(agent: &str) -> bool {
    matches!(agent, "claude" | "codex")
}

fn changed() -> String {
    tr("That server changed in its agent’s settings. Refresh and try again.").to_owned()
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

/// The copy of `found` that stands at `source`, when it is still what was listed.
pub fn movable(found: &Discovered, source: &Source) -> Result<Movable, String> {
    let whole = parsed(&source.file, &read_text(&source.file)?)?;
    let entry = entry_at(&whole, &source.at, &source.key).ok_or_else(changed)?;
    let dialect = if source.agent == "codex" {
        Dialect::Codex
    } else {
        Dialect::Json
    };
    let same = read_entry(&source.key, entry, dialect).is_some_and(|(server, values)| {
        let listed = &found.server;
        (&server.command, &server.args, &server.url) == (&listed.command, &listed.args, &listed.url)
            && server.env_vars == listed.env_vars
            && values == found.values
    });
    if !same {
        return Err(changed());
    }
    Ok(Movable {
        file: source.file.clone(),
        agent: source.agent,
        key: source.key.clone(),
        at: source.at.clone(),
        entry: entry.clone(),
    })
}

/// The file without the entry, with all else as it was.
fn without(moved: &Movable, text: &str) -> Result<String, String> {
    let name = &moved.key;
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

/// Take the copies out of the one file that holds them all, after copying the file to `<name>.bak` beside it. A
/// file where an entry changed since it was read is left as it is.
pub fn remove_entries(moved: &[Movable]) -> Result<(), String> {
    let Some(first) = moved.first() else {
        return Ok(());
    };
    let shown = first.file.display().to_string();
    let edit_failed = || trf("{} could not be edited", &[&shown]);
    // A link is followed, so that it stays one.
    let file = fs::canonicalize(&first.file).map_err(|error| format!("{shown}: {error}"))?;
    let failed = |error: std::io::Error| format!("{}: {error}", file.display());
    let text = read_text(&file)?;
    let mut written = text.clone();
    for one in moved {
        let whole = parsed(&one.file, &written)?;
        if entry_at(&whole, &one.at, &one.key).is_none_or(|entry| *entry != one.entry) {
            return Err(edit_failed());
        }
        written = without(one, &written)?;
    }
    let mode = fs::metadata(&file).map_err(failed)?.permissions().mode() & 0o777;
    write_private(&beside(&file, ".bak"), &text, mode).map_err(failed)?;
    let new = beside(&file, ".orcxide-new");
    write_private(&new, &written, mode).map_err(failed)?;
    // The agent may have written it meanwhile; what it wrote is not undone.
    if read_text(&file)? != text {
        let _ = fs::remove_file(&new);
        return Err(edit_failed());
    }
    fs::rename(&new, &file).map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_agents::{Places, discover};
    use orcxide_core::Roots;

    #[test]
    fn copies_are_taken_out_of_their_files_with_the_rest_left_and_copied() {
        let root = std::env::temp_dir().join(format!("orcxide-mcpmove-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let roots = Roots::under(&root);
        fs::create_dir_all(&roots.codex).expect("directory");
        let claude = root.join(".claude.json");
        let text = r#"{"z": 1, "mcpServers": {"a": {"type": "http", "url": "https://h/mcp", "headers": {"X-Key": "v"}},
            "odd": {"command": "run", "cwd": "/x"}},
            "projects": {"/work/repo": {"mcpServers": {
                "a": {"type": "http", "url": "https://h/mcp", "headers": {"X-Key": "v"}}}}}}"#;
        fs::write(&claude, text).expect("write");
        let codex = "# mine\nmodel = \"m\"\n\n[mcp_servers.c]\ncommand = \"run\"\nargs = [\"x\"]\n";
        fs::write(roots.codex.join("config.toml"), codex).expect("write");
        let places = Places {
            roots: &roots,
            claude_file: claude.clone(),
            config_home: None,
        };
        let found = discover(&places);
        let named = |name: &str| found.iter().find(|f| f.server.name == name);
        assert!(named("odd").is_none(), "a setting that is not kept");

        let a = named("a").expect("listed");
        assert_eq!((a.sources.len(), a.values["X-Key"].as_str()), (2, "v"));
        let copies: Vec<Movable> = a
            .sources
            .iter()
            .map(|source| movable(a, source).expect("movable"))
            .collect();
        remove_entries(&copies).expect("removed");
        let left: Value = parsed(&claude, &read_text(&claude).expect("read")).expect("valid");
        assert!(left["mcpServers"]["a"].is_null() && left["mcpServers"]["odd"].is_object());
        assert!(left["projects"]["/work/repo"]["mcpServers"]["a"].is_null());
        assert_eq!(left["z"], 1);
        // One copy of the file as it was, whatever number of entries went.
        assert_eq!(
            read_text(&root.join(".claude.json.bak")).expect("copy"),
            text
        );
        assert!(remove_entries(&copies).is_err(), "gone already");

        let c = named("c").expect("listed");
        let copy = movable(c, &c.sources[0]).expect("movable");
        // Changed since it was read.
        let changed = codex.replace("\"x\"", "\"y\"");
        fs::write(roots.codex.join("config.toml"), &changed).expect("write");
        assert!(remove_entries(std::slice::from_ref(&copy)).is_err());
        assert!(movable(c, &c.sources[0]).is_err());
        assert_eq!(
            read_text(&roots.codex.join("config.toml")).expect("read"),
            changed
        );
        fs::write(roots.codex.join("config.toml"), codex).expect("write");
        remove_entries(&[copy]).expect("removed");
        let left = read_text(&roots.codex.join("config.toml")).expect("read");
        assert!(
            left.contains("# mine") && left.contains("model = \"m\""),
            "{left}"
        );
        assert!(!left.contains("mcp_servers.c"), "{left}");
        let _ = fs::remove_dir_all(&root);
    }
}
