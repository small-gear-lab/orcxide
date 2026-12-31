//! What a repository says about its worktrees: `orca.yaml` and `.worktreeinclude`, as Orca reads them.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::git::Error;

/// Longer files are refused.
const LIMIT: u64 = 256 * 1024;

/// The most that is read of `orca.yaml` and `.worktreeinclude`.
pub const CONFIG_LIMIT: u64 = LIMIT;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultTab {
    pub title: Option<String>,
    pub command: Option<String>,
    /// Of its dot, as `#rgb` or `#rrggbb`.
    #[serde(default)]
    pub color: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepositoryConfig {
    pub setup: Option<String>,
    /// `setupAgentStartupPolicy: wait-for-setup`.
    pub agent_waits_for_setup: bool,
    pub archive: Option<String>,
    /// `issueCommand`: run in a new workspace made for an issue.
    pub issue_command: Option<String>,
    /// Stop and start again what `setup` made for a worktree.
    pub suspend: Option<String>,
    pub resume: Option<String>,
    pub tabs: Vec<DefaultTab>,
    pub shared_directories: Vec<String>,
    /// Files that are copied into the new worktrees of a task folder.
    pub include: Vec<String>,
    /// The secrets that the project needs, by name. No value or reference is read from the file.
    pub secrets: Vec<String>,
}

/// The top-level keys of an `orca.yaml`, as `orca-yaml-top-level-keys.ts` of Orca lists them (commit 219953a35e,
/// Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`).
pub const TOP_LEVEL_KEYS: [&str; 8] = [
    "scripts",
    "setupAgentStartupPolicy",
    "issueCommand",
    "defaultTabs",
    "commands",
    "secrets",
    "environmentRecipes",
    "worktree",
];

/// Why nothing is taken from the `orca.yaml` of a checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YamlProblem {
    /// It has keys that are not known here: a newer version may read it, or they are typos.
    UnknownKeys,
    /// It cannot be read, or has nothing that is used.
    Invalid,
}

/// Whether a line starts a top-level key that is not known, as `hasUnrecognizedOrcaYamlKeys` of Orca
/// (`src/main/workspace-hooks/workspace-hook-inspection.ts`, the same commit and license).
fn unknown_key(line: &str) -> bool {
    let Some((key, rest)) = line.split_once(':') else {
        return false;
    };
    key.starts_with(|c: char| c.is_ascii_alphabetic())
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && rest.chars().next().is_none_or(char::is_whitespace)
        && !TOP_LEVEL_KEYS.contains(&key)
}

/// The most secrets that are read, and the longest name.
const MOST_SECRETS: usize = 100;
const SECRET_NAME: usize = 128;

/// The names that `secrets:` declares, as `normalizeSecretDeclarations` of Orca takes them
/// (`src/shared/workspace-setup/orca-yaml-project-fields.ts`, commit ac959917b, Copyright (c) 2026 Lovecast Inc.,
/// MIT License: see `licenses/orca-MIT.txt`).
fn declarations(value: Option<&Value>) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let entries = value.and_then(Value::as_array).into_iter().flatten();
    for entry in entries.take(MOST_SECRETS) {
        let Some(name) = text(Some(entry)).or_else(|| text(entry.get("name"))) else {
            continue;
        };
        let valid = name.len() <= SECRET_NAME
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        if valid && !found.contains(&name) {
            found.push(name);
        }
    }
    found
}

fn read(path: &Path) -> Result<Option<String>, Error> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.len() > LIMIT => Err(Error::Invalid(crate::words::said(
            "{} is too large",
            &[&path.display().to_string()],
        ))),
        Ok(_) => Ok(Some(fs::read_to_string(path)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn text(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// `#rgb` or `#rrggbb`, as `normalizeDefaultTabs` of Orca takes one
/// (`src/shared/workspace-setup/orca-yaml-project-fields.ts`, commit ac959917b, Copyright (c) 2026 Lovecast Inc.,
/// MIT License: see `licenses/orca-MIT.txt`).
fn is_color(color: &str) -> bool {
    color.strip_prefix('#').is_some_and(|digits| {
        matches!(digits.len(), 3 | 6) && digits.chars().all(|c| c.is_ascii_hexdigit())
    })
}

impl RepositoryConfig {
    /// The `orca.yaml` of a checkout. A field that is not as expected is left out.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or is not YAML.
    pub fn load(checkout: &Path) -> Result<Self, Error> {
        read(&checkout.join("orca.yaml"))?.map_or_else(|| Ok(Self::default()), |t| Self::parse(&t))
    }

    /// What is wrong with the `orca.yaml` of a checkout, when there is one and nothing is taken from it.
    #[must_use]
    pub fn problem(checkout: &Path) -> Option<YamlProblem> {
        let text = match read(&checkout.join("orca.yaml")) {
            Ok(None) => return None,
            Ok(Some(text)) => text,
            Err(_) => return Some(YamlProblem::Invalid),
        };
        if Self::parse(&text).is_ok_and(|config| config != Self::default()) {
            return None;
        }
        Some(if text.lines().any(unknown_key) {
            YamlProblem::UnknownKeys
        } else {
            YamlProblem::Invalid
        })
    }

    /// Read the text of an `orca.yaml`, as one that was fetched from a host.
    ///
    /// # Errors
    ///
    /// When it is too long or not YAML.
    pub fn read_text(text: &str) -> Result<Self, Error> {
        if text.len() as u64 > LIMIT {
            return Err(Error::Invalid(crate::words::said(
                "orca.yaml is too large",
                &[],
            )));
        }
        Self::parse(text)
    }

    fn parse(yaml: &str) -> Result<Self, Error> {
        let root: Value = serde_saphyr::from_str(yaml)
            .map_err(|error| Error::Invalid(format!("orca.yaml: {error}")))?;
        let scripts = root.get("scripts");
        let list = |value: Option<&Value>| value.and_then(Value::as_array).cloned();
        let tabs = list(root.get("defaultTabs"))
            .unwrap_or_default()
            .iter()
            .filter_map(|entry| {
                let tab = DefaultTab {
                    title: text(entry.get("title")),
                    command: text(entry.get("command")),
                    color: text(entry.get("color")).filter(|color| is_color(color)),
                };
                (tab != DefaultTab::default()).then_some(tab)
            })
            .collect();
        let shared_directories = list(
            root.get("worktree")
                .and_then(|w| w.get("sharedDirectories")),
        )
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| text(Some(entry)))
        .collect();
        let include = list(root.get("worktree").and_then(|w| w.get("include")))
            .unwrap_or_default()
            .iter()
            .filter_map(|entry| text(Some(entry)))
            .collect();
        Ok(Self {
            include,
            secrets: declarations(root.get("secrets")),
            agent_waits_for_setup: root.get("setupAgentStartupPolicy").and_then(Value::as_str)
                == Some("wait-for-setup"),
            setup: text(scripts.and_then(|s| s.get("setup"))),
            archive: text(scripts.and_then(|s| s.get("archive"))),
            suspend: text(scripts.and_then(|s| s.get("suspend"))),
            resume: text(scripts.and_then(|s| s.get("resume"))),
            issue_command: text(root.get("issueCommand")),
            tabs,
            shared_directories,
        })
    }
}

/// A path that stays inside the checkout and outside of git's own files.
pub fn inside(entry: &str) -> Option<PathBuf> {
    let entry = entry.trim_start_matches("./").trim_end_matches('/');
    let path = Path::new(entry);
    let plain = path.components().all(|component| match component {
        Component::Normal(name) => name != ".git",
        _ => false,
    });
    (!entry.is_empty() && plain).then(|| path.to_owned())
}

/// What `git` does not track and was asked for: `None` when there is nothing to do with this entry.
fn wanted(primary: &Path, worktree: &Path, entry: &str) -> Option<(PathBuf, PathBuf)> {
    let relative = inside(entry)?;
    let source = primary.join(&relative);
    let target = worktree.join(&relative);
    // What is there already stays.
    if !source.exists() || target.symlink_metadata().is_ok() {
        return None;
    }
    let text = relative.to_str()?;
    crate::git::run(primary, &["check-ignore", "--quiet", "--", text]).ok()?;
    crate::shared_links::contained(worktree, &target).then_some((source, target))
}

fn copy(source: &Path, target: &Path) -> io::Result<()> {
    let metadata = source.symlink_metadata()?;
    if metadata.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(source)?, target)
    } else if metadata.is_dir() {
        fs::create_dir_all(target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy(&entry.path(), &target.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(source, target).map(drop)
    }
}

/// What a new worktree is to have of the primary checkout, by paths inside it.
///
/// First the shared directories of its `orca.yaml`, which are linked, then what its `.worktreeinclude` names,
/// which is copied. `true` is a link.
#[must_use]
pub fn carried(config: &RepositoryConfig, include: Option<&str>) -> Vec<(bool, String)> {
    let shared = config.shared_directories.iter().map(String::as_str);
    let copied = include.into_iter().flat_map(str::lines);
    let copied = copied.map(str::trim).filter(|line| {
        // Only literal paths.
        !line.is_empty() && !line.starts_with(['#', '!']) && !line.contains(['*', '?', '['])
    });
    let entry = |link: bool| {
        move |entry: &str| {
            let path = inside(entry)?;
            Some((link, path.to_str()?.to_owned()))
        }
    };
    shared
        .filter_map(entry(true))
        .chain(copied.filter_map(entry(false)))
        .collect()
}

/// Give a new worktree the paths the project shares (`own`), the shared directories and the copies the primary
/// checkout asks for. Returns what failed.
pub fn carry_over(primary: &Path, worktree: &Path, own: &[String]) -> Vec<String> {
    let (mut directories, mut problems) = crate::shared_links::link(primary, worktree, own);
    let mut failed = |target: &Path, error: &dyn std::fmt::Display| {
        problems.push(format!("{}: {error}", target.display()));
    };
    let config = RepositoryConfig::load(primary).unwrap_or_else(|error| {
        failed(worktree, &error);
        RepositoryConfig::default()
    });
    let include = read(&primary.join(".worktreeinclude")).unwrap_or_else(|error| {
        failed(worktree, &error);
        None
    });
    for (link, entry) in carried(&config, include.as_deref()) {
        let Some((source, target)) = wanted(primary, worktree, &entry) else {
            continue;
        };
        if link && !source.is_dir() {
            continue;
        }
        let done = target
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| {
                if link {
                    std::os::unix::fs::symlink(&source, &target)
                } else {
                    copy(&source, &target)
                }
            });
        match done {
            Ok(()) if link => directories.push(entry),
            Ok(()) => {}
            Err(error) => failed(&target, &error),
        }
    }
    if let Err(error) = crate::shared_links::exclude(primary, worktree, &directories) {
        failed(worktree, &error);
    }
    problems
}

#[cfg(test)]
mod tests {
    #[test]
    fn secrets_are_declared_by_name_alone() {
        let read = super::RepositoryConfig::read_text(
            "secrets:\n  - API_KEY\n  - name: TOKEN\n    required: false\n    reference: op://a/b/c\n  - bad-name\n  - 1X\n  - API_KEY\n",
        )
        .expect("yaml");
        assert_eq!(read.secrets, ["API_KEY", "TOKEN"]);
    }

    use super::*;

    #[test]
    fn a_default_tab_may_have_a_color() {
        let config = RepositoryConfig::parse(
            "defaultTabs:\n  - color: \"#abc\"\n  - title: A\n    color: red\n",
        )
        .expect("parsed");
        let colors: Vec<_> = config.tabs.iter().map(|tab| tab.color.as_deref()).collect();
        assert_eq!(colors, [Some("#abc"), None]);
    }

    #[test]
    fn what_is_not_as_expected_is_left_out() {
        let config = RepositoryConfig::parse(
            "scripts:\n  setup: |\n    pnpm install\n  archive: 3\n  suspend: docker stop x\ndefaultTabs:\n  - title: A\n  - {}\n  - command: ls\nworktree:\n  sharedDirectories: [.cache, 5]\nother: true\n",
        )
        .expect("valid");
        assert_eq!(config.setup.as_deref(), Some("pnpm install"));
        assert_eq!(config.archive, None);
        assert_eq!(config.suspend.as_deref(), Some("docker stop x"));
        assert_eq!(config.resume, None);
        assert_eq!(config.tabs.len(), 2);
        assert_eq!(config.shared_directories, [".cache"]);
        assert!(RepositoryConfig::parse("a: 1\na: 2\n").is_err());
        assert!(RepositoryConfig::parse(": [").is_err());
    }

    #[test]
    fn paths_out_of_the_checkout_are_refused() {
        for bad in ["/etc", "../x", "a/../../x", ".git/config", "a/.git", ""] {
            assert_eq!(inside(bad), None, "{bad}");
        }
        assert_eq!(inside("./a/b/"), Some("a/b".into()));
    }
}

#[cfg(test)]
mod problem_tests {
    use super::*;

    #[test]
    fn an_orca_yaml_that_gives_nothing_says_why() {
        let checkout = std::env::temp_dir().join(format!("orcxide-yaml-{}", std::process::id()));
        fs::create_dir_all(&checkout).expect("a folder");
        let problem = |text: &str| {
            fs::write(checkout.join("orca.yaml"), text).expect("written");
            RepositoryConfig::problem(&checkout)
        };
        let _ = fs::remove_file(checkout.join("orca.yaml"));
        assert_eq!(RepositoryConfig::problem(&checkout), None);
        assert_eq!(problem("scripts:\n  setup: make\n"), None);
        assert_eq!(
            problem("script:\n  setup: make\n"),
            Some(YamlProblem::UnknownKeys)
        );
        assert_eq!(
            problem("scripts:\n  setpu: make\n"),
            Some(YamlProblem::Invalid)
        );
        assert_eq!(problem("scripts: [\n"), Some(YamlProblem::Invalid));
        let _ = fs::remove_dir_all(&checkout);
    }
}
