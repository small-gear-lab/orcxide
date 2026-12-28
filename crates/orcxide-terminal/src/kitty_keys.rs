//! The bytes that keys send to a program that asked for the keyboard protocol of kitty
//! (<https://sw.kovidgoyal.net/kitty/keyboard-protocol/>).

use crate::keys::{Modifiers, encode_key};

/// What a program asked of the keys.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
// Each is a mode of its own.
#[allow(clippy::struct_excessive_bools)]
pub struct Keyboard {
    /// The arrow keys send other bytes.
    pub application_cursor: bool,
    /// The modes of kitty's protocol.
    pub disambiguate: bool,
    pub event_types: bool,
    pub alternate_keys: bool,
    pub all_as_escapes: bool,
    pub associated_text: bool,
}

/// What happens to a key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Stroke {
    #[default]
    Press,
    /// It is held down, and comes again.
    Repeat,
    Release,
}

/// A modifier that is pressed or let go alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Shift,
    Control,
    Alt,
    Super,
}

/// What a modifier alone sends.
///
/// Only a program that asked for every key as a sequence is told; `held` and `super_held` are
/// what is held after it. The keys of the left side are named, as the window does not tell the sides apart.
#[must_use]
pub fn encode_modifier(
    modifier: Modifier,
    pressed: bool,
    held: Modifiers,
    super_held: bool,
    keyboard: Keyboard,
) -> Option<Vec<u8>> {
    if !keyboard.all_as_escapes || (!pressed && !keyboard.event_types) {
        return None;
    }
    let code = match modifier {
        Modifier::Shift => 57441,
        Modifier::Control => 57442,
        Modifier::Alt => 57443,
        Modifier::Super => 57444,
    };
    let held = 1
        + u8::from(held.shift)
        + 2 * u8::from(held.alt)
        + 4 * u8::from(held.control)
        + 8 * u8::from(super_held);
    let sequence = if !pressed {
        format!("\x1b[{code};{held}:3u")
    } else if held > 1 {
        format!("\x1b[{code};{held}u")
    } else {
        format!("\x1b[{code}u")
    };
    Some(sequence.into_bytes())
}

/// What a key sends: the sequence of the key itself, and nothing for one that only produces text.
#[must_use]
pub fn encode_stroke(
    key: &str,
    modifiers: Modifiers,
    keyboard: Keyboard,
    stroke: Stroke,
) -> Option<Vec<u8>> {
    let kitty = keyboard.disambiguate || keyboard.event_types || keyboard.all_as_escapes;
    // A release is told only to whoever asked for it.
    if stroke == Stroke::Release && !keyboard.event_types {
        return None;
    }
    let legacy = || encode_key(key, modifiers, keyboard.application_cursor);
    if !kitty {
        return legacy();
    }
    let held = 1
        + u8::from(modifiers.shift)
        + 2 * u8::from(modifiers.alt)
        + 4 * u8::from(modifiers.control);
    let event = match stroke {
        _ if !keyboard.event_types => None,
        Stroke::Press => None,
        Stroke::Repeat => Some(2),
        Stroke::Release => Some(3),
    };
    // `modifiers:event`, or nothing when there is neither.
    let middle = event.map_or_else(
        || (held > 1).then(|| held.to_string()),
        |event| Some(format!("{held}:{event}")),
    );
    let with = |number: &str, end: char| {
        middle.as_ref().map_or_else(
            || format!("\x1b[{number}{end}"),
            |middle| format!("\x1b[{number};{middle}{end}"),
        )
    };
    // With nothing to tell, as without the protocol.
    let letter = |end: char| {
        middle.as_ref().map_or_else(legacy, |middle| {
            Some(format!("\x1b[1;{middle}{end}").into_bytes())
        })
    };
    let tilde = |number: u8| Some(with(&number.to_string(), '~').into_bytes());
    let code = |number: u32| Some(with(&number.to_string(), 'u').into_bytes());
    // Enter, Tab and Backspace stay as they were while nothing is held, so that a shell still works after a program
    // that left the mode on.
    let plain = |number: u32| {
        if held > 1 || keyboard.all_as_escapes {
            code(number)
        } else if stroke == Stroke::Release {
            None
        } else {
            legacy()
        }
    };

    match key {
        "enter" => plain(13),
        "tab" => plain(9),
        "backspace" => plain(127),
        "escape" => code(27),
        "up" => letter('A'),
        "down" => letter('B'),
        "right" => letter('C'),
        "left" => letter('D'),
        "home" => letter('H'),
        "end" => letter('F'),
        "f1" => letter('P'),
        "f2" => letter('Q'),
        // `CSI R` says where the cursor is.
        "f3" => match &middle {
            Some(_) => tilde(13),
            None => legacy(),
        },
        "f4" => letter('S'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        _ => text_key(key, modifiers, keyboard, stroke, middle),
    }
}

/// A key that types a character, of which `middle` says what is held and what happens.
fn text_key(
    key: &str,
    modifiers: Modifiers,
    keyboard: Keyboard,
    stroke: Stroke,
    middle: Option<String>,
) -> Option<Vec<u8>> {
    let character = if key == "space" {
        ' '
    } else {
        let mut characters = key.chars();
        let (Some(character), None) = (characters.next(), characters.next()) else {
            return None;
        };
        // Other text comes from the input method.
        character.is_ascii().then_some(character)?
    };
    // Text without Control or Alt is text.
    if !(modifiers.control || modifiers.alt || keyboard.all_as_escapes) {
        return None;
    }
    let base = character.to_ascii_lowercase();
    let shifted = character.to_ascii_uppercase();
    let mut number = u32::from(base).to_string();
    let another = modifiers.shift && shifted != base;
    if keyboard.alternate_keys && another {
        number = format!("{number}:{}", u32::from(shifted));
    }
    let text = keyboard.all_as_escapes
        && keyboard.associated_text
        && !(modifiers.control || modifiers.alt)
        && stroke != Stroke::Release;
    let sequence = match middle {
        middle if text => {
            let typed = if modifiers.shift { shifted } else { base };
            let middle = middle.unwrap_or_else(|| "1".to_owned());
            format!("\x1b[{number};{middle};{}u", u32::from(typed))
        }
        Some(middle) => format!("\x1b[{number};{middle}u"),
        None => format!("\x1b[{number}u"),
    };
    Some(sequence.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASKED: Keyboard = Keyboard {
        application_cursor: false,
        disambiguate: true,
        event_types: false,
        alternate_keys: false,
        all_as_escapes: false,
        associated_text: false,
    };

    fn held(shift: bool, control: bool) -> Modifiers {
        Modifiers {
            shift,
            alt: false,
            control,
        }
    }

    fn sent(key: &str, modifiers: Modifiers, keyboard: Keyboard, stroke: Stroke) -> Option<String> {
        encode_stroke(key, modifiers, keyboard, stroke)
            .map(|bytes| bytes.escape_ascii().to_string())
    }

    #[test]
    fn a_modifier_alone_is_told_only_to_a_program_that_asked_for_every_key() {
        let every = Keyboard {
            all_as_escapes: true,
            event_types: true,
            ..ASKED
        };
        let shift = |pressed, keyboard| {
            encode_modifier(
                Modifier::Shift,
                pressed,
                held(pressed, false),
                false,
                keyboard,
            )
            .map(|bytes| bytes.escape_ascii().to_string())
        };
        assert_eq!(shift(true, every).unwrap(), r"\x1b[57441;2u");
        assert_eq!(shift(false, every).unwrap(), r"\x1b[57441;1:3u");
        assert_eq!(shift(true, ASKED), None);
    }

    #[test]
    fn keys_that_looked_alike_are_told_apart() {
        let press = |key, modifiers| sent(key, modifiers, ASKED, Stroke::Press);
        assert_eq!(press("enter", held(true, false)).unwrap(), r"\x1b[13;2u");
        assert_eq!(press("enter", held(false, false)).unwrap(), r"\r");
        assert_eq!(press("tab", held(true, false)).unwrap(), r"\x1b[9;2u");
        assert_eq!(press("escape", held(false, false)).unwrap(), r"\x1b[27u");
        assert_eq!(press("i", held(false, true)).unwrap(), r"\x1b[105;5u");
        assert_eq!(press("up", held(false, false)).unwrap(), r"\x1b[A");
        assert_eq!(press("a", held(true, false)), None);
        // Without the protocol Shift+Enter is what agents take for a new line.
        assert_eq!(
            sent(
                "enter",
                held(true, false),
                Keyboard::default(),
                Stroke::Press
            )
            .unwrap(),
            r"\x1b\r"
        );
    }

    #[test]
    fn events_alternates_and_text_are_told_when_asked() {
        let everything = Keyboard {
            event_types: true,
            alternate_keys: true,
            all_as_escapes: true,
            associated_text: true,
            ..ASKED
        };
        let of = |key, shift, stroke| sent(key, held(shift, false), everything, stroke).unwrap();
        assert_eq!(of("a", true, Stroke::Press), r"\x1b[97:65;2;65u");
        assert_eq!(of("a", false, Stroke::Release), r"\x1b[97;1:3u");
        assert_eq!(of("up", false, Stroke::Repeat), r"\x1b[1;1:2A");
        assert_eq!(of("enter", false, Stroke::Press), r"\x1b[13u");
        assert_eq!(
            sent("enter", held(false, false), ASKED, Stroke::Release),
            None
        );
    }
}
