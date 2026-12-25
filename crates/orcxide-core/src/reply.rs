// The quote a reply sends and how it is read back are ported from Orca (https://github.com/stablyai/orca), commit
// 2f15851a3:
//   src/renderer/src/components/native-chat/composer/reply/native-chat-reply-quote.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Answering an earlier message: the quote of it that goes before the words.

/// Enough to know the message again without sending it again, in characters.
const LONGEST: usize = 500;

const AGENT_HEAD: &str = "> Replying to the earlier message from ";
const OWN_HEAD: &str = "> Replying to my earlier message:";

/// A quote that stands at the start of what was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quoted<'a> {
    /// The name of the agent that was answered; none when the writer answered themself.
    pub agent: Option<&'a str>,
    pub excerpt: String,
    /// The words exactly as typed.
    pub rest: &'a str,
}

/// The quote at the start of `text`, when it is a reply.
#[must_use]
pub fn quoted_reply(text: &str) -> Option<Quoted<'_>> {
    let mut lines = text.split_inclusive('\n');
    let head = lines.next()?;
    let first = head.trim_end_matches(['\n', '\r']);
    let agent = first
        .strip_prefix(AGENT_HEAD)
        .and_then(|rest| rest.strip_suffix(':'))
        .filter(|name| !name.is_empty());
    if agent.is_none() && first != OWN_HEAD {
        return None;
    }
    let mut end = head.len();
    let mut excerpt = Vec::new();
    for line in lines {
        let Some(quoted) = line.strip_prefix('>') else {
            break;
        };
        end += line.len();
        let quoted = quoted.trim_end_matches(['\n', '\r']);
        excerpt.push(quoted.strip_prefix(' ').unwrap_or(quoted));
    }
    // A heading alone is just words.
    if excerpt.is_empty() {
        return None;
    }
    // The indentation of a first line of code stays.
    let blank = excerpt.iter().take_while(|l| l.trim().is_empty()).count();
    let rest = &text[end..];
    Some(Quoted {
        agent,
        excerpt: excerpt[blank..].join("\n").trim_end().to_owned(),
        rest: rest
            .strip_prefix("\r\n")
            .or_else(|| rest.strip_prefix('\n'))
            .unwrap_or(rest),
    })
}

/// The words of a message that a reply to it quotes: without an earlier quote, the fences of code and the marks of
/// headings, quotes and lists, cut to 500 characters.
#[must_use]
pub fn reply_excerpt(text: &str) -> String {
    let own = quoted_reply(text).map_or(text, |quoted| quoted.rest);
    let mut lines: Vec<&str> = Vec::new();
    let mut fenced = false;
    for line in own.lines() {
        let row = line.trim_start();
        if row.starts_with("```") || row.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        let words = if fenced { line } else { unmarked(line) };
        if !lines.is_empty() {
            lines.push(words);
        } else if !words.trim().is_empty() {
            lines.push(if fenced { words } else { words.trim_start() });
        }
    }
    let kept = lines.join("\n");
    let kept = kept.trim_end();
    if kept.chars().count() <= LONGEST {
        return kept.to_owned();
    }
    let cut: String = kept.chars().take(LONGEST - 1).collect();
    format!("{}…", cut.trim_end())
}

/// The line without the mark it starts with.
fn unmarked(line: &str) -> &str {
    let row = line.trim_start();
    if line.len() - row.len() > 3 {
        return line;
    }
    let headed = row.trim_start_matches('#');
    if headed.len() < row.len() && row.len() - headed.len() <= 6 && headed.starts_with(' ') {
        return headed.trim_start();
    }
    if let Some(rest) = row.strip_prefix('>') {
        return rest.trim_start();
    }
    ["- ", "* ", "+ "]
        .iter()
        .find_map(|mark| row.strip_prefix(mark))
        .map_or(line, str::trim_start)
}

/// `text` after a quote of the message it answers; `agent` names who wrote that, unless the writer did.
#[must_use]
pub fn with_reply(text: &str, agent: Option<&str>, excerpt: &str) -> String {
    let quoted: Vec<String> = excerpt
        .lines()
        .map(|line| {
            if line.trim().is_empty() {
                ">".to_owned()
            } else {
                format!("> {line}")
            }
        })
        .collect();
    let quoted = if quoted.is_empty() {
        ">".to_owned()
    } else {
        quoted.join("\n")
    };
    let head = agent.map_or_else(
        || OWN_HEAD.to_owned(),
        |name| format!("{AGENT_HEAD}{name}:"),
    );
    if text.trim().is_empty() {
        format!("{head}\n{quoted}")
    } else {
        format!("{head}\n{quoted}\n\n{text}")
    }
}

#[cfg(test)]
mod tests {
    use super::{quoted_reply, reply_excerpt, with_reply};

    #[test]
    fn a_reply_is_written_and_read_back() {
        let sent = with_reply("and then?\nmore", Some("Claude"), "one\n\ntwo");
        assert_eq!(
            sent,
            "> Replying to the earlier message from Claude:\n> one\n>\n> two\n\nand then?\nmore"
        );
        let read = quoted_reply(&sent).expect("a reply");
        assert_eq!(
            (read.agent, read.excerpt.as_str(), read.rest),
            (Some("Claude"), "one\n\ntwo", "and then?\nmore")
        );
        let own = with_reply("", None, "said");
        assert_eq!(own, "> Replying to my earlier message:\n> said");
        assert_eq!(
            quoted_reply(&own).map(|q| (q.agent, q.rest)),
            Some((None, ""))
        );
        assert_eq!(quoted_reply("> Replying to my earlier message:"), None);
        assert_eq!(quoted_reply("> a quote"), None);
    }

    #[test]
    fn an_excerpt_has_the_words_without_the_marks() {
        assert_eq!(
            reply_excerpt("\n## Done\n- one\n```sh\n  make\n```\n> old"),
            "Done\none\n  make\nold"
        );
        let again = with_reply("new words", None, "old words");
        assert_eq!(reply_excerpt(&again), "new words");
        let long = reply_excerpt(&"é".repeat(600));
        assert_eq!(long.chars().count(), 500);
        assert!(long.ends_with('…'));
    }
}
