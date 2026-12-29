//! Text from outside (a paste, a drop, a quote) can hide instructions that the person who reads the prompt never
//! sees: Unicode tags that models read as ASCII, runs of characters of no width, overrides of the direction. Joiners,
//! marks and variation selectors that real text needs stay only where they join something visible.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! src/shared/text/prompt-hidden-characters.ts.
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use std::sync::LazyLock;

use regex::Regex;

use crate::i18n::{tr, trf};

/// What kind of hidden character went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Tag,
    ZeroWidth,
    Direction,
    VariationSelector,
    Control,
    Other,
}

impl Kind {
    const fn label(self) -> &'static str {
        match self {
            Self::Tag => "Unicode tags",
            Self::ZeroWidth => "zero-width characters",
            Self::Direction => "text direction controls",
            Self::VariationSelector => "stray variation selectors",
            Self::Control => "control characters",
            Self::Other => "other invisible characters",
        }
    }
}

/// How many characters went, and of which kinds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Removal {
    pub count: usize,
    pub kinds: Vec<Kind>,
}

impl Removal {
    fn add(&mut self, kind: Kind) {
        self.count += 1;
        if !self.kinds.contains(&kind) {
            self.kinds.push(kind);
        }
    }

    /// One warning covers several insertions.
    pub fn merge(&mut self, other: Self) {
        self.count += other.count;
        for kind in other.kinds {
            if !self.kinds.contains(&kind) {
                self.kinds.push(kind);
            }
        }
    }

    /// The warning of the field: how many went, what they were, and why they went.
    pub fn notice(&self) -> String {
        let kinds: Vec<&str> = self.kinds.iter().map(|kind| tr(kind.label())).collect();
        let kinds = kinds.join(tr(", "));
        if self.count == 1 {
            trf(
                "1 hidden character removed ({}). Hidden characters can carry instructions you can't see.",
                &[&kinds],
            )
        } else {
            trf(
                "{} hidden characters removed ({}). Hidden characters can carry instructions you can't see.",
                &[&self.count.to_string(), &kinds],
            )
        }
    }
}

macro_rules! pattern {
    ($name:ident, $said:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($said).expect("a pattern"));
    };
}

// The only subdivision flags that emoji fonts draw (England, Scotland, Wales); any other run of tags hides text.
pattern!(
    FLAG,
    r"^\x{1F3F4}\x{E0067}\x{E0062}(?:\x{E0065}\x{E006E}\x{E0067}|\x{E0073}\x{E0063}\x{E0074}|\x{E0077}\x{E006C}\x{E0073})\x{E007F}"
);
pattern!(
    VARIANT_BASE,
    r"[\x{30}\x{1000}\x{1002}\x{1004}\x{1010}\x{1011}\x{1015}\x{1019}\x{101A}\x{101C}\x{101D}\x{1022}\x{1031}\x{1075}\x{1078}\x{107A}\x{1080}\x{2018}\x{2019}\x{201C}\x{201D}\x{210B}\x{2110}\x{2112}\x{211B}\x{212C}\x{2130}\x{2131}\x{2133}\x{2205}\x{2229}\x{222A}\x{223D}\x{2242}\x{2243}\x{2248}\x{2268}\x{2269}\x{2272}\x{2273}\x{228A}\x{228B}\x{2293}-\x{2295}\x{2297}\x{229C}\x{22CD}\x{22DA}-\x{22DD}\x{29B7}\x{2A3C}\x{2A3D}\x{2A6C}\x{2A9D}\x{2A9E}\x{2AAC}\x{2AAD}\x{2ACB}\x{2ACC}\x{3001}\x{3002}\x{31C0}\x{31C6}\x{31C9}\x{31CF}-\x{31D2}\x{31D4}\x{31D5}\x{31D7}\x{31DB}-\x{31DD}\x{31E5}\x{A856}\x{A85C}\x{A85E}-\x{A860}\x{A868}\x{AA60}-\x{AA66}\x{AA6B}\x{AA6C}\x{AA6F}\x{AA7A}\x{FF01}\x{FF0C}\x{FF0E}\x{FF10}\x{FF1A}\x{FF1B}\x{FF1F}\x{10AC5}\x{10AC6}\x{10AD6}\x{10AD7}\x{10AE1}\x{1D49C}\x{1D49E}\x{1D49F}\x{1D4A2}\x{1D4A5}\x{1D4A6}\x{1D4A9}-\x{1D4AC}\x{1D4AE}-\x{1D4B5}\x{1D4CF}\x{1DB10}\p{sc=Egyptian_Hieroglyphs}]"
);
// Scripts whose words need joiners: the ZWNJ of Arabic script, the conjuncts of Indic scripts and their kin.
pattern!(
    JOINING_SCRIPT,
    r"[\p{sc=Arabic}\p{sc=Syriac}\p{sc=Nko}\p{sc=Devanagari}\p{sc=Bengali}\p{sc=Gurmukhi}\p{sc=Gujarati}\p{sc=Oriya}\p{sc=Tamil}\p{sc=Telugu}\p{sc=Kannada}\p{sc=Malayalam}\p{sc=Sinhala}\p{sc=Myanmar}\p{sc=Khmer}\p{sc=Tibetan}\p{sc=Mongolian}]"
);
// A mark of direction only does anything in text that has letters that run from right to left.
pattern!(
    RTL_SCRIPT,
    r"[\p{sc=Hebrew}\p{sc=Arabic}\p{sc=Syriac}\p{sc=Thaana}\p{sc=Nko}\p{sc=Adlam}]"
);
pattern!(EMOJI, r"\p{Extended_Pictographic}");
pattern!(
    EMOJI_BEFORE_JOINER,
    r"[\p{Extended_Pictographic}\x{1F3FB}-\x{1F3FF}\x{FE0F}]"
);
pattern!(ANY_EMOJI, r"\p{Emoji}");
pattern!(IDEOGRAPH, r"\p{Ideographic}");
pattern!(MONGOLIAN, r"\p{sc=Mongolian}");

fn is(pattern: &Regex, character: char) -> bool {
    pattern.is_match(character.encode_utf8(&mut [0; 4]))
}

const fn control(c: char) -> bool {
    matches!(c, '\0'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}'..='\u{9f}')
}

const fn tag(c: char) -> bool {
    matches!(c, '\u{e0000}'..='\u{e007f}')
}

const fn direction(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

const fn direction_mark(c: char) -> bool {
    matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}')
}

const fn joiner(c: char) -> bool {
    matches!(c, '\u{200c}' | '\u{200d}')
}

const fn zero_width(c: char) -> bool {
    matches!(
        c,
        '\u{ad}' | '\u{34f}' | '\u{180e}' | '\u{200b}' | '\u{2060}'..='\u{2064}' | '\u{feff}'
    )
}

const fn selector(c: char) -> bool {
    matches!(c, '\u{180b}'..='\u{180d}' | '\u{180f}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}')
}

const fn other(c: char) -> bool {
    matches!(c,
        '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{2065}' | '\u{206a}'..='\u{206f}' | '\u{3164}'
        | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0080}'..='\u{e00ff}' | '\u{e01f0}'..='\u{e0fff}')
}

const fn invisible(c: char) -> bool {
    control(c)
        || tag(c)
        || direction(c)
        || direction_mark(c)
        || joiner(c)
        || zero_width(c)
        || selector(c)
        || other(c)
}

fn visible(c: Option<char>) -> bool {
    c.is_some_and(|c| !invisible(c) && !c.is_whitespace())
}

fn joins(previous: Option<char>, character: char, next: Option<char>) -> bool {
    if character == '\u{200d}'
        && previous.is_some_and(|c| is(&EMOJI_BEFORE_JOINER, c))
        && next.is_some_and(|c| is(&EMOJI, c))
    {
        return true;
    }
    previous.is_some_and(|c| is(&JOINING_SCRIPT, c)) && next.is_none_or(|c| !invisible(c))
}

/// Whether a selector picks a form that its base really has, so that one per letter cannot carry a byte each.
fn selects(previous: Option<char>, chosen: char) -> bool {
    let Some(base) = previous.filter(|_| visible(previous)) else {
        return false;
    };
    if chosen == '\u{fe0e}' || chosen == '\u{fe0f}' {
        return is(&ANY_EMOJI, base);
    }
    if chosen >= '\u{e0100}' {
        return is(&IDEOGRAPH, base);
    }
    if chosen < '\u{fe00}' {
        return is(&MONGOLIAN, base);
    }
    // Ideographs register only VS1 to VS3 (the compatibility forms of CJK).
    if chosen <= '\u{fe02}' && is(&IDEOGRAPH, base) {
        return true;
    }
    chosen <= '\u{fe06}' && is(&VARIANT_BASE, base)
}

fn hidden_kind(
    previous: Option<char>,
    character: char,
    next: Option<char>,
    right_to_left: bool,
) -> Option<Kind> {
    if direction_mark(character) {
        // A selector belongs to the visible character before it; any other invisible one makes a run.
        let run = previous.is_some_and(|c| invisible(c) && !selector(c));
        return (!right_to_left || run).then_some(Kind::Direction);
    }
    if joiner(character) {
        return (!joins(previous, character, next)).then_some(Kind::ZeroWidth);
    }
    if selector(character) {
        return (!selects(previous, character)).then_some(Kind::VariationSelector);
    }
    if control(character) {
        Some(Kind::Control)
    } else if tag(character) {
        Some(Kind::Tag)
    } else if direction(character) {
        Some(Kind::Direction)
    } else if zero_width(character) {
        Some(Kind::ZeroWidth)
    } else {
        other(character).then_some(Kind::Other)
    }
}

/// Whether `text` has something that the strip would remove or rewrite.
pub fn may_hide(text: &str) -> bool {
    text.chars()
        .any(|c| invisible(c) || matches!(c, '\r' | '\u{2028}' | '\u{2029}'))
}

/// The text on either side of where new text goes, so that a joiner or a mark at an edge keeps its context.
#[derive(Default, Clone, Copy)]
pub struct Around<'a> {
    pub before: &'a str,
    pub after: &'a str,
}

/// `raw` without the characters that hide text from the person who reads it, and what went.
pub fn strip(raw: &str, around: Around) -> (String, Option<Removal>) {
    let normalized = raw
        .replace("\r\n", "\n")
        .replace(['\r', '\u{2028}', '\u{2029}'], "\n");
    if !normalized.chars().any(invisible) {
        return (normalized, None);
    }
    let right_to_left = [normalized.as_str(), around.before, around.after]
        .iter()
        .any(|text| RTL_SCRIPT.is_match(text));
    let mut removed = Removal::default();
    let mut text = String::with_capacity(normalized.len());
    // What a character follows is the last one that was kept, so that removed ones never bridge a run.
    let mut previous = around.before.chars().next_back();
    let mut at = 0;
    while let Some(character) = normalized[at..].chars().next() {
        if let Some(flag) = FLAG.find(&normalized[at..]) {
            text.push_str(flag.as_str());
            at += flag.end();
            previous = Some('\u{1f3f4}');
            continue;
        }
        at += character.len_utf8();
        let kind = invisible(character)
            .then(|| {
                let next = normalized[at..]
                    .chars()
                    .next()
                    .or_else(|| around.after.chars().next());
                hidden_kind(previous, character, next, right_to_left)
            })
            .flatten();
        if let Some(kind) = kind {
            removed.add(kind);
        } else {
            text.push(character);
            previous = Some(character);
        }
    }
    // A kept mark at the end must not stand before an invisible character of what follows.
    if text.chars().next_back().is_some_and(direction_mark)
        && around.after.chars().next().is_some_and(invisible)
    {
        text.pop();
        removed.add(Kind::Direction);
    }
    (text, (removed.count > 0).then_some(removed))
}

/// What an edit of a field leaves: the text that it put in stands at `start..until`, and `kept` goes there in its
/// place.
pub struct Edited {
    pub start: usize,
    pub until: usize,
    pub kept: String,
    pub removed: Removal,
}

/// `after` with hidden characters taken out of what an edit of `before` put in, read against the text around it: a
/// ZWNJ that a keyboard types after a letter still joins that letter. Nothing when nothing went.
pub fn strip_edit(before: &str, after: &str) -> Option<Edited> {
    if !may_hide(after) {
        return None;
    }
    let mut start = before
        .char_indices()
        .zip(after.chars())
        .take_while(|&((_, a), b)| a == b)
        .last()
        .map_or(0, |((at, c), _)| at + c.len_utf8());
    let mut end: usize = before[start..]
        .chars()
        .rev()
        .zip(after[start..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(c, _)| c.len_utf8())
        .sum();
    // A flag is judged whole, so that swapping flags is not read as loose tags.
    let flag = |c: char| c == '\u{1f3f4}' || tag(c);
    while let Some(c) = after[..start].chars().next_back().filter(|&c| flag(c)) {
        start -= c.len_utf8();
    }
    while end > 0
        && let Some(c) = after[after.len() - end..]
            .chars()
            .next()
            .filter(|&c| flag(c))
    {
        end -= c.len_utf8();
    }
    let (head, rest) = after.split_at(start);
    let (inserted, tail) = rest.split_at(rest.len() - end);
    let (kept, removed) = strip(
        inserted,
        Around {
            before: head,
            after: tail,
        },
    );
    Some(Edited {
        start: head.len(),
        until: head.len() + inserted.len(),
        kept,
        removed: removed?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(raw: &str) -> (String, usize) {
        let (text, removed) = strip(raw, Around::default());
        (text, removed.map_or(0, |removed| removed.count))
    }

    #[test]
    fn what_hides_text_goes_and_what_text_needs_stays() {
        assert_eq!(clean("a\u{e0041}\u{e0042}b"), ("ab".to_owned(), 2));
        assert_eq!(clean("a\u{200b}\u{202e}b"), ("ab".to_owned(), 2));
        assert_eq!(clean("a\r\nb"), ("a\nb".to_owned(), 0));
        // An emoji sequence, a flag, a ZWNJ of Persian and a mark in Hebrew.
        for kept in [
            "\u{1f468}\u{200d}\u{1f469}",
            "\u{1f3f4}\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}",
            "\u{645}\u{200c}\u{62e}",
            "\u{5d0}\u{200f}.",
            "\u{2764}\u{fe0f}",
        ] {
            assert_eq!(clean(kept), (kept.to_owned(), 0), "{kept:?}");
        }
        // A selector after each letter carries bytes.
        assert_eq!(clean("a\u{fe01}b\u{fe02}"), ("ab".to_owned(), 2));
    }

    #[test]
    fn only_what_an_edit_put_in_is_cleaned() {
        let edited = strip_edit("ab cd", "ab x\u{200b}y cd").expect("removed");
        assert_eq!((edited.start, edited.until), (3, 9));
        assert_eq!(edited.kept, "xy ");
        assert_eq!(edited.removed.kinds, vec![Kind::ZeroWidth]);
        // What was there stays, and typing beside it says nothing.
        assert!(strip_edit("a\u{200b}", "a\u{200b}b").is_none());
        assert!(strip_edit("", "plain").is_none());
    }
}
