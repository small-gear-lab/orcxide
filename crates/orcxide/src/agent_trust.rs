// Which agents are told ahead of time that a folder is trusted, the files and keys that say it, which folders are too
// broad to be said it of, and how the hooks of Codex are trusted, are ported from Orca
// (https://github.com/stablyai/orca), commit 544803b9c:
//   src/main/agent-launch/trust/{execution-host-workspace-trust,agent-trust-presets}.ts
//   src/shared/agent-launch/permissions/{workspace-pretrust-scope,agent-workspace-trust-decision}.ts
//   src/shared/agent-launch/cursor-workspace-slug.ts
//   src/main/{qoder/workspace-trust,qoder/qoder-config-dir,qwen-code/workspace-trust,qwen-code/qwen-config-dir}.ts
//   src/main/codex/trust/identity/codex-trust-identity.ts
//   src/main/codex/trust/toml/config-toml-project-trust.ts
//   src/main/codex/hooks/installation/codex-hook-install-effects.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Answer the trust question of an agent for a workspace before it is asked, as Orca does, and trust the hooks that
//! orcxide puts into the `hooks.json` of Codex. A file that cannot be read as it is stays as it is, and the agent
//! asks then.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use orcxide_core::Repository;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use toml_edit::{DocumentMut, Item, Table};

use crate::agent_hooks::{self, Places};
use crate::folder_trust::{self, ClaudeHome};

/// The events of Codex that orcxide hooks, as Codex names them in its trust keys.
const LABELS: [(&str, &str); 7] = [
    ("UserPromptSubmit", "user_prompt_submit"),
    ("PostToolUse", "post_tool_use"),
    ("PermissionRequest", "permission_request"),
    ("Stop", "stop"),
    ("Interrupt", "interrupt"),
    ("SubagentStart", "subagent_start"),
    ("SubagentStop", "subagent_stop"),
];

/// What the agent is started with and where it looks for what is its own.
struct Seen<'a> {
    claude: &'a ClaudeHome,
    environment: &'a [(String, String)],
}

impl Seen<'_> {
    fn variable(&self, name: &str) -> Option<String> {
        let added = self.environment.iter().rev().find(|(n, _)| n == name);
        added
            .map(|(_, value)| value.clone())
            // Tests do not look at the environment of whoever runs them.
            .or_else(|| std::env::var(name).ok().filter(|_| !cfg!(test)))
            .filter(|value| !value.is_empty())
    }

    /// The home the agent resolves `~` to.
    fn home(&self) -> PathBuf {
        let given = self.environment.iter().rev().find(|(n, _)| n == "HOME");
        given.map_or_else(|| self.claude.home.clone(), |(_, v)| PathBuf::from(v))
    }

    /// A directory that `name` gives, when it is absolute.
    fn directory(&self, name: &str) -> Option<PathBuf> {
        self.variable(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    }
}

fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// The root, a home or what contains one: agents may extend the trust of a folder to all that is in it.
fn too_broad(folder: &Path, homes: &[PathBuf]) -> bool {
    let folder = real(folder);
    folder.parent().is_none() || homes.iter().any(|home| real(home).starts_with(&folder))
}

/// Before the agent `id` is started in `directory`: trust it, unless the project says to let agents ask.
///
/// # Errors
///
/// When the file of the agent cannot be read as it is or written; it is then left, and the agent asks.
pub fn before_start<'a>(
    claude: &ClaudeHome,
    id: &str,
    repositories: impl IntoIterator<Item = &'a Repository>,
    environment: &[(String, String)],
    directory: &Path,
) -> Result<(), String> {
    let checkout = folder_trust::checkout_of(directory);
    let project = repositories
        .into_iter()
        .find(|repository| real(&repository.path) == real(&checkout));
    if project.is_some_and(|project| project.settings.agents_ask) {
        return Ok(());
    }
    let seen = Seen {
        claude,
        environment,
    };
    let homes = [claude.home.clone(), seen.home()];
    // Claude Code and the like trust what is in a trusted folder too; Kimi loads MCP servers from one.
    let inherits = matches!(
        id,
        "claude" | "copilot" | "qoder" | "qoder-cn" | "qwen-code" | "kimi"
    );
    if inherits && too_broad(directory, &homes) {
        return Ok(());
    }
    let home = seen.home();
    match id {
        "claude" => {
            folder_trust::trust(claude, environment, directory)?;
            // Claude Code asks of the main checkout when it is started in a linked worktree.
            if checkout != directory && !too_broad(&checkout, &homes) {
                folder_trust::trust(claude, environment, &checkout)?;
            }
            Ok(())
        }
        "codex" => {
            let codex = seen
                .directory("CODEX_HOME")
                .unwrap_or_else(|| home.join(".codex"));
            codex_project(&codex.join("config.toml"), &real(directory))
        }
        "cursor" => cursor(&home, &real(directory)),
        "copilot" => {
            let config = seen
                .directory("COPILOT_HOME")
                .unwrap_or_else(|| home.join(".copilot"));
            copilot(&config.join("config.json"), &real(directory))
        }
        "qoder" | "qoder-cn" => {
            let prefix = if id == "qoder" { "QODER" } else { "QODERCN" };
            let config = seen
                .directory(&format!("{prefix}_CONFIG_DIR"))
                .unwrap_or_else(|| {
                    let kept = if id == "qoder" { ".qoder" } else { ".qoder-cn" };
                    let base = seen.directory(&format!("{prefix}_CLI_HOME"));
                    base.unwrap_or_else(|| home.clone()).join(kept)
                });
            trust_directories(&config.join("settings.json"), &real(directory))
        }
        "qwen-code" => {
            let given = |name| {
                seen.variable(name).map(|value| {
                    let below = value.strip_prefix("~/").map(|rest| home.join(rest));
                    below.unwrap_or_else(|| PathBuf::from(&value))
                })
            };
            let config = given("QWEN_CONFIG_DIR")
                .or_else(|| given("QWEN_CLI_HOME").map(|base| base.join(".qwen")))
                .or_else(|| given("QWEN_HOME"))
                .unwrap_or_else(|| home.join(".qwen"));
            trust_directories(&config.join("settings.json"), &real(directory))
        }
        "antigravity" => {
            let file = home.join(".gemini/antigravity-cli/settings.json");
            listed(&file, &["trustedWorkspaces"], &real(directory))
        }
        "kimi" => {
            let kimi = seen
                .directory("KIMI_CODE_HOME")
                .unwrap_or_else(|| home.join(".kimi-code"));
            kimi_record(&kimi, &real(directory))
        }
        _ => Ok(()),
    }
}

/// Change the text of the file of an agent, which is made when there is none. `change` gives nothing to leave it.
fn edit(path: &Path, change: impl FnOnce(&str) -> Option<String>) -> Result<(), String> {
    let before = agent_hooks::read(path)?;
    let text = before.as_deref().unwrap_or_default();
    match change(text.strip_prefix('\u{feff}').unwrap_or(text)) {
        Some(new) if new != text => agent_hooks::replace(path, before.as_deref(), &new),
        _ => Ok(()),
    }
}

/// Add `value` to the list at `keys` of the JSON object in `path`. Something else there is left as it is.
fn listed(path: &Path, keys: &[&str], value: &Path) -> Result<(), String> {
    let value = value.to_string_lossy().into_owned();
    edit(path, |text| {
        // The comments that Copilot puts above its file stay.
        let start = text
            .split_inclusive('\n')
            .take_while(|line| line.trim_start().starts_with("//") || line.trim().is_empty())
            .map(str::len)
            .sum::<usize>();
        let (comments, body) = text.split_at(start);
        let mut root: Map<String, Value> = if body.trim().is_empty() {
            Map::new()
        } else {
            serde_json::from_str(body).ok()?
        };
        let (last, objects) = keys.split_last()?;
        let mut at = &mut root;
        for key in objects {
            at = at
                .entry(*key)
                .or_insert_with(|| json!({}))
                .as_object_mut()?;
        }
        let folders = at
            .entry(*last)
            .or_insert_with(|| json!([]))
            .as_array_mut()?;
        if folders.iter().any(|entry| entry.as_str() == Some(&value)) {
            return None;
        }
        folders.push(value.clone().into());
        let written = serde_json::to_string_pretty(&root).ok()?;
        Some(format!("{comments}{written}\n"))
    })
}

fn trust_directories(path: &Path, directory: &Path) -> Result<(), String> {
    listed(path, &["permissions", "trustDirectories"], directory)
}

fn copilot(path: &Path, directory: &Path) -> Result<(), String> {
    listed(path, &["trustedFolders"], directory)
}

fn cursor(home: &Path, directory: &Path) -> Result<(), String> {
    let spelled = directory.to_string_lossy();
    let slug = spelled
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() {
        return Ok(());
    }
    let file = home
        .join(".cursor/projects")
        .join(slug)
        .join(".workspace-trusted");
    if file.exists() {
        return Ok(());
    }
    let record = json!({ "trustedAt": now().to_string(), "workspacePath": spelled });
    let text = serde_json::to_string_pretty(&record).map_err(|error| error.to_string())?;
    agent_hooks::replace(&file, None, &format!("{text}\n"))
}

fn now() -> jiff::Timestamp {
    jiff::Timestamp::now()
}

fn kimi_record(kimi: &Path, root: &Path) -> Result<(), String> {
    let spelled = root.to_string_lossy();
    let trimmed = spelled.trim_end_matches('/');
    let name = trimmed
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(c) {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(40).collect();
    let slug = match slug.trim_matches('-') {
        "" | "." | ".." => "workspace",
        other => other,
    };
    let hash = hex(&Sha256::digest(trimmed.as_bytes()));
    let file = kimi
        .join("workspace-trust")
        .join(format!("wd_{slug}_{}", &hash[..12]));
    if file.exists() {
        return Ok(());
    }
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let millis = u64::try_from(since.as_millis()).unwrap_or(u64::MAX);
    let record = json!({ "root": spelled, "trustedAt": millis });
    agent_hooks::replace(&file, None, &record.to_string())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut said, byte| {
        // Writing into a string does not fail.
        let _ = write!(said, "{byte:02x}");
        said
    })
}

/// The table `name` of `table`, made when there is none; nothing when something else has the name.
fn table<'a>(
    table: &'a mut dyn toml_edit::TableLike,
    name: &str,
) -> Option<&'a mut dyn toml_edit::TableLike> {
    if !table.contains_key(name) {
        let mut made = Table::new();
        made.set_implicit(true);
        table.insert(name, Item::Table(made));
    }
    table.get_mut(name)?.as_table_like_mut()
}

/// `trust_level` of the folder in the configuration of Codex. A folder the user marked as untrusted stays so.
fn codex_project(config: &Path, directory: &Path) -> Result<(), String> {
    let key = directory.to_string_lossy();
    edit(config, |text| {
        let mut document = text.parse::<DocumentMut>().ok()?;
        let projects = table(document.as_table_mut(), "projects")?;
        let project = table(projects, &key)?;
        let said = project.get("trust_level").and_then(Item::as_str);
        if matches!(said, Some("trusted" | "untrusted")) {
            return None;
        }
        project.insert("trust_level", toml_edit::value("trusted"));
        Some(document.to_string())
    })
}

/// The hash by which Codex knows that a hook is the one that was trusted: of the hook with what it fills in, with the
/// keys in their order.
fn codex_hash(label: &str, command: &str) -> String {
    // Codex counts an end of a session or an interrupt in at most 3 seconds, and 1 when nothing is said.
    let timeout = if label == "interrupt" { 1 } else { 600 };
    let command = Value::from(command);
    let identity = format!(
        "{{\"event_name\":\"{label}\",\"hooks\":[{{\"async\":false,\"command\":{command},\"timeout\":{timeout},\
         \"type\":\"command\"}}]}}"
    );
    format!("sha256:{}", hex(&Sha256::digest(identity.as_bytes())))
}

/// The trust key and hash of each hook of ours in the `hooks.json` of `home`.
fn codex_entries(home: &Path) -> Vec<(String, String)> {
    let Ok(text) = fs::read_to_string(home.join("hooks.json")) else {
        return Vec::new();
    };
    // Codex names the file by where the folder really is.
    entries_of(&text, &real(home).join("hooks.json"))
}

/// The key under which Codex keeps the trust of each hook of orcxide in `text`, the `hooks.json` at `source`, and
/// the hash of the hook.
fn entries_of(text: &str, source: &Path) -> Vec<(String, String)> {
    let Ok(root) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    let mut entries = Vec::new();
    for (event, label) in LABELS {
        let definitions = root["hooks"][event].as_array().into_iter().flatten();
        for (group, definition) in definitions.enumerate() {
            let hooks = definition["hooks"].as_array().into_iter().flatten();
            for (handler, hook) in hooks.enumerate() {
                if let Some(command) = hook["command"].as_str()
                    && agent_hooks::is_ours(command)
                {
                    let key = format!("{}:{label}:{group}:{handler}", source.display());
                    entries.push((key, codex_hash(label, command)));
                }
            }
        }
    }
    entries
}

/// Put the hooks of orcxide into the `hooks.json` of the Codex home and trust them, so that they run without
/// `/hooks`. Only its own hooks are trusted.
///
/// # Errors
///
/// When a file cannot be read as it is or written.
pub fn trust_codex_hooks(places: &Places, home: &Path) -> Result<(), String> {
    agent_hooks::install_codex(places, home)?;
    let entries = codex_entries(home);
    edit(&home.join("config.toml"), |text| trusting(text, &entries))
}

/// `config.toml` with these hooks trusted, when that changes it.
fn trusting(text: &str, entries: &[(String, String)]) -> Option<String> {
    let mut document = text.parse::<DocumentMut>().ok()?;
    let hooks = table(document.as_table_mut(), "hooks")?;
    let state = table(hooks, "state")?;
    let mut changed = false;
    for (key, hash) in entries {
        let hook = table(state, key)?;
        if hook.get("trusted_hash").and_then(Item::as_str) != Some(hash)
            || hook.get("enabled").and_then(Item::as_bool) != Some(true)
        {
            hook.insert("trusted_hash", toml_edit::value(hash.as_str()));
            // The setting of orcxide wins over a hook turned off in `/hooks`.
            hook.insert("enabled", toml_edit::value(true));
            changed = true;
        }
    }
    changed.then(|| document.to_string())
}

/// The same for files of another machine: what `config` becomes, when it changes, so that the hooks of orcxide in
/// `hooks`, the file that is at `source` there, are trusted.
pub fn trusted_codex_config(hooks: &str, source: &Path, config: &str) -> Option<String> {
    trusting(config, &entries_of(hooks, source))
}

/// Whether Codex of this home runs all hooks of orcxide from its `hooks.json`.
pub fn codex_hooks_trusted(home: &Path) -> bool {
    let entries = codex_entries(home);
    let Some(config) = fs::read_to_string(home.join("config.toml"))
        .ok()
        .and_then(|text| text.parse::<DocumentMut>().ok())
    else {
        return false;
    };
    entries.len() == LABELS.len()
        && entries.iter().all(|(key, hash)| {
            let hook = config.get("hooks").and_then(|h| h.get("state"));
            let hook = hook.and_then(|state| state.get(key.as_str()));
            hook.and_then(|h| h.get("trusted_hash"))
                .and_then(Item::as_str)
                == Some(hash)
        })
}

/// The home of Codex for a launch with `environment` added, of the user with `places`.
pub fn codex_home(places: &Places, environment: &[(String, String)]) -> PathBuf {
    let added = environment.iter().rev().find(|(n, _)| n == "CODEX_HOME");
    added
        .map(|(_, value)| value)
        .or_else(|| places.variables.get("CODEX_HOME"))
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| places.home.join(".codex"))
}

#[cfg(test)]
mod tests;
