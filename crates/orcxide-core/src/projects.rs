//! The repositories with their worktrees, as the user works with them.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::git::Error;
use crate::registry::{Registry, Repository};
use crate::worktree::{self, NewWorktree, Removal, Removed, Worktree};

/// Where things are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    /// The file of the registry.
    pub registry: PathBuf,
    /// Worktrees are made under here.
    pub worktrees: PathBuf,
}

impl Places {
    /// `$ORCXIDE_DATA_DIR`, else `$XDG_DATA_HOME/orcxide`, else `~/.local/share/orcxide`; worktrees under
    /// `~/orcxide/workspaces`.
    #[must_use]
    pub fn of_user() -> Option<Self> {
        let variable = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        let home = variable("HOME")?;
        let data = variable("ORCXIDE_DATA_DIR")
            .or_else(|| variable("XDG_DATA_HOME").map(|path| path.join("orcxide")))
            .unwrap_or_else(|| home.join(".local/share/orcxide"));
        Some(Self {
            registry: data.join("registry.json"),
            worktrees: home.join("orcxide/workspaces"),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub repository: Repository,
    /// The primary checkout is first.
    pub worktrees: Vec<Worktree>,
    /// Why the worktrees could not be listed.
    pub problem: Option<String>,
}

#[derive(Debug)]
pub struct Projects {
    registry: Mutex<Registry>,
    root: PathBuf,
}

impl Projects {
    /// # Errors
    ///
    /// When the registry cannot be read.
    pub fn open(places: Places) -> Result<Self, Error> {
        Ok(Self {
            registry: Mutex::new(Registry::load(places.registry)?),
            root: places.worktrees,
        })
    }

    fn registry(&self) -> MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn list(&self) -> Vec<Project> {
        let repositories = self.registry().repositories().to_vec();
        repositories
            .into_iter()
            .map(|repository| match worktree::list(&repository.path) {
                Ok(worktrees) => Project {
                    repository,
                    worktrees,
                    problem: None,
                },
                Err(error) => Project {
                    repository,
                    worktrees: Vec::new(),
                    problem: Some(error.to_string()),
                },
            })
            .collect()
    }

    /// # Errors
    ///
    /// As [`Registry::add`].
    pub fn add(&self, directory: &Path) -> Result<Repository, Error> {
        self.registry().add(directory)
    }

    /// # Errors
    ///
    /// As [`Registry::forget`].
    pub fn forget(&self, repository: &Path) -> Result<(), Error> {
        self.registry().forget(repository)
    }

    /// # Errors
    ///
    /// As [`worktree::create`].
    pub fn create(&self, repository: &Path, wanted: &NewWorktree) -> Result<Worktree, Error> {
        worktree::create(repository, wanted, &self.root)
    }

    /// # Errors
    ///
    /// As [`worktree::remove`].
    pub fn remove(&self, repository: &Path, path: &Path, how: Removal) -> Result<Removed, Error> {
        worktree::remove(repository, path, how)
    }
}
