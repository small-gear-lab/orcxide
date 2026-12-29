// The custom commands of Claude Code, named by their place in the folders of commands, follow Orca
// (https://github.com/stablyai/orca), commit 2f15851a3:
//   src/main/claude/command-catalog/claude-command-folder-scan.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The commands and skills that a project and the plugins of Claude Code add to `/`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::skills::{Reader, front_matter, read};

/// Bounds of what is looked at, as in Orca.
const DEEPEST: usize = 24;
const MOST_ENTRIES: usize = 1_000;
const LARGEST_FILE: u64 = 256 * 1024;

/// A command of the user, of a project or of a plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomCommand {
    /// What is typed after `/`.
    pub name: String,
    pub description: String,
}

/// The Markdown files under `directory`, links left alone.
fn markdown(directory: &Path, depth: usize, left: &mut usize, found: &mut Vec<PathBuf>) {
    if depth > DEEPEST {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().take(*left).collect();
    *left -= entries.len();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            markdown(&path, depth + 1, left, found);
        } else if kind.is_file() && path.extension().is_some_and(|e| e == "md") {
            found.push(path);
        }
    }
}

fn description(file: &Path) -> String {
    if fs::metadata(file).map_or(true, |m| m.len() > LARGEST_FILE) {
        return String::new();
    }
    fs::read_to_string(file).map_or_else(|_| String::new(), |text| command_description(&text))
}

/// What a command says it is for: its front matter, or else its first words.
#[must_use]
pub fn command_description(text: &str) -> String {
    let (_, described) = front_matter(text);
    if !described.is_empty() {
        return described;
    }
    let mut lines = text.lines();
    if text.starts_with("---") {
        lines.next();
        for line in lines.by_ref() {
            if line == "---" {
                break;
            }
        }
    }
    lines
        .map(|line| line.trim().trim_start_matches('#').trim_start())
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .chars()
        .take(200)
        .collect()
}

/// What is typed for the command in the file at `relative` of a folder of commands, when it can be typed.
#[must_use]
pub fn command_name(relative: &Path, plugin: Option<&str>) -> Option<String> {
    let mut name = relative
        .with_extension("")
        .iter()
        .map(|part| part.to_string_lossy())
        .collect::<Vec<_>>()
        .join(":");
    if let Some(plugin) = plugin {
        name = format!("{plugin}:{name}");
    }
    (!name.contains(char::is_whitespace)).then_some(name)
}

/// The commands in the folder `directory`, under `plugin:` when a plugin holds them. A command that is named
/// already stays.
fn commands_in(
    directory: &Path,
    plugin: Option<&str>,
    left: &mut usize,
    found: &mut BTreeMap<String, String>,
) {
    let mut files = Vec::new();
    markdown(directory, 0, left, &mut files);
    for file in files {
        let Ok(relative) = file.strip_prefix(directory) else {
            continue;
        };
        let Some(name) = command_name(relative, plugin) else {
            continue;
        };
        found.entry(name).or_insert_with(|| description(&file));
    }
}

fn settings(text: &[u8], enabled: &mut BTreeMap<String, bool>) {
    let Ok(said) = serde_json::from_slice::<Value>(text) else {
        return;
    };
    if let Some(plugins) = said.get("enabledPlugins").and_then(Value::as_object) {
        for (plugin, on) in plugins {
            enabled.insert(plugin.clone(), on.as_bool() != Some(false));
        }
    }
}

/// The plugins that are on for `project`: their names and where they are installed.
fn plugins(claude: &Path, project: Option<&Path>) -> Vec<(String, PathBuf)> {
    let read = |file: PathBuf| fs::read(file).unwrap_or_default();
    let mut said = vec![read(claude.join("settings.json"))];
    if let Some(project) = project {
        said.push(read(project.join(".claude/settings.json")));
        said.push(read(project.join(".claude/settings.local.json")));
    }
    let installed = read(claude.join("plugins/installed_plugins.json"));
    plugins_in(&installed, &said, project)
}

/// The plugins that are on, from the text of `installed_plugins.json` and of the files of settings, those of the user
/// before those of `project`.
#[must_use]
pub fn plugins_in(
    installed: &[u8],
    said: &[Vec<u8>],
    project: Option<&Path>,
) -> Vec<(String, PathBuf)> {
    let Ok(installed) = serde_json::from_slice::<Value>(installed) else {
        return Vec::new();
    };
    // Each file has the word over the one before.
    let mut enabled = BTreeMap::new();
    for text in said {
        settings(text, &mut enabled);
    }
    let Some(listed) = installed.get("plugins").and_then(Value::as_object) else {
        return Vec::new();
    };
    listed
        .iter()
        .filter(|(key, _)| enabled.get(key.as_str()) == Some(&true))
        .filter_map(|(key, installs)| {
            let here = installs.as_array()?.iter().find(|install| {
                // One installed for a project is of that project alone.
                install
                    .get("projectPath")
                    .and_then(Value::as_str)
                    .is_none_or(|of| project.is_some_and(|p| p.starts_with(of)))
            })?;
            let path = PathBuf::from(here.get("installPath")?.as_str()?);
            let name = key.split_once('@').map_or(key.as_str(), |(name, _)| name);
            Some((name.to_owned(), path))
        })
        .collect()
}

/// The commands that Claude Code finds beside its built-in ones in `project`.
///
/// Those of the project, then of the user, whose Claude Code keeps its own in `claude`, then the commands and skills of
/// the plugins that are on.
#[must_use]
pub fn custom_commands(claude: &Path, project: Option<&Path>) -> Vec<CustomCommand> {
    let mut found = BTreeMap::new();
    let mut left = MOST_ENTRIES;
    if let Some(project) = project {
        commands_in(
            &project.join(".claude/commands"),
            None,
            &mut left,
            &mut found,
        );
    }
    commands_in(&claude.join("commands"), None, &mut left, &mut found);
    for (plugin, path) in plugins(claude, project) {
        commands_in(&path.join("commands"), Some(&plugin), &mut left, &mut found);
        let mut skills = Vec::new();
        read(&path.join("skills"), Reader::Claude, false, &mut skills);
        for skill in skills {
            found
                .entry(format!("{plugin}:{}", skill.name))
                .or_insert(skill.description);
        }
    }
    found
        .into_iter()
        .map(|(name, description)| CustomCommand { name, description })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::custom_commands;

    #[test]
    fn commands_of_the_project_the_user_and_the_plugins_are_named() {
        let root =
            std::env::temp_dir().join(format!("orcxide-custom-commands-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().expect("parent")).expect("created");
            fs::write(path, text).expect("written");
        };
        write("project/.claude/commands/git/ship.md", "Ship it\n");
        write("home/commands/git/ship.md", "shadowed");
        write(
            "home/commands/note.md",
            "---\ndescription: Take a note\n---\nbody",
        );
        let at = |name: &str| root.join(name).display().to_string();
        write(
            "home/plugins/installed_plugins.json",
            &format!(
                r#"{{"version":2,"plugins":{{"kit@m":[{{"installPath":"{}"}}],"off@m":[{{"installPath":"{}"}}]}}}}"#,
                at("kit"),
                at("off")
            ),
        );
        write(
            "home/settings.json",
            r#"{"enabledPlugins":{"kit@m":true,"off@m":false}}"#,
        );
        write("kit/commands/run.md", "# Run\n");
        write(
            "kit/skills/look/SKILL.md",
            "---\nname: look\ndescription: Look\n---\n",
        );
        write("off/commands/no.md", "no");
        let found = custom_commands(&root.join("home"), Some(&root.join("project")));
        let found: Vec<(&str, &str)> = found
            .iter()
            .map(|c| (c.name.as_str(), c.description.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                ("git:ship", "Ship it"),
                ("kit:look", "Look"),
                ("kit:run", "Run"),
                ("note", "Take a note"),
            ]
        );
        fs::remove_dir_all(root).expect("removed");
    }
}
