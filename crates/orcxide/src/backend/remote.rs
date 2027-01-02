//! The connection of this process to the daemon.

use crate::i18n::tr;
use std::collections::HashMap;
use std::io::{self, BufReader};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, mpsc};
use std::thread;
use std::time::Duration;

use orcxide_core::{Hooks, Project, ProjectGroup};
use orcxide_protocol::{
    ClientMessage, ConnectError, Frame, Lost, RuntimeDirectory, ScreenWipe, ServerMessage,
    SessionId, SessionInfo, TailPage, TerminalSize, connect, read_frame, write_frame,
};
use orcxide_terminal::{Feeder, Remote, Session, Size, SpawnOptions, Wipe};

use crate::terminal_view::Opened;

/// How long the daemon may take to answer.
const ANSWER: Duration = Duration::from_secs(10);
/// `git` may have to fetch or to check out a large repository.
const CHANGE: Duration = Duration::from_secs(600);

/// Why a session that ran before the daemon restarted cannot be attached to, and what is known of it.
#[derive(Debug)]
pub struct LostSession(pub Lost);

impl std::fmt::Display for LostSession {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(orcxide_protocol::LOST)
    }
}

impl std::error::Error for LostSession {}

/// Said when the daemon did not keep what it was told.
pub const FORGOTTEN: &str = "The daemon that is running is older than this program and did not keep this. `orcxide daemon stop` ends it and its sessions; the next one keeps it.";

/// What a change asks to be kept that the first daemons did not know of.
enum Wanted {
    Parent(PathBuf, PathBuf),
    Group(PathBuf, ProjectGroup),
    Members(PathBuf),
    SharedPaths(PathBuf, Vec<String>),
}

impl Wanted {
    fn of(message: &ClientMessage) -> Vec<Self> {
        match message {
            ClientMessage::SetDetails { path, details, .. } => {
                let parent = details.parent.clone();
                parent
                    .map(|parent| Self::Parent(path.clone(), parent))
                    .into_iter()
                    .collect()
            }
            ClientMessage::ConfigureRepository {
                repository,
                settings,
                ..
            } => {
                let group = settings.group.clone();
                let group = group.map(|group| Self::Group(repository.clone(), group));
                let members =
                    (!settings.members.is_empty()).then(|| Self::Members(repository.clone()));
                let shared = (!settings.shared_paths.is_empty())
                    .then(|| Self::SharedPaths(repository.clone(), settings.shared_paths.clone()));
                group.into_iter().chain(members).chain(shared).collect()
            }
            _ => Vec::new(),
        }
    }

    fn kept(&self, projects: &[Project]) -> bool {
        match self {
            Self::Parent(path, parent) => projects
                .iter()
                .filter_map(|project| project.details.get(path))
                .any(|details| details.parent.as_ref() == Some(parent)),
            Self::Group(repository, group) => projects.iter().any(|project| {
                project.repository.path == *repository
                    && project.repository.settings.group.as_ref() == Some(group)
            }),
            Self::SharedPaths(repository, paths) => projects.iter().any(|project| {
                project.repository.path == *repository
                    && project.repository.settings.shared_paths == *paths
            }),
            Self::Members(repository) => projects.iter().any(|project| {
                project.repository.path == *repository
                    && !project.repository.settings.members.is_empty()
            }),
        }
    }
}

/// What waits for an answer.
/// The directory a change was about, and what is to be said of the base of a worktree.
pub type Made = (PathBuf, Option<orcxide_core::BaseNotice>);

enum Pending {
    /// The session to feed, once its number is known.
    Spawn(Feeder, mpsc::Sender<io::Result<SessionId>>),
    /// Answered when the screen is rebuilt.
    Attach(Feeder, mpsc::Sender<io::Result<SessionId>>),
    Layout(mpsc::Sender<Option<String>>),
    Projects(mpsc::Sender<Vec<Project>>),
    Change(mpsc::Sender<Result<Made, String>>),
    Hooks(mpsc::Sender<Result<Hooks, String>>),
    Sessions(mpsc::Sender<Vec<SessionInfo>>),
    Tail(mpsc::Sender<TailPage>),
}

#[derive(Default)]
struct Waiting {
    requests: HashMap<u64, Pending>,
    sessions: HashMap<SessionId, Feeder>,
    /// Sessions whose screen is being rebuilt, and who waits for that.
    replaying: HashMap<SessionId, mpsc::Sender<io::Result<SessionId>>>,
    lost: bool,
}

fn locked(waiting: &Mutex<Waiting>) -> MutexGuard<'_, Waiting> {
    waiting.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct Client {
    outbox: mpsc::Sender<Frame>,
    waiting: Arc<Mutex<Waiting>>,
    last_request: AtomicU64,
    /// Which daemon this is, as the orchestration names it: its sessions are numbered anew by the next one.
    pub since: String,
    /// Where the daemon listens, which only this user can write to.
    directory: PathBuf,
}

/// When the daemon that serves `directory` was started.
pub fn daemon_since(directory: &RuntimeDirectory) -> String {
    std::fs::metadata(directory.socket())
        .ok()
        .and_then(|socket| socket.modified().ok())
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos())
        .to_string()
}

/// One session, as its terminal sees it.
struct Handle {
    outbox: mpsc::Sender<Frame>,
    session: Arc<OnceLock<SessionId>>,
}

impl Handle {
    fn send(&self, frame: impl FnOnce(SessionId) -> Frame) {
        if let Some(session) = self.session.get() {
            // Fails only when the daemon is gone.
            let _ = self.outbox.send(frame(*session));
        }
    }
}

const fn wire(size: Size) -> TerminalSize {
    TerminalSize {
        columns: size.columns,
        rows: size.rows,
        cell_width: size.cell_width,
        cell_height: size.cell_height,
    }
}

impl Remote for Handle {
    fn input(&self, bytes: Vec<u8>) {
        self.send(|session| Frame::Input(session, bytes));
    }

    fn resize(&self, size: Size) {
        self.send(|session| {
            Frame::message(&ClientMessage::Resize {
                session,
                size: wire(size),
                wipe: None,
            })
        });
    }

    fn wiped(&self, wipe: Wipe, size: Size) {
        let wipe = Some(match wipe {
            Wipe::Clear => ScreenWipe::Clear,
            Wipe::Reset => ScreenWipe::Reset,
        });
        self.send(|session| {
            Frame::message(&ClientMessage::Resize {
                session,
                size: wire(size),
                wipe,
            })
        });
    }

    fn close(&self) {
        self.send(|session| Frame::message(&ClientMessage::Close { session }));
    }
}

impl Client {
    pub fn connect(directory: &RuntimeDirectory) -> Result<Self, ConnectError> {
        let stream = connect(directory)?;
        let reader = stream.try_clone().map_err(ConnectError::Broken)?;
        let (outbox, frames) = mpsc::channel();
        let waiting = Arc::new(Mutex::new(Waiting::default()));
        thread::spawn(move || write(stream, &frames));
        let shared = waiting.clone();
        thread::spawn(move || read(reader, &shared));
        Ok(Self {
            outbox,
            waiting,
            last_request: AtomicU64::new(0),
            since: daemon_since(directory),
            directory: directory.path().to_owned(),
        })
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    fn send(&self, message: &ClientMessage) {
        // Fails only when the daemon is gone.
        let _ = self.outbox.send(Frame::message(message));
    }

    /// Ask, and wait for what the reading thread makes of the answer.
    fn ask<T>(
        &self,
        patience: Duration,
        pending: impl FnOnce(mpsc::Sender<T>) -> Pending,
        message: impl FnOnce(u64) -> ClientMessage,
    ) -> io::Result<T> {
        let request = self.last_request.fetch_add(1, Ordering::Relaxed) + 1;
        let (sender, answer) = mpsc::channel();
        {
            let mut waiting = locked(&self.waiting);
            if waiting.lost {
                return Err(io::Error::other(tr("the daemon is gone")));
            }
            waiting.requests.insert(request, pending(sender));
        }
        self.send(&message(request));
        answer
            .recv_timeout(patience)
            .map_err(|_| io::Error::other(tr("the daemon did not answer")))
    }

    fn terminal(&self, size: Size, session: &Arc<OnceLock<SessionId>>) -> (Opened, Feeder) {
        let handle = Handle {
            outbox: self.outbox.clone(),
            session: session.clone(),
        };
        let (terminal, feeder, events) = Session::remote(size, Box::new(handle));
        ((terminal, events), feeder)
    }

    pub fn spawn(
        &self,
        options: SpawnOptions,
        beside: Option<SessionId>,
        size: Size,
    ) -> io::Result<(Opened, SessionId)> {
        self.start(options, beside, None, size)
    }

    /// Start a program in the place of a session that was lost: it begins where that one was.
    pub fn restore(
        &self,
        options: SpawnOptions,
        lost: SessionId,
        size: Size,
    ) -> io::Result<(Opened, SessionId)> {
        self.start(options, None, Some(lost), size)
    }

    fn start(
        &self,
        options: SpawnOptions,
        beside: Option<SessionId>,
        restores: Option<SessionId>,
        size: Size,
    ) -> io::Result<(Opened, SessionId)> {
        let number = Arc::new(OnceLock::new());
        let (opened, feeder) = self.terminal(size, &number);
        feeder.replayed();
        let session = self.ask(
            ANSWER,
            |answer| Pending::Spawn(feeder, answer),
            |request| ClientMessage::Spawn {
                request,
                command: options.command,
                working_directory: options.working_directory,
                environment: options.environment,
                beside,
                size: wire(size),
                restores,
            },
        )??;
        let _ = number.set(session);
        Ok((opened, session))
    }

    pub fn attach(&self, session: SessionId, size: Size) -> io::Result<Opened> {
        let number = Arc::new(OnceLock::from(session));
        let (opened, feeder) = self.terminal(size, &number);
        self.ask(
            ANSWER,
            |answer| Pending::Attach(feeder, answer),
            |request| ClientMessage::Attach { request, session },
        )??;
        Ok(opened)
    }

    /// Whether the daemon leaves a question unanswered for longer than `patience`; `None` when it cannot be asked.
    pub fn stalled(&self, patience: Duration) -> Option<bool> {
        let request = self.last_request.fetch_add(1, Ordering::Relaxed) + 1;
        let (sender, answer) = mpsc::channel();
        {
            let mut waiting = locked(&self.waiting);
            if waiting.lost {
                return None;
            }
            waiting.requests.insert(request, Pending::Sessions(sender));
        }
        self.send(&ClientMessage::List { request });
        match answer.recv_timeout(patience) {
            Ok(_) => Some(false),
            Err(mpsc::RecvTimeoutError::Timeout) => Some(true),
            Err(mpsc::RecvTimeoutError::Disconnected) => None,
        }
    }

    /// The sessions that run. The daemon answers in order, so what was sent before has arrived too.
    pub fn sessions(&self) -> io::Result<Vec<SessionId>> {
        let terminals = self.terminals()?;
        Ok(terminals.into_iter().map(|t| t.session).collect())
    }

    /// Hang a session up, without having attached to it.
    pub fn close(&self, session: SessionId) {
        self.send(&ClientMessage::Close { session });
    }

    /// The sessions that run, with where each is and what it is called.
    pub fn terminals(&self) -> io::Result<Vec<SessionInfo>> {
        self.ask(ANSWER, Pending::Sessions, |request| ClientMessage::List {
            request,
        })
    }

    /// The lines of a session by their numbers. It hangs up when the daemon is from before this.
    pub fn tail(
        &self,
        session: SessionId,
        cursor: Option<u64>,
        limit: usize,
    ) -> io::Result<TailPage> {
        self.ask(ANSWER, Pending::Tail, |request| ClientMessage::Tail {
            request,
            session,
            cursor,
            limit,
        })
    }

    pub fn layout(&self) -> io::Result<Option<String>> {
        self.ask(ANSWER, Pending::Layout, |request| {
            ClientMessage::GetLayout { request }
        })
    }

    pub fn projects(&self) -> io::Result<Vec<Project>> {
        self.ask(CHANGE, Pending::Projects, |request| {
            ClientMessage::Projects { request }
        })
    }

    /// Ask for a change to the repositories, and say what it was about.
    pub fn change(&self, message: impl FnOnce(u64) -> ClientMessage) -> Result<Made, String> {
        let mut wanted = Vec::new();
        let made = self
            .ask(CHANGE, Pending::Change, |request| {
                let message = message(request);
                wanted = Wanted::of(&message);
                message
            })
            .map_err(|error| error.to_string())??;
        // A daemon that is older than a field reads the message without it and says that all went well.
        if !wanted.is_empty() {
            let projects = self.projects().map_err(|error| error.to_string())?;
            if !wanted.iter().all(|wanted| wanted.kept(&projects)) {
                return Err(tr(FORGOTTEN).to_owned());
            }
        }
        Ok(made)
    }

    pub fn hooks(&self, repository: PathBuf, path: PathBuf) -> Result<Hooks, String> {
        self.ask(CHANGE, Pending::Hooks, |request| ClientMessage::Hooks {
            request,
            repository,
            path,
        })
        .map_err(|error| error.to_string())?
    }

    pub fn set_layout(&self, layout: String) {
        self.send(&ClientMessage::SetLayout { layout });
    }
}

fn write(mut stream: UnixStream, frames: &mpsc::Receiver<Frame>) {
    while let Ok(frame) = frames.recv() {
        if write_frame(&mut stream, &frame).is_err() {
            break;
        }
    }
    // The client is gone: end the reading too.
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

fn read(stream: UnixStream, waiting: &Mutex<Waiting>) {
    let mut reader = BufReader::new(stream);
    loop {
        match read_frame(&mut reader) {
            Ok(Some(Frame::Output(session, bytes))) => {
                if let Some(feeder) = locked(waiting).sessions.get(&session) {
                    feeder.output(&bytes);
                }
            }
            Ok(Some(Frame::Message(payload))) => {
                let Ok(message) = Frame::parse(&payload) else {
                    break;
                };
                take(message, &mut locked(waiting));
            }
            // Only clients send input.
            Ok(Some(Frame::Input(..)) | None) | Err(_) => break,
        }
    }
    let mut waiting = locked(waiting);
    waiting.lost = true;
    // Dropping the senders ends the waiting.
    waiting.requests.clear();
    waiting.replaying.clear();
    for feeder in waiting.sessions.values() {
        feeder.lost();
    }
}

fn take(message: ServerMessage, waiting: &mut Waiting) {
    match message {
        ServerMessage::Spawned {
            request,
            session,
            process,
        } => {
            if let Some(Pending::Spawn(feeder, answer)) = waiting.requests.remove(&request) {
                if let Some(process) = process {
                    feeder.started(process);
                }
                waiting.sessions.insert(session, feeder);
                let _ = answer.send(Ok(session));
            }
        }
        ServerMessage::Attached {
            request,
            session,
            size,
            process,
        } => {
            if let Some(Pending::Attach(feeder, answer)) = waiting.requests.remove(&request) {
                if let Some(process) = process {
                    feeder.started(process);
                }
                feeder.resize(Size {
                    columns: size.columns,
                    rows: size.rows,
                    cell_width: size.cell_width,
                    cell_height: size.cell_height,
                });
                waiting.sessions.insert(session, feeder);
                waiting.replaying.insert(session, answer);
            }
        }
        ServerMessage::Resized { session, size } => {
            if let Some(feeder) = waiting.sessions.get(&session) {
                feeder.resize(Size {
                    columns: size.columns,
                    rows: size.rows,
                    cell_width: size.cell_width,
                    cell_height: size.cell_height,
                });
            }
        }
        ServerMessage::Replayed { session } => {
            if let Some(feeder) = waiting.sessions.get(&session) {
                feeder.replayed();
            }
            if let Some(answer) = waiting.replaying.remove(&session) {
                let _ = answer.send(Ok(session));
            }
        }
        ServerMessage::Refused {
            request,
            reason,
            lost,
        } => refused(waiting.requests.remove(&request), reason, lost),
        ServerMessage::Projects { request, projects } => {
            if let Some(Pending::Projects(answer)) = waiting.requests.remove(&request) {
                let _ = answer.send(projects);
            }
        }
        ServerMessage::Hooks { request, hooks } => {
            if let Some(Pending::Hooks(answer)) = waiting.requests.remove(&request) {
                let _ = answer.send(Ok(hooks));
            }
        }
        ServerMessage::Changed {
            request,
            path,
            notice,
        } => {
            if let Some(Pending::Change(answer)) = waiting.requests.remove(&request) {
                let _ = answer.send(Ok((path, notice)));
            }
        }
        ServerMessage::Layout { request, layout } => {
            if let Some(Pending::Layout(answer)) = waiting.requests.remove(&request) {
                let _ = answer.send(layout);
            }
        }
        ServerMessage::Exited { session } => {
            if let Some(feeder) = waiting.sessions.remove(&session) {
                feeder.exited();
            }
        }
        ServerMessage::Sessions { request, sessions } => {
            if let Some(Pending::Sessions(answer)) = waiting.requests.remove(&request) {
                let _ = answer.send(sessions);
            }
        }
        ServerMessage::Tail { request, page } => {
            if let Some(Pending::Tail(answer)) = waiting.requests.remove(&request) {
                let _ = answer.send(page);
            }
        }
        ServerMessage::Hello { .. } => {}
    }
}

/// Tell who waits for an answer that there is none.
fn refused(pending: Option<Pending>, reason: String, lost: Option<Lost>) {
    match pending {
        Some(Pending::Attach(_, answer)) if lost.is_some() => {
            let lost = LostSession(lost.unwrap_or_default());
            let _ = answer.send(Err(io::Error::other(lost)));
        }
        Some(Pending::Spawn(_, answer) | Pending::Attach(_, answer)) => {
            let _ = answer.send(Err(io::Error::other(reason)));
        }
        Some(Pending::Change(answer)) => {
            let _ = answer.send(Err(reason));
        }
        Some(Pending::Hooks(answer)) => {
            let _ = answer.send(Err(reason));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
