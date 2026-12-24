//! A bot's own tools (MCP servers): a file in its home that is handed to each of its chats at launch, so that
//! nothing is written to the configuration of the user's agents.
//!
//! Names of variables are kept, never their values, as with the servers of the settings.
//!
//! Ported from Orca's `src/shared/bot-tools.ts`, `bot-tool-paste.ts` and `src/main/bots/bot-tools-file.ts` at commit
//! f1b33602821c. Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::i18n::{tr, trf};
use crate::mcp::McpServer;

const FILE: &str = ".orcxide/bot-tools.json";
const NAME_LENGTH: usize = 64;

#[derive(Default, Serialize, Deserialize)]
struct Tools {
    servers: Vec<McpServer>,
}

fn file(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// The tools of the bot with this `home`.
pub fn read(home: &Path) -> Result<Vec<McpServer>, String> {
    let file = file(home);
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{}: {error}", file.display())),
    };
    let tools: Tools =
        serde_json::from_str(&text).map_err(|error| format!("{}: {error}", file.display()))?;
    tools.servers.iter().try_for_each(McpServer::check)?;
    Ok(tools.servers)
}

fn write(home: &Path, servers: Vec<McpServer>) -> Result<(), String> {
    let file = file(home);
    let failed = |error: std::io::Error| format!("{}: {error}", file.display());
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(failed)?;
    }
    let text = serde_json::to_string_pretty(&Tools { servers }).map_err(|e| e.to_string())?;
    fs::write(&file, text).map_err(failed)
}

/// Add `added`, all of them or none, and tell their names. A name that was chosen must be free, by a tool of the bot
/// or one in `taken`; one that was made up gets a number.
pub fn add_all(
    home: &Path,
    added: Vec<(McpServer, bool)>,
    taken: &[String],
) -> Result<Vec<String>, String> {
    let mut servers = read(home)?;
    let mut names = Vec::new();
    for (mut server, chosen) in added {
        let is_taken = |name: &str| {
            servers.iter().any(|server| server.name == name) || taken.iter().any(|one| one == name)
        };
        if is_taken(&server.name) {
            if chosen {
                return Err(trf(
                    "A tool named {} already exists. Choose another name.",
                    &[&server.name],
                ));
            }
            let base = server.name.clone();
            server.name = (2..=servers.len() + taken.len() + 2)
                .map(|n| format!("{base}-{n}"))
                .find(|name| !is_taken(name))
                .unwrap_or(base);
        }
        if server.name.len() > NAME_LENGTH {
            return Err(tr("Enter a valid server name and URL or executable.").to_owned());
        }
        server.check()?;
        names.push(server.name.clone());
        servers.push(server);
    }
    write(home, servers)?;
    Ok(names)
}

/// Remove the tool named `name`; whether there was one.
pub fn remove(home: &Path, name: &str) -> Result<bool, String> {
    let mut servers = read(home)?;
    let had = servers.len();
    servers.retain(|server| server.name != name);
    let removed = servers.len() < had;
    if removed {
        write(home, servers)?;
    }
    Ok(removed)
}

/// Where it is reached or what starts it, as one line.
pub fn detail(server: &McpServer) -> String {
    server.url.clone().unwrap_or_else(|| {
        let command = server.command.iter().chain(&server.args);
        command.cloned().collect::<Vec<_>>().join(" ")
    })
}

pub fn from_source(source: &str) -> Result<McpServer, String> {
    let source = source.trim();
    if source.contains("://") {
        let rest = source
            .strip_prefix("https://")
            .or_else(|| source.strip_prefix("http://"));
        let authority = rest.map(|rest| rest.split(['/', '?', '#']).next().unwrap_or(rest));
        // A name or password in the address would be kept in the file.
        let plain = authority.is_some_and(|a| !a.is_empty() && !a.contains('@'))
            && !source.contains(char::is_whitespace);
        if !plain {
            return Err(tr("Use an HTTP or HTTPS URL without embedded credentials.").to_owned());
        }
        let host = authority.unwrap_or_default().split(':').next();
        return Ok(McpServer {
            name: plain_name(meaningful(host.unwrap_or_default().split('.'))),
            url: Some(source.to_owned()),
            ..McpServer::default()
        });
    }
    let refused =
        tr("Use a single start command with balanced quotes. Shell expressions are not supported.");
    let mut words = words(source)
        .filter(|words| !words.first().is_some_and(|first| first.contains('=')))
        .ok_or(refused)?
        .into_iter();
    let command = words
        .next()
        .ok_or_else(|| tr("Paste a server URL or start command."))?;
    let args: Vec<String> = words.collect();
    Ok(McpServer {
        name: name_of_command(&command, &args),
        command: Some(command),
        args,
        ..McpServer::default()
    })
}

/// The words of a command as a shell splits them, and nothing when a shell would do more than that.
pub fn words(line: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (_, '\n')
            | (None | Some('"'), '$' | '`')
            | (None, '|' | '&' | ';' | '<' | '>' | '(' | ')') => return None,
            (Some(open), _) if c == open => quote = None,
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None | Some('"'), '\\') => word.get_or_insert_default().push(chars.next()?),
            (None, c) if c.is_whitespace() => words.extend(word.take()),
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

/// The part of a host or package name that says what it is.
fn meaningful<'a>(mut parts: impl Iterator<Item = &'a str>) -> &'a str {
    const EMPTY: [&str; 12] = [
        "www", "mcp", "api", "com", "app", "dev", "io", "ai", "server", "net", "org", "sh",
    ];
    parts
        .find(|part| !part.is_empty() && !EMPTY.contains(part))
        .unwrap_or_default()
}

fn plain_name(name: &str) -> String {
    let plain = name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.len() <= NAME_LENGTH
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if plain { name } else { "tool" }.to_owned()
}

/// The package's own name, else its scope (`@sentry/mcp-server` → sentry); never its version.
pub fn name_of_command(command: &str, args: &[String]) -> String {
    let package = args
        .iter()
        .find(|arg| !arg.starts_with('-'))
        .map_or(command, String::as_str);
    let Some(scoped) = package.strip_prefix('@') else {
        if package.contains('/') {
            let stem = Path::new(package)
                .file_stem()
                .and_then(|stem| stem.to_str());
            return plain_name(stem.unwrap_or_default());
        }
        let package = package.split('@').next().unwrap_or(package);
        return plain_name(meaningful(package.split(['-', '_', '.'])));
    };
    let (scope, base) = scoped.split_once('/').unwrap_or(("", scoped));
    let base = base.split('@').next().unwrap_or(base);
    let name = meaningful(base.split(['-', '_', '.']));
    plain_name(if name.is_empty() {
        meaningful(std::iter::once(scope))
    } else {
        name
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_is_read_from_a_url_or_a_command_and_named_after_it() {
        let named = |source| from_source(source).map(|server| server.name);
        assert_eq!(named("https://mcp.linear.app/sse").expect("url"), "linear");
        assert_eq!(
            named("npx -y @sentry/mcp-server@1.2").expect("command"),
            "sentry"
        );
        assert_eq!(named("uvx mcp-server-fetch").expect("command"), "fetch");
        assert_eq!(
            named("node /opt/tools/search.js").expect("command"),
            "search"
        );
        let spaced = from_source("run 'a b' \"c d\" e\\ f ''").expect("command");
        assert_eq!(spaced.args, ["a b", "c d", "e f", ""]);
        for refused in [
            "https://someone@example.com/mcp",
            "ftp://example.com",
            "npx $PACKAGE",
            "a | b",
            "npx 'open",
            "KEY=value npx x",
            "",
        ] {
            assert!(from_source(refused).is_err(), "{refused}");
        }
    }

    /// Add one, as pasted.
    fn add(
        home: &Path,
        source: &str,
        name: Option<&str>,
        taken: &[String],
    ) -> Result<McpServer, String> {
        let added = crate::bot_tool_paste::add(home, source, name, taken)?;
        let servers = read(home)?;
        let found = servers.into_iter().find(|s| added.names.contains(&s.name));
        found.ok_or_else(|| "not kept".to_owned())
    }

    #[test]
    fn the_tools_of_a_bot_are_kept_in_its_home() {
        let home = std::env::temp_dir().join(format!("orcxide-bot-tools-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        assert_eq!(read(&home).expect("none"), []);
        let url = "https://mcp.linear.app/mcp";
        assert_eq!(add(&home, url, None, &[]).expect("added").name, "linear");
        assert_eq!(add(&home, url, None, &[]).expect("added").name, "linear-2");
        assert!(add(&home, url, Some("linear"), &[]).is_err());
        let taken = ["fetch".to_owned()];
        let server = add(&home, "uvx mcp-server-fetch", None, &taken).expect("added");
        assert_eq!(server.name, "fetch-2");
        assert!(remove(&home, "linear-2").expect("removed"));
        assert!(!remove(&home, "linear-2").expect("nothing"));
        let names: Vec<String> = read(&home)
            .expect("two")
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(names, ["linear", "fetch-2"]);
        let _ = fs::remove_dir_all(&home);
    }
}
