//! The bytes that keys send, as xterm does it. Text is not handled here: it comes from the input method.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub shift: bool,
    pub alt: bool,
    pub control: bool,
}

/// The bytes of a key, or `None` when the key only produces text.
///
/// `key` is the name of the key as GPUI gives it (`"enter"`, `"up"`, `"a"`).
#[must_use]
pub fn encode_key(key: &str, modifiers: Modifiers, application_cursor: bool) -> Option<Vec<u8>> {
    let Modifiers {
        shift,
        alt,
        control,
    } = modifiers;
    // 1 plus a bit for each modifier, as in `CSI 1 ; 5 A`.
    let parameter = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(control);
    let cursor_key = |letter: char| {
        if parameter > 1 {
            format!("\x1b[1;{parameter}{letter}")
        } else if application_cursor {
            format!("\x1bO{letter}")
        } else {
            format!("\x1b[{letter}")
        }
    };
    let tilde_key = |number: u8| {
        if parameter > 1 {
            format!("\x1b[{number};{parameter}~")
        } else {
            format!("\x1b[{number}~")
        }
    };
    let function_key = |letter: char| {
        if parameter > 1 {
            format!("\x1b[1;{parameter}{letter}")
        } else {
            format!("\x1bO{letter}")
        }
    };
    let with_alt = |bytes: &[u8]| {
        let mut out = Vec::new();
        if alt {
            out.push(0x1b);
        }
        out.extend_from_slice(bytes);
        out
    };

    let sequence = match key {
        // Shift+Enter is a new line in agent CLIs, not a submit.
        "enter" if shift => return Some(b"\x1b\r".to_vec()),
        "enter" => return Some(with_alt(b"\r")),
        "escape" => return Some(with_alt(b"\x1b")),
        "backspace" => return Some(with_alt(if control { b"\x08" } else { b"\x7f" })),
        "tab" if shift => "\x1b[Z".to_owned(),
        "tab" => return Some(with_alt(b"\t")),
        "up" => cursor_key('A'),
        "down" => cursor_key('B'),
        "right" => cursor_key('C'),
        "left" => cursor_key('D'),
        "home" => cursor_key('H'),
        "end" => cursor_key('F'),
        "insert" => tilde_key(2),
        "delete" => tilde_key(3),
        "pageup" => tilde_key(5),
        "pagedown" => tilde_key(6),
        "f1" => function_key('P'),
        "f2" => function_key('Q'),
        "f3" => function_key('R'),
        "f4" => function_key('S'),
        "f5" => tilde_key(15),
        "f6" => tilde_key(17),
        "f7" => tilde_key(18),
        "f8" => tilde_key(19),
        "f9" => tilde_key(20),
        "f10" => tilde_key(21),
        "f11" => tilde_key(23),
        "f12" => tilde_key(24),
        "space" if control => return Some(with_alt(b"\0")),
        _ => {
            let mut characters = key.chars();
            let (Some(character), None) = (characters.next(), characters.next()) else {
                return None;
            };
            let byte = u8::try_from(character).ok()?;
            return match (control, alt) {
                (true, _) => match byte {
                    b'a'..=b'z' | b'@' | b'[' | b'\\' | b']' | b'^' | b'_' => {
                        Some(with_alt(&[byte & 0x1f]))
                    }
                    _ => None,
                },
                (false, true) if byte.is_ascii_graphic() => Some(with_alt(&[if shift {
                    byte.to_ascii_uppercase()
                } else {
                    byte
                }])),
                _ => None,
            };
        }
    };
    Some(sequence.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTROL: Modifiers = Modifiers {
        shift: false,
        alt: false,
        control: true,
    };

    #[test]
    fn control_letters_are_control_codes() {
        assert_eq!(encode_key("c", CONTROL, false), Some(vec![3]));
        assert_eq!(encode_key("d", CONTROL, false), Some(vec![4]));
    }

    #[test]
    fn arrows_follow_the_cursor_mode_and_the_modifiers() {
        let none = Modifiers::default();
        assert_eq!(encode_key("up", none, false), Some(b"\x1b[A".to_vec()));
        assert_eq!(encode_key("up", none, true), Some(b"\x1bOA".to_vec()));
        assert_eq!(
            encode_key("left", CONTROL, true),
            Some(b"\x1b[1;5D".to_vec())
        );
    }

    #[test]
    fn text_is_left_to_the_input_method() {
        let none = Modifiers::default();
        assert_eq!(encode_key("a", none, false), None);
        assert_eq!(encode_key("space", none, false), None);
    }
}
