// The Program Status Protocol (OSC 7501) is ported from Orca (https://github.com/stablyai/orca), commit
// 2f0351315a94:
//   src/shared/program-status/protocol.ts
//   src/shared/program-status/osc-scanner.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
// The protocol: https://www.superlogical.com/rex/docs/build/program-status

//! A program says itself what it does: idle, working, blocked, done or in error. Only the record of the program as
//! a whole is taken, not those of what it names below it.

/// The only bytes that are written back: what is taken.
pub const REPLY: &str =
    "\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\";

const PREFIX: &[u8] = b"\x1b]7501;";
/// The whole sequence is at most 4096 bytes, of which its ends take 9.
const MAX_BODY: usize = 4087;

/// What a program says of itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramState {
    Idle,
    Working,
    Done,
    Blocked,
    Error,
    /// It takes back what it said.
    Clear,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Said {
    Asked,
    State(ProgramState),
}

/// What the body between `OSC 7501;` and its end says of the program as a whole.
fn parsed(body: &[u8]) -> Option<Said> {
    let body = std::str::from_utf8(body).ok()?;
    if body.trim() == "?" {
        return Some(Said::Asked);
    }
    let mut state = None;
    for (key, value) in body.split(':').filter_map(|pair| pair.split_once('=')) {
        match (key.trim(), value.trim()) {
            ("state", "idle") => state = Some(ProgramState::Idle),
            ("state", "working") => state = Some(ProgramState::Working),
            ("state", "done") => state = Some(ProgramState::Done),
            ("state", "blocked") => state = Some(ProgramState::Blocked),
            ("state", "error") => state = Some(ProgramState::Error),
            ("state", "clear") => state = Some(ProgramState::Clear),
            // A state that is not one, or a record of a part of the program.
            ("state" | "id", _) => return None,
            _ => {}
        }
    }
    state.map(Said::State)
}

/// Finds the sequences in the output of one terminal, over the pieces it comes in. Nothing is taken out of it.
#[derive(Debug, Default)]
pub struct Scanner {
    carried: Vec<u8>,
}

impl Scanner {
    pub fn read(&mut self, bytes: &[u8]) -> Vec<Said> {
        if self.carried.is_empty() && !bytes.contains(&0x1b) {
            return Vec::new();
        }
        let mut data = std::mem::take(&mut self.carried);
        data.extend_from_slice(bytes);
        let mut said = Vec::new();
        let mut from = 0;
        while let Some(at) = data[from..].iter().position(|&b| b == 0x1b) {
            let at = from + at;
            let rest = &data[at..];
            if !rest.starts_with(PREFIX) {
                // The start of one that the next piece may finish.
                if PREFIX.starts_with(rest) {
                    self.carried = rest.to_vec();
                    break;
                }
                from = at + 1;
                continue;
            }
            let body = &rest[PREFIX.len()..];
            let end = body
                .iter()
                .take(MAX_BODY + 1)
                .position(|&b| matches!(b, 0x07 | 0x18 | 0x1a | 0x1b));
            let Some(end) = end else {
                if body.len() <= MAX_BODY {
                    self.carried = rest.to_vec();
                    break;
                }
                from = at + PREFIX.len();
                continue;
            };
            // Whether the ST is there is known by the byte after its ESC.
            if body[end] == 0x1b && end + 1 == body.len() {
                self.carried = rest.to_vec();
                break;
            }
            // CAN and SUB give it up.
            if !matches!(body[end], 0x18 | 0x1a) {
                said.extend(parsed(&body[..end]));
            }
            from = at + PREFIX.len() + end + 1;
        }
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(pieces: &[&str]) -> Vec<Said> {
        let mut scanner = Scanner::default();
        let pieces = pieces.iter();
        pieces.flat_map(|p| scanner.read(p.as_bytes())).collect()
    }

    #[test]
    fn a_state_is_read_over_pieces_and_a_part_of_the_program_is_not() {
        let working = [Said::State(ProgramState::Working)];
        assert_eq!(read(&["a\x1b]7501;state=working:app=x\x1b\\b"]), working);
        assert_eq!(
            read(&["a\x1b", "]75", "01;state=work", "ing\x1b", "\\"]),
            working
        );
        assert_eq!(read(&["\x1b]7501;state=working\x07"]), working);
        assert_eq!(read(&["\x1b]7501;?\x07"]), [Said::Asked]);
        assert_eq!(read(&["\x1b]7501;state=working:id=sub\x07"]), []);
        assert_eq!(
            read(&["\x1b]7501;state=other\x07\x1b]7501;state=done\x18"]),
            []
        );
        let long = format!("\x1b]7501;state=done:msg={}\x07", "A".repeat(5000));
        assert_eq!(read(&[&long]), []);
    }
}
