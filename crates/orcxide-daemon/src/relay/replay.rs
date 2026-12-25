//! What of old output must not reach a terminal a second time.

/// Whether the parameters and intermediates `inside` of a control sequence ending in `last` ask the terminal
/// something: it would type its answer into the program.
fn asks(inside: &[u8], last: u8) -> bool {
    match last {
        b'c' | b'n' => true,
        b'p' => inside.ends_with(b"$"),
        b'q' => inside.starts_with(b">"),
        b'u' => inside.starts_with(b"?"),
        b't' => {
            let first = inside.split(|&b| b == b';').next().unwrap_or_default();
            matches!(
                first,
                b"11" | b"13" | b"14" | b"15" | b"16" | b"18" | b"19" | b"20" | b"21"
            )
        }
        _ => false,
    }
}

/// Whether an operating system command asks something, or does something beside the screen: the clipboard would be
/// written over, and a notification said again.
fn acts(inside: &[u8]) -> bool {
    let mut parts = inside.split(|&b| b == b';');
    let number = parts.next().unwrap_or_default();
    match number {
        b"52" | b"9" | b"99" | b"777" => true,
        _ => parts.any(|part| part == b"?"),
    }
}

/// The length of the string that starts `bytes`, up to and with BEL or ST, and that of its end.
fn string(bytes: &[u8]) -> Option<(usize, usize)> {
    bytes.iter().enumerate().find_map(|(at, &byte)| match byte {
        0x07 => Some((at + 1, 1)),
        0x1b if bytes.get(at + 1) == Some(&b'\\') => Some((at + 2, 2)),
        _ => None,
    })
}

/// The length of the escape sequence that starts `bytes`, and whether it is kept.
fn sequence(bytes: &[u8]) -> (usize, bool) {
    let whole = (bytes.len(), true);
    match bytes.get(1) {
        Some(b'[') => {
            let inside = &bytes[2..];
            let end = inside.iter().position(|b| (0x40..=0x7e).contains(b));
            end.map_or(whole, |end| (end + 3, !asks(&inside[..end], inside[end])))
        }
        Some(&introducer @ (b']' | b'P' | b'_')) => {
            let inside = &bytes[2..];
            string(inside).map_or(whole, |(length, end)| {
                let inside = &inside[..length - end];
                let kept = match introducer {
                    b']' => !acts(inside),
                    b'P' => !(inside.starts_with(b"+q") || inside.starts_with(b"$q")),
                    _ => !inside.windows(3).any(|w| w == b"a=q"),
                };
                (length + 2, kept)
            })
        }
        // DECID.
        Some(b'Z') => (2, false),
        _ => (1, true),
    }
}

/// `bytes` without the queries, the clipboard writes, the notifications and the bells.
pub fn quiet(bytes: &[u8]) -> Vec<u8> {
    let mut kept = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some(&first) = rest.first() {
        let (length, keep) = match first {
            0x1b => sequence(rest),
            // ENQ and BEL.
            0x05 | 0x07 => (1, false),
            _ => (1, true),
        };
        if keep {
            kept.extend_from_slice(&rest[..length]);
        }
        rest = &rest[length..];
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::quiet;

    #[test]
    fn old_output_asks_nothing_and_acts_on_nothing() {
        let shown =
            b"a\x1b[1;31mred\x1b[0m\x1b]0;title\x07\x1b]8;;http://x\x1b\\l\x1b[2 q\x1b[22;0t";
        assert_eq!(quiet(shown), shown);
        for asked in [
            &b"\x1b[c"[..],
            b"\x1b[>c",
            b"\x1b[6n",
            b"\x1b[?2026$p",
            b"\x1b[>q",
            b"\x1b[?u",
            b"\x1b[14t",
            b"\x1b]11;?\x07",
            b"\x1b]4;1;?\x1b\\",
            b"\x1b]52;c;aGk=\x07",
            b"\x1b]9;done\x07",
            b"\x1bP+q544e\x1b\\",
            b"\x1b_Ga=q,i=1;AAAA\x1b\\",
            b"\x1bZ",
            b"\x05",
            b"\x07",
        ] {
            let around = [b"x", asked, b"y"].concat();
            assert_eq!(quiet(&around), b"xy", "{asked:?}");
        }
        // Cut off in the middle: left as it is.
        assert_eq!(quiet(b"\x1b]0;tit"), b"\x1b]0;tit");
    }
}
