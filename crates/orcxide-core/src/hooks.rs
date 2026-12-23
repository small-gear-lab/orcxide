//! The commands a repository wants run for its worktrees. They come with the repository, so nothing runs before the
//! user has seen and accepted it.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::config::{DefaultTab, RepositoryConfig};
use crate::git::Error;

/// What applies to a worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hooks {
    /// From the `orca.yaml` of the worktree.
    pub setup: Option<String>,
    pub tabs: Vec<DefaultTab>,
    /// From the `orca.yaml` of the primary checkout.
    pub archive: Option<String>,
    /// The user accepted exactly these commands.
    pub trusted: bool,
}

impl Hooks {
    /// Every command, as it is shown to the user and remembered when accepted.
    #[must_use]
    pub fn commands(&self) -> String {
        let mut all = Vec::new();
        if let Some(setup) = &self.setup {
            all.push(format!("# setup\n{setup}"));
        }
        for command in self.tabs.iter().filter_map(|tab| tab.command.as_ref()) {
            all.push(format!("# tab\n{command}"));
        }
        if let Some(archive) = &self.archive {
            all.push(format!("# archive\n{archive}"));
        }
        all.join("\n")
    }

    pub(crate) fn load(primary: &Path, worktree: &Path) -> Result<Self, Error> {
        let own = RepositoryConfig::load(worktree)?;
        Ok(Self {
            setup: own.setup,
            tabs: own.tabs,
            archive: RepositoryConfig::load(primary)?.archive,
            trusted: false,
        })
    }
}

/// The commands the user accepted, for each repository.
#[derive(Debug)]
pub struct Trust {
    file: PathBuf,
}

impl Trust {
    pub const fn new(file: PathBuf) -> Self {
        Self { file }
    }

    fn all(&self) -> Result<BTreeMap<PathBuf, Vec<String>>, Error> {
        match fs::read(&self.file) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| Error::Invalid(format!("{}: {error}", self.file.display()))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn accepts(&self, repository: &Path, commands: &str) -> bool {
        self.all().is_ok_and(|all| {
            all.get(repository)
                .is_some_and(|known| known.iter().any(|c| c == commands))
        })
    }

    pub fn accept(&self, repository: &Path, commands: String) -> Result<(), Error> {
        let mut all = self.all()?;
        let known = all.entry(repository.to_owned()).or_default();
        if !known.contains(&commands) {
            known.push(commands);
        }
        if let Some(directory) = self.file.parent() {
            fs::create_dir_all(directory)?;
        }
        let beside = self.file.with_extension("new");
        let bytes =
            serde_json::to_vec_pretty(&all).map_err(|error| Error::Invalid(error.to_string()))?;
        fs::write(&beside, bytes)?;
        fs::rename(&beside, &self.file)?;
        Ok(())
    }
}

/// The variables a hook gets, under Orca's names so that its scripts work.
#[must_use]
pub fn environment(primary: &Path, worktree: &Path) -> [(&'static str, PathBuf); 3] {
    let name = worktree.file_name().unwrap_or_default();
    [
        ("ORCA_ROOT_PATH", primary.to_owned()),
        ("ORCA_WORKTREE_PATH", worktree.to_owned()),
        ("ORCA_WORKSPACE_NAME", PathBuf::from(name)),
    ]
}

/// Run the archive script in the worktree that is about to go. It stops at its first failing command.
pub fn archive(primary: &Path, worktree: &Path, script: &str) -> Result<(), Error> {
    let output = Command::new("bash")
        .args(["-e", "-c", script])
        .current_dir(worktree)
        .envs(environment(primary, worktree))
        .stdin(Stdio::null())
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let last = said.trim().lines().next_back().unwrap_or("no message");
    Err(Error::Invalid(format!("the archive script failed: {last}")))
}
