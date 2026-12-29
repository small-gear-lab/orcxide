//! What is typed or pasted into the terminal of a chat that is driven over the protocol.

const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";
const TOLD_START: &[u8] = b"\x1b_orcxide;";
const TOLD_END: &[u8] = b"\x1b\\";

/// The bytes that tell a client `words` apart from keys. Words hold no control characters: JSON escapes them.
pub fn told(words: &str) -> Vec<u8> {
    [TOLD_START, words.as_bytes(), TOLD_END].concat()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    Char(char),
    Paste(String),
    Enter,
    Backspace,
    /// Ctrl+U takes away what was typed.
    Clear,
    Escape,
    /// What the window tells the client apart from keys, between `ESC _ orcxide;` and `ESC \\`.
    Told(String),
    /// The input is closed.
    End,
}

/// Reads the bytes of the terminal. A paste or a character may be split between two reads.
#[derive(Default)]
pub struct Reader {
    paste: Option<Vec<u8>>,
    left: Vec<u8>,
}

impl Reader {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Input> {
        let mut found = Vec::new();
        let mut all = std::mem::take(&mut self.left);
        all.extend_from_slice(bytes);
        let mut at = 0;
        while at < all.len() {
            let rest = &all[at..];
            if let Some(paste) = &mut self.paste {
                if rest.starts_with(PASTE_END) {
                    let text = String::from_utf8_lossy(paste).replace("\r\n", "\n");
                    found.push(Input::Paste(text.replace('\r', "\n")));
                    self.paste = None;
                    at += PASTE_END.len();
                } else if PASTE_END.starts_with(rest) {
                    break;
                } else {
                    paste.push(rest[0]);
                    at += 1;
                }
                continue;
            }
            if rest[0] == 0x1b {
                if rest.starts_with(TOLD_START) {
                    let words = &rest[TOLD_START.len()..];
                    let Some(end) = words.windows(TOLD_END.len()).position(|w| w == TOLD_END)
                    else {
                        break;
                    };
                    let text = String::from_utf8_lossy(&words[..end]).into_owned();
                    found.push(Input::Told(text));
                    at += TOLD_START.len() + end + TOLD_END.len();
                } else if rest.len() > 1 && TOLD_START.starts_with(rest) {
                    break;
                } else if rest.starts_with(PASTE_START) {
                    self.paste = Some(Vec::new());
                    at += PASTE_START.len();
                } else if rest.len() == 1 || !matches!(rest[1], b'[' | b'O') {
                    // Escape comes alone: a sequence comes whole.
                    found.push(Input::Escape);
                    at += 1;
                } else {
                    // Another key, such as an arrow: it ends with a letter or `~`.
                    let end = rest[2..].iter().position(|b| (0x40..=0x7e).contains(b));
                    at += end.map_or(rest.len(), |end| end + 3);
                }
                continue;
            }
            let length = match rest[0] {
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf7 => 4,
                _ => 1,
            };
            if rest.len() < length {
                break;
            }
            match rest[0] {
                b'\r' | b'\n' => found.push(Input::Enter),
                0x7f | 0x08 => found.push(Input::Backspace),
                0x15 => found.push(Input::Clear),
                0..0x20 => {}
                _ => {
                    let text = String::from_utf8_lossy(&rest[..length]);
                    found.extend(text.chars().map(Input::Char));
                }
            }
            at += length;
        }
        self.left = all.split_off(at.min(all.len()));
        found
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, Reader};

    #[test]
    fn pastes_keys_and_characters_are_told_apart_however_they_are_split() {
        let text = "a\x1b[200~two\rlines é\x1b[201~\r\x1b[A\x15é";
        let mut reader = Reader::default();
        let (first, second) = text.as_bytes().split_at(12);
        let mut found = reader.feed(first);
        found.extend(reader.feed(second));
        assert_eq!(
            found,
            [
                Input::Char('a'),
                Input::Paste("two\nlines é".to_owned()),
                Input::Enter,
                Input::Clear,
                Input::Char('é'),
            ]
        );
        assert_eq!(reader.feed(b"\x1b"), [Input::Escape]);
        let bytes = super::told(r#"[{"chosen":[1]}]"#);
        let (first, second) = bytes.split_at(5);
        let mut found = reader.feed(first);
        found.extend(reader.feed(second));
        assert_eq!(found, [Input::Told(r#"[{"chosen":[1]}]"#.to_owned())]);
    }
}
