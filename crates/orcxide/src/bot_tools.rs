//! A bot's own tools (MCP servers): a file in its home that is handed to each of its chats at launch, so that
//! nothing is written to the configuration of the user's agents.
//!
//! As in Orca, the values of a tool's variables, and the headers of one at a URL, can be kept in this file, which only
//! its owner can read. They are never handed to an agent or put on a command line: an agent starts such a tool through
//! `orcxide bot tools serve`, which reads them and becomes the server, or carries what is said to the URL with the
//! headers. A variable without a value is taken from the environment.
//!
//! Ported from Orca's `src/shared/bot-tools.ts`, `bot-tool-paste.ts` and `src/main/bots/bot-tools-file.ts` at commit
//! f1b33602821c. Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::bot_tool_oauth::{Grant, Status, Store};
use crate::i18n::{tr, trf};
use crate::mcp::McpServer;
use crate::mcp_bridge::{Bridge, SignIn};

const FILE: &str = ".orcxide/bot-tools.json";
const NAME_LENGTH: usize = 64;

/// Variables that the program in the place of a tool needs where an agent starts servers with few.
const PASSED_ON: [&str; 8] = [
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
];

/// The values of the variables of one tool; of one at a URL, its headers.
pub type Values = BTreeMap<String, String>;

#[derive(Default, Serialize, Deserialize)]
struct Tools {
    servers: Vec<McpServer>,
    /// By the name of the tool.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    values: BTreeMap<String, Values>,
    /// The tools that orcxide signs in to itself, and how that stands. The tokens are in the keyring.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    sign_ins: BTreeMap<String, Status>,
}

fn file(home: &Path) -> PathBuf {
    home.join(FILE)
}

fn load(home: &Path) -> Result<Tools, String> {
    let file = file(home);
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Tools::default()),
        Err(error) => return Err(format!("{}: {error}", file.display())),
    };
    // What the file holds is not quoted: it can be a value.
    let tools: Tools = serde_json::from_str(&text)
        .map_err(|error| format!("{}: line {}", file.display(), error.line()))?;
    tools.servers.iter().try_for_each(McpServer::check)?;
    Ok(tools)
}

/// The tools of the bot with this `home`.
pub fn read(home: &Path) -> Result<Vec<McpServer>, String> {
    Ok(load(home)?.servers)
}

/// The values that are kept for the tool named `name`.
pub fn values(home: &Path, name: &str) -> Result<Values, String> {
    Ok(load(home)?.values.remove(name).unwrap_or_default())
}

/// The tools of the bot with this `home` that orcxide signs in to.
pub fn sign_ins(home: &Path) -> BTreeMap<String, Status> {
    load(home).map_or_default(|tools| tools.sign_ins)
}

/// Say how the sign-in of the tool named `name` stands; with nothing, orcxide signs in to it no more.
pub fn set_sign_in(home: &Path, name: &str, status: Option<Status>) -> Result<(), String> {
    let mut tools = load(home)?;
    let known = tools
        .servers
        .iter()
        .any(|server| server.name == name && server.url.is_some());
    let changed = match status.filter(|_| known) {
        Some(status) => tools.sign_ins.insert(name.to_owned(), status) != Some(status),
        None => tools.sign_ins.remove(name).is_some(),
    };
    if changed {
        write(home, &tools)?;
    }
    Ok(())
}

fn write(home: &Path, tools: &Tools) -> Result<(), String> {
    let file = file(home);
    let failed = |error: std::io::Error| format!("{}: {error}", file.display());
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(failed)?;
    }
    let text = serde_json::to_string_pretty(tools).map_err(|e| e.to_string())?;
    let mut open = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&file)
        .map_err(failed)?;
    open.set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(failed)?;
    open.write_all(text.as_bytes()).map_err(failed)
}

fn name_taken(name: &str) -> String {
    trf(
        "A tool named {} already exists. Choose another name.",
        &[name],
    )
}

/// Whether `name` can be the name of a header.
pub fn header_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+.^_`|~-".contains(c))
}

fn checked(server: &McpServer, values: &Values) -> Result<(), String> {
    if server.name.len() > NAME_LENGTH {
        return Err(tr("Enter a valid server name and URL or executable.").to_owned());
    }
    if server.url.is_some() {
        let mut names: Vec<String> = values
            .keys()
            .map(|name| name.to_ascii_lowercase())
            .collect();
        names.sort();
        names.dedup();
        if names.len() < values.len() {
            return Err(tr("Each header or environment name must be unique.").to_owned());
        }
        let valid = |(name, value): (&String, &String)| {
            header_name(name) && !value.is_empty() && !value.contains(['\r', '\n', '\0'])
        };
        if !values.iter().all(valid) {
            return Err(
                tr("Enter a valid name and value for every row, or remove the row.").to_owned(),
            );
        }
    }
    server.check()
}

/// Add `added`, all of them or none, and tell their names. A name that was chosen must be free, by a tool of the bot
/// or one in `taken`; one that was made up gets a number.
pub fn add_all(
    home: &Path,
    added: Vec<(McpServer, bool, Values)>,
    taken: &[String],
) -> Result<Vec<String>, String> {
    let mut tools = load(home)?;
    let mut names = Vec::new();
    for (mut server, chosen, values) in added {
        let is_taken = |name: &str| {
            tools.servers.iter().any(|server| server.name == name)
                || taken.iter().any(|one| one == name)
        };
        if is_taken(&server.name) {
            if chosen {
                return Err(name_taken(&server.name));
            }
            let base = server.name.clone();
            server.name = (2..=tools.servers.len() + taken.len() + 2)
                .map(|n| format!("{base}-{n}"))
                .find(|name| !is_taken(name))
                .unwrap_or(base);
        }
        checked(&server, &values)?;
        names.push(server.name.clone());
        if !values.is_empty() {
            tools.values.insert(server.name.clone(), values);
        }
        tools.servers.push(server);
    }
    write(home, &tools)?;
    Ok(names)
}

/// Put `server` with `values` in the place of the tool named `old`. A new name must be free, by another tool of the
/// bot or one in `taken`.
pub fn change(
    home: &Path,
    old: &str,
    server: McpServer,
    values: Values,
    taken: &[String],
) -> Result<(), String> {
    let mut tools = load(home)?;
    let renamed = server.name != old;
    if renamed
        && (tools.servers.iter().any(|one| one.name == server.name) || taken.contains(&server.name))
    {
        return Err(name_taken(&server.name));
    }
    checked(&server, &values)?;
    let at = tools.servers.iter().position(|one| one.name == old);
    let at = at.ok_or_else(|| {
        tr("Tools changed since this editor opened. Close and reopen it before saving.").to_owned()
    })?;
    tools.values.remove(old);
    // A sign-in is for one address.
    if let Some(status) = tools.sign_ins.remove(old)
        && tools.servers[at].url == server.url
    {
        tools.sign_ins.insert(server.name.clone(), status);
    }
    if !values.is_empty() {
        tools.values.insert(server.name.clone(), values);
    }
    tools.servers[at] = server;
    write(home, &tools)
}

/// Remove the tool named `name`; whether there was one.
pub fn remove(home: &Path, name: &str) -> Result<bool, String> {
    let mut tools = load(home)?;
    let had = tools.servers.len();
    tools.servers.retain(|server| server.name != name);
    tools.values.remove(name);
    tools.sign_ins.remove(name);
    let removed = tools.servers.len() < had;
    if removed {
        write(home, &tools)?;
    }
    Ok(removed)
}

/// Give the bot with this `home` its Composio tool, at the address of its session.
pub fn keep_composio(home: &Path, url: &str) -> Result<(), String> {
    let mut tools = load(home)?;
    let known = tools.servers.iter_mut().find(|server| {
        server
            .url
            .as_deref()
            .is_some_and(crate::composio::is_session)
    });
    match known {
        Some(server) if server.url.as_deref() == Some(url) => return Ok(()),
        Some(server) => server.url = Some(url.to_owned()),
        None => {
            let mut server = from_source(url)?;
            let taken = |name: &str| tools.servers.iter().any(|one| one.name == name);
            let mut name = crate::composio::TOOL.to_owned();
            let mut number = 2;
            while taken(&name) {
                name = format!("{}-{number}", crate::composio::TOOL);
                number += 1;
            }
            server.name = name;
            server.check()?;
            tools.servers.push(server);
        }
    }
    write(home, &tools)
}

/// What an agent is handed for `server` of the bot with this `home`: one with kept values is started through
/// `program`, so that the values are not handed over.
pub fn handed(home: &Path, mut server: McpServer, program: &str) -> McpServer {
    let Ok(mut tools) = load(home) else {
        return server;
    };
    let values = tools.values.remove(&server.name).unwrap_or_default();
    if server.shared_process
        && let Some(command) = server.command.clone()
        && let Some(directory) = orcxide_protocol::runtime_directory()
    {
        let mut names = server.env_vars.clone();
        names.retain(|name| !values.contains_key(name));
        server.args = crate::mcp_shared::words(
            directory.path(),
            home,
            &server.name,
            &names,
            &command,
            &server.args,
        );
        server.command = Some(program.to_owned());
        server.env_vars = names;
        let needed = PASSED_ON
            .iter()
            .filter(|name| std::env::var_os(name).is_some());
        for name in needed {
            if !server.env_vars.iter().any(|one| one == name) {
                server.env_vars.push((*name).to_owned());
            }
        }
        return server;
    }
    let keyed = server
        .url
        .as_deref()
        .is_some_and(crate::composio::is_session);
    if values.is_empty() && !tools.sign_ins.contains_key(&server.name) && !keyed {
        return server;
    }
    if server.url.take().is_some() {
        server.env_vars = PASSED_ON
            .iter()
            .filter(|name| std::env::var_os(name).is_some())
            .map(|&name| name.to_owned())
            .collect();
    } else {
        server.env_vars.retain(|name| !values.contains_key(name));
    }
    server.command = Some(program.to_owned());
    server.args = vec![
        "bot".to_owned(),
        "tools".to_owned(),
        "serve".to_owned(),
        home.display().to_string(),
        server.name.clone(),
    ];
    server
}

/// Be the server of the tool named `name`: become its program, with its values in its environment, or carry what is
/// said to its URL, with its headers. A program that could be started does not come back.
pub fn serve(home: &Path, name: &str) -> Result<(), String> {
    let mut tools = load(home)?;
    let server = tools.servers.iter().find(|server| server.name == name);
    let Some(server) = server else {
        return Err(trf("there is no tool {}", &[name]));
    };
    let values = tools.values.remove(name).unwrap_or_default();
    if let Some(command) = &server.command {
        let error = std::process::Command::new(command)
            .args(&server.args)
            .envs(values)
            .exec();
        return Err(format!("{command}: {error}"));
    }
    let mut url = server.url.clone().unwrap_or_default();
    let mut headers: Vec<(String, String)> = values.into_iter().collect();
    if crate::composio::is_session(&url) {
        // The bot can write its tools file, so the key goes only to the address that the keyring holds.
        let store = crate::composio::Store::default();
        let session = store
            .session(home)
            .ok_or("this bot has no Composio session")?;
        url = session.url;
        headers.retain(|(name, _)| !name.eq_ignore_ascii_case("x-api-key"));
        headers.push((
            "x-api-key".to_owned(),
            store.key().ok_or("no Composio key is saved")?,
        ));
    }
    let sign_in = tools.sign_ins.contains_key(name).then(|| {
        let store = Store::of_user(home);
        let name = name.to_owned();
        Box::new(Grant { store, name }) as Box<dyn SignIn>
    });
    let bridge = Bridge::new(url, headers, sign_in, &["curl"], std::io::stdout());
    bridge.serve(std::io::stdin().lock());
    Ok(())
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
        let added = crate::bot_tool_paste::add(home, source, name, taken, false)?;
        let servers = read(home)?;
        let found = servers.into_iter().find(|s| added.names.contains(&s.name));
        found.ok_or_else(|| "not kept".to_owned())
    }

    #[test]
    fn kept_values_stay_in_the_file_and_are_not_handed_to_an_agent() {
        let home = std::env::temp_dir().join(format!("orcxide-values-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let given = "TOKEN=hunter2 OTHER=$OTHER db-server --x";
        crate::bot_tool_paste::add(&home, given, Some("db"), &[], true).expect_err("a shell");
        let given = "TOKEN=hunter2 db-server --x";
        crate::bot_tool_paste::add(&home, given, Some("db"), &[], true).expect("added");
        let file = fs::metadata(home.join(FILE)).expect("file");
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
        assert_eq!(values(&home, "db").expect("kept")["TOKEN"], "hunter2");
        let server = read(&home).expect("read").remove(0);
        let handed = handed(&home, server.clone(), "/bin/orcxide");
        assert_eq!(handed.command.as_deref(), Some("/bin/orcxide"));
        assert_eq!(handed.args[..3], ["bot", "tools", "serve"]);
        let agents = crate::mcp::arguments("claude", std::slice::from_ref(&handed), None);
        let codex = crate::mcp::arguments("codex", &[handed], None);
        assert!(!format!("{agents:?}{codex:?}").contains("hunter2"));
        let mut renamed = server;
        renamed.name = "data".to_owned();
        let kept = values(&home, "db").expect("kept");
        change(&home, "db", renamed.clone(), kept, &[]).expect("renamed");
        assert_eq!(values(&home, "data").expect("moved").len(), 1);
        assert!(change(&home, "db", renamed, Values::new(), &[]).is_err());
        remove(&home, "data").expect("removed");
        let left = fs::read_to_string(home.join(FILE)).expect("file");
        assert!(!left.contains("hunter2"), "{left}");
        let _ = fs::remove_dir_all(&home);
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
