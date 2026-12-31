//! The repositories the user has added, kept in a file.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use ignore::overrides::OverrideBuilder;
use serde::{Deserialize, Serialize};

use crate::details::Details;
use crate::env_vars::env_name_is_valid;
use crate::git::Error;
use crate::project_icon::ProjectIcon;
use crate::secrets::{ProjectSecret, secret_name_is_allowed};
use crate::sparse::SparsePreset;
use crate::task_folder::{ProjectMember, TaskFolder, TaskFolders};
use crate::worktree;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repository {
    /// The primary checkout.
    pub path: PathBuf,
    pub name: String,
    /// A plain directory, without git: it has no worktrees.
    #[serde(default)]
    pub folder: bool,
    /// What the user set for this repository alone.
    #[serde(default, skip_serializing_if = "RepositorySettings::is_usual")]
    pub settings: RepositorySettings,
}

fn written(script: Option<&str>) -> bool {
    script.is_some_and(|script| !script.trim().is_empty())
}

/// Whether the setup script of a new worktree is run when nothing else is said.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SetupRun {
    Ask,
    #[default]
    RunByDefault,
    SkipByDefault,
}

/// Which of the scripts of `orca.yaml` and of the settings run where both are written.
// Follows Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/shared/workspace-setup/hooks/hook-command-source-policy.ts
//   src/main/workspace-hooks/effective-hook-config.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CommandSource {
    SharedOnly,
    LocalOnly,
    RunBoth,
}

impl CommandSource {
    /// What applies when `chosen` was chosen, for a script that the settings have or not: one that was written on
    /// this computer before anything was chosen is the one that runs.
    #[must_use]
    pub fn resolve(chosen: Option<Self>, has_local: bool) -> Self {
        chosen.unwrap_or(if has_local {
            Self::LocalOnly
        } else {
            Self::SharedOnly
        })
    }
}

/// Whether an agent of a new worktree starts beside its setup script or after it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentStart {
    #[default]
    StartImmediately,
    WaitForSetup,
}

/// The settings of one repository. They stay on this computer; what a team shares is in `orca.yaml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepositorySettings {
    /// The branch or ref new worktrees start from.
    pub base: Option<String>,
    /// Where its new worktrees are made; a relative path is from the primary checkout.
    pub location: Option<PathBuf>,
    /// Run when a worktree is made, and before one is removed, where `orca.yaml` has no such script.
    pub setup: Option<String>,
    pub archive: Option<String>,
    /// A file of the project whose words the chats of a bot bound to it are told; a path from its root.
    pub instructions: Option<String>,
    /// Run on a file of the project as it is saved, where Format on save is on.
    pub formatter: Option<Formatter>,
    pub setup_run: SetupRun,
    /// Entered into a new workspace made for an issue, in place of `issueCommand` of `orca.yaml`.
    pub issue_command: Option<String>,
    /// The Jira project its issues are listed and made in unless another is chosen.
    pub jira_project: Option<JiraDefault>,
    /// The login of `gh` that its GitHub calls use; the one `gh` has active when absent.
    pub github_account: Option<GithubAccount>,
    /// The browser profile of its new tabs; the one of the Browser settings when absent.
    pub browser_profile: Option<String>,
    /// Whether the fork it is a clone of is brought up to what it was forked from.
    pub fork_sync: crate::ForkSyncMode,
    /// Absent until one is chosen.
    pub command_source: Option<CommandSource>,
    /// Given to its terminals, agents and scripts. Not for secrets: they are kept as plain text.
    pub env: BTreeMap<String, String>,
    pub sparse_presets: Vec<SparsePreset>,
    /// Paths of the primary checkout that new worktrees link to, over those of `orca.yaml`.
    pub shared_paths: Vec<String>,
    pub agent_start: AgentStart,
    /// The card that offers a setup script was dismissed.
    pub setup_prompt_dismissed: bool,
    /// Also given to them; only the names and where the values are.
    pub secrets: Vec<ProjectSecret>,
    /// Let agents ask whether its workspaces are trusted, rather than saying so before they start.
    pub agents_ask: bool,
    /// The color of its mark in the sidebar, as `#rrggbb`.
    pub color: Option<String>,
    /// In place of the first letter of its name.
    pub icon: Option<ProjectIcon>,
    /// Left out of the sidebar; what runs in it keeps running.
    pub hidden: bool,
    /// When it was hidden, in seconds since 1970: the last hidden one is listed first among the hidden.
    pub hidden_at: u64,
    /// The group of projects it is listed in. The projects of a group have the same one.
    pub group: Option<ProjectGroup>,
    /// What was said about the worktrees that were made outside orcxide.
    pub outside: Box<OutsideWorktrees>,
    /// The other repositories and folders of a project that has several.
    pub members: Vec<ProjectMember>,
    /// The words that dictation spells as said here, besides the personal ones.
    pub dictation_terms: Vec<crate::Term>,
}

/// A project of Jira, as it is kept for a project here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraDefault {
    pub id: String,
    pub key: String,
    pub name: String,
}

/// A login of `gh`: its host and the name of the account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GithubAccount {
    pub host: String,
    pub user: String,
}

impl GithubAccount {
    /// The host in small letters, as `gh --hostname` takes it; none for what is no login.
    fn tidied(self) -> Option<Self> {
        let host = self.host.trim().to_lowercase();
        let user = self.user.trim().to_owned();
        let in_host = |c: char| c.is_ascii_alphanumeric() || ".-:".contains(c);
        let hosted =
            host.starts_with(|c: char| c.is_ascii_alphanumeric()) && host.chars().all(in_host);
        let named = !user.is_empty() && !user.contains(|c: char| c.is_whitespace() || c == '\0');
        (hosted && named && !user.starts_with('-')).then_some(Self { host, user })
    }
}

/// What the user said about the worktrees of a project that were made outside orcxide.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutsideWorktrees {
    /// Whether they are listed; the general setting where it is not said.
    pub show: Option<bool>,
    /// The first notice of them was answered.
    pub dismissed: bool,
    /// Those that were seen then, or since: a later notice leaves them out.
    pub seen: BTreeSet<PathBuf>,
    /// Those listed though the others are not.
    pub shown: BTreeSet<PathBuf>,
    /// No more notices of them.
    pub suppressed: bool,
    /// Whether what one listed place makes is shown, by its key; over the general setting.
    pub sources: BTreeMap<String, bool>,
    /// Folders added for this project alone, whose worktrees are shown or not as one.
    pub custom: Vec<PathBuf>,
}

impl OutsideWorktrees {
    pub fn see(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        self.seen.extend(paths);
    }
}

/// A name under which several projects are listed together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectGroup {
    /// Two groups may have the same name.
    pub id: String,
    pub name: String,
    /// The folder whose import made it: such a group can become one project of its repositories.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
}

/// The formatter of a project, for Format on save.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Formatter {
    /// Reads the file from its standard input and writes it formatted; `${file}` and `${relativeFile}` are its paths.
    pub command: String,
    /// The files that are formatted, as globs from the root of the workspace.
    pub include: Vec<String>,
}

/// What is included until something else is said, as in Orca.
pub const FORMATTER_INCLUDE: &str = "**/*.{ts,tsx,js,jsx,json,css,scss,html,md,yaml,yml}";

impl Formatter {
    /// Whether the file at `relative`, from the root of the workspace, is one of those it formats. A hidden file or
    /// folder is one only of a glob that names a hidden one.
    #[must_use]
    pub fn takes(&self, relative: &Path) -> bool {
        let hidden = relative
            .components()
            .any(|part| part.as_os_str().to_string_lossy().starts_with('.'));
        let mut globs = OverrideBuilder::new("/");
        for glob in &self.include {
            if !hidden || glob.starts_with('.') || glob.contains("/.") {
                // One that is not a glob takes nothing.
                let _ = globs.add(&format!("/{}", glob.trim_start_matches('/')));
            }
        }
        globs
            .build()
            .is_ok_and(|globs| globs.matched(relative, false).is_whitelist())
    }
}

impl RepositorySettings {
    /// Which setup scripts run here.
    #[must_use]
    pub fn setup_source(&self) -> CommandSource {
        CommandSource::resolve(self.command_source, written(self.setup.as_deref()))
    }

    /// Which archive scripts run here.
    #[must_use]
    pub fn archive_source(&self) -> CommandSource {
        CommandSource::resolve(self.command_source, written(self.archive.as_deref()))
    }

    fn is_usual(&self) -> bool {
        self == &Self::default()
    }

    /// Without blank texts.
    fn tidied(self) -> Self {
        let text =
            |value: Option<String>| value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        Self {
            base: text(self.base),
            location: self.location.filter(|path| !path.as_os_str().is_empty()),
            setup: text(self.setup),
            archive: text(self.archive),
            instructions: text(self.instructions),
            formatter: self.formatter.filter(|f| !f.command.trim().is_empty()),
            setup_run: self.setup_run,
            fork_sync: self.fork_sync,
            browser_profile: text(self.browser_profile),
            issue_command: text(self.issue_command),
            jira_project: self.jira_project.filter(|p| !p.key.is_empty()),
            github_account: self.github_account.and_then(GithubAccount::tidied),
            command_source: self.command_source,
            env: self
                .env
                .into_iter()
                .filter(|(name, value)| env_name_is_valid(name) && !value.contains('\0'))
                .collect(),
            sparse_presets: self.sparse_presets,
            shared_paths: tidied_paths(self.shared_paths),
            agent_start: self.agent_start,
            setup_prompt_dismissed: self.setup_prompt_dismissed,
            secrets: tidied_secrets(self.secrets),
            agents_ask: self.agents_ask,
            color: self.color.filter(|color| {
                let digits = color.strip_prefix('#');
                digits.is_some_and(|d| d.len() == 6 && d.chars().all(|c| c.is_ascii_hexdigit()))
            }),
            icon: self.icon.and_then(ProjectIcon::tidied),
            hidden: self.hidden,
            hidden_at: if self.hidden { self.hidden_at } else { 0 },
            group: self.group,
            outside: self.outside,
            members: tidied_members(self.members),
            dictation_terms: self.dictation_terms,
        }
    }
}

/// One of each path inside the project, as it is written there.
fn tidied_paths(paths: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    paths
        .into_iter()
        .filter_map(|path| {
            let path = path.trim().trim_start_matches('/').to_owned();
            crate::config::inside(&path)?;
            (!path.contains('\0') && seen.insert(path.clone())).then_some(path)
        })
        .collect()
}

/// One of each path, with a name, and nothing that git could take for an option.
fn tidied_members(members: Vec<ProjectMember>) -> Vec<ProjectMember> {
    let mut paths = BTreeSet::new();
    let text = |value: Option<String>| {
        value
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty() && !v.starts_with('-') && !v.contains('\0'))
    };
    members
        .into_iter()
        .filter(|m| m.path.is_absolute() && paths.insert(m.path.clone()))
        .map(|mut member| {
            member.name = member.name.trim().to_owned();
            if member.name.is_empty() {
                member.name = member.path.file_name().map_or_else(
                    || member.path.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                );
            }
            member.remote = text(member.remote);
            member.base = text(member.base);
            member
        })
        .collect()
}

/// One of each allowed name.
fn tidied_secrets(mut secrets: Vec<ProjectSecret>) -> Vec<ProjectSecret> {
    let mut names = BTreeSet::new();
    secrets.retain(|s| secret_name_is_allowed(&s.name) && names.insert(s.name.clone()));
    secrets
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Data {
    #[serde(default)]
    repositories: Vec<Repository>,
    /// What the user said about workspaces, by their path.
    #[serde(default)]
    details: BTreeMap<PathBuf, Details>,
    /// The workspaces of each folder besides the folder itself.
    #[serde(default)]
    folder_workspaces: BTreeMap<PathBuf, Vec<PathBuf>>,
    /// The workspaces that are task folders, by their paths.
    #[serde(default)]
    task_folders: TaskFolders,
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
            return Err(Error::Invalid(crate::words::said(
                "{} is not a directory",
                &[&directory.display().to_string()],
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
                .ok_or_else(|| {
                    Error::Invalid(crate::words::said("the repository has no checkout", &[]))
                })?
                .path
        };
        if let Some(known) = self.data.repositories.iter().find(|r| r.path == path) {
            return Ok(known.clone());
        }
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let repository = Repository {
            path,
            name,
            folder,
            settings: RepositorySettings::default(),
        };
        self.data.repositories.push(repository.clone());
        self.save()?;
        Ok(repository)
    }

    /// The workspaces of the folder at `path` besides itself, oldest first.
    #[must_use]
    pub fn folder_workspaces(&self, path: &Path) -> &[PathBuf] {
        self.data
            .folder_workspaces
            .get(path)
            .map_or(&[], Vec::as_slice)
    }

    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn add_folder_workspace(&mut self, folder: &Path, path: PathBuf) -> Result<(), Error> {
        let of = self
            .data
            .folder_workspaces
            .entry(folder.to_owned())
            .or_default();
        of.push(path);
        self.save()
    }

    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn remove_folder_workspace(&mut self, folder: &Path, path: &Path) -> Result<(), Error> {
        if let Some(of) = self.data.folder_workspaces.get_mut(folder) {
            of.retain(|kept| kept != path);
        }
        self.save()
    }

    #[must_use]
    pub const fn task_folders(&self) -> &TaskFolders {
        &self.data.task_folders
    }

    /// Keep what a task folder is made of, under the workspace it is; `None` forgets it.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn set_task_folder(
        &mut self,
        workspace: &Path,
        folder: Option<TaskFolder>,
    ) -> Result<(), Error> {
        match folder {
            Some(folder) => {
                self.data.task_folders.insert(workspace.to_owned(), folder);
            }
            None => {
                self.data.task_folders.remove(workspace);
            }
        }
        self.save()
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
    pub fn set_details(&mut self, path: &Path, mut details: Details) -> Result<(), Error> {
        details.tidy();
        if let Some(parent) = &details.parent
            && self.below(parent, path)
        {
            return Err(Error::Invalid(crate::words::said(
                "{} cannot be nested under itself or under one of its children",
                &[&path.display().to_string()],
            )));
        }
        if details == Details::default() {
            self.data.details.remove(path);
        } else {
            self.data.details.insert(path.to_owned(), details);
        }
        self.save()
    }

    /// Whether `at` is `target` or nested below it.
    fn below(&self, at: &Path, target: &Path) -> bool {
        let mut seen = BTreeSet::new();
        let mut at = Some(at);
        while let Some(one) = at.filter(|one| seen.insert(*one)) {
            if one == target {
                return true;
            }
            at = self
                .details(one)
                .and_then(|details| details.parent.as_deref());
        }
        false
    }

    /// Make the children of the workspace at `path` top ones, as it is gone or another one takes its place. Theirs
    /// stay under them.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn detach_children(&mut self, path: &Path) -> Result<(), Error> {
        let mut changed = false;
        self.data.details.retain(|_, details| {
            if details.parent.as_deref() == Some(path) {
                details.parent = None;
                changed = true;
            }
            *details != Details::default()
        });
        if changed { self.save() } else { Ok(()) }
    }

    /// The settings of the repository at `path`, the usual ones when it is not listed.
    #[must_use]
    pub fn settings(&self, path: &Path) -> RepositorySettings {
        let found = self.data.repositories.iter().find(|r| r.path == path);
        found.map_or_default(|r| r.settings.clone())
    }

    /// Give a repository its settings and the name it is shown by; a blank name is the one of its directory.
    ///
    /// # Errors
    ///
    /// When it is not listed, the base could be taken for an option of git, or the file cannot be written.
    pub fn configure(
        &mut self,
        path: &Path,
        name: &str,
        settings: RepositorySettings,
    ) -> Result<(), Error> {
        let settings = settings.tidied();
        if let Some(base) = settings.base.as_deref().filter(|b| b.starts_with('-')) {
            return Err(Error::Invalid(crate::words::said(
                "{} is not a start",
                &[&format!("{base:?}")],
            )));
        }
        let repository = self
            .data
            .repositories
            .iter_mut()
            .find(|r| r.path == path)
            .ok_or_else(|| {
                Error::Invalid(crate::words::said(
                    "{} is not listed",
                    &[&path.display().to_string()],
                ))
            })?;
        let name = name.trim();
        repository.name = if name.is_empty() {
            path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            )
        } else {
            name.to_owned()
        };
        repository.settings = settings;
        self.save()
    }

    /// Forget a repository. Nothing on disk but the registry changes.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn forget(&mut self, path: &Path) -> Result<(), Error> {
        self.data.repositories.retain(|r| r.path != path);
        self.data.folder_workspaces.remove(path);
        // What is on disk stays; without the project it is not one workspace any more.
        self.data
            .task_folders
            .retain(|_, folder| folder.project != path);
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
        // It names where the secrets are and holds the variables of the projects: for its owner alone.
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&beside)?;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file.write_all(&bytes)?;
        fs::rename(&beside, &self.file)?;
        Ok(())
    }
}

#[cfg(test)]
mod formatter_tests {
    use std::path::Path;

    use super::{FORMATTER_INCLUDE, Formatter};

    #[test]
    fn the_globs_start_at_the_root_and_hidden_paths_are_named() {
        let of = |globs: &[&str], path: &str| {
            let include = globs.iter().map(|g| (*g).to_owned()).collect();
            let command = String::new();
            Formatter { command, include }.takes(Path::new(path))
        };
        assert!(of(&[FORMATTER_INCLUDE], "a.ts") && of(&[FORMATTER_INCLUDE], "src/deep/b.md"));
        assert!(!of(&[FORMATTER_INCLUDE], "main.rs"));
        assert!(of(&["*.rs"], "main.rs") && !of(&["*.rs"], "src/main.rs"));
        assert!(!of(&[FORMATTER_INCLUDE], ".github/workflows/ci.yml"));
        assert!(of(&[".github/**/*.yml"], ".github/workflows/ci.yml"));
    }
}
