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
use crate::registry::{AgentStart, CommandSource, RepositorySettings};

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
    /// Run in a new workspace made for an issue. It is asked about on its own, only then.
    #[serde(default)]
    pub issue_command: Option<String>,
    /// The user wrote it, or accepted it as `orca.yaml` has it.
    #[serde(default)]
    pub issue_trusted: bool,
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

    /// What is accepted for the issue command of `orca.yaml`.
    #[must_use]
    pub fn issue_consent(command: &str) -> String {
        format!("# issue command\n{command}")
    }

    /// The script of `step`, from the `orca.yaml` of the primary checkout.
    #[must_use]
    pub fn script(&self, step: Step) -> Option<&str> {
        match step {
            Step::Suspend => self.suspend.as_deref(),
            Step::Resume => self.resume.as_deref(),
        }
    }

    /// Put the scripts of the settings beside those of the repository, or in their place, as the command source of
    /// the settings says. Says whether anything that the repository brings is still to run, which has to be accepted.
    pub(crate) fn complete(&mut self, settings: &RepositorySettings) -> bool {
        let setup = settings.setup_source();
        let archive = settings.archive_source();
        // With local scripts only, the tabs of `orca.yaml` open without their commands.
        if setup == CommandSource::LocalOnly {
            for tab in &mut self.tabs {
                tab.command = None;
            }
        }
        let brought = (setup != CommandSource::LocalOnly && self.setup.is_some())
            || (archive != CommandSource::LocalOnly && self.archive.is_some())
            || self.tabs.iter().any(|tab| tab.command.is_some())
            || self.suspend.is_some()
            || self.resume.is_some();
        self.setup = chosen(self.setup.take(), settings.setup.as_deref(), setup);
        self.archive = chosen(self.archive.take(), settings.archive.as_deref(), archive);
        self.agent_waits_for_setup |= settings.agent_start == AgentStart::WaitForSetup;
        let local = settings.issue_command.as_deref();
        if let Some(local) = local.filter(|command| !command.trim().is_empty()) {
            self.issue_command = Some(local.to_owned());
            self.issue_trusted = true;
        }
        brought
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
            issue_command: primary.issue_command,
            issue_trusted: false,
        }
    }
}

fn chosen(shared: Option<String>, local: Option<&str>, source: CommandSource) -> Option<String> {
    let local = local.filter(|script| !script.trim().is_empty());
    match source {
        CommandSource::LocalOnly => local.map(str::to_owned),
        CommandSource::SharedOnly => shared,
        CommandSource::RunBoth => match (shared, local) {
            (Some(shared), Some(local)) => Some(format!("{shared}\n{local}")),
            (shared, local) => shared.or_else(|| local.map(str::to_owned)),
        },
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

    /// Whether anything of the repository was accepted.
    #[must_use]
    pub fn accepted_any(&self, repository: &Path) -> bool {
        self.all()
            .is_ok_and(|all| all.get(repository).is_some_and(|known| !known.is_empty()))
    }

    /// Take back everything that was accepted for a repository: it is asked about again.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn revoke(&self, repository: &Path) -> Result<(), Error> {
        let mut all = self.all()?;
        if all.remove(repository).is_some() {
            self.keep(&all)?;
        }
        Ok(())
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
        self.keep(&all)
    }

    fn keep(&self, all: &BTreeMap<PathBuf, Vec<String>>) -> Result<(), Error> {
        if let Some(directory) = self.file.parent() {
            fs::create_dir_all(directory)?;
        }
        let beside = self.file.with_extension("new");
        let bytes =
            serde_json::to_vec_pretty(all).map_err(|error| Error::Invalid(error.to_string()))?;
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

#[cfg(test)]
mod command_source_tests {
    use super::*;

    fn brought() -> Hooks {
        Hooks {
            setup: Some("shared".to_owned()),
            tabs: vec![DefaultTab {
                title: None,
                command: Some("serve".to_owned()),
                color: None,
            }],
            ..Hooks::default()
        }
    }

    #[test]
    fn the_command_source_decides_which_setup_runs() {
        let run = |command_source, setup: Option<&str>| {
            let mut hooks = brought();
            let asks = hooks.complete(&RepositorySettings {
                setup: setup.map(str::to_owned),
                command_source,
                ..RepositorySettings::default()
            });
            (hooks.setup, hooks.tabs[0].command.is_some(), asks)
        };
        let said = |text: &str| Some(text.to_owned());
        assert_eq!(run(None, None), (said("shared"), true, true));
        // A script written on this computer is the one that runs until something else is chosen.
        assert_eq!(run(None, Some("local")), (said("local"), false, false));
        let shared = Some(CommandSource::SharedOnly);
        assert_eq!(run(shared, Some("local")), (said("shared"), true, true));
        let both = Some(CommandSource::RunBoth);
        assert_eq!(
            run(both, Some("local")),
            (said("shared\nlocal"), true, true)
        );
        let local = Some(CommandSource::LocalOnly);
        assert_eq!(run(local, None), (None, false, false));
    }
}

#[cfg(test)]
mod trust_tests {
    use super::*;

    #[test]
    fn what_was_accepted_of_a_repository_can_be_taken_back() {
        let root = std::env::temp_dir().join(format!("orcxide-revoke-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let trust = Trust::new(root.join("trust.json"));
        let (one, other) = (Path::new("/one"), Path::new("/other"));
        trust.accept(one, "make".to_owned()).expect("kept");
        trust.accept(other, "make".to_owned()).expect("kept");
        trust.revoke(one).expect("taken back");
        assert!(!trust.accepts(one, "make") && !trust.accepted_any(one));
        assert!(trust.accepts(other, "make"));
        let _ = fs::remove_dir_all(&root);
    }
}
