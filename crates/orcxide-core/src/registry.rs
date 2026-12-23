//! The repositories the user has added, kept in a file.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::details::Details;
use crate::git::Error;
use crate::worktree;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repository {
    /// The primary checkout.
    pub path: PathBuf,
    pub name: String,
    /// A plain directory, without git: it has no worktrees.
    #[serde(default)]
    pub folder: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Data {
    #[serde(default)]
    repositories: Vec<Repository>,
    /// What the user said about workspaces, by their path.
    #[serde(default)]
    details: BTreeMap<PathBuf, Details>,
}

#[derive(Debug)]
pub struct Registry {
    file: PathBuf,
    data: Data,
}

impl Registry {
    /// Read the file; a registry without repositories when there is none yet.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or is not what was written: it is then left as it is.
    pub fn load(file: PathBuf) -> Result<Self, Error> {
        let data = match fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| Error::Invalid(format!("{}: {error}", file.display())))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Data::default(),
            Err(error) => return Err(error.into()),
        };
        Ok(Self { file, data })
    }

    #[must_use]
    pub fn repositories(&self) -> &[Repository] {
        &self.data.repositories
    }

    /// Add the repository that `directory` is in, whichever of its worktrees that is, or the directory itself when it
    /// is in none. Adding one twice changes nothing.
    ///
    /// # Errors
    ///
    /// When `directory` is no directory or is a repository without a checkout, or the file cannot be written.
    pub fn add(&mut self, directory: &Path) -> Result<Repository, Error> {
        let directory = directory.canonicalize()?;
        if !directory.is_dir() {
            return Err(Error::Invalid(format!(
                "{} is not a directory",
                directory.display()
            )));
        }
        // Only where there is no sign of git: a repository that git refuses must not pass for a folder.
        let folder = !directory.ancestors().any(|a| a.join(".git").exists())
            && !directory.join("HEAD").exists();
        let path = if folder {
            directory
        } else {
            worktree::list(&directory)?
                .into_iter()
                .next()
                .filter(|w| !w.bare)
                .ok_or_else(|| Error::Invalid("the repository has no checkout".to_owned()))?
                .path
        };
        if let Some(known) = self.data.repositories.iter().find(|r| r.path == path) {
            return Ok(known.clone());
        }
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let repository = Repository { path, name, folder };
        self.data.repositories.push(repository.clone());
        self.save()?;
        Ok(repository)
    }

    #[must_use]
    pub fn details(&self, path: &Path) -> Option<&Details> {
        self.data.details.get(path)
    }

    /// Keep what the user says about a workspace; nothing is kept when that is nothing.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn set_details(&mut self, path: &Path, details: Details) -> Result<(), Error> {
        if details == Details::default() {
            self.data.details.remove(path);
        } else {
            self.data.details.insert(path.to_owned(), details);
        }
        self.save()
    }

    /// Forget a repository. Nothing on disk but the registry changes.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn forget(&mut self, path: &Path) -> Result<(), Error> {
        self.data.repositories.retain(|r| r.path != path);
        self.save()
    }

    fn save(&self) -> Result<(), Error> {
        if let Some(directory) = self.file.parent() {
            fs::create_dir_all(directory)?;
        }
        // Written beside and renamed, so that a crash leaves the old file or the new one.
        let beside = self.file.with_extension("new");
        let bytes = serde_json::to_vec_pretty(&self.data)
            .map_err(|error| Error::Invalid(error.to_string()))?;
        fs::write(&beside, bytes)?;
        fs::rename(&beside, &self.file)?;
        Ok(())
    }
}
