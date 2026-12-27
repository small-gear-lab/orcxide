//! `OpenCode` 2 is heard through a plugin, named in the configuration of one run.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

const PLUGIN: &str = include_str!("opencode_status.js");

/// The variable that adds to the configuration of one run.
pub const CONFIG_VARIABLE: &str = "OPENCODE_CONFIG_CONTENT";

/// Whether `program` is `OpenCode` 2, which keeps a server in the background that is shared by its windows. Only a
/// server of its own has the environment of the terminal, and `OpenCode` 1 does not know the flag for it.
pub fn is_2(program: &Path) -> bool {
    Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|output| major_is_2_or_later(&String::from_utf8_lossy(&output.stdout)))
}

pub fn major_is_2_or_later(version: &str) -> bool {
    let number = version.trim().rsplit([' ', 'v']).next().unwrap_or_default();
    number
        .split('.')
        .next()
        .and_then(|major| major.parse::<u32>().ok())
        .is_some_and(|major| major >= 2)
}

/// Writes the plugin beside `status`, and gives the configuration that loads it: `theirs`, which the user set for
/// this variable, with the plugin added. Nothing when `theirs` cannot be read, so that it is not lost.
pub fn config(status: &Path, theirs: Option<&str>) -> Option<String> {
    let directory = status.parent()?.join("opencode-plugin");
    let file = directory.join("index.js");
    if fs::read_to_string(&file).ok().as_deref() != Some(PLUGIN) {
        fs::create_dir_all(&directory).ok()?;
        fs::write(&file, PLUGIN).ok()?;
    }
    let mut config = match theirs.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) => serde_json::from_str::<serde_json::Value>(text).ok()?,
        None => serde_json::json!({}),
    };
    config
        .as_object_mut()?
        .entry("plugins")
        .or_insert_with(|| serde_json::json!([]))
        .as_array_mut()?
        .push(serde_json::json!(directory));
    Some(config.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_tells_which_opencode_it_is() {
        assert!(major_is_2_or_later("opencode v2.6.7\n"));
        assert!(major_is_2_or_later("2.0.0"));
        assert!(!major_is_2_or_later("1.19.6\n"));
        assert!(!major_is_2_or_later(""));
    }

    #[test]
    fn the_plugin_is_added_to_what_the_user_configured() {
        let base = std::env::temp_dir().join(format!("orcxide-opencode-{}", std::process::id()));
        fs::create_dir_all(&base).expect("directory");
        let status = base.join("t.status");
        let plugin = base.join("opencode-plugin");
        let given = config(&status, Some(r#"{"model":"a/b","plugins":["mine"]}"#)).expect("config");
        let given: serde_json::Value = serde_json::from_str(&given).expect("JSON");
        assert_eq!(given["model"], "a/b");
        assert_eq!(given["plugins"], serde_json::json!(["mine", plugin]));
        assert_eq!(
            fs::read_to_string(plugin.join("index.js")).expect("written"),
            PLUGIN
        );
        assert!(config(&status, None).is_some());
        assert_eq!(config(&status, Some("{ // theirs")), None);
        fs::remove_dir_all(&base).expect("remove");
    }
}
