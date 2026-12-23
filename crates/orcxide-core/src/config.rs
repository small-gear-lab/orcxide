//! What a repository says about its worktrees: `orca.yaml` and `.worktreeinclude`, as Orca reads them.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::git::Error;

/// Longer files are refused.
const LIMIT: u64 = 256 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultTab {
    pub title: Option<String>,
    pub command: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepositoryConfig {
    pub setup: Option<String>,
    pub archive: Option<String>,
    /// Stop and start again what `setup` made for a worktree.
    pub suspend: Option<String>,
    pub resume: Option<String>,
    pub tabs: Vec<DefaultTab>,
    pub shared_directories: Vec<String>,
}

fn read(path: &Path) -> Result<Option<String>, Error> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.len() > LIMIT => {
            Err(Error::Invalid(format!("{} is too large", path.display())))
        }
        Ok(_) => Ok(Some(fs::read_to_string(path)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn text(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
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
        Ok(Self {
            setup: text(scripts.and_then(|s| s.get("setup"))),
            archive: text(scripts.and_then(|s| s.get("archive"))),
            suspend: text(scripts.and_then(|s| s.get("suspend"))),
            resume: text(scripts.and_then(|s| s.get("resume"))),
            tabs,
            shared_directories,
        })
    }
}

/// A path that stays inside the checkout and outside of git's own files.
fn inside(entry: &str) -> Option<PathBuf> {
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
    // A link that is part of the checkout must not lead the writing out of it.
    let parent = target.parent()?;
    let existing = parent.ancestors().find(|a| a.exists())?;
    existing
        .canonicalize()
        .ok()?
        .starts_with(worktree.canonicalize().ok()?)
        .then_some((source, target))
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

/// Give a new worktree the shared directories and the copies the primary checkout asks for. Returns what failed.
pub fn carry_over(primary: &Path, worktree: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let mut make = |target: &Path, how: &dyn Fn() -> io::Result<()>| {
        let done = target
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| how());
        if let Err(error) = done {
            problems.push(format!("{}: {error}", target.display()));
        }
    };

    match RepositoryConfig::load(primary) {
        Ok(config) => {
            for entry in &config.shared_directories {
                if let Some((source, target)) = wanted(primary, worktree, entry)
                    && source.is_dir()
                {
                    make(&target, &|| std::os::unix::fs::symlink(&source, &target));
                }
            }
        }
        Err(error) => make(worktree, &|| Err(io::Error::other(error.to_string()))),
    }
    match read(&primary.join(".worktreeinclude")) {
        Ok(Some(list)) => {
            let entries = list.lines().map(str::trim).filter(|line| {
                // Only literal paths.
                !line.is_empty() && !line.starts_with(['#', '!']) && !line.contains(['*', '?', '['])
            });
            for entry in entries {
                if let Some((source, target)) = wanted(primary, worktree, entry) {
                    make(&target, &|| copy(&source, &target));
                }
            }
        }
        Ok(None) => {}
        Err(error) => make(worktree, &|| Err(io::Error::other(error.to_string()))),
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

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
