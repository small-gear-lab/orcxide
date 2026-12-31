// Where each agent keeps its hooks, the events that are asked for and the ways the files are changed are ported from
// Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/main/{claude,openclaude,codebuddy,qoder,qwen-code,gemini,command-code,droid,devin,codex,grok,copilot,cursor,
//     antigravity,zcode,kiro,muse,kimi,jcode,dsh,hermes,amp,mimo}/hook-service.ts, and the hook settings beside them
//   src/main/agent-hooks/installation/configuration/{hooks-json-write,hook-config-write-path,hook-config-schema}.ts
//   src/main/agent-hooks/installation/plugin-hook-directories.ts
//   src/main/dsh/{dsh-home-patch,dsh-hook-packages}.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The hooks that make the agents say what they do, put into their own configuration and taken out again.
//!
//! Every command that is installed runs one script of orcxide, which does nothing outside of a terminal of
//! orcxide. A file of an agent that cannot be read, or has something where the hooks belong that is not
//! understood, is left as it is. A file that changes is first copied beside itself.

mod json;
pub use json::is_ours;
#[cfg(test)]
mod tests;
mod text;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use orcxide_core::AGENTS;
use serde_json::{Map, Value, json};

use crate::launch::Launch;

/// What the files of the plugins that orcxide writes say of themselves. A file without it is the user's.
pub const MARKER: &str = "Managed by orcxide";

/// Marks a terminal whose agent was given its hooks for the run, so that the installed ones stay silent.
pub const GIVEN_VARIABLE: &str = "ORCXIDE_HOOKS_GIVEN";

const SCRIPT_TEXT: &str = include_str!("hook.sh");
const AMP_PLUGIN: &str = include_str!("amp.ts");
const PI_EXTENSION: &str = include_str!("pi.ts");
const HERMES_PLUGIN: &str = include_str!("hermes.py");
const OPENCODE_PLUGIN: &str = include_str!("opencode.js");

/// The directories the files of the agents are in, and the variables that move them.
#[derive(Debug, Clone)]
pub struct Places {
    pub home: PathBuf,
    /// `XDG_CONFIG_HOME`, or `.config` in the home.
    pub config: PathBuf,
    pub variables: BTreeMap<String, String>,
}

impl Places {
    pub fn of_user() -> Option<Self> {
        let home = PathBuf::from(std::env::var_os("HOME").filter(|v| !v.is_empty())?);
        let variables: BTreeMap<String, String> = std::env::vars().collect();
        let config = variables
            .get("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        Some(Self {
            home,
            config,
            variables,
        })
    }

    /// The directory that `variable` names, or `usual` in the home.
    fn dir(&self, variable: &str, usual: &str) -> PathBuf {
        self.variables
            .get(variable)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| self.home.join(usual))
    }

    /// Where Claude Code keeps its settings.
    pub fn claude_dir(&self) -> PathBuf {
        self.dir("CLAUDE_CONFIG_DIR", ".claude")
    }

    /// Where orcxide keeps what the agents are given.
    pub fn own(&self) -> PathBuf {
        self.config.join("orcxide/agent-hooks")
    }

    pub fn script(&self) -> PathBuf {
        self.config.join("orcxide").join(json::SCRIPT)
    }

    /// The command that is put into the configuration of `agent` for `event`.
    pub(crate) fn command(&self, agent: &str, event: &str) -> String {
        let script = self.script().to_string_lossy().replace('\'', r"'\''");
        // What waits for an answer gets one also when the script is gone.
        let reply = match (agent, event) {
            ("antigravity", "Stop") => "printf '{\"decision\":\"\"}\\n'; ",
            // Any answer before a tool overrides what it would decide itself.
            ("antigravity", "PreToolUse") => "",
            ("gemini" | "copilot" | "cursor" | "antigravity", _) => "printf '{}\\n'; ",
            _ => "",
        };
        format!(
            "if [ -f '{script}' ]; then /bin/sh '{script}' {agent} {event}; else {reply}cat >/dev/null 2>&1 || :; fi"
        )
    }
}

/// The content of a file, nothing when there is none. A file that cannot be read is an error, not an empty one.
pub fn read(path: &Path) -> Result<Option<String>, String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// Replace the content of `path`, which was `before` when it was read. A link is followed, so that it stays one.
/// What was there is copied beside it, and the permissions stay.
pub fn replace(path: &Path, before: Option<&str>, text: &str) -> Result<(), String> {
    let said = |error: io::Error| format!("{}: {error}", path.display());
    let target = if fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink()) {
        fs::canonicalize(path).map_err(said)?
    } else {
        path.to_owned()
    };
    let directory = target.parent().ok_or("no directory")?;
    fs::create_dir_all(directory).map_err(said)?;
    // A configuration can hold keys: a new one is for the user alone.
    let mode = fs::metadata(&target).map_or(0o600, |m| m.permissions().mode() & 0o7777);
    let beside = directory.join(format!(".orcxide-{}.tmp", std::process::id()));
    let _ = fs::remove_file(&beside);
    let written = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&beside)?;
        file.write_all(text.as_bytes())?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.sync_all()
    })();
    let done = written.map_err(said).and_then(|()| {
        // Saved by someone else since it was read: theirs stays, and the next start tries again.
        if read(path)?.as_deref() != before {
            return Err(format!("{}: changed while it was edited", path.display()));
        }
        if before.is_some_and(|text| !text.trim_matches(['\0', ' ', '\n', '\r', '\t']).is_empty()) {
            let mut backup = target.clone().into_os_string();
            backup.push(".bak");
            fs::copy(&target, backup).map_err(said)?;
        }
        fs::rename(&beside, &target).map_err(said)
    });
    let _ = fs::remove_file(&beside);
    done
}

/// Change the object a JSON file holds. Nothing is written when `change` changes nothing.
fn edit_json(
    path: &Path,
    change: impl FnOnce(&mut Map<String, Value>) -> Result<(), String>,
) -> Result<(), String> {
    let before = read(path)?;
    let text = before.as_deref().unwrap_or_default();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let old: Map<String, Value> = if text.trim().is_empty() {
        Map::new()
    } else {
        // Comments too make it a file that could not be written back as it was.
        serde_json::from_str(text).map_err(|error| format!("{}: {error}", path.display()))?
    };
    let mut new = old.clone();
    change(&mut new).map_err(|error| format!("{}: {error}", path.display()))?;
    if new == old {
        return Ok(());
    }
    let text = serde_json::to_string_pretty(&new).map_err(|error| error.to_string())?;
    replace(path, before.as_deref(), &format!("{text}\n"))
}

/// Change the text of a file; `change` gives nothing to leave it.
fn edit_text(
    path: &Path,
    change: impl FnOnce(&str) -> Result<Option<String>, String>,
) -> Result<(), String> {
    let before = read(path)?;
    let text = before.as_deref().unwrap_or_default();
    match change(text).map_err(|error| format!("{}: {error}", path.display()))? {
        Some(new) if new != text => replace(path, before.as_deref(), &new),
        _ => Ok(()),
    }
}

/// A file that is orcxide's alone: written, or removed when it is not wanted. A file of that name that does not say
/// that orcxide manages it is left.
fn own_file(path: &Path, content: Option<&str>) -> Result<(), String> {
    let before = read(path)?;
    if before.as_deref().is_some_and(|text| !text.contains(MARKER)) {
        return Err(format!("{}: not written by orcxide", path.display()));
    }
    match content {
        Some(content) if before.as_deref() != Some(content) => {
            let directory = path.parent().ok_or("no directory")?;
            fs::create_dir_all(directory)
                .and_then(|()| fs::write(path, content))
                .map_err(|error| format!("{}: {error}", path.display()))
        }
        None if before.is_some() => {
            fs::remove_file(path).map_err(|error| format!("{}: {error}", path.display()))
        }
        _ => Ok(()),
    }
}

/// How an agent writes the definition of one hook.
#[derive(Debug, Clone, Copy)]
enum Shape {
    /// `{"matcher": …, "hooks": [{"type": "command", "command": …}]}`, as Claude Code has it.
    Nested,
    /// `{"command": …}`, as Cursor has it.
    Bare,
}

/// The events of an agent with what each is matched against.
type Events = &'static [(&'static str, Option<&'static str>)];

const CLAUDE: Events = &[
    ("UserPromptSubmit", Some("")),
    ("PreToolUse", Some("*")),
    ("PostToolUse", Some("*")),
    ("Notification", Some("permission_prompt")),
    ("Stop", Some("")),
    ("SubagentStart", Some("*")),
    ("SubagentStop", Some("*")),
];
const CODEBUDDY: Events = &[
    ("SessionStart", None),
    ("SessionEnd", None),
    ("UserPromptSubmit", None),
    ("PreToolUse", None),
    ("PostToolUse", None),
    ("PostToolUseFailure", None),
    ("Stop", None),
    ("StopFailure", None),
    ("Notification", None),
];
/// Of Qoder and Qwen Code.
const QODER: Events = &[
    ("SessionStart", None),
    ("SessionEnd", None),
    ("UserPromptSubmit", None),
    ("PreToolUse", None),
    ("PostToolUse", None),
    ("PostToolUseFailure", None),
    ("PermissionRequest", None),
    ("Stop", None),
    ("StopFailure", None),
    ("Notification", None),
];
const GEMINI: Events = &[
    ("BeforeAgent", None),
    ("AfterAgent", None),
    ("AfterTool", None),
    ("BeforeTool", None),
];
const COMMAND_CODE: Events = &[
    ("PreToolUse", Some(".*")),
    ("PostToolUse", Some(".*")),
    ("Stop", None),
];
const DROID: Events = &[
    ("SessionStart", None),
    ("UserPromptSubmit", None),
    ("Stop", None),
    ("PreToolUse", Some("*")),
    ("PostToolUse", Some("*")),
    ("Notification", None),
];
const DEVIN: Events = &[
    ("SessionStart", None),
    ("UserPromptSubmit", None),
    ("Stop", None),
    ("PostCompaction", None),
    ("SessionEnd", None),
    ("PreToolUse", None),
    ("PostToolUse", None),
    ("PermissionRequest", None),
];
const CODEX: Events = &[
    ("UserPromptSubmit", None),
    ("PostToolUse", None),
    ("PermissionRequest", None),
    ("Stop", None),
    ("Interrupt", None),
    ("SubagentStart", None),
    ("SubagentStop", None),
];
const GROK: Events = &[
    ("SessionStart", None),
    ("UserPromptSubmit", None),
    ("Stop", None),
    ("StopCancelled", None),
    ("StopFailure", None),
    ("SessionEnd", None),
    ("PreToolUse", Some(".*")),
    ("PostToolUse", Some(".*")),
    ("PostToolUseFailure", Some(".*")),
    ("Notification", None),
];
const CURSOR: Events = &[
    ("beforeSubmitPrompt", None),
    ("stop", None),
    ("preToolUse", None),
    ("postToolUse", None),
    ("postToolUseFailure", None),
    ("beforeShellExecution", None),
    ("beforeMCPExecution", None),
];
const ZCODE: Events = &[
    ("SessionStart", None),
    ("UserPromptSubmit", None),
    ("PreToolUse", None),
    ("PermissionRequest", None),
    ("PostToolUse", None),
    ("PostToolUseFailure", None),
    ("Stop", None),
];
/// The names Copilot has in its file, and those the events are known by.
const COPILOT: [(&str, &str); 9] = [
    ("sessionStart", "SessionStart"),
    ("sessionEnd", "SessionEnd"),
    ("userPromptSubmitted", "UserPromptSubmit"),
    ("preToolUse", "PreToolUse"),
    ("postToolUse", "PostToolUse"),
    ("postToolUseFailure", "PostToolUseFailure"),
    ("agentStop", "Stop"),
    ("errorOccurred", "ErrorOccurred"),
    ("notification", "Notification"),
];
const ANTIGRAVITY: [&str; 5] = [
    "PreInvocation",
    "PostInvocation",
    "Stop",
    "PreToolUse",
    "PostToolUse",
];

/// Seconds an agent waits for a hook.
const TIMEOUT: u64 = 10;

/// The definitions of `events` for `agent`.
fn definitions(places: &Places, agent: &str, events: Events, shape: Shape) -> Vec<(String, Value)> {
    events
        .iter()
        .map(|(event, matcher)| {
            let command = places.command(agent, event);
            let definition = match shape {
                Shape::Nested => {
                    let mut hook = json!({ "type": "command", "command": command });
                    if agent == "gemini" {
                        // Gemini counts in milliseconds.
                        hook["timeout"] = (TIMEOUT * 1000).into();
                    }
                    let mut definition = json!({ "hooks": [hook] });
                    if let Some(matcher) = matcher {
                        definition["matcher"] = (*matcher).into();
                    }
                    definition
                }
                Shape::Bare => json!({ "command": command }),
            };
            ((*event).to_owned(), definition)
        })
        .collect()
}

/// A JSON file with the events under `hooks`.
fn hooks_of(path: &Path, wanted: &[(String, Value)]) -> Result<(), String> {
    edit_json(path, |root| json::merge_under(root, "hooks", wanted))
}

/// A file of hooks that is orcxide's alone, which goes when nothing is left in it.
fn hooks_file(path: &Path, wanted: &[(String, Value)], version: Value) -> Result<(), String> {
    edit_json(path, |root| {
        if !wanted.is_empty() {
            root.insert("version".to_owned(), version);
        }
        json::merge_under(root, "hooks", wanted)
    })?;
    if wanted.is_empty()
        && read(path)?.is_some_and(|text| {
            serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|value| value.as_object().cloned())
                .is_some_and(|map| map.keys().all(|key| key == "version"))
        })
    {
        fs::remove_file(path).map_err(|error| format!("{}: {error}", path.display()))?;
    }
    Ok(())
}

/// The agents whose own files can be changed; the others are told through the environment or on their command line.
pub const AGENTS_WITH_FILES: [&str; 26] = [
    "claude",
    "openclaude",
    "codebuddy",
    "qoder",
    "qoder-cn",
    "qwen-code",
    "gemini",
    "command-code",
    "droid",
    "devin",
    "codex",
    "grok",
    "copilot",
    "cursor",
    "antigravity",
    "zcode",
    "kiro",
    "muse",
    "kimi",
    "jcode",
    "dsh",
    "hermes",
    "amp",
    "pi",
    "omp",
    "prime-agent",
];

/// The file and events of an agent that keeps its hooks as Claude Code does, under `hooks` of a settings file.
fn settings_of(places: &Places, agent: &str) -> Option<(PathBuf, Events)> {
    let (variable, usual, events) = match agent {
        "claude" => ("CLAUDE_CONFIG_DIR", ".claude", CLAUDE),
        "openclaude" => ("OPENCLAUDE_CONFIG_DIR", ".openclaude", CLAUDE),
        "codebuddy" => ("CODEBUDDY_CONFIG_DIR", ".codebuddy", CODEBUDDY),
        "qoder" => ("QODER_CONFIG_DIR", ".qoder", QODER),
        "qoder-cn" => ("QODERCN_CONFIG_DIR", ".qoder-cn", QODER),
        "qwen-code" => ("QWEN_HOME", ".qwen", QODER),
        // These have no variable that moves them.
        "gemini" => ("", ".gemini", GEMINI),
        "command-code" => ("", ".commandcode", COMMAND_CODE),
        _ => return None,
    };
    Some((places.dir(variable, usual).join("settings.json"), events))
}

/// Whether an agent says what it does by itself, so that the title of its terminal is not asked.
pub fn speaks(agent: &str) -> bool {
    AGENTS_WITH_FILES.contains(&agent) || matches!(agent, "opencode" | "opencode2" | "mimo-code")
}

/// Put the hooks of `agent` into its configuration, or take them out when not `on`.
pub fn apply(places: &Places, agent: &str, on: bool) -> Result<(), String> {
    let wanted = |events: Events, shape: Shape| {
        if on {
            definitions(places, agent, events, shape)
        } else {
            Vec::new()
        }
    };
    let nested = |events: Events| wanted(events, Shape::Nested);
    let plugin = |content: &str| on.then(|| content.to_owned());
    if let Some((file, events)) = settings_of(places, agent) {
        return hooks_of(&file, &nested(events));
    }
    match agent {
        "droid" => droid(places, &nested(DROID)),
        "devin" => hooks_of(&places.config.join("devin/config.json"), &nested(DEVIN)),
        // They are trusted when Codex is started: `agent_trust`.
        "codex" => hooks_of(
            &places.dir("CODEX_HOME", ".codex").join("hooks.json"),
            &nested(CODEX),
        ),
        "grok" => hooks_file(
            &places
                .dir("GROK_HOME", ".grok")
                .join("hooks/orcxide-status.json"),
            &nested(GROK),
            1.into(),
        ),
        "copilot" => copilot(places, on),
        "cursor" => cursor(places, &wanted(CURSOR, Shape::Bare)),
        "antigravity" => antigravity(places, on),
        "zcode" => zcode(places, &nested(ZCODE)),
        "kiro" => kiro(places, on),
        "muse" => muse(places, on),
        "kimi" => kimi(places, on),
        "jcode" => jcode(places, on),
        "dsh" => dsh(places, on),
        "hermes" => hermes(places, on),
        "amp" => own_file(
            &places.config.join("amp/plugins/orcxide-agent-status.ts"),
            plugin(AMP_PLUGIN).as_deref(),
        ),
        "pi" | "omp" | "prime-agent" => pi(places, agent, on),
        _ => Ok(()),
    }
}

/// Give one start of the agent of `launch` what the window gives at its own start: its hooks, or the plugin that it
/// takes from its environment. For an agent that the window has not seen installed.
pub fn give_to(places: &Places, launch: &mut Launch) -> Result<(), String> {
    let (Some(id), None) = (launch.id, &launch.host) else {
        return Ok(());
    };
    // `OpenCode` 2 is told of its plugin on the command line, and so is Codex of its hooks.
    if id == "mimo-code" || (id == "opencode" && !crate::opencode::is_2(&launch.program)) {
        let named = |name: &str| launch.environment.iter().any(|(n, _)| n == name);
        let added = plugin_variable(places, id).filter(|(name, _)| !named(name));
        launch.environment.extend(added);
        return Ok(());
    }
    if id == "codex" || !AGENTS_WITH_FILES.contains(&id) {
        return Ok(());
    }
    write_script(places)?;
    apply(places, id, true)
}

/// Put the script that the installed commands run where they look for it.
pub fn write_script(places: &Places) -> Result<(), String> {
    own_file(&places.script(), Some(SCRIPT_TEXT))
}

/// The plugin of `agent`, `opencode` or `mimo-code`, in the directory that its variable then names; removed when not `on`.
pub fn plugin_directory(directory: &Path, agent: &str, on: bool) -> Result<(), String> {
    let content = on.then(|| OPENCODE_PLUGIN.replace("__AGENT__", agent));
    own_file(
        &directory.join("plugins/orcxide-status.js"),
        content.as_deref(),
    )
}

/// What [`apply`] reads of the files of `agent`, so that a copy of the files of another machine can be given to it.
/// A `*` stands for any name. Directories that it only asks for are among them.
pub fn read_by(places: &Places, agent: &str) -> Vec<PathBuf> {
    let at = |variable: &str, usual: &str, files: &[&str]| -> Vec<PathBuf> {
        let directory = places.dir(variable, usual);
        files.iter().map(|file| directory.join(file)).collect()
    };
    let home = |files: &[&str]| at("", "", files);
    let config = |file: &str| -> Vec<PathBuf> { vec![places.config.join(file), places.script()] };
    let mut read = match agent {
        "droid" => home(&[".factory/settings.json", ".factory/hooks.json"]),
        "devin" => config("devin/config.json"),
        "codex" => at("CODEX_HOME", ".codex", &["hooks.json", "config.toml"]),
        "grok" => at("GROK_HOME", ".grok", &["hooks/orcxide-status.json"]),
        "copilot" => at("COPILOT_HOME", ".copilot", &["hooks/orcxide.json"]),
        "cursor" => home(&[".cursor/hooks.json"]),
        "antigravity" => home(&[".gemini/config/hooks.json"]),
        "zcode" => home(&[".zcode/cli/config.json", ".zcode/cli/setting.json"]),
        "kiro" => at(
            "KIRO_HOME",
            ".kiro",
            &["hooks/orcxide-status.json", "agents/*.json"],
        ),
        "muse" => {
            let mut read = config("muse/settings.json");
            read.push(places.own().join("muse-hooks.json"));
            read
        }
        "kimi" => at("KIMI_CODE_HOME", ".kimi-code", &["config.toml"]),
        "jcode" => at("JCODE_HOME", ".jcode", &["config.toml"]),
        "dsh" => {
            let mut read = at(
                "DSH_HOME",
                ".dsh",
                &[
                    "cordis.patch.yml",
                    "profiles/*",
                    "profiles/*/node_modules/@deepseek-ai/dsh-hooks-claude-code",
                    "profiles/*/node_modules/@deepseek-ai/dsh-hook-protocol",
                ],
            );
            read.push(places.own().join("dsh-hooks.json"));
            read
        }
        "hermes" => at(
            "HERMES_HOME",
            ".hermes",
            &[
                "plugins/orcxide-status/__init__.py",
                "plugins/orcxide-status/plugin.yaml",
                "config.yaml",
            ],
        ),
        "amp" => config("amp/plugins/orcxide-agent-status.ts"),
        "pi" => at(
            "PI_CODING_AGENT_DIR",
            ".pi/agent",
            &["extensions/orcxide-agent-status.ts"],
        ),
        "omp" => at(
            "PI_CODING_AGENT_DIR",
            ".omp/agent",
            &["extensions/orcxide-agent-status.ts"],
        ),
        "prime-agent" => at(
            "PRIME_AGENT_CODING_AGENT_DIR",
            ".prime/agent",
            &["extensions/orcxide-agent-status.ts"],
        ),
        _ => settings_of(places, agent)
            .map(|(file, _)| file)
            .into_iter()
            .collect(),
    };
    read.push(places.script());
    read
}

/// Whether the hooks of `agent` are in its files, whatever the settings say; none for an agent without files of its
/// own, and when one cannot be read. Orca reads them so for the switch of each agent.
pub fn present(places: &Places, agent: &str) -> Option<bool> {
    if !AGENTS_WITH_FILES.contains(&agent) {
        return None;
    }
    let (own, script) = (places.own(), places.script());
    let named =
        |name: Option<&OsStr>| name.is_some_and(|n| n.to_string_lossy().starts_with("orcxide"));
    let marks = [&own, &script].map(|path| path.to_string_lossy().into_owned());
    for file in read_by(places, agent) {
        // What is orcxide's own directory says nothing until a file of the agent names it.
        if file == script || file.starts_with(&own) || file.is_dir() {
            continue;
        }
        if file.to_string_lossy().contains('*') {
            continue;
        }
        let Some(text) = read(&file).ok()? else {
            continue;
        };
        let ours = named(file.file_name()) || named(file.parent().and_then(Path::file_name));
        if ours || marks.iter().any(|mark| text.contains(mark.as_str())) {
            return Some(true);
        }
    }
    Some(false)
}

/// The hooks of Codex in the home of an account, with the script they run.
pub fn install_codex(places: &Places, home: &Path) -> Result<(), String> {
    own_file(&places.script(), Some(SCRIPT_TEXT))?;
    let wanted = definitions(places, "codex", CODEX, Shape::Nested);
    hooks_of(&home.join("hooks.json"), &wanted)
}

fn copilot(places: &Places, on: bool) -> Result<(), String> {
    let wanted: Vec<(String, Value)> = COPILOT
        .iter()
        .filter(|_| on)
        .map(|(key, event)| {
            let command = places.command("copilot", event);
            let definition =
                json!({ "type": "command", "bash": command, "timeoutSec": TIMEOUT / 2 });
            ((*key).to_owned(), definition)
        })
        .collect();
    let home = places.dir("COPILOT_HOME", ".copilot");
    hooks_file(&home.join("hooks/orcxide.json"), &wanted, 1.into())
}

fn cursor(places: &Places, wanted: &[(String, Value)]) -> Result<(), String> {
    edit_json(&places.home.join(".cursor/hooks.json"), |root| {
        if !wanted.is_empty() {
            root.entry("version").or_insert_with(|| 1.into());
        }
        json::merge_under(root, "hooks", wanted)
    })
}

/// Pi and those made from it load the extensions in a directory of theirs.
fn pi(places: &Places, agent: &str, on: bool) -> Result<(), String> {
    let (variable, usual) = match agent {
        "pi" => ("PI_CODING_AGENT_DIR", ".pi/agent"),
        "omp" => ("PI_CODING_AGENT_DIR", ".omp/agent"),
        _ => ("PRIME_AGENT_CODING_AGENT_DIR", ".prime/agent"),
    };
    let file = places
        .dir(variable, usual)
        .join("extensions/orcxide-agent-status.ts");
    let content = on.then(|| PI_EXTENSION.replace("__AGENT__", agent));
    own_file(&file, content.as_deref())
}

/// Droid reads `hooks.json`, whose events replace those of the same name in its settings.
fn droid(places: &Places, wanted: &[(String, Value)]) -> Result<(), String> {
    let factory = places.home.join(".factory");
    hooks_of(&factory.join("settings.json"), wanted)?;
    let file = factory.join("hooks.json");
    if read(&file)?.is_none() {
        return Ok(());
    }
    edit_json(&file, |root| {
        // Only what would otherwise hide what is in the settings.
        let there: Vec<(String, Value)> = wanted
            .iter()
            .filter(|(event, _)| root.contains_key(event))
            .cloned()
            .collect();
        json::merge(root, &there)
    })
}

fn antigravity(places: &Places, on: bool) -> Result<(), String> {
    let wanted: Vec<(String, Value)> = ANTIGRAVITY
        .iter()
        .filter(|_| on)
        .map(|event| {
            let command = places.command("antigravity", event);
            let hook = json!({ "type": "command", "command": command, "timeout": TIMEOUT });
            let definition = if event.ends_with("ToolUse") {
                json!({ "matcher": "*", "hooks": [hook] })
            } else {
                hook
            };
            ((*event).to_owned(), definition)
        })
        .collect();
    edit_json(&places.home.join(".gemini/config/hooks.json"), |root| {
        json::merge_under(root, "orcxide-status", &wanted)
    })
}

fn zcode(places: &Places, wanted: &[(String, Value)]) -> Result<(), String> {
    let directory = places.home.join(".zcode/cli");
    // Its two programs read a file each; the second is made by itself, so only an existing one is changed.
    for (name, always) in [("config.json", true), ("setting.json", false)] {
        let path = directory.join(name);
        if !always && read(&path)?.is_none() {
            continue;
        }
        edit_json(&path, |root| {
            let mut hooks = match root.get("hooks") {
                Some(Value::Object(hooks)) => hooks.clone(),
                None => Map::new(),
                Some(_) => return Err("hooks is not an object".to_owned()),
            };
            let before = hooks.clone();
            json::merge_under(&mut hooks, "events", wanted)?;
            // It runs none unless it is told to. What the user turned off stays off.
            if !wanted.is_empty() {
                hooks.entry("enabled").or_insert(Value::Bool(true));
            }
            if hooks != before {
                root.insert("hooks".to_owned(), hooks.into());
            }
            Ok(())
        })?;
    }
    Ok(())
}

/// Kiro has a file of hooks of its own, and hooks in the file of each of its agents.
fn kiro(places: &Places, on: bool) -> Result<(), String> {
    let home = places.dir("KIRO_HOME", ".kiro");
    let file = home.join("hooks/orcxide-status.json");
    let tool = |event: &str| event.ends_with("ToolUse");
    if on {
        let hooks: Vec<Value> = [
            "SessionStart",
            "UserPromptSubmit",
            "PreToolUse",
            "PostToolUse",
            "Stop",
            "SessionEnd",
        ]
        .iter()
        .map(|event| {
            let mut hook = json!({
                "name": format!("orcxide-{event}"),
                "description": MARKER,
                "trigger": event,
                "action": { "type": "command", "command": places.command("kiro", event) },
                "timeout": TIMEOUT,
            });
            if tool(event) {
                hook["matcher"] = "*".into();
            }
            hook
        })
        .collect();
        let content = json!({ "version": "v1", "hooks": hooks });
        own_file(&file, Some(&format!("{content:#}\n")))?;
    } else {
        own_file(&file, None)?;
    }
    let agents = home.join("agents");
    let entries = match fs::read_dir(&agents) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("{}: {error}", agents.display())),
    };
    let wanted: Vec<(String, Value)> = [
        "agentSpawn",
        "userPromptSubmit",
        "preToolUse",
        "postToolUse",
        "stop",
    ]
    .iter()
    .filter(|_| on)
    .map(|event| {
        let mut hook = json!({
            "command": places.command("kiro", event),
            "timeout_ms": TIMEOUT * 1000,
        });
        if tool(event) {
            hook["matcher"] = "*".into();
        }
        ((*event).to_owned(), hook)
    })
    .collect();
    let mut failed = Ok(());
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension() == Some(OsStr::new("json")) {
            let edited = hooks_of(&path, &wanted);
            failed = failed.and(edited);
        }
    }
    failed
}

/// Muse takes one file of hooks that others manage, which its settings name. One that the user named stays.
fn muse(places: &Places, on: bool) -> Result<(), String> {
    let managed = places.own().join("muse-hooks.json");
    let pointer = Value::from(managed.to_string_lossy().into_owned());
    let settings = places.config.join("muse/settings.json");
    let variables = [
        "ORCXIDE_STATUS",
        "ORCXIDE_CLI",
        GIVEN_VARIABLE,
        "ORCXIDE_AGENT",
    ];
    if on {
        let hooks: Map<String, Value> = [
            "SessionStart",
            "SessionEnd",
            "Notification",
            "UserPromptSubmit",
            "PreToolUse",
            "PostToolUse",
            "PostToolUseFailure",
            "PermissionRequest",
            "Stop",
            "StopFailure",
            "Interrupt",
            "SubagentStart",
            "SubagentStop",
        ]
        .iter()
        .map(|event| {
            let mut hook = json!({ "type": "command", "command": places.command("muse", event) });
            // Muse refuses to wait for this one.
            if *event == "Interrupt" {
                hook["async"] = true.into();
            }
            ((*event).to_owned(), json!([{ "hooks": [hook] }]))
        })
        .collect();
        let content = json!({ "description": MARKER, "hooks": hooks });
        own_file(&managed, Some(&format!("{content:#}\n")))?;
    }
    if on || read(&settings)?.is_some() {
        let new = read(&settings)?.is_none();
        edit_json(&settings, |root| {
            match root.get("managed_hooks_path") {
                Some(other) if *other != pointer => return Ok(()),
                None if !on => return Ok(()),
                _ => {}
            }
            let mut names: Vec<Value> = root
                .get("managed_hooks_env_vars")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            names.retain(|name| !variables.iter().any(|ours| name == ours));
            if on {
                if new {
                    root.insert("schema_version".to_owned(), 1.into());
                }
                root.insert("managed_hooks_path".to_owned(), pointer);
                names.extend(variables.map(Value::from));
            } else {
                root.shift_remove("managed_hooks_path");
            }
            if names.is_empty() {
                root.shift_remove("managed_hooks_env_vars");
            } else {
                root.insert("managed_hooks_env_vars".to_owned(), names.into());
            }
            Ok(())
        })?;
    }
    if !on {
        own_file(&managed, None)?;
    }
    Ok(())
}

fn kimi(places: &Places, on: bool) -> Result<(), String> {
    let file = places
        .dir("KIMI_CODE_HOME", ".kimi-code")
        .join("config.toml");
    let tables = [
        "SessionStart",
        "UserPromptSubmit",
        "PreToolUse",
        "PostToolUse",
        "PostToolUseFailure",
        "PermissionRequest",
        "Stop",
        "StopFailure",
        "Interrupt",
    ]
    .map(|event| {
        let command = toml::Value::from(places.command("kimi", event));
        format!("[[hooks]]\nevent = \"{event}\"\ncommand = {command}\ntimeout = {TIMEOUT}\n")
    })
    .concat();
    edit_text(&file, |before| {
        text::toml_block(before, on.then_some(&tables))
    })
}

fn jcode(places: &Places, on: bool) -> Result<(), String> {
    let file = places.dir("JCODE_HOME", ".jcode").join("config.toml");
    let events = [
        "session_start",
        "turn_start",
        "pre_tool",
        "post_tool",
        "turn_end",
        "session_end",
    ];
    let commands = events.map(|event| (event, on.then(|| places.command("jcode", event))));
    edit_text(&file, |before| text::jcode(before, &commands))
}

/// Whether every profile of DSH has the packages that the hooks need. A profile without them would not start
/// with the row that names them.
fn dsh_ready(home: &Path) -> bool {
    let Ok(profiles) = fs::read_dir(home.join("profiles")) else {
        return false;
    };
    let mut profiles = profiles.flatten().filter(|p| p.path().is_dir()).peekable();
    profiles.peek().is_some()
        && profiles.all(|profile| {
            ["dsh-hooks-claude-code", "dsh-hook-protocol"]
                .iter()
                .all(|name| {
                    profile
                        .path()
                        .join("node_modules/@deepseek-ai")
                        .join(name)
                        .is_dir()
                })
        })
}

fn dsh(places: &Places, on: bool) -> Result<(), String> {
    let home = places.dir("DSH_HOME", ".dsh");
    let on = on && dsh_ready(&home);
    let managed = places.own().join("dsh-hooks.json");
    if on {
        let hooks: Map<String, Value> = [
            "SessionStart",
            "UserPromptSubmit",
            "PreToolUse",
            "PostToolUse",
            "Stop",
            "SubagentStart",
            "SubagentStop",
        ]
        .iter()
        .map(|event| {
            let hook = json!({ "type": "command", "command": places.command("dsh", event) });
            ((*event).to_owned(), json!([{ "hooks": [hook] }]))
        })
        .collect();
        let content = json!({ "description": MARKER, "hooks": hooks });
        own_file(&managed, Some(&format!("{content:#}\n")))?;
    }
    let row = on.then_some(managed.as_path());
    edit_text(&home.join("cordis.patch.yml"), |before| {
        text::dsh_patch(before, row)
    })?;
    if !on {
        own_file(&managed, None)?;
    }
    Ok(())
}

/// Hermes loads a plugin that its configuration enables.
fn hermes(places: &Places, on: bool) -> Result<(), String> {
    const NAME: &str = "orcxide-status";
    let home = places.dir("HERMES_HOME", ".hermes");
    let plugin = home.join("plugins").join(NAME);
    let manifest = format!(
        "# {MARKER}\nname: {NAME}\nversion: 1.0.0\ndescription: Tells orcxide what Hermes does.\n"
    );
    if on {
        own_file(&plugin.join("__init__.py"), Some(HERMES_PLUGIN))?;
        own_file(&plugin.join("plugin.yaml"), Some(&manifest))?;
    }
    edit_text(&home.join("config.yaml"), |before| {
        text::hermes(before, NAME, on)
    })?;
    if !on {
        own_file(&plugin.join("__init__.py"), None)?;
        own_file(&plugin.join("plugin.yaml"), None)?;
        // Only when nothing else is in it.
        let _ = fs::remove_dir(&plugin);
    }
    Ok(())
}

/// The programs under which an agent of the catalog is installed here.
fn installed(search: &OsStr) -> impl Iterator<Item = &'static str> {
    AGENTS
        .iter()
        .filter(|agent| agent.installed(search).is_some())
        .map(|agent| agent.id)
}

/// Make the files of the agents as the setting says: with the hooks for each that is installed when `on`, and
/// without them otherwise. Those of an agent in `disabled` are taken out too. Gives what could not be done.
pub fn install(places: &Places, search: &OsStr, on: bool, disabled: &[String]) -> Vec<String> {
    let mut failed = Vec::new();
    if on {
        let script = places.script();
        if let Err(error) = own_file(&script, Some(SCRIPT_TEXT)) {
            // Without the script there is nothing that the commands could run.
            return vec![error];
        }
    }
    let here: Vec<&str> = installed(search).collect();
    for agent in AGENTS_WITH_FILES {
        let wanted = on && !disabled.iter().any(|id| id == agent);
        if (!wanted || here.contains(&agent))
            && let Err(error) = apply(places, agent, wanted)
        {
            failed.push(format!("{agent}: {error}"));
        }
    }
    failed
}

/// Give the Pi-like agents of the user the extension, in the folder each names in `PI_CODING_AGENT_DIR` or else in
/// that of Pi; or take it out of the folders that are their own.
pub fn custom_pi(places: &Places, folders: &[Option<String>], on: bool) -> Vec<String> {
    let usual = places.dir("PI_CODING_AGENT_DIR", ".pi/agent");
    let folder = |given: &Option<String>| {
        let given = given.as_deref().map(str::trim).filter(|f| !f.is_empty());
        let path = given.map(|f| {
            f.strip_prefix("~/")
                .map_or_else(|| PathBuf::from(f), |rest| places.home.join(rest))
        });
        path.filter(|path| path.is_absolute())
    };
    let mut failed = Vec::new();
    for given in folders {
        let own = folder(given);
        // What Pi itself has there is not taken from it.
        if !on && own.as_ref().is_none_or(|own| *own == usual) {
            continue;
        }
        let file = own
            .unwrap_or_else(|| usual.clone())
            .join("extensions/orcxide-agent-status.ts");
        let content = on.then(|| PI_EXTENSION.replace("__AGENT__", "pi"));
        if let Err(error) = own_file(&file, content.as_deref()) {
            failed.push(error);
        }
    }
    failed
}

static ENVIRONMENT: OnceLock<Vec<(String, String)>> = OnceLock::new();

/// Set by the program before it opens its window; nothing is added to a terminal otherwise, as in tests.
pub fn set_environment(environment: Vec<(String, String)>) {
    let _ = ENVIRONMENT.set(environment);
}

/// What [`set_environment`] was given.
pub fn environment() -> &'static [(String, String)] {
    ENVIRONMENT.get().map_or(&[], Vec::as_slice)
}

/// The variable that makes `agent`, `opencode` 1 or `mimo-code`, load our plugin, which is written for it. Nothing
/// for another agent, or when the user named a directory of their own.
pub fn plugin_variable(places: &Places, agent: &str) -> Option<(String, String)> {
    let variable = match agent {
        "opencode" => "OPENCODE_CONFIG_DIR",
        "mimo-code" => "MIMOCODE_CONFIG_DIR",
        _ => return None,
    };
    if places.variables.contains_key(variable) {
        return None;
    }
    let directory = places.own().join(agent);
    match plugin_directory(&directory, agent, true) {
        Ok(()) => Some((
            variable.to_owned(),
            directory.to_string_lossy().into_owned(),
        )),
        Err(error) => {
            eprintln!("orcxide: {error}");
            None
        }
    }
}

/// What the terminals are given so that agents that take their plugins from a directory in the environment load
/// ours, without their own files being changed. A directory that the user named is not replaced.
pub fn terminal_environment(places: &Places, search: &OsStr) -> Vec<(String, String)> {
    let mut environment = Vec::new();
    let here: Vec<&str> = installed(search).collect();
    let opencode_1 = here.contains(&"opencode")
        && orcxide_core::find_command("opencode", search)
            .is_some_and(|program| !crate::opencode::is_2(&program));
    for (wanted, agent) in [
        (opencode_1, "opencode"),
        (here.contains(&"mimo-code"), "mimo-code"),
    ] {
        if wanted {
            environment.extend(plugin_variable(places, agent));
        }
    }
    environment
}
