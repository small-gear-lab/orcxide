//! The page that moves in the view: which tab is streamed, and what of it is shown.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::*;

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
            events: async_channel::unbounded(),
        }
    }
}

impl Page {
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

impl Workbench {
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
        self.browser.live.started += 1;
        let id = self.browser.live.started;
        let live = Live::start(
            profile,
            tab,
            id,
            self.browser.listening.open.clone(),
            self.browser.live.events.0.clone(),
        );
        self.browser.live.stream = Some(Stream {
            live,
            tab: tab.clone(),
            profile: profile.clone(),
            id,
        });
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
            Said::Moved { place, title } if shown => self.page_moved(place, &title, window, cx),
            Said::Loaded(failure) if shown => self.take_failure(failure, window, cx),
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
