// The name a tab gets from the first prompt of its agent is ported from Orca
// (https://github.com/stablyai/orca), commit 9e2ada721b08:
//   src/shared/agent-status/presentation/agent-tab-title.ts
//   src/shared/agent-status/presentation/agent-row-primary-text.ts (the label of a prompt)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A short name for a tab, made from what its agent was first asked. No model is asked for it.

use std::sync::LazyLock;

use regex::Regex;

const MAX: usize = 40;
const SCANNED: usize = 512;

fn pattern(text: &str) -> Regex {
    #[allow(clippy::expect_used)]
    Regex::new(text).expect("a pattern of this file")
}

static URL: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)https?://\S+"));
static PASTED: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r#"(?i)^(?:\{\s*"[^"]*"\s*:|\[\s*\{\s*"|\[\s*"[^"]*"\s*,|<\?xml\s|<!doctype\s)"#)
});
static ATTACHED: LazyLock<Regex> = LazyLock::new(|| pattern(r#"^<file name="([^"]+)"#));
static KIND: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?i)^(?:issue|task|bug|feature|pr)\s*(?:#?\d+)?\s*(?::|\s-|-\s)\s*")
});
static FILLERS: LazyLock<[Regex; 8]> = LazyLock::new(|| {
    [
        r"(?i)^(?:can|could|would)\s+you(?:\s+please)?\s+",
        r"(?i)^please(?:\s+|$)",
        r"(?i)^i\s+(?:want|need)\s+(?:you\s+)?to\s+",
        r"(?i)^help\s+me(?:\s+to)?\s+",
        r"(?i)^help\s+",
        r"(?i)^let['’]?s\s+",
        r"(?i)^we\s+need\s+to\s+",
        r"(?i)^need\s+to\s+",
    ]
    .map(pattern)
});
static LIST: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\s*(\d{1,2})([.)、])"));
static WORD: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[\p{L}\p{N}]$"));
static MARK: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\p{M}$"));
// Outside these scripts quote marks often touch words, so an apostrophe there counts as a quote mark.
static ALPHABET: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[\p{Latin}\p{Greek}\p{Cyrillic}]$"));

fn is(set: &Regex, c: char) -> bool {
    set.is_match(c.encode_utf8(&mut [0; 4]))
}

/// The prompt as a label: its words, else an attached file's name, else nothing when it opens with pasted data.
fn label(prompt: &str) -> &str {
    let text = prompt.trim();
    if let Some(attached) = ATTACHED.captures(text) {
        let after = text.rfind("</file>").map_or("", |at| &text[at + 7..]);
        let said = label(after);
        if !said.is_empty() {
            return said;
        }
        let path = attached.get(1).map_or("", |m| m.as_str());
        return path.rsplit(['/', '\\']).next().unwrap_or(path);
    }
    if PASTED.is_match(text) { "" } else { text }
}

/// Whether the `.` before `rest` belongs to a file name or a version.
fn joins(rest: &str) -> bool {
    let mut next = rest.chars();
    match next.next() {
        Some('/' | '\\') => true,
        Some('.') => matches!(next.next(), Some('/' | '\\')),
        Some(c) => c.is_lowercase() || c.is_numeric(),
        None => false,
    }
}

/// How long the mark of a list number is at the start of `text`: `. `, `) ` or `、`, not a version such as `1.5`.
fn number_end(text: &str) -> Option<usize> {
    let mark = text.chars().next()?;
    let rest = &text[mark.len_utf8()..];
    let marks = match mark {
        '.' => !joins(rest),
        ')' | '、' => true,
        _ => false,
    };
    marks.then(|| text.len() - rest.trim_start().len())
}

/// The first item's text when a prompt opens with a numbered list, else the prompt.
fn first_item(prompt: &str) -> &str {
    let Some(found) = LIST.captures(prompt) else {
        return prompt;
    };
    let (Some(number), Some(mark)) = (found.get(1), found.get(2)) else {
        return prompt;
    };
    let Some(end) = number_end(&prompt[mark.start()..]) else {
        return prompt;
    };
    let item = &prompt[mark.start() + end..];
    // A bare "1." has no item to name.
    if prompt[mark.end()..].is_empty() {
        return prompt;
    }
    let following = number.as_str().parse::<u32>().unwrap_or(0) + 1;
    // Status previews fold newlines to spaces, so only the next number shows where the item ends.
    let next = item.char_indices().map(|(at, _)| at).find(|&at| {
        if at > 0 && !item[..at].ends_with(char::is_whitespace) {
            return false;
        }
        let rest = &item[at..];
        let rest = rest.strip_prefix('0').unwrap_or(rest);
        let Some(rest) = rest.strip_prefix(&following.to_string()) else {
            return false;
        };
        rest.starts_with(mark.as_str()) && number_end(rest).is_some()
    });
    // "1.MD" is a file name, but "1.UI" opens a list when a "2." follows.
    let dotted = &prompt[mark.start()..];
    let capitals = dotted.strip_prefix('.').is_some_and(|rest| {
        let after = rest.trim_start_matches(char::is_uppercase);
        after.len() < rest.len() && !after.starts_with(char::is_alphabetic)
    });
    if capitals && next.is_none() {
        return prompt;
    }
    let first = item[..next.unwrap_or(item.len())].trim();
    if first.is_empty() {
        first_item(item)
    } else {
        first
    }
}

fn after_punctuation(text: &str) -> &str {
    text.trim_start_matches(|c: char| c.is_whitespace() || ".!?;,。｡！？；".contains(c))
}

/// Up to where the first clause ends.
fn first_clause(text: &str) -> &str {
    let end = text.char_indices().find(|&(at, c)| match c {
        '.' => !joins(&text[at + 1..]),
        _ => "!?;。｡！？；\n\r\u{2028}\u{2029}".contains(c),
    });
    end.map_or(text, |(at, _)| &text[..at])
}

/// Put spaces for punctuation, keeping the apostrophe of "don't" and "l'app" and the dot of a file name.
fn scrub(text: &str) -> String {
    let mut said = String::new();
    // The letter or number before, without the marks on it.
    let mut base = None;
    let mut dropped = true;
    for (at, c) in text.char_indices() {
        if is(&MARK, c) {
            // A mark goes with what it is on.
            if !dropped {
                said.push(c);
            }
            continue;
        }
        let rest = &text[at + c.len_utf8()..];
        let kept = match c {
            '.' => joins(rest) && !rest.starts_with(['.', '/', '\\']),
            '\'' | '’' => {
                base.is_some_and(|b| is(&ALPHABET, b) || b.is_numeric())
                    && rest.chars().next().is_some_and(|n| is(&ALPHABET, n))
            }
            _ => is(&WORD, c),
        };
        base = (kept && is(&WORD, c)).then_some(c);
        dropped = !kept;
        said.push(if kept { c } else { ' ' });
    }
    said.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn capitalized(text: &str) -> String {
    let Some((at, letter)) = text.char_indices().find(|(_, c)| c.is_alphabetic()) else {
        return text.to_owned();
    };
    let rest = &text[at + letter.len_utf8()..];
    format!("{}{}{rest}", &text[..at], letter.to_uppercase())
}

fn cut_at_word(text: &str) -> String {
    let Some((end, following)) = text.char_indices().nth(MAX) else {
        return text.to_owned();
    };
    let raw = &text[..end];
    let cut = raw.trim();
    if cut.len() < raw.len() || following == ' ' {
        return cut.to_owned();
    }
    match cut.rfind(' ') {
        Some(space) if cut[..space].chars().count() >= MAX * 55 / 100 => {
            cut[..space].trim().to_owned()
        }
        _ => cut
            .trim_end_matches(|c: char| c == '.' || c == '\'' || c == '’' || c.is_whitespace())
            .to_owned(),
    }
}

/// The name of a tab whose agent was first asked `prompt`; none where it says nothing that could name one.
pub fn tab_title(prompt: &str) -> Option<String> {
    let scanned = prompt
        .char_indices()
        .nth(SCANNED)
        .map_or(prompt, |(end, _)| &prompt[..end]);
    // URLs go before punctuation, as their parts would otherwise be left behind.
    let said = URL.replace_all(label(scanned), " ");
    let said = first_item(&said).replace(
        ['`', '*', '_', '~', '#', '>', '[', ']', '{', '}', '(', ')'],
        " ",
    );
    let said = after_punctuation(&said);
    let said = KIND.replace(said, "");
    let mut candidate = first_clause(after_punctuation(&said)).trim().to_owned();
    for _ in 0..3 {
        let before = candidate.clone();
        for filler in FILLERS.iter() {
            candidate = filler.replace(&candidate, "").into_owned();
        }
        candidate = candidate.trim().to_owned();
        if candidate == before {
            break;
        }
    }
    let candidate = scrub(&candidate);
    (!candidate.is_empty()).then(|| cut_at_word(&capitalized(&candidate)))
}

#[cfg(test)]
mod tests {
    use super::tab_title;

    #[test]
    fn a_tab_is_named_after_what_was_asked() {
        for (prompt, title) in [
            ("fix the login bug", "Fix the login bug"),
            (
                "Can you please fix the login bug? It fails.",
                "Fix the login bug",
            ),
            (
                "I want you to help me rename src/main.rs",
                "Rename src main.rs",
            ),
            ("Bug #12: the window flickers", "The window flickers"),
            ("add feature-flags to v1.5.", "Add feature flags to v1.5"),
            ("don't break 'the' build", "Don't break the build"),
            ("see https://example.com/a_b and fix it", "See and fix it"),
            ("1. write tests 2. run them", "Write tests"),
            ("1) 日本語の表示を直して。次に", "日本語の表示を直して"),
            ("<file name=\"/tmp/a/notes.md\">x</file>", "Notes.md"),
            (
                "rewrite the whole configuration loader so that it reports errors",
                "Rewrite the whole configuration loader",
            ),
        ] {
            assert_eq!(tab_title(prompt).as_deref(), Some(title), "{prompt}");
        }
        for prompt in ["", "?!", "please", "{\"a\": 1}", "https://example.com"] {
            assert_eq!(tab_title(prompt), None, "{prompt}");
        }
    }
}
