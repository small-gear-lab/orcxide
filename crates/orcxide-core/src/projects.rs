//! The repositories with their worktrees, as the user works with them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::details::Details;
use crate::git::Error;
use crate::hooks::{self, Hooks, Trust};
use crate::registry::{Registry, Repository, RepositorySettings};
use crate::review_notes::ReviewNotes;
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
    /// `$ORCXIDE_DATA_DIR`, else `$XDG_DATA_HOME/orcxide`, else `~/.local/share/orcxide`, the last two under `profiles/$ORCXIDE_PROFILE` when one is chosen; worktrees under
    /// `~/orcxide/workspaces`.
    #[must_use]
    pub fn of_user() -> Option<Self> {
        let variable = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        let home = variable("HOME")?;
        // As `orcxide_protocol::profile_part`: a name that would lead elsewhere gives no place at all.
        let chosen = std::env::var_os("ORCXIDE_PROFILE").unwrap_or_default();
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        let name = chosen.to_str().filter(|name| name.chars().all(plain))?;
        let data = variable("ORCXIDE_DATA_DIR").unwrap_or_else(|| {
            let usual = variable("XDG_DATA_HOME").map_or_else(
                || home.join(".local/share/orcxide"),
                |path| path.join("orcxide"),
            );
            if name.is_empty() {
                usual
            } else {
                usual.join("profiles").join(name)
            }
        });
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
    /// Of those worktrees that the user said something about.
    #[serde(default)]
    pub details: BTreeMap<PathBuf, Details>,
    /// Why the worktrees could not be listed.
    pub problem: Option<String>,
}

/// A folder is its own one checkout.
fn worktrees_of(repository: &Repository) -> Result<Vec<Worktree>, Error> {
    if !repository.folder {
        return worktree::list(&repository.path);
    }
    Ok(vec![Worktree {
        path: repository.path.clone(),
        branch: None,
        bare: false,
        locked: false,
        missing: !repository.path.is_dir(),
    }])
}

#[derive(Debug)]
pub struct Projects {
    registry: Mutex<Registry>,
    root: PathBuf,
    trust: Mutex<Trust>,
    notes: ReviewNotes,
}

impl Projects {
    /// # Errors
    ///
    /// When the registry cannot be read.
    pub fn open(places: Places) -> Result<Self, Error> {
        let trust = places.registry.with_file_name("trusted.json");
        Ok(Self {
            notes: ReviewNotes::beside(&places.registry),
            trust: Mutex::new(Trust::new(trust)),
            registry: Mutex::new(Registry::load(places.registry)?),
            root: places.worktrees,
        })
    }

    fn registry(&self) -> MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The variables of the project that `directory` is in a checkout of.
    #[must_use]
    pub fn environment(&self, directory: &Path) -> Vec<(String, String)> {
        let repositories = self.registry().repositories().to_vec();
        let held = repositories
            .iter()
            .filter(|repository| !repository.settings.env.is_empty())
            .flat_map(|repository| {
                let worktrees = worktrees_of(repository).unwrap_or_default();
                worktrees
                    .into_iter()
                    .filter(|worktree| directory.starts_with(&worktree.path))
                    .map(move |worktree| (worktree.path, &repository.settings.env))
            })
            // A worktree can be inside another checkout.
            .max_by_key(|(path, _)| path.components().count());
        held.map_or_else(Vec::new, |(_, env)| {
            env.iter().map(|(n, v)| (n.clone(), v.clone())).collect()
        })
    }

    #[must_use]
    pub fn list(&self) -> Vec<Project> {
        let repositories = self.registry().repositories().to_vec();
        repositories
            .into_iter()
            .map(|repository| {
                let (worktrees, problem) = match worktrees_of(&repository) {
                    Ok(worktrees) => (worktrees, None),
                    Err(error) => (Vec::new(), Some(error.to_string())),
                };
                let registry = self.registry();
                let details = worktrees
                    .iter()
                    .filter_map(|w| Some((w.path.clone(), registry.details(&w.path)?.clone())))
                    .collect();
                Project {
                    repository,
                    worktrees,
                    details,
                    problem,
                }
            })
            .collect()
    }

    /// # Errors
    ///
    /// As [`Registry::set_details`].
    pub fn set_details(&self, path: &Path, details: Details) -> Result<(), Error> {
        self.registry().set_details(path, details)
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
    /// As [`Registry::configure`].
    pub fn configure(
        &self,
        repository: &Path,
        name: &str,
        settings: RepositorySettings,
    ) -> Result<(), Error> {
        self.registry().configure(repository, name, settings)
    }

    /// Make a worktree, from the base and at the place the settings of the repository say.
    ///
    /// # Errors
    ///
    /// As [`worktree::create`].
    pub fn create(&self, repository: &Path, wanted: &NewWorktree) -> Result<Worktree, Error> {
        let settings = self.registry().settings(repository);
        let mut wanted = wanted.clone();
        wanted.start = wanted.start.or(settings.base);
        let shared = wanted.directory.clone();
        match (settings.location, shared) {
            (Some(location), _) => {
                worktree::create_in(repository, &wanted, &repository.join(location))
            }
            // A directory of the repository itself; an absolute one is shared by all of them.
            (None, Some(directory)) if directory.is_relative() => {
                worktree::create_in(repository, &wanted, &repository.join(directory))
            }
            (None, directory) => {
                let root = directory.as_deref().unwrap_or(&self.root);
                worktree::create(repository, &wanted, root)
            }
        }
    }

    /// The commands for a worktree, and whether the user accepted them.
    ///
    /// # Errors
    ///
    /// When an `orca.yaml` cannot be read.
    pub fn hooks(&self, repository: &Path, path: &Path) -> Result<Hooks, Error> {
        let mut hooks = Hooks::load(repository, path)?;
        // What the repository brings has to be accepted, shown with what completes it; what the user wrote in the
        // settings alone does not.
        let none_brought = hooks.commands().is_empty();
        hooks.complete(&self.registry().settings(repository));
        hooks.trusted = none_brought || self.trusted().accepts(repository, &hooks.commands());
        Ok(hooks)
    }

    /// Accept commands of a repository, exactly as they are.
    ///
    /// # Errors
    ///
    /// When it cannot be written down.
    pub fn accept(&self, repository: &Path, commands: String) -> Result<(), Error> {
        self.trusted().accept(repository, commands)
    }

    fn trusted(&self) -> MutexGuard<'_, Trust> {
        self.trust.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Run the archive script, then remove. The primary checkout stays.
    ///
    /// # Errors
    ///
    /// When the script is not accepted or fails (unless the removal is forced), or as [`worktree::remove`].
    pub fn remove(&self, repository: &Path, path: &Path, how: Removal) -> Result<Removed, Error> {
        let worktrees = worktree::list(repository)?;
        // Only for what will be removed.
        let linked = worktrees
            .iter()
            .skip(1)
            .any(|w| w.path == path && !w.missing);
        if linked && !how.skip_archive {
            // A broken `orca.yaml` must not keep a worktree for ever.
            let found = match self.hooks(repository, path) {
                Ok(found) => found,
                Err(_) if how.force => Hooks::default(),
                Err(error) => return Err(error),
            };
            if let Some(script) = &found.archive {
                if !found.trusted {
                    return Err(Error::Invalid(
                        "the archive script is not accepted".to_owned(),
                    ));
                }
                let own = self.registry().settings(repository).env;
                if let Err(error) = hooks::run(repository, path, "archive", script, &own)
                    && !how.force
                {
                    return Err(error);
                }
            }
        }
        let removed = worktree::remove(repository, path, how)?;
        // A new worktree at the same place is other work.
        self.registry().set_details(path, Details::default())?;
        // The worktree is gone by now: notes that could not be dropped are no reason to say it is not.
        let _ = self.notes.forget(path);
        Ok(removed)
    }
}
