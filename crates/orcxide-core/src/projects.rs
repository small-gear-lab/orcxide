//! The repositories with their worktrees, as the user works with them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::base_fetch::BaseNotice;
use crate::creation::{self, Job, Watched};
use crate::details::Details;
use crate::folder_workspaces;
use crate::git::Error;
use crate::hooks::{self, Hooks, Trust};
use crate::registry::{Registry, Repository, RepositorySettings};
use crate::review_notes::ReviewNotes;
use crate::secrets::{ProjectSecret, SecretCache, SecretSource, SecretTools, secret_environment};
use crate::task_folder::{self, TaskFolders, create, remove};
use crate::worktree::{self, NewWorktree, Removal, Removed, Worktree};

/// Asks a new terminal for the variables of the project at its value, as the chat of a bot bound to it does.
pub const BOUND_PROJECT_VARIABLE: &str = "ORCXIDE_BOUND_PROJECT";
/// The names of the secrets of that project that the chat is to get, joined by commas.
pub const SECRET_GRANTS_VARIABLE: &str = "ORCXIDE_SECRET_GRANTS";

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
    /// Of those worktrees that are task folders: what else they are made of.
    #[serde(default)]
    pub task_folders: TaskFolders,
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
    secret_tools: SecretTools,
    secret_cache: Arc<SecretCache>,
}

impl Projects {
    /// # Errors
    ///
    /// When the registry cannot be read.
    pub fn open(places: Places) -> Result<Self, Error> {
        let trust = places.registry.with_file_name("trusted.json");
        Ok(Self {
            notes: ReviewNotes::beside(&places.registry),
            secret_tools: SecretTools::default(),
            secret_cache: Arc::default(),
            trust: Mutex::new(Trust::new(trust)),
            registry: Mutex::new(Registry::load(places.registry)?),
            root: places.worktrees,
        })
    }

    /// The directory the workspaces of all projects are made under, unless the settings name another.
    #[must_use]
    pub fn workspaces_root(&self) -> &Path {
        &self.root
    }

    /// Use other programs for the secrets than those of the search path.
    #[must_use]
    pub fn with_secret_tools(mut self, tools: SecretTools) -> Self {
        self.secret_tools = tools;
        self
    }

    fn secrets_of(&self, repository: &Path, secrets: &[ProjectSecret]) -> Vec<(String, String)> {
        secret_environment(&self.secret_tools, &self.secret_cache, repository, secrets)
    }

    fn registry(&self) -> MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Its checkouts; of a folder, itself and the workspaces made of it.
    fn worktrees_of(&self, repository: &Repository) -> Result<Vec<Worktree>, Error> {
        let mut worktrees = worktrees_of(repository)?;
        if repository.folder {
            let made = self.registry().folder_workspaces(&repository.path).to_vec();
            worktrees.extend(made.into_iter().map(folder_workspaces::listed));
        }
        Ok(worktrees)
    }

    fn is_folder(&self, path: &Path) -> bool {
        let repositories = self.registry().repositories().to_vec();
        repositories.iter().any(|r| r.folder && r.path == path)
    }

    /// The variables and secrets of the project that `directory` is in a checkout of.
    #[must_use]
    pub fn environment(&self, directory: &Path) -> Vec<(String, String)> {
        let repositories = self.registry().repositories().to_vec();
        let folders = self.registry().task_folders().clone();
        let held = repositories
            .iter()
            .filter(|r| !r.settings.env.is_empty() || !r.settings.secrets.is_empty())
            .flat_map(|repository| {
                let worktrees = self.worktrees_of(repository).unwrap_or_default();
                // What runs at the root of a task folder works in its project.
                let folders = &folders;
                worktrees
                    .into_iter()
                    .flat_map(move |worktree| {
                        let root = folders.get(&worktree.path).map(|f| f.root.clone());
                        [Some(worktree.path), root].into_iter().flatten()
                    })
                    .filter(|path| directory.starts_with(path))
                    .map(move |path| (path, repository))
            })
            // A worktree can be inside another checkout.
            .max_by_key(|(path, _)| path.components().count());
        held.map_or_else(Vec::new, |(_, repository)| {
            let env = repository.settings.env.iter();
            let mut variables: Vec<_> = env.map(|(n, v)| (n.clone(), v.clone())).collect();
            // A secret stands over a variable of its name, being later.
            variables.extend(self.secrets_of(&repository.path, &repository.settings.secrets));
            variables
        })
    }

    /// What a bot that is bound to the project at `repository` gets: its variables, and those of its secrets that
    /// `grants` names.
    #[must_use]
    pub fn bound_environment(&self, repository: &Path, grants: &[String]) -> Vec<(String, String)> {
        let repositories = self.registry().repositories().to_vec();
        let Some(found) = repositories.into_iter().find(|r| r.path == repository) else {
            return Vec::new();
        };
        let env = found.settings.env.iter();
        let mut variables: Vec<_> = env.map(|(n, v)| (n.clone(), v.clone())).collect();
        let mut secrets = found.settings.secrets;
        secrets.retain(|secret| grants.contains(&secret.name));
        variables.extend(self.secrets_of(&found.path, &secrets));
        variables
    }

    /// The variables of a new terminal in `directory` that was asked with `asked`: those of the project it works in
    /// and, before them, those of the project its bot is bound to.
    #[must_use]
    pub fn terminal_environment(
        &self,
        directory: Option<&Path>,
        asked: &[(String, String)],
    ) -> Vec<(String, String)> {
        let value = |wanted: &str| asked.iter().rfind(|(n, _)| n == wanted).map(|(_, v)| v);
        let grants: Vec<String> = value(SECRET_GRANTS_VARIABLE).map_or_else(Vec::new, |names| {
            names.split(',').map(str::to_owned).collect()
        });
        let mut own = value(BOUND_PROJECT_VARIABLE).map_or_else(Vec::new, |project| {
            self.bound_environment(Path::new(project), &grants)
        });
        if let Some(directory) = directory {
            own.extend(self.environment(directory));
        }
        own
    }

    #[must_use]
    pub fn list(&self) -> Vec<Project> {
        let repositories = self.registry().repositories().to_vec();
        let folders = self.registry().task_folders().clone();
        let companions = task_folder::companions(&folders);
        repositories
            .into_iter()
            .map(|repository| {
                let (mut worktrees, problem) = match self.worktrees_of(&repository) {
                    Ok(worktrees) => (worktrees, None),
                    Err(error) => (Vec::new(), Some(error.to_string())),
                };
                // A checkout in a task folder is part of that workspace, not one of its own.
                worktrees.retain(|w| !companions.contains(w.path.as_path()));
                let task_folders = worktrees
                    .iter()
                    .filter_map(|w| Some((w.path.clone(), folders.get(&w.path)?.clone())))
                    .collect();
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
                    task_folders,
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
        let secrets = self.registry().settings(repository).secrets;
        let linked = self.registry().folder_workspaces(repository).to_vec();
        self.registry().forget(repository)?;
        for path in linked {
            // The project is forgotten by now; a link that stays leads to the folder and no more.
            let _ = folder_workspaces::unlink(&path);
        }
        for secret in secrets {
            if secret.source == Some(SecretSource::Value) {
                // The project is forgotten by now; a keyring that cannot be asked keeps the value.
                let _ = self.secret_tools.clear(repository, &secret.name);
            }
        }
        Ok(())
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
        self.create_noting(repository, wanted).map(|(made, _)| made)
    }

    /// [`Self::create`], with what is to be said of the base it started from.
    ///
    /// # Errors
    ///
    /// As [`worktree::create`].
    pub fn create_noting(
        &self,
        repository: &Path,
        wanted: &NewWorktree,
    ) -> Result<(Worktree, Option<BaseNotice>), Error> {
        self.create_watched(repository, wanted, &Job::default())
    }

    /// [`Self::create_noting`], telling `job` where it is. Once that is cancelled, what runs is ended, what was made
    /// is taken back, and an error is returned.
    ///
    /// # Errors
    ///
    /// As [`worktree::create`], and when it was cancelled.
    pub fn create_watched(
        &self,
        repository: &Path,
        wanted: &NewWorktree,
        job: &Job,
    ) -> Result<(Worktree, Option<BaseNotice>), Error> {
        let git = Watched(job);
        if job.cancelled() {
            return Err(creation::stopped());
        }
        let settings = self.registry().settings(repository);
        let listed = self.registry().repositories().to_vec();
        let plan = match listed.iter().find(|r| r.path == repository) {
            Some(project) => task_folder::plan(project, &listed, wanted.members.as_deref())?,
            None => None,
        };
        if let Some(plan) = plan {
            let made = self.create_task_folder(repository, &settings, &plan, wanted, job);
            return made.map(|made| (made, None));
        }
        if self.is_folder(repository) {
            let root = settings.location.map(|location| repository.join(location));
            let root = root.or_else(|| wanted.directory.clone().filter(|d| d.is_absolute()));
            let root = root.unwrap_or_else(|| self.root.clone());
            let path = folder_workspaces::link(repository, &root, &wanted.name)?;
            self.registry()
                .add_folder_workspace(repository, path.clone())?;
            self.registry().detach_children(&path)?;
            return Ok((folder_workspaces::listed(path), None));
        }
        let mut wanted = wanted.clone();
        wanted.start = wanted.start.or(settings.base);
        let shared = wanted.directory.clone();
        let links = settings.shared_paths;
        let made = match (settings.location, shared) {
            (Some(location), _) => {
                let directory = repository.join(location);
                worktree::create_in_with(&git, repository, &wanted, &directory, &links)
            }
            // A directory of the repository itself; an absolute one is shared by all of them.
            (None, Some(directory)) if directory.is_relative() => {
                let directory = repository.join(directory);
                worktree::create_in_with(&git, repository, &wanted, &directory, &links)
            }
            (None, directory) => {
                let root = directory.as_deref().unwrap_or(&self.root);
                let root = shared_root(&wanted, root, repository);
                worktree::create_in_with(&git, repository, &wanted, &root, &links)
            }
        }?;
        // A workspace that was there before may have had children, which are not this one's.
        self.registry().detach_children(&made.0.path)?;
        Ok(made)
    }

    fn create_task_folder(
        &self,
        repository: &Path,
        settings: &RepositorySettings,
        plan: &task_folder::Plan,
        wanted: &NewWorktree,
        job: &Job,
    ) -> Result<Worktree, Error> {
        let location = settings.location.as_ref().map(|l| repository.join(l));
        let shared = wanted.directory.clone();
        // Where an ordinary workspace of it would be.
        let directory = location.unwrap_or_else(|| match shared {
            Some(shared) if shared.is_relative() && !plan.anchor.folder => repository.join(shared),
            Some(shared) if shared.is_absolute() => shared_root(wanted, &shared, repository),
            _ => shared_root(wanted, &self.root, repository),
        });
        let (worktree, folder) = if plan.anchor.folder {
            let (path, folder) = create::of_folder(repository, plan, wanted, &directory, job)?;
            self.registry()
                .add_folder_workspace(repository, path.clone())?;
            (folder_workspaces::listed(path), folder)
        } else {
            let root = directory.join(crate::worktree::slug(&wanted.name));
            create::beside_project(repository, plan, wanted, &root, job)?
        };
        let mut registry = self.registry();
        registry.detach_children(&worktree.path)?;
        registry.set_task_folder(&worktree.path, Some(folder))?;
        drop(registry);
        Ok(worktree)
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
        let brought = hooks.complete(&self.registry().settings(repository));
        hooks.trusted = !brought || self.trusted().accepts(repository, &hooks.commands());
        if let Some(command) = &hooks.issue_command {
            let consent = Hooks::issue_consent(command);
            hooks.issue_trusted |= self.trusted().accepts(repository, &consent);
        }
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

    /// Take back what was accepted of a repository.
    ///
    /// # Errors
    ///
    /// When it cannot be written down.
    pub fn revoke(&self, repository: &Path) -> Result<(), Error> {
        self.trusted().revoke(repository)
    }

    fn trusted(&self) -> MutexGuard<'_, Trust> {
        self.trust.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn remove_folder_workspace(&self, folder: &Path, path: &Path) -> Result<Removed, Error> {
        if !self
            .registry()
            .folder_workspaces(folder)
            .iter()
            .any(|p| p == path)
        {
            return Err(Error::Invalid(crate::words::said(
                "Cannot delete the project root workspace. Remove the folder project instead.",
                &[],
            )));
        }
        folder_workspaces::unlink(path)?;
        {
            let mut registry = self.registry();
            registry.remove_folder_workspace(folder, path)?;
            registry.set_details(path, Details::default())?;
            registry.detach_children(path)?;
        }
        let _ = self.notes.forget(path);
        Ok(Removed::BranchKept(None))
    }

    /// Remove what is beside the workspace of a task folder, and keep what is left for another try.
    fn remove_beside(
        &self,
        folder: &task_folder::TaskFolder,
        path: &Path,
        how: Removal,
    ) -> Result<(), Error> {
        let result = remove::beside(folder, path, how);
        let mut left = folder.clone();
        match &result {
            Ok(()) => left.members.retain(|member| member.checkout == path),
            Err((remaining, _)) => left.members.clone_from(remaining),
        }
        self.registry().set_task_folder(path, Some(left))?;
        result.map_err(|(_, error)| error)
    }

    /// Run the archive script, then remove. The primary checkout stays.
    ///
    /// # Errors
    ///
    /// When the script is not accepted or fails (unless the removal is forced), or as [`worktree::remove`].
    pub fn remove(&self, repository: &Path, path: &Path, how: Removal) -> Result<Removed, Error> {
        let folders = self.registry().task_folders().clone();
        if task_folder::companions(&folders).contains(path) {
            return Err(Error::Invalid(
                "this checkout is part of a task folder; remove that workspace".to_owned(),
            ));
        }
        let folder = folders.get(path).filter(|f| f.project == repository);
        if self.is_folder(repository) {
            if let Some(folder) = folder {
                remove::check(folder, path, how)?;
                self.remove_beside(folder, path, how)?;
                remove::finish(folder);
                self.registry().set_task_folder(path, None)?;
            }
            return self.remove_folder_workspace(repository, path);
        }
        if let Some(folder) = folder {
            // Before the archive script, which may take apart what a refused removal should leave.
            remove::check(folder, path, how)?;
        }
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
                    return Err(Error::Invalid(crate::words::said(
                        "the archive script is not accepted",
                        &[],
                    )));
                }
                let settings = self.registry().settings(repository);
                let secrets = self.secrets_of(repository, &settings.secrets);
                let ran = hooks::run(repository, path, "archive", script, &settings.env, &secrets);
                if let Err(error) = ran
                    && (!how.force || how.archive_must_succeed)
                {
                    return Err(error);
                }
            }
        }
        if let Some(folder) = folder {
            self.remove_beside(folder, path, how)?;
        }
        let removed = worktree::remove(repository, path, how)?;
        // The rules for links that only this worktree had.
        if let Err(error) = crate::shared_links::drop_unused(repository) {
            eprintln!("orcxide: {error}");
        }
        if let Some(folder) = folder {
            remove::finish(folder);
            self.registry().set_task_folder(path, None)?;
        }
        // A new worktree at the same place is other work.
        {
            let mut registry = self.registry();
            registry.set_details(path, Details::default())?;
            registry.detach_children(path)?;
        }
        // The worktree is gone by now: notes that could not be dropped are no reason to say it is not.
        let _ = self.notes.forget(path);
        Ok(removed)
    }
}

/// Where the workspaces of `repository` are made under the directory `shared` by all repositories.
fn shared_root(wanted: &NewWorktree, shared: &Path, repository: &Path) -> PathBuf {
    if wanted.flat {
        shared.to_owned()
    } else {
        shared.join(repository.file_name().unwrap_or_default())
    }
}
