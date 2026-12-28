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
use crate::registry::{AgentStart, RepositorySettings};

/// What applies to a worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hooks {
    /// From the `orca.yaml` of the worktree.
    pub setup: Option<String>,
    pub tabs: Vec<DefaultTab>,
    /// From the `orca.yaml` of the primary checkout.
    pub archive: Option<String>,
    #[serde(default)]
    pub suspend: Option<String>,
    #[serde(default)]
    pub resume: Option<String>,
    /// An agent of the new worktree starts once `setup` has succeeded.
    #[serde(default)]
    pub agent_waits_for_setup: bool,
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
        for step in [Step::Suspend, Step::Resume] {
            if let Some(script) = self.script(step) {
                all.push(format!("# {}\n{script}", step.name()));
            }
        }
        all.join("\n")
    }

    /// The script of `step`, from the `orca.yaml` of the primary checkout.
    #[must_use]
    pub fn script(&self, step: Step) -> Option<&str> {
        match step {
            Step::Suspend => self.suspend.as_deref(),
            Step::Resume => self.resume.as_deref(),
        }
    }

    /// Take the scripts of the settings where the repository brings none.
    pub(crate) fn complete(&mut self, settings: &RepositorySettings) {
        if self.setup.is_none() {
            self.setup.clone_from(&settings.setup);
        }
        if self.archive.is_none() {
            self.archive.clone_from(&settings.archive);
        }
        self.agent_waits_for_setup |= settings.agent_start == AgentStart::WaitForSetup;
    }

    pub(crate) fn load(primary: &Path, worktree: &Path) -> Result<Self, Error> {
        let own = RepositoryConfig::load(worktree)?;
        let primary = RepositoryConfig::load(primary)?;
        Ok(Self::of(own, primary))
    }

    /// What applies to a worktree with the `orca.yaml` `own`, of a repository whose primary checkout has `primary`.
    /// Nothing of it is trusted yet.
    #[must_use]
    pub fn of(own: RepositoryConfig, primary: RepositoryConfig) -> Self {
        Self {
            setup: own.setup,
            agent_waits_for_setup: own.agent_waits_for_setup || primary.agent_waits_for_setup,
            tabs: own.tabs,
            archive: primary.archive,
            suspend: primary.suspend,
            resume: primary.resume,
            trusted: false,
        }
    }
}

/// The setup script that the `orca.yaml` of a checkout brings; nothing when it cannot be read.
#[must_use]
pub fn brought_setup(checkout: &Path) -> Option<String> {
    RepositoryConfig::load(checkout).ok()?.setup
}

/// What can be done to the environment of a worktree besides making and removing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Suspend,
    Resume,
}

impl Step {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Suspend => "suspend",
            Self::Resume => "resume",
        }
    }
}

/// The commands the user accepted, for each repository.
#[derive(Debug)]
pub struct Trust {
    file: PathBuf,
}

impl Trust {
    #[must_use]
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

    #[must_use]
    pub fn accepts(&self, repository: &Path, commands: &str) -> bool {
        self.all().is_ok_and(|all| {
            all.get(repository)
                .is_some_and(|known| known.iter().any(|c| c == commands))
        })
    }

    /// Keep the acceptance.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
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

/// Run a script of `orca.yaml` named `what` in a worktree. It stops at its first failing command.
///
/// # Errors
///
/// When it cannot be started or fails.
pub fn run(
    primary: &Path,
    worktree: &Path,
    what: &str,
    script: &str,
    own: &BTreeMap<String, String>,
    secrets: &[(String, String)],
) -> Result<(), Error> {
    let output = Command::new("bash")
        .args(["-e", "-c", script])
        .current_dir(worktree)
        .envs(own)
        .envs(secrets.iter().map(|(name, value)| (name, value)))
        .envs(environment(primary, worktree))
        .stdin(Stdio::null())
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    let mut said = String::from_utf8_lossy(&output.stderr).into_owned();
    // A script can print what it got; the problem is shown and can be kept.
    for (_, value) in secrets.iter().filter(|(_, value)| !value.is_empty()) {
        said = said.replace(value.as_str(), "***");
    }
    let last = said.trim().lines().next_back().unwrap_or("no message");
    Err(Error::Invalid(crate::words::said(
        "the {} script failed: {}",
        &[what, last],
    )))
}
