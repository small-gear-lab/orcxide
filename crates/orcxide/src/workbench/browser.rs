//! The browser view: the page that the Chromium of orcxide shows, as a stream of its frames. A press on the picture
//! is a press on the page; in picking or annotating, it takes the element there for the agent of the workspace.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex, PoisonError};

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::annotate::Annotations;
use super::confirm::{Choice, Confirmation, Line};
use super::design::Grabbed;
use super::floating::FLOATING;
use super::pins::close_glyph;
use super::tab_moves::DraggedPage;
use super::tours::TourTarget;
use super::{Overlay, Workbench};
mod agent_cursor;
mod context;
mod devtools;
mod downloads;
mod external;
mod failure;
mod favicons;
mod find;
pub(super) mod history;
mod link_status;
mod live;
mod markup;
mod memory;
mod menu;
mod new_tab;
mod passwords;
mod permissions;
mod route;
mod scrollbars;
mod select;
mod sign_in;
mod slots;
mod tab_menu;

use find::Find;
use history::Visits;
use route::{Gate, Spot, TabsOf};

use crate::browser::address::{address, typed_address};
use crate::browser::context::Under;
use crate::browser::dialogs::{Asked, Chooser, Dialog, Event, Kind, Watcher};
use crate::browser::display::{self, Display, Scheme};
use crate::browser::downloads::Download;
use crate::browser::failure::Failure;
use crate::browser::links::opens_in_app;

use crate::browser::tabs::Tabs;
use crate::browser::view::{self, View};
use crate::browser::viewport::{self, Preset};
use crate::browser::zoom::{self, Step};
use crate::browser::{BrowserTab, Key, Outline, Place, Session, session};
use crate::config::Config;
use crate::config::LinkPlacement;
use crate::design::Picked;
use crate::groups::{Item, Side};
use crate::i18n::{tr, trf};
use crate::pages;
use crate::saved::SavedBrowser;
use crate::terminal_view::DraggedFile;

/// The size of the page before the view has been drawn once.
const PAGE: (u32, u32) = (900, 600);

/// The key context of the whole view.
pub(super) const VIEW: &str = "Browser";

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod view_keys {
    gpui_kit::actions!(
        browser,
        [
            BrowserBack,
            BrowserForward,
            BrowserReload,
            BrowserHardReload,
            BrowserAddressBar,
            BrowserGrab,
            BrowserAnnotate
        ]
    );
}
pub(super) use view_keys::*;

/// The key context of the page: there Tab is the page's.
const CONTEXT: &str = "BrowserPage";

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(
        browser,
        [
            PageTab,
            PageBackTab,
            FindInBrowser,
            BrowserZoomIn,
            BrowserZoomOut,
            BrowserZoomReset,
            ShowBrowserHistory
        ]
    );
}
pub(super) use keys::{
    BrowserZoomIn, BrowserZoomOut, BrowserZoomReset, FindInBrowser, ShowBrowserHistory,
};
use keys::{PageBackTab, PageTab};

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", PageTab, Some(CONTEXT)),
        KeyBinding::new("shift-tab", PageBackTab, Some(CONTEXT)),
    ]);
}

/// The key as the page is told it. None for what the page is not given.
pub(in crate::workbench) fn page_key(stroke: &Keystroke) -> Option<Key> {
    let held = stroke.modifiers;
    // Super belongs to the desktop.
    if held.platform {
        return None;
    }
    let modifiers = u32::from(held.alt) + 2 * u32::from(held.control) + 8 * u32::from(held.shift);
    let named = |key: &str, code, text: Option<&str>| {
        Some(Key {
            name: key.to_owned(),
            code,
            text: text
                .filter(|_| !held.control && !held.alt)
                .map(str::to_owned),
            modifiers,
        })
    };
    match stroke.key.as_str() {
        "enter" => named("Enter", 13, Some("\r")),
        "backspace" => named("Backspace", 8, None),
        "tab" => named("Tab", 9, None),
        "escape" => named("Escape", 27, None),
        "space" => named(" ", 32, Some(" ")),
        "pageup" => named("PageUp", 33, None),
        "pagedown" => named("PageDown", 34, None),
        "end" => named("End", 35, None),
        "home" => named("Home", 36, None),
        "left" => named("ArrowLeft", 37, None),
        "up" => named("ArrowUp", 38, None),
        "right" => named("ArrowRight", 39, None),
        "down" => named("ArrowDown", 40, None),
        "delete" => named("Delete", 46, None),
        name => {
            // With Control or Alt a key is a command; without, it is what it types.
            let typed = stroke
                .key_char
                .as_deref()
                .filter(|_| !held.control && !held.alt);
            let key = typed.unwrap_or(name);
            let mut characters = key.chars();
            let (first, None) = (characters.next()?, characters.next()) else {
                // A longer name is a key that types nothing and is not listed above.
                return typed.and_then(|text| named(text, 0, Some(text)));
            };
            let code = if first.is_ascii_alphanumeric() {
                u32::from(first.to_ascii_uppercase())
            } else {
                0
            };
            named(key, code, typed)
        }
    }
}

/// How far a notch of a wheel scrolls, per line that it says.
const LINE: Pixels = px(40.);

impl Browser {
    pub(super) fn tab_ids(&self) -> Vec<String> {
        let parked = self.parked.values().flat_map(|(tabs, _)| tabs);
        let all = self.tabs.iter().chain(parked);
        all.map(|tab| tab.id.clone()).collect()
    }
}

#[derive(Default)]
pub(super) struct Browser {
    /// What is brought over from the other browsers.
    pub(in crate::workbench) imports: super::browser_import::Imports,
    fields: Option<Fields>,
    /// The picture of the page, and the size it was taken at.
    picture: Option<(PathBuf, (u32, u32))>,
    /// The zoom of that picture, in percent; 0 before there is one.
    zoom: u16,
    /// The zoom that the site of that page has of its own; none for one at the usual zoom.
    own_zoom: Option<u16>,
    /// The "Viewport Size" of the tabs that have one.
    viewports: Viewports,
    /// The picture is of a screen of a size of its own, not of the room.
    fixed: bool,
    /// How far the pane is moved over such a screen.
    pan: Rc<Cell<viewport::Pan>>,
    /// How the site of the page is shown; none for a page without one.
    display: Option<Display>,
    find: Find,
    visits: Visits,
    new_tab: new_tab::NewTab,
    /// When an application was last opened for a page without asking.
    launched: Option<std::time::Instant>,
    /// What is asked of the page and not done yet, in order.
    waiting: VecDeque<Ask>,
    place: Place,
    /// What the page that is shown says when it did not load.
    failed: Option<failure::Failed>,
    /// The pages of before the restart, until the browser has them again.
    pub(super) kept: Option<SavedBrowser>,
    /// The tabs of the browser, in the order they are shown in, and the one that is shown.
    tabs: Vec<BrowserTab>,
    /// Which workspace each of them is of.
    owners: Tabs,
    /// The workspace whose tab the picture is of, or is being asked for, and through what it reaches the network.
    spot: Spot,
    /// The browser that `tabs` and `owners` are of.
    at: slots::Slot,
    /// The tabs of the other browsers: of the other profiles, and of those that go through SSH hosts.
    parked: BTreeMap<slots::Slot, TabsOf>,
    /// The place of each tab in the row, among those of all the browsers.
    ranks: BTreeMap<String, usize>,
    next_rank: usize,
    /// What is asked about the profile of the tab.
    profile_asked: Option<slots::Asked>,
    /// The tab that is switched to another profile: it goes when the new one is there.
    replacing: Option<(slots::Slot, String)>,
    /// The hosts that were seen to be reached and to forward.
    verified: BTreeSet<String>,
    /// Why the pages of the workspace cannot be shown, and what was asked of them.
    gate: Option<Gate>,
    pub(super) shown: String,
    pub(super) picking: bool,
    /// The element that was picked, while nothing has been done with it.
    pub(super) grabbed: Option<Grabbed>,
    pub(super) annotations: Annotations,
    pub(super) selecting: select::Selecting,
    pub(super) marking: markup::Marking,
    busy: bool,
    pub(super) said: Option<SharedString>,
    /// Where the page is on the screen, as drawn last: the picture is at its top left.
    /// Where the pointer was last seen over the page.
    pointer: Point<Pixels>,
    area: Rc<Cell<Bounds<Pixels>>>,
    listening: Listening,
    /// What the pages download or have downloaded, the oldest first.
    downloads: Vec<Download>,
    /// The context menu of the page, and where the last one was asked for.
    menu: Option<context::Menu>,
    menu_at: Point<Pixels>,
    /// The dialogs that are open, by their tab.
    dialogs: BTreeMap<String, Dialog>,
    /// What sites ask to use, the oldest first, by the tab they are on.
    permissions: Vec<(String, Asked)>,
    /// The list of saved logins under a field, and the offers to save one.
    passwords: passwords::Page,
    /// The frames of the page that is seen.
    live: live::Page,
    /// The developer tools that are docked to tabs.
    tools: devtools::Tools,
    /// Waits for the chooser of files of the desktop, while one is open for a page.
    choosing: Option<Task<()>>,
    /// By tab: the icon of its page.
    favicons: std::collections::BTreeMap<String, Arc<gpui_kit::Image>>,
    /// By host: the icon that a page of it had, for the lists of addresses.
    site_icons: std::collections::BTreeMap<String, Arc<gpui_kit::Image>>,
}

/// A number of pixels of a page as a length of the window.
fn length(pixels: u32) -> f32 {
    f32::from(u16::try_from(pixels).unwrap_or(u16::MAX))
}

impl Browser {
    /// The sizes of the picture and of its room, when it is of a screen of its own.
    fn screen(&self) -> Option<((f32, f32), (f32, f32))> {
        let room = self.area.get().size;
        let room = (f32::from(room.width), f32::from(room.height));
        let (_, size) = self.picture.as_ref()?;
        (self.fixed && room.0 > 0. && room.1 > 0.).then(|| ((length(size.0), length(size.1)), room))
    }

    /// Where the picture is drawn, from the top left of its room.
    fn placed(&self) -> (f32, f32) {
        self.screen().map_or((0., 0.), |(size, room)| {
            viewport::placed(size, room, self.pan.get())
        })
    }

    /// Move the pane over a screen that does not fit; false where the turn of the wheel is the page's.
    fn pan_by(&self, by: (f32, f32)) -> bool {
        let moved = self
            .screen()
            .and_then(|(size, room)| viewport::panned(size, room, self.pan.get(), by));
        self.pan.set(moved.unwrap_or_else(|| self.pan.get()));
        moved.is_some()
    }

    /// Another screen, or another tab, is looked at from its top left.
    fn look_at(&self, tab: &str, viewports: &Viewports) {
        if self.shown != tab || self.viewport() != viewports.get(tab).copied() {
            self.pan.set((0., 0.));
        }
    }

    fn picture_element(&self) -> Option<Img> {
        let (left, top) = self.placed();
        self.picture.clone().map(|(picture, size)| {
            let pixels = |size: u32| px(length(size));
            let frame = self.live.drawn(&self.shown);
            frame
                .map_or_else(|| img(picture), img)
                .absolute()
                .top(px(top))
                .left(px(left))
                .w(pixels(size.0))
                .h(pixels(size.1))
        })
    }

    /// The "Viewport Size" of the tab that is shown.
    pub(super) fn viewport(&self) -> Option<&'static Preset> {
        self.viewports.get(&self.shown).copied()
    }

    const fn zoom_percent(&self) -> u16 {
        if self.zoom == 0 { 100 } else { self.zoom }
    }
}

type Viewports = BTreeMap<String, &'static Preset>;

/// The connections that listen for the dialogs of the tabs that were looked at.
#[derive(Clone)]
struct Listening {
    watchers: Arc<Mutex<BTreeMap<String, Watcher>>>,
    open: Arc<AtomicUsize>,
    events: (async_channel::Sender<Event>, async_channel::Receiver<Event>),
    downloading: downloads::Listening,
    passwords: passwords::Listening,
    memory: memory::Watching,
}

impl Default for Listening {
    fn default() -> Self {
        Self {
            watchers: Arc::default(),
            open: Arc::default(),
            events: async_channel::unbounded(),
            downloading: downloads::Listening::default(),
            passwords: passwords::Listening::default(),
            memory: memory::Watching::default(),
        }
    }
}

impl Listening {
    /// Listen to the tab that `page` shows, before anything can open a dialog there.
    fn to(&self, page: &mut Session, profile: &Path) {
        self.downloading.to(profile);
        page.wait_behind(self.open.clone());
        let tab = page.shown();
        self.passwords.to(profile, &tab);
        self.memory.to(profile, &tab);
        let mut watchers = self.watchers.lock().unwrap_or_else(PoisonError::into_inner);
        // A tab that holds a dialog already cannot be listened to: Reload is the way out of it.
        if !watchers.contains_key(&tab)
            && let Ok(watcher) =
                Watcher::watch(profile, &tab, self.open.clone(), self.events.0.clone())
        {
            watchers.insert(tab, watcher);
        }
    }

    /// Drop what listened to the tabs `gone`, whose pages were unloaded: they are listened to anew when shown.
    fn drop_of(&self, gone: &[String]) {
        self.passwords.drop_of(gone);
        let mut watchers = self.watchers.lock().unwrap_or_else(PoisonError::into_inner);
        watchers.retain(|tab, _| !gone.contains(tab));
    }

    fn answer(&self, tab: &str, accept: bool, text: String) {
        let watchers = self.watchers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(watcher) = watchers.get(tab) {
            watcher.answer(accept, text);
        }
    }

    fn permit(&self, tab: &str, asked: Asked, decision: Option<bool>) {
        let watchers = self.watchers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(watcher) = watchers.get(tab) {
            watcher.permit(asked, decision);
        }
    }

    fn sign_in(&self, tab: &str, credentials: Option<(String, String)>) {
        let watchers = self.watchers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(watcher) = watchers.get(tab) {
            watcher.sign_in(credentials);
        }
    }

    fn choose(&self, tab: &str, chooser: Chooser, files: Vec<String>) {
        let watchers = self.watchers.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(watcher) = watchers.get(tab) {
            watcher.choose(chooser, files);
        }
    }
}

/// What a dialog is headed: who says it.
fn heading(url: &str) -> String {
    let origin = url.split_once("://").and_then(|(scheme, rest)| {
        let host = rest.split(['/', '?', '#']).next()?;
        (scheme.starts_with("http") && !host.is_empty()).then_some(host)
    });
    origin.map_or_else(
        || tr("This page says").to_owned(),
        |origin| trf("{} says", &[origin]),
    )
}

struct Fields {
    address: Entity<InputState>,
    typed: Entity<InputState>,
    /// The answer of a prompt.
    answer: Entity<InputState>,
    /// The user name and the password of a sign-in that a server asks for.
    username: Entity<InputState>,
    password: Entity<InputState>,
    /// What is looked for in the page.
    find: Entity<InputState>,
    /// What is looked for in the history.
    sought_visit: Entity<InputState>,
    /// Has the keyboard while a dialog is open.
    dialog: FocusHandle,
    /// Has the keyboard when the page is typed into.
    page: FocusHandle,
    _events: [Subscription; 8],
}

/// What is asked of the page.
#[derive(Debug, PartialEq)]
enum Ask {
    /// Open the pages of before the restart, when the browser does not have pages of its own.
    Restore(SavedBrowser),
    /// Show the tab of the workspace that has come to the front.
    Turn,
    Open(String),
    /// Open the page of a link: in a new tab, or in the one shown while that is empty.
    Link(String),
    Reload,
    /// Pass the warning about the certificate of the page.
    Proceed,
    /// Without what the browser has kept of the page.
    HardReload,
    Back,
    Forward,
    /// Show the page as a screen of this size, or of that of its room.
    Viewport(Option<&'static Preset>),
    /// "Appearance" of the site: light, dark, or that of the window.
    Appearance(Option<Scheme>),
    /// "Fit to Width" of the site.
    FitWidth(bool),
    NewTab,
    ShowTab(String),
    /// Close a tab; `next` is shown if it was the one shown.
    CloseTab {
        id: String,
        next: Option<String>,
    },
    /// A click, the last number saying which of a row of them.
    Press(f32, f32, usize),
    Drag((f32, f32), (f32, f32)),
    /// Copy what is selected, or cut it.
    Copy {
        cut: bool,
    },
    Scroll {
        at: (f32, f32),
        by: (f32, f32),
    },
    Key(Key),
    /// Put a text into the page at once.
    Insert(String),
    Enter(String),
    /// The element at a point, or so many steps from it.
    Pick(f32, f32, String, select::Picking),
    /// The same, only to say which it is.
    Hover(f32, f32, String),
    /// Draw over the page what is pointed at and chosen.
    Layer(Vec<Outline>),
    /// Take a picture of the page to draw on.
    Freeze,
    /// Look for a text and go some occurrences on.
    Find(String, i32),
    Zoom(Step),
    /// What the context menu asks.
    Context(context::Wanted),
}

/// The tab of `row` that shows the address `url`.
fn showing(row: &[&BrowserTab], url: &str) -> Option<String> {
    let tab = row.iter().find(|tab| tab.url == url);
    tab.map(|tab| tab.id.clone())
}

/// Put `what` after what waits. The turns of a wheel that wait are one turn, where the last of them was.
fn queue(waiting: &mut VecDeque<Ask>, what: Ask) {
    match (waiting.back_mut(), what) {
        // Of what is typed to be found, only the last is looked for.
        (Some(Ask::Find(sought, 0)), Ask::Find(newer, 0)) => *sought = newer,
        (
            Some(Ask::Scroll { at, by }),
            Ask::Scroll {
                at: newer,
                by: more,
            },
        ) => {
            *at = newer;
            *by = (by.0 + more.0, by.1 + more.1);
        }
        // Of where the pointer went and of what to draw, only the last counts.
        (Some(last @ Ask::Hover(..)), what @ Ask::Hover(..))
        | (Some(last @ Ask::Layer(_)), what @ Ask::Layer(_)) => *last = what,
        (_, what) => waiting.push_back(what),
    }
}

/// The tabs `listed` by the browser, in the order they had in `known`, the new ones after them.
fn in_order(known: &[BrowserTab], mut listed: Vec<BrowserTab>) -> Vec<BrowserTab> {
    listed.sort_by_key(|tab| {
        let at = known.iter().position(|known| known.id == tab.id);
        at.unwrap_or(known.len())
    });
    listed
}

impl Browser {
    /// What was said goes with what is asked next; what only follows the pointer takes nothing away.
    fn forget_said(&mut self) {
        let quiet = |ask: &Ask| matches!(ask, Ask::Hover(..) | Ask::Layer(_));
        if !self.waiting.iter().all(quiet) {
            self.said = None;
        }
    }

    pub(super) const fn is_made(&self) -> bool {
        self.fields.is_some()
    }
}

/// What the browser keeps the tabs of the floating terminal as.
fn floating_key() -> String {
    FLOATING.to_owned()
}

/// What a tab is called, from what its page says of itself, which may be anything.
fn tab_title(tab: &BrowserTab) -> String {
    let said = if tab.title.is_empty() {
        &tab.url
    } else {
        &tab.title
    };
    if said.is_empty() || said == "about:blank" {
        return tr("New tab").to_owned();
    }
    said.chars().filter(|c| !c.is_control()).take(40).collect()
}

/// What the page is after something was asked of it.
struct Shown {
    picked: Option<(Picked, Option<Vec<u8>>, select::Picking)>,
    hovered: Option<Picked>,
    frozen: Option<Result<Vec<u8>, String>>,
    /// None where the frames of the tab show it.
    picture: Option<PathBuf>,
    /// The directory of the browser.
    profile: PathBuf,
    size: (u32, u32),
    place: Place,
    failure: Option<Failure>,
    tabs: Vec<BrowserTab>,
    owners: Tabs,
    spot: Spot,
    /// The browser that it was asked of.
    slot: slots::Slot,
    /// The pages of before the restart that were brought back.
    restored: Option<SavedBrowser>,
    /// Those of other profiles that were brought back with them.
    elsewhere: Vec<Elsewhere>,
    /// The places of the tabs that `restored` opened.
    ranks: Option<Vec<usize>>,
    order: Vec<String>,
    current: String,
    zoom: u16,
    own_zoom: Option<u16>,
    viewports: Viewports,
    fixed: bool,
    display: Option<Display>,
    found: Option<(u64, u64)>,
    menu: Option<Under>,
    image: Option<Vec<u8>>,
    tools: Option<(String, String)>,
}

/// The pages of before the restart of a browser that is not looked at, as it has them again.
struct Elsewhere {
    slot: slots::Slot,
    tabs: Vec<BrowserTab>,
    owners: Tabs,
    restored: SavedBrowser,
    /// The tabs that were opened, in the order of `ranks`.
    order: Vec<String>,
    ranks: Vec<usize>,
}

/// Open the pages `kept` of the browser of `at`, without looking at them.
fn reopen_elsewhere(
    at: &At<'_>,
    program: Option<&str>,
    kept: &SavedBrowser,
) -> Result<(Vec<BrowserTab>, Tabs, Vec<String>), String> {
    let mut page = session(at.profile, program)?;
    page.in_workspace(at.workspace.to_owned());
    page.attach()?;
    make_ready(&mut page, at)?;
    at.listening.to(&mut page, at.profile);
    let order = reopen(&mut page, kept, at)?;
    Ok((page.pages()?, Tabs::read(at.profile), order))
}

/// What is done in the background for what was asked.
struct Job {
    config: crate::config::BrowserConfig,
    route: Option<crate::browser::route::Route>,
    check: bool,
    unchecked: bool,
    /// What a host that refuses to forward is given to dial for itself.
    relay: Option<crate::relay::Relay>,
    spot: Spot,
    /// The browser that it is asked of.
    asked_of: slots::Slot,
    asked: Vec<Ask>,
    /// The pages of before the restart of the other browsers.
    kept: BTreeMap<String, slots::Kept>,
    size: (u32, u32),
    listening: Listening,
    zoom: u16,
    viewports: Viewports,
    scheme: Scheme,
    /// Where the picture goes.
    into: PathBuf,
    /// The tab whose frames come.
    live: Option<String>,
}

impl Job {
    /// Do it; with it comes what was cut.
    fn run(self) -> (Result<route::Done, String>, Option<String>) {
        let mut came = Came::default();
        let route = self.route.as_ref();
        let relay = self.relay.as_ref();
        let ready = route::ready(&self.config, route, self.check, self.unchecked, relay);
        let done = ready.and_then(|profile| match profile {
            Ok(profile) => {
                let at = At {
                    size: self.size,
                    profile: &profile,
                    workspace: &self.spot.key,
                    listening: &self.listening,
                    zoom: self.zoom,
                    home: &self.config.home_page,
                    viewports: &RefCell::new(self.viewports),
                    scheme: self.scheme,
                    live: self.live.as_deref(),
                };
                let program = self.config.program.as_deref();
                ask(self.asked, &at, program, &self.into, &mut came)
                    .map(|mut shown| {
                        shown.spot = self.spot.clone();
                        shown.slot = self.asked_of;
                        let elsewhere = Elsewheres {
                            config: &self.config,
                            route,
                            unchecked: self.unchecked,
                            relay,
                            at,
                        };
                        shown.elsewhere = elsewhere.restore(self.kept);
                        route::Done::Shown(Box::new(shown))
                    })
                    .map_err(|error| route::hinted(route, error))
            }
            Err(problem) => {
                let gate = Gate {
                    problem,
                    asked: self.asked,
                };
                Ok(route::Done::Gated(self.spot.clone(), gate))
            }
        });
        (done, came.copied)
    }
}

/// What it takes to open the pages of the browsers that are not looked at.
struct Elsewheres<'a> {
    config: &'a crate::config::BrowserConfig,
    route: Option<&'a crate::browser::route::Route>,
    unchecked: bool,
    relay: Option<&'a crate::relay::Relay>,
    /// Where what was asked is done: the others are done as there, each in its own browser.
    at: At<'a>,
}

impl Elsewheres<'_> {
    fn restore(&self, kept: BTreeMap<String, slots::Kept>) -> Vec<Elsewhere> {
        let host = self.route.map(|route| route.host.clone());
        let restored = kept.into_iter().filter_map(|(name, part)| {
            let mut of = self.config.clone();
            of.profile = Some(name.clone());
            // One that cannot be started now keeps its pages for the next turn to it.
            let Ok(Ok(profile)) = route::ready(&of, self.route, false, self.unchecked, self.relay)
            else {
                return None;
            };
            let at = At {
                profile: &profile,
                ..self.at
            };
            let (tabs, owners, order) =
                reopen_elsewhere(&at, of.program.as_deref(), &part.pages).ok()?;
            Some(Elsewhere {
                slot: slots::Slot {
                    host: host.clone(),
                    profile: name,
                },
                tabs,
                owners,
                restored: part.pages,
                order,
                ranks: part.ranks,
            })
        });
        restored.collect()
    }
}

/// Where what is asked is done.
#[derive(Clone, Copy)]
struct At<'a> {
    size: (u32, u32),
    profile: &'a Path,
    /// The workspace that is shown, whose tabs are spoken to.
    workspace: &'a str,
    listening: &'a Listening,
    /// The zoom of the sites that have none of their own.
    zoom: u16,
    /// What a new tab opens; empty for an empty page.
    home: &'a str,
    /// The appearance of the window, which pages without one of their own are told.
    scheme: Scheme,
    /// The screens of the tabs, as they are and as what is asked leaves them.
    viewports: &'a RefCell<Viewports>,
    /// The tab whose frames come: no picture is taken of it, and what an input sets off is not waited for.
    live: Option<&'a str>,
}

/// What comes back besides the picture.
#[derive(Default)]
struct Came {
    picked: Option<(Picked, Option<Vec<u8>>, select::Picking)>,
    hovered: Option<Picked>,
    frozen: Option<Result<Vec<u8>, String>>,
    /// What was cut is gone from the page: it comes back also when something after it fails.
    copied: Option<String>,
    found: Option<(u64, u64)>,
    /// What a context menu is to be shown about.
    menu: Option<Under>,
    /// A picture to be put on the clipboard.
    image: Option<Vec<u8>>,
    /// The developer tools that were docked, as `(tab, tools)`.
    tools: Option<(String, String)>,
}

/// The appearance of the window.
fn window_scheme(cx: &App) -> Scheme {
    if cx.theme().mode.is_dark() {
        Scheme::Dark
    } else {
        Scheme::Light
    }
}

/// The address of the page; empty for one that is between two documents, which has none for a moment.
fn url(page: &mut Session) -> String {
    page.place()
        .map_or_else(|_| String::new(), |place| place.url)
}

/// How the site of the page at `url` is shown, and the site.
fn display_of(at: &At<'_>, url: &str) -> Option<(String, Display)> {
    display::site(url).map(|site| {
        let display = display::of(at.profile, &site);
        (site, display)
    })
}

/// Keep how the site of the page is shown with `change` done to it.
fn show_site(
    page: &mut Session,
    at: &At<'_>,
    change: impl FnOnce(&mut Display),
) -> Result<(), String> {
    if let Some((site, mut shown)) = display_of(at, &url(page)) {
        let fitted = shown.fit_width;
        change(&mut shown);
        display::keep(at.profile, &site, shown)?;
        if fitted && !shown.fit_width {
            page.fit_width(false, &site)?;
        }
    }
    fit(page, at).map(drop)
}

/// Give the page the size of its room, the zoom and the appearance of its site; the zoom is told.
fn fit(page: &mut Session, at: &At<'_>) -> Result<u16, String> {
    let url = url(page);
    let percent = zoom::of(at.profile, &url, at.zoom);
    let screen = at.viewports.borrow().get(&page.shown()).copied();
    page.resize(at.size.0, at.size.1, percent, screen)?;
    let site = display_of(at, &url);
    let scheme = site.as_ref().and_then(|(_, shown)| shown.color_scheme);
    page.color_scheme(scheme.unwrap_or(at.scheme))?;
    if let Some((site, shown)) = site
        && shown.fit_width
    {
        page.fit_width(true, &site)?;
    }
    Ok(percent)
}

/// What a page is told as it loads is told before a reload that comes ahead of the rest.
fn before_reload(page: &mut Session, at: &At<'_>) -> Result<(), String> {
    let screen = at.viewports.borrow().get(&page.shown()).copied();
    if screen.is_some_and(|screen| screen.mobile) {
        page.identity(true)?;
        page.touch(true)?;
    }
    Ok(())
}

/// Give the tab that was turned to its size, and bring it to the front: one behind draws no picture.
fn make_ready(page: &mut Session, at: &At<'_>) -> Result<(), String> {
    fit(page, at)?;
    page.call("Page.bringToFront", &serde_json::json!({}))
        .map(drop)
}

/// Open the pages of before in a browser that has none but empty ones: one that still runs keeps its own. Gives the
/// tabs in their order.
fn reopen(page: &mut Session, kept: &SavedBrowser, at: &At<'_>) -> Result<Vec<String>, String> {
    let pages = page.pages()?;
    // Those of SSH workspaces and those of this computer are brought back apart.
    let of = Tabs::read(at.profile);
    let there = |tab: &BrowserTab| route::same_kind(kept, of.owner(&tab.id).unwrap_or_default());
    if pages
        .iter()
        .any(|tab| tab.url != "about:blank" && there(tab))
    {
        // The pages are told apart by their addresses: their numbers were not kept.
        let mut viewports = at.viewports.borrow_mut();
        for (url, screen) in kept.pages.iter().zip(&kept.viewports) {
            let screen = screen.as_deref().and_then(viewport::preset);
            let tab = pages
                .iter()
                .find(|tab| tab.url == *url && !viewports.contains_key(&tab.id));
            if let (Some(tab), Some(screen)) = (tab, screen) {
                viewports.insert(tab.id.clone(), screen);
            }
        }
        return Ok(Vec::new());
    }
    let mut tabs = Vec::new();
    for (nth, url) in kept.pages.iter().enumerate() {
        // A layout of before the workspaces had tabs of their own names none: they are of the one shown.
        let workspace = kept
            .workspaces
            .get(nth)
            .map_or(at.workspace, String::as_str);
        page.in_workspace(workspace.to_owned());
        if nth > 0 {
            page.open_page()?;
            make_ready(page, at)?;
            at.listening.to(page, at.profile);
        }
        page.claim(&page.shown())?;
        tabs.push(page.shown());
        let screen = kept.viewports.get(nth).and_then(Option::as_deref);
        if let Some(screen) = screen.and_then(viewport::preset) {
            at.viewports.borrow_mut().insert(page.shown(), screen);
            fit(page, at)?;
        }
        // A page that cannot be reached now keeps its tab, which says so.
        if url != "about:blank" {
            let _ = page.navigate(url);
        }
    }
    // Each workspace shows the tab it did, and the one in front of all comes last.
    for &nth in kept.fronts.iter().chain([&kept.shown]) {
        if let Some(shown) = tabs.get(nth) {
            let workspace = kept
                .workspaces
                .get(nth)
                .map_or(at.workspace, String::as_str);
            page.in_workspace(workspace.to_owned());
            page.show(shown)?;
        }
    }
    page.in_workspace(at.workspace.to_owned());
    page.attach()?;
    make_ready(page, at)?;
    Ok(tabs)
}

/// Open `url`. A page that does not load says so in its place; a load that is given up, as when a page is not left
/// after all, is no error, as in Orca.
fn open(page: &mut Session, url: &str) -> Result<(), String> {
    match page.navigate(url) {
        Err(problem) if problem.ends_with("net::ERR_ABORTED") => Ok(()),
        Err(problem) if problem.contains(": net::ERR_") => page.wait_for_failure(),
        done => done,
    }
}

/// Do one thing that is asked. Whether what it set off is still to be waited for.
fn carry_out(page: &mut Session, ask: Ask, at: &At<'_>, came: &mut Came) -> Result<bool, String> {
    let moved = matches!(ask, Ask::Scroll { .. } | Ask::Key(_) | Ask::Insert(_));
    match ask {
        // Done before the others, when it is asked; turning to another workspace is what every ask begins with.
        Ask::Restore(_) | Ask::Turn => {}
        // A load that is given up, as when a page is not left after all, is no error, as in Orca.
        Ask::Open(url) => open(page, &url)?,
        Ask::Link(url) => {
            if page.place()?.url != "about:blank" {
                page.open_page()?;
                make_ready(page, at)?;
                at.listening.to(page, at.profile);
            }
            open(page, &url)?;
        }
        Ask::Reload => page.reload()?,
        Ask::Proceed => {
            if !page.proceed()? {
                return Err(tr("This certificate request is no longer available. Retry the page to request a new one.").to_owned());
            }
            page.settle()?;
        }
        Ask::HardReload => page.hard_reload()?,
        Ask::Viewport(screen) => {
            let shown = page.shown();
            if let Some(screen) = screen {
                at.viewports.borrow_mut().insert(shown, screen);
            } else {
                at.viewports.borrow_mut().remove(&shown);
                page.touch(false)?;
                page.identity(false)?;
            }
            fit(page, at)?;
        }
        Ask::Appearance(scheme) => show_site(page, at, |shown| shown.color_scheme = scheme)?,
        Ask::FitWidth(fit) => show_site(page, at, |shown| shown.fit_width = fit)?,
        Ask::Back => page.go(-1)?,
        Ask::Forward => page.go(1)?,
        Ask::NewTab => {
            page.open_page()?;
            make_ready(page, at)?;
            at.listening.to(page, at.profile);
            if !at.home.is_empty() {
                // A home page that cannot be reached leaves a tab that says so.
                let _ = page.navigate(&address(at.home));
            }
        }
        Ask::ShowTab(id) => {
            page.show(&id)?;
            make_ready(page, at)?;
            at.listening.to(page, at.profile);
        }
        Ask::CloseTab { id, next } => {
            page.close_page(&id, next.as_deref())?;
            make_ready(page, at)?;
            at.listening.to(page, at.profile);
        }
        Ask::Press(x, y, count) => page.press(x, y, count)?,
        Ask::Drag(from, to) => page.drag(from, to)?,
        Ask::Copy { cut } => match page.copy(cut)? {
            Some(text) => came.copied = Some(text).filter(|text| !text.is_empty()),
            // In a frame that cannot be reached, the key is the page's.
            None => page.key(&Key {
                name: if cut { "x" } else { "c" }.to_owned(),
                code: if cut { 88 } else { 67 },
                text: None,
                modifiers: 2,
            })?,
        },
        Ask::Scroll { at, by } => {
            page.scroll(at.0, at.1, by.0, by.1)?;
        }
        Ask::Key(key) => {
            page.key(&key)?;
        }
        Ask::Insert(text) => {
            page.insert(&text)?;
        }
        Ask::Enter(text) => page.enter(&text)?,
        Ask::Pick(x, y, steps, how) => {
            // What is drawn over the page is not in the picture of the element.
            page.draw_layer(&[])?;
            let element = page.element_at(x, y, &steps)?;
            let picture = page.element_picture(&element);
            came.picked = Some((element, picture, how));
        }
        // A page that has no element there, or takes no drawing, is left as it is.
        Ask::Hover(x, y, steps) => came.hovered = page.element_at(x, y, &steps).ok(),
        Ask::Layer(boxes) => drop(page.draw_layer(&boxes)),
        Ask::Freeze => came.frozen = Some(page.picture()),
        Ask::Context(what) => context::carry_out(page, what, at, came)?,
        Ask::Find(sought, by) => came.found = Some(page.find(&sought, by)?),
        Ask::Zoom(step) => {
            // A step of the zoom is a size that is chosen: the page is no longer fitted, as in Orca.
            show_site(page, at, |shown| shown.fit_width = false)?;
            let url = page.place()?.url;
            let percent = zoom::step(zoom::of(at.profile, &url, at.zoom), step, at.zoom);
            if zoom::keep(at.profile, &url, percent, at.zoom)? {
                fit(page, at)?;
            }
        }
    }
    Ok(moved)
}

/// The page may have opened a tab, which is then the one to look at, or closed its own. Gives the tabs as they are.
fn turned_by_the_page(
    page: &mut Session,
    before: &[BrowserTab],
    at: &At<'_>,
) -> Result<Vec<BrowserTab>, String> {
    let tabs = page.pages()?;
    let shown = page.shown();
    let opened = tabs.iter().find(|tab| {
        tab.opener.as_deref() == Some(&shown) && before.iter().all(|old| old.id != tab.id)
    });
    let closed = tabs.iter().all(|tab| tab.id != shown);
    let to = opened.map(|tab| tab.id.clone()).or_else(|| {
        let from = before.iter().find(|tab| tab.id == shown)?.opener.clone()?;
        (closed && tabs.iter().any(|tab| tab.id == from)).then_some(from)
    });
    if let Some(to) = &to {
        page.show(to)?;
    } else if closed {
        page.attach()?;
    }
    if to.is_none() && !closed {
        return Ok(tabs);
    }
    make_ready(page, at)?;
    at.listening.to(page, at.profile);
    page.wait_for_the_page()?;
    page.pages()
}

/// Keep the sizes that the pages were given, for the connections that give them again.
fn keep_view(at: &At<'_>, viewports: &BTreeMap<String, &'static Preset>) -> Result<(), String> {
    let kept = View {
        size: at.size,
        scheme: at.scheme,
        zoom: at.zoom,
        viewports: viewports
            .iter()
            .map(|(tab, screen)| (tab.clone(), screen.id.to_owned()))
            .collect(),
    };
    view::keep(at.profile, &kept)
}

/// Do what is asked, in order, and give a picture of the page after it.
fn ask(
    asked: Vec<Ask>,
    at: &At<'_>,
    program: Option<&str>,
    into: &Path,
    came: &mut Came,
) -> Result<Shown, String> {
    let starts = |ask: &Ask| {
        matches!(
            ask,
            Ask::Restore(_) | Ask::Turn | Ask::Open(_) | Ask::Link(_) | Ask::NewTab
        )
    };
    let mut page: Session = if asked.iter().any(starts) {
        session(at.profile, program)?
    } else {
        Session::connect(at.profile)?
    };
    page.in_workspace(at.workspace.to_owned());
    page.attach()?;
    page.wait_behind(at.listening.open.clone());
    // A page held by a dialog that nothing listened to answers nothing else.
    let reloading = asked.first() == Some(&Ask::Reload);
    if reloading {
        before_reload(&mut page, at)?;
        page.call("Page.reload", &serde_json::json!({}))?;
    }
    make_ready(&mut page, at)?;
    at.listening.to(&mut page, at.profile);
    let restored = match asked.first() {
        Some(Ask::Restore(kept)) => Some(kept.clone()),
        _ => None,
    };
    let order = match asked.first() {
        Some(Ask::Restore(kept)) => reopen(&mut page, kept, at)?,
        _ => Vec::new(),
    };
    let before = page.pages()?;
    let mut moved = false;
    if reloading {
        page.settle()?;
    }
    for ask in asked.into_iter().skip(usize::from(reloading)) {
        moved |= carry_out(&mut page, ask, at, came)?;
    }
    // A wheel scrolls smoothly and a key may open a page: the picture is taken where that ends. The frames of a tab
    // show both as they happen.
    if moved && at.live != Some(page.shown().as_str()) {
        page.settle()?;
    }
    let mut tabs = turned_by_the_page(&mut page, &before, at)?;
    // The browser lists its tabs in no order that means anything.
    tabs.sort_by_key(|tab| {
        let at = order.iter().position(|id| *id == tab.id);
        at.unwrap_or(order.len())
    });
    // What was done may have led to a site with a zoom of its own.
    let zoom = fit(&mut page, at)?;
    let last = url(&mut page);
    let display = display_of(at, &last).map(|(_, shown)| shown);
    let own_zoom = zoom::own(at.profile, &last);
    let mut viewports = at.viewports.borrow().clone();
    viewports.retain(|id, _| tabs.iter().any(|tab| tab.id == *id));
    let screen = viewports.get(&page.shown()).copied();
    keep_view(at, &viewports)?;
    let picture = if at.live == Some(page.shown().as_str()) {
        None
    } else {
        std::fs::create_dir_all(into).map_err(|error| error.to_string())?;
        let file = into.join("page.png");
        std::fs::write(&file, page.picture()?).map_err(|error| error.to_string())?;
        Some(file)
    };
    Ok(Shown {
        picked: came.picked.take(),
        hovered: came.hovered.take(),
        frozen: came.frozen.take(),
        found: came.found,
        menu: came.menu.take(),
        image: came.image.take(),
        tools: came.tools.take(),
        zoom,
        own_zoom,
        picture,
        profile: at.profile.to_owned(),
        size: screen.map_or(at.size, |screen| (screen.width, screen.height)),
        fixed: screen.is_some(),
        viewports,
        display,
        place: page.place()?,
        failure: page.failure()?,
        owners: {
            let mut owners = Tabs::read(at.profile);
            owners.follow(&tabs);
            owners
        },
        spot: Spot::default(),
        slot: slots::Slot::default(),
        restored,
        elsewhere: Vec::new(),
        ranks: None,
        order,
        current: page.shown(),
        tabs,
    })
}

impl Workbench {
    /// Open a web link of a terminal in the browser that the settings and Shift say.
    pub(super) fn open_terminal_link(
        &mut self,
        url: String,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let config = Config::load().unwrap_or_default().browser;
        let inverts = config.open_links_modifier_inverts;
        // Asked once, and only when no key already chose.
        if !config.open_links_prompted && !shift && opens_in_app(&url, false, true, inverts) {
            self.ask_browser(&url, config.open_links_in_app, window, cx);
            return;
        }
        let in_app = opens_in_app(&url, shift, config.open_links_in_app, inverts);
        self.open_link_in(url, in_app, window, cx);
    }

    /// Ask which browser the links of terminals open in, and open `url` there.
    fn ask_browser(
        &mut self,
        url: &str,
        in_app: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (title, orcxide) = if in_app {
            ("Keep terminal links in Orcxide?", "Keep Orcxide")
        } else {
            ("Open terminal links in Orcxide?", "Open in Orcxide")
        };
        let lines = vec![Line::Text(trf(
            "{}-click opens your system browser once. Change this in Settings.",
            &["\u{21e7}+Ctrl"],
        ))];
        let choice = |id, label, in_app: bool| {
            let url = url.to_owned();
            Choice::new(id, label, false, move |this, window, cx| {
                let value = toml_edit::Value::from(in_app);
                this.put_setting("browser.open_links_in_app", Some(value), window, cx);
                let asked = toml_edit::Value::from(true);
                this.put_setting("browser.open_links_prompted", Some(asked), window, cx);
                if this.overlay != Some(Overlay::Settings) {
                    this.focus_active(window, cx);
                }
                this.open_link_in(url.clone(), in_app, window, cx);
            })
        };
        let choices = vec![
            choice("system-browser", "Use system browser", false),
            choice("orcxide-browser", orcxide, true),
        ];
        let ticket = self.next_id();
        let asked = Confirmation::new(tr(title).to_owned(), lines, choices, ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// Open a web link in the browser of the window or in that of the system.
    pub(super) fn open_link_in(
        &mut self,
        url: String,
        in_app: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if in_app && self.browser_shown_elsewhere(Some(url.clone()), cx) {
            return;
        }
        let url = self.labelled_link(url);
        if !in_app {
            return cx.open_url(&url);
        }
        if !self.view_shown(Item::Browser) {
            let config = Config::load().unwrap_or_default().browser;
            let beside = config.open_links_in_app_placement == LinkPlacement::Split
                && self.browser_beside(window, cx);
            if beside || config.open_links_in_background {
                if self.browser.fields.is_none() {
                    self.make_browser(window, cx);
                }
            } else {
                self.toggle_browser(window, cx);
            }
        }
        self.browse(Ask::Link(url), window, cx);
    }

    /// Put a browser that has no tab yet into a group beside the one that is used, which keeps what it shows.
    /// Whether it was put there.
    pub(super) fn browser_beside(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.sync_groups();
        if self.covers() {
            return false;
        }
        let groups = &mut self.workspace_mut().groups;
        let from = groups.focused_id();
        if groups.of(Item::Browser).is_some() {
            return false;
        }
        let shown = groups.focused().and_then(|group| group.shown);
        groups.add(Item::Browser);
        if !groups.split(Item::Browser, from, Side::Right) {
            groups.retain(|item| item != Item::Browser);
            return false;
        }
        // The link was not followed to leave what it was in.
        if let Some(shown) = shown {
            groups.show(shown);
        }
        self.note_browser_used();
        self.bring_focused_forward();
        self.focus_active(window, cx);
        true
    }

    /// What `orcxide browser tab create --focus` and `--split` ask: the browser of the workspace is shown, or stands
    /// in a pane beside the terminal of the session `beside`. A workspace that is not looked at gets it for when it is.
    pub(super) fn browser_asked(
        &mut self,
        workspace: Option<PathBuf>,
        beside: Option<u64>,
        split: Option<Side>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The window that has the browser tab of the workspace, or else the workspace, shows it.
        let holds_browser = |of: &Self| {
            let found = of.workspaces.iter().find(|w| w.path == workspace);
            found.is_some_and(|w| w.groups.of(Item::Browser).is_some())
        };
        let there = if holds_browser(self) {
            None
        } else {
            let mut others = self.other_windows(cx).into_iter();
            others
                .find(|other| holds_browser(other.workbench.read(cx)))
                .or_else(|| {
                    let path = workspace.as_deref();
                    path.and_then(|path| self.elsewhere(path, cx))
                })
        };
        if let Some(other) = there {
            let _ = other.window.update(cx, |_, window, cx| {
                other.workbench.update(cx, |this, cx| {
                    this.browser_asked(workspace, beside, split, window, cx);
                });
            });
            return;
        }
        let Some(at) = self.workspaces.iter().position(|w| w.path == workspace) else {
            return;
        };
        let here = at == self.active;
        if here {
            self.sync_groups();
        }
        let terminal = beside
            .and_then(|session| self.pane_of_session(session))
            .filter(|(of, ..)| *of == at)
            .map(|(_, index, _)| Item::Terminal(self.workspaces[at].tabs[index].id));
        let groups = &mut self.workspaces[at].groups;
        let target = terminal
            .and_then(|terminal| groups.of(terminal))
            .unwrap_or_else(|| groups.focused_id());
        let shown = groups.focused().and_then(|group| group.shown);
        groups.add(Item::Browser);
        match split {
            Some(side) => {
                groups.split(Item::Browser, target, side);
                // The keys stay where they were.
                if let Some(shown) = shown.filter(|&shown| shown != Item::Browser) {
                    let browser = groups.of(Item::Browser);
                    if let Some(browser) = browser {
                        groups.focus(browser);
                    }
                    groups.show(Item::Browser);
                    groups.show(shown);
                }
            }
            None => groups.show(Item::Browser),
        }
        if here {
            if self.browser.fields.is_none() {
                self.make_browser(window, cx);
            }
            self.pins_first();
            self.order_tabs();
            self.bring_focused_forward();
            self.note_browser_used();
            self.browse(Ask::Turn, window, cx);
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    /// What "Show" after an agent's browser commands does: the browser of the workspace, on the page they named.
    pub(super) fn show_browser_page(
        &mut self,
        page: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace().path.clone();
        self.browser_asked(workspace, None, None, window, cx);
        // A browser that another window holds was brought up there, on the tab it shows.
        if let Some(page) = page
            && self.workspace().groups.of(Item::Browser).is_some()
        {
            self.browse(Ask::ShowTab(page), window, cx);
        }
    }

    pub(super) fn toggle_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay != Some(Overlay::Browser) && self.browser_shown_elsewhere(None, cx) {
            return;
        }
        self.toggle_overlay(Overlay::Browser);
        self.cleanup = None;
        if self.overlay == Some(Overlay::Browser) {
            self.note_browser_used();
        }
        let opened = self.overlay == Some(Overlay::Browser) && self.browser.fields.is_none();
        if opened {
            self.make_browser(window, cx);
        }
        self.focus_active(window, cx);
        // The page of a tab that was unloaded meanwhile is loaded again.
        if !opened && self.overlay == Some(Overlay::Browser) && self.shown_is_unloaded() {
            self.browse(Ask::Turn, window, cx);
        }
        if opened && let Some(fields) = &self.browser.fields {
            fields
                .address
                .update(cx, |input, cx| input.focus(window, cx));
        }
    }

    /// Make what the view of the browser is made of, and open the pages of before the restart.
    pub(super) fn make_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut field =
            |placeholder: &'static str,
             then: fn(&mut Self, String, &mut Window, &mut Context<Self>)| {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
                let events =
                    cx.subscribe_in(&input, window, move |this, input, event, window, cx| {
                        if matches!(event, InputEvent::PressEnter { .. }) {
                            let text = input.read(cx).value().to_string();
                            then(this, text, window, cx);
                        }
                    });
                (input, events)
            };
        let (address, opened) = field(tr("Address"), |this, url, window, cx| {
            this.drop_suggestions(cx);
            let config = Config::load().unwrap_or_default().browser;
            let url = typed_address(&url, config.search_engine, &config.kagi_session_link);
            this.browse(Ask::Open(url), window, cx);
        });
        let (typed, entered) = field(
            tr("Type into the page, then Enter"),
            |this, text, window, cx| {
                this.browse(Ask::Enter(text), window, cx);
            },
        );
        let (answer, answered) = field(tr("Answer"), |this, _, window, cx| {
            this.answer_dialog(true, window, cx);
        });
        let (username, named) = field("", |this, _, window, cx| {
            this.answer_dialog(true, window, cx);
        });
        let (password, keyed) = field("", |this, _, window, cx| {
            this.answer_dialog(true, window, cx);
        });
        password.update(cx, |input, cx| input.set_masked(true, window, cx));
        // Only what is typed is said to have changed, not what is written into the field.
        let typing = cx.subscribe_in(&address, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.type_address(window, cx);
            }
        });
        let (find, sought) = find::field(window, cx);
        let (sought_visit, listed) = history::field(window, cx);
        self.browser.visits.history = history::kept();
        self.listen_for_dialogs(window, cx);
        self.listen_for_frames(window, cx);
        self.listen_for_tools(window, cx);
        self.listen_for_downloads(window, cx);
        self.listen_for_passwords(window, cx);
        self.browser.fields = Some(Fields {
            address,
            typed,
            answer,
            username,
            password,
            find,
            sought_visit,
            dialog: cx.focus_handle(),
            page: cx.focus_handle(),
            _events: [
                opened, typing, entered, answered, named, keyed, sought, listed,
            ],
        });
        let spot = self.browser_spot();
        self.browser.park(self.slot_of(&spot));
        self.browser.spot = spot;
        if !self.kept_by_profile().is_empty() {
            self.browse(Ask::Turn, window, cx);
        }
    }

    /// Show the dialogs of the pages as they open and close, and the chooser of files when one asks for it.
    fn listen_for_dialogs(&self, window: &Window, cx: &Context<Self>) {
        let events = self.browser.listening.events.1.clone();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let shown = this.update_in(cx, |this, window, cx| {
                    match event {
                        Event::Dialog(tab, Some(dialog)) => {
                            this.show_dialog(tab, dialog, window, cx);
                        }
                        Event::Dialog(tab, None) => _ = this.browser.dialogs.remove(&tab),
                        Event::Chooser(tab, chooser) => this.choose_files(tab, chooser, window, cx),
                        // As for the other answers about a page, only the one in front is asked about.
                        Event::External(tab, url) if tab == this.browser.shown => {
                            this.ask_external_app(url, window, cx);
                        }
                        Event::External(..) => {}
                        Event::Permission(tab, asked) => this.ask_permission(tab, asked),
                    }
                    cx.notify();
                });
                if shown.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Ask the person for the files of the field of the page of `tab`, when that page is the one looked at: one that
    /// is not seen gets none.
    fn choose_files(&mut self, tab: String, chooser: Chooser, window: &Window, cx: &Context<Self>) {
        if self.browser.choosing.is_some()
            || tab != self.browser.shown
            || !self.view_shown(Item::Browser)
        {
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: !chooser.folder,
            directories: chooser.folder,
            multiple: chooser.multiple,
            prompt: None,
        });
        self.browser.choosing = Some(cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update(cx, |this, cx| {
                this.browser.choosing = None;
                cx.notify();
                match picked {
                    Ok(Ok(Some(paths))) => {
                        let files = paths.iter().map(|path| path.display().to_string());
                        this.browser
                            .listening
                            .choose(&tab, chooser, files.collect());
                    }
                    // Nothing was chosen.
                    Ok(Ok(None)) | Err(_) => {}
                    Ok(Err(error)) => this.browser.said = Some(error.to_string().into()),
                }
            });
        }));
    }

    fn show_dialog(&mut self, tab: String, dialog: Dialog, window: &mut Window, cx: &mut App) {
        if let Some(fields) = &self.browser.fields {
            if matches!(dialog.kind, Kind::SignIn { .. }) {
                for field in [&fields.password, &fields.username] {
                    field.update(cx, |input, cx| {
                        input.set_value("", window, cx);
                        input.focus(window, cx);
                    });
                }
            } else if dialog.kind == Kind::Prompt {
                let said = dialog.default.clone();
                fields.answer.update(cx, |input, cx| {
                    input.set_value(said, window, cx);
                    input.focus(window, cx);
                });
            } else {
                fields.dialog.focus(window, cx);
            }
        }
        self.browser.dialogs.insert(tab, dialog);
    }

    /// The dialog to answer: that of the tab that is shown, else any.
    fn open_dialog(&self) -> Option<(&String, &Dialog)> {
        let shown = self.browser.dialogs.get_key_value(&self.browser.shown);
        shown.or_else(|| self.browser.dialogs.first_key_value())
    }

    fn answer_dialog(&mut self, accept: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((tab, dialog)) = self.open_dialog() else {
            return;
        };
        let sign_in = matches!(dialog.kind, Kind::SignIn { .. });
        let tab = tab.clone();
        let text = self
            .browser
            .fields
            .as_ref()
            .map_or_else(String::new, |fields| {
                fields.answer.read(cx).value().to_string()
            });
        if sign_in {
            let read = |field: &Entity<InputState>| field.read(cx).value().to_string();
            let fields = self.browser.fields.as_ref().filter(|_| accept);
            let credentials = fields.map(|fields| (read(&fields.username), read(&fields.password)));
            // What was typed is not kept in the window.
            if let Some(fields) = &self.browser.fields {
                fields
                    .password
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            self.browser.listening.sign_in(&tab, credentials);
        } else {
            self.browser.listening.answer(&tab, accept, text);
        }
        self.browser.dialogs.remove(&tab);
        if let Some(fields) = &self.browser.fields {
            fields.page.focus(window, cx);
        }
        cx.notify();
    }

    /// The dialog of a page, over the picture of it.
    fn dialog_view(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let fields = self.browser.fields.as_ref()?;
        let (_, dialog) = self.open_dialog()?;
        let button = |id: &'static str, label: &'static str, accept: bool| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .px_3()
                .cursor_pointer()
                .border_1()
                .border_color(cx.theme().border)
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.answer_dialog(accept, window, cx);
                }))
        };
        if let Kind::SignIn { again } = dialog.kind {
            return Some(Self::sign_in_view(fields, &dialog.url, again, cx));
        }
        let message = if dialog.kind == Kind::Leave {
            tr("Leave this page? Changes you made may not be saved.").to_owned()
        } else {
            dialog.message.clone()
        };
        let shown = div()
            .id("browser-dialog")
            .track_focus(&fields.dialog)
            .occlude()
            .absolute()
            .top_2()
            .left_2()
            .right_2()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().ring)
            // Enter accepts and Escape refuses, as in Chrome.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let accept = match event.keystroke.key.as_str() {
                    "enter" if !event.is_held => true,
                    "escape" => false,
                    _ => return,
                };
                cx.stop_propagation();
                this.answer_dialog(accept, window, cx);
            }))
            .child(heading(&dialog.url))
            .child(
                div()
                    .id("browser-dialog-message")
                    // Page text has no length limit: the buttons stay on the screen.
                    .max_h(px(240.))
                    .overflow_y_scroll()
                    .child(message),
            )
            .when(dialog.kind == Kind::Prompt, |shown| {
                shown.child(Input::new(&fields.answer))
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .when(dialog.kind != Kind::Alert, |buttons| {
                        buttons.child(button("browser-dialog-cancel", tr("Cancel"), false))
                    })
                    .child(button("browser-dialog-ok", tr("OK"), true)),
            );
        Some(shown)
    }

    /// Have the view show the tab of the workspace that is shown, when it showed that of another.
    pub(super) fn turn_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let spot = self.browser_spot();
        if self.browser.spot == spot {
            return;
        }
        self.browser.park(self.slot_of(&spot));
        self.browser.spot = spot;
        self.browser.gate = None;
        self.browser.failed = None;
        // What was asked and what is seen is of the other workspace.
        self.browser.waiting.clear();
        // Nothing has been asked of the browser: showing the view does not start it.
        if self.browser.has_no_tabs() && !self.browser.busy && self.kept_by_profile().is_empty() {
            return;
        }
        self.browser.picture = None;
        self.browser.place = Place::default();
        self.browser.grabbed = None;
        self.browser.annotations.card = None;
        self.browser.find = Find::default();
        if let Some(fields) = &self.browser.fields {
            fields
                .address
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.browse(Ask::Turn, window, cx);
    }

    /// Ask something of the page, after what was asked before.
    fn browse(&mut self, what: Ask, window: &Window, cx: &mut Context<Self>) {
        // What is asked is asked of the workspace that is in front now, and of the browser that has what it is about.
        let spot = self.browser_spot();
        let moved = self.browser.spot != spot;
        if moved {
            self.browser.spot = spot.clone();
            self.browser.waiting.clear();
            self.browser.picture = None;
            self.browser.place = Place::default();
        }
        let what = self.turn_to_the_browser_of(what, &spot, moved);
        if matches!(what, Ask::ShowTab(_) | Ask::NewTab) {
            self.keep_front(&spot.key, &self.browser.at.profile);
        }
        self.browser.gate = None;
        // A page that is loaded again has nothing of what was drawn over it.
        if matches!(what, Ask::Reload | Ask::HardReload) {
            self.leave_selection();
            self.browser.selecting.drawn.clear();
        }
        // What the person asks of the page takes it back from an agent.
        if !matches!(what, Ask::Turn | Ask::Restore(_) | Ask::Reload) {
            self.browser.imports.touched = std::time::SystemTime::now();
        }
        // The marks of a search are taken away before another tab is turned to.
        if matches!(what, Ask::ShowTab(_) | Ask::NewTab | Ask::CloseTab { .. })
            && std::mem::take(&mut self.browser.find).open
        {
            queue(&mut self.browser.waiting, Ask::Find(String::new(), 0));
        }
        self.close_page_menu(cx);
        queue(&mut self.browser.waiting, what);
        self.do_waiting(window, cx);
    }

    /// Turn to the browser that has what `what` is about, asked in the workspace of `spot`, which was just turned to
    /// when `moved`. Gives what is to be asked of it.
    fn turn_to_the_browser_of(&mut self, what: Ask, spot: &Spot, moved: bool) -> Ask {
        let mut what = what;
        let named = match &what {
            Ask::ShowTab(id) => self.browser.slot_holding(id),
            Ask::NewTab => Some(slots::Slot {
                host: spot.through().map(str::to_owned),
                profile: self.profile_of(&spot.key),
            }),
            _ => None,
        };
        let wanted = named.unwrap_or_else(|| {
            let kept = &self.browser.at;
            let turned = moved || matches!(what, Ask::Turn | Ask::Restore(_));
            if turned || kept.profile.is_empty() {
                self.slot_of(spot)
            } else {
                kept.clone()
            }
        });
        if wanted == self.browser.at {
            return what;
        }
        // A browser that has no tab of this workspace starts with an empty one, which is the new tab.
        let row = self.browser.row_of(wanted.host.as_deref(), &spot.key);
        let none = !row
            .iter()
            .any(|tab| self.browser.slot_holding(&tab.id).as_ref() == Some(&wanted));
        if what == Ask::NewTab && none {
            let home = self.browser_config().unwrap_or_default().home_page;
            what = Ask::Link(if home.is_empty() {
                "about:blank".to_owned()
            } else {
                address(&home)
            });
        }
        self.enter(wanted);
        what
    }

    /// The size the page is given: that of the room it has, one pixel of the picture for one of the window.
    fn page_size(&self) -> (u32, u32) {
        let room = self.browser.area.get().size;
        let whole = |length: Pixels, usual: u32| {
            let length = f32::from(length).floor().clamp(0., 4096.);
            // Not negative and in range, after the clamp.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let length = length as u32;
            if length < 100 { usual } else { length }
        };
        (whole(room.width, PAGE.0), whole(room.height, PAGE.1))
    }

    /// Whether the host of the route is still to be checked, and whether it is used without a check.
    fn host_checks(
        &self,
        route: Option<&crate::browser::route::Route>,
        config: &crate::config::BrowserConfig,
    ) -> (bool, bool) {
        let check = route.is_some_and(|route| !self.browser.verified.contains(&route.host));
        let unchecked =
            route.is_some_and(|route| config.ssh_workspaces_unchecked.contains(&route.host));
        (check, unchecked)
    }

    fn do_waiting(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.browser.busy || self.browser.waiting.is_empty() {
            return;
        }
        let config = match self.browser_config() {
            Ok(config) => config,
            Err(error) => {
                self.browser.waiting.clear();
                self.browser.said = Some(error.into());
                return cx.notify();
            }
        };
        let Some(runtime) = orcxide_protocol::runtime_directory() else {
            return;
        };
        let into = pages::next_directory(&runtime.path().join("browser-pictures"));
        let spot = self.browser.spot.clone();
        let asked_of = self.browser.at.clone();
        let mut config = config;
        if !asked_of.profile.is_empty() {
            config.profile = Some(asked_of.profile.clone());
        }
        let route = match self.route_of(&spot, &config) {
            Ok(route) => route,
            Err(problem) => {
                let asked = self.browser.waiting.drain(..).collect();
                self.browser.gate = Some(Gate { problem, asked });
                return cx.notify();
            }
        };
        // The pages of before the restart are brought back first, those of each profile in its own browser.
        let mut kept = self.kept_by_profile();
        let here = kept.remove(&asked_of.profile);
        let ranks = here.as_ref().map(|here| here.ranks.clone());
        if let Some(here) = here {
            self.browser.waiting.push_front(Ask::Restore(here.pages));
        }
        self.browser.busy = true;
        self.browser.forget_said();
        cx.notify();
        let size = self.page_size();
        let asked: Vec<Ask> = self.browser.waiting.drain(..).collect();
        let listening = self.browser.listening.clone();
        let usual = zoom::preset(config.default_zoom);
        let viewports = self.browser.viewports.clone();
        let scheme = window_scheme(cx);
        let (check, unchecked) = self.host_checks(route.as_ref(), &config);
        let host = route.as_ref().map(|route| route.host.clone());
        let failed = asked_of.clone();
        let job = Job {
            config,
            route,
            check,
            unchecked,
            relay: self.hosts.relay.clone(),
            spot,
            asked_of,
            asked,
            kept,
            size,
            listening,
            zoom: usual,
            viewports,
            scheme,
            into,
            live: self.browser.live.streamed(),
        };
        let doing = cx.background_spawn(async move { job.run() });
        cx.spawn_in(window, async move |this, cx| {
            let (done, copied) = doing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.browser.busy = false;
                // What was cut is gone from the page, whatever failed after it.
                if let Some(text) = copied {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                match done {
                    Ok(route::Done::Shown(mut shown)) => {
                        shown.ranks = ranks;
                        this.take_shown(*shown, window, cx);
                    }
                    Ok(route::Done::Gated(spot, gate)) => {
                        this.give_up_switch(&failed, window, cx);
                        this.take_gate(&spot, gate);
                    }
                    Err(problem) => {
                        if let Some(host) = &host {
                            this.check_again(host, window, cx);
                        }
                        // What was asked after it was asked of a page that is not as was seen.
                        this.browser.waiting.clear();
                        this.give_up_switch(&failed, window, cx);
                        this.browser.said = Some(problem.into());
                    }
                }
                this.do_waiting(window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Show what the page is after what was asked of it.
    fn take_shown(&mut self, shown: Shown, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(restored) = &shown.restored {
            self.forget_kept(restored, &shown.slot.profile);
        }
        for (id, rank) in shown.order.iter().zip(shown.ranks.iter().flatten()) {
            self.browser.place_at(id, *rank);
        }
        let front = self.browser.at.clone();
        for other in shown.elsewhere {
            self.forget_kept(&other.restored, &other.slot.profile);
            for (id, rank) in other.order.iter().zip(&other.ranks) {
                self.browser.place_at(id, *rank);
            }
            self.browser.park(other.slot);
            self.browser.tabs = other.tabs;
            self.browser.owners = other.owners;
        }
        if let Some(host) = &shown.spot.host
            && shown.spot.routed
        {
            self.browser.verified.insert(host.clone());
        }
        let slot = shown.slot;
        self.browser.park(slot.clone());
        self.browser.tabs = in_order(&self.browser.tabs, shown.tabs);
        self.browser.owners = shown.owners;
        let ids: Vec<String> = self.browser.tabs.iter().map(|tab| tab.id.clone()).collect();
        self.browser.rank(ids.iter().map(String::as_str));
        // The workspace or the profile was left while its page was looked at: the next ask shows that of the other.
        if shown.spot != self.browser.spot || slot != front {
            // The tabs that are shown are those of the browser of the workspace in front.
            self.browser.park(front);
            return;
        }
        match (shown.picture, &mut self.browser.picture) {
            (Some(picture), kept) => {
                *kept = Some((picture, shown.size));
                self.browser.live.forget_frame(cx);
            }
            (None, Some((_, size))) => *size = shown.size,
            (None, None) => {}
        }
        self.browser.live.profile = shown.profile;
        self.browser.live.lost = None;
        self.browser.look_at(&shown.current, &shown.viewports);
        self.browser.zoom = shown.zoom;
        self.browser.own_zoom = shown.own_zoom;
        self.browser.fixed = shown.fixed;
        self.browser.viewports = self.browser.with_parked(shown.viewports);
        self.browser.display = shown.display;
        if self.browser.find.open && shown.found.is_some() {
            self.browser.find.found = shown.found;
        }
        let other = self.browser.shown != shown.current;
        let left = std::mem::replace(&mut self.browser.shown, shown.current);
        if other {
            self.notices.saw(left);
        }
        let title = self
            .browser
            .tabs
            .iter()
            .find(|tab| tab.id == self.browser.shown);
        let title = title.map_or_else(String::new, |tab| tab.title.clone());
        self.keep_front(&self.browser.spot.key, &self.browser.at.profile);
        self.show_loaded(shown.place, shown.failure, &title, other, window, cx);
        self.probe_servers(cx);
        if let Some(under) = shown.menu {
            self.show_page_menu(under, cx);
        }
        if let Some((tab, tools)) = shown.tools {
            self.browser.tools.open.insert(tab, tools);
        }
        if let Some(image) = shown.image {
            self.copy_page_image(image, cx);
        }
        self.replace_switched(window, cx);
        if self.picks()
            && let Some(element) = shown.hovered
        {
            self.browser.selecting.hovered = Some(element);
        }
        if let Some((element, picture, how)) = shown.picked {
            // The pick took the drawing away.
            self.browser.selecting.drawn.clear();
            if how == select::Picking::Together {
                let said = self.browser.selecting.toggle(element);
                self.browser.said = Some(said.into());
            } else if self.browser.annotations.on {
                self.open_card(element, None, window, cx);
            } else {
                self.browser.grabbed = Some(Grabbed::new(element, picture));
            }
        }
        self.redraw_layer(window, cx);
        match shown.frozen {
            Some(Ok(picture)) => self.draw_on(picture, cx),
            Some(Err(_)) => {
                self.browser.said = Some(tr("Could not capture the page to draw on.").into());
            }
            None => {}
        }
    }

    /// The address field follows the page: it is written when the page has moved or another tab is shown, not while
    /// nothing happens to what is being typed there.
    fn show_place(
        &mut self,
        place: Place,
        other: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let moved = other || place.url != self.browser.place.url;
        // Another document has none of what was drawn or chosen.
        if moved {
            self.leave_selection();
            self.browser.selecting.drawn.clear();
        }
        // A search ends where its page is left.
        if moved && !self.browser.place.url.is_empty() {
            self.close_find(window, cx);
        }
        if moved && let Some(fields) = &self.browser.fields {
            let url = if place.url == "about:blank" {
                String::new()
            } else {
                place.url.clone()
            };
            fields
                .address
                .update(cx, |input, cx| input.set_value(url, window, cx));
        }
        self.browser.place = place;
    }

    /// A page of the workspace in front, without a browser.
    #[cfg(test)]
    pub(super) fn give_page_for_test(&mut self, id: &str, url: &str) {
        let key = self.browser_key();
        self.browser.tabs.push(BrowserTab {
            id: id.to_owned(),
            title: String::new(),
            url: url.to_owned(),
            opener: None,
        });
        self.browser.owners.give(id, &key);
        self.browser.owners.show(id);
    }

    /// The pages of the row of the workspace, by their ids.
    #[cfg(test)]
    pub(super) fn page_row_for_test(&self) -> Vec<String> {
        let row = self.browser.tabs_of(&self.browser.spot.key);
        row.into_iter().map(|tab| tab.id.clone()).collect()
    }

    /// What the workspace of the page `id` is kept as.
    #[cfg(test)]
    pub(super) fn page_owner_for_test(&self, id: &str) -> Option<String> {
        self.browser.owner_of(id).map(str::to_owned)
    }

    /// Show the view as on the page `url`, without a browser.
    #[cfg(test)]
    pub(super) fn show_address_for_test(
        &mut self,
        url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay != Some(Overlay::Browser) {
            self.toggle_browser(window, cx);
        }
        url.clone_into(&mut self.browser.place.url);
        self.consider_sign_in(cx);
        cx.notify();
    }

    /// The address of the page that is shown.
    pub(super) fn page_address(&self) -> &str {
        &self.browser.place.url
    }

    pub(super) const fn browser_is_routed(&self) -> bool {
        self.browser.at.host.is_some()
    }

    /// Load the page again with what was imported, and say what was.
    pub(super) fn reload_for_import(
        &mut self,
        said: String,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.browse(Ask::Reload, window, cx);
        self.browser.said = Some(said.into());
    }

    /// What the tab of the browser is called: the page that is shown.
    pub(super) fn browser_url(&self) -> Option<String> {
        let spot = self.workspace_spot();
        let shown = self.browser.front_in(spot.through(), &spot.key);
        shown.map(|tab| tab.url.clone())
    }

    pub(super) fn browser_title(&self) -> SharedString {
        let spot = self.workspace_spot();
        let shown = self.browser.front_in(spot.through(), &spot.key);
        shown.map_or_else(|| tr("Browser").into(), |tab| tab_title(tab).into())
    }

    /// The browser; the keys of the view go to it in the focused group.
    pub(super) fn browser_view(&self, focused: bool, cx: &Context<Self>) -> AnyElement {
        let Some(fields) = &self.browser.fields else {
            return div().into_any_element();
        };
        let bar = self.browser_bar(fields, cx);
        let status = if self.browser.busy {
            Some(SharedString::from(if self.browser.is_connecting() {
                tr("Connecting through the SSH host")
            } else {
                tr("Loading…")
            }))
        } else {
            self.browser.said.clone()
        };
        let view = div()
            .id("browser")
            .when(focused, |view| view.track_focus(&self.overlay_focus));
        Self::on_browser_keys(view, cx)
            .key_context(VIEW)
            .on_action(cx.listener(|this, _: &FindInBrowser, window, cx| {
                this.open_find(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowBrowserHistory, window, cx| {
                this.show_history(window, cx);
            }))
            .on_action(cx.listener(|this, _: &BrowserZoomIn, window, cx| {
                this.browse(Ask::Zoom(Step::In), window, cx);
            }))
            .on_action(cx.listener(|this, _: &BrowserZoomOut, window, cx| {
                this.browse(Ask::Zoom(Step::Out), window, cx);
            }))
            .on_action(cx.listener(|this, _: &BrowserZoomReset, window, cx| {
                this.browse(Ask::Zoom(Step::Reset), window, cx);
            }))
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .child(self.browser_tabs(cx))
            .child(bar)
            .children(self.download_list(cx))
            .children(self.permission_banner(cx))
            .children(self.sign_in_banner(cx))
            .children(self.refresh_notice(cx))
            .child(Input::new(&fields.typed))
            // What lies over the page is beside it, not in it: the page takes every key pressed in it.
            .child(
                self.with_tools(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(self.browser.gate.as_ref().map_or_else(
                            || self.browser_page(&fields.page, status, cx),
                            |gate| Self::route_gate(gate, cx),
                        ))
                        .children(self.browser.scrollbars())
                        .children(self.new_tab_page(cx))
                        .children(self.failure_view(cx))
                        .children(self.import_hint(cx))
                        .children(self.password_dropdown(cx))
                        .children(self.password_offer(cx))
                        .children(
                            self.browser
                                .grabbed
                                .as_ref()
                                .map(|grabbed| Self::grab_menu(grabbed, cx)),
                        )
                        .children(self.annotations_over_page(cx))
                        .children(self.picked_bar(cx))
                        .children(self.markup_bar(cx))
                        .children(self.find_bar(cx))
                        .children(self.suggestion_list(cx))
                        .children(self.history_view(cx))
                        .children(self.profile_dialog(cx))
                        // What is typed into a dialog is not typed into the page.
                        .children(self.dialog_view(cx)),
                    cx,
                ),
            )
            .into_any_element()
    }

    /// Open an empty tab, with the keyboard in the address.
    /// Show the browser with a page more; the first one comes with showing it.
    pub(super) fn open_browser_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A workspace without a tab gets its first by being turned to.
        let spot = self.browser_spot();
        let had = self.browser.fields.is_some()
            && (self.browser.spot == spot
                || self.browser.front_in(spot.through(), &spot.key).is_some());
        if self.overlay != Some(Overlay::Browser) {
            self.toggle_browser(window, cx);
        }
        if had {
            self.new_tab(window, cx);
        }
    }

    /// Open the file that was dropped on the page in it, as `browser-page-workspace-file-drop.ts` of Orca
    /// (<https://github.com/stablyai/orca>, commit 219953a35e) does. A browser opens one address, so several files
    /// are refused. Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.
    pub(super) fn open_dropped_file(
        &mut self,
        paths: &[PathBuf],
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let [path] = paths else {
            self.browser.said = Some(tr("Drop contains too many paths.").into());
            return cx.notify();
        };
        // A `file:` address reads this computer, and the files of an SSH workspace are on its host.
        if self.browser_spot().host.is_some() {
            let refused = tr("Open in orcxide Browser is only available for local files.");
            self.browser.said = Some(refused.into());
            return cx.notify();
        }
        self.browse(Ask::Open(address(&path.to_string_lossy())), window, cx);
    }

    /// Show `url` in a tab of the browser view.
    pub(super) fn open_in_browser(
        &mut self,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_browser_tab(window, cx);
        self.browse(Ask::Open(url), window, cx);
    }

    /// Show the page of a file of the workspace: in the tab that shows it already, else in a new one. As
    /// `browser-link-destination.ts` of Orca (<https://github.com/stablyai/orca>), commit 219953a35e, chooses it.
    /// Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.
    pub(super) fn preview_in_browser(
        &mut self,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let spot = self.browser_spot();
        let row = self.browser.row_of(spot.through(), &spot.key);
        let Some(id) = showing(&row, &url) else {
            self.open_in_browser(url, window, cx);
            return;
        };
        if self.overlay != Some(Overlay::Browser) {
            self.toggle_browser(window, cx);
        }
        self.browse(Ask::ShowTab(id), window, cx);
    }

    /// What the tab of the browser of the floating terminal is called.
    pub(super) fn floating_browser_title(&self) -> String {
        let key = floating_key();
        let shown = self.browser.front_in(None, &key);
        shown.map_or_else(|| tr("Browser").to_owned(), tab_title)
    }

    /// Close the pages of the floating terminal, whose tab goes.
    pub(super) fn close_floating_pages(&mut self, window: &Window, cx: &mut Context<Self>) {
        let key = floating_key();
        let ids = self.browser.tabs_of(&key);
        let ids: Vec<String> = ids.into_iter().map(|tab| tab.id.clone()).collect();
        self.close_browser_tabs(ids, window, cx);
    }

    /// Load what the view of the browser shows, in the workspace it was turned to.
    pub(super) fn load_browser(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.browse(Ask::Turn, window, cx);
    }

    pub(super) fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(fields) = &self.browser.fields {
            fields
                .address
                .update(cx, |input, cx| input.focus(window, cx));
        }
        self.browse(Ask::NewTab, window, cx);
    }

    pub(super) fn close_browser_tabs(
        &mut self,
        ids: Vec<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        for id in ids {
            self.close_browser_tab(id, window, cx);
        }
    }

    fn close_browser_tab(&mut self, id: String, window: &Window, cx: &mut Context<Self>) {
        let tabs = self.browser.tabs_of(&self.browser.spot.key);
        let next = tabs.iter().position(|tab| tab.id == id).and_then(|at| {
            let beside = tabs.get(at + 1).or_else(|| tabs.get(at.checked_sub(1)?));
            beside.map(|tab| tab.id.clone())
        });
        let of = self.browser.slot_holding(&id);
        let at = self.browser.at.clone();
        if let Some(slot) = of.as_ref().filter(|slot| **slot != at) {
            return self.close_elsewhere(slot, id, cx);
        }
        // What is shown after it is of another profile: the close is done, and that one turned to.
        let elsewhere = next.as_ref().filter(|next| {
            id == self.browser.shown
                && self
                    .browser
                    .slot_holding(next)
                    .is_some_and(|slot| slot != at)
        });
        if let Some(next) = elsewhere.cloned() {
            self.close_elsewhere(&at, id, cx);
            self.browse(Ask::ShowTab(next), window, cx);
        } else {
            self.browse(Ask::CloseTab { id, next }, window, cx);
        }
    }

    /// Move a page of the browser to the workspace at `to`: it keeps what it shows and is that one's from now on.
    pub(super) fn move_page_to_workspace(
        &mut self,
        id: &str,
        to: &Path,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.elsewhere(to, cx).is_some() {
            return;
        }
        let key = crate::browser::tabs::key(Some(to));
        self.move_page(id, &key, window, cx);
    }

    /// Give the page `id` to the workspace that is kept as `key`, which is on the host that the page's own is on.
    pub(super) fn move_page(
        &mut self,
        id: &str,
        key: &str,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        use crate::browser::tabs::host_of;
        let from = self.browser.owner_of(id).unwrap_or_default();
        if from == key {
            return;
        }
        if host_of(from) != host_of(key) {
            let why = tr("Tabs can only move between workspaces on the same host.");
            self.sidebar.problem = Some(why.into());
            cx.notify();
            return;
        }
        let tabs = self.browser.tabs_of(&self.browser.spot.key);
        let beside = tabs.iter().position(|tab| tab.id == id).and_then(|at| {
            let beside = tabs.get(at + 1).or_else(|| tabs.get(at.checked_sub(1)?));
            beside.map(|tab| tab.id.clone())
        });
        let Some(slot) = self.browser.hand_over(id, key) else {
            self.sidebar.problem = Some(tr("Could not move the tab to that workspace.").into());
            cx.notify();
            return;
        };
        // What is kept on disk says the same, for the next time the browser is asked and the next start.
        let kept = self.directory_of(&slot).and_then(|profile| {
            let mut kept = Tabs::read(&profile);
            kept.give(id, key);
            kept.show(id);
            kept.keep(&profile)
        });
        if let Err(error) = kept {
            self.sidebar.problem = Some(error.into());
        }
        if id == self.browser.shown {
            self.browse(beside.map_or(Ask::Turn, Ask::ShowTab), window, cx);
        }
        cx.notify();
    }

    /// Show the browser of the workspace in front, on the page `id`.
    pub(super) fn bring_page_forward(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay != Some(Overlay::Browser) {
            self.toggle_browser(window, cx);
        }
        self.browse(Ask::ShowTab(id), window, cx);
    }

    /// The menu of the tab of a page.
    fn page_tab_menu(
        workbench: &WeakEntity<Self>,
        id: &str,
        menu: PopupMenu,
        cx: &App,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        let takes = !this.page_move_targets(cx).is_empty();
        let own = this.browser.tabs_of(&this.browser.spot.key);
        let alone = !(own.iter()).any(|tab| tab.id != id && !this.browser.is_pinned(&tab.id));
        let pinned = this.browser.is_pinned(id);
        let item =
            |label: &'static str, does: fn(&mut Self, String, &mut Window, &mut Context<Self>)| {
                let (workbench, id) = (workbench.clone(), id.to_owned());
                PopupMenuItem::new(tr(label)).on_click(move |_, window, cx| {
                    let _ = workbench.update(cx, |this, cx| does(this, id.clone(), window, cx));
                })
            };
        let (of, asked) = (workbench.clone(), id.to_owned());
        let pin = PopupMenuItem::new(tr(if pinned { "Unpin" } else { "Pin" }));
        let menu = menu.item(pin.on_click(move |_, _, cx| {
            let _ = of.update(cx, |this, cx| this.pin_page(&asked, !pinned, cx));
        }));
        let menu = menu.item(item("Duplicate", |this, id, window, cx| {
            this.duplicate_page(&id, window, cx);
        }));
        let menu = if takes {
            menu.item(item("Move to Workspace…", Self::ask_page_move))
        } else {
            menu
        };
        menu.item(item("Copy Tab ID", |this, id, _, cx| {
            this.copy_page_tab_id(&id, cx);
        }))
        .separator()
        .item(item("Close", |this, id, window, cx| {
            this.close_browser_tab(id, window, cx);
        }))
        .item(
            item("Close others", |this, id, window, cx| {
                this.ask_close_other_pages(&id, window, cx);
            })
            .disabled(alone),
        )
    }

    /// The row of the tabs, and the button that opens one.
    fn browser_tabs(&self, cx: &Context<Self>) -> Div {
        let own = self.browser.tabs_of(&self.browser.spot.key);
        let tabs = own.into_iter().enumerate().map(|(at, tab)| {
            let (show, close) = (tab.id.clone(), tab.id.clone());
            let over = SharedString::from(format!("page-tab-{at}"));
            let pinned = self.browser.is_pinned(&tab.id);
            div()
                .id(("browser-tab", at))
                .group(over.clone())
                .debug_selector(move || format!("page-tab-{at}"))
                .flex()
                .gap_1()
                .px_2()
                .cursor_pointer()
                .when(tab.id == self.browser.shown, |shown| {
                    shown.bg(cx.theme().accent)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.browse(Ask::ShowTab(show.clone()), window, cx);
                }))
                .items_center()
                .child(self.favicon(&tab.id, cx))
                .child(div().max_w(px(180.)).truncate().child(tab_title(tab)))
                .on_drag(
                    DraggedPage {
                        id: tab.id.clone(),
                        title: tab_title(tab).into(),
                    },
                    |dragged, _, _, cx| cx.new(|_| dragged.clone()),
                )
                .child(
                    div()
                        .id(("browser-tab-close", at))
                        .child(close_glyph(pinned, over))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_browser_tab(close.clone(), window, cx);
                        })),
                )
                .context_menu({
                    let (workbench, id) = (cx.weak_entity(), tab.id.clone());
                    move |menu, _, cx| Self::page_tab_menu(&workbench, &id, menu, cx)
                })
        });
        div()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .children(tabs)
            .child(
                div()
                    .id("browser-new-tab")
                    .px_2()
                    .cursor_pointer()
                    .child(tr("New tab"))
                    .on_click(cx.listener(|this, _, window, cx| this.new_tab(window, cx))),
            )
    }

    pub(super) fn focus_page(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(fields) = &self.browser.fields {
            fields.page.focus(window, cx);
        }
    }

    /// What a key does while the page has the keyboard. The shortcuts of the window are taken before it gets here.
    fn key_on_page(&mut self, stroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        // A page with an open dialog takes nothing else.
        if self.browser.picture.is_none() || self.open_dialog().is_some() {
            return;
        }
        let held = stroke.modifiers;
        if let Some(taken) = self.key_in_markup(stroke, window, cx) {
            if taken {
                cx.stop_propagation();
            }
            return;
        }
        if self.key_in_picking(stroke, window, cx) {
            self.redraw_layer(window, cx);
            return cx.stop_propagation();
        }
        // Escape closes the menu, and is not the page's then.
        if stroke.key == "escape" && self.close_page_menu(cx) {
            return cx.stop_propagation();
        }
        // The keys of the list of saved logins are not the page's.
        if self.key_in_logins(stroke, cx) {
            return cx.stop_propagation();
        }
        // Escape typed in the page closes the bar and still reaches the page.
        if stroke.key == "escape" && !held.control && !held.alt && !held.shift {
            self.close_find(window, cx);
        }
        // While an element is picked, its keys are those of Orca's menu.
        if self.browser.grabbed.is_some() && !held.control && !held.alt {
            match stroke.key.as_str() {
                "c" => self.copy_contents(cx),
                "s" => self.copy_picture(cx),
                "escape" => self.drop_grab(cx),
                _ => return,
            }
            self.redraw_layer(window, cx);
            return cx.stop_propagation();
        }
        let what = match stroke.key.as_str() {
            "t" if held.control && !held.shift && !held.alt => {
                self.new_tab(window, cx);
                return cx.stop_propagation();
            }
            "w" if held.control && !held.shift && !held.alt => {
                self.close_browser_tab(self.browser.shown.clone(), window, cx);
                return cx.stop_propagation();
            }
            // The clipboard of the desktop: the browser may have one of its own.
            "v" if held.control && !held.alt => {
                let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
                    return cx.stop_propagation();
                };
                Ask::Insert(text)
            }
            "c" | "x" if held.control && !held.alt && !held.shift => Ask::Copy {
                cut: stroke.key == "x",
            },
            _ => match page_key(stroke) {
                Some(key) => Ask::Key(key),
                None => return,
            },
        };
        cx.stop_propagation();
        self.browse(what, window, cx);
    }

    /// The picture of the page, in the room that gives the page its size.
    /// Where on the page a point of the window is.
    fn on_page(&self, at: Point<Pixels>) -> (f32, f32) {
        let at = at - self.browser.area.get().origin;
        let (left, top) = self.browser.placed();
        let zoom = f32::from(self.browser.zoom_percent()) / 100.;
        (
            (f32::from(at.x) - left) / zoom,
            (f32::from(at.y) - top) / zoom,
        )
    }

    fn moved_over_page(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.pressed_button.is_some() {
            return;
        }
        let point = self.on_page(event.position);
        if self.picks() {
            self.point_at(point, window, cx);
        } else {
            self.browser.pointer = event.position;
            self.browser.live.hover(Some(point));
            if self.browser.live.link().is_some() {
                cx.notify();
            }
        }
    }

    /// The frame of the page, which takes a file that is dropped on it and forgets a link that is left.
    fn droppable_page(cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id("browser-page")
            .debug_selector(|| "browser-page".to_owned())
            .drag_over::<DraggedFile>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(|this, dragged: &DraggedFile, window, cx| {
                this.open_dropped_file(dragged.paths(), window, cx);
            }))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over {
                    this.browser.live.hover(None);
                    cx.notify();
                }
            }))
    }

    fn browser_page(
        &self,
        focus: &FocusHandle,
        status: Option<SharedString>,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let tab = |shift: bool| {
            let mut stroke = Keystroke {
                key: "tab".to_owned(),
                ..Keystroke::default()
            };
            stroke.modifiers.shift = shift;
            stroke
        };
        let area = self.browser.area.clone();
        let page = self.browser.picture_element();
        Self::droppable_page(cx)
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .track_focus(focus)
            .key_context(CONTEXT)
            .border_1()
            .border_color(transparent_black())
            .focus(|style| style.border_color(cx.theme().ring))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                this.key_on_page(&event.keystroke, window, cx);
            }))
            .on_action(cx.listener(move |this, _: &PageTab, window, cx| {
                this.key_on_page(&tab(false), window, cx);
            }))
            .on_action(cx.listener(move |this, _: &PageBackTab, window, cx| {
                this.key_on_page(&tab(true), window, cx);
            }))
            .children(page)
            .children(self.link_status(cx))
            .children(self.agent_cursor(cx))
            .children(self.markup_over_page(cx))
            .children(self.page_menu(cx))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.ask_for_menu(event.position, window, cx);
                }),
            )
            .child(
                canvas(move |bounds, _, _| area.set(bounds), |_, (), _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            // Over the page: a line of its own would change the size of the page while it loads.
            .children(status.map(|said| {
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .px_2()
                    .bg(cx.theme().background)
                    .text_color(cx.theme().muted_foreground)
                    .child(said)
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                // Space and Enter click what has the keyboard: they are keys of the page, not presses on it.
                if this.browser.picture.is_none() || matches!(event, ClickEvent::Keyboard(_)) {
                    return;
                }
                let (x, y) = this.on_page(event.position());
                let ClickEvent::Mouse(mouse) = event else {
                    return;
                };
                let from = this.on_page(mouse.down.position);
                if this.picks() {
                    let held = mouse.down.modifiers;
                    let together = held.shift || held.control || held.platform;
                    return this.pick_at((x, y), together, window, cx);
                }
                let what = if f32::from((mouse.down.position.x - event.position().x).abs()) > 4.
                    || f32::from((mouse.down.position.y - event.position().y).abs()) > 4.
                {
                    Ask::Drag(from, (x, y))
                } else {
                    Ask::Press(x, y, mouse.up.click_count)
                };
                this.browse(what, window, cx);
            }))
            .on_mouse_move(cx.listener(Self::moved_over_page))
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                cx.stop_propagation();
                if this.browser.picture.is_none() {
                    return;
                }
                // The window says where the content goes; the page is told where the view goes.
                let delta = event.delta.pixel_delta(LINE);
                let by = (-f32::from(delta.x), -f32::from(delta.y));
                if this.browser.pan_by(by) {
                    return cx.notify();
                }
                let zoom = f32::from(this.browser.zoom_percent()) / 100.;
                let what = Ask::Scroll {
                    at: this.on_page(event.position),
                    by: (by.0 / zoom, by.1 / zoom),
                };
                this.browse(what, window, cx);
            }))
    }

    /// The buttons and the address over the page.
    fn toggle_picking(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discard_markup(window, cx);
        self.browser.picking = !self.browser.picking;
        // The arrows and Enter go from element to element as soon as the picker is on.
        self.focus_page(window, cx);
        self.browser.annotations.on = false;
        self.browser.annotations.card = None;
        self.drop_grab(cx);
        self.leave_selection();
        self.redraw_layer(window, cx);
    }

    /// Nothing chosen or pointed at outlives the picker.
    pub(in crate::workbench) fn leave_selection(&mut self) {
        let selecting = &mut self.browser.selecting;
        selecting.selected.clear();
        selecting.hovered = None;
        selecting.forget_point();
    }

    /// What the keys bound in the browser do.
    fn on_browser_keys(view: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        view.on_action(cx.listener(|this, _: &BrowserBack, window, cx| {
            this.browse(Ask::Back, window, cx);
        }))
        .on_action(cx.listener(|this, _: &BrowserForward, window, cx| {
            this.browse(Ask::Forward, window, cx);
        }))
        .on_action(cx.listener(|this, _: &BrowserReload, window, cx| {
            this.browse(Ask::Reload, window, cx);
        }))
        .on_action(cx.listener(|this, _: &BrowserHardReload, window, cx| {
            this.browse(Ask::HardReload, window, cx);
        }))
        .on_action(cx.listener(|this, _: &BrowserAddressBar, window, cx| {
            if let Some(fields) = &this.browser.fields {
                fields.address.update(cx, |input, cx| {
                    input.focus(window, cx);
                    input.select_all(window, cx);
                });
            }
        }))
        .on_action(cx.listener(|this, _: &BrowserGrab, window, cx| {
            // In the page the key copies, as it does everywhere.
            let fields = this.browser.fields.as_ref();
            if fields.is_some_and(|fields| fields.page.is_focused(window)) {
                return cx.propagate();
            }
            this.toggle_picking(window, cx);
        }))
        .on_action(
            cx.listener(|this, _: &BrowserAnnotate, window, cx| this.toggle_annotating(window, cx)),
        )
    }

    /// What says that the page is not shown the usual way; a press gives the usual way back.
    fn browser_chips(&self, cx: &Context<Self>) -> Vec<Stateful<Div>> {
        let chip = |id: &'static str,
                    icon: IconName,
                    label: String,
                    tooltip: &'static str,
                    ask: fn() -> Ask| {
            div()
                .id(id)
                .debug_selector(|| id.to_owned())
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(tr(tooltip)).build(window, cx))
                .child(Icon::new(icon).xsmall())
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.browse(ask(), window, cx);
                }))
        };
        let zoomed = self.browser.own_zoom.map(|percent| {
            let label = format!("{percent}%");
            chip(
                "browser-zoom",
                IconName::ZoomIn,
                label,
                "Reset zoom",
                || Ask::Zoom(Step::Reset),
            )
        });
        let screen = self.browser.viewport().map(|screen| {
            let label = format!("{} \u{d7} {}", screen.width, screen.height);
            let tooltip = "Reset viewport size";
            chip(
                "browser-viewport",
                IconName::Monitor,
                label,
                tooltip,
                || Ask::Viewport(None),
            )
        });
        let fitted = self.browser.display.is_some_and(|shown| shown.fit_width);
        let fitted = fitted.then(|| {
            let label = tr("Fit to Width").to_owned();
            let tooltip = "Stop fitting to width";
            chip(
                "browser-fit-width",
                IconName::MoveHorizontal,
                label,
                tooltip,
                || Ask::FitWidth(false),
            )
        });
        [zoomed, fitted, screen].into_iter().flatten().collect()
    }

    fn browser_bar(&self, fields: &Fields, cx: &Context<Self>) -> Div {
        let button = |id: &'static str, label: &'static str, on: bool| {
            let shown = div()
                .id(id)
                .flex_none()
                .px_2()
                .cursor_pointer()
                .child(label);
            if on {
                shown.bg(cx.theme().accent)
            } else {
                shown
            }
        };
        div()
            .flex()
            // In a narrow view the address keeps its room, and the buttons take a second line.
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(
                button("browser-back", tr("Back"), false)
                    .when(!self.browser.place.back, |b| {
                        b.text_color(cx.theme().muted_foreground)
                    })
                    .on_click(
                        cx.listener(|this, _, window, cx| this.browse(Ask::Back, window, cx)),
                    ),
            )
            .child(
                button("browser-forward", tr("Forward"), false)
                    .when(!self.browser.place.forward, |b| {
                        b.text_color(cx.theme().muted_foreground)
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.browse(Ask::Forward, window, cx);
                    })),
            )
            .child(self.egress_indicator(cx))
            .child(Self::address_bar(fields, cx))
            .children(self.password_chip(cx))
            .child(
                button("browser-reload", tr("Reload"), false).on_click(
                    cx.listener(|this, _, window, cx| this.browse(Ask::Reload, window, cx)),
                ),
            )
            .child(
                div()
                    .relative()
                    .child(
                        button(
                            "browser-annotate",
                            tr("Annotate"),
                            self.browser.annotations.on,
                        )
                        .on_click(
                            cx.listener(|this, _, window, cx| this.toggle_annotating(window, cx)),
                        ),
                    )
                    .child(self.tour_anchor(TourTarget::Annotate)),
            )
            .children(self.browser_chips(cx))
            .child(
                button("browser-pick", tr("Pick an element"), self.browser.picking)
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_picking(window, cx))),
            )
            .child(
                button("browser-draw", tr("Draw on screenshot"), self.is_marking())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_markup(window, cx))),
            )
            .child(
                div()
                    .relative()
                    .child(self.browser_menu(cx))
                    .child(self.tour_anchor(TourTarget::BrowserMenu)),
            )
    }
}

impl Workbench {
    /// What the browser view last said.
    #[cfg(test)]
    pub(super) fn browser_said(&self) -> Option<String> {
        self.browser.said.as_ref().map(ToString::to_string)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use gpui_kit::Keystroke;

    use super::{
        Ask, At, Browser, Came, Listening, RefCell, carry_out, heading, in_order, page_key, queue,
        tab_title,
    };
    use super::{Display, Scheme, Step, before_reload, display};
    use crate::browser::tests::stand_in;
    use crate::browser::viewport::preset;
    use crate::browser::{BrowserTab, Key, Session};

    #[test]
    fn turns_of_a_wheel_that_wait_are_one_and_keep_their_place() {
        let turn = |at, down| Ask::Scroll {
            at: (at, 1.),
            by: (0., down),
        };
        let mut waiting = VecDeque::new();
        for what in [
            turn(1., 40.),
            turn(2., 40.),
            Ask::Press(3., 3., 1),
            turn(4., -40.),
        ] {
            queue(&mut waiting, what);
        }
        assert_eq!(
            Vec::from(waiting),
            [turn(2., 80.), Ask::Press(3., 3., 1), turn(4., -40.)]
        );
    }

    #[test]
    fn of_what_is_typed_to_be_found_the_last_is_looked_for() {
        let find = |sought: &str, by| Ask::Find(sought.to_owned(), by);
        let mut waiting = VecDeque::new();
        for what in [find("a", 0), find("ab", 0), find("ab", 1), find("ab", 1)] {
            queue(&mut waiting, what);
        }
        assert_eq!(
            Vec::from(waiting),
            [find("ab", 0), find("ab", 1), find("ab", 1)]
        );
    }

    #[test]
    fn a_dialog_says_which_site_asks() {
        assert_eq!(heading("http://localhost:8000/a?b"), "localhost:8000 says");
        assert_eq!(heading("about:blank"), "This page says");
        assert_eq!(heading("file:///tmp/a.html"), "This page says");
    }

    #[test]
    fn a_key_types_unless_it_is_a_command() {
        let of = |text: &'static str, typed: Option<&str>| {
            let mut stroke = Keystroke::parse(text).expect("a key");
            stroke.key_char = typed.map(str::to_owned);
            page_key(&stroke)
        };
        let key = |key: &str, code, text: Option<&str>, modifiers| {
            Some(Key {
                name: key.to_owned(),
                code,
                text: text.map(str::to_owned),
                modifiers,
            })
        };
        assert_eq!(of("a", Some("a")), key("a", 65, Some("a"), 0));
        assert_eq!(of("shift-a", Some("A")), key("A", 65, Some("A"), 8));
        assert_eq!(of("ctrl-a", Some("a")), key("a", 65, None, 2));
        assert_eq!(of("/", Some("/")), key("/", 0, Some("/"), 0));
        assert_eq!(of("enter", None), key("Enter", 13, Some("\r"), 0));
        assert_eq!(of("shift-tab", None), key("Tab", 9, None, 8));
        assert_eq!(of("super-a", None), None);
        assert_eq!(of("f5", None), None);
    }

    #[test]
    fn tabs_keep_their_places_and_are_named_from_what_the_page_says() {
        let tab = |id: &str, title: &str| BrowserTab {
            id: id.to_owned(),
            title: title.to_owned(),
            url: "about:blank".to_owned(),
            opener: None,
        };
        let known = [tab("a", ""), tab("b", "")];
        let listed = vec![tab("c", ""), tab("b", "B"), tab("a", "")];
        let ids: Vec<String> = in_order(&known, listed)
            .into_iter()
            .map(|tab| tab.id)
            .collect();
        assert_eq!(ids, ["a", "b", "c"]);
        assert_eq!(tab_title(&tab("a", "")), "New tab");
        let long = format!("a\n{}", "x".repeat(100));
        assert_eq!(tab_title(&tab("a", &long)), format!("a{}", "x".repeat(39)));
    }

    #[test]
    fn a_viewport_size_is_given_to_the_page_shown_and_taken_from_it() {
        let history =
            serde_json::json!({ "currentIndex": 0, "entries": [{ "url": "about:blank" }] });
        let none = serde_json::json!({});
        let (profile, browser) = stand_in(
            "viewport",
            vec![
                history.clone(),
                none.clone(),
                none.clone(),
                serde_json::json!({ "product": "Chrome/153.0.1.2" }),
                none.clone(),
                none.clone(),
                none.clone(),
                none.clone(),
                none.clone(),
                history,
                none.clone(),
                none.clone(),
                none,
            ],
        );
        let listening = Listening::default();
        let viewports = RefCell::default();
        let at = At {
            size: (900, 600),
            profile: &profile,
            workspace: "",
            listening: &listening,
            zoom: 100,
            home: "",
            scheme: Scheme::Dark,
            viewports: &viewports,
            live: None,
        };
        let mut page = Session::connect(&profile).expect("connect");
        let mut came = Came::default();
        let tablet = preset("tablet");
        carry_out(&mut page, Ask::Viewport(tablet), &at, &mut came).expect("set");
        assert_eq!(viewports.borrow().get(&page.shown()).copied(), tablet);
        carry_out(&mut page, Ask::Viewport(None), &at, &mut came).expect("reset");
        assert_eq!(viewports.borrow().len(), 0);

        let asked = browser.join().expect("asked");
        let screen = &asked[1]["params"];
        assert_eq!(
            (
                &screen["width"],
                &screen["deviceScaleFactor"],
                &screen["mobile"]
            ),
            (&768.0.into(), &2.0.into(), &true.into())
        );
        assert_eq!(asked[2]["params"]["maxTouchPoints"], 5);
        assert_eq!(asked[4]["params"]["userAgentMetadata"]["mobile"], true);
        assert_eq!(asked[6]["params"]["features"][0]["value"], "dark");
        assert_eq!(asked[7]["params"]["enabled"], false);
        assert_eq!(asked[8]["params"]["userAgent"], "");
        assert_eq!(asked[10]["params"]["width"], 900.0);
        std::fs::remove_dir_all(&profile).expect("remove");
    }

    #[test]
    fn a_phone_is_told_before_the_page_is_loaded_again() {
        let none = serde_json::json!({});
        let version = serde_json::json!({ "product": "Chrome/153.0.1.2" });
        let (profile, browser) = stand_in("reload-phone", vec![version, none.clone(), none]);
        let listening = Listening::default();
        let viewports = RefCell::default();
        let at = At {
            size: (900, 600),
            profile: &profile,
            workspace: "",
            listening: &listening,
            zoom: 100,
            home: "",
            scheme: Scheme::Light,
            viewports: &viewports,
            live: None,
        };
        let mut page = Session::connect(&profile).expect("connect");
        // A tab that fills the view is told nothing.
        before_reload(&mut page, &at).expect("none");
        let phone = preset("mobile-m").expect("preset");
        viewports.borrow_mut().insert(page.shown(), phone);
        before_reload(&mut page, &at).expect("phone");

        let asked = browser.join().expect("asked");
        assert_eq!(asked[1]["method"], "Emulation.setUserAgentOverride");
        assert_eq!(asked[2]["params"]["enabled"], true);
        std::fs::remove_dir_all(&profile).expect("remove");
    }

    #[test]
    fn a_site_is_shown_in_the_appearance_and_width_kept_for_it() {
        let history = serde_json::json!({ "currentIndex": 0,
            "entries": [{ "url": "http://localhost:8000/a" }] });
        let none = serde_json::json!({});
        let value = serde_json::json!({ "result": {} });
        // Fitting on: the address, then the size, the appearance and the script.
        let mut answers = vec![history.clone(), history.clone(), none.clone(), none.clone()];
        answers.extend([none.clone(), value.clone()]);
        // Zooming: the fitted page gets its own size back first, then is sized twice.
        answers.extend([history.clone(), value, history.clone(), none.clone()]);
        answers.extend([
            none.clone(),
            none.clone(),
            history.clone(),
            history,
            none.clone(),
        ]);
        answers.extend([none.clone(), none]);
        let (profile, browser) = stand_in("display", answers);
        let listening = Listening::default();
        let viewports = RefCell::default();
        let at = At {
            size: (900, 600),
            profile: &profile,
            workspace: "",
            listening: &listening,
            zoom: 100,
            home: "",
            scheme: Scheme::Light,
            viewports: &viewports,
            live: None,
        };
        let mut page = Session::connect(&profile).expect("connect");
        let mut came = Came::default();
        carry_out(&mut page, Ask::FitWidth(true), &at, &mut came).expect("fit");
        assert!(display::of(&profile, "localhost").fit_width);
        carry_out(&mut page, Ask::Zoom(Step::In), &at, &mut came).expect("zoom");
        assert_eq!(display::of(&profile, "localhost"), Display::default());

        let asked = browser.join().expect("asked");
        let scripts: Vec<&str> = asked
            .iter()
            .filter_map(|request| request["params"]["expression"].as_str())
            .collect();
        assert!(
            scripts[0].ends_with(r#"(true, "localhost")"#),
            "{}",
            scripts[0]
        );
        assert!(
            scripts[1].ends_with(r#"(false, "localhost")"#),
            "{}",
            scripts[1]
        );
        std::fs::remove_dir_all(&profile).expect("remove");
    }

    #[test]
    fn the_viewport_sizes_of_the_tabs_are_kept() {
        let tab = |id: &str| BrowserTab {
            id: id.to_owned(),
            title: String::new(),
            url: format!("https://{id}.example/"),
            opener: None,
        };
        let mut browser = Browser {
            tabs: vec![tab("a"), tab("b")],
            ..Browser::default()
        };
        let none = browser.pages_to_keep(100).expect("pages");
        assert_eq!(none.viewports, Vec::<Option<String>>::new());
        browser
            .viewports
            .insert("b".to_owned(), preset("laptop").expect("preset"));
        let kept = browser.pages_to_keep(100).expect("pages");
        assert_eq!(kept.viewports, [None, Some("laptop".to_owned())]);
    }
}

#[cfg(test)]
mod preview_tests {
    use super::{BrowserTab, showing};

    #[test]
    fn a_preview_is_found_again_by_its_address() {
        let tab = |id: &str, url: &str| BrowserTab {
            id: id.to_owned(),
            title: String::new(),
            url: url.to_owned(),
            opener: None,
        };
        let (a, b) = (tab("1", "file:///w/a.html"), tab("2", "file:///w/b.html"));
        let row = [&a, &b];
        assert_eq!(showing(&row, "file:///w/b.html").as_deref(), Some("2"));
        assert_eq!(showing(&row, "file:///w/c.html"), None);
    }
}
