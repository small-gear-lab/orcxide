//! The browser view: pictures of the page that the Chromium of orcxide shows. A press on the picture is a press on
//! the page; in picking or annotating, it takes the element there for the agent of the workspace.

use std::cell::Cell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::annotate::Annotations;
use super::design::Grabbed;
use super::{Overlay, Workbench};
use crate::browser::{BrowserTab, Key, Place, Session, profile_directory, session};
use crate::config::Config;
use crate::design::Picked;
use crate::i18n::tr;
use crate::pages;

/// The size of the page before the view has been drawn once.
const PAGE: (u32, u32) = (900, 600);

/// The key context of the page: there Tab is the page's.
const CONTEXT: &str = "BrowserPage";

// The derives that `actions!` writes are not ours to change.
#[allow(clippy::derive_partial_eq_without_eq)]
mod keys {
    gpui_kit::actions!(browser, [PageTab, PageBackTab]);
}
use keys::{PageBackTab, PageTab};

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("tab", PageTab, Some(CONTEXT)),
        KeyBinding::new("shift-tab", PageBackTab, Some(CONTEXT)),
    ]);
}

/// The key as the page is told it. None for what the page is not given.
fn page_key(stroke: &Keystroke) -> Option<Key> {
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

#[derive(Default)]
pub(super) struct Browser {
    fields: Option<Fields>,
    /// The picture of the page, and the size it was taken at.
    picture: Option<(PathBuf, (u32, u32))>,
    /// What is asked of the page and not done yet, in order.
    waiting: VecDeque<Ask>,
    place: Place,
    /// The tabs of the browser, in the order they are shown in, and the one that is shown.
    tabs: Vec<BrowserTab>,
    pub(super) shown: String,
    pub(super) picking: bool,
    /// The element that was picked, while nothing has been done with it.
    pub(super) grabbed: Option<Grabbed>,
    pub(super) annotations: Annotations,
    busy: bool,
    pub(super) said: Option<SharedString>,
    /// Where the page is on the screen, as drawn last: the picture is at its top left.
    area: Rc<Cell<Bounds<Pixels>>>,
}

struct Fields {
    address: Entity<InputState>,
    typed: Entity<InputState>,
    /// Has the keyboard when the page is typed into.
    page: FocusHandle,
    _events: [Subscription; 2],
}

/// What is asked of the page.
#[derive(Debug, PartialEq)]
enum Ask {
    Open(String),
    Look,
    Back,
    Forward,
    NewTab,
    ShowTab(String),
    /// Close a tab; `next` is shown if it was the one shown.
    CloseTab {
        id: String,
        next: Option<String>,
    },
    Press(f32, f32),
    Scroll {
        at: (f32, f32),
        by: (f32, f32),
    },
    Key(Key),
    /// Put a text into the page at once.
    Insert(String),
    Enter(String),
    Pick(f32, f32),
}

/// Put `what` after what waits. The turns of a wheel that wait are one turn, where the last of them was.
fn queue(waiting: &mut VecDeque<Ask>, what: Ask) {
    match (waiting.back_mut(), what) {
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
    picked: Option<(Picked, Option<Vec<u8>>)>,
    picture: PathBuf,
    size: (u32, u32),
    place: Place,
    tabs: Vec<BrowserTab>,
    current: String,
}

/// Give the tab that was turned to its size, and bring it to the front: one behind draws no picture.
fn make_ready(page: &mut Session, size: (u32, u32)) -> Result<(), String> {
    page.resize(size.0, size.1)?;
    page.call("Page.bringToFront", &serde_json::json!({}))
        .map(drop)
}

/// Do what is asked, in order, and give what was picked and a picture of the page after it.
fn ask(
    asked: Vec<Ask>,
    size: (u32, u32),
    profile: &std::path::Path,
    program: Option<&str>,
    into: &std::path::Path,
) -> Result<Shown, String> {
    let starts = |ask: &Ask| matches!(ask, Ask::Open(_) | Ask::NewTab);
    let mut page: Session = if asked.iter().any(starts) {
        session(profile, program)?
    } else {
        let mut page = Session::connect(profile)?;
        page.attach()?;
        page
    };
    make_ready(&mut page, size)?;
    let before = page.pages()?;
    let mut picked = None;
    let mut moved = false;
    for ask in asked {
        match ask {
            Ask::Open(url) => page.navigate(&url)?,
            Ask::Look => {}
            Ask::Back => page.go(-1)?,
            Ask::Forward => page.go(1)?,
            Ask::NewTab => {
                page.open_page()?;
                make_ready(&mut page, size)?;
            }
            Ask::ShowTab(id) => {
                page.show(&id)?;
                make_ready(&mut page, size)?;
            }
            Ask::CloseTab { id, next } => {
                page.close_page(&id, next.as_deref())?;
                make_ready(&mut page, size)?;
            }
            Ask::Press(x, y) => page.press(x, y)?,
            Ask::Scroll { at, by } => {
                page.scroll(at.0, at.1, by.0, by.1)?;
                moved = true;
            }
            Ask::Key(key) => {
                page.key(&key)?;
                moved = true;
            }
            Ask::Insert(text) => {
                page.insert(&text)?;
                moved = true;
            }
            Ask::Enter(text) => page.enter(&text)?,
            Ask::Pick(x, y) => {
                let element = page.element_at(x, y)?;
                let picture = page.element_picture(&element);
                picked = Some((element, picture));
            }
        }
    }
    // A wheel scrolls smoothly and a key may open a page: the picture is taken where that ends.
    if moved {
        page.settle()?;
    }
    // The page may have opened a tab, which is then the one to look at, or closed its own.
    let mut tabs = page.pages()?;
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
    if to.is_some() || closed {
        make_ready(&mut page, size)?;
        page.wait_for_the_page()?;
        tabs = page.pages()?;
    }
    std::fs::create_dir_all(into).map_err(|error| error.to_string())?;
    let file = into.join("page.png");
    std::fs::write(&file, page.picture()?).map_err(|error| error.to_string())?;
    Ok(Shown {
        picked,
        picture: file,
        size,
        place: page.place()?,
        current: page.shown(),
        tabs,
    })
}

impl Workbench {
    pub(super) fn toggle_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_overlay(Overlay::Browser);
        self.cleanup = None;
        self.focus_active(window, cx);
        if self.overlay != Some(Overlay::Browser) {
            return;
        }
        if self.browser.fields.is_none() {
            let mut field =
                |placeholder: &'static str,
                 then: fn(&mut Self, String, &Window, &mut Context<Self>)| {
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
                let url = url.trim().to_owned();
                let url = if url.contains(':') {
                    url
                } else {
                    format!("https://{url}")
                };
                this.browse(Ask::Open(url), window, cx);
            });
            let (typed, entered) = field(
                tr("Type into the page, then Enter"),
                |this, text, window, cx| {
                    this.browse(Ask::Enter(text), window, cx);
                },
            );
            address.update(cx, |input, cx| input.focus(window, cx));
            self.browser.fields = Some(Fields {
                address,
                typed,
                page: cx.focus_handle(),
                _events: [opened, entered],
            });
        }
    }

    /// Ask something of the page, after what was asked before.
    fn browse(&mut self, what: Ask, window: &Window, cx: &mut Context<Self>) {
        queue(&mut self.browser.waiting, what);
        self.do_waiting(window, cx);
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

    fn do_waiting(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.browser.busy || self.browser.waiting.is_empty() {
            return;
        }
        let config = match Config::load() {
            Ok(config) => config.browser,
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
        self.browser.busy = true;
        self.browser.said = None;
        cx.notify();
        let size = self.page_size();
        let asked = self.browser.waiting.drain(..).collect();
        let doing = cx.background_spawn(async move {
            let profile = profile_directory(config.profile.as_deref())?;
            ask(asked, size, &profile, config.program.as_deref(), &into)
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = doing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.browser.busy = false;
                match done {
                    Ok(shown) => {
                        this.browser.picture = Some((shown.picture, shown.size));
                        this.browser.tabs = in_order(&this.browser.tabs, shown.tabs);
                        let other = this.browser.shown != shown.current;
                        this.browser.shown = shown.current;
                        this.show_place(shown.place, other, window, cx);
                        if let Some((element, picture)) = shown.picked {
                            if this.browser.annotations.on {
                                this.open_card(element, None, window, cx);
                            } else {
                                this.browser.grabbed = Some(Grabbed::new(element, picture));
                            }
                        }
                    }
                    Err(problem) => {
                        // What was asked after it was asked of a page that is not as was seen.
                        this.browser.waiting.clear();
                        this.browser.said = Some(problem.into());
                    }
                }
                this.do_waiting(window, cx);
                cx.notify();
            });
        })
        .detach();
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
        if (other || place.url != self.browser.place.url)
            && let Some(fields) = &self.browser.fields
        {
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

    pub(super) fn browser_view(&self, cx: &Context<Self>) -> AnyElement {
        let Some(fields) = &self.browser.fields else {
            return div().into_any_element();
        };
        let bar = self.browser_bar(fields, cx);
        let status = if self.browser.busy {
            Some(SharedString::from(tr("Loading…")))
        } else {
            self.browser.said.clone()
        };
        div()
            .id("browser")
            .track_focus(&self.overlay_focus)
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .child(self.browser_tabs(cx))
            .child(bar)
            .child(Input::new(&fields.typed))
            // What lies over the page is beside it, not in it: the page takes every key pressed in it.
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(self.browser_page(&fields.page, status, cx))
                    .children(
                        self.browser
                            .grabbed
                            .as_ref()
                            .map(|grabbed| Self::grab_menu(grabbed, cx)),
                    )
                    .children(self.annotations_over_page(cx)),
            )
            .into_any_element()
    }

    /// Open an empty tab, with the keyboard in the address.
    /// Show the browser with a page more; the first one comes with showing it.
    pub(super) fn open_browser_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let had = self.browser.fields.is_some();
        if self.overlay != Some(Overlay::Browser) {
            self.toggle_browser(window, cx);
        }
        if had {
            self.new_tab(window, cx);
        }
    }

    fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(fields) = &self.browser.fields {
            fields
                .address
                .update(cx, |input, cx| input.focus(window, cx));
        }
        self.browse(Ask::NewTab, window, cx);
    }

    fn close_browser_tab(&mut self, id: String, window: &Window, cx: &mut Context<Self>) {
        let tabs = &self.browser.tabs;
        let next = tabs.iter().position(|tab| tab.id == id).and_then(|at| {
            let beside = tabs.get(at + 1).or_else(|| tabs.get(at.checked_sub(1)?));
            beside.map(|tab| tab.id.clone())
        });
        self.browse(Ask::CloseTab { id, next }, window, cx);
    }

    /// The row of the tabs, and the button that opens one.
    fn browser_tabs(&self, cx: &Context<Self>) -> Div {
        let tabs = self.browser.tabs.iter().enumerate().map(|(at, tab)| {
            let (show, close) = (tab.id.clone(), tab.id.clone());
            div()
                .id(("browser-tab", at))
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
                .child(div().max_w(px(180.)).truncate().child(tab_title(tab)))
                .child(
                    div()
                        .id(("browser-tab-close", at))
                        .child("×")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_browser_tab(close.clone(), window, cx);
                        })),
                )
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
        if self.browser.picture.is_none() {
            return;
        }
        let held = stroke.modifiers;
        // While an element is picked, its keys are those of Orca's menu.
        if self.browser.grabbed.is_some() && !held.control && !held.alt {
            match stroke.key.as_str() {
                "c" => self.copy_contents(cx),
                "s" => self.copy_picture(cx),
                "escape" => self.drop_grab(cx),
                _ => return,
            }
            return cx.stop_propagation();
        }
        let what = match stroke.key.as_str() {
            "left" if held.alt => Ask::Back,
            "right" if held.alt => Ask::Forward,
            "l" if held.control && !held.shift && !held.alt => {
                if let Some(fields) = &self.browser.fields {
                    fields.address.update(cx, |input, cx| {
                        input.focus(window, cx);
                        input.select_all(window, cx);
                    });
                }
                return cx.stop_propagation();
            }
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
            _ => match page_key(stroke) {
                Some(key) => Ask::Key(key),
                None => return,
            },
        };
        cx.stop_propagation();
        self.browse(what, window, cx);
    }

    /// The picture of the page, in the room that gives the page its size.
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
        let page = self.browser.picture.clone().map(|(picture, size)| {
            let pixels = |size: u32| px(f32::from(u16::try_from(size).unwrap_or(u16::MAX)));
            img(picture)
                .absolute()
                .top_0()
                .left_0()
                .w(pixels(size.0))
                .h(pixels(size.1))
        });
        // Where on the page a point of the window is.
        let on_page = |this: &Self, at: Point<Pixels>| {
            let at = at - this.browser.area.get().origin;
            (f32::from(at.x), f32::from(at.y))
        };
        div()
            .id("browser-page")
            .debug_selector(|| "browser-page".to_owned())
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
                let (x, y) = on_page(this, event.position());
                let what = if this.browser.picking || this.browser.annotations.on {
                    Ask::Pick(x, y)
                } else {
                    Ask::Press(x, y)
                };
                this.browse(what, window, cx);
            }))
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                cx.stop_propagation();
                if this.browser.picture.is_none() {
                    return;
                }
                // The window says where the content goes; the page is told where the view goes.
                let delta = event.delta.pixel_delta(LINE);
                let what = Ask::Scroll {
                    at: on_page(this, event.position),
                    by: (-f32::from(delta.x), -f32::from(delta.y)),
                };
                this.browse(what, window, cx);
            }))
    }

    /// The buttons and the address over the page.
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
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.))
                    .child(Input::new(&fields.address)),
            )
            .child(
                button("browser-reload", tr("Reload"), false).on_click(
                    cx.listener(|this, _, window, cx| this.browse(Ask::Look, window, cx)),
                ),
            )
            .child(
                button(
                    "browser-annotate",
                    tr("Annotate"),
                    self.browser.annotations.on,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_annotating(cx))),
            )
            .child(
                button("browser-pick", tr("Pick an element"), self.browser.picking).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.browser.picking = !this.browser.picking;
                        this.browser.annotations.on = false;
                        this.browser.annotations.card = None;
                        this.drop_grab(cx);
                    }),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use gpui_kit::Keystroke;

    use super::{Ask, in_order, page_key, queue, tab_title};
    use crate::browser::{BrowserTab, Key};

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
            Ask::Press(3., 3.),
            turn(4., -40.),
        ] {
            queue(&mut waiting, what);
        }
        assert_eq!(
            Vec::from(waiting),
            [turn(2., 80.), Ask::Press(3., 3.), turn(4., -40.)]
        );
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
}
