// How the MCP files of a repository are read follows Orca (https://github.com/stablyai/orca), commit 219953a35:
//   src/shared/mcp/configuration/mcp-config.ts
//   src/shared/mcp/configuration/mcp-server-inspection.ts
//   src/shared/mcp/configuration/mcp-config-inspection-limits.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the MCP files of a repository say, and why a file or a server in one is not usable.

use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::mcp::without_secrets;

const CANDIDATES: [(&str, &str); 4] = [
    ("Workspace", ".mcp.json"),
    ("Cursor", ".cursor/mcp.json"),
    ("Claude", ".claude.json"),
    ("Claude workspace", ".claude/mcp.json"),
];

const MAX_BYTES: u64 = 256 * 1024;
const MAX_SERVERS: usize = 256;
const MAX_VARIABLES: usize = 256;
const MAX_NAME: usize = 4 * 1024;
const MAX_FIELD: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// The command or the address of a server that can be used.
    pub detail: Option<String>,
    /// Why it cannot.
    pub issue: Option<&'static str>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    Servers(Vec<Entry>),
    Unreadable,
    TooLarge,
    TooMany,
    /// Not JSON, with what the parser said.
    Invalid(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct File {
    pub label: &'static str,
    pub path: &'static str,
    pub read: Read,
}

/// The files of `repository` that are there.
pub fn files(repository: &Path) -> Vec<File> {
    CANDIDATES
        .iter()
        .filter_map(|&(label, path)| {
            let file = repository.join(path);
            let found = fs::metadata(&file).ok().filter(fs::Metadata::is_file)?;
            let read = if found.len() > MAX_BYTES {
                Read::TooLarge
            } else {
                fs::read_to_string(&file).map_or(Read::Unreadable, |text| content(&text))
            };
            Some(File { label, path, read })
        })
        .collect()
}

fn content(text: &str) -> Read {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let whole = match serde_json::from_str::<Value>(text) {
        Ok(whole) => whole,
        Err(error) => return Read::Invalid(error.to_string()),
    };
    let Some(servers) = whole.get("mcpServers").and_then(Value::as_object) else {
        return Read::Servers(Vec::new());
    };
    if servers.len() > MAX_SERVERS || servers.keys().any(|name| name.len() > MAX_NAME) {
        return Read::TooMany;
    }
    let entries = servers.iter().map(|(name, entry)| {
        let (detail, issue) = match summary(entry) {
            Ok(detail) => (Some(detail), None),
            Err(issue) => (None, Some(issue)),
        };
        Entry {
            name: name.clone(),
            detail,
            issue,
        }
    });
    Read::Servers(entries.collect())
}

/// A text of an entry, without the space around it; `too_long` when it is longer than is looked at.
fn field<'a>(
    value: Option<&'a Value>,
    too_long: &'static str,
) -> Result<Option<&'a str>, &'static str> {
    match value.and_then(Value::as_str) {
        Some(value) if value.len() > MAX_FIELD => Err(too_long),
        value => Ok(value.map(str::trim).filter(|value| !value.is_empty())),
    }
}

/// The command or the address of a server, or why it cannot be used.
fn summary(entry: &Value) -> Result<String, &'static str> {
    let Some(raw) = entry.as_object() else {
        return Err("Server entry must be an object.");
    };
    let first = |value: &Value| value.as_array().and_then(|words| words.first().cloned());
    let listed = raw.get("command").and_then(first);
    let command = field(
        listed.as_ref().or_else(|| raw.get("command")),
        "Command exceeds the MCP inspection field limit.",
    )?;
    let url = raw.get("url").filter(|url| url.is_string());
    let url = field(
        url.or_else(|| raw.get("httpUrl")),
        "URL exceeds the MCP inspection field limit.",
    )?;
    if let Some(variables) = raw.get("env").and_then(Value::as_object) {
        let long = |(name, value): (&String, &Value)| {
            name.len() > MAX_NAME || value.as_str().is_some_and(|value| value.len() > MAX_FIELD)
        };
        if variables.len() > MAX_VARIABLES || variables.iter().any(long) {
            return Err("Environment exceeds the MCP inspection field limits.");
        }
    }
    let over_http = match raw.get("type").and_then(Value::as_str) {
        Some("stdio" | "local") => false,
        Some("http" | "streamable-http" | "sse" | "remote") => true,
        _ if url.is_some() => true,
        _ if command.is_some() => false,
        _ => return Err("Missing command or URL."),
    };
    if over_http {
        url.map(without_secrets).ok_or("Missing URL.")
    } else {
        command.map(str::to_owned).ok_or("Missing command.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(entry: &str) -> Result<String, &'static str> {
        summary(&serde_json::from_str(entry).expect("json"))
    }

    #[test]
    fn a_server_that_cannot_be_used_says_why() {
        assert_eq!(said("1"), Err("Server entry must be an object."));
        assert_eq!(said("{}"), Err("Missing command or URL."));
        assert_eq!(said(r#"{"type":"sse","command":"x"}"#), Err("Missing URL."));
        assert_eq!(
            said(r#"{"type":"stdio","url":"x"}"#),
            Err("Missing command.")
        );
        assert_eq!(said(r#"{"command":["run","a"]}"#), Ok("run".to_owned()));
        let long = format!(r#"{{"command":"{}"}}"#, "a".repeat(MAX_FIELD + 1));
        assert_eq!(
            said(&long),
            Err("Command exceeds the MCP inspection field limit.")
        );
    }

    #[test]
    fn a_file_is_read_as_far_as_it_can_be() {
        assert_eq!(content("\u{feff}{}"), Read::Servers(Vec::new()));
        assert!(matches!(content("{"), Read::Invalid(_)));
        let many: Vec<String> = (0..=MAX_SERVERS)
            .map(|n| format!(r#""s{n}":{{}}"#))
            .collect();
        let many = format!(r#"{{"mcpServers":{{{}}}}}"#, many.join(","));
        assert_eq!(content(&many), Read::TooMany);
    }
}
