//! Plugins of orcxide: a directory with a `plugin.toml` that names commands, panels and themes. Nothing of a plugin
//! is used until the user enabled it, and when its file changes it has to be enabled again.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::icon_theme::{self, IconTheme};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Manifest {
    pub description: String,
    /// Each runs in a new terminal of the workspace.
    pub commands: Vec<Action>,
    /// Each shows what its command prints, as Markdown.
    pub panels: Vec<Action>,
    pub themes: Vec<PluginTheme>,
    pub icon_themes: Vec<PluginIconTheme>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub title: String,
    /// For `sh -c`, in the directory of the workspace.
    pub run: String,
}

/// Colors that stand in place of those of the light or the dark theme, by their names in the theme.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginTheme {
    pub name: String,
    pub mode: Mode,
    pub colors: BTreeMap<String, String>,
}

/// Pictures of files and folders: a file of the plugin in the format of the icon themes of Orca.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginIconTheme {
    pub title: String,
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Light,
    Dark,
}

#[derive(Debug, Clone)]
pub struct Plugin {
    pub name: String,
    /// The file as it is, which is what the user agrees to.
    pub text: String,
    pub manifest: Manifest,
    pub enabled: bool,
}

/// Where plugins are: beside the configuration.
pub fn directory() -> Option<PathBuf> {
    Some(Config::user_file()?.parent()?.join("plugins"))
}

/// The texts of the plugins that the user enabled, by name.
fn agreed(directory: &Path) -> BTreeMap<String, String> {
    fs::read_to_string(directory.join("enabled.toml"))
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

/// Every plugin of `directory`, and what is wrong with those that cannot be read.
pub fn list(directory: &Path) -> (Vec<Plugin>, Vec<String>) {
    let agreed = agreed(directory);
    let (mut plugins, mut problems) = (Vec::new(), Vec::new());
    for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Ok(text) = fs::read_to_string(entry.path().join("plugin.toml")) else {
            continue;
        };
        match toml::from_str(&text) {
            Ok(manifest) => plugins.push(Plugin {
                enabled: agreed.get(&name) == Some(&text),
                name,
                text,
                manifest,
            }),
            Err(error) => problems.push(format!("{name}: {error}")),
        }
    }
    plugins.sort_by(|a, b| a.name.cmp(&b.name));
    (plugins, problems)
}

/// The plugins that are enabled.
pub fn enabled() -> Vec<Plugin> {
    let plugins = directory().map(|directory| list(&directory).0);
    plugins
        .into_iter()
        .flatten()
        .filter(|plugin| plugin.enabled)
        .collect()
}

/// Remember that the user agrees to the plugin as it is now, or with `None` that they no longer do.
pub fn agree(directory: &Path, name: &str, text: Option<&str>) -> Result<(), String> {
    let mut agreed = agreed(directory);
    match text {
        Some(text) => agreed.insert(name.to_owned(), text.to_owned()),
        None => agreed.remove(name),
    };
    let written = toml::to_string(&agreed).map_err(|error| error.to_string())?;
    fs::write(directory.join("enabled.toml"), written).map_err(|error| error.to_string())
}

/// The theme `plugin/name` of an enabled plugin.
pub fn theme(wanted: &str) -> Option<PluginTheme> {
    let (plugin, theme) = wanted.split_once('/')?;
    let found = enabled().into_iter().find(|found| found.name == plugin)?;
    found.manifest.themes.into_iter().find(|t| t.name == theme)
}

/// The themes that `config` chooses for the light and the dark mode. The one of a mode stands before that for
/// either.
pub fn themes_of(config: &Config) -> Vec<PluginTheme> {
    let either = config.plugin_theme.as_deref().and_then(theme);
    let slots = [
        (Mode::Light, &config.plugin_theme_light),
        (Mode::Dark, &config.plugin_theme_dark),
    ];
    slots
        .into_iter()
        .filter_map(|(mode, chosen)| {
            let found = chosen.as_deref().map_or_else(|| either.clone(), theme);
            found.filter(|theme| theme.mode == mode)
        })
        .collect()
}

/// The icon theme `plugin/title` of an enabled plugin.
pub fn icons(wanted: &str) -> Option<IconTheme> {
    let (plugin, title) = wanted.split_once('/')?;
    let directory = directory()?.join(plugin);
    let found = enabled().into_iter().find(|found| found.name == plugin)?;
    let theme = found.manifest.icon_themes.into_iter();
    let theme = { theme }.find(|t| t.title == title)?;
    icon_theme::read(&directory, &theme.path)
        .inspect_err(|problem| eprintln!("orcxide: icon theme {wanted}: {problem}"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_counts_only_as_it_was_agreed_to() {
        let root = std::env::temp_dir().join(format!("orcxide-plugins-{}", std::process::id()));
        fs::create_dir_all(root.join("hello")).expect("directory");
        let file = root.join("hello/plugin.toml");
        let text = "description = \"d\"\n[[commands]]\ntitle = \"Say\"\nrun = \"echo hi\"\n";
        fs::write(&file, text).expect("write");
        assert!(!list(&root).0[0].enabled);
        agree(&root, "hello", Some(text)).expect("agree");
        assert!(list(&root).0[0].enabled);
        fs::write(&file, text.replace("echo hi", "rm -rf x")).expect("write");
        assert!(!list(&root).0[0].enabled);
        agree(&root, "hello", None).expect("forget");
        fs::write(&file, "unknown = 1").expect("write");
        let (plugins, problems) = list(&root);
        assert!(plugins.is_empty() && problems[0].starts_with("hello: "));
        fs::remove_dir_all(&root).expect("remove");
    }
}
