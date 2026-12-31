//! Plugins of orcxide: a directory with a `plugin.toml` that names commands, panels and themes. Nothing of a plugin
//! is used until the user enabled it, and when its file changes it has to be enabled again.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::icon_theme::{self, IconTheme};
use crate::marketplace::images::PackageImage;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Manifest {
    pub description: String,
    /// What a release of a catalog names.
    pub version: String,
    /// Pictures that are shown for an installed plugin.
    pub cover: Option<PackageImage>,
    pub screenshots: Vec<PackageImage>,
    /// Each runs in a new terminal of the workspace.
    pub commands: Vec<Action>,
    /// Each shows what its command prints, as Markdown.
    pub panels: Vec<Action>,
    pub themes: Vec<PluginTheme>,
    pub icon_themes: Vec<PluginIconTheme>,
    /// Kinds of untitled files that can be made in a workspace.
    pub new_files: Vec<NewFile>,
    /// MCP servers that are offered to the agents, beside the user's own.
    pub mcp_servers: Vec<PluginServer>,
}

/// The largest template of a new file.
const TEMPLATE_MAX: u64 = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewFile {
    /// What the menus call it.
    pub title: String,
    /// With its dot, as `.excalidraw` or `.excalidraw.json`.
    pub extension: String,
    /// A file of the plugin that a new one starts with; empty without one.
    pub template: Option<String>,
}

// The servers of a plugin and their limits follow Orca (https://github.com/stablyai/orca), commit 219953a35:
// `src/shared/plugins/contributions/plugin-mcp-server-contribution.ts`. Copyright (c) 2026 Lovecast Inc.
// MIT License: see licenses/orca-MIT.txt.

/// The most servers of one plugin.
const SERVERS_MAX: usize = 16;

/// A server at a `url`, or one that `command` starts. There are no headers: a plugin is public, so anything secret
/// belongs to the user's own sign-in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PluginServer {
    pub name: String,
    pub url: Option<String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    /// Variables for `command`; nothing secret.
    pub env: BTreeMap<String, String>,
}

impl PluginServer {
    fn check(&self) -> Result<(), &'static str> {
        let line = |text: &str, max: usize| text.len() <= max && !text.contains(['\0', '\r', '\n']);
        let named = |name: &str, more: &[u8]| {
            !name.is_empty()
                && (name.bytes()).all(|b| b.is_ascii_alphanumeric() || more.contains(&b))
        };
        if !named(&self.name, b"-_") || self.name.len() > 64 || self.name.starts_with(['-', '_']) {
            return Err("the name of a server is letters, digits, `-` and `_`, at most 64");
        }
        match (&self.url, &self.command) {
            (Some(url), None) => {
                if !self.args.is_empty() || !self.env.is_empty() {
                    return Err("args and env are only for a command");
                }
                let reached = url.starts_with("http://") || url.starts_with("https://");
                if !reached || url.len() > 2048 || crate::bot_tools::from_source(url).is_err() {
                    return Err("use an HTTP or HTTPS URL without embedded credentials");
                }
            }
            (None, Some(command)) => {
                if command.is_empty() || command.trim() != command || !line(command, 1024) {
                    return Err("enter one executable");
                }
                let variable = |name: &str| {
                    named(name, b"_") && !name.starts_with(|c: char| c.is_ascii_digit())
                };
                if self.args.len() > 64
                    || !self.args.iter().all(|arg| line(arg, 4096))
                    || !(self.env.iter()).all(|(name, value)| variable(name) && line(value, 4096))
                {
                    return Err("enter valid arguments and variables");
                }
            }
            _ => return Err("give either url or command"),
        }
        Ok(())
    }
}

/// The servers of `manifest`, checked.
fn checked_servers(manifest: &Manifest) -> Result<(), String> {
    if manifest.mcp_servers.len() > SERVERS_MAX {
        return Err(format!("mcp_servers: at most {SERVERS_MAX}"));
    }
    let mut names = std::collections::BTreeSet::new();
    for server in &manifest.mcp_servers {
        let checked = server.check().and_then(|()| {
            let new = names.insert(&server.name);
            new.then_some(()).ok_or("two servers have this name")
        });
        checked.map_err(|wrong| format!("mcp_servers {}: {wrong}", server.name))?;
    }
    Ok(())
}

/// The servers of the plugins of `directory` as the user agreed to them, with the name of the plugin. One whose file
/// has changed since keeps giving what was agreed to until it is agreed to again or turned off, as in Orca.
pub fn agreed_servers(directory: &Path) -> Vec<(String, PluginServer)> {
    let mut all = Vec::new();
    for (name, text) in agreed(directory) {
        // One that was deleted by hand gives nothing.
        if !directory.join(&name).join("plugin.toml").is_file() {
            continue;
        }
        let Ok(manifest) = toml::from_str::<Manifest>(&text) else {
            continue;
        };
        if checked_servers(&manifest).is_ok() {
            let servers = manifest.mcp_servers.into_iter();
            all.extend(servers.map(|server| (name.clone(), server)));
        }
    }
    all
}

/// Whether `text` can end the name of a file: `.ext`, or a compound one.
fn extension(text: &str) -> bool {
    let part = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_+-".contains(&b))
    };
    text.len() <= 64
        && text
            .strip_prefix('.')
            .is_some_and(|rest| rest.split('.').all(part))
}

/// The extension and the first content of the new file `title` of the enabled plugin `name` of `directory`.
pub fn new_file(directory: &Path, name: &str, title: &str) -> Option<(String, String)> {
    let found = list(directory).0.into_iter();
    let plugin = { found }.find(|plugin| plugin.name == name && plugin.enabled)?;
    let new = plugin.manifest.new_files.into_iter();
    let new = { new }.find(|new| new.title == title)?;
    let Some(template) = new.template else {
        return Some((new.extension, String::new()));
    };
    // Nothing outside the plugin is read for it.
    let home = directory.join(name).canonicalize().ok()?;
    let template = home.join(template).canonicalize().ok()?;
    let meta = template.metadata().ok()?;
    if !template.starts_with(&home) || !meta.is_file() || meta.len() > TEMPLATE_MAX {
        return None;
    }
    Some((new.extension, fs::read_to_string(template).ok()?))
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
        let read = toml::from_str::<Manifest>(&text)
            .map_err(|error| error.to_string())
            .and_then(|manifest| {
                let bad = manifest
                    .new_files
                    .iter()
                    .find(|new| !extension(&new.extension))
                    .map(|new| format!("{}: must look like .ext", new.extension));
                bad.map_or(Ok(()), Err)?;
                checked_servers(&manifest)?;
                Ok(manifest)
            });
        match read {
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

/// Colors of the code that are not those of the app.
pub enum EditorTheme {
    /// The light or the dark one that the editor brings.
    BuiltIn(Mode),
    Plugin(PluginTheme),
}

/// What `config` shows the code in, in each mode where that is not what the app is shown in.
pub fn editor_themes_of(config: &Config) -> Vec<(Mode, EditorTheme)> {
    let app = themes_of(config);
    let slots = [
        (Mode::Light, &config.editor_theme_light),
        (Mode::Dark, &config.editor_theme_dark),
    ];
    slots
        .into_iter()
        .filter_map(|(mode, chosen)| {
            let painted = app.iter().find(|theme| theme.mode == mode);
            let chosen = chosen.as_deref()?;
            let own = match chosen {
                "light" => EditorTheme::BuiltIn(Mode::Light),
                "dark" => EditorTheme::BuiltIn(Mode::Dark),
                // One of a plugin that is gone or off follows the app.
                wanted => EditorTheme::Plugin(theme(wanted)?),
            };
            let same = match &own {
                EditorTheme::BuiltIn(of) => *of == mode && painted.is_none(),
                EditorTheme::Plugin(of) => painted.is_some_and(|app| app.name == of.name),
            };
            (!same).then_some((mode, own))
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
    fn a_new_file_takes_its_template_from_within_an_enabled_plugin() {
        let root = std::env::temp_dir().join(format!("orcxide-newfile-{}", std::process::id()));
        let home = root.join("draw");
        fs::create_dir_all(&home).expect("directory");
        fs::write(home.join("empty"), "{}").expect("write");
        fs::write(root.join("outside"), "secret").expect("write");
        let text = "[[new_files]]\ntitle = \"Drawing\"\nextension = \".draw.json\"\ntemplate = \"empty\"\n\
                    [[new_files]]\ntitle = \"Out\"\nextension = \".txt\"\ntemplate = \"../outside\"\n";
        fs::write(home.join("plugin.toml"), text).expect("write");
        assert_eq!(new_file(&root, "draw", "Drawing"), None);
        agree(&root, "draw", Some(text)).expect("agree");
        let drawing = (".draw.json".to_owned(), "{}".to_owned());
        assert_eq!(new_file(&root, "draw", "Drawing"), Some(drawing));
        assert_eq!(new_file(&root, "draw", "Out"), None);
        for bad in ["x", ".", "./a", ".a/b", ".a."] {
            assert!(!extension(bad), "{bad}");
        }
        fs::write(home.join("plugin.toml"), text.replace(".txt", "/../x")).expect("write");
        assert!(list(&root).1[0].contains("must look like .ext"));
        fs::remove_dir_all(&root).expect("remove");
    }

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

    #[test]
    fn the_code_has_colors_of_its_own_only_where_they_differ_from_the_apps() {
        let chosen = |light: Option<&str>, dark: Option<&str>| {
            let config = Config {
                editor_theme_light: light.map(str::to_owned),
                editor_theme_dark: dark.map(str::to_owned),
                ..Config::default()
            };
            editor_themes_of(&config)
                .into_iter()
                .map(|(mode, theme)| match theme {
                    EditorTheme::BuiltIn(of) => (mode, of),
                    EditorTheme::Plugin(_) => panic!("no plugin is enabled"),
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(chosen(None, None), []);
        assert_eq!(chosen(Some("light"), Some("dark")), []);
        assert_eq!(
            chosen(Some("dark"), Some("light")),
            [(Mode::Light, Mode::Dark), (Mode::Dark, Mode::Light)]
        );
        // The theme of a plugin that is gone follows the app.
        assert_eq!(chosen(Some("gone/theme"), None), []);
    }
}
