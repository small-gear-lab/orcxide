//! The browser view: pictures of the page that the Chromium of orcxide shows. A press on the picture is a press on
//! the page; in picking, it hands the element there to the agent of the workspace.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Overlay, Workbench};
use crate::browser::{Place, Session, profile_directory, session};
use crate::config::Config;
use crate::i18n::tr;
use crate::pages;

/// The size the page is given.
const PAGE: (u32, u32) = (900, 600);

#[derive(Default)]
pub(super) struct Browser {
    fields: Option<Fields>,
    picture: Option<PathBuf>,
    place: Place,
    picking: bool,
    busy: bool,
    said: Option<SharedString>,
    /// Where the picture is on the screen, as drawn last.
    origin: Rc<Cell<Point<Pixels>>>,
}

struct Fields {
    address: Entity<InputState>,
    typed: Entity<InputState>,
    _events: [Subscription; 2],
}

/// What is asked of the page.
enum Ask {
    Open(String),
    Look,
    Back,
    Forward,
    Press(f32, f32),
    Enter(String),
    Pick(f32, f32),
}

/// What the page is after something was asked of it.
struct Shown {
    picked: Option<String>,
    picture: PathBuf,
    place: Place,
}

/// Do what is asked, and give what was picked and a picture of the page after it.
fn ask(
    ask: Ask,
    profile: &std::path::Path,
    program: Option<&str>,
    into: &std::path::Path,
) -> Result<Shown, String> {
    let mut page: Session = if matches!(ask, Ask::Open(_)) {
        session(profile, program)?
    } else {
        let mut page = Session::connect(profile)?;
        page.attach()?;
        page
    };
    page.resize(PAGE.0, PAGE.1)?;
    let mut picked = None;
    match ask {
        Ask::Open(url) => page.navigate(&url)?,
        Ask::Look => {}
        Ask::Back => page.go(-1)?,
        Ask::Forward => page.go(1)?,
        Ask::Press(x, y) => page.press(x, y)?,
        Ask::Enter(text) => page.enter(&text)?,
        Ask::Pick(x, y) => picked = Some(page.element_at(x, y)?),
    }
    std::fs::create_dir_all(into).map_err(|error| error.to_string())?;
    let file = into.join("page.png");
    std::fs::write(&file, page.picture()?).map_err(|error| error.to_string())?;
    Ok(Shown {
        picked,
        picture: file,
        place: page.place()?,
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
                _events: [opened, entered],
            });
        }
    }

    fn browse(&mut self, what: Ask, window: &Window, cx: &mut Context<Self>) {
        if self.browser.busy {
            return;
        }
        let config = match Config::load() {
            Ok(config) => config.browser,
            Err(error) => {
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
        let doing = cx.background_spawn(async move {
            let profile = profile_directory(config.profile.as_deref())?;
            ask(what, &profile, config.program.as_deref(), &into)
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = doing.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.browser.busy = false;
                match done {
                    Ok(shown) => {
                        this.browser.picture = Some(shown.picture);
                        this.show_place(shown.place, window, cx);
                        if let Some(element) = shown.picked {
                            this.hand_element(&element, window, cx);
                        }
                    }
                    Err(problem) => this.browser.said = Some(problem.into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The address field follows the page: it is written when the page has moved, not while nothing happens to what
    /// is being typed there.
    fn show_place(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if place.url != self.browser.place.url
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

    /// Put an element of the page into the prompt of the agent of this workspace.
    fn hand_element(&mut self, element: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.browser.picking = false;
        let workspace = self.workspace();
        let found = std::iter::once(workspace.current)
            .chain(0..workspace.tabs.len())
            .find(|&at| workspace.tabs.get(at).is_some_and(|t| t.agent.is_some()))
            .and_then(|at| Some((at, self.panes.get(&workspace.tabs[at].active)?.view.clone())));
        let Some((at, view)) = found else {
            self.browser.said = Some(tr("Start an agent in this workspace first").into());
            return;
        };
        view.read(cx)
            .say(&format!("About this element of a page:\n{element}\n"));
        self.show_tab(at, window, cx);
    }

    pub(super) fn browser_view(&self, cx: &Context<Self>) -> AnyElement {
        let Some(fields) = &self.browser.fields else {
            return div().into_any_element();
        };
        let bar = self.browser_bar(fields, cx);
        let origin = self.browser.origin.clone();
        let page = self.browser.picture.clone().map(|picture| {
            let pixels = |size: u32| px(f32::from(u16::try_from(size).unwrap_or(u16::MAX)));
            div()
                .id("browser-page")
                .relative()
                .flex_none()
                .w(pixels(PAGE.0))
                .h(pixels(PAGE.1))
                .child(img(picture).size_full())
                .child(
                    canvas(
                        move |bounds, _, _| origin.set(bounds.origin),
                        |_, (), _, _| {},
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
                .on_click(cx.listener(|this, event: &ClickEvent, window, cx| {
                    let at = event.position() - this.browser.origin.get();
                    let (x, y) = (f32::from(at.x), f32::from(at.y));
                    let what = if this.browser.picking {
                        Ask::Pick(x, y)
                    } else {
                        Ask::Press(x, y)
                    };
                    this.browse(what, window, cx);
                }))
        });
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
            .child(bar)
            .child(Input::new(&fields.typed))
            .children(status.map(|said| div().text_color(cx.theme().muted_foreground).child(said)))
            .child(
                div()
                    .id("browser-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .children(page),
            )
            .into_any_element()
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
            .child(div().flex_1().child(Input::new(&fields.address)))
            .child(
                button("browser-reload", tr("Reload"), false).on_click(
                    cx.listener(|this, _, window, cx| this.browse(Ask::Look, window, cx)),
                ),
            )
            .child(
                button("browser-pick", tr("Pick an element"), self.browser.picking).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.browser.picking = !this.browser.picking;
                        cx.notify();
                    }),
                ),
            )
    }
}
