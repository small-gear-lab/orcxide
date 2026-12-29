// The faces of the bots on the heading of a folded section follow Orca (https://github.com/stablyai/orca), commit
// 544803b9c:
//   src/renderer/src/components/bots/sidebar/rows/BotCollapsedPreview.tsx
//   src/renderer/src/components/bots/sidebar/rows/use-bot-preview-scroll.ts
//   src/renderer/src/components/bots/sidebar/rows/bot-preview-indicators.tsx
//   src/shared/bots/sidebar/bot-collapsed-preview.ts (the order of the faces and what marks them)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! All bots on the heading of a folded section, those that need the owner first: a strip that scrolls, each face with
//! the card and the menu of its bot.

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::Bot;

use super::Workbench;
use super::rest_card::RestCard;
use super::sidebar::avatar_of;
use crate::i18n::{tr, trf};
use crate::status::Status;

/// The width of a face with its ring, and from one face to the next.
const FACE: Pixels = px(22.);
const STEP: f32 = 24.;
const INSET: f32 = 4.;
/// The width of the buttons that page through the faces.
const EDGE: f32 = 12.;
const HEIGHT: Pixels = px(28.);

/// What marks a face, the most urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Signal {
    NeedsYou,
    Unread,
    Working,
    Quiet,
}

/// `picture` with a dot of `color` at its lower corner.
// The pictures of the rows of bots and group chats in the palette are ported from Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/bots/sidebar/bot-palette-line.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
pub(super) fn with_dot(picture: Div, color: Option<Hsla>, cx: &App) -> AnyElement {
    let dot = color.map(|color| {
        div()
            .absolute()
            .right(px(-3.))
            .bottom(px(-3.))
            .size_2()
            .rounded_full()
            .border_1()
            .border_color(cx.theme().popover)
            .bg(color)
    });
    div()
        .relative()
        .flex_none()
        .child(picture)
        .children(dot)
        .into_any_element()
}

/// Where the strip is scrolled to, and what it showed last.
#[derive(Default)]
pub(super) struct Strip {
    scroll: ScrollHandle,
    /// The bot shown when the strip last made it visible.
    revealed: std::cell::RefCell<Option<String>>,
    /// How far the faces could be scrolled when they were last drawn.
    reach: std::rc::Rc<std::cell::Cell<Pixels>>,
}

/// How many faces are not wholly shown before and after, for `count` faces in a strip `width` wide that is scrolled
/// `left` of `reach`.
fn hidden(count: usize, width: f32, left: f32, reach: f32) -> (usize, usize) {
    if reach <= 0. {
        return (0, 0);
    }
    let left = left.clamp(0., reach);
    let start = left + if left > 0. { EDGE } else { INSET };
    let end = left + width - if left < reach { EDGE } else { 0. };
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let whole = |at: f32| at.max(0.) as usize;
    let before = whole(((start - INSET) / STEP).ceil()).min(count);
    let after = count.saturating_sub(whole(((end - INSET) / STEP).floor()));
    (before, after)
}

impl Workbench {
    /// The signal of a bot's face.
    fn face_signal(&self, bot: &Bot) -> Signal {
        let facts = self.facts_for(&bot.folder);
        let status = self.agent_status(&bot.home);
        if !facts.paused && (facts.needing() > 0 || status == Some(Status::Waiting)) {
            Signal::NeedsYou
        } else if self.is_unread(&bot.home) {
            Signal::Unread
        } else if !facts.paused
            && (facts.replying.is_some()
                || facts.working_workers > 0
                || status == Some(Status::Working))
        {
            Signal::Working
        } else {
            Signal::Quiet
        }
    }

    /// The picture before a bot in the palette, with a dot on it while it works or asks for something.
    pub(super) fn palette_face(&self, folder: &str, cx: &App) -> Option<AnyElement> {
        let bot = self.bot_in(folder)?;
        let color = match self.face_signal(bot) {
            Signal::NeedsYou => Some(cx.theme().warning),
            Signal::Working => Some(cx.theme().primary),
            Signal::Unread | Signal::Quiet => None,
        };
        Some(with_dot(avatar_of(bot, px(16.)).text_xs(), color, cx))
    }

    /// The faces of the bots on the heading of the folded section.
    pub(super) fn bot_faces(&self, cx: &Context<Self>) -> Div {
        let mut bots: Vec<(Signal, &Bot)> = self
            .bots
            .list
            .iter()
            .map(|bot| (self.face_signal(bot), bot))
            .collect();
        // Ties keep the order of the list.
        bots.sort_by_key(|(signal, _)| *signal);
        let strip = &self.bots.strip;
        let shown = self.workspace().path.as_ref();
        let current = bots.iter().position(|(_, bot)| Some(&bot.home) == shown);
        let folder = current.map(|at| bots[at].1.folder.clone());
        if *strip.revealed.borrow() != folder {
            *strip.revealed.borrow_mut() = folder;
            if let Some(at) = current {
                // The first item is the room before the faces.
                strip.scroll.scroll_to_item(at + 1);
            }
        }
        let scroll = strip.scroll.clone();
        let reach = f32::from(scroll.max_offset().x);
        let width = f32::from(scroll.bounds().size.width);
        let left = -f32::from(scroll.offset().x);
        let (before, after) = hidden(bots.len(), width, left, reach);
        let needing = bots
            .iter()
            .filter(|(signal, _)| *signal == Signal::NeedsYou)
            .count();
        let faces = bots.iter().map(|(signal, bot)| {
            let is_current = Some(&bot.home) == shown;
            Self::face(bot, *signal, is_current, cx)
        });
        let measured = strip.reach.clone();
        let (measuring, workbench) = (scroll.clone(), cx.weak_entity());
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h(HEIGHT)
            .child(
                div()
                    .id("face-strip")
                    .flex()
                    .items_center()
                    .size_full()
                    .overflow_x_scroll()
                    .track_scroll(&scroll)
                    // The faces are centered while they all fit.
                    .child(div().flex_1())
                    .children(faces)
                    .child(div().flex_1()),
            )
            // The first drawing does not know yet whether they fit.
            .child(
                canvas(
                    move |_, window, cx| {
                        let now = measuring.max_offset().x;
                        if measured.replace(now) != now {
                            window.defer(cx, move |_, cx| {
                                let _ = workbench.update(cx, |_, cx| cx.notify());
                            });
                        }
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .size_0(),
            )
            .children((before > 0).then(|| {
                let signal = bots.first().map(|(signal, _)| *signal);
                self.face_edge(true, before, needing.min(before), signal, cx)
            }))
            .children((after > 0).then(|| {
                let signal = bots.get(bots.len() - after).map(|(signal, _)| *signal);
                let needing = needing.saturating_sub(bots.len() - after);
                self.face_edge(false, after, needing, signal, cx)
            }))
    }

    /// The face of a bot: a click opens it, resting on it shows its card, a right click its menu.
    fn face(bot: &Bot, signal: Signal, current: bool, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let folder = bot.folder.clone();
        let selector = format!("face-{folder}");
        let ring = match signal {
            Signal::NeedsYou => theme.warning,
            _ if current => theme.sidebar_foreground,
            _ => theme.transparent,
        };
        let (opened, menu_of) = (folder.clone(), folder.clone());
        let workbench = cx.weak_entity();
        let face = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size(FACE)
            .rounded_full()
            .border_1()
            .border_color(ring)
            .cursor_pointer()
            .child(avatar_of(bot, px(20.)).rounded_full().overflow_hidden())
            .when(signal == Signal::Working, |face| {
                let ring = format!("face-working-{folder}");
                face.child(
                    div()
                        .debug_selector(move || ring)
                        .absolute()
                        .top(px(-1.))
                        .left(px(-1.))
                        .child(Spinner::new().with_size(FACE).color(theme.primary)),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_bot_row(&opened, window, cx);
            }))
            .context_menu(move |menu, window, cx| {
                Self::bot_menu(&workbench, &menu_of, menu, window, cx)
            });
        let card = SharedString::from(format!("face-card-{folder}"));
        div()
            .flex()
            .flex_none()
            .justify_center()
            .w(px(STEP))
            .child(RestCard::new(card, face, Self::bot_hover_of(&folder, cx)).above())
            .into_any_element()
    }

    /// The button at an end of the strip that pages to the faces hidden there.
    fn face_edge(
        &self,
        back: bool,
        count: usize,
        needing: usize,
        signal: Option<Signal>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let words = if back {
            "Scroll left · {} hidden"
        } else {
            "Scroll right · {} hidden"
        };
        let mut said = trf(words, &[&count.to_string()]);
        let hint = match (needing, signal) {
            (1, _) => Some(tr("1 needs you").to_owned()),
            (2.., _) => Some(trf("{} need you", &[&needing.to_string()])),
            (_, Some(Signal::Unread)) => Some(tr("Unread").to_owned()),
            (_, Some(Signal::Working)) => Some(tr("Working").to_owned()),
            _ => None,
        };
        if let Some(hint) = hint {
            said = format!("{said} · {hint}");
        }
        let said = SharedString::from(said);
        let name = if back { "faces-back" } else { "faces-on" };
        let chevron = if back {
            IconName::ChevronLeft
        } else {
            IconName::ChevronRight
        };
        let scroll = self.bots.strip.scroll.clone();
        div()
            .id(name)
            .debug_selector(move || format!("{name}-{count}"))
            .absolute()
            .top_0()
            .bottom_0()
            .map(|edge| if back { edge.left_0() } else { edge.right_0() })
            .w(px(EDGE))
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.sidebar)
            .cursor_pointer()
            .occlude()
            .child(Icon::new(chevron).size(px(10.)))
            .when(signal == Some(Signal::Working), |edge| {
                edge.child(
                    div().absolute().right_0().bottom_0().child(
                        Icon::new(IconName::CircleDashed)
                            .size(px(10.))
                            .text_color(theme.primary),
                    ),
                )
            })
            .tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                let width = f32::from(scroll.bounds().size.width);
                let reach = f32::from(scroll.max_offset().x);
                let page = ((width / STEP).floor() - 1.).max(1.) * STEP;
                let left = -f32::from(scroll.offset().x) + if back { -page } else { page };
                scroll.set_offset(point(px(-left.clamp(0., reach)), px(0.)));
                cx.notify();
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::hidden;

    #[test]
    fn the_faces_that_are_not_wholly_shown_are_counted_at_each_end() {
        // Ten faces take 244: they fit.
        assert_eq!(hidden(10, 244., 0., 0.), (0, 0));
        // In 100, at the start, three are clear of the button at the end.
        assert_eq!(hidden(10, 100., 0., 144.), (0, 7));
        // At the end.
        assert_eq!(hidden(10, 100., 144., 144.), (7, 0));
        // Between.
        assert_eq!(hidden(10, 100., 48., 144.), (3, 5));
    }
}
