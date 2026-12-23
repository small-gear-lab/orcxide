//! A running process and its terminal.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::selection::Selection;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, TermMode};
use alacritty_terminal::tty;

use crate::search::{self, Towards};
use crate::selection::{Position, SelectionKind};
use crate::snapshot::Snapshot;

/// The size of the screen in cells, and of a cell in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Size {
    const fn window(self) -> WindowSize {
        WindowSize {
            num_lines: self.rows,
            num_cols: self.columns,
            cell_width: self.cell_width,
            cell_height: self.cell_height,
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

/// What to run.
#[derive(Debug, Clone, Default)]
pub struct SpawnOptions {
    /// The program and its arguments; the login shell of the user when there is none.
    pub command: Option<(String, Vec<String>)>,
    pub working_directory: Option<PathBuf>,
}

/// What happened in a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The screen changed: take a new snapshot.
    Changed,
    Title(String),
    /// The process ended, and all it wrote is on the screen.
    Exited,
}

/// Passes on what the emulator reports, and answers the questions that programs ask the terminal.
#[derive(Clone)]
struct Listener {
    events: async_channel::Sender<Event>,
    input: Arc<OnceLock<EventLoopSender>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        let event = match event {
            TermEvent::Wakeup => Event::Changed,
            TermEvent::Title(title) => Event::Title(title),
            TermEvent::ResetTitle => Event::Title(String::new()),
            TermEvent::Exit => Event::Exited,
            TermEvent::PtyWrite(reply) => {
                if let Some(input) = self.input.get() {
                    // Fails only when the session is ending.
                    let _ = input.send(Msg::Input(reply.into_bytes().into()));
                }
                return;
            }
            _ => return,
        };
        // Fails only when nobody listens any more.
        let _ = self.events.try_send(event);
    }
}

/// A process in a PTY. Dropping it hangs the process up.
pub struct Session {
    term: Arc<FairMutex<Term<Listener>>>,
    input: EventLoopSender,
    size: Size,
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
        let (events, receiver) = async_channel::unbounded();
        let listener = Listener {
            events,
            input: Arc::default(),
        };
        let pty_options = tty::Options {
            shell: options
                .command
                .map(|(program, arguments)| tty::Shell::new(program, arguments)),
            working_directory: options.working_directory,
            drain_on_exit: true,
            env: HashMap::from([
                ("TERM".to_owned(), "xterm-256color".to_owned()),
                ("COLORTERM".to_owned(), "truecolor".to_owned()),
            ]),
        };
        let pty = tty::new(&pty_options, size.window(), 0)?;
        let term = Arc::new(FairMutex::new(Term::new(
            Config::default(),
            &size,
            listener.clone(),
        )));
        let event_loop = EventLoop::new(term.clone(), listener.clone(), pty, true, false)?;
        let input = event_loop.channel();
        // Set once, here: it cannot be full.
        let _ = listener.input.set(input.clone());
        // The thread ends by itself after `Msg::Shutdown` or the end of the process.
        drop(event_loop.spawn());

        Ok((Self { term, input, size }, receiver))
    }

    /// Send what was typed. The view goes back to the bottom.
    pub fn input(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let bytes = bytes.into();
        if bytes.is_empty() {
            return;
        }
        {
            let mut term = self.term.lock();
            term.selection = None;
            term.scroll_display(Scroll::Bottom);
        }
        // Fails only when the process is gone.
        let _ = self.input.send(Msg::Input(bytes));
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
        if size == self.size {
            return;
        }
        self.size = size;
        self.term.lock().resize(size);
        let _ = self.input.send(Msg::Resize(size.window()));
    }

    /// Move the view into the history: positive is towards older lines.
    pub fn scroll(&self, lines: i32) {
        self.term.lock().scroll_display(Scroll::Delta(lines));
    }

    /// Move the view by whole screens: positive is towards older lines.
    pub fn scroll_pages(&self, pages: i32) {
        let lines = i32::from(self.size.rows.saturating_sub(1).max(1));
        self.scroll(pages.saturating_mul(lines));
    }

    pub fn scroll_to_oldest(&self) {
        self.term.lock().scroll_display(Scroll::Top);
    }

    pub fn scroll_to_newest(&self) {
        self.term.lock().scroll_display(Scroll::Bottom);
    }

    /// A full-screen program is shown, which has no history of its own to scroll.
    #[must_use]
    pub fn alternate_screen(&self) -> bool {
        self.mode().contains(TermMode::ALT_SCREEN)
    }

    /// The arrow keys send other bytes in this mode.
    #[must_use]
    pub fn application_cursor(&self) -> bool {
        self.mode().contains(TermMode::APP_CURSOR)
    }

    /// Start selecting at a cell of the screen, replacing what was selected.
    pub fn start_selection(&self, kind: SelectionKind, position: Position) {
        let mut term = self.term.lock();
        let (point, side) = position.in_grid(&term);
        term.selection = Some(Selection::new(kind.into(), point, side));
    }

    /// Move the end of the selection.
    pub fn update_selection(&self, position: Position) {
        let mut term = self.term.lock();
        let (point, side) = position.in_grid(&term);
        if let Some(selection) = &mut term.selection {
            selection.update(point, side);
        }
    }

    pub fn clear_selection(&self) {
        self.term.lock().selection = None;
    }

    /// The selected text, when there is some.
    #[must_use]
    pub fn selected_text(&self) -> Option<String> {
        self.term
            .lock()
            .selection_to_string()
            .filter(|text| !text.is_empty())
    }

    /// Select the next place where `text` is, in the screen and the history, and bring it into view. Without capital
    /// letters in `text` the case does not matter. The search goes on from what is selected, and around the ends.
    ///
    /// Returns whether there is such a place.
    #[must_use]
    pub fn search(&self, text: &str, towards: Towards) -> bool {
        search::select_next(&mut self.term.lock(), text, towards)
    }

    /// The link at a cell: one that the program marked, or an address in the text.
    #[must_use]
    pub fn link_at(&self, position: Position) -> Option<String> {
        let term = self.term.lock();
        let (point, _) = position.in_grid(&term);
        search::link_at(&term, point)
    }

    #[must_use]
    pub const fn size(&self) -> Size {
        self.size
    }

    #[must_use]
    pub fn snapshot(&self) -> Snapshot {
        Snapshot::of(&self.term.lock())
    }

    fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.input.send(Msg::Shutdown);
    }
}
