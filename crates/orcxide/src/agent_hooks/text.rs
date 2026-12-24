// The ways the TOML and YAML files of the agents are edited follow Orca (https://github.com/stablyai/orca), commit
// 5958ef38f8c1:
//   src/main/kimi/kimi-hook-config-toml.ts
//   src/main/jcode/hook-config.ts
//   src/main/dsh/dsh-home-patch.ts
//   src/main/hermes/hermes-config-source-edits.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Editing the TOML and YAML files of the agents as text, so that all else in them stays as the user wrote it.

use std::path::Path;

use serde_json::Value;

use super::json::is_ours;

const START: &str = "# >>> orcxide hooks (managed by orcxide) >>>";
const END: &str = "# <<< orcxide hooks <<<";

/// The text without the lines between the markers, and those lines.
fn cut(text: &str) -> Result<(String, Option<String>), String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let at = |marker: &str| lines.iter().position(|line| line.trim() == marker);
    match (at(START), at(END)) {
        (None, None) => Ok((text.to_owned(), None)),
        (Some(start), Some(end)) if start < end => {
            let mut rest = lines[..start].concat();
            rest.push_str(&lines[end + 1..].concat());
            Ok((rest, Some(lines[start + 1..end].concat())))
        }
        _ => Err("the lines that mark the hooks of orcxide are damaged".to_owned()),
    }
}

/// `text` with `block` between the markers at its end.
fn append(mut text: String, block: &str) -> String {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    format!("{text}{START}\n{block}{END}\n")
}

/// Put `tables` between markers at the end of a TOML file, or take them out.
pub fn toml_block(before: &str, tables: Option<&str>) -> Result<Option<String>, String> {
    let parses = |text: &str| {
        text.parse::<toml::Table>()
            .map(drop)
            .map_err(|error| error.to_string())
    };
    let (rest, old) = cut(before)?;
    if old.as_deref() == tables {
        return Ok(None);
    }
    parses(before)?;
    let new = match tables {
        Some(tables) => append(rest, tables),
        None => rest,
    };
    // As beside `hooks = […]`, which cannot have tables of the same name.
    parses(&new)?;
    Ok(Some(new))
}

/// The hooks of jcode, a command or a list of them for each event under `[hooks]`. Those of the user stay.
pub fn jcode(before: &str, commands: &[(&str, Option<String>)]) -> Result<Option<String>, String> {
    let mut document: toml_edit::DocumentMut = before
        .parse()
        .map_err(|error: toml_edit::TomlError| error.to_string())?;
    let on = commands.iter().any(|(_, command)| command.is_some());
    if !document.contains_key("hooks") {
        if !on {
            return Ok(None);
        }
        document.insert("hooks", toml_edit::table());
    }
    let hooks = document
        .get_mut("hooks")
        .and_then(toml_edit::Item::as_table_like_mut)
        .ok_or("hooks is not a table")?;
    for (event, command) in commands {
        let ours = |value: &toml_edit::Value| value.as_str().is_some_and(is_ours);
        match (hooks.get_mut(event), command) {
            (None, Some(command)) => {
                hooks.insert(event, toml_edit::value(command.as_str()));
            }
            (Some(toml_edit::Item::Value(toml_edit::Value::Array(list))), command) => {
                let there = command
                    .as_deref()
                    .is_some_and(|c| list.iter().any(|v| v.as_str() == Some(c)));
                if !there {
                    list.retain(|value| !ours(value));
                    match command {
                        // After those of the user: jcode runs them in order.
                        Some(command) => list.push(command.as_str()),
                        None if list.is_empty() => {
                            hooks.remove(event);
                        }
                        None => {}
                    }
                }
            }
            // A command of the user in the place of ours stays.
            (Some(toml_edit::Item::Value(value)), command) if ours(value) => match command {
                Some(command) if value.as_str() != Some(command) => {
                    hooks.insert(event, toml_edit::value(command.as_str()));
                }
                Some(_) => {}
                None => {
                    hooks.remove(event);
                }
            },
            _ => {}
        }
    }
    if !on && hooks.is_empty() {
        document.remove("hooks");
    }
    let new = document.to_string();
    Ok((new != before).then_some(new))
}

fn yaml(text: &str) -> Result<Value, String> {
    if text
        .lines()
        .all(|line| line.trim().is_empty() || line.trim().starts_with('#'))
    {
        return Ok(Value::Null);
    }
    serde_saphyr::from_str(text).map_err(|error| error.to_string())
}

/// Put the row that loads the hooks into the patch layer of DSH, or take it out when there is no `managed` file.
pub fn dsh_patch(before: &str, managed: Option<&Path>) -> Result<Option<String>, String> {
    let row = managed.map(|path| {
        let path = path.to_string_lossy().replace('\'', "''");
        format!(
            "- insert:\n    - id: orcxide-agent-hooks\n      name: '@deepseek-ai/dsh-hooks-claude-code'\n      config:\n        configPath: '{path}'\n"
        )
    });
    let (rest, old) = cut(before)?;
    if old == row {
        return Ok(None);
    }
    let Some(row) = row else {
        return Ok(Some(rest));
    };
    // An empty list in brackets cannot have rows below it.
    let rest: String = rest
        .split_inclusive('\n')
        .filter(|line| line.trim() != "[]")
        .collect();
    let new = append(rest, &row);
    match yaml(&new) {
        Ok(Value::Array(_)) => Ok(Some(new)),
        _ => Err("a row cannot be added to this patch file".to_owned()),
    }
}

/// What the configuration of Hermes says apart from whether `name` is enabled.
fn without(mut config: Value, name: &str) -> Value {
    let empty = |value: &Value| match value {
        Value::Null => true,
        Value::Array(list) => list.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    };
    if config.is_null() {
        config = Value::Object(serde_json::Map::new());
    }
    if let Some(plugins) = config.get_mut("plugins").and_then(Value::as_object_mut) {
        if let Some(enabled) = plugins.get_mut("enabled").and_then(Value::as_array_mut) {
            enabled.retain(|entry| entry != name);
        }
        if plugins.get("enabled").is_some_and(empty) {
            plugins.shift_remove("enabled");
        }
    }
    if config.get("plugins").is_some_and(empty)
        && let Some(map) = config.as_object_mut()
    {
        map.shift_remove("plugins");
    }
    config
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The text with `name` in the list `plugins.enabled`, for the ways such a list is usually written.
fn enable(before: &str, name: &str) -> Option<String> {
    let mut lines: Vec<String> = before.lines().map(str::to_owned).collect();
    let code = |line: &str| {
        line.split('#')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_owned()
    };
    let inside = |line: &String| !code(line).trim().is_empty();
    let Some(plugins) = lines
        .iter()
        .position(|line| code(line).starts_with("plugins:"))
    else {
        lines.extend([
            "plugins:".to_owned(),
            "  enabled:".to_owned(),
            format!("    - {name}"),
        ]);
        return Some(lines.join("\n") + "\n");
    };
    if code(&lines[plugins]) != "plugins:" {
        return None;
    }
    let children: Vec<usize> = (plugins + 1..lines.len())
        .filter(|&at| inside(&lines[at]))
        .take_while(|&at| indent(&lines[at]) > 0)
        .collect();
    let child = children.first().map_or(2, |&at| indent(&lines[at]));
    let enabled = children.iter().copied().find(|&at| {
        indent(&lines[at]) == child && code(&lines[at]).trim_start().starts_with("enabled:")
    });
    let Some(enabled) = enabled else {
        let pad = " ".repeat(child);
        lines.insert(plugins + 1, format!("{pad}enabled:"));
        lines.insert(plugins + 2, format!("{pad}  - {name}"));
        return Some(lines.join("\n") + "\n");
    };
    let value = code(&lines[enabled]);
    let value = value.trim_start().trim_start_matches("enabled:").trim();
    if value.is_empty() {
        // Above the first item, as far in as it is.
        let item = (enabled + 1..lines.len())
            .find(|&at| inside(&lines[at]))
            .filter(|&at| lines[at].trim_start().starts_with('-'))
            .map_or(child + 2, |at| indent(&lines[at]));
        lines.insert(enabled + 1, format!("{}- {name}", " ".repeat(item)));
    } else {
        let close = lines[enabled].rfind(']')?;
        let open = lines[enabled][..close].trim_end();
        let comma = if open.ends_with('[') { "" } else { ", " };
        let tail = lines[enabled][close..].to_owned();
        lines[enabled] = format!("{open}{comma}{name}{tail}");
    }
    Some(lines.join("\n") + "\n")
}

/// Enable the plugin `name` in the configuration of Hermes, or take it from the list again. One that the user
/// disabled stays disabled. An edit after which the file would say anything else is not made.
pub fn hermes(before: &str, name: &str, on: bool) -> Result<Option<String>, String> {
    let old = yaml(before)?;
    let listed = |config: &Value, list: &str| {
        config["plugins"][list]
            .as_array()
            .is_some_and(|names| names.iter().any(|entry| entry == name))
    };
    if listed(&old, "enabled") == on || (on && listed(&old, "disabled")) {
        return Ok(None);
    }
    let new = if on {
        enable(before, name)
    } else {
        let item = format!("- {name}");
        let kept: String = before
            .split_inclusive('\n')
            .filter(|line| line.trim() != item)
            .collect();
        Some(
            kept.replace(&format!(", {name}"), "")
                .replace(&format!("{name}, "), "")
                .replace(&format!("[{name}]"), "[]"),
        )
    };
    let refused = || "plugins.enabled could not be edited".to_owned();
    let new = new.ok_or_else(refused)?;
    let said = yaml(&new)?;
    if listed(&said, "enabled") != on || without(said, name) != without(old, name) {
        return Err(refused());
    }
    Ok(Some(new))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: &str = "if [ -f '/c/agent-hooks/orcxide-hook.sh' ]; then /bin/sh '/c/agent-hooks/orcxide-hook.sh' a b; else :; fi";

    #[test]
    fn a_block_is_added_to_toml_and_taken_out_again() {
        let mine = "# mine\nmodel = \"m\"\n";
        let block = "[[hooks]]\nevent = \"Stop\"\n";
        let added = toml_block(mine, Some(block)).expect("edit").expect("new");
        assert!(added.starts_with(mine) && added.contains(block));
        assert_eq!(toml_block(&added, Some(block)), Ok(None));
        assert_eq!(toml_block(&added, None), Ok(Some(mine.to_owned())));
        assert_eq!(toml_block(mine, None), Ok(None));
        assert!(toml_block("hooks = []\n", Some(block)).is_err());
        assert!(toml_block("not toml", Some(block)).is_err());
        assert!(toml_block(&format!("{START}\n"), None).is_err());
    }

    #[test]
    fn jcode_keeps_the_hooks_of_the_user() {
        let mine = "# mine\n[hooks]\nturn_end = \"say done\"\npre_tool = [\"gate\"]\n";
        let commands = ["turn_end", "pre_tool", "post_tool"].map(|e| (e, Some(OURS.to_owned())));
        let added = jcode(mine, &commands).expect("edit").expect("new");
        let table: toml::Table = added.parse().expect("TOML");
        assert_eq!(table["hooks"]["turn_end"].as_str(), Some("say done"));
        assert_eq!(table["hooks"]["post_tool"].as_str(), Some(OURS));
        let pre = table["hooks"]["pre_tool"].as_array().expect("list");
        assert_eq!(
            pre.iter()
                .filter_map(toml::Value::as_str)
                .collect::<Vec<_>>(),
            ["gate", OURS]
        );
        assert_eq!(jcode(&added, &commands), Ok(None));
        let none = ["turn_end", "pre_tool", "post_tool"].map(|e| (e, None));
        assert_eq!(jcode(&added, &none), Ok(Some(mine.to_owned())));
    }

    #[test]
    fn hermes_is_told_of_the_plugin_however_its_list_is_written() {
        for before in [
            "",
            "model: m\n",
            "plugins:\n  enabled:\n    - mine\n",
            "plugins:\n  enabled:\n  - mine\n",
            "plugins:\n  enabled: [mine] # theirs\n",
            "plugins:\n  enabled: []\n",
            "plugins:\n  # nothing yet\n  disabled:\n    - other\nmodel: m\n",
        ] {
            let added = hermes(before, "ours", true)
                .expect(before)
                .expect("changed");
            let said = yaml(&added).expect("YAML");
            assert_eq!(
                without(said.clone(), "ours"),
                without(yaml(before).expect("YAML"), "ours")
            );
            assert!(
                said["plugins"]["enabled"]
                    .as_array()
                    .expect("list")
                    .iter()
                    .any(|n| n == "ours")
            );
            let removed = hermes(&added, "ours", false)
                .expect("edit")
                .expect("changed");
            assert_eq!(
                without(yaml(&removed).expect("YAML"), "ours"),
                without(yaml(before).expect("YAML"), "ours")
            );
        }
        assert_eq!(
            hermes("plugins:\n  disabled:\n    - ours\n", "ours", true),
            Ok(None)
        );
        assert!(hermes("plugins: {enabled: [mine]}\n", "ours", true).is_err());
        assert!(hermes(": :", "ours", true).is_err());
    }

    #[test]
    fn a_row_is_added_to_the_patch_of_dsh() {
        let managed = Path::new("/c/dsh-hooks.json");
        for before in ["", "# mine\n[]\n", "- insert:\n    - id: mine\n"] {
            let added = dsh_patch(before, Some(managed))
                .expect("edit")
                .expect("new");
            assert!(yaml(&added).expect("YAML").is_array());
            assert_eq!(dsh_patch(&added, Some(managed)), Ok(None));
            assert!(
                !dsh_patch(&added, None)
                    .expect("edit")
                    .expect("new")
                    .contains("orcxide")
            );
        }
        assert!(dsh_patch("[{id: mine}]\n", Some(managed)).is_err());
    }
}
