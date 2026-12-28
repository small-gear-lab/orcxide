//! What makes the agents on an SSH host say what they do, as those of this machine do. A hook there runs a small
//! command of orcxide that writes the event into the terminal of the connection, in a title that is not shown. The
//! hooks are put into the files of the agents of the host by changing a copy of those files here, with the code that
//! changes the files of this machine, so that the host needs `sh` and the usual tools only, on any architecture.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use orcxide_core::AGENTS;

use crate::agent_hooks::{self, AGENTS_WITH_FILES, Places};
use crate::remotes::{Reach, quoted};

/// The command of a host that the hooks there run.
const HOOK_CLI: &str = include_str!("host_hooks/hook-cli.sh");
const FETCH: &str = include_str!("host_hooks/fetch.sh");
const PUT: &str = include_str!("host_hooks/put.sh");

/// Starts the title in which a host says an event: `AGENT:EVENT:` and what the hook was given, in base 64.
pub const TITLE: &str = "orcxide-hook:";

/// The variables that move the files of the agents.
const VARIABLES: [&str; 19] = [
    "XDG_CONFIG_HOME",
    "CLAUDE_CONFIG_DIR",
    "OPENCLAUDE_CONFIG_DIR",
    "CODEBUDDY_CONFIG_DIR",
    "QODER_CONFIG_DIR",
    "QODERCN_CONFIG_DIR",
    "QWEN_HOME",
    "CODEX_HOME",
    "GROK_HOME",
    "COPILOT_HOME",
    "KIRO_HOME",
    "KIMI_CODE_HOME",
    "JCODE_HOME",
    "DSH_HOME",
    "HERMES_HOME",
    "PI_CODING_AGENT_DIR",
    "PRIME_AGENT_CODING_AGENT_DIR",
    "OPENCODE_CONFIG_DIR",
    "MIMOCODE_CONFIG_DIR",
];

/// `command` of a host, run where the hooks reach this window: with the command they run, and what they ask before
/// they run it. `agent` is the one that the terminal is started for.
pub fn reporting(command: &str, agent: Option<&str>) -> String {
    // Claude Code is given its hooks for the run, and the installed ones are then silent.
    let given = if agent == Some("claude") { "1" } else { "" };
    let agent = agent.unwrap_or_default();
    let script = format!(
        r#"o=$HOME/.orcxide-remote
if mkdir -p "$o" 2>/dev/null && printf %s {cli} > "$o/hook-cli.$$" && chmod 700 "$o/hook-cli.$$" && mv "$o/hook-cli.$$" "$o/hook-cli"; then
export ORCXIDE_CLI="$o/hook-cli" ORCXIDE_STATUS=host ORCXIDE_AGENT={agent} ORCXIDE_HOOKS_GIVEN={given}
if [ -z "$OPENCODE_CONFIG_DIR" ] && [ -d "$o/agents/opencode/plugins" ]; then export OPENCODE_CONFIG_DIR="$o/agents/opencode"; fi
if [ -z "$MIMOCODE_CONFIG_DIR" ] && [ -d "$o/agents/mimo-code/plugins" ]; then export MIMOCODE_CONFIG_DIR="$o/agents/mimo-code"; fi
fi
{command}"#,
        cli = quoted(HOOK_CLI),
        agent = quoted(agent),
    );
    format!("exec sh -c {}", quoted(&script))
}

/// What makes the agent `program` on a host say what it does, for one run.
pub fn arguments(program: &str) -> Vec<String> {
    let run = |event: &str| {
        format!(r#"[ -z "$ORCXIDE_CLI" ] || "$ORCXIDE_CLI" hook from {program} {event}"#)
    };
    match program {
        "claude" => {
            let hooks: serde_json::Map<_, _> = [
                ("UserPromptSubmit", ""),
                ("PreToolUse", "*"),
                ("PostToolUse", "*"),
                ("PermissionRequest", "*"),
                ("Notification", "permission_prompt"),
                ("Stop", ""),
                ("SubagentStart", "*"),
                ("SubagentStop", "*"),
            ]
            .into_iter()
            .map(|(event, matcher)| {
                let hook = serde_json::json!([{
                    "matcher": matcher,
                    "hooks": [{ "type": "command", "command": run(event) }],
                }]);
                (event.to_owned(), hook)
            })
            .collect();
            let settings = serde_json::json!({ "hooks": hooks });
            vec!["--settings".to_owned(), settings.to_string()]
        }
        "codex" => [
            "UserPromptSubmit",
            "PostToolUse",
            "PermissionRequest",
            "Stop",
            "Interrupt",
        ]
        .into_iter()
        .flat_map(|event| {
            // A JSON string is also one of TOML.
            let command = serde_json::json!(run(event));
            let hook =
                format!("hooks.{event}=[{{hooks=[{{type=\"command\",command={command}}}]}}]");
            ["-c".to_owned(), hook]
        })
        .collect(),
        _ => Vec::new(),
    }
}

/// An event that a host said.
#[derive(Debug, PartialEq, Eq)]
pub struct Heard {
    pub agent: &'static str,
    pub event: String,
    pub payload: serde_json::Value,
}

/// Read what follows [`TITLE`]. Anything that prints to the terminal can write it: it has to be an event of an agent
/// that is known.
pub fn heard(said: &str) -> Option<Heard> {
    let mut parts = said.splitn(3, ':');
    let (agent, event, payload) = (parts.next()?, parts.next()?, parts.next()?);
    let agent = AGENTS.iter().find(|known| known.id == agent)?.id;
    let fine = !event.is_empty()
        && event.len() <= 64
        && event
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    if !fine {
        return None;
    }
    let payload = STANDARD.decode(payload).ok()?;
    Some(Heard {
        agent,
        event: event.to_owned(),
        payload: serde_json::from_slice(&payload).unwrap_or_default(),
    })
}

/// What a host told of where its agents keep their files.
#[derive(Debug, Default)]
struct Probed {
    places: Option<Places>,
    commands: BTreeSet<String>,
    opencode_version: String,
    /// The home of Codex with its links followed, which is what Codex names its files by.
    codex_home: String,
}

/// Ask a host for the variables of its login shell and the agents on its search path.
fn probe_command() -> String {
    let mut script = String::from("echo orcxide-hooks\nprintf 'h %s\\n' \"$HOME\"\n");
    for name in VARIABLES {
        // Writing to a `String` does not fail.
        let _ = writeln!(
            script,
            "[ -z \"${name}\" ] || printf 'v {name} %s\\n' \"${name}\""
        );
    }
    let commands: BTreeSet<&str> = AGENTS
        .iter()
        .flat_map(orcxide_core::Agent::commands)
        .collect();
    for command in commands {
        let _ = writeln!(
            script,
            "! command -v {command} >/dev/null 2>&1 || echo 'c {command}'"
        );
    }
    script.push_str(
        "! command -v opencode >/dev/null 2>&1 || printf 'o %s\\n' \"$(opencode --version 2>/dev/null </dev/null)\"\n\
         c=${CODEX_HOME:-$HOME/.codex}; d=$c\n\
         while [ ! -d \"$d\" ] && [ \"$d\" != \"${d%/*}\" ]; do d=${d%/*}; done\n\
         printf 'x %s%s\\n' \"$(cd \"$d/\" 2>/dev/null && pwd -P)\" \"${c#\"$d\"}\"\n",
    );
    // Through the login shell, for its search path, then `sh`, whatever that shell is.
    let inner = format!("exec sh -c {}", quoted(&script));
    let login = format!("exec \"${{SHELL:-/bin/sh}}\" -lc {}", quoted(&inner));
    format!("exec sh -c {}", quoted(&login))
}

/// Read the answer of [`probe_command`]; what the profile of the host prints before it is passed over.
fn probed(answer: &str) -> Result<Probed, String> {
    let mut lines = answer.lines().skip_while(|line| *line != "orcxide-hooks");
    lines.next().ok_or("the host did not answer as expected")?;
    let mut found = Probed::default();
    let mut home = PathBuf::new();
    let mut variables = BTreeMap::new();
    for line in lines {
        let Some((kind, rest)) = line.split_once(' ') else {
            continue;
        };
        match kind {
            "h" => home = rest.into(),
            "v" => {
                if let Some((name, value)) = rest.split_once(' ') {
                    variables.insert(name.to_owned(), value.to_owned());
                }
            }
            "c" => {
                found.commands.insert(rest.to_owned());
            }
            "o" => rest.clone_into(&mut found.opencode_version),
            "x" => rest.clone_into(&mut found.codex_home),
            _ => {}
        }
    }
    if !home.is_absolute() || home.parent().is_none() {
        return Err("the host did not say where its home is".to_owned());
    }
    let config = variables
        .get("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    found.places = Some(Places {
        home,
        config,
        variables,
    });
    Ok(found)
}

/// Files of a host by their paths, with their content.
type Files = BTreeMap<String, Vec<u8>>;

/// Read the answer of `fetch.sh`: the files with their content, and the directories.
fn fetched(mut given: &[u8]) -> Option<(Files, Vec<String>)> {
    let (mut files, mut directories) = (BTreeMap::new(), Vec::new());
    while !given.is_empty() {
        let end = given.iter().position(|&b| b == b'\n')?;
        let line = std::str::from_utf8(&given[..end]).ok()?;
        given = &given[end + 1..];
        if let Some(path) = line.strip_prefix("d ") {
            directories.push(path.to_owned());
            continue;
        }
        let (length, path) = line.strip_prefix("f ")?.split_once(' ')?;
        let length: usize = length.parse().ok()?;
        files.insert(path.to_owned(), given.get(..length)?.to_vec());
        given = &given[length..];
    }
    Some((files, directories))
}

/// The files of `directory` and of what is in it, except the copies that are made beside a changed one.
fn files_in(directory: &Path, found: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            files_in(&entry.path(), found)?;
        } else if entry.path().extension().is_none_or(|e| e != "bak") {
            found.push(entry.path());
        }
    }
    Ok(())
}

/// The bytes of `text` with `from` replaced by `to`.
fn replaced(text: &[u8], from: &str, to: &str) -> Vec<u8> {
    std::str::from_utf8(text).map_or_else(
        |_| text.to_vec(),
        |text| text.replace(from, to).into_bytes(),
    )
}

/// A file of a host that is to be changed.
#[derive(Debug, PartialEq)]
struct Change {
    path: String,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
}

/// Change a copy of the files of a host in `staging`, which is empty, and give what became different.
fn changes(
    host: &Probed,
    files: &BTreeMap<String, Vec<u8>>,
    directories: &[String],
    staging: &Path,
    on: bool,
    disabled: &[String],
) -> Result<(Vec<Change>, Vec<String>), String> {
    let said = |error: io::Error| format!("{}: {error}", staging.display());
    let places = host.places.as_ref().ok_or("no home")?;
    let root = staging.to_str().ok_or("the copy has no name")?;
    let copy = |path: &Path| PathBuf::from(format!("{root}{}", path.display()));
    // What is in the files names the files of orcxide by where they are; in the copy they are elsewhere.
    let own = format!("{}/orcxide/", places.config.display());
    let own_copy = format!("{root}{own}");
    for directory in directories {
        fs::create_dir_all(copy(Path::new(directory))).map_err(said)?;
    }
    for (path, content) in files {
        let at = copy(Path::new(path));
        fs::create_dir_all(at.parent().ok_or("no directory")?)
            .and_then(|()| fs::write(&at, replaced(content, &own, &own_copy)))
            .map_err(said)?;
    }
    let staged = Places {
        home: copy(&places.home),
        config: copy(&places.config),
        variables: places
            .variables
            .iter()
            .map(|(name, value)| {
                let moved = Path::new(value).is_absolute();
                let value = if moved {
                    format!("{root}{value}")
                } else {
                    value.clone()
                };
                (name.clone(), value)
            })
            .collect(),
    };
    let mut failed = Vec::new();
    if on {
        agent_hooks::write_script(&staged)?;
    }
    let wanted = |agent: &str| on && !disabled.iter().any(|id| id == agent);
    let here = |id: &str| found_on(host, id);
    for agent in AGENTS_WITH_FILES {
        let wanted = wanted(agent);
        if (!wanted || here(agent))
            && let Err(error) = agent_hooks::apply(&staged, agent, wanted)
        {
            failed.push(error.replace(root, ""));
        }
    }
    let opencode_1 =
        here("opencode") && !crate::opencode::major_is_2_or_later(&host.opencode_version);
    for (agent, present) in [("opencode", opencode_1), ("mimo-code", here("mimo-code"))] {
        let directory = copy(&places.home.join(".orcxide-remote/agents").join(agent));
        if let Err(error) =
            agent_hooks::plugin_directory(&directory, agent, wanted(agent) && present)
        {
            failed.push(error.replace(root, ""));
        }
    }

    let mut found = Vec::new();
    files_in(staging, &mut found).map_err(said)?;
    let mut after = BTreeMap::new();
    for file in found {
        let path = file.to_str().and_then(|f| f.strip_prefix(root));
        let Some(path) = path else { continue };
        let content = fs::read(&file).map_err(said)?;
        after.insert(path.to_owned(), replaced(&content, root, ""));
    }
    // Codex runs a hook that is trusted only: the trust names the file and the command as they are on the host.
    if wanted("codex") && here("codex") && !host.codex_home.is_empty() {
        let home = places
            .variables
            .get("CODEX_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| places.home.join(".codex"));
        let named = |name: &str| home.join(name).to_string_lossy().into_owned();
        let hooks = after.get(&named("hooks.json"));
        let config = after.get(&named("config.toml"));
        let text = |bytes: Option<&Vec<u8>>| {
            bytes.map_or_else(String::new, |b| String::from_utf8_lossy(b).into_owned())
        };
        let source = Path::new(&host.codex_home).join("hooks.json");
        if let Some(trusted) =
            crate::agent_trust::trusted_codex_config(&text(hooks), &source, &text(config))
        {
            after.insert(named("config.toml"), trusted.into_bytes());
        }
    }
    let paths: BTreeSet<&String> = files.keys().chain(after.keys()).collect();
    let changes = paths
        .into_iter()
        .filter(|path| files.get(*path) != after.get(*path))
        .map(|path| Change {
            path: path.clone(),
            before: files.get(path).cloned(),
            after: after.get(path).cloned(),
        })
        .collect();
    Ok((changes, failed))
}

/// What an installation on a host gave.
#[derive(Debug, Default)]
pub struct Installed {
    /// What could not be done.
    pub failed: Vec<String>,
    /// The agents that have hooks and were not found on the host, so that they were given none.
    pub missing: BTreeSet<&'static str>,
}

/// Make the files of the agents of a host as the setting says, as [`agent_hooks::install`] makes those of this
/// machine. `staging` does not exist yet, and is removed again.
///
/// # Errors
///
/// When the host cannot be asked or written; it is then tried again.
pub fn install(
    reach: &Reach,
    ssh: &Path,
    staging: &Path,
    on: bool,
    disabled: &[String],
) -> Result<Installed, String> {
    let answer = reach.run(ssh, &probe_command())?;
    let host = probed(&String::from_utf8_lossy(&answer))?;
    let places = host.places.as_ref().ok_or("no home")?;
    let mut patterns: BTreeSet<PathBuf> = AGENTS_WITH_FILES
        .iter()
        .flat_map(|agent| agent_hooks::read_by(places, agent))
        .collect();
    for agent in ["opencode", "mimo-code"] {
        let directory = places.home.join(".orcxide-remote/agents").join(agent);
        patterns.insert(directory.join("plugins/orcxide-status.js"));
    }
    let mut command = format!("sh -c {} sh", quoted(FETCH));
    for pattern in patterns {
        command.push(' ');
        command.push_str(&quoted(&pattern.to_string_lossy()));
    }
    let given = reach.run(ssh, &command)?;
    let (files, directories) = fetched(&given).ok_or("the files of the host did not arrive")?;
    fs::DirBuilder::new()
        .mode(0o700)
        .create(staging)
        .map_err(|error| format!("{}: {error}", staging.display()))?;
    let made = changes(&host, &files, &directories, staging, on, disabled);
    let _ = fs::remove_dir_all(staging);
    let (changes, mut failed) = made?;
    for change in changes {
        let length = |content: &Option<Vec<u8>>| {
            content
                .as_ref()
                .map_or_else(|| "-1".to_owned(), |c| c.len().to_string())
        };
        let command = format!(
            "sh -c {} sh {} {} {}",
            quoted(PUT),
            quoted(&change.path),
            length(&change.before),
            length(&change.after)
        );
        let mut input = change.before.unwrap_or_default();
        input.extend(change.after.unwrap_or_default());
        if let Err(error) = reach.send(ssh, &command, input) {
            failed.push(format!("{}: {error}", change.path));
        }
    }
    let missing = agent_hooks::AGENTS_WITH_FILES
        .into_iter()
        .chain(["opencode", "mimo-code"])
        .filter(|id| !found_on(&host, id))
        .collect();
    Ok(Installed { failed, missing })
}

/// Whether the command of the agent `id` was found on the search path of the host.
fn found_on(host: &Probed, id: &str) -> bool {
    AGENTS
        .iter()
        .any(|agent| agent.id == id && agent.installed_where(|c| host.commands.contains(c)))
}

#[cfg(test)]
mod tests;
