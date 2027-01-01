//! The page that moves in the view: which tab is streamed, and what of it is shown.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

use gpui_kit::*;
use serde_json::Value;

use super::Ask;
use crate::browser::live::{Live, Said, Told};
use crate::browser::{Place, memory, view};
use crate::groups::Item;
use crate::workbench::Workbench;

struct Stream {
    live: Live,
    tab: String,
    profile: PathBuf,
    id: u64,
    room: Option<(u32, u32)>,
}

pub(super) struct Page {
    stream: Option<Stream>,
    /// The last picture that came, and the tab it is of.
    frame: Option<(String, Arc<RenderImage>)>,
    /// Whether the stream waits to hear that it was drawn.
    unseen: Cell<bool>,
    /// The directory of the browser whose tabs are shown.
    pub(super) profile: PathBuf,
    /// The tab whose page was lost: it is not asked for again before something else was done with it.
    pub(super) lost: Option<String>,
    started: u64,
    /// The link under the pointer.
    link: String,
    /// The one the status bubble names: it follows the pointer a little late.
    bubble: String,
    /// The pointer has stayed so long that the bubble shows more of the address.
    expanded: bool,
    /// Where an agent acts on the page.
    pub(super) agent: Option<super::agent_cursor::Cursor>,
    events: (async_channel::Sender<Told>, async_channel::Receiver<Told>),
}

impl Default for Page {
    fn default() -> Self {
        Self {
            stream: None,
            frame: None,
            unseen: Cell::default(),
            profile: PathBuf::new(),
            lost: None,
            started: 0,
            link: String::new(),
            bubble: String::new(),
            expanded: false,
            agent: None,
            events: async_channel::unbounded(),
        }
    }
}

impl Page {
    /// Where what the streams of this page say goes.
    pub(super) fn told(&self) -> async_channel::Receiver<Told> {
        self.events.1.clone()
    }

    /// Stream the tab `tab`, in the `room` of docked developer tools or as the window shows pages.
    fn follow(
        &mut self,
        profile: &Path,
        tab: &str,
        open: Arc<AtomicUsize>,
        room: Option<(u32, u32)>,
    ) {
        self.started += 1;
        self.drop_link();
        self.agent = None;
        let id = self.started;
        let live = Live::start(profile, tab, id, open, self.events.0.clone(), room);
        self.stream = Some(Stream {
            live,
            tab: tab.to_owned(),
            profile: profile.to_owned(),
            id,
            room,
        });
    }

    /// Stream `tools`, the developer tools of the tab that is shown, in `room`.
    pub(super) fn dock(
        &mut self,
        profile: &Path,
        tools: &str,
        open: Arc<AtomicUsize>,
        room: (u32, u32),
    ) {
        let streamed = self.stream.as_mut();
        match streamed.filter(|stream| stream.tab == tools && stream.profile == profile) {
            Some(stream) if stream.room != Some(room) => {
                stream.room = Some(room);
                stream.live.room(room);
            }
            Some(_) => {}
            None => self.follow(profile, tools, open, Some(room)),
        }
    }

    pub(super) fn stop(&mut self) {
        self.stream = None;
        self.drop_link();
    }

    pub(super) fn hover(&mut self, point: Option<(f32, f32)>) {
        if point.is_none() {
            self.drop_link();
        }
        if let Some(stream) = &self.stream {
            stream.live.hover(point);
        }
    }

    /// Forget the link at once, as when the page goes away.
    fn drop_link(&mut self) {
        self.link.clear();
        self.bubble.clear();
        self.expanded = false;
    }

    pub(super) fn link(&self) -> Option<&str> {
        Some(self.bubble.as_str()).filter(|link| !link.is_empty())
    }

    pub(super) const fn link_expanded(&self) -> bool {
        self.expanded
    }

    pub(super) fn input(&self, method: &'static str, params: Value) {
        if let Some(stream) = &self.stream {
            stream.live.input(method, params);
        }
    }

    /// Take what a stream says of its picture. Whether it is over, and of which tab.
    pub(super) fn take(&mut self, told: Told, window: &mut Window, cx: &mut App) -> Option<String> {
        if (self.stream.as_ref()).is_none_or(|stream| stream.id != told.stream) {
            return None;
        }
        match told.said {
            Said::Picture(pixels) => {
                let image = Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]));
                if let Some((_, old)) = self.frame.replace((told.tab, image)) {
                    cx.drop_image(old, Some(window));
                }
                self.unseen.set(true);
                None
            }
            Said::Closed | Said::Lost => {
                self.stream = None;
                Some(told.tab)
            }
            _ => None,
        }
    }

    /// The tab whose frames come.
    pub(super) fn streamed(&self) -> Option<String> {
        let shows = |stream: &&Stream| {
            let frame = self.frame.as_ref();
            frame.is_some_and(|(tab, _)| *tab == stream.tab)
        };
        let stream = self.stream.as_ref().filter(shows);
        stream.map(|stream| stream.tab.clone())
    }

    /// The last picture of the tab `tab`, which is drawn now.
    pub(super) fn drawn(&self, tab: &str) -> Option<Arc<RenderImage>> {
        let (of, image) = self.frame.as_ref()?;
        if of != tab {
            return None;
        }
        if self.unseen.replace(false)
            && let Some(stream) = &self.stream
        {
            stream.live.drawn();
        }
        Some(image.clone())
    }

    /// The picture that a command took is newer than what came before it.
    pub(super) fn forget_frame(&mut self, cx: &mut App) {
        if let Some((_, image)) = self.frame.take() {
            cx.drop_image(image, None);
        }
        // Nothing else says that the frame was done with.
        if self.unseen.replace(false)
            && let Some(stream) = &self.stream
        {
            stream.live.drawn();
        }
    }
}

/// How long the pointer stays on a link before its bubble grows.
const EXPAND: Duration = Duration::from_millis(1600);

impl Workbench {
    /// Name `link` in the status bubble, or none, once the pointer has stayed so for the time Orca waits; and let
    /// the bubble grow when it has stayed on it much longer.
    fn point_at_link(&mut self, link: String, window: &Window, cx: &Context<Self>) {
        if self.browser.live.link == link {
            return;
        }
        self.browser.live.link.clone_from(&link);
        let wait = Duration::from_millis(if link.is_empty() { 250 } else { 80 });
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                // Not where the pointer has gone on meanwhile.
                if this.browser.live.link == link {
                    // One that is shown stays wide from link to link, until it goes away.
                    this.browser.live.expanded &= !link.is_empty();
                    this.browser.live.bubble = link;
                    cx.notify();
                }
            });
        })
        .detach();
        if self.browser.live.link.is_empty() {
            return;
        }
        let link = self.browser.live.link.clone();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(EXPAND).await;
            let _ = this.update(cx, |this, cx| {
                if this.browser.live.link == link {
                    this.browser.live.expanded = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Show what the streams say.
    pub(super) fn listen_for_frames(&self, window: &Window, cx: &Context<Self>) {
        let events = self.browser.live.events.1.clone();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(told) = events.recv().await {
                let shown =
                    this.update_in(cx, |this, window, cx| this.stream_told(told, window, cx));
                if shown.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Stream the tab that the view shows while it is seen, and give its page the room that there is.
    pub(in crate::workbench) fn sync_live(&mut self) {
        let seen = self.browser.fields.is_some()
            && self.view_shown(Item::Browser)
            && self.browser.gate.is_none()
            && self.browser.picture.is_some()
            && !self.browser.shown.is_empty();
        if !seen {
            self.browser.live.stream = None;
            return;
        }
        let tab = &self.browser.shown;
        let profile = &self.browser.live.profile;
        let streamed = self.browser.live.stream.as_ref();
        if streamed.is_some_and(|stream| stream.tab == *tab && stream.profile == *profile) {
            return self.fit_live();
        }
        self.browser.live.stream = None;
        // An unloaded page is loaded by being turned to, not by being looked at.
        if self.browser.live.lost.as_ref() == Some(tab)
            || memory::unloaded(profile).contains_key(tab)
        {
            return;
        }
        let open = self.browser.listening.open.clone();
        let (profile, tab) = (profile.clone(), tab.clone());
        self.browser.live.follow(&profile, &tab, open, None);
    }

    /// The room of the page follows that of the window, without anything being asked of the page.
    fn fit_live(&mut self) {
        // Until the view is drawn once there is no room to speak of, and a screen keeps its own size.
        if self.browser.area.get().size.width <= px(0.) || self.browser.fixed {
            return;
        }
        let size = self.page_size();
        let Some((_, shown)) = &mut self.browser.picture else {
            return;
        };
        if *shown == size {
            return;
        }
        let profile = self.browser.live.profile.clone();
        let Some(mut kept) = view::kept(&profile) else {
            return;
        };
        *shown = size;
        kept.size = size;
        if view::keep(&profile, &kept).is_ok()
            && let Some(stream) = &self.browser.live.stream
        {
            stream.live.resized();
        }
    }

    fn stream_told(&mut self, told: Told, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.browser.live.stream.as_ref();
        if current.is_none_or(|stream| stream.id != told.stream) {
            return;
        }
        let shown = told.tab == self.browser.shown;
        match told.said {
            Said::Picture(pixels) => {
                let image = Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]));
                let old = self.browser.live.frame.replace((told.tab, image));
                if let Some((_, old)) = old {
                    cx.drop_image(old, Some(window));
                }
                self.browser.live.unseen.set(true);
            }
            Said::Moved { place, title } if shown => {
                self.browser.live.drop_link();
                self.read_favicon(told.tab.clone(), window, cx);
                self.page_moved(place, &title, window, cx);
            }
            Said::Link(link) => {
                self.point_at_link(if shown { link } else { String::new() }, window, cx);
            }
            Said::Agent { x, y, press } => {
                if shown {
                    self.point_of_agent((x, y), press, window, cx);
                }
            }
            Said::Loaded(failure) if shown => {
                self.read_favicon(told.tab.clone(), window, cx);
                self.take_failure(failure, window, cx);
            }
            Said::Opened(tab) if shown => self.browse(Ask::ShowTab(tab), window, cx),
            Said::External(url) if shown => self.ask_external_app(url, window, cx),
            // Of a tab that is no longer the one looked at.
            Said::Moved { .. } | Said::Loaded(_) | Said::Opened(_) | Said::External(_) => {}
            Said::Closed => {
                self.browser.live.stream = None;
                self.browser.live.lost = Some(told.tab);
                if shown {
                    self.browse(Ask::Turn, window, cx);
                }
            }
            Said::Lost => {
                self.browser.live.stream = None;
                self.browser.live.lost = Some(told.tab);
            }
        }
        cx.notify();
    }

    /// The page went elsewhere by itself, or renamed itself: the address, the tab and the history follow.
    fn page_moved(
        &mut self,
        place: Place,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = self.browser.shown.clone();
        if let Some(tab) = self.browser.tabs.iter_mut().find(|tab| tab.id == shown) {
            title.clone_into(&mut tab.title);
            tab.url.clone_from(&place.url);
        }
        self.visited(&place.url, title, cx);
        let elsewhere = place.url != self.browser.place.url;
        self.show_place(place, false, window, cx);
        if elsewhere {
            self.consider_sign_in(cx);
        }
    }
}

#[cfg(test)]
impl Workbench {
    pub(in crate::workbench) fn point_at_link_for_test(
        &mut self,
        link: &str,
        window: &Window,
        cx: &Context<Self>,
    ) {
        self.point_at_link(link.to_owned(), window, cx);
    }

    /// The link of the bubble and whether it has grown.
    pub(in crate::workbench) fn link_bubble_for_test(&self) -> (Option<&str>, bool) {
        (self.browser.live.link(), self.browser.live.link_expanded())
    }
}
