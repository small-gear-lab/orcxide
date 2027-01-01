//! The terminal pane: draws the screen of a session, and passes keys and the input method to it.

mod cursor;
mod drop;
mod echo;
mod ended;
mod find;
mod link_actions;
mod links;
pub mod look;
mod menu;
mod mirror;
mod recent;
pub use menu::{Asked, Conversation, Extra, Facts, Known};
mod pictures;
mod pointer;
mod scrollbar;
mod zoom;

use crate::i18n::{tr, trf};
pub use recent::Recent;
use std::borrow::Cow;
use std::io;
use std::ops::Range;
use std::path::PathBuf;

use crate::config::{FontConfig, TerminalConfig};
use crate::layout::Direction;
use crate::reader::Reader;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::*;
use orcxide_terminal::{Cell, Match, ProgramState, PullLink, Rgb};
use orcxide_terminal::{
    Event, Modifier, Modifiers as KeyModifiers, Palette, Position, Running, Scheme, Session,
    Size as CellSize, Snapshot, Stroke, Wipe, encode_modifier, encode_stroke,
};

pub use drop::{DraggedFile, HostFiles};
pub use zoom::{ResetSize, ZoomIn, ZoomOut};

pub const CONTEXT: &str = "Terminal";

/// The keys of what a terminal does itself, unless the configuration says otherwise: Orca's on Linux. Ctrl+C copies
/// only while something is selected, and interrupts otherwise.
pub const COPY_KEYS: [&str; 2] = ["ctrl-shift-c", "ctrl-c"];
pub const PASTE_KEYS: [&str; 3] = ["ctrl-v", "ctrl-shift-v", "shift-insert"];
pub const SEARCH_KEY: &str = "ctrl-f";

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(
        terminal,
        [
            SendTab,
            SendBackTab,
            CopySelection,
            Paste,
            Search,
            SelectAll,
            ClearScreen
        ]
    );
}
pub use keys::{ClearScreen, CopySelection, Paste, Search, SelectAll};
pub use keys::{SendBackTab, SendTab};

/// Take Tab back from the focus navigation of the window.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", SendTab, Some(CONTEXT)),
        KeyBinding::new("shift-tab", SendBackTab, Some(CONTEXT)),
        KeyBinding::new(SEARCH_KEY, Search, Some(CONTEXT)),
    ]);
    cx.bind_keys(COPY_KEYS.map(|key| KeyBinding::new(key, CopySelection, Some(CONTEXT))));
    cx.bind_keys(PASTE_KEYS.map(|key| KeyBinding::new(key, Paste, Some(CONTEXT))));
}

/// The colors that go with the theme of the window.
pub fn scheme(cx: &App) -> Scheme {
    if cx.theme().mode.is_dark() {
        Scheme::Dark
    } else {
        Scheme::Light
    }
}

/// What the pane tells the one that holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneEvent {
    /// The program ended.
    Exited,
    /// The program rang the bell.
    Bell,
    /// The user pressed Enter in it.
    Entered,
    /// The program asked to write the clipboard, which the settings forbid.
    CopyBlocked,
    /// The output showed the address of a pull request.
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
    /// The program told its state through the terminal.
    Told(String),
    /// The program told where its conversation is, through the terminal.
    Conversation(String),
    TitleChanged,
    Focused,
    /// The mouse came over the pane.
    Hovered,
    /// A file of the output was asked for.
    OpenFile {
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
    },
    /// What follows [`crate::host_hooks::TITLE`]: an event of an agent on a host.
    Hook(String),
    /// The handle of a terminal was pressed in the output.
    OpenTerminal(String),
    /// The ID of an orchestration task was pressed in the output.
    OpenTask(String),
    /// A web link of the output was pressed, with Shift or without.
    OpenLink {
        url: String,
        shift: bool,
    },
    /// A web link is to be opened in the browser of the window, or in that of the system.
    OpenLinkIn {
        url: String,
        in_app: bool,
    },
    /// The settings of the links were asked for.
    LinkSettings,
    /// The card of the actions of a web address was opened.
    LinkShown(String),
    /// The menu of the pane asked for one of these.
    Split(Direction),
    Close,
    /// The program ended and is to be started again.
    Restart,
    Ask(Asked),
    /// What is selected goes to the field of an agent.
    AddToChat(String),
}

impl EventEmitter<PaneEvent> for TerminalView {}

/// A started terminal and what it reports.
pub type Opened = (Session, async_channel::Receiver<Event>);

/// The size before the first frame gives the real one.
pub const FIRST_SIZE: CellSize = CellSize {
    columns: 80,
    rows: 24,
    cell_width: 8,
    cell_height: 19,
};

/// Where the cells were last drawn.
#[derive(Clone, Copy)]
struct Layout {
    origin: Point<Pixels>,
    cell: gpui_kit::Size<Pixels>,
    cursor: Option<(u16, u16)>,
}

/// Who opens the web links of a view.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WebLinks {
    /// The browser of the system.
    #[default]
    System,
    /// The window, which chooses a browser.
    Window,
}

pub struct TerminalView {
    /// Absent when the program could not be started; `error` then says why.
    session: Option<Session>,
    error: Option<SharedString>,
    focus: FocusHandle,
    /// What the program calls itself; empty when it does not.
    title: String,
    font: FontConfig,
    settings: TerminalConfig,
    pub web_links: WebLinks,
    blink: cursor::Blink,
    zoom: zoom::Zoom,
    /// What the input method is composing.
    preedit: String,
    /// The search field, while it is open.
    find: Option<find::Find>,
    /// A selection is being dragged.
    selecting: bool,
    /// The row and column under the mouse.
    hovered: Option<(u16, u16)>,
    /// What the holder of the pane adds to its menu.
    pub menu_extra: Option<menu::Extra>,
    /// What the holder of the pane knows that decides which entries the menu has.
    pub menu_known: Option<menu::Known>,
    /// The link under the mouse, which is underlined.
    images: pictures::Images,
    /// Whether the folder of pictures was named.
    folder_named: std::cell::Cell<bool>,
    /// Set when the program runs on a host.
    pub host: Option<HostFiles>,
    /// What is typed and not yet echoed by a host.
    echo: echo::Echo,
    /// The keys that were sent and are still down.
    held: Vec<String>,
    /// The modifiers as they were last told.
    modifiers: Modifiers,
    /// The pictures that were last given to the program, the latest first.
    recent: Vec<recent::Recent>,
    /// What has happened to the program, for when it ends.
    life: ended::Life,
    link: Option<links::Found>,
    /// A link that was pressed with no key held, whose actions its release offers.
    pressed_link: Option<(links::Found, Point<Pixels>)>,
    /// The card with what can be done with a link.
    actions: Option<link_actions::LinkActions>,
    /// A press opened a link, so its release is not for the program.
    opening: bool,
    /// What hears the focus in the window the view is in.
    heard_focus: Vec<Subscription>,
    /// What the program says, and what hears it in the window the view is in.
    listening: Option<(async_channel::Receiver<Event>, Task<()>)>,
    layout: Option<Layout>,
    /// The height of a row as last drawn.
    row: Pixels,
    /// What is left of a scroll that was less than a line.
    scrolled: f32,
    /// The pointer is over the pane, which shows the scrollbar.
    over: bool,
    bar: scrollbar::State,
}

/// The colors of the terminals as they are drawn: the background of the theme over that of the window.
pub fn shown_palette(settings: &TerminalConfig, cx: &App) -> Palette {
    let mut palette = settings.palette(scheme(cx));
    let opacity = settings.background_opacity;
    // In a see-through window the background is painted with that much of itself, over the desktop.
    if opacity < 1.0 && !crate::look::see_through(cx) {
        let window = gpui_kit::Rgba::from(cx.theme().background);
        // Parts of a color, each from 0 to 1.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let byte = |part: f32| (part.clamp(0.0, 1.0) * 255.0).round() as u8;
        let window = Rgb {
            r: byte(window.r),
            g: byte(window.g),
            b: byte(window.b),
        };
        palette.set(
            "background",
            look::mix(window, palette.background(), opacity),
        );
    }
    palette
}

impl TerminalView {
    fn focus_events(
        focus: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> [Subscription; 2] {
        [
            cx.on_focus(focus, window, |this, _, cx| {
                this.report_focus(true);
                cx.emit(PaneEvent::Focused);
            }),
            cx.on_blur(focus, window, |this, _, cx| {
                cx.set_cursor_hide_mode(CursorHideMode::default());
                this.report_focus(false);
            }),
        ]
    }

    fn listen(
        events: async_channel::Receiver<Event>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let alive = this.update_in(cx, |this, _, cx| this.heard(event, cx));
                if alive.is_err() {
                    break;
                }
            }
        })
    }

    fn heard(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Changed => {
                self.echo_heard(cx);
                self.recount(cx);
                cx.notify();
            }
            Event::Title(title) => {
                if let Some(state) = title.strip_prefix("orcxide-status:") {
                    cx.emit(PaneEvent::Told(state.to_owned()));
                } else if let Some(path) = title.strip_prefix("orcxide-transcript:") {
                    cx.emit(PaneEvent::Conversation(path.to_owned()));
                } else if let Some(said) = title.strip_prefix(crate::host_hooks::TITLE) {
                    cx.emit(PaneEvent::Hook(said.to_owned()));
                } else {
                    self.title = title;
                    cx.emit(PaneEvent::TitleChanged);
                }
            }
            Event::Copy(text) => {
                if self.settings.allow_osc52 {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                } else {
                    cx.emit(PaneEvent::CopyBlocked);
                }
            }
            Event::Bell => cx.emit(PaneEvent::Bell),
            Event::PullLink(link) => cx.emit(PaneEvent::PullLink(link)),
            Event::Program(state, msg) => cx.emit(PaneEvent::Program(state, msg)),
            Event::ProgramPart { id, state, label } => {
                cx.emit(PaneEvent::ProgramPart { id, state, label });
            }
            Event::AgentReport(json) => cx.emit(PaneEvent::AgentReport(json)),
            Event::ProgramEnded => cx.emit(PaneEvent::ProgramEnded),
            Event::Exited => cx.emit(PaneEvent::Exited),
            Event::Lost => {
                self.error = Some(tr("The connection to the daemon is lost").into());
                cx.notify();
            }
        }
    }

    /// Move the view to another window: what is bound to its window is bound to that one.
    pub fn rehome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.heard_focus.clear();
        self.heard_focus
            .extend(Self::focus_events(&self.focus, window, cx));
        if let Some((events, _)) = &self.listening {
            let events = events.clone();
            self.listening = Some((events.clone(), Self::listen(events, window, cx)));
        }
    }

    pub fn new(
        opened: io::Result<Opened>,
        font: FontConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        pictures::drop_with(cx);
        let focus_events = Self::focus_events(&focus, window, cx);
        let mut listening = None;
        let (session, error) = match opened {
            Ok((session, events)) => {
                listening = Some((events.clone(), Self::listen(events, window, cx)));
                (Some(session), None)
            }
            Err(error) => (
                None,
                Some(trf("Could not start the program: {}", &[&error.to_string()]).into()),
            ),
        };
        Self {
            session,
            error,
            focus,
            title: String::new(),
            font,
            settings: TerminalConfig::default(),
            web_links: WebLinks::default(),
            blink: cursor::Blink::default(),
            zoom: zoom::Zoom::default(),
            preedit: String::new(),
            find: None,
            selecting: false,
            hovered: None,
            menu_extra: None,
            menu_known: None,
            images: pictures::Images::default(),
            folder_named: std::cell::Cell::new(false),
            host: None,
            echo: echo::Echo::new(),
            held: Vec::new(),
            modifiers: Modifiers::default(),
            life: ended::Life::default(),
            recent: Vec::new(),
            link: None,
            opening: false,
            pressed_link: None,
            actions: None,
            heard_focus: focus_events.into(),
            listening,
            layout: None,
            row: px(1.0),
            scrolled: 0.0,
            over: false,
            bar: scrollbar::State::default(),
        }
    }

    /// The font the screen is drawn with, `height` points high.
    fn cell_font(&self, height: f32, cx: &App) -> CellFont {
        let family = self
            .font
            .family
            .clone()
            .map_or_else(|| cx.theme().mono_font_family.clone(), SharedString::from);
        let mut font = font(family);
        font.fallbacks = Some(FontFallbacks::from_fonts(self.font.fallbacks.clone()));
        font.weight = FontWeight(f32::from(self.font.weight.clamp(100, 900)));
        let settings = &self.settings;
        CellFont {
            ligatures: look::ligatures(settings.ligatures, &font.family),
            font,
            size: px(height),
            bold: FontWeight(f32::from(settings.bold_weight.clamp(100, 900))),
            floor: look::floor(settings, self.palette(cx).background()),
        }
    }

    /// The height of a row: as in Orca, a multiple of what the font itself asks for. A whole number of pixels, so
    /// that the backgrounds of the rows meet.
    fn row_of(&self, style: &CellFont, window: &Window) -> Pixels {
        let text = window.text_system();
        let font = text.resolve_font(&style.font);
        let natural = text.ascent(font, style.size) + text.descent(font, style.size).abs();
        px((f32::from(natural) * self.font.line_height).round())
    }

    /// Take what the settings say, now and for the frames that follow.
    pub fn configure(
        &mut self,
        font: FontConfig,
        settings: TerminalConfig,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = &self.session {
            session.configure(&cursor::options(&settings));
        }
        (self.font, self.settings) = (font, settings);
        self.blink = cursor::Blink::default();
        cx.notify();
    }

    /// The colors of this terminal in the mode of the window.
    fn palette(&self, cx: &App) -> Palette {
        shown_palette(&self.settings, cx)
    }

    /// The fill of the terminal.
    fn ground(&self, cx: &App) -> Hsla {
        let mut ground = Hsla::from(rgb(self.palette(cx).background().to_u32()));
        if crate::look::see_through(cx) {
            ground.a = self.settings.background_opacity.clamp(0.0, 1.0);
        }
        ground
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// Why no program runs here.
    #[cfg(test)]
    pub fn failure(&self) -> Option<String> {
        self.error.as_ref().map(ToString::to_string)
    }

    /// The rows of the screen, one per line.
    pub fn screen_text(&self) -> String {
        let Some(session) = &self.session else {
            return String::new();
        };
        let snapshot = session.snapshot();
        (0..session.size().rows)
            .map(|row| snapshot.row_text(row) + "\n")
            .collect()
    }

    /// Whether the agent that `reader` means is what reads this terminal. Nothing meant for an agent is written
    /// otherwise: the shell that is left when it ends would run it.
    pub fn read_by(&self, reader: &Reader) -> bool {
        // A lost connection to the daemon takes nothing.
        let session = self.session.as_ref().filter(|_| self.error.is_none());
        session.is_some_and(|session| reader.reads(session, self.host.is_some()))
    }

    /// The screen, when the agent reads.
    pub fn prompting(&self, reader: &Reader) -> Option<String> {
        if !self.read_by(reader) {
            return None;
        }
        let session = self.session.as_ref()?;
        let snapshot = session.snapshot();
        Some(
            (0..session.size().rows)
                .map(|row| snapshot.row_text(row) + "\n")
                .collect(),
        )
    }

    /// Whether what runs asked for pastes to be marked, as a shell does once it reads its line.
    pub fn takes_paste(&self) -> bool {
        self.session.as_ref().is_some_and(Session::takes_paste)
    }

    /// What the terminal still holds: its history and its screen.
    pub fn retained_text(&self) -> String {
        self.session.as_ref().map_or_default(Session::retained_text)
    }

    /// The middle of a cell, as a point of the window.
    #[cfg(test)]
    pub fn cell_middle(&self, row: u16, column: u16) -> Option<Point<Pixels>> {
        let layout = self.layout?;
        Some(point(
            layout.origin.x + layout.cell.width * (f32::from(column) + 0.5),
            layout.origin.y + layout.cell.height * (f32::from(row) + 0.5),
        ))
    }

    /// Stop hearing the session, which is about to be taken from under the view: what it says of its end is not for
    /// this view any more.
    pub fn detach(&mut self) {
        self.listening = None;
    }

    /// End the program, wherever it runs.
    pub fn close(&mut self) {
        if let Some(session) = &mut self.session {
            session.close();
        }
    }

    /// Enter a message for the agent; false, with nothing written, when it does not read.
    #[must_use]
    pub fn say(&self, reader: &Reader, text: &str) -> bool {
        self.paste_to(reader, text) && self.type_to(reader, &b"\r"[..])
    }

    /// Put text into the input of the agent as a paste, which it does not take yet; false, with nothing written,
    /// when it does not read.
    #[must_use]
    pub fn paste_to(&self, reader: &Reader, text: &str) -> bool {
        let session = self.session.as_ref().filter(|_| self.read_by(reader));
        session
            .inspect(|session| {
                self.life.draft();
                self.echo.reset();
                session.paste(text);
            })
            .is_some()
    }

    /// Send keys to the agent as they are; false, with nothing written, when it does not read.
    #[must_use]
    pub fn type_to(&self, reader: &Reader, keys: impl Into<Cow<'static, [u8]>>) -> bool {
        let session = self.session.as_ref().filter(|_| self.read_by(reader));
        session
            .inspect(|session| {
                self.echo.reset();
                session.input(keys);
            })
            .is_some()
    }

    /// Put text that the user dictated into the terminal they chose.
    pub fn paste(&self, text: &str) {
        if let Some(session) = &self.session {
            self.life.draft();
            self.echo.reset();
            session.paste(text);
        }
    }

    /// Send keys that are meant for whatever is there, as those of a command for the shell.
    pub fn send_bytes(&self, keys: Vec<u8>) {
        if let Some(session) = &self.session {
            self.life.draft();
            self.echo.reset();
            session.input(keys);
        }
    }

    /// Put a line into the input of the agent, which the user sends.
    #[must_use]
    pub fn paste_line(&self, reader: &Reader, line: &str) -> bool {
        let line: String = line.chars().filter(|c| !c.is_control()).collect();
        self.paste_to(reader, &line)
    }

    /// Say once which workspace the terminal is of, whose files its program may name for pictures. A program on a
    /// host names files of the host, which are not read here.
    pub fn name_picture_folder(&self, workspace: Option<&std::path::Path>) {
        if self.host.is_none()
            && let Some(session) = &self.session
            && !self.folder_named.replace(true)
        {
            session.allow_picture_files(workspace);
        }
    }

    pub fn working_directory(&self) -> Option<std::path::PathBuf> {
        self.session.as_ref().and_then(Session::working_directory)
    }

    /// What closing the terminal would stop.
    pub fn foreground(&self) -> Option<Vec<String>> {
        self.session.as_ref().and_then(Session::foreground)
    }

    pub fn running(&self) -> Running {
        // A terminal that could not be started runs nothing.
        self.session
            .as_ref()
            .map_or(Running::Nothing, Session::running)
    }

    /// The number of the first process of the terminal.
    pub fn process(&self) -> Option<u32> {
        self.session.as_ref().and_then(Session::process)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    fn report_focus(&self, focused: bool) {
        if let Some(session) = &self.session {
            session.report_focus(focused);
        }
    }

    fn send(&self, bytes: Vec<u8>) {
        if let Some(session) = &self.session {
            self.life.put();
            session.input(bytes);
        }
    }

    /// Clear or reset the screen.
    fn wipe(&self, wipe: Wipe, cx: &mut Context<Self>) {
        if let Some(session) = &self.session {
            session.wipe(wipe);
            cx.notify();
        }
    }

    fn select_all(&self, cx: &mut Context<Self>) {
        if let Some(session) = &self.session {
            session.select_all();
            self.selection_made(cx);
            cx.notify();
        }
    }

    /// What is selected, as it is copied.
    fn copied_text(&self) -> Option<String> {
        let text = self.session.as_ref().and_then(Session::selected_text)?;
        Some(if self.settings.trim_on_copy {
            look::without_gutter(&text)
        } else {
            text
        })
    }

    /// Put what is selected on the clipboard; false when nothing is.
    fn copy(&self, cx: &Context<Self>) -> bool {
        let text = self.copied_text();
        let selected = text.is_some();
        if let Some(text) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        selected
    }

    /// Enter the text of the clipboard into the program; of a picture, where it was saved.
    fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        if let Some(text) = item.text().filter(|text| !text.is_empty()) {
            if let Some(session) = &self.session {
                self.life.put();
                self.echo.reset();
                session.paste(&text);
                cx.notify();
            }
            return;
        }
        let picture = item.entries().iter().find_map(|entry| match entry {
            ClipboardEntry::Image(picture) => Some(picture),
            _ => None,
        });
        if let Some(picture) = picture {
            self.paste_picture(picture, cx);
        }
    }

    /// A key that is typed somewhere else than on the terminal, as on its preview: what a key and the input method
    /// would send, without the composing of the latter.
    pub fn type_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let pressed = event.keystroke.modifiers;
        if pressed.platform || self.session.is_none() {
            return;
        }
        let encoded = self.session.as_ref().is_some_and(|session| {
            encode_stroke(
                &event.keystroke.key,
                held_with(pressed),
                session.keyboard(),
                Stroke::Press,
            )
            .is_some()
        });
        if encoded {
            self.key_down(event, window, cx);
        } else if let Some(text) = &event.keystroke.key_char
            && !pressed.control
        {
            self.send(text.as_bytes().to_vec());
        }
        cx.stop_propagation();
    }

    /// Tab, which the window binds, from the preview of the terminal.
    pub fn type_tab(&self, back: bool) {
        self.send_stroke("tab", back);
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let pressed = event.keystroke.modifiers;
        if pressed.platform || self.session.is_none() {
            return;
        }
        self.show_cursor(cx);
        // Escape closes the card of a link; every other key closes it and goes on.
        if self.actions.take().is_some() {
            cx.notify();
            if key == "escape" {
                cx.stop_propagation();
                return;
            }
        }
        // The keys of a composition belong to the input method. One that still arrives here must not be typed: it would
        // replace the composition.
        if !self.preedit.is_empty() {
            cx.stop_propagation();
            return;
        }
        let Some(session) = &self.session else { return };
        if pressed.shift && !pressed.control && !pressed.alt && !session.alternate_screen() {
            let handled = match key {
                "pageup" => {
                    session.scroll_pages(1);
                    true
                }
                "pagedown" => {
                    session.scroll_pages(-1);
                    true
                }
                "home" => {
                    session.scroll_to_oldest();
                    true
                }
                "end" => {
                    session.scroll_to_newest();
                    true
                }
                _ => false,
            };
            if handled {
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        // Ctrl+Shift+C that found nothing to copy would be sent as Ctrl+C. Only a program that asked for the keyboard
        // of kitty can tell the two apart, and it gets the key.
        if pressed.control && pressed.shift && !pressed.alt && key == "c" {
            let keyboard = session.keyboard();
            if !(keyboard.disambiguate || keyboard.all_as_escapes) {
                cx.stop_propagation();
                return;
            }
        }
        let stroke = if event.is_held {
            Stroke::Repeat
        } else {
            Stroke::Press
        };
        let key = event.keystroke.key.clone();
        if let Some(bytes) = encode_stroke(&key, held_with(pressed), session.keyboard(), stroke) {
            self.life.put();
            self.predict(&bytes, cx);
            if let Some(session) = &self.session {
                session.input(bytes);
            }
            if stroke == Stroke::Press {
                if key == "enter" && !pressed.shift && !pressed.alt && !pressed.control {
                    cx.emit(PaneEvent::Entered);
                }
                self.held.push(key);
            }
            // Otherwise the text of the key would arrive a second time through the input handler.
            cx.stop_propagation();
        }
    }

    /// A program that asked for it is told when a key that it was sent is let go.
    fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, _: &mut Context<Self>) {
        let key = &event.keystroke.key;
        let Some(index) = self.held.iter().position(|held| held == key) else {
            return;
        };
        self.held.swap_remove(index);
        let Some(session) = &self.session else { return };
        let modifiers = held_with(event.keystroke.modifiers);
        if let Some(bytes) = encode_stroke(key, modifiers, session.keyboard(), Stroke::Release) {
            session.input(bytes);
        }
    }

    /// A program that asked for every key is also told of a modifier that is pressed or let go alone.
    fn modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        let now = event.modifiers;
        let before = std::mem::replace(&mut self.modifiers, now);
        let Some(session) = &self.session else { return };
        for (modifier, was, is) in [
            (Modifier::Shift, before.shift, now.shift),
            (Modifier::Control, before.control, now.control),
            (Modifier::Alt, before.alt, now.alt),
            (Modifier::Super, before.platform, now.platform),
        ] {
            if was != is
                && let Some(bytes) = encode_modifier(
                    modifier,
                    is,
                    held_with(now),
                    now.platform,
                    session.keyboard(),
                )
            {
                session.input(bytes);
            }
        }
    }

    /// Send a key that the window takes before [`Self::key_down`] sees it.
    fn send_stroke(&self, key: &str, shift: bool) {
        let Some(session) = &self.session else { return };
        let modifiers = KeyModifiers {
            shift,
            ..KeyModifiers::default()
        };
        if let Some(bytes) = encode_stroke(key, modifiers, session.keyboard(), Stroke::Press) {
            self.life.put();
            session.input(bytes);
        }
    }

    /// Fit the session to the bounds, and take what is to be drawn.
    fn prepare(
        &mut self,
        bounds: Bounds<Pixels>,
        cell: gpui_kit::Size<Pixels>,
        palette: &Palette,
    ) -> Option<Snapshot> {
        let session = self.session.as_mut()?;
        // The scrollbar has a strip of its own, which no cell reaches.
        let width = bounds.size.width - scrollbar::WIDTH;
        session.resize(CellSize {
            columns: whole(width / cell.width).max(2),
            rows: whole(bounds.size.height / cell.height).max(1),
            cell_width: whole(cell.width / px(1.0)),
            cell_height: whole(cell.height / px(1.0)),
        });
        let mut snapshot = session.snapshot_in(palette);
        let style = self.settings.predictive_echo_style;
        self.echo.draw(&mut snapshot, palette, style);
        // Looked at with every frame: the screen may change under a pointer that stays.
        self.link = self.hovered.and_then(|(row, column)| {
            let position = Position {
                row,
                column,
                right_half: false,
            };
            links::found_at(session, position)
        });
        self.bar.place(bounds, &snapshot, session.size().rows);
        self.layout = Some(Layout {
            origin: bounds.origin,
            cell,
            cursor: snapshot.cursor,
        });
        Some(snapshot)
    }
}

const fn held_with(pressed: gpui_kit::Modifiers) -> KeyModifiers {
    KeyModifiers {
        shift: pressed.shift,
        alt: pressed.alt,
        control: pressed.control,
    }
}

/// The whole cells or pixels in a length.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn whole(length: f32) -> u16 {
    length.clamp(0.0, f32::from(u16::MAX)) as u16
}

fn cell_origin(
    origin: Point<Pixels>,
    cell: gpui_kit::Size<Pixels>,
    (row, column): (u16, u16),
) -> Point<Pixels> {
    point(
        origin.x + cell.width * f32::from(column),
        origin.y + cell.height * f32::from(row),
    )
}

/// The font and the size the screen is drawn with.
struct CellFont {
    font: Font,
    size: Pixels,
    /// The weight of bold text.
    bold: FontWeight,
    ligatures: bool,
    /// The contrast that text is to have on its background.
    floor: f32,
}

fn shape(
    text: &str,
    size: Pixels,
    font: Font,
    color: Hsla,
    underline: bool,
    strikeout: bool,
    window: &Window,
) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: underline.then(|| UnderlineStyle {
            thickness: px(1.0),
            color: Some(color),
            wavy: false,
        }),
        strikethrough: strikeout.then(|| StrikethroughStyle {
            thickness: px(1.0),
            color: Some(color),
        }),
    };
    window
        .text_system()
        .shape_line(SharedString::from(text.to_owned()), size, &[run], None)
}

fn paint_text(
    line: &ShapedLine,
    origin: Point<Pixels>,
    height: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    // Fails only for a glyph that cannot be rasterized: that character stays blank.
    let _ = line.paint(origin, height, TextAlign::Left, None, window, cx);
}

/// A separator of Powerline, the triangles a prompt puts between its parts.
#[derive(Clone, Copy)]
struct Separator {
    points_right: bool,
    solid: bool,
}

/// These are drawn here and not taken from the font: they must fill their cell exactly to join what is beside
/// them, and Nerd Fonts patched into a narrow font draw them twice as wide.
fn separator(text: &str) -> Option<Separator> {
    let (points_right, solid) = match text {
        "\u{e0b0}" => (true, true),
        "\u{e0b1}" => (true, false),
        "\u{e0b2}" => (false, true),
        "\u{e0b3}" => (false, false),
        _ => return None,
    };
    Some(Separator {
        points_right,
        solid,
    })
}

fn paint_separator(separator: Separator, cell: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let (flat, tip) = if separator.points_right {
        (cell.left(), cell.right())
    } else {
        (cell.right(), cell.left())
    };
    let mut path = if separator.solid {
        PathBuilder::fill()
    } else {
        PathBuilder::stroke(px(1.0))
    };
    path.move_to(point(flat, cell.top()));
    path.line_to(point(tip, cell.center().y));
    path.line_to(point(flat, cell.bottom()));
    if separator.solid {
        path.close();
    }
    // Fails only for a path that cannot be tessellated, which a triangle in a cell is not.
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// The colors behind the characters. The cell that a block cursor covers gets none.
fn paint_backgrounds(
    frame: &Frame,
    covered: Option<(u16, u16)>,
    origin: Point<Pixels>,
    cell: gpui_kit::Size<Pixels>,
    window: &mut Window,
) {
    let Frame {
        snapshot, palette, ..
    } = frame;
    // Every background before any character: the icons of a Nerd Font are wider than their cell, and the
    // background of the next cell would cut them off.
    for c in &snapshot.cells {
        let at = cell_origin(origin, cell, (c.row, c.column));
        let width = if c.wide { cell.width * 2.0 } else { cell.width };
        let under_cursor = covered == Some((c.row, c.column));
        if let Some(found) = c.found.filter(|_| !under_cursor) {
            let color = match found {
                Match::Current => find::CURRENT,
                Match::Other => find::MATCH,
            };
            let area = Bounds::new(at, size(width, cell.height));
            window.paint_quad(fill(area, rgb(color)));
            if found == Match::Current {
                let line = |top: Pixels| {
                    fill(
                        Bounds::new(point(at.x, top), size(width, px(1.0))),
                        rgb(find::CURRENT_EDGE),
                    )
                };
                window.paint_quad(line(at.y));
                window.paint_quad(line(at.y + cell.height - px(1.0)));
            }
        } else if c.selected && !under_cursor {
            window.paint_quad(fill(
                Bounds::new(at, size(width, cell.height)),
                rgb(palette.selection_background().to_u32()),
            ));
        } else if c.background != palette.background() {
            window.paint_quad(fill(
                Bounds::new(at, size(width, cell.height)),
                rgb(c.background.to_u32()),
            ));
        }
    }
}

/// What one frame shows.
struct Frame {
    snapshot: Snapshot,
    /// What the input method is composing.
    preedit: String,
    /// Absent in the dark half of a blink.
    caret: Option<cursor::Caret>,
    palette: Palette,
    pictures: Vec<pictures::Shown>,
}

/// The color of the character of a cell.
fn text_color(frame: &Frame, c: &Cell, covered: Option<(u16, u16)>, floor: f32) -> Rgb {
    let palette = &frame.palette;
    if covered == Some((c.row, c.column)) {
        return palette.cursor_accent();
    }
    if c.found.is_some() {
        // The backgrounds of the matches are dark in both schemes.
        return find::TEXT;
    }
    let (foreground, background) = if c.selected {
        (
            palette.selection_foreground(),
            palette.selection_background(),
        )
    } else {
        (c.foreground, c.background)
    };
    // Lines and blocks draw shapes with the colors beside them, not text.
    let shape = c
        .text
        .starts_with(|first| ('\u{2500}'..='\u{259f}').contains(&first));
    // As xterm, faint text is held to half the contrast and then drawn half over its background.
    let floor = if c.dim { (floor / 2.0).max(1.0) } else { floor };
    let shown = if shape {
        foreground
    } else {
        look::readable(foreground, background, floor)
    };
    if c.dim {
        look::faint(shown, background)
    } else {
        shown
    }
}

/// The characters, one cell after another; signs that the font joins are drawn as one piece.
fn paint_cells(
    frame: &Frame,
    covered: Option<(u16, u16)>,
    origin: Point<Pixels>,
    cell: gpui_kit::Size<Pixels>,
    style: &CellFont,
    window: &mut Window,
    cx: &mut App,
) {
    let cells = &frame.snapshot.cells;
    let floor = style.floor;
    let mut at_cell = 0;
    while let Some(c) = cells.get(at_cell) {
        let at = cell_origin(origin, cell, (c.row, c.column));
        let foreground = text_color(frame, c, covered, floor);
        let mut font = style.font.clone();
        if c.bold {
            font.weight = style.bold;
        }
        if c.italic {
            font.style = FontStyle::Italic;
        }
        let color = rgb(foreground.to_u32()).into();
        if let Some(separator) = separator(&c.text) {
            paint_separator(separator, Bounds::new(at, cell), color, window);
            at_cell += 1;
            continue;
        }
        let mut text = c.text.clone();
        let mut joined = 1;
        if style.ligatures && look::joins(&c.text) {
            let more = cells[at_cell + 1..].iter().take_while(|next| {
                let apart = u16::try_from(text.len()).unwrap_or(u16::MAX);
                let follows = next.row == c.row && next.column == c.column.saturating_add(apart);
                let alike = next.bold == c.bold
                    && next.italic == c.italic
                    && next.underline == c.underline
                    && next.strikeout == c.strikeout
                    && text_color(frame, next, covered, floor) == foreground;
                let more = follows && alike && look::joins(&next.text);
                if more {
                    text.push_str(&next.text);
                }
                more
            });
            joined += more.count();
        }
        let line = shape(
            &text,
            style.size,
            font,
            color,
            c.underline,
            c.strikeout,
            window,
        );
        paint_text(&line, at, cell.height, window, cx);
        at_cell += joined;
    }
}

fn paint_screen(
    frame: &Frame,
    origin: Point<Pixels>,
    cell: gpui_kit::Size<Pixels>,
    style: &CellFont,
    window: &mut Window,
    cx: &mut App,
) {
    let Frame {
        snapshot,
        preedit,
        caret,
        palette,
        pictures,
    } = frame;
    let caret = *caret;
    // A filled block takes the place of the background, and the character on it is drawn in the color of that.
    let covered = caret.filter(|caret| caret.covers()).and(snapshot.cursor);
    pictures::paint(pictures, true, origin, cell, window);
    paint_backgrounds(frame, covered, origin, cell, window);
    if let (Some(caret), Some(cursor), true) = (caret, snapshot.cursor, preedit.is_empty()) {
        let wide = snapshot
            .cells
            .iter()
            .any(|c| (c.row, c.column) == cursor && c.wide);
        let width = if wide { cell.width * 2.0 } else { cell.width };
        let at = cell_origin(origin, cell, cursor);
        caret.paint(
            Bounds::new(at, size(width, cell.height)),
            palette.cursor().to_u32(),
            window,
        );
    }
    paint_cells(frame, covered, origin, cell, style, window, cx);
    pictures::paint(pictures, false, origin, cell, window);

    let Some(cursor) = snapshot.cursor else {
        return;
    };
    let at = cell_origin(origin, cell, cursor);
    if !preedit.is_empty() {
        let line = shape(
            preedit,
            style.size,
            style.font.clone(),
            rgb(palette.foreground().to_u32()).into(),
            true,
            false,
            window,
        );
        window.paint_quad(fill(
            Bounds::new(at, size(line.width, cell.height)),
            rgb(palette.background().to_u32()),
        ));
        paint_text(&line, at, cell.height, window, cx);
    }
}

/// A line under each cell of the link that the mouse is on.
fn underline(
    cells: &[(u16, u16)],
    origin: Point<Pixels>,
    cell: gpui_kit::Size<Pixels>,
    color: orcxide_terminal::Rgb,
    window: &mut Window,
) {
    let color = rgb(color.to_u32());
    for &at in cells {
        let at = cell_origin(origin, cell, at);
        window.paint_quad(fill(
            Bounds::new(
                point(at.x, at.y + cell.height - px(2.0)),
                size(cell.width, px(1.0)),
            ),
            color,
        ));
    }
}

impl TerminalView {
    /// The cells, the cursor and the scrollbar, drawn as large as the room there is.
    fn screen(
        focus: FocusHandle,
        style: CellFont,
        line_height: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = cx.entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, cx| {
                let font_id = window.text_system().resolve_font(&style.font);
                let width = window
                    .text_system()
                    .em_advance(font_id, style.size)
                    .unwrap_or_else(|_| style.size * 0.6);
                let cell = size(width, line_height);
                window.handle_input(&focus, ElementInputHandler::new(bounds, view.clone()), cx);
                let palette = view.read(cx).palette(cx);
                let focused = focus.is_focused(window);
                let (frame, link, bar) = view.update(cx, |this, cx| {
                    let frame = this.prepare(bounds, cell, &palette).map(|snapshot| Frame {
                        palette,
                        caret: this.caret(&snapshot, focused, cx),
                        preedit: this.preedit.clone(),
                        pictures: this.session.as_ref().map_or_else(Vec::new, |session| {
                            this.images.shown(&snapshot, session, window, cx)
                        }),
                        snapshot,
                    });
                    let link = this.link.as_ref().map(|link| link.cells.clone());
                    (frame, link, this.thumb())
                });
                if let Some(frame) = frame {
                    paint_screen(&frame, bounds.origin, cell, &style, window, cx);
                }
                if let Some(cells) = link {
                    window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                    underline(&cells, bounds.origin, cell, palette.foreground(), window);
                }
                if let Some(thumb) = bar {
                    scrollbar::paint(thumb, palette.foreground().to_u32(), window);
                }
            },
        )
        .size_full()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // While the keys are here, typing hides the mouse only when the setting says so.
        if self.focus.is_focused(window) {
            cx.set_cursor_hide_mode(if self.settings.hide_mouse_while_typing {
                CursorHideMode::OnTyping
            } else {
                CursorHideMode::Never
            });
        }
        let focus = self.focus.clone();
        let style = self.cell_font(self.size(), cx);
        let line_height = self.row_of(&style, window);
        self.row = line_height;

        let screen = Self::screen(focus, style, line_height, cx);

        let menu_of = cx.entity();
        let terminal = div()
            .id("terminal")
            .flex_1()
            .min_h_0()
            .px(px(f32::from(self.settings.padding_x.min(512))))
            .py(px(f32::from(self.settings.padding_y.min(512))))
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(Self::key_up))
            .on_modifiers_changed(cx.listener(Self::modifiers_changed))
            .on_scroll(cx.listener(Self::scroll))
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .drag_over::<DraggedFile>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(|this, dropped: &ExternalPaths, window, cx| {
                this.drop_files(dropped.paths(), window, cx);
            }))
            .on_drop(cx.listener(|this, dragged: &DraggedFile, window, cx| {
                this.drop_files(dragged.paths(), window, cx);
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::press))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::press))
            .on_mouse_move(cx.listener(Self::drag))
            .on_hover(cx.listener(|this, over, _, cx| {
                this.over = *over;
                if *over {
                    cx.emit(PaneEvent::Hovered);
                } else {
                    this.hovered = None;
                }
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::release))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom_by(Some(1.0), cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom_by(Some(-1.0), cx)))
            .on_action(cx.listener(|this, _: &ResetSize, _, cx| this.zoom_by(None, cx)))
            .on_action(cx.listener(|this, _: &Search, window, cx| this.open_find(window, cx)))
            .on_action(cx.listener(|this, _: &CopySelection, _, cx| {
                // While a text is composed, the keys are the input method's. Without a selection the key is the
                // program's: Ctrl+C interrupts it.
                if !this.preedit.is_empty() || !this.copy(cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &Paste, _, cx| {
                if this.preedit.is_empty() {
                    this.paste_clipboard(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &ClearScreen, _, cx| this.wipe(Wipe::Clear, cx)))
            .on_action(cx.listener(|this, _: &SendTab, _, _| this.send_stroke("tab", false)))
            .on_action(cx.listener(|this, _: &SendBackTab, _, _| this.send_stroke("tab", true)))
            .children(self.error.clone())
            .child(screen)
            // A program that asks for the mouse keeps the right button, unless Shift is held.
            .context_menu(move |menu, window, cx| Self::menu(&menu_of, menu, window, cx));

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(self.ground(cx))
            .text_color(rgb(self.palette(cx).foreground().to_u32()))
            .child(terminal)
            // Over the terminal and not inside it: its keys must not reach the program.
            .children(self.find_bar(cx))
            .children(self.zoom_said(cx))
            .children(self.ended_card(cx))
            .children(self.link_card(cx))
    }
}

/// The input method sees the composition as the whole text: what is on the screen is not text it can edit.
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.preedit.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.preedit.is_empty()).then(|| 0..self.preedit.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.preedit.clear();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preedit.clear();
        self.predict(text.as_bytes(), cx);
        self.send(text.as_bytes().to_vec());
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        new_text.clone_into(&mut self.preedit);
        self.echo.reset();
        cx.notify();
    }

    /// Where the candidate window goes.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout?;
        let cursor = layout.cursor?;
        Some(Bounds::new(
            cell_origin(element_bounds.origin, layout.cell, cursor),
            layout.cell,
        ))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests;
