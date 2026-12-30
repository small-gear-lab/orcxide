// Which `$`, `\(` and `\[` of a chat are math follows Orca (https://github.com/stablyai/orca), commit ff0a65441080:
//   src/shared/markdown/markdown-math-rules.ts
//   src/shared/markdown/chat-markdown-math.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The math of a chat, told apart from prices, variables and citations, and written so that the Markdown view reads
//! it: `$…$` in a line, `$$` fences for what stands alone, and `\$` for every other dollar.

use std::ops::Range;

use markdown::mdast::Node;

/// `text` with its math written as Markdown knows it, and its other dollar signs escaped.
pub(super) fn chat_math(text: &str) -> String {
    if !text.contains('$') && !text.contains("\\(") && !text.contains("\\[") {
        return text.to_owned();
    }
    let kept = protected(text);
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut at) = (0, 0);
    while at < text.len() {
        if let Some(range) = kept.iter().find(|range| range.contains(&at)) {
            at = range.end;
            continue;
        }
        let rest = &text[at..];
        let found = if rest.starts_with('$') {
            let run = rest.len() - rest.trim_start_matches('$').len();
            let found = dollars(text, at, run);
            if found.is_none() {
                out.push_str(&text[copied..at]);
                out.push_str(&"\\$".repeat(run));
                at += run;
                copied = at;
                continue;
            }
            found
        } else if rest.starts_with("\\(") || rest.starts_with("\\[") {
            backslashed(text, at)
        } else if let Some(after) = rest.strip_prefix('\\') {
            // What is escaped opens nothing.
            at += 1 + after.chars().next().map_or(0, char::len_utf8);
            continue;
        } else {
            None
        };
        let Some(found) = found else {
            at += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        };
        out.push_str(&text[copied..at]);
        written(&mut out, text, at, &found);
        at = found.end;
        copied = at;
    }
    out.push_str(&text[copied.min(text.len())..]);
    out
}

/// Where a dollar is only a dollar: code, HTML and addresses.
fn protected(text: &str) -> Vec<Range<usize>> {
    fn find(node: &Node, text: &str, into: &mut Vec<Range<usize>>) {
        let kept = match node {
            Node::Code(_) | Node::InlineCode(_) | Node::Html(_) | Node::Definition(_) => true,
            // An address that stands for itself.
            Node::Link(link) => link
                .position
                .as_ref()
                .is_some_and(|place| !text[place.start.offset..].starts_with('[')),
            _ => false,
        };
        if kept && let Some(place) = node.position() {
            into.push(place.start.offset..place.end.offset);
            return;
        }
        for child in node.children().into_iter().flatten() {
            find(child, text, into);
        }
    }
    let mut found = Vec::new();
    if let Ok(tree) = markdown::to_mdast(text, &markdown::ParseOptions::gfm()) {
        find(&tree, text, &mut found);
    }
    found
}

struct Math<'a> {
    body: &'a str,
    /// Where the closer ends.
    end: usize,
    /// The opener may stand for a display of its own.
    displays: bool,
}

/// Write the math `found` at `at`.
fn written(out: &mut String, text: &str, at: usize, found: &Math<'_>) {
    let line = text[..at].rfind('\n').map_or(0, |end| end + 1);
    let indent = &text[line..at];
    let after = &text[found.end..];
    let after = after.split('\n').next().unwrap_or_default();
    if found.displays && indent.trim().is_empty() && after.trim().is_empty() {
        out.push_str("$$\n");
        for body in found.body.trim().lines() {
            out.push_str(indent);
            out.push_str(body.trim());
            out.push('\n');
        }
        out.push_str(indent);
        out.push_str("$$");
    } else {
        let body = found.body.replace('\n', " ");
        out.push('$');
        out.push_str(body.trim());
        out.push('$');
    }
}

/// The math between `\(` and `\)`, or `\[` and `\]`.
fn backslashed(text: &str, at: usize) -> Option<Math<'_>> {
    let display = text[at..].starts_with("\\[");
    let closer = if display { "\\]" } else { "\\)" };
    let from = at + 2;
    let mut to = from;
    loop {
        let rest = &text[to..];
        if rest.starts_with(closer) {
            break;
        }
        let next = rest.chars().next()?;
        if next == '`' || next == '\n' && (!display || blank_follows(rest)) {
            return None;
        }
        to += next.len_utf8();
        if next == '\\' {
            to += text[to..].chars().next().map_or(0, char::len_utf8);
        }
    }
    let body = &text[from..to];
    // `\[1, 2\]` is an escaped citation.
    let citation = display
        && !body.is_empty()
        && body
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_whitespace() || c == ',');
    (!citation && !body.trim().is_empty()).then_some(Math {
        body,
        end: to + 2,
        displays: display,
    })
}

/// Whether the line after the line break that `rest` begins with is blank, which ends a paragraph.
fn blank_follows(rest: &str) -> bool {
    let next = rest[1..].split('\n').next().unwrap_or_default();
    next.trim().is_empty()
}

/// The math that the run of `run` dollars at `at` opens.
fn dollars(text: &str, at: usize, run: usize) -> Option<Math<'_>> {
    let from = at + run;
    let before = text[..at].chars().next_back();
    let single = run == 1;
    if single && rejects_open(before, text[from..].chars().next()) {
        return None;
    }
    let mut price = Price::default();
    let mut to = from;
    loop {
        let rest = &text[to..];
        let next = rest.chars().next()?;
        if next == '$' {
            let closing = rest.len() - rest.trim_start_matches('$').len();
            if closing == run {
                break;
            }
            to += closing;
            continue;
        }
        if next == '`' || next == '\n' && blank_follows(rest) || single && price.takes(next) {
            return None;
        }
        to += next.len_utf8();
        if next == '\\' {
            let escaped = text[to..].chars().next();
            if let Some(escaped) = escaped {
                if single && price.takes(escaped) {
                    return None;
                }
                to += escaped.len_utf8();
            }
        }
    }
    let body = &text[from..to];
    let after = text[to + run..].chars().next();
    if body.trim().is_empty()
        || single && (rejects_close(body.chars().next_back(), after) || is_amount(body))
    {
        return None;
    }
    Some(Math {
        body,
        end: to + run,
        displays: !single,
    })
}

/// Chinese, Japanese and Korean text, with its marks, quotes and dashes: no space parts it from a `$`.
const fn cjk(c: char) -> bool {
    matches!(c, '\u{2010}'..='\u{2027}' | '\u{2e80}'..='\u{d7ff}' | '\u{f900}'..='\u{ffef}')
}

const fn space(c: Option<char>) -> bool {
    matches!(c, None | Some(' ' | '\t' | '\r' | '\n'))
}

/// A `$` before white space, or a price suffix after a digit (`100$,`), does not open math.
fn rejects_open(before: Option<char>, next: Option<char>) -> bool {
    space(next)
        || next.is_some_and(|next| {
            before.is_some_and(|c| c.is_ascii_digit())
                && (cjk(next) || next.is_ascii_punctuation() && !"([{_\\".contains(next))
        })
}

/// Shell variables, prices and route parameters stay as they are.
fn rejects_close(before: Option<char>, next: Option<char>) -> bool {
    space(before)
        || next.is_some_and(|c| c.is_ascii_digit())
        || before.is_some_and(|c| "./(".contains(c) || cjk(c))
            && next.is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '{')
}

/// A number that ends at a space or `!):;?` is a price when a bare word follows, or when a body without TeX is no
/// finished expression.
fn is_amount(body: &str) -> bool {
    let number = body.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ',');
    let amount = body.starts_with(|c: char| c.is_ascii_digit())
        && number.starts_with([' ', '\t', '\r', '\n', '!', ')', ':', ';', '?']);
    if !amount {
        return false;
    }
    let mut price = Price::default();
    if body.chars().any(|c| price.takes(c)) {
        return true;
    }
    let tex = body.contains(['^', '_'])
        || body
            .split('\\')
            .skip(1)
            .any(|after| after.starts_with(|c: char| c.is_ascii_alphabetic()));
    !tex && !finished(body)
}

/// Ends on a term, with its brackets nested. A bare `%` is a comment of TeX that would hide the rest.
fn finished(body: &str) -> bool {
    let term = |c: char| c.is_alphanumeric() || ")]}⟩!%|°…∞.".contains(c);
    let bare_percent = body
        .char_indices()
        .any(|(at, c)| c == '%' && !body[..at].ends_with('\\'));
    if !body.ends_with(term) || bare_percent {
        return false;
    }
    let mut depth = 0_i32;
    for c in body.chars() {
        depth += i32::from("([{⟨".contains(c)) - i32::from(")]}⟩".contains(c));
        if depth < 0 {
            return false;
        }
    }
    depth == 0
}

/// Takes a `$` body one character at a time: whether it starts with an amount and has a run of 3 or more letters
/// outside commands of TeX and groups in braces.
#[derive(Default)]
struct Price {
    lead: Lead,
    braces: u32,
    command: Command,
    letters: u32,
}

#[derive(Default, Clone, Copy)]
enum Lead {
    #[default]
    Start,
    Number,
    Amount,
    Other,
}

#[derive(Default, Clone, Copy)]
enum Command {
    #[default]
    None,
    Escape,
    Name,
}

impl Price {
    fn takes(&mut self, c: char) -> bool {
        match self.lead {
            Lead::Amount => {}
            Lead::Start => {
                self.lead = if c.is_ascii_digit() {
                    Lead::Number
                } else {
                    Lead::Other
                };
                return false;
            }
            Lead::Number => {
                if !c.is_ascii_digit() && c != '.' && c != ',' {
                    let ends = space(Some(c)) || "!):;?".contains(c);
                    self.lead = if ends { Lead::Amount } else { Lead::Other };
                }
                return false;
            }
            Lead::Other => return false,
        }
        match self.command {
            Command::Escape => {
                self.command = if c.is_ascii_alphabetic() {
                    Command::Name
                } else {
                    Command::None
                };
                return false;
            }
            Command::Name if c.is_ascii_alphabetic() => return false,
            Command::Name | Command::None => self.command = Command::None,
        }
        if c == '\\' {
            self.command = Command::Escape;
        } else if c == '{' {
            self.braces += 1;
        } else if c == '}' && self.braces > 0 {
            self.braces -= 1;
        } else if self.braces == 0 && c.is_alphabetic() {
            self.letters += 1;
            return self.letters >= 3;
        }
        self.letters = 0;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::chat_math;

    #[test]
    fn math_is_told_from_prices_variables_and_citations() {
        for (written, read) in [
            ("$x^2$ and \\(a+b\\)", "$x^2$ and $a+b$"),
            ("$$E = mc^2$$", "$$\nE = mc^2\n$$"),
            ("\\[\n\\frac{a}{b}\n\\]", "$$\n\\frac{a}{b}\n$$"),
            ("- \\[x\\]", "- $x$"),
            ("so $$x$$ here", "so $x$ here"),
            ("2$\\pi$", "2$\\pi$"),
            ("costs $5 and $10", "costs \\$5 and \\$10"),
            ("$5 for $x$", "\\$5 for $x$"),
            ("100$, then", "100\\$, then"),
            ("set $HOME and $PATH", "set \\$HOME and \\$PATH"),
            ("users.$id/(.$slug)", "users.\\$id/(.\\$slug)"),
            ("see \\[1, 2\\]", "see \\[1, 2\\]"),
            ("`$a$` and\n```\n$b$\n```", "`$a$` and\n```\n$b$\n```"),
            ("<https://x/$a$>", "<https://x/$a$>"),
            ("a \\$ sign", "a \\$ sign"),
            ("$ x $", "\\$ x \\$"),
        ] {
            assert_eq!(chat_math(written), read, "{written:?}");
        }
    }
}
