// A modifier key pressed twice, as a shortcut. Ported from Orca
//   src/shared/keybindings/modifier-double-tap-detector.ts
//   src/shared/keybindings/parser.ts (parseDoubleTapKeybinding)
// at commit ac959917b. Copyright (c) 2026 Lovecast Inc.
// Under the MIT license: licenses/orca-MIT.txt.

//! GPUI tells which modifiers are held, not which key went down or up, so a tap is a single modifier that comes
//! while none is held and goes again, with no other key between.

use std::time::{Duration, Instant};

use gpui_kit::{Context, Keystroke, Modifiers, Subscription, Window};

use super::{Workbench, shortcuts};

/// How long after the first tap is let go the second has to be pressed.
const WINDOW: Duration = Duration::from_millis(300);

/// What a key of the configuration starts with when it is a modifier pressed twice.
const PREFIX: &str = "doubletap-";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tapped {
    Shift,
    Control,
    Alt,
    Super,
}

impl Tapped {
    /// The key as the configuration writes it.
    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::Shift => "doubletap-shift",
            Self::Control => "doubletap-ctrl",
            Self::Alt => "doubletap-alt",
            Self::Super => "doubletap-super",
        }
    }

    pub(super) const fn cap(self) -> &'static str {
        match self {
            Self::Shift => "\u{21e7}",
            Self::Control => "Ctrl",
            Self::Alt => "Alt",
            Self::Super => "Super",
        }
    }

    pub(super) fn of_key(key: &str) -> Option<Self> {
        key.starts_with(PREFIX)
            .then(|| {
                [Self::Shift, Self::Control, Self::Alt, Self::Super]
                    .into_iter()
                    .find(|tapped| tapped.key() == key)
            })
            .flatten()
    }

    /// The one modifier that is held, if it is one alone.
    const fn alone(held: Modifiers) -> Option<Self> {
        if held.function {
            return None;
        }
        match (held.shift, held.control, held.alt, held.platform) {
            (true, false, false, false) => Some(Self::Shift),
            (false, true, false, false) => Some(Self::Control),
            (false, false, true, false) => Some(Self::Alt),
            (false, false, false, true) => Some(Self::Super),
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
enum State {
    #[default]
    Idle,
    Down(Tapped),
    /// Tapped once, and waiting until then for the second press.
    Armed(Tapped, Instant),
}

#[derive(Debug, Default)]
pub(super) struct Detector {
    state: State,
    held: Modifiers,
}

impl Detector {
    /// Another key was pressed: what was tapped is not part of a double tap.
    pub(super) const fn reset(&mut self) {
        self.state = State::Idle;
    }

    /// Take the modifiers that are held now; which one was just pressed twice, if one was.
    pub(super) fn held(&mut self, now: Modifiers, at: Instant) -> Option<Tapped> {
        let before = std::mem::replace(&mut self.held, now);
        if before == now {
            return None;
        }
        if !before.modified()
            && let Some(pressed) = Tapped::alone(now)
        {
            if let State::Armed(tapped, until) = self.state
                && tapped == pressed
                && at <= until
            {
                self.state = State::Idle;
                return Some(pressed);
            }
            self.state = State::Down(pressed);
            return None;
        }
        self.state = match (&self.state, Tapped::alone(before)) {
            (State::Down(down), Some(released)) if !now.modified() && *down == released => {
                State::Armed(released, at + WINDOW)
            }
            _ => State::Idle,
        };
        None
    }
}

/// Whether the keystroke is the one that GPUI makes up for a modifier that was pressed and let go by itself.
pub(super) fn modifier_alone(stroke: &Keystroke) -> bool {
    let key = stroke.key.as_str();
    !stroke.modifiers.modified()
        && matches!(key, "shift" | "control" | "alt" | "platform" | "function")
}

/// The detector of a window, and what tells it of the other keys, from the first modifier that is pressed.
#[derive(Default)]
pub(super) struct Taps {
    detector: Detector,
    keys: Option<Subscription>,
}

impl Taps {
    fn watch(cx: &mut Context<Workbench>) -> Subscription {
        let workbench = cx.weak_entity();
        cx.intercept_keystrokes(move |event, _, cx| {
            if !modifier_alone(&event.keystroke) {
                let _ = workbench.update(cx, |this, _| this.switching.taps.detector.reset());
            }
        })
    }
}

impl Workbench {
    /// Do what a modifier pressed twice is bound to, or record it.
    pub(super) fn watch_taps(
        &mut self,
        held: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = cx.background_executor().now();
        let taps = &mut self.switching.taps;
        taps.keys.get_or_insert_with(|| Taps::watch(cx));
        let Some(tapped) = taps.detector.held(held, now) else {
            return;
        };
        if self.take_recorded(tapped.key(), window, cx) {
            return;
        }
        let actions = shortcuts::tapped_actions(tapped, &self.chosen_keys());
        // Of actions that are used in different places, the one of this place.
        let here = actions
            .into_iter()
            .find(|action| window.is_action_available(action.as_ref(), cx));
        if let Some(action) = here {
            window.dispatch_action(action, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use gpui_kit::Modifiers;

    use super::{Detector, Tapped};

    #[test]
    fn a_modifier_alone_twice_within_the_window_is_a_double_tap() {
        let (shift, none) = (Modifiers::shift(), Modifiers::default());
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let mut detector = Detector::default();
        let mut tap = |held, ms| detector.held(held, after(ms));
        assert_eq!(tap(shift, 0), None);
        assert_eq!(tap(none, 50), None);
        assert_eq!(tap(shift, 300), Some(Tapped::Shift));
        // The one after it starts anew.
        assert_eq!(tap(none, 310), None);
        assert_eq!(tap(shift, 320), None);
        assert_eq!(tap(none, 330), None);
        // Too late.
        assert_eq!(tap(shift, 700), None);
        assert_eq!(tap(none, 710), None);
        // Another modifier with it breaks it.
        let both = Modifiers {
            shift: true,
            control: true,
            ..Modifiers::default()
        };
        assert_eq!(tap(shift, 720), Some(Tapped::Shift));
        assert_eq!(tap(both, 730), None);
        assert_eq!(tap(shift, 740), None);
        assert_eq!(tap(none, 750), None);
        assert_eq!(tap(shift, 760), None);
    }

    #[test]
    fn another_key_between_the_taps_breaks_them() {
        let (ctrl, none) = (Modifiers::control(), Modifiers::default());
        let now = Instant::now();
        let mut detector = Detector::default();
        assert_eq!(detector.held(ctrl, now), None);
        detector.reset();
        assert_eq!(detector.held(none, now), None);
        assert_eq!(detector.held(ctrl, now), None);
        assert_eq!(Tapped::of_key("doubletap-ctrl"), Some(Tapped::Control));
        assert_eq!(Tapped::of_key("doubletap-x"), None);
        assert_eq!(Tapped::of_key("ctrl-k"), None);
    }
}
