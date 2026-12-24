// How much of a terminal is kept for after a restart is as Orca (https://github.com/stablyai/orca), commit
// f1b336028, keeps it: src/shared/terminal/replay/terminal-scrollback-limits.ts and
// src/shared/terminal/replay/terminal-scrollback-policy.ts.
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The lines of a terminal written out again, with their colors, for another emulator to show.

use std::collections::VecDeque;
use std::fmt::Write as _;

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::vte::ansi::{Color, NamedColor};

/// How many lines are written out at most.
pub const SCROLLBACK_ROWS: usize = 5_000;
/// How many bytes they are at most.
pub const SCROLLBACK_BYTES: usize = 512 * 1024;

/// The flags that a sequence sets, with what sets each.
const ATTRIBUTES: [(Flags, &str); 11] = [
    (Flags::BOLD, "1"),
    (Flags::DIM, "2"),
    (Flags::ITALIC, "3"),
    (Flags::UNDERLINE, "4"),
    (Flags::DOUBLE_UNDERLINE, "4:2"),
    (Flags::UNDERCURL, "4:3"),
    (Flags::DOTTED_UNDERLINE, "4:4"),
    (Flags::DASHED_UNDERLINE, "4:5"),
    (Flags::INVERSE, "7"),
    (Flags::HIDDEN, "8"),
    (Flags::STRIKEOUT, "9"),
];

/// The number that names a color, `base` being 30 for the text and 40 for what is behind it.
fn color(color: Color, base: u8) -> Option<String> {
    match color {
        Color::Spec(rgb) => Some(format!("{};2;{};{};{}", base + 8, rgb.r, rgb.g, rgb.b)),
        Color::Indexed(index) => Some(format!("{};5;{index}", base + 8)),
        Color::Named(name) => {
            let name = name as usize;
            let dim = NamedColor::DimBlack as usize;
            let index = match name {
                0..16 => name,
                _ if (dim..dim + 8).contains(&name) => name - dim,
                // The colors of the terminal itself.
                _ => return None,
            };
            let index = u8::try_from(index).ok()?;
            Some(if index < 8 {
                (base + index).to_string()
            } else {
                (base + 60 + index - 8).to_string()
            })
        }
    }
}

/// The parameters that make a cell look as it does; empty for the plain look.
fn style(cell: &Cell) -> String {
    let attributes = ATTRIBUTES
        .iter()
        .filter(|(flag, _)| cell.flags.intersects(*flag))
        .map(|(_, parameter)| (*parameter).to_owned());
    attributes
        .chain(color(cell.fg, 30))
        .chain(color(cell.bg, 40))
        .collect::<Vec<_>>()
        .join(";")
}

fn blank(cell: &Cell) -> bool {
    matches!(cell.c, ' ' | '\t') && style(cell).is_empty()
}

/// Add the cells of one row. `wrapped` rows go on in the next one, and keep the blanks at their end.
fn row(out: &mut String, styled: &mut String, cells: &[&Cell], wrapped: bool) {
    let end = if wrapped {
        cells.len()
    } else {
        cells.iter().rposition(|c| !blank(c)).map_or(0, |at| at + 1)
    };
    for cell in &cells[..end] {
        let spacer = Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER;
        if cell.flags.intersects(spacer) {
            continue;
        }
        let now = style(cell);
        if now != *styled {
            // Writing to a string does not fail.
            let _ = write!(out, "\x1b[0;{now}m");
            *styled = now;
        }
        out.push(if cell.c.is_control() { ' ' } else { cell.c });
        out.extend(cell.zerowidth().into_iter().flatten());
    }
}

/// The history and the screen, the newest `rows` lines of at most `bytes` bytes. Nothing while a full-screen program
/// is shown: what was there before it cannot be read then.
pub fn written<T: EventListener>(term: &Term<T>, rows: usize, bytes: usize) -> Option<Vec<u8>> {
    if term.mode().contains(TermMode::ALT_SCREEN) {
        return None;
    }
    let grid = term.grid();
    let last_column = Column(term.columns().checked_sub(1)?);
    let history = i32::try_from(grid.history_size()).unwrap_or(i32::MAX);
    let screen = i32::try_from(grid.screen_lines()).unwrap_or(i32::MAX);
    let first = (-history).max(screen.saturating_sub(i32::try_from(rows).unwrap_or(i32::MAX)));
    // A line that was wrapped is one here, so that another width breaks it anew.
    let mut lines = VecDeque::new();
    let (mut line, mut styled) = (String::new(), String::new());
    for at in first..screen {
        let cells: Vec<&Cell> = grid[Line(at)].into_iter().collect();
        let wrapped = grid[Line(at)][last_column].flags.contains(Flags::WRAPLINE);
        row(&mut line, &mut styled, &cells, wrapped);
        if !wrapped || at + 1 == screen {
            if !styled.is_empty() {
                line.push_str("\x1b[0m");
                styled.clear();
            }
            line.push_str("\r\n");
            lines.push_back(std::mem::take(&mut line));
        }
    }
    while lines.back().is_some_and(|line| line == "\r\n") {
        lines.pop_back();
    }
    let mut size: usize = lines.iter().map(String::len).sum();
    while size > bytes {
        size -= lines.pop_front().map_or(0, |line| line.len());
    }
    Some(lines.into_iter().collect::<String>().into_bytes())
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::vte::ansi::Processor;

    use super::*;

    fn shown(output: &[u8], columns: usize) -> Term<VoidListener> {
        let mut term = Term::new(Config::default(), &TermSize::new(columns, 5), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, output);
        term
    }

    fn text(term: &Term<VoidListener>) -> String {
        String::from_utf8(written(term, 100, 1000).expect("written")).expect("text")
    }

    #[test]
    fn lines_come_back_with_their_colors_and_are_wrapped_anew() {
        let output = "\x1b[1;31mred\x1b[0m plain \x1b[38;2;1;2;3;44mx\x1b[0m\r\n\
                      abcdefghijklmnopqrstuvwxyz 漢字\x1b[97;105my\x1b[0m\r\n\r\n";
        let first = text(&shown(output.as_bytes(), 20));
        assert_eq!(
            first,
            "\x1b[0;1;31mred\x1b[0;m plain \x1b[0;38;2;1;2;3;44mx\x1b[0m\r\n\
             abcdefghijklmnopqrstuvwxyz 漢字\x1b[0;97;105my\x1b[0m\r\n"
        );
        // Written out from another width, it is the same.
        assert_eq!(text(&shown(first.as_bytes(), 50)), first);
    }

    #[test]
    fn the_oldest_lines_go_first_and_a_full_screen_program_gives_nothing() {
        let output: String = (0..30)
            .map(|n| ["line ", &n.to_string(), "\r\n"].concat())
            .collect();
        let mut term = shown(output.as_bytes(), 20);
        let kept = written(&term, 10, 1000).expect("written");
        assert!(kept.starts_with(b"line 21\r\n"), "{kept:?}");
        let kept = written(&term, 100, 20).expect("written");
        assert_eq!(kept, b"line 28\r\nline 29\r\n");
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, b"\x1b[?1049h");
        assert_eq!(written(&term, 100, 1000), None);
    }
}
