// The agents of the user that run in a terminal are ported from Orca (https://github.com/stablyai/orca), commit
// 2f0351315a94:
//   src/shared/agent-launch/custom-cli-agents.ts
//   src/shared/acp/custom-acp-agents.ts (the id from a name, the fields of arguments and of variables)
//   src/shared/acp/custom-acp-agent-id.ts
//   src/shared/agent-status/process/custom-cli-process-registry.ts
//   src/main/acp/launch/custom-acp-launch-spec.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The agents the user added: what names them, how their prompt is passed and how they say what they do.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, PoisonError};

use orcxide_core::{AGENTS, find_command};
use serde::{Deserialize, Serialize};

use crate::config::{AgentsConfig, CustomAcpAgent, CustomAgent};

/// How many agents of a kind can be added.
pub const LIMIT: usize = 32;

/// How the first prompt reaches an agent of the user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PromptDelivery {
    /// Pasted once it takes input.
    #[default]
    Paste,
    /// Its last argument.
    Argument,
    /// After a flag, `-p` unless another is named.
    Flag,
}

/// How an agent of the user says what it does. Orca also has a webhook, which needs a port that is listened on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StatusPreset {
    #[default]
    #[serde(rename = "none")]
    None,
    /// The Program Status Protocol, which any program in a terminal of orcxide may use.
    #[serde(rename = "osc-7501")]
    Osc7501,
    /// The hooks of Claude Code, as a plugin.
    #[serde(rename = "claude-hooks")]
    ClaudeHooks,
    /// The extension of Pi.
    #[serde(rename = "pi-extension")]
    PiExtension,
}

/// What a launch of an agent of the user carries beside its command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomLaunch {
    pub id: &'static str,
    pub prompt: PromptDelivery,
    pub flag: String,
    pub status: StatusPreset,
}

/// Whether `id` may name an agent of the user: none of the catalog, none of Orca's.
pub fn is_reserved(id: &str) -> bool {
    matches!(id, "dsb" | "blank") || AGENTS.iter().any(|agent| agent.id == id)
}

/// Whether `id` has the form of one.
pub fn is_id(id: &str) -> bool {
    id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_alphabetic())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

/// An id for an agent of this name that none of `taken` is.
pub fn id_from_name(name: &str, taken: &BTreeSet<String>) -> String {
    let mut slug = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let mut slug = slug.trim_matches('-').to_owned();
    slug.truncate(48);
    if slug.is_empty() {
        "acp-agent".clone_into(&mut slug);
    } else if !slug.starts_with(|c: char| c.is_ascii_alphabetic()) {
        slug = format!("acp-{slug}");
    }
    if is_reserved(&slug) {
        slug.truncate(44);
        slug.push_str("-acp");
    }
    if !taken.contains(&slug) {
        return slug;
    }
    slug.truncate(56);
    // One of these many is free: there are no more than them that are taken.
    (2..taken.len() + 3)
        .map(|suffix| format!("{slug}-{suffix}"))
        .find(|candidate| !taken.contains(candidate))
        .unwrap_or(slug)
}

/// Give each agent without an id one from its name, and say which one is not right.
pub fn check(agents: &mut [CustomAgent]) -> Result<(), String> {
    let mut taken = BTreeSet::new();
    for agent in agents.iter() {
        if agent.command.first().is_none_or(String::is_empty) {
            return Err("agents.custom needs a command".to_owned());
        }
        if !agent.id.is_empty()
            && (!is_id(&agent.id) || is_reserved(&agent.id) || !taken.insert(agent.id.clone()))
        {
            return Err(format!(
                "agents.custom {:?}: the id {:?} is taken, or is not letters, digits, - and _ after a letter",
                agent.name, agent.id
            ));
        }
        if let Some(name) = agent.env.keys().find(|name| !is_variable(name)) {
            return Err(format!(
                "agents.custom {:?}: {name:?} is not the name of a variable",
                agent.name
            ));
        }
    }
    for agent in agents.iter_mut().filter(|agent| agent.id.is_empty()) {
        agent.id = id_from_name(&agent.name, &taken);
        taken.insert(agent.id.clone());
    }
    Ok(())
}

/// The same for those that speak the Agent Client Protocol, whose ids none of `others` may be.
pub fn check_acp(agents: &mut [CustomAcpAgent], others: &[CustomAgent]) -> Result<(), String> {
    let mut taken: BTreeSet<String> = others.iter().map(|a| a.id.clone()).collect();
    for agent in agents.iter() {
        if agent.command.first().is_none_or(String::is_empty) {
            return Err("agents.acp needs a command".to_owned());
        }
        if !agent.id.is_empty()
            && (!is_id(&agent.id) || is_reserved(&agent.id) || !taken.insert(agent.id.clone()))
        {
            return Err(format!(
                "agents.acp {:?}: the id {:?} is taken, or is not letters, digits, - and _ after a letter",
                agent.name, agent.id
            ));
        }
        if let Some(name) = agent.env.keys().find(|name| !is_variable(name)) {
            return Err(format!(
                "agents.acp {:?}: {name:?} is not the name of a variable",
                agent.name
            ));
        }
    }
    for agent in agents.iter_mut().filter(|agent| agent.id.is_empty()) {
        agent.id = id_from_name(&agent.name, &taken);
        taken.insert(agent.id.clone());
    }
    Ok(())
}

/// Every id and name that was seen, kept for as long as the program runs: there are few of them.
static KNOWN: LazyLock<Mutex<BTreeMap<&'static str, String>>> = LazyLock::new(Mutex::default);

/// `id` as a text that lasts, which is what the rest of the program names an agent by.
pub fn intern(id: &str, name: &str) -> &'static str {
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = known.get_key_value(id).map(|(kept, _)| *kept);
    let kept = kept.unwrap_or_else(|| Box::leak(id.to_owned().into_boxed_str()));
    known.insert(kept, name.to_owned());
    kept
}

/// The name of an agent that was [`intern`]ed.
pub fn name_of(id: &str) -> Option<String> {
    let known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    known.get(id).cloned()
}

/// Whether `url` can be the picture of an agent, as `custom-acp-agent-icon.ts` of Orca has it: an `https` address
/// without a name or password in it, or an SVG written into the address.
#[must_use]
pub fn is_icon(url: &str) -> bool {
    if let Some(data) = url.strip_prefix("data:image/svg+xml;base64,") {
        let base64 = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=');
        return !data.is_empty() && url.len() <= 48 * 1024 && data.chars().all(base64);
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !host.is_empty()
        && !host.contains('@')
        && url.len() <= 1024
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// The picture of the agent of the user that `key`, an agent with its account, names.
#[must_use]
pub fn icon_of<'a>(agents: &'a AgentsConfig, key: &str) -> Option<&'a str> {
    let id = key.split(':').next()?;
    let own = agents.custom.iter().find(|agent| agent.id == id);
    let icon = match own {
        Some(agent) => agent.icon.as_deref(),
        None => agents.acp.iter().find(|a| a.id == id)?.icon.as_deref(),
    };
    icon.filter(|url| is_icon(url))
}

/// `word` with a `~/` at its start as the home folder, which no shell reads here.
pub fn from_home(word: &str) -> String {
    match (word.strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => word.to_owned(),
    }
}

/// The program `word` names, when it is there.
fn found(word: &str, search: &OsStr) -> Option<PathBuf> {
    let word = from_home(word);
    if word.contains('/') {
        Some(PathBuf::from(word)).filter(|program| program.is_file())
    } else {
        find_command(&word, search)
    }
}

/// The program that `word` names, when it is there.
pub fn program_of(word: &str, search: &OsStr) -> Option<PathBuf> {
    found(word, search)
}

/// The program of `agent`, when the one it is detected by is installed.
pub fn installed(agent: &CustomAgent, search: &OsStr) -> Option<PathBuf> {
    let command = agent.command.first()?;
    let detect = agent.detect.as_deref().filter(|d| !d.trim().is_empty());
    found(detect.unwrap_or(command).trim(), search)?;
    Some(found(command, search).unwrap_or_else(|| from_home(command).into()))
}

/// The name a process of `agent` goes by.
fn process_of(word: &str) -> String {
    let word = word.trim().trim_matches(['"', '\'']);
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word);
    base.to_lowercase()
}

/// The agent of the user that a process started with `words` is. A shell is none.
pub fn recognised(agents: &[CustomAgent], words: &[String]) -> Option<&'static str> {
    const SHELLS: [&str; 8] = ["sh", "bash", "zsh", "fish", "dash", "ksh", "csh", "tcsh"];
    let program = process_of(words.first()?);
    if SHELLS.contains(&program.as_str()) {
        return None;
    }
    let agent = agents.iter().find(|agent| {
        let named = agent.process.as_deref().filter(|p| !p.trim().is_empty());
        let detect = agent.detect.as_deref().filter(|d| !d.trim().is_empty());
        named.map_or_else(
            || {
                detect
                    .into_iter()
                    .chain(agent.command.first().map(String::as_str))
                    .any(|word| process_of(word) == program)
            },
            |named| process_of(named) == program,
        )
    })?;
    Some(intern(&agent.id, &agent.name))
}

/// What the form of a new agent can be filled with.
pub struct Preset {
    pub label: &'static str,
    pub name: &'static str,
    pub command: &'static str,
    pub environment: &'static str,
    pub prompt: PromptDelivery,
    pub flag: &'static str,
    pub status: StatusPreset,
}

pub const PRESETS: [Preset; 4] = [
    Preset {
        label: "Claude Code profile",
        name: "Claude Code (Work)",
        command: "claude",
        environment: "CLAUDE_CONFIG_DIR=~/.claude-work",
        prompt: PromptDelivery::Argument,
        flag: "",
        status: StatusPreset::ClaudeHooks,
    },
    Preset {
        label: "Codex profile",
        name: "Codex (Work)",
        command: "codex",
        environment: "CODEX_HOME=~/.codex-work",
        prompt: PromptDelivery::Argument,
        flag: "",
        status: StatusPreset::None,
    },
    Preset {
        label: "Pi-compatible CLI (e.g. gentle-shell)",
        name: "Gentle Shell",
        command: "gentle-shell",
        environment: "PI_CODING_AGENT_DIR=~/.gentle-shell",
        prompt: PromptDelivery::Paste,
        flag: "",
        status: StatusPreset::PiExtension,
    },
    Preset {
        label: "OpenHands CLI",
        name: "OpenHands",
        command: "openhands",
        environment: "",
        prompt: PromptDelivery::Flag,
        flag: "-t",
        status: StatusPreset::None,
    },
];

/// The arguments typed into one field, split as a shell would: quotes and backslashes are read, nothing else.
pub fn split_arguments(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(open), _) if c == open => quote = None,
            (Some('"'), '\\') if chars.peek().is_some_and(|n| "\"\\$`".contains(*n)) => {
                word.get_or_insert_default().extend(chars.next());
            }
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, '\\') if chars.peek().is_some() => {
                word.get_or_insert_default().extend(chars.next());
            }
            (None, _) if c.is_whitespace() => words.extend(word.take()),
            (_, _) => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// The arguments as [`split_arguments`] reads them back.
pub fn joined_arguments(words: &[String]) -> String {
    let shown = |word: &String| {
        if word.is_empty() {
            "\"\"".to_owned()
        } else if word.contains(|c: char| c.is_whitespace() || "\"'\\".contains(c)) {
            format!("\"{}\"", word.replace('\\', "\\\\").replace('"', "\\\""))
        } else {
            word.clone()
        }
    };
    words.iter().map(shown).collect::<Vec<_>>().join(" ")
}

/// The variables written one `KEY=value` a line, with `#` for a comment; a line that is none is given back.
pub fn variables(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut variables = BTreeMap::new();
    for line in text.lines().map(str::trim_start) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let pair = line
            .split_once('=')
            .map(|(name, value)| (name.trim(), value));
        let pair = pair.filter(|(name, _)| is_variable(name));
        let (name, value) = pair.ok_or_else(|| line.trim().to_owned())?;
        variables.insert(name.to_owned(), unquoted(value).to_owned());
    }
    Ok(variables)
}

/// A value pasted from a `.env` file comes in quotes.
fn unquoted(value: &str) -> &str {
    let text = value.trim();
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''));
    let Some(quote) = quote.filter(|&quote| text.len() >= 2 && text.ends_with(quote)) else {
        return value;
    };
    let inner = &text[1..text.len() - 1];
    let other = if quote == '"' { '\'' } else { '"' };
    let literal = inner.trim();
    if !inner.contains(quote) || (literal.starts_with(other) && literal.ends_with(other)) {
        inner
    } else {
        value
    }
}

/// The variables as [`variables`] reads them back.
pub fn joined_variables(variables: &BTreeMap<String, String>) -> String {
    let line = |(name, value): (&String, &String)| {
        if unquoted(value) == value {
            return format!("{name}={value}");
        }
        let wrap = if value.trim().starts_with('"') {
            '\''
        } else {
            '"'
        };
        format!("{name}={wrap}{value}{wrap}")
    };
    variables.iter().map(line).collect::<Vec<_>>().join("\n")
}

/// Whether `name` can name a variable.
fn is_variable(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_is_an_address_of_the_web_or_an_svg() {
        for url in [
            "https://example.com/a.svg",
            "data:image/svg+xml;base64,PHN2Zz4=",
        ] {
            assert!(is_icon(url), "{url}");
        }
        for url in [
            "http://example.com/a.png",
            "https://",
            "https://user@example.com/a.png",
            "https://example.com/a b",
            "file:///etc/passwd",
            "data:image/png;base64,AA==",
            "data:image/svg+xml;base64,",
        ] {
            assert!(!is_icon(url), "{url}");
        }
    }

    fn agent(name: &str, id: &str) -> CustomAgent {
        CustomAgent {
            id: id.to_owned(),
            name: name.to_owned(),
            command: vec!["my-agent".to_owned()],
            ..CustomAgent::default()
        }
    }

    #[test]
    fn an_id_comes_from_the_name_and_shadows_no_agent() {
        let taken = BTreeSet::from(["my-agent".to_owned()]);
        assert_eq!(id_from_name("My Agent!", &taken), "my-agent-2");
        assert_eq!(id_from_name("Claude", &taken), "claude-acp");
        assert_eq!(id_from_name("7 of 9", &taken), "acp-7-of-9");
        assert_eq!(id_from_name("…", &taken), "acp-agent");
    }

    #[test]
    fn a_reserved_or_repeated_id_is_refused() {
        assert!(check(&mut [agent("a", "claude")]).is_err());
        assert!(check(&mut [agent("a", "x"), agent("b", "x")]).is_err());
        assert!(check(&mut [agent("a", "1x")]).is_err());
        let mut both = [agent("Mine", ""), agent("Mine", "mine")];
        check(&mut both).expect("right");
        assert_eq!(both[0].id, "mine-2");
    }

    #[test]
    fn a_process_is_recognised_by_its_name_and_a_shell_is_not() {
        let mut mine = agent("Mine", "mine");
        mine.command = vec!["/opt/tools/My-Agent".to_owned()];
        let words = |line: &str| split_arguments(line);
        let agents = [mine.clone()];
        assert_eq!(recognised(&agents, &words("my-agent -x")), Some("mine"));
        assert_eq!(recognised(&agents, &words("other")), None);
        mine.command = vec!["bash".to_owned()];
        assert_eq!(recognised(&[mine], &words("bash")), None);
    }

    #[test]
    fn arguments_are_read_back_as_they_were_written() {
        let words = ["a b", "", "c\"d", "e\\f", "plain"].map(str::to_owned);
        assert_eq!(split_arguments(&joined_arguments(&words)), words);
        assert!(variables("A=1\n2=x").is_err());
        let kept = variables("# why\nA='b c'\nB=\"d\"\n").expect("variables");
        assert_eq!(kept["A"], "b c");
        assert_eq!(variables(&joined_variables(&kept)), Ok(kept));
    }
}
