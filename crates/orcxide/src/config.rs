//! The settings of the user: `$XDG_CONFIG_HOME/orcxide/config.toml`.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::mcp::McpServer;
use orcxide_core::{AGENTS, Permissions};
use serde::Deserialize;

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub font: FontConfig,
    pub cleanup: CleanupConfig,
    pub agents: AgentsConfig,
    pub notifications: NotificationsConfig,
    /// The editor outside of orcxide: the program and its arguments, to which the file or directory is added.
    pub external_editor: Vec<String>,
    /// By extension: the command that formats a saved file, to which its path is added.
    pub formatters: BTreeMap<String, Vec<String>>,
    /// Save a file that is edited a moment after the typing stops.
    pub autosave: bool,
    /// By action: the keys in place of the usual ones; an empty text for none.
    pub keybindings: BTreeMap<String, String>,
    pub theme: ThemeChoice,
    pub drafts: DraftsConfig,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    #[default]
    Dark,
    Light,
    /// As the desktop says.
    System,
}

/// How commit messages and pull requests are drafted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DraftsConfig {
    /// A program that reads a request and writes the draft; Claude Code or Codex when empty.
    pub command: Vec<String>,
    /// What is added at the end of each draft, such as a line that says an agent wrote it. Nothing by default.
    pub attribution: String,
    pub recipes: Recipes,
    /// What differs for one repository, by the path of its primary checkout.
    pub repositories: BTreeMap<PathBuf, Recipes>,
}

/// What is asked for, before the change itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Recipes {
    pub commit: Option<String>,
    pub pull_request: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotificationsConfig {
    /// Say on the desktop that an agent asks or is done.
    pub enabled: bool,
    /// A sound file to play with it.
    pub sound: Option<PathBuf>,
    /// Do not sleep while an agent works.
    pub keep_awake: bool,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            sound: None,
            keep_awake: true,
        }
    }
}

/// How the agents are started.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentsConfig {
    /// What agents may do without asking, unless said otherwise for one.
    pub permissions: Permissions,
    /// Stop an agent that was done and not looked at for this long, to continue it when asked; never when 0.
    pub hibernate_after_minutes: u32,
    /// What differs for one agent, by its id.
    pub settings: BTreeMap<String, AgentSettings>,
    /// Accounts kept apart, each in a configuration directory of its own.
    pub accounts: Vec<Account>,
    /// Commands of the user, offered with the agents.
    pub custom: Vec<CustomAgent>,
    /// MCP servers that are handed to the agents when they are started.
    pub mcp_servers: Vec<McpServer>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgentSettings {
    pub permissions: Option<Permissions>,
    /// Added to the arguments.
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

/// Another account of Claude Code or Codex: the agent keeps its sign-in in the directory.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    /// `claude` or `codex`.
    pub agent: String,
    pub name: String,
    pub directory: PathBuf,
}

impl Account {
    /// The variable that makes its agent use the directory.
    pub fn variable(agent: &str) -> Option<&'static str> {
        match agent {
            "claude" => Some("CLAUDE_CONFIG_DIR"),
            "codex" => Some("CODEX_HOME"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomAgent {
    pub name: String,
    /// The program and its arguments.
    pub command: Vec<String>,
}

/// When worktrees are removed without being asked. Off unless turned on.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CleanupConfig {
    pub enabled: bool,
    pub idle_days: u32,
    /// What differs for one repository, by the path of its primary checkout.
    pub repositories: BTreeMap<PathBuf, RepositoryCleanup>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RepositoryCleanup {
    pub enabled: Option<bool>,
    pub idle_days: Option<u32>,
}

impl Default for CleanupConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            idle_days: 30,
            repositories: BTreeMap::new(),
        }
    }
}

impl CleanupConfig {
    /// Whether the rules of a repository are on, and after how many idle days they match.
    #[must_use]
    pub fn of(&self, repository: &Path) -> (bool, u32) {
        let own = self
            .repositories
            .get(repository)
            .copied()
            .unwrap_or_default();
        (
            own.enabled.unwrap_or(self.enabled),
            own.idle_days.unwrap_or(self.idle_days),
        )
    }
}

/// The font of the terminal.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FontConfig {
    /// The monospace font of the theme when absent.
    pub family: Option<String>,
    /// Tried in this order for the characters the family does not have.
    pub fallbacks: Vec<String>,
    /// In pixels.
    pub size: f32,
    /// The height of a line, as a multiple of the size.
    pub line_height: f32,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            family: None,
            // The icons that prompts and agent CLIs draw, and colored emoji.
            fallbacks: vec![
                "Symbols Nerd Font Mono".to_owned(),
                "Noto Color Emoji".to_owned(),
            ],
            size: 14.0,
            line_height: 1.35,
        }
    }
}

impl Config {
    /// Read the settings; the defaults when there is no file.
    ///
    /// # Errors
    ///
    /// When the file cannot be read, is not valid, or holds a size out of range.
    pub fn load() -> Result<Self, String> {
        let Some(path) = path(
            std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
            std::env::var_os("HOME").map(PathBuf::from),
        ) else {
            return Ok(Self::default());
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text).map_err(|error| format!("{}: {error}", path.display())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("{}: {error}", path.display())),
        }
    }

    fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|error| error.to_string())?;
        if !(4.0..=200.0).contains(&config.font.size) {
            return Err("font.size must be between 4 and 200".to_owned());
        }
        if !(0.8..=3.0).contains(&config.font.line_height) {
            return Err("font.line_height must be between 0.8 and 3".to_owned());
        }
        let repositories = config.cleanup.repositories.values();
        if config.cleanup.idle_days == 0 || repositories.filter_map(|r| r.idle_days).any(|d| d == 0)
        {
            return Err("cleanup.idle_days must be at least 1".to_owned());
        }
        config
            .agents
            .mcp_servers
            .iter()
            .try_for_each(McpServer::check)?;
        crate::workbench::check_keys(&config.keybindings)?;
        let accounts = &config.agents.accounts;
        if let Some(bad) = accounts.iter().find(|a| {
            Account::variable(&a.agent).is_none() || a.name.is_empty() || !a.directory.is_absolute()
        }) {
            return Err(format!(
                "agents.accounts {:?}: the agent is claude or codex, and the directory is an absolute path",
                bad.name
            ));
        }
        if config.agents.custom.iter().any(|a| a.command.is_empty()) {
            return Err("agents.custom needs a command".to_owned());
        }
        if let Some(unknown) = config
            .agents
            .settings
            .keys()
            .find(|id| AGENTS.iter().all(|agent| agent.id != *id))
        {
            return Err(format!("agents.settings.{unknown}: there is no such agent"));
        }
        Ok(config)
    }
}

/// A relative `XDG_CONFIG_HOME` is to be ignored, says the XDG specification.
fn path(config_home: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    config_home
        .filter(|directory| directory.is_absolute())
        .or_else(|| home.map(|home| home.join(".config")))
        .map(|directory| directory.join("orcxide/config.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_set_keeps_its_default() {
        let config = Config::parse("[font]\nfamily = \"Mono\"\nsize = 18").expect("valid");
        assert_eq!(config.font.family.as_deref(), Some("Mono"));
        assert!((config.font.size - 18.0).abs() < f32::EPSILON);
        assert_eq!(config.font.fallbacks, FontConfig::default().fallbacks);
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(Config::parse("[font]\nsiez = 18").is_err());
        assert!(Config::parse("[font]\nsize = 0").is_err());
        assert!(Config::parse("[font]\nline_height = nan").is_err());
    }

    #[test]
    fn cleanup_is_off_until_turned_on_and_may_differ_for_a_repository() {
        let config = Config::parse("").expect("valid");
        assert_eq!(config.cleanup.of(Path::new("/r")), (false, 30));
        let config = Config::parse(
            "[cleanup]\nidle_days = 10\n[cleanup.repositories.\"/r\"]\nenabled = true",
        )
        .expect("valid");
        assert_eq!(config.cleanup.of(Path::new("/r")), (true, 10));
        assert_eq!(config.cleanup.of(Path::new("/s")), (false, 10));
        assert!(Config::parse("[cleanup]\nidle_days = 0").is_err());
    }

    #[test]
    fn agents_are_configured_by_their_id() {
        let config = Config::parse(
            "[agents]\npermissions = \"auto\"\n[agents.settings.codex]\npermissions = \"yolo\"\nargs = [\"-m\", \"x\"]\n[[agents.custom]]\nname = \"Mine\"\ncommand = [\"mine\"]",
        )
        .expect("valid");
        assert_eq!(config.agents.permissions, Permissions::Auto);
        assert_eq!(config.agents.custom.len(), 1);
        assert!(Config::parse("[agents.settings.nobody]").is_err());
        assert!(Config::parse("[[agents.custom]]\nname = \"x\"\ncommand = []").is_err());
    }

    #[test]
    fn accounts_are_of_an_agent_that_can_keep_them_apart() {
        let account = |agent: &str, directory: &str| {
            format!(
                "[[agents.accounts]]\nagent = \"{agent}\"\nname = \"work\"\ndirectory = \"{directory}\""
            )
        };
        assert!(Config::parse(&account("claude", "/a")).is_ok());
        assert!(Config::parse(&account("gemini", "/a")).is_err());
        assert!(Config::parse(&account("codex", "a")).is_err());
    }

    #[test]
    fn the_file_follows_the_xdg_directories() {
        let home = Some(PathBuf::from("/home/u"));
        assert_eq!(
            path(Some("/cfg".into()), home.clone()),
            Some("/cfg/orcxide/config.toml".into())
        );
        assert_eq!(
            path(Some("relative".into()), home),
            Some("/home/u/.config/orcxide/config.toml".into())
        );
    }
}
