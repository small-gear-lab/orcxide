// What clearing keeps and what a reset puts back follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/lib/pane-manager/terminal-scroll/terminal-scrollback-clear.ts
//   src/shared/terminal/protocol/input-modes/terminal-mode-reset-profiles.ts
//   src/shared/terminal/protocol/input-modes/terminal-focus-reports.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the user throws away of a terminal, written as the sequences that do it, so that every emulator that shows
//! the same output can do the same.

use std::fmt::Write as _;

/// Which of the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wipe {
    /// Everything but the line of the cursor, with the history.
    Clear,
    /// The modes a program turned on, which stay when it dies: what the mouse, the focus, pasting and the keys send,
    /// the screen of full-screen programs, a hidden cursor and the style of the text.
    Reset,
}

/// Ends a sequence that the output may have stopped in.
const ABORT: &str = "\x18";

const RESET: &str = concat!(
    // Synchronized output, the kitty keyboard flags.
    "\x1b[?2026l",
    "\x1b[<99u\x1b[=0u",
    // Leaving the alternate screen restores the cursor, also when it is not on it: it is saved first.
    "\x1b7\x1b[?1049l",
    // The mouse and focus reports.
    "\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1016l\x1b[?1005l\x1b[?1015l",
    "\x1b[?1004l",
    // Bracketed paste, application cursor keys and keypad.
    "\x1b[?2004l\x1b[?1l\x1b[?66l\x1b>",
    // A shown cursor of the usual style, modifyOtherKeys, the usual text, wrapping.
    "\x1b[?25h\x1b[0 q\x1b[>4m\x1b[0m\x1b[?7h",
    "\x1b7",
);

impl Wipe {
    /// The sequences, for a screen of `rows` rows with the cursor at `row` and `column`, counted from 0.
    pub(crate) fn sequences(self, rows: usize, row: usize, column: usize) -> Vec<u8> {
        let mut sequences = ABORT.to_owned();
        match self {
            Self::Clear => {
                // The line of the cursor goes to the top, and what was above it into the history.
                if row > 0 {
                    let _ = write!(sequences, "\x1b[{row}S");
                }
                if rows > 1 {
                    sequences.push_str("\x1b[2;1H\x1b[J");
                }
                let _ = write!(sequences, "\x1b[1;{}H\x1b[3J", column + 1);
            }
            Self::Reset => sequences.push_str(RESET),
        }
        sequences.into_bytes()
    }
}
