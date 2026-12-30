//! What can be pasted to give a bot its tools: a URL, a start command, an `mcpServers` block of JSON, and the lines
//! `claude mcp add`, `claude mcp add-json` and `codex mcp add`.
//!
//! The window keeps the values of variables and headers, as Orca does; the command line, which a bot types too, keeps
//! only the names of variables and takes no header. What cannot be carried whole (SSE, an OAuth client of the agent's
//! own, a value read from the environment) is refused.
//!
//! Ported from Orca's `src/shared/bot-tool-paste.ts`, `src/shared/mcp/mcp-add-command-paste.ts` and
//! `src/shared/mcp/agent-mcp-config-entry.ts` at commit f1b33602821c.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::path::Path;

use serde_json::{Map, Value};

use crate::bot_tools;
use crate::i18n::tr;
use crate::mcp::McpServer;

/// A server as pasted, and whether the paste chose its name.
#[derive(Debug)]
struct Pasted {
    server: McpServer,
    named: bool,
    /// The values that the paste gave, by name.
    values: bot_tools::Values,
}

/// What was added, and the variables without a kept value.
#[derive(Debug)]
pub struct Added {
    pub names: Vec<String>,
    pub variables: Vec<String>,
}

/// The servers that `source` names, each with whether it chose the name and the values it gave.
pub fn servers(source: &str) -> Result<Vec<(McpServer, bool, bot_tools::Values)>, String> {
    let pasted = parse(source)?.into_iter();
    Ok(pasted.map(|p| (p.server, p.named, p.values)).collect())
}

/// Give the bot with this `home` the tools that `source` describes; all of them or none. `name` is for a single one.
/// The values of variables are kept only with `keep`.
pub fn add(
    home: &Path,
    source: &str,
    name: Option<&str>,
    taken: &[String],
    keep: bool,
) -> Result<Added, String> {
    let mut pasted = parse(source)?;
    if let Some(name) = name {
        let [only] = &mut pasted[..] else {
            return Err(tr("A name is for one tool.").to_owned());
        };
        name.clone_into(&mut only.server.name);
        only.named = true;
    }
    for one in &mut pasted {
        if !keep {
            if one.server.command.is_none() && !one.values.is_empty() {
                return Err(
                    tr("Headers are added in the window, in the settings of the bot.").to_owned(),
                );
            }
            one.values.clear();
        }
    }
    let mut variables: Vec<String> = pasted
        .iter()
        .flat_map(|p| {
            let without = p.server.env_vars.iter();
            without
                .filter(|name| !p.values.contains_key(*name))
                .cloned()
        })
        .collect();
    variables.sort();
    variables.dedup();
    let servers = pasted
        .into_iter()
        .map(|p| (p.server, p.named, p.values))
        .collect();
    let names = bot_tools::add_all(home, servers, taken)?;
    Ok(Added { names, variables })
}

fn parse(source: &str) -> Result<Vec<Pasted>, String> {
    let text = source.trim();
    if text.starts_with('{') {
        return from_json(text);
    }
    // A backslash at the end of a line goes on with the next one.
    let joined = text.replace("\\\r\n", " ").replace("\\\n", " ");
    let pasted = joined
        .lines()
        .map(|line| line.trim().trim_start_matches("$ "))
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(from_line)
        .collect::<Result<Vec<_>, _>>()?;
    if pasted.is_empty() {
        return Err(tr("Paste a server URL or start command.").to_owned());
    }
    Ok(pasted)
}

fn from_line(line: &str) -> Result<Pasted, String> {
    let words = bot_tools::words(line);
    if let Some(words) = &words {
        // A line continuation that lost its line end leaves a blank word.
        let words: Vec<&str> = words
            .iter()
            .map(String::as_str)
            .filter(|word| !word.trim().is_empty())
            .collect();
        match words[..] {
            ["claude", "mcp", "add", ref rest @ ..] => return claude_add(rest),
            ["claude", "mcp", "add-json", ref rest @ ..] => return claude_add_json(rest),
            ["codex", "mcp", "add", ref rest @ ..] => return codex_add(rest),
            [first, ..] if assignment(first).is_some() => {
                let given: Vec<&str> = words
                    .iter()
                    .copied()
                    .take_while(|word| assignment(word).is_some())
                    .collect();
                let Some((command, args)) = words[given.len()..].split_first() else {
                    return Err(bad_add());
                };
                return Ok(Pasted {
                    named: false,
                    ..started(None, command, args, &given)
                });
            }
            _ => {}
        }
    }
    Ok(Pasted {
        server: bot_tools::from_source(line)?,
        named: false,
        values: bot_tools::Values::new(),
    })
}

/// The name of `NAME=value`.
fn assignment(word: &str) -> Option<&str> {
    let (name, _) = word.split_once('=')?;
    let plain = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    plain.then_some(name)
}

fn bad_add() -> String {
    tr("Check the mcp add command: a name and a URL or command.").to_owned()
}

fn unsupported() -> String {
    tr("orcxide cannot add this server as written: it uses SSE, its own OAuth client, or a value read from the environment.").to_owned()
}

/// What `NAME=value` sets, unless the value is read from somewhere else or there is none.
fn value_of(word: &str) -> Option<(String, String)> {
    let (name, value) = word.split_once('=')?;
    let given = !value.is_empty() && !value.starts_with('$') && !value.starts_with('<');
    given.then(|| (name.to_owned(), value.to_owned()))
}

/// One `Name: value` header, unless its value is read from somewhere else.
fn header(text: &str) -> Result<(String, String), String> {
    let (name, value) = text.split_once(':').ok_or_else(bad_add)?;
    let (name, value) = (name.trim(), value.trim());
    if !bot_tools::header_name(name) || value.is_empty() {
        return Err(bad_add());
    }
    if from_elsewhere(value) {
        return Err(unsupported());
    }
    Ok((name.to_owned(), value.to_owned()))
}

/// Whether a value stands for one that is read from the environment, or is still to be filled in.
fn from_elsewhere(value: &str) -> bool {
    value.contains("${")
        || value
            .split_whitespace()
            .any(|word| word.starts_with(['$', '<']))
}

/// A server that a command starts, with the `NAME=value` words of `given`.
fn started(name: Option<&str>, command: &str, args: &[&str], given: &[&str]) -> Pasted {
    let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
    Pasted {
        server: McpServer {
            name: name.map_or_else(|| bot_tools::name_of_command(command, &args), str::to_owned),
            command: Some(command.to_owned()),
            args,
            env_vars: given
                .iter()
                .filter_map(|word| assignment(word).map(str::to_owned))
                .collect(),
            ..McpServer::default()
        },
        named: true,
        values: given.iter().filter_map(|word| value_of(word)).collect(),
    }
}

/// A server at a URL, under `name`.
fn reached(name: &str, url: &str) -> Result<McpServer, String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(bad_add());
    }
    let mut server = bot_tools::from_source(url)?;
    name.clone_into(&mut server.name);
    Ok(server)
}

const fn named(server: McpServer) -> Pasted {
    Pasted {
        server,
        named: true,
        values: bot_tools::Values::new(),
    }
}

/// `--flag=value` as its two halves.
fn flag(word: &str) -> (&str, Option<&str>) {
    match word.split_once('=') {
        Some((flag, value)) if word.starts_with("--") => (flag, Some(value)),
        _ => (word, None),
    }
}

fn claude_add(words: &[&str]) -> Result<Pasted, String> {
    let (mut positional, mut variables, mut transport) = (Vec::new(), Vec::new(), None);
    let mut headers = bot_tools::Values::new();
    let mut words = words.iter().copied().peekable();
    while let Some(word) = words.next() {
        if word == "--" {
            positional.extend(words.by_ref());
            break;
        }
        // Once a command is named, later words are its own.
        let remote = transport.map_or_else(
            || positional.get(1).is_some_and(|p: &&str| p.contains("://")),
            |t| t != "stdio",
        );
        if (positional.len() >= 2 && !remote) || !word.starts_with('-') {
            positional.push(word);
            continue;
        }
        let (name, inline) = flag(word);
        let value = inline.or_else(|| words.next()).ok_or_else(bad_add)?;
        match name {
            "-t" | "--transport" => transport = Some(value),
            "-s" | "--scope" => {}
            "-e" | "--env" => {
                assignment(value).ok_or_else(bad_add)?;
                variables.push(value);
                while let Some(next) = words.peek().copied().filter(|w| assignment(w).is_some()) {
                    variables.push(next);
                    words.next();
                }
            }
            "-H" | "--header" => headers.extend([header(value)?]),
            "--client-id" | "--client-secret" | "--callback-port" => {
                return Err(unsupported());
            }
            _ => return Err(bad_add()),
        }
    }
    let [name, target, ref args @ ..] = positional[..] else {
        return Err(bad_add());
    };
    if transport == Some("sse") {
        return Err(unsupported());
    }
    if transport.map_or_else(|| target.contains("://"), |t| t != "stdio") {
        if !args.is_empty() || !variables.is_empty() {
            return Err(bad_add());
        }
        let mut pasted = reached(name, target).map(named)?;
        pasted.values = headers;
        return Ok(pasted);
    }
    if !headers.is_empty() {
        return Err(bad_add());
    }
    Ok(started(Some(name), target, args, &variables))
}

fn claude_add_json(words: &[&str]) -> Result<Pasted, String> {
    let mut positional = Vec::new();
    let mut words = words.iter().copied();
    while let Some(word) = words.next() {
        match flag(word) {
            ("--", None) => {}
            ("-s" | "--scope", inline) => {
                inline.or_else(|| words.next()).ok_or_else(bad_add)?;
            }
            _ if word.starts_with('-') => return Err(unsupported()),
            _ => positional.push(word),
        }
    }
    let [name, json] = positional[..] else {
        return Err(bad_add());
    };
    let entry: Map<String, Value> = serde_json::from_str(json).map_err(|_| bad_add())?;
    from_entry(Some(name), &entry)
}

fn codex_add(words: &[&str]) -> Result<Pasted, String> {
    let (mut name, mut url, mut variables) = (None, None, Vec::new());
    let mut command: &[&str] = &[];
    let mut at = 0;
    while let Some(&word) = words.get(at) {
        at += 1;
        if word == "--" {
            command = &words[at..];
            break;
        }
        let (option, inline) = flag(word);
        let mut value = || {
            inline.map_or_else(
                || {
                    at += 1;
                    words.get(at - 1).copied().ok_or_else(bad_add)
                },
                Ok,
            )
        };
        match option {
            "--env" => {
                let given = value()?;
                assignment(given).ok_or_else(bad_add)?;
                variables.push(given);
            }
            "--url" => url = Some(value()?),
            "--bearer-token-env-var" => return Err(unsupported()),
            _ if word.starts_with('-') => return Err(bad_add()),
            _ if name.is_none() => name = Some(word),
            // A forgotten --url, not a command.
            _ if word.contains("://") => return Err(bad_add()),
            _ => {
                command = &words[at - 1..];
                break;
            }
        }
    }
    let name = name.ok_or_else(bad_add)?;
    match (url, command.split_first()) {
        (Some(url), None) if variables.is_empty() => reached(name, url).map(named),
        (None, Some((program, args))) => Ok(started(Some(name), program, args, &variables)),
        _ => Err(bad_add()),
    }
}

/// One entry of the configuration of an agent; `name` is its key.
fn from_entry(name: Option<&str>, entry: &Map<String, Value>) -> Result<Pasted, String> {
    let text = |key: &str| entry.get(key).and_then(Value::as_str);
    let filled = |key: &str| {
        entry
            .get(key)
            .is_some_and(|v| v.as_object().is_none_or(|v| !v.is_empty()))
    };
    if text("type") == Some("sse") || filled("oauth") {
        return Err(unsupported());
    }
    let mut server = if let Some(url) = text("url").or_else(|| text("serverUrl")) {
        let mut server = bot_tools::from_source(url)?;
        if server.url.is_none() {
            return Err(bad_json());
        }
        if let Some(name) = name {
            server.name = config_name(name, &server.name);
        }
        server
    } else {
        let command = text("command").ok_or_else(bad_json)?;
        let args = match entry.get("args") {
            None => Vec::new(),
            Some(args) => args
                .as_array()
                .and_then(|args| args.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
                .ok_or_else(bad_json)?,
        };
        if std::iter::once(command)
            .chain(args.iter().copied())
            .any(|word| word.contains("${"))
        {
            return Err(unsupported());
        }
        let mut server = started(None, command, &args, &[]).server;
        if let Some(name) = name {
            server.name = config_name(name, &server.name);
        }
        server
    };
    let mut values = bot_tools::Values::new();
    if filled("headers") {
        let headers = entry.get("headers").and_then(Value::as_object);
        // A program that is started is not asked over HTTP.
        let headers = headers
            .filter(|_| server.url.is_some())
            .ok_or_else(bad_json)?;
        for (name, value) in headers {
            let value = value.as_str().ok_or_else(bad_json)?;
            values.extend([header(&format!("{name}: {value}")).map_err(|_| unsupported())?]);
        }
    }
    if let Some(env) = entry.get("env").and_then(Value::as_object) {
        server.env_vars = env.keys().cloned().collect();
        let given = env
            .iter()
            .filter_map(|(key, value)| value_of(&format!("{key}={}", value.as_str()?)));
        values.extend(given);
    }
    Ok(Pasted {
        server,
        named: name.is_some(),
        values,
    })
}

/// Agents allow more in a name than a tool does.
fn config_name(name: &str, fallback: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let cleaned: String = name
        .chars()
        .map(|c| if plain(c) { c } else { '-' })
        .take(64)
        .collect();
    let cleaned = cleaned.trim_matches('-');
    if cleaned.is_empty() {
        fallback.to_owned()
    } else {
        cleaned.to_owned()
    }
}

fn bad_json() -> String {
    tr("Check the pasted JSON: it doesn’t parse.").to_owned()
}

fn from_json(text: &str) -> Result<Vec<Pasted>, String> {
    let root: Map<String, Value> = serde_json::from_str(text).map_err(|_| bad_json())?;
    let block = root.get("mcpServers").or_else(|| root.get("servers"));
    let entries = match block {
        Some(block) => block.as_object().ok_or_else(bad_json)?,
        None if root.contains_key("command") || root.contains_key("url") => {
            return Ok(vec![from_entry(None, &root)?]);
        }
        None => &root,
    };
    if entries.is_empty() {
        return Err(bad_json());
    }
    entries
        .iter()
        .map(|(name, entry)| {
            let entry = entry.as_object().ok_or_else(bad_json)?;
            from_entry(Some(name), entry).map_err(|why| format!("{name}: {why}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(source: &str) -> Vec<(String, String, Vec<String>)> {
        parse(source)
            .expect(source)
            .into_iter()
            .map(|p| {
                let detail = bot_tools::detail(&p.server);
                (p.server.name, detail, p.server.env_vars)
            })
            .collect()
    }

    #[test]
    fn what_agents_and_their_documents_show_is_read_without_the_values() {
        let one = |name: &str, detail: &str, variables: &[&str]| {
            let variables = variables.iter().map(|&v| v.to_owned()).collect();
            vec![(name.to_owned(), detail.to_owned(), variables)]
        };
        assert_eq!(
            told("claude mcp add --scope user -e KEY=abc db -- npx -y db-server --port 1"),
            one("db", "npx -y db-server --port 1", &["KEY"])
        );
        assert_eq!(
            told("claude mcp add --transport http docs https://x.example/mcp"),
            one("docs", "https://x.example/mcp", &[])
        );
        assert_eq!(
            told("codex mcp add files --env A=1 \\\n  -- npx files"),
            one("files", "npx files", &["A"])
        );
        assert_eq!(
            told(r#"claude mcp add-json w '{"command":"uvx","args":["w"],"env":{"T":"s"}}'"#),
            one("w", "uvx w", &["T"])
        );
        assert_eq!(
            told("TOKEN=abc npx @sentry/mcp-server"),
            one("sentry", "npx @sentry/mcp-server", &["TOKEN"])
        );
        let block =
            r#"{"mcpServers":{"My Docs":{"url":"https://x.example/mcp"},"db":{"command":"db"}}}"#;
        let names: Vec<String> = told(block).into_iter().map(|p| p.0).collect();
        assert_eq!(names, ["My-Docs", "db"]);
    }

    #[test]
    fn what_cannot_be_carried_whole_is_refused() {
        for source in [
            "claude mcp add -H 'Authorization: Bearer $TOKEN' d https://x.example",
            "claude mcp add -H 'Authorization: Bearer <token>' d https://x.example",
            "claude mcp add -H 'no-colon' d https://x.example",
            "claude mcp add -H 'A: b' d -- npx x",
            "claude mcp add --transport sse d https://x.example",
            "codex mcp add d --url https://x.example --bearer-token-env-var T",
            r#"{"d":{"url":"https://x.example","headers":{"A":"${TOKEN}"}}}"#,
            r#"{"d":{"command":"npx","headers":{"A":"b"}}}"#,
            r#"{"d":{"command":"npx","args":["${HOME}"]}}"#,
            "codex mcp add d https://x.example",
            "claude mcp add d",
            "npx x | sh",
            "{}",
        ] {
            assert!(parse(source).is_err(), "{source}");
        }
    }

    #[test]
    fn headers_are_kept_in_the_window_and_refused_on_the_command_line() {
        let home = std::env::temp_dir().join(format!("orcxide-headers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        for source in [
            "claude mcp add -t http -H 'Authorization: Bearer hunter2' a https://x.example/mcp",
            r#"{"b":{"url":"https://x.example/mcp","headers":{"X-Key":"hunter2"}}}"#,
        ] {
            assert!(add(&home, source, None, &[], false).is_err(), "{source}");
            add(&home, source, None, &[], true).expect(source);
        }
        let kept = |name| bot_tools::values(&home, name).expect("kept");
        assert_eq!(kept("a")["Authorization"], "Bearer hunter2");
        assert_eq!(kept("b")["X-Key"], "hunter2");
        for server in bot_tools::read(&home).expect("read") {
            let handed = bot_tools::handed(&home, server, "/bin/orcxide");
            assert_eq!(handed.url, None);
            assert!(!format!("{handed:?}").contains("hunter2"));
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn all_of_a_paste_is_added_or_none() {
        let home = std::env::temp_dir().join(format!("orcxide-paste-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).expect("directory");
        add(&home, "codex mcp add db -- db", None, &[], false).expect("added");
        let twice = r#"{"new":{"command":"n"},"db":{"command":"other"}}"#;
        assert!(add(&home, twice, None, &[], false).is_err());
        let kept = bot_tools::read(&home).expect("read");
        assert_eq!(kept.len(), 1);
        assert_eq!(bot_tools::detail(&kept[0]), "db");
        let added = add(&home, "K=secret npx a\nnpx a", None, &[], false).expect("added");
        assert_eq!(added.names, ["a", "a-2"]);
        assert_eq!(added.variables, ["K"]);
        let file = std::fs::read_to_string(home.join(".orcxide/bot-tools.json")).expect("file");
        assert!(!file.contains("secret"), "{file}");
        let _ = std::fs::remove_dir_all(&home);
    }
}
