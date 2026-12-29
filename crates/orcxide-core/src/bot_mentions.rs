// Who a post of a group chat addresses follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/bots/bot-group-mentions.ts
// and what an agent is told of a named bot, at commit 1809e79ac12c:
//   src/shared/bots/turns/bot-mention-context.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The `@Name` of a post: the longest name of a member that it spells, or `@everyone`. Code and quoted prose is
//! data, never an address.

/// One `@` that could address someone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    /// Part of the address list the text opens with.
    pub leading: bool,
    pub to: Addressed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Addressed {
    /// The key of a member.
    Member(String),
    Everyone,
    /// A member is named as `@everyone` is.
    Ambiguous,
    /// No member is named so.
    Unknown,
}

const EVERYONE: &str = "everyone";

/// Full-width punctuation and CJK text run straight onto a name.
const fn glued(c: char) -> bool {
    matches!(c,
        '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}'
        | '\u{3001}' | '\u{3002}' | '\u{ff01}' | '\u{ff09}' | '\u{ff0c}' | '\u{ff1a}' | '\u{ff1b}' | '\u{ff1f}')
}

/// Whether a name may end where `rest` begins.
fn ends(rest: &str) -> bool {
    let mut chars = rest.chars();
    match chars.next() {
        None => true,
        Some('.') => chars.next().is_none_or(char::is_whitespace),
        Some(c) => c.is_whitespace() || ",:;!?)".contains(c) || glued(c),
    }
}

/// The length in bytes of `name` at the start of `rest`, in any case.
fn spelled(rest: &str, name: &str) -> Option<usize> {
    let mut chars = rest.char_indices();
    let mut end = 0;
    for wanted in name.chars() {
        let (at, found) = chars.next()?;
        if !found.to_lowercase().eq(wanted.to_lowercase()) {
            return None;
        }
        end = at + found.len_utf8();
    }
    Some(end)
}

/// `text` with what addresses no one blanked: code, quotes of lines and quoted strings.
#[must_use]
pub fn unaddressed_blanked(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fenced = false;
    for line in text.split_inclusive('\n') {
        let start = line.trim_start();
        if start.starts_with("```") || start.starts_with("~~~") {
            fenced = !fenced;
            blank(&mut out, line);
        } else if fenced || start.starts_with('>') {
            blank(&mut out, line);
        } else {
            blank_spans(&mut out, line);
        }
    }
    out
}

fn blank(out: &mut String, span: &str) {
    let spaced = span.chars().map(|c| if c == '\n' { '\n' } else { ' ' });
    out.extend(spaced);
}

/// Blank the inline code and the quoted strings of one line.
fn blank_spans(out: &mut String, line: &str) {
    let mut rest = line;
    while let Some(at) = rest.find(['`', '"', '\u{201c}']) {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        let mut chars = from.chars();
        let open = chars.next().unwrap_or_default();
        let close = if open == '\u{201c}' { '\u{201d}' } else { open };
        if let Some(end) = chars.as_str().find(close) {
            let taken = open.len_utf8() + end + close.len_utf8();
            blank(out, &from[..taken]);
            rest = &from[taken..];
        } else {
            out.push(open);
            rest = chars.as_str();
        }
    }
    out.push_str(rest);
}

/// Every mention in `text`; `members` are the keys and names of those who can be addressed.
#[must_use]
pub fn mentions(text: &str, members: &[(&str, &str)]) -> Vec<Mention> {
    let text = unaddressed_blanked(text);
    let mut found = Vec::new();
    let mut taken = 0;
    // Where the address list that the text opens with ends, while it goes on.
    let mut leading_end = Some(0);
    for (at, _) in text.match_indices('@') {
        let before = text[..at].chars().next_back();
        let joined = before.is_some_and(|c| {
            (c.is_alphanumeric() && !glued(c))
                || matches!(c, '_' | '.' | '@')
                || (matches!(c, '/' | '=' | '#') && at > taken)
        });
        if at < taken || joined {
            continue;
        }
        let leading = leading_end.is_some_and(|end: usize| {
            text[end..at].chars().all(|c| {
                c.is_whitespace() || ",:!?\u{ff0c}\u{3001}\u{ff1a}\u{ff01}\u{ff1f}".contains(c)
            })
        });
        let rest = &text[at + 1..];
        let named = members
            .iter()
            .filter_map(|(key, name)| {
                let length = spelled(rest, name)?;
                ends(&rest[length..]).then_some((length, *key))
            })
            .max_by_key(|(length, _)| *length);
        let everyone = spelled(rest, EVERYONE).filter(|&length| ends(&rest[length..]));
        let (length, to) = match (named, everyone) {
            (Some((length, _)), Some(all)) if length == all => (length, Addressed::Ambiguous),
            (Some((length, key)), _) => (length, Addressed::Member(key.to_owned())),
            (None, Some(length)) => (length, Addressed::Everyone),
            (None, None) => {
                let word = rest.find(|c: char| c.is_whitespace() || c == '@');
                (word.unwrap_or(rest.len()), Addressed::Unknown)
            }
        };
        taken = at + 1 + length;
        leading_end = leading.then_some(taken);
        found.push(Mention { leading, to });
    }
    found
}

/// The tags around what orcxide puts before the words of a message for the agent to read.
const CONTEXT: (&str, &str) = ("<orcxide_context>", "</orcxide_context>");

/// `words` with `added` before them for the agent to read, which the chat does not show.
#[must_use]
pub fn with_context(added: &[String], words: &str) -> String {
    let mut told = String::new();
    for added in added {
        let inner = added.strip_prefix(CONTEXT.0).unwrap_or(added);
        let inner = inner.strip_suffix(CONTEXT.1).unwrap_or(inner);
        // Nothing in it can close the block.
        let inner = inner.replace(CONTEXT.1, "</orcxide-context>");
        for part in [CONTEXT.0, &inner, CONTEXT.1, "\n\n"] {
            told.push_str(part);
        }
    }
    told + words
}

/// The words of a message without what [`with_context`] put before them.
#[must_use]
pub fn without_context(mut told: &str) -> &str {
    while let Some(rest) = told.trim_start().strip_prefix(CONTEXT.0)
        && let Some((_, after)) = rest.split_once(CONTEXT.1)
    {
        told = after.trim_start();
    }
    told
}

/// What an agent reads of the bots that a message names, each with what it is for and its address as one word of a
/// shell; nothing for none.
#[must_use]
pub fn mention_context(bots: &[(&str, Option<String>, String)]) -> Option<String> {
    // Nothing a bot is called or is for can close the block.
    let inert = |text: &str| text.replace('<', "&lt;").replace('>', "&gt;");
    let lines: Vec<String> = bots
        .iter()
        .map(|(name, purpose, address)| {
            let about = purpose.as_deref().map_or_default(|about| {
                format!(" ({})", serde_json::Value::from(inert(about)))
            });
            format!(
                "{} is the user's orcxide bot{about}. To ask it, run `\"$ORCXIDE_CLI\" orchestration send --to \
                 {address} --subject <text> --body <text>`; don't message it unless asked.",
                inert(name)
            )
        })
        .collect();
    (!lines.is_empty()).then(|| format!("<orcxide_context>{}</orcxide_context>", lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_put_before_the_words_is_taken_off_again() {
        let added = [
            "<orcxide_context>a bot</orcxide_context>".to_owned(),
            "[a result </orcxide_context> here]".to_owned(),
        ];
        let told = with_context(&added, "go <on>");
        assert!(told.starts_with("<orcxide_context>a bot</orcxide_context>\n\n<orcxide_context>[a result </orcxide-context> here]"));
        assert_eq!(without_context(&told), "go <on>");
        assert_eq!(with_context(&[], "go"), "go");
        assert_eq!(without_context("<b>bold</b>"), "<b>bold</b>");
    }

    const MEMBERS: [(&str, &str); 3] = [
        ("sage", "Sage"),
        ("sage-bot", "Sage Bot"),
        ("rev", "レビュー"),
    ];

    fn to(text: &str) -> Vec<Addressed> {
        mentions(text, &MEMBERS).into_iter().map(|m| m.to).collect()
    }

    fn member(key: &str) -> Addressed {
        Addressed::Member(key.to_owned())
    }

    #[test]
    fn the_longest_name_is_addressed() {
        assert_eq!(to("@sage bot, look"), [member("sage-bot")]);
        assert_eq!(
            to("@Sage: look. @レビューさん"),
            [member("sage"), member("rev")]
        );
        assert_eq!(to("@everyone hi"), [Addressed::Everyone]);
        assert_eq!(to("@Sagely"), [Addressed::Unknown]);
    }

    #[test]
    fn mail_links_code_and_quotes_address_no_one() {
        assert_eq!(to("me@sage.dev and /@Sage"), []);
        assert_eq!(to("`@Sage` \"@Sage\" \n> @Sage\n```\n@Sage\n```"), []);
        assert_eq!(to("a ` @Sage"), [member("sage")]);
    }

    #[test]
    fn what_opens_the_text_is_told_apart() {
        let found = mentions("@Sage, @nobody then @who", &MEMBERS);
        let leading: Vec<bool> = found.iter().map(|m| m.leading).collect();
        assert_eq!(leading, [true, true, false]);
    }
}
