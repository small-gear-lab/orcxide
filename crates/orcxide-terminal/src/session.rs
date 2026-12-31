//! A running process and its terminal.

use std::borrow::Cow;
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, TermMode};
use alacritty_terminal::vte::ansi::{CursorShape, CursorStyle, Processor, StdSyncHandler};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use regex::Regex;

use crate::graphics::Placed;
use crate::keys::{Modifiers, encode_key};
use crate::kitty_files;
use crate::kitty_keys::Keyboard;
use crate::links::{ScreenLink, Target};
use crate::mouse::{self, MouseAction, MouseButton, MouseReport};
use crate::palette::Palette;
use crate::pictures::Pictures;
use crate::pr_links::{self, PullLink};
use crate::program_status::{self, ProgramState, Said};
use crate::restore::{self, Restoring};
use crate::running::{self, Running};
use crate::scrollback;
use crate::search::{self, BadPattern, Found, Query, Towards};
use crate::selection::{Position, SelectionKind};
use crate::snapshot::{Cursor, Snapshot};
use crate::wipe::Wipe;

/// How long the output of a process that ended is waited for, when something else still holds its PTY open.
const DRAIN: Duration = Duration::from_millis(500);

/// The size of the screen in cells, and of a cell in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Size {
    const fn pty(self) -> PtySize {
        PtySize {
            rows: self.rows,
            cols: self.columns,
            pixel_width: self.cell_width.saturating_mul(self.columns),
            pixel_height: self.cell_height.saturating_mul(self.rows),
        }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.rows)
    }

    fn columns(&self) -> usize {
        usize::from(self.columns)
    }
}

/// Names the protocol of pictures to the programs of a terminal.
const IMAGE_PROTOCOL_VARIABLE: &str = "ORCXIDE_IMAGE_PROTOCOL";

/// A process started with this variable at `0` shows no pictures.
pub const IMAGES_VARIABLE: &str = "ORCXIDE_INLINE_IMAGES";

/// A process started with this variable is refused when as many terminals run as it says.
pub const LIMIT_VARIABLE: &str = "ORCXIDE_TERMINAL_LIMIT";

/// Have the start of `options` refused when `most` terminals run already; 0 is no limit.
pub fn limit(options: &mut SpawnOptions, most: u16) {
    if most > 0 {
        options
            .environment
            .push((LIMIT_VARIABLE.to_owned(), most.to_string()));
    }
}

/// Take the [`limit`] out of `options`, which the program is not to see, and give it when `running` terminals are
/// as many already.
pub fn reached(options: &mut SpawnOptions, running: usize) -> Option<u16> {
    let at = options
        .environment
        .iter()
        .position(|(name, _)| name == LIMIT_VARIABLE)?;
    let (_, most) = options.environment.remove(at);
    most.parse::<u16>()
        .ok()
        .filter(|&most| running >= usize::from(most))
}

/// Why a terminal beyond the limit is not started.
#[must_use]
pub fn said_full(most: u16) -> String {
    format!("{most} terminals run already, which is the limit (terminal.max_terminals)")
}

/// What to run.
#[derive(Debug, Clone, Default)]
pub struct SpawnOptions {
    /// The program and its arguments; the login shell of the user when there is none.
    pub command: Option<(String, Vec<String>)>,
    pub working_directory: Option<PathBuf>,
    /// Variables it gets besides those of this process.
    pub environment: Vec<(String, String)>,
}

/// What can be chosen about a terminal while it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// How many lines of history are kept.
    pub scrollback: usize,
    /// The cursor until a program asks for another one.
    pub cursor: Cursor,
    pub blink: bool,
    /// The characters that end a word which is selected.
    pub word_separators: String,
    /// Pictures in the output are shown.
    pub images: bool,
    /// Input brings the view back to the newest output.
    pub scroll_on_input: bool,
}

/// What happened in a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The screen changed: take a new snapshot.
    Changed,
    Title(String),
    /// The program asks to put text on the clipboard (OSC 52). Reading the clipboard is not allowed.
    Copy(String),
    /// The program rang the bell.
    Bell,
    /// The output showed the address of a pull request for the first time.
    PullLink(PullLink),
    /// The program said what it does (OSC 7501), with its message.
    Program(ProgramState, Option<String>),
    /// What it said of a part of itself.
    ProgramPart {
        id: String,
        state: ProgramState,
        label: String,
    },
    /// The JSON of a status report of an agent (OSC 9999).
    AgentReport(String),
    /// A new shell prompt or a reset came after a report of the status.
    ProgramEnded,
    /// The process ended, and all it wrote is on the screen.
    Exited,
    /// Whoever ran the process for us is gone; the process may live on.
    Lost,
}

/// Passes on what the emulator reports, and answers the questions that programs ask the terminal.
#[derive(Clone)]
struct Listener {
    events: async_channel::Sender<Event>,
    /// Absent when the process is run elsewhere, where the questions are answered too.
    input: Option<mpsc::Sender<Vec<u8>>>,
    /// Old output is being shown again: what it asked for once is not done again.
    replaying: Arc<AtomicBool>,
    /// The options are being changed, which makes the emulator say its title again.
    configuring: Arc<AtomicBool>,
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        let event = match event {
            TermEvent::Title(_) | TermEvent::ResetTitle
                if self.configuring.load(Ordering::Relaxed) =>
            {
                return;
            }
            TermEvent::Title(title) => Event::Title(title),
            TermEvent::ResetTitle => Event::Title(String::new()),
            TermEvent::Bell if !self.replaying.load(Ordering::Relaxed) => Event::Bell,
            TermEvent::ClipboardStore(_, text) if !self.replaying.load(Ordering::Relaxed) => {
                Event::Copy(text)
            }
            TermEvent::PtyWrite(reply) => {
                if let Some(input) = &self.input {
                    // Fails only when the session is ending.
                    let _ = input.send(reply.into_bytes());
                }
                return;
            }
            _ => return,
        };
        // Fails only when nobody listens any more.
        let _ = self.events.try_send(event);
    }
}

/// The terminal and the parser that drives it.
struct Emulator {
    term: Term<Listener>,
    parser: Processor,
    pictures: Pictures<Listener>,
    pull_links: pr_links::Detector,
    programs: program_status::Scanner,
    /// Where the questions of programs are answered and events are told.
    listener: Listener,
    /// What is searched for, whose matches the snapshots mark.
    highlight: Option<Regex>,
}

impl Emulator {
    fn new(size: Size, listener: Listener, pictures: bool) -> Self {
        Self {
            term: Term::new(settings(), &size, listener.clone()),
            parser: Processor::new(),
            pictures: Pictures::new(size, listener.clone(), pictures),
            pull_links: pr_links::Detector::default(),
            programs: program_status::Scanner::default(),
            listener,
            highlight: None,
        }
    }
}

fn tell(listener: &Listener, event: Event) {
    // Fails only when nobody listens any more.
    let _ = listener.events.try_send(event);
}

/// Answer a program that asks whether its status is taken, and pass on what it says of itself. Old output asks and
/// says nothing again.
fn program_said(said: Vec<Said>, listener: &Listener) {
    if listener.replaying.load(Ordering::Relaxed) {
        return;
    }
    for said in said {
        match said {
            Said::Asked => listener.send_event(TermEvent::PtyWrite(program_status::REPLY.into())),
            Said::State(state, msg) => tell(listener, Event::Program(state, msg)),
            Said::Part { id, state, label } => {
                tell(listener, Event::ProgramPart { id, state, label });
            }
            Said::Agent(json) => tell(listener, Event::AgentReport(json)),
            Said::Ended => tell(listener, Event::ProgramEnded),
        }
    }
}

/// What every emulator is set up with. Programs may ask for the keyboard protocol of kitty.
fn settings() -> Config {
    Config {
        kitty_keyboard: true,
        ..Config::default()
    }
}

fn locked(emulator: &Mutex<Emulator>) -> MutexGuard<'_, Emulator> {
    // A panic while the lock was held leaves a screen that can still be shown.
    emulator.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One notice is enough while the last one has not been taken.
fn changed(events: &async_channel::Sender<Event>) {
    if events.is_empty() {
        let _ = events.try_send(Event::Changed);
    }
}

fn told(events: &async_channel::Sender<Event>, links: Vec<PullLink>) {
    for link in links {
        // Fails only when nobody listens any more.
        let _ = events.try_send(Event::PullLink(link));
    }
}

/// Feed what the process writes to the emulator, until the PTY closes.
// The lock is meant to be held while `tap` runs.
#[allow(clippy::significant_drop_tightening)]
fn read_output(
    mut output: Box<dyn Read + Send>,
    emulator: &Arc<Mutex<Emulator>>,
    events: &async_channel::Sender<Event>,
    mut tap: impl FnMut(&[u8]),
) {
    let mut buffer = vec![0; 64 * 1024];
    let mut waiting_for_sync = false;
    loop {
        let read = match output.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            // Linux reports the closing of the other side as an error.
            Err(_) => break,
        };
        let (deadline, links) = {
            let mut guard = locked(emulator);
            let Emulator {
                term,
                parser,
                pictures,
                pull_links,
                programs,
                listener,
                ..
            } = &mut *guard;
            pictures.advance(term, parser, &buffer[..read]);
            program_said(programs.read(&buffer[..read]), listener);
            // Under the lock, so that whoever holds it sees a screen and output that agree.
            tap(&buffer[..read]);
            let links = pull_links.read(&buffer[..read]);
            (parser.sync_timeout().sync_timeout(), links)
        };
        told(events, links);
        match deadline {
            // A program that holds back the screen and then says nothing must not freeze it.
            Some(deadline) if !waiting_for_sync => {
                waiting_for_sync = true;
                end_sync_at(deadline, emulator.clone(), events.clone());
            }
            Some(_) => {}
            None => waiting_for_sync = false,
        }
        changed(events);
    }
}

// The screen and the parser are one thing behind the lock.
#[allow(clippy::significant_drop_tightening)]
fn end_sync_at(
    deadline: Instant,
    emulator: Arc<Mutex<Emulator>>,
    events: async_channel::Sender<Event>,
) {
    thread::spawn(move || {
        thread::sleep(deadline.saturating_duration_since(Instant::now()));
        let mut guard = locked(&emulator);
        let Emulator { term, parser, .. } = &mut *guard;
        if parser
            .sync_timeout()
            .sync_timeout()
            .is_some_and(|end| end <= Instant::now())
        {
            parser.stop_sync(term);
            changed(&events);
        }
    });
}

fn write_input(mut writer: Box<dyn Write + Send>, input: &mpsc::Receiver<Vec<u8>>) {
    while let Ok(bytes) = input.recv() {
        // Fails when the process is gone.
        if writer
            .write_all(&bytes)
            .and_then(|()| writer.flush())
            .is_err()
        {
            break;
        }
    }
}

fn command(options: SpawnOptions) -> CommandBuilder {
    let mut command = match options.command {
        Some((program, arguments)) => {
            let mut command = CommandBuilder::new(program);
            command.args(arguments);
            command
        }
        None => CommandBuilder::new_default_prog(),
    };
    if let Some(directory) = options
        .working_directory
        .or_else(|| std::env::current_dir().ok())
    {
        command.cwd(directory);
    }
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    // What tells a program that pictures are shown, as Orca's variable does.
    if options
        .environment
        .iter()
        .any(|(name, value)| name == IMAGES_VARIABLE && value == "0")
    {
        command.env_remove(IMAGE_PROTOCOL_VARIABLE);
    } else {
        command.env(IMAGE_PROTOCOL_VARIABLE, "kitty");
    }
    for (name, value) in options.environment {
        command.env(name, value);
    }
    command
}

/// A process that is run elsewhere, such as in the daemon.
pub trait Remote: Send {
    fn input(&self, bytes: Vec<u8>);
    fn resize(&self, size: Size);
    /// End the process.
    fn close(&self);
    /// The screen was cleared or reset here, and so has to be what is kept of it there.
    fn wiped(&self, wipe: Wipe, size: Size);
}

/// Gives a session what its process, run elsewhere, writes.
pub struct Feeder {
    emulator: Arc<Mutex<Emulator>>,
    events: async_channel::Sender<Event>,
    replaying: Arc<AtomicBool>,
    process: Arc<OnceLock<u32>>,
}

impl Feeder {
    /// The process that was started elsewhere on this machine.
    pub fn started(&self, process: u32) {
        // It is told once.
        let _ = self.process.set(process);
    }

    // The screen and the parser are one thing behind the lock.
    #[allow(clippy::significant_drop_tightening)]
    pub fn output(&self, bytes: &[u8]) {
        {
            let mut guard = locked(&self.emulator);
            let Emulator {
                term,
                parser,
                pictures,
                pull_links,
                programs,
                listener,
                ..
            } = &mut *guard;
            pictures.advance(term, parser, bytes);
            program_said(programs.read(bytes), listener);
            // Old output is read too, so that what it showed is not told again.
            let links = pull_links.read(bytes);
            if !self.replaying.load(Ordering::Relaxed) {
                told(&self.events, links);
            }
        }
        changed(&self.events);
    }

    /// The size the output that follows was written for.
    pub fn resize(&self, size: Size) {
        let mut guard = locked(&self.emulator);
        guard.pictures.size = size;
        guard.term.resize(size);
    }

    /// The output from here on is new.
    pub fn replayed(&self) {
        self.replaying.store(false, Ordering::Relaxed);
    }

    pub fn exited(&self) {
        let _ = self.events.try_send(Event::Exited);
    }

    pub fn lost(&self) {
        let _ = self.events.try_send(Event::Lost);
    }
}

/// Where the process is.
enum Link {
    Local {
        input: mpsc::Sender<Vec<u8>>,
        master: Box<dyn MasterPty + Send>,
        killer: Box<dyn ChildKiller + Send + Sync>,
    },
    Remote(Box<dyn Remote>),
}

/// A terminal and its process. Dropping it hangs a process of our own up, and leaves a remote one running.
pub struct Session {
    emulator: Arc<Mutex<Emulator>>,
    link: Link,
    size: Size,
    /// Set while the options change, for the listener.
    configuring: Arc<AtomicBool>,
    /// Input leaves the view where it is.
    stays_on_input: AtomicBool,
    /// The process was told `size`.
    told: bool,
    /// The first process of the terminal, when it is known.
    process: Arc<OnceLock<u32>>,
}

impl Session {
    /// Start the process.
    ///
    /// # Errors
    ///
    /// When the PTY cannot be opened or the program cannot be started.
    pub fn spawn(
        options: SpawnOptions,
        size: Size,
    ) -> io::Result<(Self, async_channel::Receiver<Event>)> {
        Self::spawn_with_output(options, size, |_| {})
    }

    /// Start the process, and give `tap` each piece of its output, after the screen has taken it.
    ///
    /// # Errors
    ///
    /// When the PTY cannot be opened or the program cannot be started.
    pub fn spawn_with_output(
        options: SpawnOptions,
        size: Size,
        tap: impl FnMut(&[u8]) + Send + 'static,
    ) -> io::Result<(Self, async_channel::Receiver<Event>)> {
        Self::spawn_after(options, size, &[], tap)
    }

    /// The same, with `before` on the screen, as output that the process wrote first. It must ask nothing of the
    /// terminal.
    ///
    /// # Errors
    ///
    /// When the PTY cannot be opened or the program cannot be started.
    pub fn spawn_after(
        options: SpawnOptions,
        size: Size,
        before: &[u8],
        mut tap: impl FnMut(&[u8]) + Send + 'static,
    ) -> io::Result<(Self, async_channel::Receiver<Event>)> {
        let failed = |error: anyhow::Error| io::Error::other(format!("{error:#}"));
        let pair = native_pty_system().openpty(size.pty()).map_err(failed)?;
        let output = pair.master.try_clone_reader().map_err(failed)?;
        let writer = pair.master.take_writer().map_err(failed)?;
        let pictures = !options
            .environment
            .iter()
            .any(|(name, value)| name == IMAGES_VARIABLE && value == "0");
        let mut child = pair.slave.spawn_command(command(options)).map_err(failed)?;
        // Only the process holds its side now, so that the end of the process closes the PTY.
        drop(pair.slave);

        let (events, receiver) = async_channel::unbounded();
        let (input, typed) = mpsc::channel();
        let listener = Listener {
            events: events.clone(),
            input: Some(input.clone()),
            replaying: Arc::default(),
            configuring: Arc::default(),
        };
        let configuring = listener.configuring.clone();
        let emulator = Arc::new(Mutex::new(Emulator::new(size, listener, pictures)));
        let killer = child.clone_killer();
        let process = child.process_id();
        if !before.is_empty() {
            {
                let Emulator { term, parser, .. } = &mut *locked(&emulator);
                parser.advance(term, before);
            }
            // Nothing else writes yet.
            tap(before);
        }
        thread::spawn(move || write_input(writer, &typed));
        let (drained, all_read) = mpsc::channel::<()>();
        let shared = emulator.clone();
        let notices = events.clone();
        thread::spawn(move || {
            read_output(output, &shared, &notices, tap);
            drop(drained);
        });
        thread::spawn(move || {
            let _ = child.wait();
            let _ = all_read.recv_timeout(DRAIN);
            let _ = events.try_send(Event::Exited);
        });

        let session = Self {
            emulator,
            link: Link::Local {
                input,
                master: pair.master,
                killer,
            },
            size,
            configuring,
            stays_on_input: AtomicBool::new(false),
            told: true,
            process: Arc::new(process.map_or_default(OnceLock::from)),
        };
        Ok((session, receiver))
    }

    /// The terminal of a process that is run elsewhere. Until [`Feeder::replayed`] is called, what the output asks
    /// to have done once, such as copying, is not done.
    #[must_use]
    pub fn remote(
        size: Size,
        remote: Box<dyn Remote>,
    ) -> (Self, Feeder, async_channel::Receiver<Event>) {
        let (events, receiver) = async_channel::unbounded();
        let replaying = Arc::new(AtomicBool::new(true));
        let listener = Listener {
            events: events.clone(),
            input: None,
            replaying: replaying.clone(),
            configuring: Arc::default(),
        };
        let configuring = listener.configuring.clone();
        let emulator = Arc::new(Mutex::new(Emulator::new(size, listener, true)));
        let process = Arc::<OnceLock<u32>>::default();
        let feeder = Feeder {
            emulator: emulator.clone(),
            events,
            replaying,
            process: process.clone(),
        };
        let session = Self {
            emulator,
            link: Link::Remote(remote),
            size,
            configuring,
            stays_on_input: AtomicBool::new(false),
            told: false,
            process,
        };
        (session, feeder, receiver)
    }

    /// End the process, wherever it runs.
    pub fn close(&mut self) {
        match &mut self.link {
            // Fails when the process is gone already.
            Link::Local { killer, .. } => drop(killer.kill()),
            Link::Remote(remote) => remote.close(),
        }
    }

    fn with_term<T>(&self, read: impl FnOnce(&mut Term<Listener>) -> T) -> T {
        read(&mut locked(&self.emulator).term)
    }

    /// What sets the modes of this terminal in another emulator, for one that has not seen all of the output.
    #[must_use]
    pub fn restoring_sequences(&self) -> Restoring {
        restore::sequences(self.mode())
    }

    /// The number of the first process of the terminal, on this machine.
    #[must_use]
    pub fn process(&self) -> Option<u32> {
        self.process.get().copied()
    }

    /// What closing the terminal would stop.
    #[must_use]
    pub fn running(&self) -> Running {
        self.process().map_or(Running::Unknown, running::running)
    }

    /// The arguments of the program in front, when the process is known.
    #[must_use]
    pub fn foreground(&self) -> Option<Vec<String>> {
        self.process().and_then(running::foreground)
    }

    /// The arguments of each program in front, when the process is known.
    #[must_use]
    pub fn foreground_programs(&self) -> Vec<Vec<String>> {
        self.process()
            .map_or_else(Vec::new, running::foreground_programs)
    }

    /// The arguments of each program that may be reading what is typed: none when a shell is, or it cannot be told.
    #[must_use]
    pub fn reading_programs(&self) -> Vec<Vec<String>> {
        self.process()
            .map_or_else(Vec::new, running::reading_programs)
    }

    /// Where the program that was started is now, to start another one beside it, and to find the files it names.
    /// A process that the daemon runs for us is on this machine too.
    #[cfg(target_os = "linux")]
    #[must_use]
    pub fn working_directory(&self) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{}/cwd", self.process()?)).ok()
    }

    /// Not known on this platform.
    #[cfg(not(target_os = "linux"))]
    #[must_use]
    pub const fn working_directory(&self) -> Option<PathBuf> {
        None
    }

    /// Send what was typed. The view goes back to the bottom.
    pub fn input(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let bytes = bytes.into();
        if bytes.is_empty() {
            return;
        }
        let stays = self.stays_on_input.load(Ordering::Relaxed);
        self.with_term(|term| {
            term.selection = None;
            if !stays {
                term.scroll_display(Scroll::Bottom);
            }
        });
        self.send(bytes.into_owned());
    }

    /// The program asked for pastes to be marked, as one does that reads a prompt.
    #[must_use]
    pub fn takes_paste(&self) -> bool {
        self.mode().contains(TermMode::BRACKETED_PASTE)
    }

    /// Send pasted text, marked as pasted when the program asked for that.
    pub fn paste(&self, text: &str) {
        if self.mode().contains(TermMode::BRACKETED_PASTE) {
            // An escape in the text could end the bracket early and run what follows as typed.
            let text = text.replace('\x1b', "");
            self.input(format!("\x1b[200~{text}\x1b[201~").into_bytes());
        } else {
            self.input(text.replace("\r\n", "\r").replace('\n', "\r").into_bytes());
        }
    }

    pub fn resize(&mut self, size: Size) {
        if size == self.size && self.told {
            return;
        }
        self.size = size;
        self.told = true;
        let mut guard = locked(&self.emulator);
        guard.pictures.size = size;
        guard.term.resize(size);
        drop(guard);
        match &self.link {
            // Fails only when the process is gone.
            Link::Local { master, .. } => drop(master.resize(size.pty())),
            Link::Remote(remote) => remote.resize(size),
        }
    }

    /// How much history is kept and what the cursor looks like until a program says otherwise.
    // The flag and the emulator change together.
    #[allow(clippy::significant_drop_tightening)]
    pub fn configure(&self, options: &Options) {
        let mut guard = locked(&self.emulator);
        self.configuring.store(true, Ordering::Relaxed);
        guard.pictures.on = options.images;
        guard.term.set_options(Config {
            scrolling_history: options.scrollback,
            // A tab and the end of a line end a word whatever is chosen.
            semantic_escape_chars: format!("{}\t\n", options.word_separators),
            default_cursor_style: CursorStyle {
                shape: match options.cursor {
                    Cursor::Block => CursorShape::Block,
                    Cursor::Bar => CursorShape::Beam,
                    Cursor::Underline => CursorShape::Underline,
                },
                blinking: options.blink,
            },
            ..settings()
        });
        self.configuring.store(false, Ordering::Relaxed);
        self.stays_on_input
            .store(!options.scroll_on_input, Ordering::Relaxed);
    }

    /// Move the view into the history: positive is towards older lines.
    pub fn scroll(&self, lines: i32) {
        self.with_term(|term| term.scroll_display(Scroll::Delta(lines)));
    }

    /// Move the view by whole screens: positive is towards older lines.
    pub fn scroll_pages(&self, pages: i32) {
        let lines = i32::from(self.size.rows.saturating_sub(1).max(1));
        self.scroll(pages.saturating_mul(lines));
    }

    /// Show the screen that is `offset` lines above the newest one, as far as there is history.
    pub fn scroll_to_offset(&self, offset: usize) {
        self.with_term(|term| {
            let by = |lines: usize| i32::try_from(lines).unwrap_or(i32::MAX);
            let delta = by(offset).saturating_sub(by(term.grid().display_offset()));
            term.scroll_display(Scroll::Delta(delta));
        });
    }

    pub fn scroll_to_oldest(&self) {
        self.with_term(|term| term.scroll_display(Scroll::Top));
    }

    pub fn scroll_to_newest(&self) {
        self.with_term(|term| term.scroll_display(Scroll::Bottom));
    }

    /// A full-screen program is shown, which has no history of its own to scroll.
    #[must_use]
    pub fn alternate_screen(&self) -> bool {
        self.mode().contains(TermMode::ALT_SCREEN)
    }

    /// Tell the program about the mouse, if it asked to be told.
    ///
    /// Returns whether it did: what the mouse does is then the program's.
    // It acts, and the answer may be of no interest.
    #[allow(clippy::must_use_candidate)]
    pub fn report_mouse(&self, report: MouseReport) -> bool {
        let mode = self.mode();
        if !mode.intersects(TermMode::MOUSE_MODE) {
            return false;
        }
        if let Some(bytes) = mouse::encode(report, mode) {
            self.send(bytes);
        }
        true
    }

    /// The wheel turned by `lines`, positive away from the user. It goes to the program if it asked for the mouse, as
    /// arrow keys to a full-screen program that asked for that, and else moves through the history. With Shift it
    /// always moves through the history.
    /// Whether a turn of the wheel goes to the program, not to the history.
    #[must_use]
    pub fn wheel_for_program(&self, shift: bool) -> bool {
        let mode = self.mode();
        !shift
            && (mode.intersects(TermMode::MOUSE_MODE)
                || mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL))
    }

    pub fn wheel(&self, lines: i32, position: Position, modifiers: Modifiers) {
        let mode = self.mode();
        let steps = lines.unsigned_abs();
        if !modifiers.shift && mode.intersects(TermMode::MOUSE_MODE) {
            let button = if lines > 0 {
                MouseButton::WheelUp
            } else {
                MouseButton::WheelDown
            };
            for _ in 0..steps {
                self.report_mouse(MouseReport {
                    action: MouseAction::Press,
                    button: Some(button),
                    position,
                    modifiers,
                });
            }
        } else if !modifiers.shift
            && mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
        {
            let key = if lines > 0 { "up" } else { "down" };
            let application = mode.contains(TermMode::APP_CURSOR);
            if let Some(bytes) = encode_key(key, Modifiers::default(), application) {
                self.send(bytes.repeat(steps as usize));
            }
        } else {
            self.scroll(lines);
        }
    }

    /// Tell the program that the terminal gained or lost the focus, if it asked to be told.
    pub fn report_focus(&self, focused: bool) {
        if self.mode().contains(TermMode::FOCUS_IN_OUT) {
            let bytes: &'static [u8] = if focused { b"\x1b[I" } else { b"\x1b[O" };
            self.send(bytes.to_vec());
        }
    }

    /// The arrow keys send other bytes in this mode.
    #[must_use]
    pub fn application_cursor(&self) -> bool {
        self.mode().contains(TermMode::APP_CURSOR)
    }

    /// What the program asked of the keys.
    #[must_use]
    pub fn keyboard(&self) -> Keyboard {
        let mode = self.mode();
        Keyboard {
            application_cursor: mode.contains(TermMode::APP_CURSOR),
            disambiguate: mode.contains(TermMode::DISAMBIGUATE_ESC_CODES),
            event_types: mode.contains(TermMode::REPORT_EVENT_TYPES),
            alternate_keys: mode.contains(TermMode::REPORT_ALTERNATE_KEYS),
            all_as_escapes: mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC),
            associated_text: mode.contains(TermMode::REPORT_ASSOCIATED_TEXT),
        }
    }

    /// Start selecting at a cell of the screen, replacing what was selected.
    pub fn start_selection(&self, kind: SelectionKind, position: Position) {
        self.with_term(|term| {
            let (point, side) = position.in_grid(term);
            term.selection = Some(Selection::new(kind.into(), point, side));
        });
    }

    /// Move the end of the selection.
    pub fn update_selection(&self, position: Position) {
        self.with_term(|term| {
            let (point, side) = position.in_grid(term);
            if let Some(selection) = &mut term.selection {
                selection.update(point, side);
            }
        });
    }

    pub fn clear_selection(&self) {
        self.with_term(|term| term.selection = None);
    }

    /// Select all that is retained: the history and the screen.
    pub fn select_all(&self) {
        self.with_term(|term| {
            let start = Point::new(term.topmost_line(), Column(0));
            let end = Point::new(term.bottommost_line(), term.last_column());
            let mut selection = Selection::new(SelectionType::Simple, start, Side::Left);
            selection.update(end, Side::Right);
            term.selection = Some(selection);
        });
    }

    /// The text of all that is retained: the history and the screen. The selection is left alone.
    #[must_use]
    pub fn retained_text(&self) -> String {
        self.with_term(|term| {
            let start = Point::new(term.topmost_line(), Column(0));
            let end = Point::new(term.bottommost_line(), term.last_column());
            term.bounds_to_string(start, end)
        })
    }

    /// Clear or reset this terminal, and tell whoever runs the process elsewhere.
    pub fn wipe(&self, wipe: Wipe) {
        self.wipe_here(wipe, |_| {});
        if let Link::Remote(remote) = &self.link {
            remote.wiped(wipe, self.size);
        }
    }

    /// Clear or reset this emulator. `tap` gets the sequences that did it, before any later output reaches the
    /// screen.
    // The screen and `tap` are meant to agree.
    #[allow(clippy::significant_drop_tightening)]
    pub fn wipe_here(&self, wipe: Wipe, tap: impl FnOnce(&[u8])) {
        let mut guard = locked(&self.emulator);
        let term = &mut guard.term;
        let cursor = term.grid().cursor.point;
        let row = usize::try_from(cursor.line.0).unwrap_or_default();
        let sequences = wipe.sequences(term.screen_lines(), row, cursor.column.0);
        term.selection = None;
        term.scroll_display(Scroll::Bottom);
        // A parser of its own: that of the output may stand in the middle of a sequence.
        Processor::<StdSyncHandler>::new().advance(term, &sequences);
        tap(&sequences);
    }

    /// The selected text, when there is some.
    #[must_use]
    pub fn selected_text(&self) -> Option<String> {
        self.with_term(|term| term.selection_to_string())
            .filter(|text| !text.is_empty())
    }

    /// Mark the matches of `query` in the snapshots that follow; none without one.
    ///
    /// # Errors
    ///
    /// When the expression is not valid; nothing is marked then.
    // The screen and what is searched for are one thing behind the lock.
    #[allow(clippy::significant_drop_tightening)]
    pub fn highlight(&self, query: Option<&Query>) -> Result<(), BadPattern> {
        let compiled = query.map(Query::compile).transpose();
        let mut guard = locked(&self.emulator);
        match compiled {
            Ok(compiled) => {
                guard.highlight = compiled;
                Ok(())
            }
            Err(error) => {
                guard.highlight = None;
                Err(error)
            }
        }
    }

    /// Select the next match of what is highlighted, in the screen and the history, and bring it into view.
    ///
    /// Returns whether there is one.
    // The screen and what is searched for are one thing behind the lock.
    #[allow(clippy::significant_drop_tightening)]
    #[allow(clippy::must_use_candidate)]
    pub fn search(&self, towards: Towards) -> bool {
        let mut guard = locked(&self.emulator);
        let Emulator {
            term, highlight, ..
        } = &mut *guard;
        highlight
            .as_ref()
            .is_some_and(|regex| search::select_next(term, regex, towards))
    }

    /// The count of the matches of what is highlighted.
    // The screen and what is searched for are one thing behind the lock.
    #[allow(clippy::significant_drop_tightening)]
    #[must_use]
    pub fn found(&self) -> Found {
        let mut guard = locked(&self.emulator);
        let Emulator {
            term, highlight, ..
        } = &mut *guard;
        highlight
            .as_ref()
            .map_or_else(Found::default, |regex| search::count(term, regex))
    }

    /// The web address at a place of the screen.
    #[must_use]
    pub fn link_at(&self, position: Position) -> Option<String> {
        self.links_at(position)
            .into_iter()
            .find_map(|link| match link.target {
                Target::Address(address) => Some(address),
                Target::File { .. } | Target::Terminal(_) | Target::Task(_) => None,
            })
    }

    /// What may be opened at a place of the screen, the best reading first.
    #[must_use]
    pub fn links_at(&self, position: Position) -> Vec<ScreenLink> {
        self.with_term(|term| {
            let (point, _) = position.in_grid(term);
            let offset = i32::try_from(term.grid().display_offset()).unwrap_or(i32::MAX);
            search::links_at(term, point)
                .into_iter()
                .map(|(cells, target)| ScreenLink {
                    target,
                    // Those that are scrolled out of sight are left out.
                    cells: cells
                        .into_iter()
                        .filter_map(|cell| {
                            let row = u16::try_from(cell.line.0.saturating_add(offset)).ok()?;
                            Some((row, u16::try_from(cell.column.0).ok()?))
                        })
                        .collect(),
                })
                .collect()
        })
    }

    #[must_use]
    pub const fn size(&self) -> Size {
        self.size
    }

    /// The lines it retains, written out with their colors for another emulator; nothing while a full-screen program
    /// is shown.
    #[must_use]
    pub fn scrollback(&self, rows: usize, bytes: usize) -> Option<Vec<u8>> {
        self.with_term(|term| scrollback::written(term, rows, bytes))
    }

    /// The text of the lines it retains: the scrollback and then the screen.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        self.with_term(|term| {
            let grid = term.grid();
            let history = i32::try_from(grid.history_size()).unwrap_or(i32::MAX);
            let screen = i32::try_from(grid.screen_lines()).unwrap_or(i32::MAX);
            (-history..screen)
                .map(|line| {
                    let text: String = grid[Line(line)]
                        .into_iter()
                        .filter(|cell| {
                            !cell.flags.intersects(
                                Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER,
                            )
                        })
                        .map(|cell| cell.c)
                        .collect();
                    text.trim_end().to_owned()
                })
                .collect()
        })
    }

    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        self.snapshot_in(&Palette::default())
    }

    /// Let a program name files of `workspace` and of the temporary folders for its pictures. Only for a program
    /// of this computer.
    pub fn allow_picture_files(&self, workspace: Option<&std::path::Path>) {
        locked(&self.emulator).pictures.gallery.files = Some(kitty_files::roots(workspace));
    }

    /// A picture that a slice of a snapshot shows.
    #[must_use]
    pub fn picture(&self, id: u32) -> Option<Placed> {
        locked(&self.emulator).pictures.gallery.get(id).cloned()
    }

    /// The screen in the colors of `palette`.
    // The screen and what is searched for are one thing behind the lock.
    #[allow(clippy::significant_drop_tightening)]
    #[must_use]
    pub fn snapshot_in(&self, palette: &Palette) -> Snapshot {
        let mut guard = locked(&self.emulator);
        let Emulator {
            term,
            highlight,
            pictures,
            ..
        } = &mut *guard;
        let found = highlight
            .as_ref()
            .map_or_else(Vec::new, |regex| search::visible(term, regex));
        Snapshot::of(term, palette, &found, &|image, placement| {
            pictures.gallery.boxed(image, placement)
        })
    }

    fn mode(&self) -> TermMode {
        self.with_term(|term| *term.mode())
    }

    /// Bytes for the process, that leave the view where it is.
    fn send(&self, bytes: Vec<u8>) {
        match &self.link {
            // Fails only when the process is gone.
            Link::Local { input, .. } => drop(input.send(bytes)),
            Link::Remote(remote) => remote.input(bytes),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if matches!(self.link, Link::Local { .. }) {
            self.close();
        }
    }
}
