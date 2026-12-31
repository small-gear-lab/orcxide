// Which plugins of Claude Code and Antigravity are loaded, and so which of their folders hold skills, follow Orca
// (https://github.com/stablyai/orca), commit 219953a35:
//   src/main/skills/discovery/plugin-skill-sources.ts
//   src/main/skills/discovery/claude-plugin-skill-sources.ts
//   src/main/skills/discovery/antigravity-plugin-skill-sources.ts
//   src/main/skills/discovery/plugin-skill-metadata.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The folders of skills of the plugins that agents load.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::setup_imports::without_comments;
use crate::skills::{SkillSource, SourceKind};

/// The largest metadata file of Claude Code that is read, and of those of Antigravity.
const METADATA_MAX: u64 = 4 * 1024 * 1024;
const CONFIG_MAX: u64 = 64 * 1024;
const MANIFEST_MAX: u64 = 4 * 1024;
/// The most plugins of Antigravity that are looked at.
const ANTIGRAVITY_MAX: usize = 64;

/// Where `agy` looks for the manifest of a plugin; the first that is there counts.
const ANTIGRAVITY_MANIFESTS: [&str; 3] = [
    ".antigravity-plugin/plugin.json",
    ".gemini-plugin/plugin.json",
    "plugin.json",
];

fn read(file: &Path, most: u64) -> Option<String> {
    let meta = fs::metadata(file).ok()?;
    if !meta.is_file() || meta.len() > most {
        return None;
    }
    fs::read_to_string(file).ok()
}

/// The object of `text`, which can have comments, commas after the last item and a byte order mark.
fn object(text: Option<String>) -> Option<serde_json::Map<String, Value>> {
    let text = text?;
    let plain = without_comments(text.trim_start_matches('\u{feff}'))?;
    match serde_json::from_str(&plain).ok()? {
        Value::Object(object) => Some(object),
        _ => None,
    }
}

/// A name that can be shown: without what steers the text around it, and not endless.
fn label(name: &str) -> String {
    let safe: String = name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(80)
        .collect();
    if safe.is_empty() {
        "plugin".to_owned()
    } else {
        safe
    }
}

/// The main checkout of the repository whose linked worktree `directory` is; Claude Code keeps the installs of a
/// project there.
fn main_checkout(directory: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(directory.join(".git")).ok()?;
    let own = directory.join(text.strip_prefix("gitdir:")?.trim());
    let common = fs::read_to_string(own.join("commondir")).ok()?;
    let common = fs::canonicalize(own.join(common.trim())).ok()?;
    (common.file_name()? == ".git")
        .then(|| common.parent().map(Path::to_owned))
        .flatten()
        .filter(|main| main != directory)
}

/// One install of a plugin of Claude Code.
struct Install {
    /// 2 for `local`, 1 for `project`, 0 for `user`.
    priority: u8,
    path: PathBuf,
    project: Option<PathBuf>,
    updated: Option<jiff::Timestamp>,
}

fn install(value: &Value) -> Option<Install> {
    let priority = match value.get("scope")?.as_str()? {
        "user" => 0,
        "project" => 1,
        "local" => 2,
        _ => return None,
    };
    let text = |key: &str| value.get(key).and_then(Value::as_str);
    Some(Install {
        priority,
        path: text("installPath")?.into(),
        project: text("projectPath").map(PathBuf::from),
        updated: text("lastUpdated")
            .or_else(|| text("installedAt"))
            .and_then(|time| time.parse().ok()),
    })
}

/// The install of those of a plugin that counts in `directory`: one of the nearest scope, deepest project and latest
/// time.
fn active(installs: impl Iterator<Item = Install>, directory: Option<&Path>) -> Option<Install> {
    installs
        .filter(|install| {
            let applies =
                install.priority == 0
                    || (install.project.as_deref()).zip(directory).is_some_and(
                        |(project, here)| project.is_absolute() && here.starts_with(project),
                    );
            install.path.is_absolute() && applies
        })
        .min_by_key(|install| {
            let project = install.project.as_deref();
            let deep = project.map_or(0, |project| project.as_os_str().len());
            (
                Reverse(install.priority),
                Reverse(deep),
                Reverse(install.updated),
            )
        })
}

/// The folders of skills of the plugins that Claude Code loads in `project`, whose configuration is in `config`.
fn claude(config: &Path, project: Option<&Path>) -> Vec<SkillSource> {
    let installed = object(read(
        &config.join("plugins/installed_plugins.json"),
        METADATA_MAX,
    ));
    let Some(installed) = installed
        .as_ref()
        .and_then(|all| all.get("plugins")?.as_object())
    else {
        return Vec::new();
    };
    let main = project.and_then(main_checkout);
    // The user's, then the project's, then the local ones; a worktree's main checkout has the last word.
    let mut settings = vec![config.join("settings.json")];
    if let Some(project) = project {
        settings.push(project.join(".claude/settings.json"));
        settings.push(project.join(".claude/settings.local.json"));
    }
    if let Some(main) = &main {
        settings.push(main.join(".claude/settings.local.json"));
    }
    let mut enabled = BTreeMap::new();
    for file in settings {
        let settings = object(read(&file, METADATA_MAX)).unwrap_or_default();
        let chosen = settings.get("enabledPlugins").and_then(Value::as_object);
        for (plugin, on) in chosen.into_iter().flatten() {
            if let Some(on) = on.as_bool() {
                enabled.insert(plugin.clone(), on);
            }
        }
    }
    let mut sources: Vec<SkillSource> = Vec::new();
    // By name: the order of the file is kept by some builds of the JSON reader and not by others.
    let installed: BTreeMap<&String, &Value> = installed.iter().collect();
    for (plugin, installs) in installed {
        let Some(installs) = installs.as_array() else {
            continue;
        };
        if enabled.get(plugin) != Some(&true) {
            continue;
        }
        let all = || installs.iter().filter_map(install);
        let found = active(all(), project).or_else(|| {
            let main = main.as_deref()?;
            let of_main = all().filter(|install| install.project.as_deref() == Some(main));
            active(of_main, Some(main))
        });
        let Some(found) = found else {
            continue;
        };
        let path = found.path.join("skills");
        if sources.iter().any(|source| source.path == path) {
            continue;
        }
        let name = plugin.split('@').next().unwrap_or_default();
        let said = format!("Claude plugin {}", label(name));
        sources.push(SkillSource::new(said, path, SourceKind::Plugin, "claude"));
    }
    sources
}

/// The folders of skills of the plugins that `agy` loads from `~/.gemini/config/plugins` of `home`.
fn antigravity(home: &Path) -> Vec<SkillSource> {
    let config = home.join(".gemini/config");
    let Ok(entries) = fs::read_dir(config.join("plugins")) else {
        return Vec::new();
    };
    let mut folders: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    let chosen = object(read(&config.join("config.json"), CONFIG_MAX)).unwrap_or_default();
    folders
        .into_iter()
        .take(ANTIGRAVITY_MAX)
        .filter_map(|folder| {
            let name = folder.file_name()?.to_string_lossy().into_owned();
            // The configuration wins; else a manifest that says `disabled` keeps one off.
            let on = chosen
                .get("plugins")
                .and_then(|plugins| plugins.get(&name)?.get("enabled")?.as_bool());
            if on == Some(false) {
                return None;
            }
            let manifest = ANTIGRAVITY_MANIFESTS
                .iter()
                .map(|file| folder.join(file))
                .find(|file| file.exists())?;
            let manifest = object(read(&manifest, MANIFEST_MAX))?;
            let off = match manifest.get("disabled") {
                None | Some(Value::Null) => false,
                Some(value) => value.as_bool()?,
            };
            if off && on != Some(true) {
                return None;
            }
            let said = format!("Antigravity plugin {}", label(&name));
            let path = folder.join("skills");
            Some(SkillSource::new(
                said,
                path,
                SourceKind::Plugin,
                "antigravity",
            ))
        })
        .collect()
}

/// The folders of skills of the plugins of the user of `home`, with `claude_config` for Claude Code, in the
/// repository or folder at `project`.
pub fn sources(claude_config: &Path, home: &Path, project: Option<&Path>) -> Vec<SkillSource> {
    let mut all = claude(claude_config, project);
    all.extend(antigravity(home));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_plugins_that_are_loaded_give_their_folders() {
        let root =
            std::env::temp_dir().join(format!("orcxide-pluginskills-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let write = |file: &str, text: &str| {
            let file = root.join(file);
            fs::create_dir_all(file.parent().expect("parent")).expect("directory");
            fs::write(file, text).expect("write");
        };
        let at = |path: &str| root.join(path).display().to_string();
        let installed = serde_json::json!({"plugins": {
            "on@m": [
                {"scope": "user", "installPath": at("old"), "installedAt": "2026-01-01T00:00:00Z"},
                {"scope": "user", "installPath": at("new"), "lastUpdated": "2026-02-01T00:00:00Z"},
                {"scope": "project", "installPath": at("there"), "projectPath": at("elsewhere")},
            ],
            "off@m": [{"scope": "user", "installPath": at("off")}],
            "here@m": [{"scope": "local", "installPath": at("here"), "projectPath": at("repo")}],
        }});
        write(
            "claude/plugins/installed_plugins.json",
            &installed.to_string(),
        );
        write(
            "claude/settings.json",
            r#"{"enabledPlugins": {"on@m": true, "off@m": true, "here@m": true}}"#,
        );
        write(
            "repo/.claude/settings.json",
            r#"{"enabledPlugins": {"off@m": false}}"#,
        );
        write(
            ".gemini/config/plugins/a/plugin.json",
            "// c\n{\"name\": \"a\",}",
        );
        write(
            ".gemini/config/plugins/b/.gemini-plugin/plugin.json",
            "{\"disabled\": true}",
        );
        write(
            ".gemini/config/plugins/c/plugin.json",
            "{\"disabled\": true}",
        );
        write(".gemini/config/plugins/d/readme", "no manifest");
        write(
            ".gemini/config/config.json",
            r#"{"plugins": {"c": {"enabled": true}}}"#,
        );
        let found: Vec<(String, PathBuf)> =
            sources(&root.join("claude"), &root, Some(&root.join("repo")))
                .into_iter()
                .map(|source| (source.label, source.path))
                .collect();
        let source = |label: &str, path: &str| (label.to_owned(), root.join(path));
        assert_eq!(
            found,
            [
                source("Claude plugin here", "here/skills"),
                source("Claude plugin on", "new/skills"),
                source("Antigravity plugin a", ".gemini/config/plugins/a/skills"),
                source("Antigravity plugin c", ".gemini/config/plugins/c/skills"),
            ]
        );
        fs::remove_dir_all(&root).expect("remove");
    }
}
