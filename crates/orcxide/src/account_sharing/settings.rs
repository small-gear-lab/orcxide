// What is copied into an account and what stays its own follow Orca (https://github.com/stablyai/orca), commit
// 2f0351315a94:
//   src/main/claude-accounts/profiles/setup/claude-profile-provisioning.ts
//   src/main/claude-accounts/profiles/setup/claude-profile-sharing.ts
//   src/main/claude-accounts/profiles/setup/claude-profile-settings.ts
//   src/main/claude-accounts/profiles/setup/claude-profile-private-settings.ts
//   src/main/claude-accounts/profiles/setup/claude-profile-state.ts
//   src/main/claude-accounts/runtime-auth/environment.ts
//   src/main/codex/configuration/homes/codex-managed-home-rules.ts
//   src/main/codex/configuration/toml/config-toml-managed-auth-store.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The settings of the usual folder, copied into an account. An entry is copied when the user changed it since the
//! last copy, so what the agent saves in the account stays until then. Sign-ins, keys and what names another host
//! or provider are never copied, and the usual folder is never written.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _, symlink};
use std::path::Path;

use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use toml_edit::{DocumentMut, Item, Table, TableLike};

use super::{CLAUDE_HISTORY, PROMPTS, SystemHomes, holds_nothing, link, warn};

const SETTINGS_FILES: [&str; 2] = ["settings.json", "settings.local.json"];

const PRIVATE_FILES: [&str; 6] = [
    ".config.json",
    ".credentials.json",
    ".claude.json",
    ".claude.json.backup",
    ".session_ingress_token",
    "hfi-auth.json",
];

/// What Claude Code keeps of its own runs, which each account has for itself.
const CLAUDE_STATE: [&str; 51] = [
    "active-time.json",
    "antproto.json",
    "api-dumps",
    "backups",
    "bridge-spawn",
    "cache",
    "ccr",
    "ccr-home-seed.json",
    "chrome",
    "computer-use.lock",
    "daemon",
    "debug",
    "downloads",
    "dump-prompts",
    "feedback",
    "feedback-bundles",
    "file-transfers",
    "gh-pr-status-cache.json",
    "ide",
    "image-cache",
    "jobs",
    "local",
    "local-settings",
    "logs",
    "loop.md",
    "mcp-discovery-cache",
    "mcp-needs-auth-cache.json",
    "mcp-skill-archives",
    "policy-limits.json",
    "project-settings",
    "remote",
    "remote-control",
    "remote-settings.json",
    "scratch",
    "seed-admin",
    "server-sessions.json",
    "server.lock",
    "sessions",
    "shares",
    "startup-perf",
    "state",
    "stats-cache.json",
    "statsig",
    "storage-v2",
    "systemd",
    "teams",
    "telemetry",
    "traces",
    "uploads",
    "usage-data",
    "keybindings.json.orca",
];

const PRIVATE_SETTINGS: [&str; 7] = [
    "apikeyhelper",
    "awsauthrefresh",
    "awscredentialexport",
    "gcpauthrefresh",
    "otelheadershelper",
    "forceloginmethod",
    "forceloginorguuid",
];

const PRIVATE_ENV: [&str; 37] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "AWS_BEARER_TOKEN_BEDROCK",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_CUSTOM_HEADERS",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_API_KEY_HELPER_TTL_MS",
    "CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST",
    "CLAUDE_CODE_CUSTOM_OAUTH_URL",
    "ANTHROPIC_PROFILE",
    "ANTHROPIC_CONFIG_DIR",
    "ANTHROPIC_FEDERATION_RULE_ID",
    "ANTHROPIC_ORGANIZATION_ID",
    "ANTHROPIC_WORKSPACE_ID",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_VERTEX",
    "ANTHROPIC_SMALL_FAST_MODEL_AWS_REGION",
    "CLAUDE_CODE_SKIP_BEDROCK_AUTH",
    "CLAUDE_CODE_SKIP_VERTEX_AUTH",
    "CLAUDE_CODE_SKIP_FOUNDRY_AUTH",
    "CLAUDE_CODE_CLIENT_CERT",
    "CLAUDE_CODE_CLIENT_KEY",
    "CLAUDE_CODE_CLIENT_KEY_PASSPHRASE",
    "CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR",
    "CLAUDE_CODE_SESSION_ACCESS_TOKEN",
    "CLAUDE_CODE_WEBSOCKET_AUTH_FILE_DESCRIPTOR",
    "CLOUD_ML_REGION",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_CLOUD_PROJECT",
    "GOOGLE_CLOUD_REGION",
    "GOOGLE_CLOUD_LOCATION",
    "GOOGLE_CLOUD_QUOTA_PROJECT",
];

const PRIVATE_ENV_PREFIXES: [&str; 9] = [
    "CLAUDE_CODE_OAUTH_",
    "ANTHROPIC_BEDROCK_",
    "ANTHROPIC_VERTEX_",
    "ANTHROPIC_FOUNDRY_",
    "ANTHROPIC_AWS_",
    "ANTHROPIC_GOOGLE_CLOUD_",
    "AWS_",
    "AZURE_",
    "VERTEX_REGION_",
];

/// The headers of an MCP server that say nothing about who asks.
const SHARED_HEADERS: [&str; 7] = [
    "accept",
    "accept-encoding",
    "accept-language",
    "content-type",
    "user-agent",
    "cache-control",
    "pragma",
];

/// The keys of `.claude.json` that the user chose; the rest is the account's.
const SHARED_STATE: [&str; 46] = [
    "installMethod",
    "autoUpdates",
    "autoUpdatesProtectedForNative",
    "theme",
    "verbose",
    "preferredNotifChannel",
    "shiftEnterKeyBindingInstalled",
    "editorMode",
    "hasUsedBackslashReturn",
    "autoCompactEnabled",
    "autoScrollEnabled",
    "showTurnDuration",
    "externalEditorContext",
    "showMessageTimestamps",
    "diffTool",
    "env",
    "todoFeatureEnabled",
    "showExpandedTodos",
    "briefTranscript",
    "diffSidebarOpen",
    "messageIdleNotifThresholdMs",
    "autoConnectIde",
    "autoInstallIdeExtension",
    "fileCheckpointingEnabled",
    "terminalProgressBarEnabled",
    "showStatusInTerminalTab",
    "taskCompleteNotifEnabled",
    "inputNeededNotifEnabled",
    "agentPushNotifEnabled",
    "respectGitignore",
    "claudeInChromeDefaultEnabled",
    "hasCompletedClaudeInChromeOnboarding",
    "lspRecommendationDisabled",
    "lspRecommendationNeverPlugins",
    "copyFullResponse",
    "copyOnSelect",
    "leftArrowOpensAgents",
    "defaultToAgentsView",
    "prStatusFooterEnabled",
    "remoteControlAtStartup",
    "autoUploadSessions",
    "autoAddRemoteControlDaemonWorker",
    "remoteDialogSeen",
    "workflowSizeGuideline",
    "bypassPermissionsModeAccepted",
    "mcpServers",
];

const SHARED_PROJECT: [&str; 7] = [
    "allowedTools",
    "mcpContextUris",
    "mcpServers",
    "enabledMcpjsonServers",
    "disabledMcpjsonServers",
    "hasClaudeMdExternalIncludesApproved",
    "hasTrustDialogAccepted",
];

const TRUSTED: &str = "hasTrustDialogAccepted";

fn private_env(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    PRIVATE_ENV.contains(&name.as_str()) || PRIVATE_ENV_PREFIXES.iter().any(|p| name.starts_with(p))
}

fn private_setting(key: &str) -> bool {
    PRIVATE_SETTINGS.contains(&key.to_ascii_lowercase().as_str()) || private_env(key)
}

/// Settings without what is the account's own; in the settings of an MCP server, headers too.
fn without_private(settings: &Map<String, Value>, server: bool) -> Map<String, Value> {
    let mut shared = Map::new();
    for (key, value) in settings {
        if private_setting(key) {
            continue;
        }
        let value = match (key.as_str(), value) {
            ("env", Value::Object(env)) => Value::Object(
                env.iter()
                    .filter(|(name, _)| !private_env(name))
                    .map(|(n, v)| (n.clone(), v.clone()))
                    .collect(),
            ),
            ("headers", Value::Object(headers)) if server => Value::Object(
                headers
                    .iter()
                    .filter(|(name, _)| {
                        SHARED_HEADERS.contains(&name.to_ascii_lowercase().as_str())
                    })
                    .map(|(n, v)| (n.clone(), v.clone()))
                    .collect(),
            ),
            // Not a table as it should be: left out rather than copied with what it may hold.
            ("mcpServers", Value::Object(servers)) => Value::Object(
                servers
                    .iter()
                    .filter_map(|(name, one)| {
                        let one = without_private(one.as_object()?, true);
                        Some((name.clone(), Value::Object(one)))
                    })
                    .collect(),
            ),
            ("env" | "mcpServers", _) => continue,
            ("headers", _) if server => continue,
            _ => value.clone(),
        };
        shared.insert(key.clone(), value);
    }
    shared
}

/// The part of `.claude.json` that is shared.
fn shared_state(state: &Map<String, Value>) -> Map<String, Value> {
    let chosen = |from: &Map<String, Value>, keys: &[&str]| {
        let found = keys
            .iter()
            .filter_map(|key| Some(((*key).to_owned(), from.get(*key)?.clone())));
        without_private(&found.collect(), false)
    };
    let mut shared = chosen(state, &SHARED_STATE);
    if let Some(projects) = state.get("projects").and_then(Value::as_object) {
        let projects: Map<String, Value> = projects
            .iter()
            .filter_map(|(path, entry)| {
                let entry = chosen(entry.as_object()?, &SHARED_PROJECT);
                (!entry.is_empty()).then(|| (path.clone(), Value::Object(entry)))
            })
            .collect();
        shared.insert("projects".to_owned(), Value::Object(projects));
    }
    if state.get("hasCompletedOnboarding") == Some(&Value::Bool(true)) {
        shared.insert("hasCompletedOnboarding".to_owned(), Value::Bool(true));
    }
    shared
}

/// The entries that are copied one by one: the keys, those of a table one level down, and those of the table
/// `deep` two levels down.
fn entries(value: &Map<String, Value>, deep: &str) -> BTreeMap<Vec<String>, Value> {
    let mut found = BTreeMap::new();
    for (key, value) in value {
        let Value::Object(table) = value else {
            found.insert(vec![key.clone()], value.clone());
            continue;
        };
        for (child, value) in table {
            match value {
                Value::Object(inner) if key == deep => {
                    for (name, value) in inner {
                        let path = vec![key.clone(), child.clone(), name.clone()];
                        found.insert(path, value.clone());
                    }
                }
                _ => {
                    found.insert(vec![key.clone(), child.clone()], value.clone());
                }
            }
        }
    }
    found
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut said, byte| {
            let _ = write!(said, "{byte:02x}");
            said
        })
}

type Record = BTreeMap<String, String>;

fn read_record(file: &Path) -> Option<Record> {
    serde_json::from_str(&fs::read_to_string(file).ok()?).ok()
}

/// The paths to copy or remove, and the record of this copy. Without a record only what the account lacks is due.
fn due(
    now: &BTreeMap<Vec<String>, Value>,
    last: Option<&Record>,
    has: impl Fn(&[String]) -> bool,
) -> (Vec<Vec<String>>, Record) {
    let name = |path: &[String]| Value::from(path.to_vec()).to_string();
    let record: Record = now
        .iter()
        .map(|(path, value)| (name(path), digest(value.to_string().as_bytes())))
        .collect();
    let mut paths: BTreeSet<Vec<String>> = now.keys().cloned().collect();
    // What was copied and is gone from the usual settings.
    let gone = last.into_iter().flatten();
    paths.extend(gone.filter_map(|(key, _)| serde_json::from_str::<Vec<String>>(key).ok()));
    paths.retain(|path| {
        let key = name(path);
        last.map_or_else(|| !has(path), |last| last.get(&key) != record.get(&key))
    });
    (paths.into_iter().collect(), record)
}

fn get<'a>(map: &'a Map<String, Value>, path: &[String]) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    let value = map.get(first)?;
    if rest.is_empty() {
        Some(value)
    } else {
        get(value.as_object()?, rest)
    }
}

/// Set or remove the value at `path`; where something else than a table is on the way, nothing changes.
fn put(map: &mut Map<String, Value>, path: &[String], value: Option<&Value>) {
    let Some((first, rest)) = path.split_first() else {
        return;
    };
    if rest.is_empty() {
        match value {
            Some(value) => map.insert(first.clone(), value.clone()),
            None => map.remove(first),
        };
        return;
    }
    if value.is_none() && !map.contains_key(first) {
        return;
    }
    let below = map
        .entry(first.clone())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(below) = below.as_object_mut() else {
        return;
    };
    put(below, rest, value);
    if value.is_none() && below.is_empty() {
        map.remove(first);
    }
}

/// The text of a file, none when it is not there. What is not a file is an error: reading a pipe would wait.
fn text(file: &Path) -> Result<Option<String>, String> {
    let said = |error: &dyn std::fmt::Display| format!("{}: {error}", file.display());
    match fs::metadata(file) {
        Ok(found) if found.is_file() => fs::read_to_string(file).map(Some).map_err(|e| said(&e)),
        Ok(_) => Err(said(&"not a file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(said(&error)),
    }
}

fn object(file: &Path) -> Result<Option<Map<String, Value>>, String> {
    let Some(text) = text(file)? else {
        return Ok(None);
    };
    serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(&text))
        .map(Some)
        .map_err(|error| format!("{}: {error}", file.display()))
}

/// Put `bytes` in the place of `target` at once. A link is the account's own and stays.
fn write(target: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let mode = match target.symlink_metadata() {
        Ok(found) if found.is_symlink() => return Ok(()),
        Ok(found) => found.permissions().mode() & 0o777,
        Err(_) => mode,
    };
    let mut staged = target.as_os_str().to_owned();
    staged.push(format!(".orcxide-share-{}.tmp", std::process::id()));
    let staged = Path::new(&staged);
    let _ = fs::remove_file(staged);
    let done = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(staged)
        .and_then(|mut file| {
            file.set_permissions(fs::Permissions::from_mode(mode))?;
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(staged, target));
    if done.is_err() {
        let _ = fs::remove_file(staged);
    }
    done
}

fn keep_record(file: &Path, record: &Record, warnings: &mut Vec<String>) {
    let text = serde_json::to_string(record).unwrap_or_default();
    warn(warnings, file, write(file, text.as_bytes(), 0o600));
}

/// Copy what is due of `shared` into the JSON file `target`.
fn sync_json(
    shared: &Map<String, Value>,
    target: &Path,
    record: &Path,
    warnings: &mut Vec<String>,
) {
    // A link is the account's own.
    if target.is_symlink() {
        return;
    }
    let found = match object(target) {
        Ok(found) => found,
        // One that cannot be read as it is stays as it is.
        Err(error) => return warnings.push(error),
    };
    // A file that is gone is made anew, whole.
    let last = found.as_ref().and_then(|_| read_record(record));
    let mut account = found.clone().unwrap_or_default();
    let now = entries(shared, "projects");
    let (paths, next) = due(&now, last.as_ref(), |path| get(&account, path).is_some());
    for path in paths {
        let own = get(&account, &path);
        // A trust that was given in the account stays given.
        let trusted = path.last().is_some_and(|k| k == TRUSTED) && own == Some(&Value::Bool(true));
        // A server with keys of its own is another one, however it is named.
        let private = path.iter().rev().nth(1).is_some_and(|k| k == "mcpServers")
            && own
                .and_then(Value::as_object)
                .is_some_and(|own| without_private(own, true) != *own);
        if !trusted && !private {
            put(&mut account, &path, now.get(&path));
        }
    }
    if found.as_ref() != Some(&account) && !(found.is_none() && account.is_empty()) {
        let text = serde_json::to_string_pretty(&account).unwrap_or_default();
        if let Err(error) = write(target, format!("{text}\n").as_bytes(), 0o600) {
            return warnings.push(format!("{}: {error}", target.display()));
        }
    }
    keep_record(record, &next, warnings);
}

pub(super) fn claude(own: &Path, system: &SystemHomes, records: &Path, warnings: &mut Vec<String>) {
    for name in SETTINGS_FILES {
        match object(&system.claude.join(name)) {
            Ok(Some(found)) => {
                let shared = without_private(&found, false);
                sync_json(&shared, &own.join(name), &records.join(name), warnings);
            }
            Ok(None) => {}
            Err(error) => warnings.push(error),
        }
    }
    match object(&system.claude_state) {
        Ok(Some(found)) => {
            let legacy = own.join(".config.json");
            let target = if legacy.is_file() {
                legacy
            } else {
                own.join(".claude.json")
            };
            // The lock Claude Code takes: it may be running in the account.
            match crate::folder_trust::Lock::take(&target) {
                Ok(_lock) => {
                    let shared = shared_state(&found);
                    sync_json(&shared, &target, &records.join("state.json"), warnings);
                }
                Err(error) => warnings.push(error),
            }
        }
        Ok(None) => {}
        Err(error) => warnings.push(error),
    }
    claude_entries(own, system, records, warnings);
}

/// Whether a file or folder of `~/.claude` is not for sharing: state, history, or a saved copy of something.
fn unshared(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let listed = |list: &[&str]| list.contains(&lower.as_str());
    lower.starts_with('.')
        || lower.starts_with("daemon")
        || lower.starts_with("agent-memory")
        || listed(&CLAUDE_STATE)
        || listed(&CLAUDE_HISTORY)
        || listed(&PRIVATE_FILES)
        || listed(&SETTINGS_FILES)
        || lower == PROMPTS
        || lower.ends_with('~')
        || [".bak", ".backup", ".orig", ".old", ".tmp", " copy"]
            .iter()
            .any(|mark| lower.contains(mark))
}

/// Skills, commands, plugins, memory and the rest: folders are linked and files copied.
fn claude_entries(own: &Path, system: &SystemHomes, records: &Path, warnings: &mut Vec<String>) {
    let mut names: BTreeSet<String> = fs::read_dir(&system.claude)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !unshared(name))
        .collect();
    // Its links can outlive the folder of the user.
    names.insert("skills".to_owned());
    let record_file = records.join("files.json");
    let mut record = read_record(&record_file).unwrap_or_default();
    for name in names {
        let source = system.claude.join(&name);
        let target = own.join(&name);
        if name == "skills" {
            skills(&source, &target, warnings);
        } else if source.is_dir() {
            warn(warnings, &target, link(&target, &source));
        } else if source.is_file() && !leads_to_private(&source) {
            let import = name == "CLAUDE.md" && system.usual_claude;
            let contents = if import {
                Ok(b"@~/.claude/CLAUDE.md\n".to_vec())
            } else {
                fs::read(&source)
            };
            let mode = source
                .metadata()
                .map_or(0o600, |found| found.permissions().mode() & 0o777);
            let copied = contents.and_then(|c| copy(&c, &target, mode, &name, &mut record));
            warn(warnings, &target, copied);
        }
    }
    keep_record(&record_file, &record, warnings);
}

/// Whether a file of any name is a link to a sign-in or to the settings.
fn leads_to_private(file: &Path) -> bool {
    fs::canonicalize(file).is_ok_and(|to| {
        let name = to.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        PRIVATE_FILES.contains(&name) || SETTINGS_FILES.contains(&name)
    })
}

/// Copy a file, unless the account has one of its own: one that differs from what was copied last.
fn copy(
    contents: &[u8],
    target: &Path,
    mode: u32,
    name: &str,
    record: &mut Record,
) -> io::Result<()> {
    let now = digest(contents);
    match target.symlink_metadata() {
        Ok(found) if !found.is_file() => return Ok(()),
        Ok(_) => {
            let own = digest(&fs::read(target)?);
            if own != now && record.get(name) != Some(&own) {
                return Ok(());
            }
            if own != now {
                write(target, contents, mode)?;
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => write(target, contents, mode)?,
        Err(error) => return Err(error),
    }
    record.insert(name.to_owned(), now);
    Ok(())
}

/// The agent keeps entries of its own in the folder of skills, so a filled one gets the skills linked one by one.
fn skills(source: &Path, target: &Path, warnings: &mut Vec<String>) {
    if holds_nothing(target) {
        if source.is_dir() {
            warn(warnings, target, link(target, source));
        }
        return;
    }
    if !target.symlink_metadata().is_ok_and(|found| found.is_dir()) {
        return;
    }
    let reserved = |name: &str| name == "synced" || name.starts_with('.');
    // The links of skills that the user removed since.
    for entry in fs::read_dir(target).into_iter().flatten().flatten() {
        let path = entry.path();
        let skill = source.join(entry.file_name());
        if fs::read_link(&path).is_ok_and(|to| to == skill) && !skill.exists() {
            warn(warnings, &path, fs::remove_file(&path));
        }
    }
    for entry in fs::read_dir(source).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let path = target.join(&name);
        let taken = path.symlink_metadata().is_ok();
        if !taken && !reserved(&name.to_string_lossy()) && entry.path().is_dir() {
            warn(warnings, &path, symlink(entry.path(), &path));
        }
    }
}

fn document(file: &Path) -> Result<Option<(String, DocumentMut)>, String> {
    let Some(text) = text(file)? else {
        return Ok(None);
    };
    let document = text
        .parse()
        .map_err(|error| format!("{}: {error}", file.display()))?;
    Ok(Some((text, document)))
}

/// What belongs to an account of Codex: where its databases are, and how it signs in.
const CODEX_OWN_KEYS: [&str; 4] = [
    "sqlite_home",
    "cli_auth_credentials_store",
    "forced_chatgpt_workspace_id",
    "forced_login_method",
];

fn values(text: &str) -> Map<String, Value> {
    toml::from_str::<toml::Table>(text)
        .ok()
        .and_then(|table| serde_json::to_value(table).ok())
        .and_then(|value| match value {
            Value::Object(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default()
}

fn item<'a>(table: &'a dyn TableLike, path: &[String]) -> Option<&'a Item> {
    let (first, rest) = path.split_first()?;
    let found = table.get(first)?;
    if rest.is_empty() {
        Some(found)
    } else {
        item(found.as_table_like()?, rest)
    }
}

/// Set or remove the item at `path`; where something else than a table is on the way, nothing changes.
fn put_item(table: &mut dyn TableLike, path: &[String], value: Option<&Item>) {
    let Some((first, rest)) = path.split_first() else {
        return;
    };
    if rest.is_empty() {
        match value {
            Some(value) => {
                let mut value = value.clone();
                if let Item::Table(found) = &mut value {
                    // Its place is that of the other file.
                    found.set_position(None);
                }
                table.insert(first, value);
            }
            None => {
                table.remove(first);
            }
        }
        return;
    }
    if !table.contains_key(first) {
        if value.is_none() {
            return;
        }
        let mut made = Table::new();
        made.set_implicit(true);
        table.insert(first, Item::Table(made));
    }
    let Some(below) = table.get_mut(first).and_then(Item::as_table_like_mut) else {
        return;
    };
    put_item(below, rest, value);
    if value.is_none() && below.is_empty() {
        table.remove(first);
    }
}

/// Copy what is due of `config.toml`.
fn codex_config(own: &Path, system: &Path, record: &Path, warnings: &mut Vec<String>) {
    let source = match document(&system.join("config.toml")) {
        // One that is empty may not be downloaded yet.
        Ok(Some((text, document))) if !text.trim().is_empty() => (text, document),
        Ok(_) => return,
        Err(error) => return warnings.push(error),
    };
    let target = own.join("config.toml");
    if target.is_symlink() {
        return;
    }
    let found = match document(&target) {
        Ok(found) => found,
        Err(error) => return warnings.push(error),
    };
    let last = found.as_ref().and_then(|_| read_record(record));
    let (before, mut account) = found.unwrap_or_default();
    let mut shared = values(&source.0);
    shared.retain(|key, _| !CODEX_OWN_KEYS.contains(&key.as_str()));
    let now = entries(&shared, "hooks");
    let (paths, next) = due(&now, last.as_ref(), |path| {
        item(account.as_table(), path).is_some()
    });
    for path in paths {
        let value = now
            .contains_key(&path)
            .then(|| item(source.1.as_table(), &path))
            .flatten();
        put_item(account.as_table_mut(), &path, value);
    }
    let after = account.to_string();
    if after != before
        && let Err(error) = write(&target, after.as_bytes(), 0o600)
    {
        return warnings.push(format!("{}: {error}", target.display()));
    }
    keep_record(record, &next, warnings);
}

/// Instructions, skills, prompts, rules and themes of `~/.codex`.
pub(super) fn codex(own: &Path, system: &Path, records: &Path, warnings: &mut Vec<String>) {
    codex_config(own, system, &records.join("config.toml"), warnings);
    let record_file = records.join("files.json");
    let mut record = read_record(&record_file).unwrap_or_default();
    let instructions = system.join("AGENTS.md");
    if instructions.is_file() {
        let target = own.join("AGENTS.md");
        let copied = fs::read(&instructions)
            .and_then(|c| copy(&c, &target, 0o600, "AGENTS.md", &mut record));
        warn(warnings, &target, copied);
    }
    skills(&system.join("skills"), &own.join("skills"), warnings);
    for name in ["prompts", "themes"] {
        if system.join(name).is_dir() {
            warn(
                warnings,
                &own.join(name),
                link(&own.join(name), &system.join(name)),
            );
        }
    }
    // Codex writes what was approved into `default.rules`, so each account has its rules and copies of the user's.
    let rules = own.join("rules");
    for entry in fs::read_dir(system.join("rules"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if Path::new(&name).extension() != Some("rules".as_ref())
            || !entry.file_type().is_ok_and(|kind| kind.is_file())
        {
            continue;
        }
        // A folder that is a link is shared already, or the user's own.
        if rules.is_symlink() {
            break;
        }
        let target = rules.join(format!("_orcxide-global-{name}"));
        let copied = fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&rules)
            .and_then(|()| fs::read(entry.path()))
            .and_then(|c| copy(&c, &target, 0o600, &format!("rules/{name}"), &mut record));
        warn(warnings, &target, copied);
    }
    keep_record(&record_file, &record, warnings);
}

/// Point the account at the databases of the usual folder, or take that back.
pub(super) fn sqlite_home(own: &Path, system: &Path, on: bool, warnings: &mut Vec<String>) {
    let target = own.join("config.toml");
    let mut account = match document(&target) {
        Ok(found) => found.map_or_default(|(_, document)| document),
        Err(error) => return warnings.push(error),
    };
    let set = account.get("sqlite_home").and_then(Item::as_str);
    let ours = set == system.to_str();
    if on && set.is_none() {
        account["sqlite_home"] = toml_edit::value(system.to_string_lossy().as_ref());
    } else if !on && ours {
        account.remove("sqlite_home");
    } else {
        return;
    }
    warn(
        warnings,
        &target,
        write(&target, account.to_string().as_bytes(), 0o600),
    );
}
