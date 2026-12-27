// How long the pointer rests before a card shows, how it stays while the pointer goes to it and what puts it away
// follow Orca (https://github.com/stablyai/orca), commit 544803b9c:
//   src/renderer/src/components/activity/thread-preview/activity-thread-hover-card-intent.ts
//   src/renderer/src/components/activity/thread-preview/activity-thread-hover-card-root.tsx
//   src/renderer/src/components/ui/hover-card.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A card beside what the pointer rests on, such as who a bot is beside its row.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::ThemeStyled as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// The pointer must rest this long before a card opens.
pub(super) const REST: Duration = Duration::from_millis(550);
/// Right after a card was showing, a short rest is enough.
const WARM_REST: Duration = Duration::from_millis(120);
const WARM_FOR: Duration = Duration::from_millis(400);
/// How long a card stays once the pointer left it and what it is of.
const CLOSE: Duration = Duration::from_millis(120);
/// Between the card and what it is of.
const GAP: Pixels = px(8.);

/// What the cards of the window share.
#[derive(Default)]
struct Shown {
    /// When a card was put away last.
    closed: Option<Instant>,
    /// The card above its trigger that is open: the pointer goes on to the next without resting.
    above: Option<WeakEntity<State>>,
}

impl Global for Shown {}

/// Where the card lies.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum CardSide {
    /// To the right, their tops level.
    #[default]
    Right,
    /// Above, centered.
    Top,
}

/// Where the pointer is.
#[derive(Default)]
struct Over {
    trigger: bool,
    card: bool,
}

#[derive(Default)]
struct State {
    open: bool,
    /// A press put it away: it stays away until the pointer leaves.
    blocked: bool,
    over: Over,
    opening: Option<Task<()>>,
    closing: Option<Task<()>>,
    at: Point<Pixels>,
    bounds: Bounds<Pixels>,
    side: CardSide,
}

impl State {
    fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.open != open {
            self.open = open;
            let now = cx.background_executor().now();
            let this = cx.weak_entity();
            let side = self.side;
            let shown = cx.default_global::<Shown>();
            if !open {
                shown.closed = Some(now);
            } else if side == CardSide::Top {
                shown.above = Some(this);
            }
            cx.notify();
        }
    }

    /// The pointer moved over the trigger: the card opens once it rests.
    fn rest(&mut self, at: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        self.over.trigger = true;
        self.closing = None;
        // A row that slides under a still pointer is not looked at.
        if self.open || self.blocked || (self.at == at && self.opening.is_some()) {
            return;
        }
        self.at = at;
        let now = cx.background_executor().now();
        let shown = cx.try_global::<Shown>();
        let warm = shown
            .and_then(|shown| shown.closed)
            .is_some_and(|closed| now.saturating_duration_since(closed) < WARM_FOR);
        let above = shown.filter(|_| self.side == CardSide::Top);
        let other = above
            .and_then(|shown| shown.above.as_ref()?.upgrade())
            .filter(|other| *other != cx.entity() && other.read(cx).open);
        let rest = if other.is_some() {
            Duration::ZERO
        } else if warm {
            WARM_REST
        } else {
            REST
        };
        if let Some(other) = other {
            other.update(cx, |other, cx| {
                other.opening = None;
                other.set_open(false, cx);
            });
        }
        self.opening = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(rest).await;
            let _ = this.update(cx, |this, cx| {
                this.opening = None;
                if this.over.trigger && !this.blocked {
                    this.set_open(true, cx);
                }
            });
        }));
    }

    fn left(&mut self, window: &Window, cx: &Context<Self>) {
        self.opening = None;
        if !self.open {
            return;
        }
        self.closing = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(CLOSE).await;
            let _ = this.update(cx, |this, cx| {
                if !this.over.trigger && !this.over.card {
                    this.set_open(false, cx);
                }
            });
        }));
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.blocked = true;
        self.opening = None;
        self.closing = None;
        self.over.card = false;
        self.set_open(false, cx);
    }
}

type Content = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// `trigger`, with a card beside it while the pointer rests on it.
#[derive(IntoElement)]
pub(super) struct RestCard {
    id: ElementId,
    side: CardSide,
    trigger: AnyElement,
    content: Content,
}

impl RestCard {
    pub(super) fn new(
        id: impl Into<ElementId>,
        trigger: impl IntoElement,
        content: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            side: CardSide::Right,
            trigger: trigger.into_any_element(),
            content: Rc::new(content),
        }
    }

    /// Lay the card above a trigger that is only as wide as it is, rather than to the right of a row.
    pub(super) const fn above(mut self) -> Self {
        self.side = CardSide::Top;
        self
    }
}

/// The card at `at`, over what is beside it.
fn card(
    state: Entity<State>,
    at: Point<Pixels>,
    anchor: Anchor,
    content: AnyElement,
    cx: &App,
) -> Deferred {
    let card = div()
        .id("rest-card")
        .popover_style(cx)
        .w(px(360.))
        .max_h(px(448.))
        .overflow_y_scroll()
        .p_3()
        .text_xs()
        .occlude()
        // What is pressed or scrolled in the card is not a press on what it is of.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .on_hover(move |over, window, cx| {
            let over = *over;
            state.update(cx, |state, cx| {
                state.over.card = over;
                if over {
                    state.closing = None;
                } else {
                    state.left(window, cx);
                }
            });
        })
        .child(content);
    deferred(
        anchored()
            .position(at)
            .anchor(anchor)
            .snap_to_window_with_margin(GAP)
            .child(card),
    )
    .with_priority(1)
}

/// `trigger` in an element that follows the pointer on it.
fn watched(id: ElementId, state: &Entity<State>, trigger: AnyElement, full: bool) -> Stateful<Div> {
    let measured = state.clone();
    let (moved, hovered, pressed) = (state.clone(), state.clone(), state.clone());
    let (right_pressed, scrolled) = (state.clone(), state.clone());
    div()
        .id(id)
        .relative()
        .flex_none()
        .when(full, Styled::w_full)
        .child(trigger)
        .child(
            canvas(
                move |bounds, _, cx| {
                    measured.update(cx, |state, _| state.bounds = bounds);
                },
                |_, (), _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .on_mouse_move(move |event, window, cx| {
            let at = event.position;
            let held = event.pressed_button.is_some();
            moved.update(cx, |state, cx| {
                if held {
                    state.dismiss(cx);
                } else {
                    state.rest(at, window, cx);
                }
            });
        })
        .on_hover(move |over, window, cx| {
            let over = *over;
            hovered.update(cx, |state, cx| {
                state.over.trigger = over;
                if !over {
                    state.blocked = false;
                    state.left(window, cx);
                }
            });
        })
        .capture_any_mouse_down(move |_, _, cx| {
            pressed.update(cx, |state, cx| {
                if state.over.trigger {
                    state.dismiss(cx);
                }
            });
        })
        .on_mouse_down(MouseButton::Right, move |_, _, cx| {
            right_pressed.update(cx, State::dismiss);
        })
        .on_scroll(move |_, _, cx| {
            scrolled.update(cx, State::dismiss);
        })
}

impl RenderOnce for RestCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| State::default());
        let (open, bounds) = {
            let state = state.read(cx);
            (state.open, state.bounds)
        };
        let side = self.side;
        state.update(cx, |state, _| state.side = side);
        let full = side == CardSide::Right;
        let trigger = watched(self.id, &state, self.trigger, full);
        if !open {
            return trigger;
        }
        let (at, anchor) = match side {
            CardSide::Right => (point(bounds.right() + GAP, bounds.top()), Anchor::TopLeft),
            CardSide::Top => (
                point(bounds.center().x, bounds.top() - GAP),
                Anchor::BottomCenter,
            ),
        };
        let content = (self.content)(window, cx);
        trigger.child(card(state, at, anchor, content, cx))
    }
}
