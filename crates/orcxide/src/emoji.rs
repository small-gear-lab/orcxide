// How emoji are found and put into a name is ported from Orca (https://github.com/stablyai/orca), commit
// f1b33602821c:
//   src/renderer/src/lib/workspace/display/workspace-emoji-shortcodes.ts
//   src/renderer/src/lib/workspace/display/workspace-emoji-picker-defaults.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Emoji in the names of workspaces: `:shortcode:` as it is typed, and the ones the picker offers.

use std::ops::Range;

/// How many shortcodes are suggested while one is typed.
pub const SUGGESTED: usize = 8;

/// Offered before anything is searched for.
pub const DEFAULTS: [&str; 48] = [
    "🚀", "🐛", "✨", "🔥", "⚡", "🧪", "📦", "🔧", "🔨", "🔩", "🚧", "🚨", "🔒", "🔑", "🛡️", "🧹",
    "📝", "📚", "🔖", "📌", "📎", "🔗", "📋", "📆", "💡", "🔍", "👀", "💬", "🔔", "🛟", "🤖", "🔬",
    "✅", "⛔", "⌛", "🏆", "⭐", "🎉", "🎯", "🧩", "🌱", "🌸", "🌈", "🌻", "🌙", "💜", "☕", "👻",
];

/// Whether a name has an emoji, which the names of directories and branches do not keep.
pub fn has_emoji(name: &str) -> bool {
    !name.is_ascii() && emojis::iter().any(|emoji| name.contains(emoji.as_str()))
}

/// The emoji with a shortcode that has `query` in it, each once: the whole shortcode before those it starts, then
/// those with a word that it starts.
pub fn search(query: &str, limit: usize) -> Vec<(&'static str, &'static str)> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let tier = |shortcode: &str| {
        let at = shortcode.find(&query)?;
        Some(match at {
            0 if shortcode.len() == query.len() => 0,
            0 => 1,
            _ if shortcode[..at].ends_with(['_', '-']) => 2,
            _ => 3,
        })
    };
    let mut found: Vec<(u8, &str, &str)> = emojis::iter()
        .flat_map(|emoji| {
            emoji
                .shortcodes()
                .filter_map(move |shortcode| Some((tier(shortcode)?, shortcode, emoji.as_str())))
        })
        .collect();
    found.sort_by_key(|(tier, shortcode, _)| (*tier, shortcode.len(), *shortcode));
    let mut suggested: Vec<(&str, &str)> = Vec::new();
    for (_, shortcode, emoji) in found {
        if suggested.len() == limit {
            break;
        }
        if suggested.iter().all(|(seen, _)| *seen != emoji) {
            suggested.push((emoji, shortcode));
        }
    }
    suggested
}

const fn of_shortcode(letter: char) -> bool {
    letter.is_ascii_alphanumeric() || matches!(letter, '_' | '+' | '-')
}

/// The `:query` that ends at `cursor`, after a space or at the start: where its colon is, and the query.
pub fn typed(value: &str, cursor: usize) -> Option<(usize, String)> {
    let before = value.get(..cursor)?;
    let colon = before.rfind(':')?;
    let query = &before[colon + 1..];
    let apart = before[..colon]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace);
    let shaped = (1..=40).contains(&query.len()) && query.chars().all(of_shortcode);
    (apart && shaped).then(|| (colon, query.to_lowercase()))
}

/// `value` with `range` replaced, and where the cursor is then.
fn replaced(value: &str, range: Range<usize>, by: &str) -> (String, usize) {
    let new = [&value[..range.start], by, &value[range.end..]].concat();
    (new, range.start + by.len())
}

/// The value after a `:shortcode:` that was just closed became its emoji.
pub fn completed(value: &str, cursor: usize) -> Option<(String, usize)> {
    let inside = value.get(..cursor)?.strip_suffix(':')?;
    let (colon, query) = typed(inside, inside.len())?;
    let emoji = emojis::get_by_shortcode(&query)?;
    Some(replaced(value, colon..cursor, emoji.as_str()))
}

/// The value after a suggestion took the place of the `:query` before the cursor.
pub fn accepted(value: &str, cursor: usize, emoji: &str) -> Option<(String, usize)> {
    let (colon, _) = typed(value, cursor)?;
    let followed = value[cursor..].starts_with(char::is_whitespace);
    let (mut new, at) = replaced(value, colon..cursor, emoji);
    if !followed {
        new.insert(at, ' ');
    }
    // After the space, whether it was there or is new.
    let space = new[at..].chars().next().map_or(0, char::len_utf8);
    Some((new, at + space))
}

/// The value after a picked emoji went in place of `selection`, apart from the words around it.
pub fn inserted(value: &str, selection: Range<usize>, emoji: &str) -> (String, usize) {
    let (before, after) = (&value[..selection.start], &value[selection.end..]);
    let leading = !before.is_empty() && !before.ends_with(char::is_whitespace);
    let trailing = !after.starts_with(char::is_whitespace);
    let by = [
        if leading { " " } else { "" },
        emoji,
        if trailing { " " } else { "" },
    ]
    .concat();
    replaced(value, selection, &by)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcode_becomes_its_emoji() {
        assert_eq!(completed("fix :bug:", 9), Some(("fix 🐛".to_owned(), 8)));
        assert_eq!(completed("name::bug:", 10), None);
        assert_eq!(typed("go :Roc", 7), Some((3, "roc".to_owned())));
        assert_eq!(typed("name: src", 9), None);
        assert_eq!(search("rocket", 3)[0], ("🚀", "rocket"));
        assert_eq!(accepted(":roc", 4, "🚀"), Some(("🚀 ".to_owned(), 5)));
        assert_eq!(inserted("fix", 3..3, "🐛").0, "fix 🐛 ");
        assert!(has_emoji("fix 🐛"));
        assert!(!has_emoji("修正"));
        for emoji in DEFAULTS {
            assert!(emojis::get(emoji).is_some(), "{emoji}");
        }
    }
}
