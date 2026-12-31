// The Program Status Protocol (OSC 7501) and the status report of agents (OSC 9999) are ported from Orca
// (https://github.com/stablyai/orca), commit 219953a35e:
//   src/shared/program-status/protocol.ts
//   src/shared/program-status/osc-scanner.ts
//   src/shared/program-status/records.ts
//   src/shared/agent-status/transport/agent-status-osc.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
// The protocol: https://www.superlogical.com/rex/docs/build/program-status

//! A program says itself what it does: idle, working, blocked, done or in error, of itself as a whole and of what
//! it names below it, with a line of text. A new shell prompt or a reset of the terminal says that the program which
//! reported is gone.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD_NO_PAD;

/// The only bytes that are written back: what is taken.
pub const REPLY: &str =
    "\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\";

const PREFIX: &[u8] = b"\x1b]7501;";
const AGENT: &[u8] = b"\x1b]9999;";
const PROMPT: &[u8] = b"\x1b]133;A";
const RESET: &[u8] = b"\x1bc";
/// The whole sequence is at most 4096 bytes, of which its ends take 9.
const MAX_BODY: usize = 4087;
/// What Orca keeps of an unfinished report of an agent.
const MAX_AGENT_BODY: usize = 64 * 1024;
/// How long the options of a mark of a prompt may be before its end.
const MAX_PROMPT_OPTIONS: usize = 512;
/// The longest a message and a title may be, as sent and as read.
const MAX_MSG: (usize, usize) = (2732, 2048);
const MAX_TITLE: (usize, usize) = (256, 192);
const MAX_ID: usize = 128;
const MAX_ID_DEPTH: usize = 8;
const MAX_ID_PART: usize = 32;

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
    /// What the program says of itself, with its message.
    State(ProgramState, Option<String>),
    /// What it says of a part of itself, named by a path: whether that runs, and what it is called.
    Part {
        id: String,
        state: ProgramState,
        label: String,
    },
    /// The JSON of a status report of an agent (OSC 9999).
    Agent(String),
    /// A new shell prompt, or a reset, after something was reported.
    Ended,
}

/// What the body between `OSC 7501;` and its end says.
fn parsed(body: &[u8]) -> Option<Said> {
    let body = std::str::from_utf8(body).ok()?;
    if body.trim() == "?" {
        return Some(Said::Asked);
    }
    let (mut state, mut id, mut msg, mut title) = (None, None, None, None);
    for (key, value) in body.split(':').filter_map(|pair| pair.split_once('=')) {
        match (key.trim(), value.trim()) {
            // One that breaks a limit voids the report, so that it does not change the record it did not name.
            ("id", value) => id = Some(valid_id(value)?),
            ("msg", value) => msg = Some(text(value, MAX_MSG)?),
            ("title", value) => title = Some(text(value, MAX_TITLE)?),
            ("state", "idle") => state = Some(ProgramState::Idle),
            ("state", "working") => state = Some(ProgramState::Working),
            ("state", "done") => state = Some(ProgramState::Done),
            ("state", "blocked") => state = Some(ProgramState::Blocked),
            ("state", "error") => state = Some(ProgramState::Error),
            ("state", "clear") => state = Some(ProgramState::Clear),
            ("state", _) => return None,
            _ => {}
        }
    }
    let msg = msg.filter(|msg: &String| !msg.is_empty());
    Some(match id {
        Some(id) => Said::Part {
            id: id.to_owned(),
            state: state?,
            label: title
                .filter(|title: &String| !title.is_empty())
                .or(msg)
                .unwrap_or_default(),
        },
        None => Said::State(state?, msg),
    })
}

fn valid_id(id: &str) -> Option<&str> {
    let part = |part: &str| {
        (1..=MAX_ID_PART).contains(&part.len())
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
    };
    (id.len() <= MAX_ID && id.split('/').count() <= MAX_ID_DEPTH && id.split('/').all(part))
        .then_some(id)
}

/// The line of text that `encoded` is in base64; None voids the report.
fn text(encoded: &str, (longest, read): (usize, usize)) -> Option<String> {
    if encoded.len() > longest {
        return None;
    }
    let bytes = STANDARD_NO_PAD.decode(encoded.trim_end_matches('=')).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    (text.len() <= read && !text.chars().any(char::is_control)).then_some(text)
}

/// Finds the sequences in the output of one terminal, over the pieces it comes in. Nothing is taken out of it.
#[derive(Debug, Default)]
pub struct Scanner {
    carried: Vec<u8>,
    /// Something was reported since the last prompt or reset.
    reported: bool,
}

/// What stands at an escape.
enum Found {
    /// A sequence that the next piece may finish.
    Part,
    /// How many bytes were looked at, and what they say.
    Whole(usize, Option<Said>),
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
            match found(&data[at..]) {
                Found::Part => {
                    self.carried = data[at..].to_vec();
                    break;
                }
                Found::Whole(length, told) => {
                    match told {
                        Some(Said::Ended) => {
                            if std::mem::take(&mut self.reported) {
                                said.push(Said::Ended);
                            }
                        }
                        Some(told) => {
                            self.reported |= told != Said::Asked;
                            said.push(told);
                        }
                        None => {}
                    }
                    from = at + length;
                }
            }
        }
        said
    }
}

/// What `rest`, which begins with an escape, says.
fn found(rest: &[u8]) -> Found {
    if rest.starts_with(RESET) {
        return Found::Whole(RESET.len(), Some(Said::Ended));
    }
    if rest.starts_with(PROMPT) {
        return prompt(rest);
    }
    let Some((prefix, longest)) = [(PREFIX, MAX_BODY), (AGENT, MAX_AGENT_BODY)]
        .into_iter()
        .find(|(prefix, _)| rest.starts_with(prefix))
    else {
        // The start of one that the next piece may finish.
        let may = [PREFIX, AGENT, PROMPT, RESET];
        return if may.iter().any(|marker| marker.starts_with(rest)) {
            Found::Part
        } else {
            Found::Whole(1, None)
        };
    };
    let body = &rest[prefix.len()..];
    let end = body
        .iter()
        .take(longest + 1)
        .position(|&b| matches!(b, 0x07 | 0x18 | 0x1a | 0x1b));
    let Some(end) = end else {
        return if body.len() <= longest {
            Found::Part
        } else {
            Found::Whole(prefix.len(), None)
        };
    };
    // Whether the ST is there is known by the byte after its ESC.
    if body[end] == 0x1b && end + 1 == body.len() {
        return Found::Part;
    }
    // CAN and SUB give it up.
    let told = if matches!(body[end], 0x18 | 0x1a) {
        None
    } else if prefix == PREFIX {
        parsed(&body[..end])
    } else {
        String::from_utf8(body[..end].to_vec())
            .ok()
            .map(Said::Agent)
    };
    Found::Whole(prefix.len() + end + 1, told)
}

/// The mark of the start of a prompt, with what options it has, up to its end.
fn prompt(rest: &[u8]) -> Found {
    let after = &rest[PROMPT.len()..];
    let end = match after.first() {
        None => return Found::Part,
        // `133;AB` is another mark.
        Some(0x07 | 0x1b | b';') => after
            .iter()
            .take(MAX_PROMPT_OPTIONS)
            .position(|&b| matches!(b, 0x07 | 0x18 | 0x1a | 0x1b)),
        Some(_) => return Found::Whole(PROMPT.len(), None),
    };
    match end {
        Some(end) if !(after[end] == 0x1b && end + 1 == after.len()) => {
            let told = (!matches!(after[end], 0x18 | 0x1a)).then_some(Said::Ended);
            Found::Whole(PROMPT.len() + end, told)
        }
        None if after.len() >= MAX_PROMPT_OPTIONS => Found::Whole(PROMPT.len(), None),
        _ => Found::Part,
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
        let working = [Said::State(ProgramState::Working, None)];
        assert_eq!(read(&["a\x1b]7501;state=working:app=x\x1b\\b"]), working);
        assert_eq!(
            read(&["a\x1b", "]75", "01;state=work", "ing\x1b", "\\"]),
            working
        );
        assert_eq!(read(&["\x1b]7501;state=working\x07"]), working);
        assert_eq!(read(&["\x1b]7501;?\x07"]), [Said::Asked]);
        assert_eq!(read(&["\x1b]7501;state=working:id=a b\x07"]), []);
        assert_eq!(
            read(&["\x1b]7501;state=other\x07\x1b]7501;state=done\x18"]),
            []
        );
        let long = format!("\x1b]7501;state=done:msg={}\x07", "A".repeat(5000));
        assert_eq!(read(&[&long]), []);
    }

    #[test]
    fn a_report_of_an_agent_is_read_however_the_output_is_cut() {
        let output = "a\x1b]9999;{\"state\":\"working\"}\x1b\\b\x1b]9999;{}\x07";
        let whole = [
            Said::Agent("{\"state\":\"working\"}".into()),
            Said::Agent("{}".into()),
        ];
        assert_eq!(read(&[output]), whole);
        for cut in 1..output.len() {
            assert_eq!(
                read(&[&output[..cut], &output[cut..]]),
                whole,
                "cut at {cut}"
            );
        }
    }

    #[test]
    fn a_prompt_or_a_reset_ends_what_was_reported() {
        let working = Said::State(ProgramState::Working, None);
        // Nothing was reported yet.
        assert_eq!(
            read(&["\x1b]133;A\x07\x1bc\x1b]7501;?\x07\x1bc"]),
            [Said::Asked]
        );
        let after = |mark: &str| read(&["\x1b]7501;state=working\x07", mark]);
        for mark in ["\x1b]133;A\x07", "\x1b]133;A;cl=m\x1b\\", "\x1bc"] {
            let ended = [Said::State(ProgramState::Working, None), Said::Ended];
            assert_eq!(after(mark), ended, "{mark:?}");
        }
        for mark in ["\x1b]133;AB\x07", "\x1b]133;B\x07", "\x1b]133;A\x18"] {
            assert_eq!(
                after(mark),
                [Said::State(ProgramState::Working, None)],
                "{mark:?}"
            );
        }
        assert_eq!(
            read(&["\x1b]7501;state=working\x07\x1b]13", "3;A", "\x07\x1bc"]),
            [working, Said::Ended]
        );
    }

    #[test]
    fn a_message_and_the_parts_of_a_program_are_read() {
        // "Run it?" and "Look up", in base64.
        assert_eq!(
            read(&["\x1b]7501;state=blocked:msg=UnVuIGl0Pw==\x07"]),
            [Said::State(ProgramState::Blocked, Some("Run it?".into()))]
        );
        assert_eq!(
            read(&["\x1b]7501;state=working:id=a/b:title=TG9vayB1cA\x07"]),
            [Said::Part {
                id: "a/b".into(),
                state: ProgramState::Working,
                label: "Look up".into()
            }]
        );
        // Not base64, and a line break: the whole report is void.
        for body in [
            "state=done:msg=!!",
            "state=done:msg=YQpi",
            "state=done:id=a//b",
        ] {
            assert_eq!(read(&[&format!("\x1b]7501;{body}\x07")]), [], "{body}");
        }
    }
}
