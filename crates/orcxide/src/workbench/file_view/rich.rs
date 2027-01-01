// What the buttons and commands over a Markdown block do follows Orca (https://github.com/stablyai/orca), commit
// 219953a35ee6:
//   src/renderer/src/components/editor/rich-markdown/commands/RichMarkdownToolbar.tsx
//   src/renderer/src/components/editor/rich-markdown/commands/rich-markdown-slash-command-catalog.tsx
//   src/renderer/src/components/editor/rich-markdown/commands/rich-markdown-slash-command-primitives.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The formatting of the rich editor of Orca, as changes of the source of a block: each takes the text and what is
//! selected in it, and gives the text with what is selected afterwards.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    /// A plain paragraph.
    Text,
    Heading(usize),
    Bold,
    Italic,
    Strike,
    Bullet,
    Numbered,
    Check,
    Quote,
    Link,
    CodeBlock,
    Math,
    Divider,
    Section,
    Table,
    Mermaid,
    InlineMath,
    Emoji,
    Image,
}

/// A row of the slash menu of Orca: its group, name, other words it is found by, and what it does.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Block {
    pub(super) group: &'static str,
    pub(super) name: &'static str,
    aliases: &'static [&'static str],
    pub(super) about: &'static str,
    pub(super) command: Command,
}

macro_rules! blocks {
    ($(($group:literal, $name:literal, $aliases:expr, $about:literal, $command:expr)),* $(,)?) => {
        &[$(Block { group: $group, name: $name, aliases: &$aliases, about: $about, command: $command }),*]
    };
}

/// In the order of Orca's.
pub(super) const BLOCKS: &[Block] = blocks![
    (
        "Headings",
        "Heading 1",
        ["h1", "title"],
        "Large section heading.",
        Command::Heading(1)
    ),
    (
        "Headings",
        "Heading 2",
        ["h2"],
        "Medium section heading.",
        Command::Heading(2)
    ),
    (
        "Headings",
        "Heading 3",
        ["h3"],
        "Small section heading.",
        Command::Heading(3)
    ),
    (
        "Headings",
        "Heading 4",
        ["h4"],
        "Nested section heading.",
        Command::Heading(4)
    ),
    (
        "Headings",
        "Heading 5",
        ["h5"],
        "Deep section heading.",
        Command::Heading(5)
    ),
    (
        "Basic blocks",
        "Quote",
        ["blockquote"],
        "Insert a blockquote.",
        Command::Quote
    ),
    (
        "Basic blocks",
        "Numbered List",
        ["ordered", "ol"],
        "Create an ordered list.",
        Command::Numbered
    ),
    (
        "Basic blocks",
        "Bullet List",
        ["bullet", "ul"],
        "Create an unordered list.",
        Command::Bullet
    ),
    (
        "Basic blocks",
        "Check List",
        ["todo", "task", "checkbox"],
        "Create a checklist.",
        Command::Check
    ),
    (
        "Basic blocks",
        "Paragraph",
        ["plain"],
        "Start a normal paragraph.",
        Command::Text
    ),
    (
        "Basic blocks",
        "Toggle Text",
        ["details", "collapse", "toggle-text"],
        "Create a collapsible text section.",
        Command::Section
    ),
    (
        "Basic blocks",
        "Code Block",
        ["snippet"],
        "Insert a fenced code block.",
        Command::CodeBlock
    ),
    (
        "Basic blocks",
        "Divider",
        ["rule", "hr"],
        "Insert a horizontal rule.",
        Command::Divider
    ),
    (
        "Advanced",
        "Table",
        ["grid", "columns", "rows"],
        "Insert a 3x3 markdown table.",
        Command::Table
    ),
    (
        "Advanced",
        "Mermaid Diagram",
        ["diagram", "flowchart", "chart", "graph"],
        "Insert a Mermaid fenced block.",
        Command::Mermaid
    ),
    (
        "Advanced",
        "Inline Math",
        ["latex", "equation", "formula"],
        "Insert inline LaTeX math.",
        Command::InlineMath
    ),
    (
        "Advanced",
        "Math Block",
        ["display math", "latex block", "equation block"],
        "Insert display LaTeX math.",
        Command::Math
    ),
    (
        "Media",
        "Image",
        ["img"],
        "Insert an image from your computer.",
        Command::Image
    ),
    (
        "Others",
        "Emoji",
        ["smile", "reaction", "icon"],
        "Insert a plain Unicode emoji.",
        Command::Emoji
    ),
];

/// The most letters of what is typed after a slash, as in Orca.
const LONGEST: usize = 64;

/// Where the slash is that the cursor at `at` types a command after, and what is typed: one that starts its line,
/// after the marks of a list, a heading or a quote.
pub(super) fn slash(text: &str, at: usize) -> Option<(usize, &str)> {
    // Code and math are as they are written.
    if ["```", "~~~", "$$"]
        .iter()
        .any(|fence| text.trim_start().starts_with(fence))
    {
        return None;
    }
    let start = text[..at].rfind('\n').map_or(0, |at| at + 1);
    let line = text[start..at].trim_start_matches([' ', '\t', '>']);
    let line = line[block_mark(line).0..].trim_start();
    let query = line.strip_prefix('/')?;
    let typed = query
        .chars()
        .all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    (typed && query.chars().count() <= LONGEST).then(|| (at - query.len() - 1, query))
}

/// The rows that `query` leaves, by their names in English or as `translated` says them, and the other words.
pub(super) fn offered(
    query: &str,
    text: &str,
    translated: impl Fn(&'static str) -> &'static str,
) -> Vec<&'static Block> {
    let query = query.to_lowercase();
    BLOCKS
        .iter()
        .filter(|block| allowed(block.command, text))
        .filter(|block| {
            let mut words = vec![translated(block.name), block.name];
            words.extend(block.aliases);
            words.join(" ").to_lowercase().contains(&query)
        })
        .collect()
}

/// What a table cell cannot hold, as in Orca.
pub(super) fn allowed(command: Command, text: &str) -> bool {
    let table = text.trim_start().starts_with('|');
    !table
        || !matches!(
            command,
            Command::Heading(_)
                | Command::CodeBlock
                | Command::Math
                | Command::Divider
                | Command::Section
                | Command::Table
                | Command::Mermaid
        )
}

/// `text` after `command`, with what is then selected.
pub(super) fn apply(
    command: Command,
    text: &str,
    selected: Range<usize>,
) -> (String, Range<usize>) {
    match command {
        Command::Bold => mark(text, selected, "**"),
        Command::Italic => mark(text, selected, "*"),
        Command::Strike => mark(text, selected, "~~"),
        Command::Link => link(text, selected),
        Command::Text
        | Command::Heading(_)
        | Command::Bullet
        | Command::Numbered
        | Command::Check
        | Command::Quote => lines(command, text, selected),
        Command::CodeBlock => fence(text, selected, "```", "```"),
        Command::Math => fence(text, selected, "$$", "$$"),
        Command::Divider => insert_block(text, selected, "---\n", 4),
        Command::Section => {
            let section = "<details>\n<summary></summary>\n\n</details>";
            insert_block(text, selected, section, "<details>\n<summary>".len())
        }
        Command::Mermaid => {
            let chart = "```mermaid\ngraph TD\n  A[Start] --> B[End]\n```";
            insert_block(text, selected, chart, "```mermaid\n".len())
        }
        Command::InlineMath => {
            let picked = &text[selected.clone()];
            let latex = if picked.is_empty() { "x" } else { picked };
            let mut new = text.to_owned();
            new.replace_range(selected.clone(), &format!("${latex}$"));
            let start = selected.start + 1;
            (new, start..start + latex.len())
        }
        Command::Emoji => {
            let mut new = text.to_owned();
            new.replace_range(selected.clone(), "🙂");
            let at = selected.start + "🙂".len();
            (new, at..at)
        }
        // A picture is picked first, which is done by the window.
        Command::Image => (text.to_owned(), selected),
        Command::Table => {
            let table = "|   |   |   |\n| --- | --- | --- |\n|   |   |   |\n|   |   |   |";
            insert_block(text, selected, table, 2)
        }
    }
}

/// How many times `mark` is there in a row before `at`, and after `end`.
fn around(text: &str, selected: &Range<usize>, mark: char) -> usize {
    let before = text[..selected.start].chars().rev();
    let after = text[selected.end..].chars();
    let before = before.take_while(|c| *c == mark).count();
    before.min(after.take_while(|c| *c == mark).count())
}

/// Put `mark` around what is selected, or take it away where it is there.
fn mark(text: &str, selected: Range<usize>, mark: &str) -> (String, Range<usize>) {
    let picked = &text[selected.clone()];
    // A mark beside a space does not mark anything.
    let start = selected.start + picked.len() - picked.trim_start().len();
    let end = start + picked.trim().len();
    let letter = mark.chars().next().unwrap_or('*');
    // Marks that are part of what is selected count as being around it.
    let inner = &text[start..end];
    let led = inner.len() - inner.trim_start_matches(letter).len();
    let trailed = inner.len() - inner.trim_end_matches(letter).len();
    let (start, end) = if led + trailed < inner.len() {
        (start + led, end - trailed)
    } else {
        (start, end)
    };
    let found = around(text, &(start..end), letter);
    // Two stars are bold and one italic; three are both.
    let there = if mark == "*" {
        found % 2 == 1
    } else {
        found >= mark.len()
    };
    let mut new = text.to_owned();
    if there {
        new.replace_range(end..end + mark.len(), "");
        new.replace_range(start - mark.len()..start, "");
        (new, start - mark.len()..end - mark.len())
    } else {
        new.insert_str(end, mark);
        new.insert_str(start, mark);
        (new, start + mark.len()..end + mark.len())
    }
}

/// `[text](address)`: what is selected is the text, and the cursor goes where something is missing. The link that the
/// cursor is in is taken away instead.
fn link(text: &str, selected: Range<usize>) -> (String, Range<usize>) {
    for (close, _) in text.match_indices("](") {
        let (Some(open), Some(length)) = (text[..close].rfind('['), text[close..].find(')')) else {
            continue;
        };
        let end = close + length + 1;
        // A picture is not a link.
        if open <= selected.start && selected.end <= end && !text[..open].ends_with('!') {
            let words = text[open + 1..close].to_owned();
            let mut new = text.to_owned();
            new.replace_range(open..end, &words);
            return (new, open..open + words.len());
        }
    }
    let words = &text[selected.clone()];
    let mut new = text.to_owned();
    new.replace_range(selected.clone(), &format!("[{words}]()"));
    let at = if words.is_empty() {
        selected.start + 1
    } else {
        selected.start + words.len() + 3
    };
    (new, at..at)
}

/// The lines that `selected` touches.
fn touched(text: &str, selected: &Range<usize>) -> Range<usize> {
    let start = text[..selected.start].rfind('\n').map_or(0, |at| at + 1);
    // A selection that ends at the start of a line does not take that line.
    let last = if selected.end > selected.start && text[..selected.end].ends_with('\n') {
        selected.end - 1
    } else {
        selected.end
    };
    let end = text[last..].find('\n').map_or(text.len(), |at| last + at);
    start..end
}

/// The length of the mark of a heading or of a list item at the start of `line`, and which it is.
fn block_mark(line: &str) -> (usize, Option<Command>) {
    let hashes = line.len() - line.trim_start_matches('#').len();
    if (1..=6).contains(&hashes) && line[hashes..].starts_with(' ') {
        return (hashes + 1, Some(Command::Heading(hashes)));
    }
    if let Some(rest) = ["- ", "* ", "+ "]
        .iter()
        .find_map(|mark| line.strip_prefix(mark))
    {
        return if ["[ ] ", "[x] ", "[X] "].iter().any(|b| rest.starts_with(b)) {
            (6, Some(Command::Check))
        } else {
            (2, Some(Command::Bullet))
        };
    }
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits > 0 && (line[digits..].starts_with(". ") || line[digits..].starts_with(") ")) {
        return (digits + 2, Some(Command::Numbered));
    }
    (0, None)
}

/// Give the touched lines the mark of `command`, or take it away when they all have it.
fn lines(command: Command, text: &str, selected: Range<usize>) -> (String, Range<usize>) {
    let range = touched(text, &selected);
    let old: Vec<&str> = text[range.clone()].split('\n').collect();
    // An empty line among others is left as it is, but for a quote, which it would end.
    let marked = |line: &str| old.len() == 1 || !line.trim().is_empty();
    let has = |line: &&str| {
        let indent = line.len() - line.trim_start().len();
        match command {
            Command::Quote => line[indent..].starts_with('>'),
            _ => block_mark(&line[indent..]).1 == Some(command),
        }
    };
    let off = command != Command::Text && old.iter().filter(|l| marked(l)).all(has);
    let mut number = 0;
    let new: Vec<String> = old
        .iter()
        .map(|line| {
            if command == Command::Quote {
                let indent = line.len() - line.trim_start().len();
                let (indent, rest) = line.split_at(indent);
                return match rest.strip_prefix('>') {
                    Some(rest) if off => {
                        format!("{indent}{}", rest.strip_prefix(' ').unwrap_or(rest))
                    }
                    Some(_) => (*line).to_owned(),
                    None if off => (*line).to_owned(),
                    None => format!("> {line}"),
                };
            }
            if !marked(line) {
                return (*line).to_owned();
            }
            let indent = line.len() - line.trim_start().len();
            let (indent, rest) = line.split_at(indent);
            let rest = &rest[block_mark(rest).0..];
            let mark = match command {
                _ if off => String::new(),
                Command::Heading(level) => format!("{} ", "#".repeat(level)),
                Command::Bullet => "- ".to_owned(),
                Command::Check => "- [ ] ".to_owned(),
                Command::Numbered => {
                    number += 1;
                    format!("{number}. ")
                }
                _ => String::new(),
            };
            // A heading is not one when it is indented far.
            let indent = if matches!(command, Command::Heading(_)) {
                ""
            } else {
                indent
            };
            format!("{indent}{mark}{rest}")
        })
        .collect();
    let joined = new.join("\n");
    let mut whole = text.to_owned();
    whole.replace_range(range.clone(), &joined);
    let selected = if selected.is_empty() {
        // The cursor stays in front of what it was in front of.
        let from_end = range.end.saturating_sub(selected.start);
        let mut at = range.start + joined.len().saturating_sub(from_end);
        while !whole.is_char_boundary(at) {
            at -= 1;
        }
        at..at
    } else {
        range.start..range.start + joined.len()
    };
    (whole, selected)
}

/// Put the touched lines between `open` and `close`, or take those away where they are around the block.
fn fence(text: &str, selected: Range<usize>, open: &str, close: &str) -> (String, Range<usize>) {
    let whole = text.trim_end();
    if let Some((first, rest)) = whole.split_once('\n')
        && first.starts_with(open)
        && let Some(body) = rest.strip_suffix(close)
    {
        let body = body.strip_suffix('\n').unwrap_or(body);
        return (body.to_owned(), 0..body.len());
    }
    let range = touched(text, &selected);
    let body = &text[range.clone()];
    let mut new = text.to_owned();
    new.replace_range(range.clone(), &format!("{open}\n{body}\n{close}"));
    let start = range.start + open.len() + 1;
    (new, start..start + body.len())
}

/// Put `block` on lines of its own: in place of an empty line where the cursor is, or else after it, with an empty
/// line between it and the text. `cursor` is where in the block the cursor goes.
fn insert_block(
    text: &str,
    selected: Range<usize>,
    block: &str,
    cursor: usize,
) -> (String, Range<usize>) {
    let line = touched(text, &(selected.end..selected.end));
    let at = if text[line.clone()].trim().is_empty() {
        line
    } else {
        line.end..line.end
    };
    let before = &text[..at.start];
    let lead = match before {
        "" => "",
        _ if before.ends_with("\n\n") => "",
        _ if before.ends_with('\n') => "\n",
        _ => "\n\n",
    };
    let after = &text[at.end..];
    let trail = match after {
        "" => "",
        _ if after.starts_with("\n\n") => "",
        _ if after.starts_with('\n') => "\n",
        _ => "\n\n",
    };
    let mut new = text.to_owned();
    new.replace_range(at.clone(), &format!("{lead}{block}{trail}"));
    let cursor = at.start + lead.len() + cursor;
    (new, cursor..cursor)
}

#[cfg(test)]
mod tests {
    use super::{Command, allowed, apply, offered, slash};

    /// `before` with its selection between `«` and `»`, or its cursor at `|`.
    fn run(command: Command, before: &str) -> String {
        let marked = (before.find('«'), before.find('»'));
        let (text, selected) = if let (Some(open), Some(close)) = marked {
            let text = before.replace(['«', '»'], "");
            (text, open..close - '«'.len_utf8())
        } else {
            let at = before.find('^').expect("a cursor");
            (before.replacen('^', "", 1), at..at)
        };
        let (mut new, selected) = apply(command, &text, selected);
        if selected.is_empty() {
            new.insert(selected.start, '^');
        } else {
            new.insert(selected.end, '»');
            new.insert(selected.start, '«');
        }
        new
    }

    #[test]
    fn marks_go_around_what_is_selected_and_away_again() {
        assert_eq!(run(Command::Bold, "a «word » here"), "a **«word»**  here");
        assert_eq!(run(Command::Bold, "a **«word»** here"), "a «word» here");
        assert_eq!(run(Command::Bold, "a «**word**» here"), "a «word» here");
        assert_eq!(run(Command::Italic, "**«word»**"), "***«word»***");
        assert_eq!(run(Command::Italic, "***«word»***"), "**«word»**");
        assert_eq!(run(Command::Strike, "x^"), "x~~^~~");
        assert_eq!(run(Command::Strike, "x~~^~~"), "x^");
        assert_eq!(run(Command::Link, "see «this»"), "see [this](^)");
        assert_eq!(run(Command::Link, "see ^"), "see [^]()");
        assert_eq!(run(Command::Link, "see [th^is](a.md)."), "see «this».");
    }

    #[test]
    fn lines_take_and_lose_the_marks_of_headings_and_lists() {
        assert_eq!(run(Command::Heading(2), "Ti^tle"), "## Ti^tle");
        assert_eq!(run(Command::Heading(2), "## Ti^tle"), "Ti^tle");
        assert_eq!(run(Command::Heading(1), "- Ti^tle"), "# Ti^tle");
        assert_eq!(run(Command::Text, "### Ti^tle"), "Ti^tle");
        assert_eq!(run(Command::Numbered, "«- a\n- b»"), "«1. a\n2. b»");
        assert_eq!(
            run(Command::Check, "«1. a\n\n  b»"),
            "«- [ ] a\n\n  - [ ] b»"
        );
        assert_eq!(run(Command::Bullet, "«- a\n- b»"), "«a\nb»");
        assert_eq!(run(Command::Quote, "«a\n\nb»\nc"), "«> a\n> \n> b»\nc");
        assert_eq!(run(Command::Quote, "> a^"), "a^");
        assert_eq!(run(Command::Bullet, "one\ntw^o"), "one\n- tw^o");
    }

    #[test]
    fn a_slash_at_the_start_of_a_line_asks_for_a_block() {
        assert_eq!(slash("/", 1), Some((0, "")));
        assert_eq!(slash("a\n  /he", 7), Some((4, "he")));
        assert_eq!(slash("- /todo", 7), Some((2, "todo")));
        assert_eq!(slash("> /q", 4), Some((2, "q")));
        assert_eq!(slash("a /b", 4), None);
        assert_eq!(slash("/a b", 4), None);
        assert_eq!(slash("```\n/x", 6), None);
        let names = |query, text| {
            let found = offered(query, text, |name| name);
            found.iter().map(|block| block.name).collect::<Vec<_>>()
        };
        assert_eq!(names("h2", ""), ["Heading 2"]);
        assert_eq!(names("latex", ""), ["Inline Math", "Math Block"]);
        assert_eq!(names("table", "| a |"), Vec::<&str>::new());
        assert_eq!(run(Command::InlineMath, "^"), "$«x»$");
        assert_eq!(run(Command::Emoji, "a ^"), "a 🙂^");
        assert_eq!(
            run(Command::Mermaid, "^"),
            "```mermaid\n^graph TD\n  A[Start] --> B[End]\n```"
        );
    }

    #[test]
    fn blocks_are_put_on_lines_of_their_own() {
        assert_eq!(run(Command::CodeBlock, "le^t a;"), "```\n«let a;»\n```");
        assert_eq!(run(Command::CodeBlock, "```rs\nlet^ a;\n```"), "«let a;»");
        assert_eq!(run(Command::Math, "x^"), "$$\n«x»\n$$");
        assert_eq!(run(Command::Divider, "Wo^rds"), "Words\n\n---\n^");
        assert_eq!(
            run(Command::Table, "^"),
            "| ^  |   |   |\n| --- | --- | --- |\n|   |   |   |\n|   |   |   |"
        );
        assert_eq!(
            run(Command::Section, "a^\nb"),
            "a\n\n<details>\n<summary>^</summary>\n\n</details>\n\nb"
        );
        assert!(!allowed(Command::Table, "| a |\n| - |"));
        assert!(allowed(Command::Bold, "| a |\n| - |"));
    }
}
