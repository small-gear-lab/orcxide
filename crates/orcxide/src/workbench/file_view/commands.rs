// What the operations do, and the keys they have, are those of the editor of Orca on Linux, which is Monaco
// (https://github.com/stablyai/orca at commit f1b33602821c, `src/renderer/src/components/editor/MonacoEditor.tsx`,
// `monaco-editor` 0.57.0: `contrib/comment`, `contrib/linesOperations`, `contrib/multicursor`,
// `contrib/bracketMatching`). The code is orcxide's own.

//! Editing that works on the text and the selections alone.

use std::ops::Range;

/// A selection as byte offsets, and whether the cursor is at its start.
pub(super) type Selection = (Range<usize>, bool);

/// A text after an operation, with its selections, the active one first.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Edit {
    pub(super) text: String,
    pub(super) selections: Vec<Selection>,
}

/// How a language writes comments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Comments {
    line: Option<&'static str>,
    block: Option<(&'static str, &'static str)>,
}

const C_LIKE: Comments = Comments {
    line: Some("//"),
    block: Some(("/*", "*/")),
};

const fn line(token: &'static str) -> Comments {
    Comments {
        line: Some(token),
        block: None,
    }
}

const fn block(open: &'static str, close: &'static str) -> Comments {
    Comments {
        line: None,
        block: Some((open, close)),
    }
}

/// The comments of a language, under the names that [`super::language::detect`] gives.
pub(super) fn comments(language: &str) -> Option<Comments> {
    Some(match language {
        "typescript" | "javascript" | "json" | "jsonl" | "c" | "cpp" | "cuda-cpp" | "csharp"
        | "java" | "kotlin" | "rust" | "go" | "swift" | "zig" | "scala" | "groovy" | "dart"
        | "php" | "proto" | "scss" | "less" | "sol" | "apex" | "systemverilog" | "verilog"
        | "objective-c" | "typst" | "glimmer-js" | "glimmer-ts" | "wgsl" | "pascaligo" => C_LIKE,
        "css" => block("/*", "*/"),
        "html" | "xml" | "markdown" | "quarto" | "vue" | "svelte" | "astro" | "liquid"
        | "handlebars" => block("<!--", "-->"),
        "twig" => block("{#", "#}"),
        "python" => Comments {
            line: Some("#"),
            block: Some(("\"\"\"", "\"\"\"")),
        },
        "powershell" => Comments {
            line: Some("#"),
            block: Some(("<#", "#>")),
        },
        "shell" | "yaml" | "ruby" | "dockerfile" | "makefile" | "cmake" | "r" | "perl" | "ini"
        | "dotenv" | "graphql" | "elixir" | "hcl" | "coffeescript" | "julia" | "tcl" | "nim" => {
            line("#")
        }
        "sql" => Comments {
            line: Some("--"),
            block: Some(("/*", "*/")),
        },
        "lua" => Comments {
            line: Some("--"),
            block: Some(("--[[", "]]")),
        },
        "haskell" | "lean" => Comments {
            line: Some("--"),
            block: Some(("{-", "-}")),
        },
        "erlang" => line("%"),
        "clojure" => line(";;"),
        "scheme" => line(";"),
        "bat" => line("REM"),
        "vb" => line("'"),
        _ => return None,
    })
}

/// A place as its line and the bytes before it on that line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    row: usize,
    column: usize,
}

/// The selections of a text as places: the start, the end and the direction of each.
#[derive(Debug, Clone, Copy)]
struct Marked {
    start: Place,
    end: Place,
    reversed: bool,
}

struct Lines {
    lines: Vec<String>,
    marked: Vec<Marked>,
}

impl Lines {
    fn of(text: &str, selections: &[Selection]) -> Self {
        let lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        let place = |offset: usize| {
            let before = &text[..offset.min(text.len())];
            Place {
                row: before.matches('\n').count(),
                column: before.len() - before.rfind('\n').map_or(0, |at| at + 1),
            }
        };
        let marked = selections
            .iter()
            .map(|(range, reversed)| Marked {
                start: place(range.start),
                end: place(range.end),
                reversed: *reversed,
            })
            .collect();
        Self { lines, marked }
    }

    fn edit(self) -> Edit {
        let mut starts = Vec::with_capacity(self.lines.len());
        let mut at = 0;
        for line in &self.lines {
            starts.push(at);
            at += line.len() + 1;
        }
        let offset = |place: Place| {
            let row = place.row.min(self.lines.len() - 1);
            let mut column = place.column.min(self.lines[row].len());
            while !self.lines[row].is_char_boundary(column) {
                column -= 1;
            }
            starts[row] + column
        };
        let selections = self
            .marked
            .iter()
            .map(|m| (offset(m.start)..offset(m.end), m.reversed))
            .collect();
        Edit {
            text: self.lines.join("\n"),
            selections,
        }
    }

    /// The first and the last line of a selection. One that ends before the first character of a line does not
    /// take that line.
    const fn rows(marked: &Marked) -> (usize, usize) {
        let Marked { start, end, .. } = *marked;
        let last = if end.column == 0 && end.row > start.row {
            end.row - 1
        } else {
            end.row
        };
        (start.row, last)
    }

    /// The lines that the selections are on, as runs that neither overlap nor touch, with the selections of each.
    fn blocks(&self) -> Vec<(usize, usize, Vec<usize>)> {
        let mut spans: Vec<(usize, usize, usize)> = self
            .marked
            .iter()
            .enumerate()
            .map(|(number, marked)| {
                let (first, last) = Self::rows(marked);
                (first, last, number)
            })
            .collect();
        spans.sort_unstable();
        let mut blocks: Vec<(usize, usize, Vec<usize>)> = Vec::new();
        for (first, last, number) in spans {
            match blocks.last_mut() {
                Some(block) if first <= block.1 + 1 => {
                    block.1 = block.1.max(last);
                    block.2.push(number);
                }
                _ => blocks.push((first, last, vec![number])),
            }
        }
        blocks
    }
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Move the lines of the selections one line up or down.
pub(super) fn move_lines(text: &str, selections: &[Selection], down: bool) -> Edit {
    let mut lines = Lines::of(text, selections);
    let mut blocks = lines.blocks();
    if down {
        blocks.reverse();
    }
    for (first, last, members) in blocks {
        if (down && last + 1 >= lines.lines.len()) || (!down && first == 0) {
            continue;
        }
        if down {
            lines.lines[first..=last + 1].rotate_right(1);
        } else {
            lines.lines[first - 1..=last].rotate_left(1);
        }
        for number in members {
            let marked = &mut lines.marked[number];
            for place in [&mut marked.start, &mut marked.end] {
                place.row = if down { place.row + 1 } else { place.row - 1 };
            }
        }
    }
    lines.edit()
}

/// Copy the lines of the selections; the selections go to the lower copy when `down`.
pub(super) fn copy_lines(text: &str, selections: &[Selection], down: bool) -> Edit {
    let mut lines = Lines::of(text, selections);
    let mut added = 0;
    for (first, last, members) in lines.blocks() {
        let (first, last) = (first + added, last + added);
        let copy: Vec<String> = lines.lines[first..=last].to_vec();
        let count = copy.len();
        lines.lines.splice((last + 1)..=last, copy);
        for number in members {
            let marked = &mut lines.marked[number];
            for place in [&mut marked.start, &mut marked.end] {
                place.row += added + if down { count } else { 0 };
            }
        }
        added += count;
    }
    lines.edit()
}

/// Delete the lines of the selections; a cursor stays in its column.
pub(super) fn delete_lines(text: &str, selections: &[Selection]) -> Edit {
    let mut lines = Lines::of(text, selections);
    let columns: Vec<usize> = lines
        .marked
        .iter()
        .map(|m| {
            if m.reversed {
                m.start.column
            } else {
                m.end.column
            }
        })
        .collect();
    let mut removed = 0;
    for (first, last, members) in lines.blocks() {
        let (first, last) = (first - removed, last - removed);
        lines.lines.drain(first..=last);
        for number in members {
            let place = Place {
                row: first,
                column: columns[number],
            };
            lines.marked[number] = Marked {
                start: place,
                end: place,
                reversed: false,
            };
        }
        removed += last - first + 1;
    }
    if lines.lines.is_empty() {
        lines.lines.push(String::new());
    }
    lines.edit()
}

/// Take the whole of the lines of the selections, with their line ends; a selection that does so already takes the
/// next line too.
pub(super) fn select_lines(text: &str, selections: &[Selection]) -> Edit {
    let lines = Lines::of(text, selections);
    let spans = lines.marked.iter().map(|marked| {
        let start = Place {
            row: marked.start.row,
            column: 0,
        };
        let end = if marked.end.row + 1 < lines.lines.len() {
            Place {
                row: marked.end.row + 1,
                column: 0,
            }
        } else {
            Place {
                row: marked.end.row,
                column: lines.lines[marked.end.row].len(),
            }
        };
        (start, end)
    });
    // Those that overlap are one; the active one stays the first.
    let mut taken: Vec<(Place, Place)> = Vec::new();
    for (mut start, mut end) in spans {
        let at = |place: Place| (place.row, place.column);
        let mut into = taken.len();
        let mut number = 0;
        while number < taken.len() {
            let (from, to) = taken[number];
            if at(start) < at(to) && at(from) < at(end) {
                if at(from) < at(start) {
                    start = from;
                }
                if at(to) > at(end) {
                    end = to;
                }
                taken.remove(number);
                into = into.min(number);
            } else {
                number += 1;
            }
        }
        taken.insert(into.min(taken.len()), (start, end));
    }
    let marked = taken
        .into_iter()
        .map(|(start, end)| Marked {
            start,
            end,
            reversed: false,
        })
        .collect();
    Lines {
        lines: lines.lines,
        marked,
    }
    .edit()
}

/// Join each selected line with those after it that are selected, or with the next one. The indentation of a
/// joined line goes, and one space stands between, unless there is white space already.
pub(super) fn join_lines(text: &str, selections: &[Selection]) -> Edit {
    let mut lines = Lines::of(text, selections);
    // As Monaco, a selection that ends before the first character of a line takes that line here.
    let mut spans: Vec<(usize, usize, Vec<usize>)> = Vec::new();
    let mut taken: Vec<(usize, usize, usize)> = lines
        .marked
        .iter()
        .enumerate()
        .map(|(number, marked)| (marked.start.row, marked.end.row, number))
        .collect();
    taken.sort_unstable();
    for (first, last, number) in taken {
        match spans.last_mut() {
            Some(span) if first <= span.1 => {
                span.1 = span.1.max(last);
                span.2.push(number);
            }
            _ => spans.push((first, last, vec![number])),
        }
    }
    let mut removed = 0;
    for (first, last, members) in spans {
        let (first, mut last) = (first - removed, last - removed);
        if first == last {
            if last + 1 >= lines.lines.len() {
                continue;
            }
            last += 1;
        }
        let mut joined = lines.lines[first].clone();
        let mut seam = joined.len();
        for line in &lines.lines[first + 1..=last] {
            let rest = line.trim_start();
            if rest.is_empty() {
                continue;
            }
            if joined.ends_with([' ', '\t']) {
                joined.truncate(joined.trim_end().len());
                joined.push(' ');
                seam = joined.len();
            } else {
                seam = joined.len();
                if !joined.is_empty() {
                    joined.push(' ');
                }
            }
            joined.push_str(rest);
        }
        lines.lines.splice(first..=last, [joined]);
        for number in members {
            let place = Place {
                row: first,
                column: seam,
            };
            lines.marked[number] = Marked {
                start: place,
                end: place,
                reversed: false,
            };
        }
        removed += last - first;
    }
    lines.edit()
}

/// Open a line below or above the selections, indented like the one beside it, and go there.
pub(super) fn insert_line(text: &str, selections: &[Selection], below: bool) -> Edit {
    let mut lines = Lines::of(text, selections);
    for (added, (first, last, members)) in lines.blocks().into_iter().enumerate() {
        let beside = if below { last } else { first } + added;
        let margin = lines.lines[beside][..indent(&lines.lines[beside])].to_owned();
        let at = beside + usize::from(below);
        let place = Place {
            row: at,
            column: margin.len(),
        };
        lines.lines.insert(at, margin);
        for number in members {
            lines.marked[number] = Marked {
                start: place,
                end: place,
                reversed: false,
            };
        }
    }
    lines.edit()
}

/// Move the places of line `row` that are at or after `column` by what was put in or taken out there.
fn shift(marked: &mut [Marked], row: usize, column: usize, added: usize, removed: usize) {
    for mark in marked {
        for place in [&mut mark.start, &mut mark.end] {
            if place.row != row || place.column < column {
                continue;
            }
            place.column = if place.column < column + removed {
                column
            } else {
                place.column - removed
            } + added;
        }
    }
}

impl Lines {
    fn put(&mut self, row: usize, column: usize, text: &str) {
        self.lines[row].insert_str(column, text);
        shift(&mut self.marked, row, column, text.len(), 0);
    }

    fn take(&mut self, row: usize, range: Range<usize>) {
        let length = range.len();
        let column = range.start;
        self.lines[row].replace_range(range, "");
        shift(&mut self.marked, row, column, 0, length);
    }

    /// Whether every line of the run that holds something starts with `token`.
    fn commented(&self, first: usize, last: usize, token: &str) -> bool {
        let mut written = self.lines[first..=last]
            .iter()
            .filter(|line| !line.trim().is_empty())
            .peekable();
        written.peek().is_some() && written.all(|line| line.trim_start().starts_with(token))
    }

    fn toggle_line_comment(&mut self, first: usize, last: usize, token: &str) {
        let remove = self.commented(first, last, token);
        let blank = self.lines[first..=last]
            .iter()
            .all(|line| line.trim().is_empty());
        let margin = self.lines[first..=last]
            .iter()
            .filter(|line| blank || !line.trim().is_empty())
            .map(|line| indent(line))
            .min()
            .unwrap_or(0);
        for row in first..=last {
            if !blank && self.lines[row].trim().is_empty() {
                continue;
            }
            if remove {
                let at = indent(&self.lines[row]);
                let space = self.lines[row][at + token.len()..].starts_with(' ');
                self.take(row, at..at + token.len() + usize::from(space));
            } else {
                self.put(row, margin, &format!("{token} "));
            }
        }
    }

    /// The same for a language that has only block comments: one around the run.
    fn toggle_around(&mut self, first: usize, last: usize, open: &str, close: &str) {
        let start = indent(&self.lines[first]);
        let wrapped = self.lines[first][start..].starts_with(open)
            && self.lines[last].trim_end().ends_with(close);
        if wrapped {
            let end = self.lines[last].trim_end().len();
            let mut from = end - close.len();
            if self.lines[last][..from].ends_with(' ') {
                from -= 1;
            }
            self.take(last, from..end);
            let space = self.lines[first][start + open.len()..].starts_with(' ');
            self.take(first, start..start + open.len() + usize::from(space));
        } else {
            // A cursor at the end of the line stays before what is added.
            self.lines[last].extend([" ", close]);
            self.put(first, start, &format!("{open} "));
        }
    }
}

/// Comment the lines of the selections out, or back in when all of them are comments.
pub(super) fn toggle_line_comment(text: &str, selections: &[Selection], with: Comments) -> Edit {
    let mut lines = Lines::of(text, selections);
    for (first, last, _) in lines.blocks() {
        if let Some(token) = with.line {
            lines.toggle_line_comment(first, last, token);
        } else if let Some((open, close)) = with.block {
            lines.toggle_around(first, last, open, close);
        }
    }
    lines.edit()
}

/// The block comment that holds `range`, as where its two marks are.
fn enclosing(text: &str, range: &Range<usize>, open: &str, close: &str) -> Option<(usize, usize)> {
    let selected = &text[range.clone()];
    if selected.len() >= open.len() + close.len()
        && selected.starts_with(open)
        && selected.ends_with(close)
    {
        return Some((range.start, range.end - close.len()));
    }
    let from = text[..range.start].rfind(open)?;
    let inside = from + open.len();
    let to = inside + text[inside..].find(close)?;
    (to >= range.end).then_some((from, to))
}

/// Put a block comment around each selection, or take away the one that holds it.
pub(super) fn toggle_block_comment(text: &str, selections: &[Selection], with: Comments) -> Edit {
    let Some((open, close)) = with.block else {
        return toggle_line_comment(text, selections, with);
    };
    let mut text = text.to_owned();
    let mut made = selections.to_vec();
    let mut order: Vec<usize> = (0..made.len()).collect();
    // From the last on, so that the places before stay true.
    order.sort_by_key(|&number| std::cmp::Reverse(made[number].0.start));
    for number in order {
        let range = made[number].0.clone();
        let before = text.len();
        let behind = range.end;
        let new = if let Some((from, to)) = enclosing(&text, &range, open, close) {
            let tail = to - usize::from(text[..to].ends_with(' ') && to > from + open.len());
            let head = from
                + open.len()
                + usize::from(
                    text[from + open.len()..].starts_with(' ') && tail > from + open.len(),
                );
            let kept = text[head.min(tail)..tail].to_owned();
            text.replace_range(from..to + close.len(), &kept);
            let start = range.start.saturating_sub(head - from).max(from);
            let end = range.end.saturating_sub(head - from).max(from);
            start.min(from + kept.len())..end.min(from + kept.len())
        } else {
            let inner = &text[range.clone()];
            let new = format!("{open} {inner} {close}");
            text.replace_range(range.clone(), &new);
            let start = range.start + open.len() + 1;
            start..start + range.len()
        };
        // The selections after this one move with what it grew or shrank.
        for (other, (after, _)) in made.iter_mut().enumerate() {
            if other != number && after.start >= behind {
                let moved = |at: usize| (at + text.len()).saturating_sub(before);
                *after = moved(after.start)..moved(after.end);
            }
        }
        made[number].0 = new;
    }
    Edit {
        text,
        selections: made,
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The word at `offset`, or the one that ends there.
pub(super) fn word_at(text: &str, offset: usize) -> Option<Range<usize>> {
    let start = text[..offset]
        .char_indices()
        .rev()
        .take_while(|&(_, c)| is_word(c))
        .last()
        .map_or(offset, |(at, _)| at);
    let end = offset
        + text[offset..]
            .find(|c| !is_word(c))
            .unwrap_or(text.len() - offset);
    (start < end).then_some(start..end)
}

/// Where `sought` stands in `text`; with `word`, only as a word of its own and in the same case.
pub(super) fn occurrences(text: &str, sought: &str, word: bool) -> Vec<Range<usize>> {
    if sought.is_empty() {
        return Vec::new();
    }
    let pattern = regex::RegexBuilder::new(&regex::escape(sought))
        .case_insensitive(!word)
        .build();
    let Ok(pattern) = pattern else {
        return Vec::new();
    };
    let alone = |range: &Range<usize>| {
        !text[..range.start].ends_with(is_word) && !text[range.end..].starts_with(is_word)
    };
    pattern
        .find_iter(text)
        .map(|found| found.range())
        .filter(|range| !word || alone(range))
        .collect()
}

/// The next place after `from` where `sought` stands that no selection has yet, going round to the start.
pub(super) fn next_occurrence(
    text: &str,
    selections: &[Selection],
    from: usize,
    word: bool,
) -> Option<Range<usize>> {
    let first = selections.first()?.0.clone();
    let found = occurrences(text, &text[first], word);
    let free = |range: &&Range<usize>| {
        selections
            .iter()
            .all(|(taken, _)| taken.end <= range.start || range.end <= taken.start)
    };
    let after = found.iter().filter(|range| range.start >= from);
    let before = found.iter().filter(|range| range.start < from);
    after.chain(before).find(free).cloned()
}

const BRACKETS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];

/// The bracket that pairs with the one at `at`.
fn pair(text: &str, at: usize) -> Option<usize> {
    let here = text[at..].chars().next()?;
    let (open, close) = BRACKETS
        .into_iter()
        .find(|&(open, close)| here == open || here == close)?;
    let mut depth = 0_usize;
    let mut step = |(offset, c): (usize, char)| {
        let (deeper, shallower) = if here == open {
            (open, close)
        } else {
            (close, open)
        };
        if c == deeper {
            depth += 1;
        } else if c == shallower {
            depth -= 1;
        }
        (depth == 0).then_some(offset)
    };
    if here == open {
        text[at..]
            .char_indices()
            .find_map(|(offset, c)| step((at + offset, c)))
    } else {
        text[..=at].char_indices().rev().find_map(step)
    }
}

/// Where the cursor at `offset` goes: to the partner of the bracket beside it, or else to the bracket that closes
/// around it.
pub(super) fn matching_bracket(text: &str, offset: usize) -> Option<usize> {
    let before = text[..offset].chars().next_back();
    let beside = [
        text[offset..].chars().next().map(|c| (offset, c)),
        before.map(|c| (offset - c.len_utf8(), c)),
    ];
    for (at, c) in beside.into_iter().flatten() {
        if BRACKETS
            .iter()
            .any(|&(open, close)| c == open || c == close)
        {
            return pair(text, at);
        }
    }
    let mut open = [0_usize; 3];
    for (at, c) in text[offset..].char_indices() {
        for (number, (opening, closing)) in BRACKETS.into_iter().enumerate() {
            if c == opening {
                open[number] += 1;
            } else if c == closing {
                if open[number] == 0 {
                    return Some(offset + at);
                }
                open[number] -= 1;
            }
        }
    }
    None
}

/// The offset of line and column as typed to go to: `12`, `12:5` or `12,5`, counted from 1, and from the end when
/// negative. The column counts characters.
pub(super) fn line_offset(text: &str, typed: &str) -> Option<usize> {
    let mut numbers = typed.trim().splitn(2, [':', ',']);
    let line: i64 = numbers.next()?.trim().parse().ok()?;
    let column: usize = match numbers.next().map(str::trim) {
        None | Some("") => 1,
        Some(column) => column.parse().ok()?,
    };
    let lines: Vec<&str> = text.split('\n').collect();
    let count = i64::try_from(lines.len()).ok()?;
    let line = if line < 0 { count + 1 + line } else { line };
    let row = usize::try_from(line.clamp(1, count) - 1).ok()?;
    let start: usize = lines[..row].iter().map(|line| line.len() + 1).sum();
    let within = lines[row]
        .char_indices()
        .nth(column.saturating_sub(1))
        .map_or(lines[row].len(), |(at, _)| at);
    Some(start + within)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A text with `|` for a cursor, or `<` and `>` around a selection.
    fn marked(text: &str) -> (String, Vec<Selection>) {
        let mut plain = String::new();
        let mut selections = Vec::new();
        let mut open = 0;
        for c in text.chars() {
            match c {
                '|' => selections.push((plain.len()..plain.len(), false)),
                '<' => open = plain.len(),
                '>' => selections.push((open..plain.len(), false)),
                _ => plain.push(c),
            }
        }
        (plain, selections)
    }

    fn shown(edit: &Edit) -> String {
        let mut text = edit.text.clone();
        let mut ranges: Vec<Range<usize>> = edit.selections.iter().map(|s| s.0.clone()).collect();
        ranges.sort_by_key(|range| range.start);
        for range in ranges.iter().rev() {
            if range.is_empty() {
                text.insert(range.start, '|');
            } else {
                text.insert(range.end, '>');
                text.insert(range.start, '<');
            }
        }
        text
    }

    fn after(text: &str, operation: impl Fn(&str, &[Selection]) -> Edit) -> String {
        let (plain, selections) = marked(text);
        shown(&operation(&plain, &selections))
    }

    #[test]
    fn lines_are_moved_copied_deleted_and_opened() {
        let up = |text: &str, s: &[Selection]| move_lines(text, s, false);
        let down = |text: &str, s: &[Selection]| move_lines(text, s, true);
        assert_eq!(after("a\nb|b\nc", up), "b|b\na\nc");
        assert_eq!(after("a\nb|b\nc", down), "a\nc\nb|b");
        assert_eq!(after("a|\nb", up), "a|\nb");
        assert_eq!(after("a\nb|", down), "a\nb|");
        // A selection that ends before a line does not take it, and two cursors move together.
        assert_eq!(after("<a\n>b\nc", down), "b\n<a\n>c");
        assert_eq!(after("x\na|\nb|\ny", up), "a|\nb|\nx\ny");
        assert_eq!(
            after("a\nb|\nc", |t, s| copy_lines(t, s, true)),
            "a\nb\nb|\nc"
        );
        assert_eq!(
            after("a\nb|\nc", |t, s| copy_lines(t, s, false)),
            "a\nb|\nb\nc"
        );
        assert_eq!(after("aa\nb|b\ncccc", delete_lines), "aa\nc|ccc");
        assert_eq!(after("o|nly", delete_lines), "|");
        assert_eq!(
            after("  a|b\nc", |t, s| insert_line(t, s, true)),
            "  ab\n  |\nc"
        );
        assert_eq!(
            after("x\n  a|b", |t, s| insert_line(t, s, false)),
            "x\n  |\n  ab"
        );
    }

    #[test]
    fn comments_are_toggled_as_the_language_writes_them() {
        let rust = comments("rust").expect("rust");
        let line = |t: &str, s: &[Selection]| toggle_line_comment(t, s, rust);
        assert_eq!(
            after("<fn a() {\n    b();\n\n}>", line),
            "// <fn a() {\n//     b();\n\n// }>"
        );
        assert_eq!(after("    // b|();", line), "    b|();");
        assert_eq!(after("  <// a\n  //b>", line), "  <a\n  b>");
        // A line that is not commented has all of them commented once more.
        assert_eq!(after("<// a\nb>", line), "// <// a\n// b>");
        let html = comments("html").expect("html");
        let around = |t: &str, s: &[Selection]| toggle_line_comment(t, s, html);
        assert_eq!(after("  p|", around), "  <!-- p| -->");
        let block = |t: &str, s: &[Selection]| toggle_block_comment(t, s, rust);
        assert_eq!(after("a <b> c", block), "a /* <b> */ c");
        assert_eq!(after("a /* <b> */ c", block), "a <b> c");
        assert_eq!(after("<x> <y>", block), "/* <x> */ /* <y> */");
        assert_eq!(comments("plaintext"), None);
    }

    #[test]
    fn a_comment_around_lines_is_taken_away_again() {
        let css = comments("css").expect("css");
        let toggle = |text: &str| toggle_line_comment(text, &[(0..0, false)], css).text;
        assert_eq!(toggle("  a {}"), "  /* a {} */");
        assert_eq!(toggle("  /* a {} */"), "  a {}");
    }

    #[test]
    fn occurrences_brackets_and_lines_are_found() {
        let text = "ab abc AB ab";
        assert_eq!(word_at(text, 1), Some(0..2));
        assert_eq!(word_at(text, 2), Some(0..2));
        assert_eq!(word_at("a  b", 2), None);
        let first = vec![(0..2, false)];
        assert_eq!(next_occurrence(text, &first, 2, true), Some(10..12));
        assert_eq!(next_occurrence(text, &first, 2, false), Some(3..5));
        let two = vec![(0..2, false), (10..12, false)];
        assert_eq!(next_occurrence(text, &two, 12, true), None);
        assert_eq!(occurrences(text, "ab", false).len(), 4);
        assert_eq!(matching_bracket("f(a[0])", 1), Some(6));
        assert_eq!(matching_bracket("f(a[0])", 7), Some(1));
        assert_eq!(matching_bracket("{ x }", 2), Some(4));
        assert_eq!(matching_bracket("x", 0), None);
        assert_eq!(line_offset("ab\ncdé\nf", "2"), Some(3));
        assert_eq!(line_offset("ab\ncdé\nf", "2:3"), Some(5));
        assert_eq!(line_offset("ab\ncdé\nf", "-1,9"), Some(9));
        assert_eq!(line_offset("ab", "99"), Some(0));
        assert_eq!(line_offset("ab", "x"), None);
    }

    #[test]
    fn selected_lines_are_taken_whole_and_grow_line_by_line() {
        let cursor = |at| [(at..at, false)];
        let once = super::select_lines("ab\ncd\ne", &cursor(1));
        assert_eq!(once.selections, [(0..3, false)]);
        let twice = super::select_lines(&once.text, &once.selections);
        assert_eq!(twice.selections, [(0..6, false)]);
        // The last line has no line end to take.
        let last = super::select_lines("ab\ncd\ne", &cursor(6));
        assert_eq!(last.selections, [(6..7, false)]);
        let both = super::select_lines("ab\ncd\ne", &[(0..4, false), (4..4, false)]);
        assert_eq!(both.selections, [(0..6, false)]);
    }

    #[test]
    fn lines_are_joined_with_one_space() {
        let join = |text: &str, range: std::ops::Range<usize>| {
            let edit = super::join_lines(text, &[(range, false)]);
            (edit.text, edit.selections[0].0.start)
        };
        assert_eq!(join("a\n    b\nc", 0..0), ("a b\nc".to_owned(), 1));
        assert_eq!(join("a  \nb", 0..0), ("a b".to_owned(), 2));
        assert_eq!(join("\nb", 0..0), ("b".to_owned(), 0));
        assert_eq!(join("a\n\nb", 0..3), ("a b".to_owned(), 1));
        assert_eq!(join("a\nb", 2..2), ("a\nb".to_owned(), 2));
    }
}
