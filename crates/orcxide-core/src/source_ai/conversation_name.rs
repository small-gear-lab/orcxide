// The name of a chat: the first message cut short, the request for a better one, and what is kept of the answer.
// Ported from Orca (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/shared/source-control/ai/generation/conversation-name-generation.ts
//   src/shared/text-generation/text-task-prompt-openings.ts
//   src/shared/agent-session/conversation-naming/agent-session-conversation-name.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

/// The longest name that is made of a message or taken of an answer.
const MAX: usize = 48;
/// How much of the first message is read.
const FIRST: usize = 4000;

/// `text` on one line, without what cannot be drawn; none when nothing is left.
fn normalized(text: &str) -> Option<String> {
    let kept: String = text
        .chars()
        .map(|c| {
            // Format characters that cannot be seen; the two joiners are part of words and emoji.
            let unseen = c.is_control()
                || matches!(
                    c,
                    '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
                )
                || matches!(c, '\u{2060}'..='\u{2064}' | '\u{feff}');
            if unseen { ' ' } else { c }
        })
        .collect();
    let joined = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    let blank = joined
        .chars()
        .all(|c| matches!(c, '\u{200c}' | '\u{200d}' | ' '));
    (!blank).then_some(joined)
}

/// `name` cut to the longest, at a word where one ends in the second half.
fn clipped(name: &str) -> &str {
    let Some((end, _)) = name.char_indices().nth(MAX) else {
        return name;
    };
    let cut = &name[..end];
    match cut.rfind(' ') {
        Some(space) if cut[..space].chars().count() >= MAX / 2 => &cut[..space],
        _ => cut,
    }
}

/// The name of a chat until it has a better one: its first message.
#[must_use]
pub fn name_seed(first: &str) -> Option<String> {
    let whole = normalized(first)?;
    let cut = clipped(&whole);
    if cut.len() == whole.len() {
        return Some(whole);
    }
    normalized(&format!("{cut}…"))
}

/// What an agent is asked for the name of a chat that began with `first`.
#[must_use]
pub fn name_prompt(first: &str) -> String {
    let first = first.trim();
    let first: String = first.chars().take(FIRST).collect();
    format!(
        "Name this chat from the user's first request.\n\
         Write a short, specific title of at most {MAX} characters.\n\
         Output only the title, with no heading, quotes, or explanation.\n\n\
         First request:\n{first}\n\n\
         This is a naming-only task. Do not edit files, run commands, use tools, or perform the first request."
    )
}

/// The name in the answer of an agent; none when it gave none.
#[must_use]
pub fn generated_name(answer: &str) -> Option<String> {
    let mut answer = answer.trim();
    if let Some(fenced) = answer
        .strip_prefix("```")
        .and_then(|a| a.strip_suffix("```"))
    {
        answer = fenced
            .split_once('\n')
            .map_or(fenced, |(_, rest)| rest)
            .trim();
    }
    if answer.starts_with("<think>") || answer.starts_with("◁think▷") {
        return None;
    }
    let mut lines = answer
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty());
    let mut line = lines.next()?;
    // What a tool says of its own work before it answers.
    let lower = line.to_lowercase();
    if lower.starts_with("generating")
        || lower.starts_with("thinking")
        || line.chars().all(|c| c == '.' || c == '…')
    {
        line = lines.next().unwrap_or(line);
    }
    let mut name = line.trim_start_matches('#').trim();
    loop {
        let around = [
            ("**", "**"),
            ("__", "__"),
            ("\"", "\""),
            ("'", "'"),
            ("`", "`"),
            ("“", "”"),
            ("‘", "’"),
        ];
        let bare = around
            .iter()
            .find_map(|(open, close)| name.strip_prefix(open)?.strip_suffix(close))
            .or_else(|| {
                let (label, rest) = name.split_once(':')?;
                label.trim().eq_ignore_ascii_case("title").then_some(rest)
            })
            .map_or(name, str::trim);
        if bare == name {
            break;
        }
        name = bare;
    }
    let name = normalized(name)?;
    normalized(clipped(&name))
}

#[cfg(test)]
mod tests {
    use super::{generated_name, name_prompt, name_seed};

    #[test]
    fn a_long_first_message_is_cut_at_a_word() {
        assert_eq!(name_seed("Fix it").as_deref(), Some("Fix it"));
        assert_eq!(
            name_seed("Please fix the failing test of the parser and\nthen write it down")
                .as_deref(),
            Some("Please fix the failing test of the parser and…")
        );
        assert_eq!(name_seed("  \n "), None);
    }

    #[test]
    fn a_name_is_taken_out_of_what_is_answered() {
        assert_eq!(
            generated_name("## **Title: \"Fix the parser\"**\nbecause").as_deref(),
            Some("Fix the parser")
        );
        assert_eq!(generated_name("<think>hm</think>"), None);
        assert_eq!(generated_name("  "), None);
        assert!(name_prompt("go").contains("First request:\ngo\n"));
    }
}
