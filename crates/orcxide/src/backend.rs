//! Where the programs of the panes run: in the daemon, or else in this process.

mod remote;

use crate::i18n::{tr, trf};
use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use orcxide_core::words;
use orcxide_core::{
    Details, Hooks, NewWorktree, Places, Project, Projects, Removal, RepositorySettings,
};
use orcxide_protocol::{
    ClientMessage, ConnectError, Lost, RuntimeDirectory, SessionId, runtime_directory,
};
use orcxide_terminal::{Session, SpawnOptions};

use remote::LostSession;
pub use remote::{Client, Made, daemon_since};

use crate::saved::Saved;
use crate::terminal_view::{FIRST_SIZE, Opened};

/// How long a daemon that was just started may take to answer.
const START: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub enum Backend {
    /// The programs end with the window.
    Local(Option<Arc<Projects>>),
    Daemon(Arc<Client>),
}

/// Why a session cannot be attached to.
pub enum Missing {
    /// It ran before the daemon restarted, and can be brought back.
    Lost(Lost),
    Gone,
}

fn named(spawned: io::Result<(Opened, SessionId)>) -> (io::Result<Opened>, Option<SessionId>) {
    match spawned {
        Ok((opened, session)) => (Ok(opened), Some(session)),
        Err(error) => (Err(error), None),
    }
}

/// A change to the repositories.
#[derive(Debug, Clone)]
pub enum Change {
    Add(PathBuf),
    Details {
        path: PathBuf,
        details: Details,
    },
    Accept {
        repository: PathBuf,
        commands: String,
    },
    Forget(PathBuf),
    Configure {
        repository: PathBuf,
        name: String,
        settings: RepositorySettings,
    },
    Create {
        repository: PathBuf,
        wanted: NewWorktree,
    },
    Remove {
        repository: PathBuf,
        path: PathBuf,
        how: Removal,
    },
}

/// The repositories, apart from the backend so that `git` can be waited for on another thread.
#[derive(Clone)]
pub enum Repositories {
    Local(Option<Arc<Projects>>),
    Daemon(Arc<Client>),
}

impl Repositories {
    pub fn list(&self) -> Vec<Project> {
        match self {
            Self::Local(projects) => projects.as_ref().map_or_default(|p| p.list()),
            Self::Daemon(client) => client.projects().unwrap_or_default(),
        }
    }

    pub fn hooks(&self, repository: PathBuf, path: PathBuf) -> Result<Hooks, String> {
        match self {
            Self::Local(projects) => projects
                .as_ref()
                .ok_or_else(|| tr("there is no home directory"))?
                .hooks(&repository, &path)
                .map_err(|error| error.to_string()),
            Self::Daemon(client) => client
                .hooks(repository, path)
                .map_err(|error| words::again(&error)),
        }
    }

    /// Make a change, and say which directory it was about.
    pub fn change(&self, change: Change) -> Result<PathBuf, String> {
        self.change_noting(change).map(|(path, _)| path)
    }

    /// [`Self::change`], with what is to be said of the base of a worktree that was made.
    pub fn change_noting(&self, change: Change) -> Result<Made, String> {
        match self {
            Self::Local(projects) => {
                let projects = projects
                    .as_ref()
                    .ok_or_else(|| tr("there is no home directory"))?;
                let mut notice = None;
                match change {
                    Change::Add(directory) => projects.add(&directory).map(|r| r.path),
                    Change::Details { path, details } => {
                        projects.set_details(&path, details).map(|()| path)
                    }
                    Change::Accept {
                        repository,
                        commands,
                    } => projects.accept(&repository, commands).map(|()| repository),
                    Change::Forget(repository) => projects.forget(&repository).map(|()| repository),
                    Change::Configure {
                        repository,
                        name,
                        settings,
                    } => projects
                        .configure(&repository, &name, settings)
                        .map(|()| repository),
                    Change::Create { repository, wanted } => projects
                        .create_noting(&repository, &wanted)
                        .map(|(made, told)| {
                            notice = told;
                            made.path
                        }),
                    Change::Remove {
                        repository,
                        path,
                        how,
                    } => projects.remove(&repository, &path, how).map(|_| path),
                }
                .map(|path| (path, notice))
                .map_err(|error| error.to_string())
            }
            Self::Daemon(client) => client
                .change(|request| match change {
                    Change::Add(directory) => ClientMessage::AddRepository { request, directory },
                    Change::Details { path, details } => ClientMessage::SetDetails {
                        request,
                        path,
                        details,
                    },
                    Change::Accept {
                        repository,
                        commands,
                    } => ClientMessage::AcceptHooks {
                        request,
                        repository,
                        commands,
                    },
                    Change::Forget(repository) => ClientMessage::ForgetRepository {
                        request,
                        repository,
                    },
                    Change::Configure {
                        repository,
                        name,
                        settings,
                    } => ClientMessage::ConfigureRepository {
                        request,
                        repository,
                        name,
                        settings,
                    },
                    Change::Create { repository, wanted } => ClientMessage::CreateWorktree {
                        request,
                        repository,
                        wanted,
                    },
                    Change::Remove {
                        repository,
                        path,
                        how,
                    } => ClientMessage::RemoveWorktree {
                        request,
                        repository,
                        path,
                        how,
                    },
                })
                .map_err(|error| words::again(&error)),
        }
    }
}

/// Start a program in this process, with the variables of its project as the daemon gives them.
fn spawn_here(projects: Option<&Projects>, mut options: SpawnOptions) -> io::Result<Opened> {
    if let Some(projects) = projects {
        let directory = options.working_directory.as_deref();
        let own = projects.terminal_environment(directory, &options.environment);
        options.environment.splice(0..0, own);
    }
    Session::spawn(options, FIRST_SIZE)
}

impl Backend {
    /// The daemon, started when none runs. When that fails, say why and run the programs here.
    pub fn daemon_or_local() -> Self {
        match Self::daemon() {
            Ok(client) => Self::Daemon(Arc::new(client)),
            Err(error) => {
                eprintln!("orcxide: {error}; the programs will end with the window");
                let projects = Places::of_user().and_then(|places| {
                    Projects::open(places)
                        .map_err(|error| eprintln!("orcxide: {error}"))
                        .ok()
                });
                Self::Local(projects.map(Arc::new))
            }
        }
    }

    pub fn repositories(&self) -> Repositories {
        match self {
            Self::Local(projects) => Repositories::Local(projects.clone()),
            Self::Daemon(client) => Repositories::Daemon(client.clone()),
        }
    }

    /// The daemon, started when none runs.
    pub fn daemon() -> Result<Client, String> {
        let directory =
            runtime_directory().ok_or_else(|| tr("there is no directory for the daemon"))?;
        match Client::connect(&directory) {
            Err(ConnectError::Absent(_)) => {}
            other => return other.map_err(|error| error.to_string()),
        }
        start(&directory)
            .map_err(|error| trf("the daemon could not be started: {}", &[&error.to_string()]))?;
        let deadline = Instant::now() + START;
        loop {
            match Client::connect(&directory) {
                Err(ConnectError::Absent(_)) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                other => return other.map_err(|error| error.to_string()),
            }
        }
    }

    /// Start a program, and name its session when it has one in the daemon.
    pub fn spawn(
        &self,
        options: SpawnOptions,
        beside: Option<SessionId>,
    ) -> (io::Result<Opened>, Option<SessionId>) {
        match self {
            Self::Local(projects) => (spawn_here(projects.as_deref(), options), None),
            Self::Daemon(client) => named(client.spawn(options, beside, FIRST_SIZE)),
        }
    }

    /// The same in the place of a session that was lost.
    pub fn restore(
        &self,
        options: SpawnOptions,
        lost: SessionId,
    ) -> (io::Result<Opened>, Option<SessionId>) {
        match self {
            Self::Local(projects) => (spawn_here(projects.as_deref(), options), None),
            Self::Daemon(client) => named(client.restore(options, lost, FIRST_SIZE)),
        }
    }

    /// The session, when it still lives.
    pub fn attach(&self, session: SessionId) -> Result<Opened, Missing> {
        match self {
            Self::Local(_) => Err(Missing::Gone),
            Self::Daemon(client) => client.attach(session, FIRST_SIZE).map_err(|error| {
                let lost = error
                    .get_ref()
                    .and_then(|e| e.downcast_ref::<LostSession>());
                lost.map_or(Missing::Gone, |lost| Missing::Lost(lost.0.clone()))
            }),
        }
    }

    pub fn load_layout(&self) -> Option<Saved> {
        match self {
            Self::Local(_) => None,
            // A layout of another version of this program is not an error.
            Self::Daemon(client) => serde_json::from_str(&client.layout().ok()??).ok(),
        }
    }

    pub fn save_layout(&self, saved: &Saved) {
        if let Self::Daemon(client) = self
            && let Ok(layout) = serde_json::to_string(saved)
        {
            client.set_layout(layout);
        }
    }
}

/// Run `orcxide daemon` apart from this process, so that it stays when the window is closed.
fn start(directory: &RuntimeDirectory) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    use std::os::unix::process::CommandExt as _;

    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory.path())?;
    let log = std::fs::File::options()
        .create(true)
        .append(true)
        .open(directory.path().join("daemon.log"))?;
    let mut child = Command::new(std::env::current_exe()?)
        .arg("daemon")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        // Signals for the terminal this window was started from do not reach it.
        .process_group(0)
        .spawn()?;
    thread::spawn(move || child.wait());
    Ok(())
}
