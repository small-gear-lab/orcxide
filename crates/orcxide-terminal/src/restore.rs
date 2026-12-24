//! The sequences that put an emulator into the modes of another one.

use std::fmt::Write as _;

use alacritty_terminal::term::TermMode;

/// To be fed before and after what is left of the output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restoring {
    pub before: Vec<u8>,
    pub after: Vec<u8>,
}

pub fn sequences(mode: TermMode) -> Restoring {
    // Before: what decides where the output is drawn.
    let before = if mode.contains(TermMode::ALT_SCREEN) {
        b"\x1b[?1049h".to_vec()
    } else {
        Vec::new()
    };
    let modes = [
        (TermMode::APP_CURSOR, "\x1b[?1h"),
        (TermMode::APP_KEYPAD, "\x1b="),
        (TermMode::BRACKETED_PASTE, "\x1b[?2004h"),
        (TermMode::MOUSE_REPORT_CLICK, "\x1b[?1000h"),
        (TermMode::MOUSE_DRAG, "\x1b[?1002h"),
        (TermMode::MOUSE_MOTION, "\x1b[?1003h"),
        (TermMode::UTF8_MOUSE, "\x1b[?1005h"),
        (TermMode::SGR_MOUSE, "\x1b[?1006h"),
        (TermMode::FOCUS_IN_OUT, "\x1b[?1004h"),
    ];
    let mut after: String = modes
        .iter()
        .filter(|(flag, _)| mode.contains(*flag))
        .map(|(_, sequence)| *sequence)
        .collect();
    if !mode.contains(TermMode::SHOW_CURSOR) {
        after.push_str("\x1b[?25l");
    }
    // What the program asked of the keys, as the keyboard protocol of kitty numbers it.
    let asked = [
        TermMode::DISAMBIGUATE_ESC_CODES,
        TermMode::REPORT_EVENT_TYPES,
        TermMode::REPORT_ALTERNATE_KEYS,
        TermMode::REPORT_ALL_KEYS_AS_ESC,
        TermMode::REPORT_ASSOCIATED_TEXT,
    ];
    let flags: u8 = asked
        .iter()
        .enumerate()
        .filter(|&(_, &flag)| mode.contains(flag))
        .map(|(bit, _)| 1 << bit)
        .sum();
    if flags > 0 {
        let _ = write!(after, "\x1b[>{flags}u");
    }
    Restoring {
        before,
        after: after.into_bytes(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_asked_of_the_keys_is_asked_again() {
        let asked = TermMode::SHOW_CURSOR
            | TermMode::DISAMBIGUATE_ESC_CODES
            | TermMode::REPORT_ALL_KEYS_AS_ESC;
        assert_eq!(sequences(asked).after, b"\x1b[>9u");
        assert_eq!(sequences(TermMode::SHOW_CURSOR).after, b"");
    }
}
