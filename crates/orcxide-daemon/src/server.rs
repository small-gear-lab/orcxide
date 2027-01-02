//! The sessions, and the socket they are reached over.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use orcxide_core::{Job, Places, Projects};
use orcxide_protocol::{
    ClientMessage, Frame, Lost, RuntimeDirectory, STATUS_VARIABLE, ScreenWipe, ServerMessage,
    SessionId, SessionInfo, TerminalSize,
};
use orcxide_terminal::{
    Event, SCROLLBACK_BYTES, SCROLLBACK_ROWS, Session, Size, SpawnOptions, Wipe, reached, said_full,
};

use crate::client;
use crate::conversation::conversation;
use crate::keeper::{Keeper, SCREENS_EVERY, TICK};
use crate::log::{ClientId, Log, Outbox, locked};

/// Who asks for a session, and which lost one it stands for.
#[derive(Clone, Copy)]
struct Asked {
    request: u64,
    client: ClientId,
    restores: Option<SessionId>,
}

struct Entry {
    session: Session,
    /// What the program calls the terminal.
    title: Option<String>,
    log: Arc<Mutex<Log>>,
    /// How much output was written out to disk.
    kept: usize,
    /// Where the agent in the terminal reports.
    reports_in: Option<PathBuf>,
}

pub struct State {
    sessions: Arc<Mutex<BTreeMap<SessionId, Entry>>>,
    last_session: AtomicU64,
    /// The sessions that are over, so that they are not taken for ones that never were.
    ended: Arc<Mutex<BTreeSet<SessionId>>>,
    layout: Mutex<Option<String>>,
    /// The open connections, to close them when the daemon stops.
    connections: Mutex<HashMap<ClientId, UnixStream>>,
    stopping: AtomicBool,
    directory: RuntimeDirectory,
    projects: Arc<Projects>,
    keeper: Mutex<Keeper>,
    /// Whether what there is to bring back is written to disk.
    keeps: bool,
}

const fn size(size: TerminalSize) -> Size {
    Size {
        columns: if size.columns < 2 { 2 } else { size.columns },
        rows: if size.rows < 1 { 1 } else { size.rows },
        cell_width: size.cell_width,
        cell_height: size.cell_height,
    }
}

const fn terminal_size(size: Size) -> TerminalSize {
    TerminalSize {
        columns: size.columns,
        rows: size.rows,
        cell_width: size.cell_width,
        cell_height: size.cell_height,
    }
}

/// A client that is gone cannot be answered, and needs no answer.
/// Give a new terminal the variables of its project. What it was asked with is said later, so it wins.
fn add_project_environment(projects: &Projects, options: &mut SpawnOptions) {
    let directory = options.working_directory.as_deref();
    let own = projects.terminal_environment(directory, &options.environment);
    options.environment.splice(0..0, own);
}

fn answer(outbox: &Outbox, message: &ServerMessage) {
    let _ = outbox.send(Frame::message(message));
}

const fn refused(request: u64, reason: String, lost: Option<Lost>) -> ServerMessage {
    ServerMessage::Refused {
        request,
        reason,
        lost,
    }
}

fn changed(request: u64, result: Result<PathBuf, orcxide_core::Error>) -> ServerMessage {
    match result {
        Ok(path) => ServerMessage::Changed {
            request,
            path,
            notice: None,
        },
        Err(error) => ServerMessage::Refused {
            request,
            reason: error.to_string(),
            lost: None,
        },
    }
}

impl State {
    pub fn input(&self, session: SessionId, bytes: Vec<u8>) {
        if let Some(entry) = locked(&self.sessions).get(&session) {
            entry.session.input(bytes);
        }
    }

    pub fn forget(&self, client: ClientId) {
        for entry in locked(&self.sessions).values() {
            locked(&entry.log).unsubscribe(client);
        }
        locked(&self.connections).remove(&client);
    }

    pub fn handle(&self, message: ClientMessage, client: ClientId, outbox: &Outbox) {
        match message {
            ClientMessage::Hello { .. } => {}
            ClientMessage::Spawn {
                request,
                command,
                working_directory,
                environment,
                beside,
                size: wanted,
                restores,
            } => {
                let working_directory = beside
                    .and_then(|other| {
                        let sessions = locked(&self.sessions);
                        sessions.get(&other)?.session.working_directory()
                    })
                    .or(working_directory);
                let options = SpawnOptions {
                    command,
                    working_directory,
                    environment,
                };
                let asked = Asked {
                    request,
                    client,
                    restores,
                };
                self.spawn(asked, options, size(wanted), outbox);
            }
            ClientMessage::Attach { request, session } => {
                self.attach(request, session, client, outbox);
            }
            ClientMessage::Resize {
                session,
                size: wanted,
                wipe,
            } => self.resize(session, size(wanted), wipe, client),
            ClientMessage::Close { session } => {
                // Dropping the session hangs the process up.
                locked(&self.sessions).remove(&session);
            }
            ClientMessage::Tail {
                request,
                session,
                cursor,
                limit,
            } => {
                let log = locked(&self.sessions)
                    .get(&session)
                    .map(|entry| entry.log.clone());
                match log {
                    Some(log) => {
                        let page = locked(&log).page(cursor, limit);
                        answer(outbox, &ServerMessage::Tail { request, page });
                    }
                    None => answer(
                        outbox,
                        &refused(request, "there is no such session".to_owned(), None),
                    ),
                }
            }
            ClientMessage::List { request } => {
                let sessions = locked(&self.sessions)
                    .iter()
                    .map(|(id, entry)| SessionInfo {
                        session: *id,
                        size: terminal_size(entry.session.size()),
                        working_directory: entry.session.working_directory(),
                        title: entry.title.clone(),
                        process: entry.session.process(),
                        shown: Some(locked(&entry.log).watched()),
                        status: entry.reports_in.clone(),
                    })
                    .collect();
                answer(outbox, &ServerMessage::Sessions { request, sessions });
            }
            ClientMessage::SetLayout { layout } => {
                let mut keeper = locked(&self.keeper);
                *locked(&self.layout) = Some(layout);
                keeper.laid_out();
            }
            ClientMessage::GetLayout { request } => {
                let layout = locked(&self.layout).clone();
                answer(outbox, &ServerMessage::Layout { request, layout });
            }
            ClientMessage::Stop => self.stop(),
            other => self.handle_repositories(other, outbox),
        }
    }

    fn resize(&self, session: SessionId, size: Size, wipe: Option<ScreenWipe>, by: ClientId) {
        if let Some(entry) = locked(&self.sessions).get_mut(&session) {
            entry.session.resize(size);
            let now = terminal_size(entry.session.size());
            locked(&entry.log).resized(now);
            let wipe = wipe.map(|wipe| match wipe {
                ScreenWipe::Clear => Wipe::Clear,
                ScreenWipe::Reset => Wipe::Reset,
            });
            if let Some(wipe) = wipe {
                entry.session.wipe_here(wipe, |sequences| {
                    locked(&entry.log).wiped(session, sequences, by);
                });
            }
        }
    }

    fn handle_repositories(&self, message: ClientMessage, outbox: &Outbox) {
        match message {
            ClientMessage::Projects { request } => {
                self.in_background(outbox, move |projects| ServerMessage::Projects {
                    request,
                    projects: projects.list(),
                });
            }
            ClientMessage::AddRepository { request, directory } => {
                self.in_background(outbox, move |projects| {
                    changed(request, projects.add(&directory).map(|r| r.path))
                });
            }
            ClientMessage::ForgetRepository {
                request,
                repository,
            } => self.in_background(outbox, move |projects| {
                changed(request, projects.forget(&repository).map(|()| repository))
            }),
            ClientMessage::ConfigureRepository {
                request,
                repository,
                name,
                settings,
            } => self.in_background(outbox, move |projects| {
                let done = projects.configure(&repository, &name, *settings);
                changed(request, done.map(|()| repository))
            }),
            ClientMessage::CreateWorktree {
                request,
                repository,
                wanted,
                watch,
            } => self.in_background(outbox, move |projects| {
                match projects.create_watched(&repository, &wanted, &Job::new(watch)) {
                    Ok((made, notice)) => ServerMessage::Changed {
                        request,
                        path: made.path,
                        notice,
                    },
                    Err(error) => changed(request, Err(error)),
                }
            }),
            ClientMessage::RemoveWorktree {
                request,
                repository,
                path,
                how,
            } => self.in_background(outbox, move |projects| {
                changed(
                    request,
                    projects.remove(&repository, &path, how).map(|_| path),
                )
            }),
            ClientMessage::Hooks {
                request,
                repository,
                path,
            } => self.in_background(outbox, move |projects| {
                match projects.hooks(&repository, &path) {
                    Ok(hooks) => ServerMessage::Hooks { request, hooks },
                    Err(error) => ServerMessage::Refused {
                        request,
                        reason: error.to_string(),
                        lost: None,
                    },
                }
            }),
            ClientMessage::SetDetails {
                request,
                path,
                details,
            } => self.in_background(outbox, move |projects| {
                changed(request, projects.set_details(&path, details).map(|()| path))
            }),
            ClientMessage::AcceptHooks {
                request,
                repository,
                commands,
                revoke,
            } => self.in_background(outbox, move |projects| {
                let done = if revoke {
                    projects.revoke(&repository)
                } else {
                    projects.accept(&repository, commands)
                };
                changed(request, done.map(|()| repository))
            }),
            _ => {}
        }
    }

    /// `git` can take long, and the other messages of the client must not wait for it.
    fn in_background(
        &self,
        outbox: &Outbox,
        work: impl FnOnce(&Projects) -> ServerMessage + Send + 'static,
    ) {
        let projects = self.projects.clone();
        let outbox = outbox.clone();
        thread::spawn(move || answer(&outbox, &work(&projects)));
    }

    fn spawn(&self, asked: Asked, mut options: SpawnOptions, size: Size, outbox: &Outbox) {
        let Asked {
            request,
            client,
            restores,
        } = asked;
        if let Some(kept) = restores.and_then(|lost| locked(&self.keeper).lost(lost).cloned())
            && let Some(directory) = kept.directory.filter(|directory| directory.is_dir())
        {
            options.working_directory = Some(directory);
        }
        // One that brings a lost terminal back takes no new place.
        let running = locked(&self.sessions).len();
        if let Some(most) = reached(&mut options, running)
            && restores.is_none()
        {
            answer(outbox, &refused(request, said_full(most), None));
            return;
        }
        add_project_environment(&self.projects, &mut options);
        let id = self.last_session.fetch_add(1, Ordering::Relaxed) + 1;
        let log = Arc::new(Mutex::new(Log::default()));
        locked(&log).resized(terminal_size(size));
        let tap = log.clone();
        options
            .environment
            .push(("ORCXIDE_TERMINAL_HANDLE".to_owned(), format!("term_{id}")));
        let screen = restores.map_or_else(Vec::new, |lost| locked(&self.keeper).screen(lost));
        let reports_in = options
            .environment
            .iter()
            .find(|(name, _)| name == STATUS_VARIABLE)
            .map(|(_, file)| PathBuf::from(file));
        let spawned = Session::spawn_after(options, size, &screen, move |bytes| {
            locked(&tap).output(id, bytes);
        });
        match spawned {
            Ok((session, events)) => {
                let process = session.process();
                let entry = Entry {
                    session,
                    title: None,
                    log: log.clone(),
                    kept: 0,
                    reports_in,
                };
                locked(&self.sessions).insert(id, entry);
                if let Some(lost) = restores {
                    locked(&self.keeper).brought_back(lost, id, &screen);
                }
                {
                    // What the process wrote already is sent first, and nothing comes between it and the rest.
                    let mut held = locked(&log);
                    let (written, _) = held.kept();
                    answer(
                        outbox,
                        &ServerMessage::Spawned {
                            request,
                            session: id,
                            process,
                        },
                    );
                    if !written.is_empty() {
                        let _ = outbox.send(Frame::Output(id, written));
                    }
                    held.subscribe(client, outbox.clone());
                }
                let sessions = self.sessions.clone();
                let ended = self.ended.clone();
                thread::spawn(move || {
                    while let Ok(event) = events.recv_blocking() {
                        // A title in which orcxide is told something is none of the terminal.
                        if let Event::Title(title) = &event
                            && !title.starts_with("orcxide-")
                            && let Some(entry) = locked(&sessions).get_mut(&id)
                        {
                            entry.title = Some(title.clone()).filter(|t| !t.is_empty());
                        }
                        if event == Event::Exited {
                            // Gone before it is told, so that who asks for the list after that does not find it.
                            locked(&ended).insert(id);
                            locked(&sessions).remove(&id);
                            locked(&log)
                                .send(&Frame::message(&ServerMessage::Exited { session: id }));
                            break;
                        }
                    }
                });
            }
            Err(error) => {
                let reason = format!("could not start the program: {error}");
                answer(outbox, &refused(request, reason, None));
            }
        }
    }

    // The session must not end while its screen is sent.
    #[allow(clippy::significant_drop_tightening)]
    fn attach(&self, request: u64, session: SessionId, client: ClientId, outbox: &Outbox) {
        let sessions = locked(&self.sessions);
        let Some(entry) = sessions.get(&session) else {
            // The keeper is never waited for while the sessions are held.
            drop(sessions);
            let ended = locked(&self.ended).contains(&session);
            let lost = locked(&self.keeper).lost(session).cloned();
            let reason = if ended {
                orcxide_protocol::ENDED
            } else if lost.is_some() {
                orcxide_protocol::LOST
            } else {
                "there is no such session"
            };
            answer(outbox, &refused(request, reason.to_owned(), lost));
            return;
        };
        let size = terminal_size(entry.session.size());
        // Asked before the log is locked: the output takes the screen first and the log second.
        let modes = entry.session.restoring_sequences();
        let mut log = locked(&entry.log);
        let (mut kept, cut) = log.kept();
        let (first, later) = log.sizes();
        answer(
            outbox,
            &ServerMessage::Attached {
                request,
                session,
                size: first.unwrap_or(size),
                process: entry.session.process(),
            },
        );
        // What set up the modes may be in what was cut off.
        let mut prefix = if cut { modes.before } else { Vec::new() };
        let mut sent = 0;
        for (at, size) in later {
            let at = at.min(kept.len());
            let part = [std::mem::take(&mut prefix), kept[sent..at].to_vec()].concat();
            let _ = outbox.send(Frame::Output(session, part));
            answer(outbox, &ServerMessage::Resized { session, size });
            sent = at;
        }
        kept.drain(..sent);
        let after = if cut { modes.after } else { Vec::new() };
        let _ = outbox.send(Frame::Output(session, [prefix, kept, after].concat()));
        answer(outbox, &ServerMessage::Replayed { session });
        log.subscribe(client, outbox.clone());
    }

    /// Write out the screens that changed.
    fn keep_screens(&self) {
        let mut screens = Vec::new();
        for (id, entry) in locked(&self.sessions).iter_mut() {
            let written = locked(&entry.log).written();
            if written != entry.kept
                && let Some(screen) = entry.session.scrollback(SCROLLBACK_ROWS, SCROLLBACK_BYTES)
            {
                entry.kept = written;
                screens.push((*id, screen));
            }
        }
        // Not under the lock of the sessions, which every key that is typed waits for.
        for (id, screen) in screens {
            locked(&self.keeper).keep_screen(id, &screen);
        }
    }

    /// Remember what there is to bring back.
    fn keep(&self) {
        // Held over all of it, so that a layout told meanwhile is not mixed with sessions from before it.
        let mut keeper = locked(&self.keeper);
        let layout = locked(&self.layout).clone();
        let running = locked(&self.sessions)
            .iter()
            .map(|(id, entry)| {
                let kept = Lost {
                    directory: entry.session.working_directory(),
                    conversation: conversation(&entry.session, entry.reports_in.as_deref()),
                };
                (*id, kept)
            })
            .collect();
        let last_session = self.last_session.load(Ordering::Relaxed);
        keeper.keep(last_session, layout, running, Instant::now());
    }

    fn stop(&self) {
        // While the sessions still run.
        if self.keeps {
            self.keep_screens();
            self.keep();
            locked(&self.keeper).finish();
        }
        self.stopping.store(true, Ordering::SeqCst);
        // Wakes the loop that accepts.
        let _ = UnixStream::connect(self.directory.socket());
    }
}

/// The lock of the one daemon of a directory. It is unlocked by name, not only closed with its file: a child that is
/// being started holds a copy of the file until it runs its program, and the lock would stay taken for that long.
struct Lock(File);

impl Lock {
    /// `None` when another daemon holds it.
    fn take(path: &Path) -> io::Result<Option<Self>> {
        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(fs::TryLockError::WouldBlock) => Ok(None),
            Err(fs::TryLockError::Error(error)) => Err(error),
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if let Err(error) = self.0.unlock() {
            eprintln!("orcxide daemon: the lock could not be released: {error}");
        }
    }
}

/// Run the daemon until a client asks it to stop. `Ok(false)` when another daemon runs already.
///
/// # Errors
///
/// When the directory, the lock or the socket cannot be made.
pub fn serve(directory: &RuntimeDirectory, places: Places) -> io::Result<bool> {
    run(directory, places, true)
}

/// [`serve`], writing nothing of the sessions to disk when `keeps` is not set.
pub fn run(directory: &RuntimeDirectory, places: Places, keeps: bool) -> io::Result<bool> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory.path())?;
    // Fails for a directory of somebody else.
    fs::set_permissions(directory.path(), Permissions::from_mode(0o700))?;

    // Held as long as the daemon lives. The kernel releases it when the daemon ends without doing so.
    let Some(lock) = Lock::take(&directory.lock())? else {
        return Ok(false);
    };
    // Only the holder of the lock may touch the socket: what is there is left over.
    match fs::remove_file(directory.socket()) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let (keeper, kept) = Keeper::open(places.registry.with_file_name("sessions"));
    let listener = UnixListener::bind(directory.socket())?;

    let state = Arc::new(State {
        sessions: Arc::default(),
        last_session: AtomicU64::new(kept.last_session),
        ended: Arc::default(),
        layout: Mutex::new(kept.layout),
        keeper: Mutex::new(keeper),
        connections: Mutex::new(HashMap::new()),
        stopping: AtomicBool::new(false),
        directory: directory.clone(),
        projects: Arc::new(Projects::open(places).map_err(io::Error::other)?),
        keeps,
    });
    let kept = state.clone();
    thread::spawn(move || {
        for tick in (1_u32..).take_while(|_| kept.keeps) {
            thread::sleep(TICK);
            if kept.stopping.load(Ordering::SeqCst) {
                break;
            }
            if tick.is_multiple_of(SCREENS_EVERY) {
                kept.keep_screens();
            }
            kept.keep();
        }
    });
    for (client, stream) in (1..).zip(listener.incoming()) {
        if state.stopping.load(Ordering::SeqCst) {
            break;
        }
        let stream = stream?;
        if let Ok(copy) = stream.try_clone() {
            locked(&state.connections).insert(client, copy);
        }
        let state = state.clone();
        thread::spawn(move || {
            if let Err(error) = client::run(stream, client, &state) {
                eprintln!("orcxide daemon: client {client}: {error}");
            }
        });
    }
    locked(&state.sessions).clear();
    // While the socket still listens and the clients are still connected: whoever sees the daemon gone can start
    // another one.
    drop(lock);
    for stream in locked(&state.connections).values() {
        let _ = stream.shutdown(std::net::Shutdown::Both);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_is_free_although_a_copy_of_its_file_is_still_open() {
        let path = std::env::temp_dir().join(format!("orcxide-lock-{}", std::process::id()));
        let lock = Lock::take(&path).expect("lock").expect("free");
        // What a child has between its start and its program.
        let copy = lock.0.try_clone().expect("copy");
        assert!(Lock::take(&path).expect("lock").is_none());
        drop(lock);
        assert!(Lock::take(&path).expect("lock").is_some());
        drop(copy);
        let _ = fs::remove_file(path);
    }
}
