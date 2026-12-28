// Reading and editing comma separated values is ported from Orca (https://github.com/stablyai/orca), commit
// ac959917b:
//   src/renderer/src/lib/editor/csv/csv-parse.ts
//   src/renderer/src/lib/editor/csv/csv-serialization.ts
//   src/renderer/src/lib/editor/csv/csv-text-document.ts
//   src/renderer/src/lib/editor/csv/csv-text-cell-edits.ts
//   src/renderer/src/lib/editor/csv/csv-source-record.ts
//   src/renderer/src/lib/editor/csv/csv-delimiter-detection.ts
//   src/renderer/src/lib/editor/csv/csv-edit-history.ts
//   src/renderer/src/lib/editor/csv/csv-preview-error.ts
//   src/renderer/src/lib/editor/csv/csv-column-width-preferences.ts
//   src/renderer/src/components/editor/csv/editing/csv-inspection.ts
//   src/renderer/src/components/editor/csv/editing/clipboard/csv-cell-clipboard.ts
//   src/renderer/src/components/editor/csv/grid/csv-cell-selection.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The text of a CSV file as records, and the changes of it. What a change does not touch is written as it was.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Range;
use std::sync::LazyLock;

use regex::Regex;

/// A table of this many bytes or more is only looked at: Orca's `CSV_PAGED_PREVIEW_BYTES`.
pub const READ_ONLY_FROM: usize = 1024 * 1024;
const RECORD_BYTES: usize = 1024 * 1024;
pub const MAX_COLUMNS: usize = 4096;
const MAX_CELLS: usize = 1024 * 1024 + 1;
const CLIPBOARD_CELLS: usize = 1024 * 1024;
const CLIPBOARD_BYTES: usize = 8 * 1024 * 1024;
const SNIFF_SCAN: usize = 64 * 1024;
const SNIFF_RECORDS: usize = 8;
const HISTORY_BYTES: usize = 8 * 1024 * 1024;

/// Why something was not done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    TooManyCells,
    RecordTooLarge,
    CellMissing,
    RowMissing,
    ColumnLimit,
    RecordLimit,
    EditBudget,
    CopyTooManyCells,
    CopyTooLarge,
    PasteExceedsTable,
    PasteTooManyCells,
}

impl Problem {
    pub const fn message(self) -> &'static str {
        match self {
            Self::TooManyCells => "CSV contains too many cells to preview safely.",
            Self::RecordTooLarge => "CSV record is too large to preview safely.",
            Self::CellMissing => "The selected CSV row or column no longer exists.",
            Self::RowMissing => "The selected CSV row no longer exists.",
            Self::ColumnLimit => "CSV exceeds the 4,096 column limit.",
            Self::RecordLimit => "CSV record exceeds the 1 MB limit.",
            Self::EditBudget => "Table edits must stay below 1 MiB. Use Source for larger changes.",
            Self::CopyTooManyCells => "Select fewer cells to copy at once.",
            Self::CopyTooLarge => "Selected cells are too large to copy safely.",
            Self::PasteExceedsTable => "Paste exceeds the table. Add rows or columns first.",
            Self::PasteTooManyCells => "Select fewer cells to paste at once.",
        }
    }
}

/// Where a record stands in the text: its start, the end of what it holds, and the end of its line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub content_end: usize,
    pub end: usize,
}

/// The fields of the records of `source`, each given to `record` with the places of its fields in the text.
// The last field and row of a text leave what is set for the next ones unread.
#[allow(unused_assignments)]
fn scan(
    source: &str,
    delimiter: u8,
    strip_bom: bool,
    mut record: impl FnMut(Vec<String>, &[Range<usize>], Span) -> Result<(), Problem>,
) -> Result<(), Problem> {
    let bytes = source.as_bytes();
    let mut at = if strip_bom && source.starts_with('\u{feff}') {
        3
    } else {
        0
    };
    let mut row = Vec::new();
    let mut tokens = Vec::new();
    let (mut start, mut record_start, mut field_start) = (at, at, at);
    let mut parts = String::new();
    let mut joined = false;
    let mut quoted = false;
    let mut content = false;
    macro_rules! push_field {
        ($end:expr) => {{
            let end = $end;
            if row.len() >= MAX_COLUMNS {
                return Err(Problem::ColumnLimit);
            }
            if joined {
                parts.push_str(&source[start..end.max(start)]);
                row.push(std::mem::take(&mut parts));
                joined = false;
            } else {
                row.push(source[start..end].to_owned());
            }
            tokens.push(field_start..end);
            start = end + 1;
            field_start = start;
        }};
    }
    macro_rules! push_row {
        ($end:expr, $next:expr) => {{
            let (end, next) = ($end, $next);
            if end - record_start > RECORD_BYTES {
                return Err(Problem::RecordTooLarge);
            }
            push_field!(end);
            let span = Span {
                start: record_start,
                content_end: end,
                end: next,
            };
            record(std::mem::take(&mut row), &tokens, span)?;
            tokens.clear();
            content = false;
            start = next;
            record_start = next;
            field_start = next;
        }};
    }
    // Every byte that means something here is ASCII, so no character is cut.
    while at < bytes.len() {
        let byte = bytes[at];
        if at - record_start >= RECORD_BYTES && (quoted || (byte != b'\r' && byte != b'\n')) {
            return Err(Problem::RecordTooLarge);
        }
        if quoted {
            if byte == b'"' {
                parts.push_str(&source[start..at]);
                joined = true;
                if bytes.get(at + 1) == Some(&b'"') {
                    parts.push('"');
                    at += 1;
                } else {
                    quoted = false;
                }
                start = at + 1;
            }
        } else if byte == b'"' && parts.len() + at.saturating_sub(start) == 0 {
            quoted = true;
            content = true;
            joined = true;
            start = at + 1;
        } else if byte == delimiter {
            push_field!(at);
            content = true;
        } else if byte == b'\r' || byte == b'\n' {
            let end = at;
            if byte == b'\r' && bytes.get(at + 1) == Some(&b'\n') {
                at += 1;
            }
            push_row!(end, at + 1);
        } else {
            content = true;
        }
        at += 1;
    }
    if content || !row.is_empty() {
        let end = bytes.len();
        // A quote that was never closed ends at the end of the text.
        start = start.min(end);
        push_row!(end, end);
    }
    Ok(())
}

/// The records of `source`.
pub fn parse(source: &str, delimiter: char) -> Result<Vec<Vec<String>>, Problem> {
    let mut rows = Vec::new();
    let mut cells = 0;
    scan(source, delimiter as u8, false, |row, _, _| {
        cells += row.len();
        if cells > CLIPBOARD_CELLS {
            return Err(Problem::PasteTooManyCells);
        }
        rows.push(row);
        Ok(())
    })?;
    Ok(rows)
}

/// The places of the records of a text of any size, and how many columns they have at most.
pub fn index(source: &str, delimiter: char) -> Result<(Vec<Span>, usize), Problem> {
    let mut spans = Vec::new();
    let mut columns = 0;
    scan(source, delimiter as u8, true, |row, _, span| {
        columns = columns.max(row.len());
        spans.push(span);
        Ok(())
    })?;
    Ok((spans, columns))
}

/// The fields of the one record at `span`.
pub fn record(source: &str, delimiter: char, span: Span) -> Vec<String> {
    let mut fields = vec![String::new()];
    let _ = scan(
        &source[span.start..span.content_end],
        delimiter as u8,
        false,
        |row, _, _| {
            fields = row;
            Ok(())
        },
    );
    fields
}

#[derive(Debug)]
pub struct Document {
    pub source: String,
    pub delimiter: char,
    pub rows: Vec<Vec<String>>,
    pub columns: usize,
    cells: usize,
    spans: Vec<Span>,
    line_ending: String,
    bom: &'static str,
}

#[derive(Debug, Clone)]
pub struct CellEdit {
    pub row: usize,
    pub column: usize,
    pub value: String,
}

#[derive(Debug, Clone)]
pub enum Mutation {
    Cells(Vec<CellEdit>),
    InsertRows { at: usize, rows: Vec<Vec<String>> },
    DeleteRows(Vec<usize>),
    InsertColumn { at: usize, label: String },
    DeleteColumns(Vec<usize>),
    MoveColumn { from: usize, to: usize },
}

impl Document {
    pub fn parse(source: String, delimiter: char) -> Result<Self, Problem> {
        let mut rows = Vec::new();
        let mut spans = Vec::new();
        let mut cells = 0;
        let mut columns = 0;
        scan(&source, delimiter as u8, true, |row, _, span| {
            cells += row.len();
            if cells > MAX_CELLS {
                return Err(Problem::TooManyCells);
            }
            columns = columns.max(row.len());
            rows.push(row);
            spans.push(span);
            Ok(())
        })?;
        let line_ending = spans
            .iter()
            .find(|span| span.end > span.content_end)
            .map_or_else(
                || "\n".to_owned(),
                |span| source[span.content_end..span.end].to_owned(),
            );
        let bom = if source.starts_with('\u{feff}') {
            "\u{feff}"
        } else {
            ""
        };
        Ok(Self {
            source,
            delimiter,
            rows,
            columns,
            cells,
            spans,
            line_ending,
            bom,
        })
    }

    /// The fields of a record as they are written.
    fn tokens(&self, row: usize) -> Vec<String> {
        let span = self.spans[row];
        let source = &self.source[span.start..span.content_end];
        // A blank record has one decoded field but no source tokens.
        if !source.is_empty() && !source.contains('"') {
            return self.rows[row].clone();
        }
        let mut found = Vec::new();
        let _ = scan(source, self.delimiter as u8, false, |_, tokens, _| {
            found = tokens
                .iter()
                .map(|range| source[range.clone()].to_owned())
                .collect();
            Ok(())
        });
        found
    }

    /// The text after `mutation`.
    pub fn mutated(&self, mutation: &Mutation) -> Result<String, Problem> {
        if let Mutation::Cells(edits) = mutation {
            return self.cells_edited(edits);
        }
        let check = |index: usize, count: usize, inserting: bool| {
            (index < count + usize::from(inserting))
                .then_some(())
                .ok_or(Problem::CellMissing)
        };
        let mut rows = self.rows.clone();
        // Which record each row was, and which column each column was; none for a new one.
        let mut source_rows: Vec<Option<usize>> = (0..rows.len()).map(Some).collect();
        let mut columns: Vec<Option<usize>> = (0..self.columns).map(Some).collect();
        let mut of_columns = false;
        match mutation {
            Mutation::Cells(_) => {}
            Mutation::InsertRows { at, rows: new } => {
                check(*at, rows.len(), true)?;
                if new.iter().any(|row| row.len() > MAX_COLUMNS) {
                    return Err(Problem::ColumnLimit);
                }
                rows.splice(at..at, new.iter().cloned());
                source_rows.splice(at..at, new.iter().map(|_| None));
            }
            Mutation::DeleteRows(deleted) => {
                for &row in deleted {
                    check(row, rows.len(), false)?;
                }
                let deleted: HashSet<usize> = deleted.iter().copied().collect();
                let mut at = 0;
                rows.retain(|_| {
                    at += 1;
                    !deleted.contains(&(at - 1))
                });
                source_rows.retain(|row| row.is_none_or(|row| !deleted.contains(&row)));
            }
            Mutation::InsertColumn { at, .. } => {
                check(*at, columns.len(), true)?;
                if columns.len() >= MAX_COLUMNS {
                    return Err(Problem::ColumnLimit);
                }
                columns.insert(*at, None);
                of_columns = true;
            }
            Mutation::DeleteColumns(deleted) => {
                for &column in deleted {
                    check(column, columns.len(), false)?;
                }
                let deleted: HashSet<usize> = deleted.iter().copied().collect();
                columns.retain(|column| column.is_none_or(|column| !deleted.contains(&column)));
                of_columns = true;
            }
            Mutation::MoveColumn { from, to } => {
                check(*from, columns.len(), false)?;
                check(*to, columns.len(), false)?;
                let column = columns.remove(*from);
                columns.insert(*to, column);
                of_columns = true;
            }
        }
        if of_columns {
            for (index, row) in rows.iter_mut().enumerate() {
                let original = std::mem::take(row);
                *row = columns
                    .iter()
                    .map(|column| match (column, mutation) {
                        (Some(column), _) => original.get(*column).cloned().unwrap_or_default(),
                        (None, Mutation::InsertColumn { label, .. }) if index == 0 => label.clone(),
                        (None, _) => String::new(),
                    })
                    .collect();
            }
            if let Mutation::InsertColumn { label, .. } = mutation
                && rows.is_empty()
            {
                rows.push(vec![label.clone()]);
                source_rows.push(None);
            }
            if columns.is_empty() {
                return Ok(self.bom.to_owned());
            }
        }
        self.written(&rows, &source_rows, &columns, of_columns)
    }

    /// `rows` as a text, keeping what each record and field was written as.
    fn written(
        &self,
        rows: &[Vec<String>],
        source_rows: &[Option<usize>],
        columns: &[Option<usize>],
        of_columns: bool,
    ) -> Result<String, Problem> {
        let terminated = self
            .spans
            .last()
            .is_some_and(|span| span.end > span.content_end);
        let mut result = self.bom.to_owned();
        let mut previous_ending = "";
        for (index, row) in rows.iter().enumerate() {
            let source_row = source_rows[index];
            let following = index + 1 < rows.len();
            let original_ending = source_row.map_or("", |row| {
                let span = self.spans[row];
                &self.source[span.content_end..span.end]
            });
            let ending = if following || terminated {
                if original_ending.is_empty() {
                    &self.line_ending
                } else {
                    original_ending
                }
            } else {
                ""
            };
            let at_start = index == 0 && self.bom.is_empty();
            match source_row {
                Some(from) if !of_columns => {
                    let span = self.spans[from];
                    let original = &self.source[span.start..span.content_end];
                    // An empty record vanishes unterminated at the end, or when its LF joins a CR before it.
                    let lost = original.is_empty()
                        && (ending.is_empty() || (previous_ending == "\r" && ending == "\n"));
                    if lost {
                        result.push_str("\"\"");
                    } else if (original_ending.is_empty() && following)
                        || (at_start && original.starts_with('\u{feff}'))
                    {
                        // A record that now follows must not fall inside an unclosed quoted field.
                        result.push_str(&serialize_record(
                            row,
                            self.delimiter,
                            &self.rows[from],
                            &self.tokens(from),
                            at_start,
                            false,
                        ));
                    } else {
                        result.push_str(original);
                    }
                }
                _ => {
                    let tokens = source_row.map_or_else(Vec::new, |row| self.tokens(row));
                    let values = source_row.map_or(&[][..], |row| &self.rows[row][..]);
                    let (mut old, mut old_tokens) = (Vec::new(), Vec::new());
                    for column in columns {
                        old.push(
                            column
                                .and_then(|column| values.get(column).cloned())
                                .unwrap_or_default(),
                        );
                        old_tokens.push(
                            column
                                .and_then(|column| tokens.get(column).cloned())
                                .unwrap_or_default(),
                        );
                    }
                    result.push_str(&serialize_record(
                        row,
                        self.delimiter,
                        &old,
                        &old_tokens,
                        at_start,
                        false,
                    ));
                }
            }
            if result.len() + ending.len() >= READ_ONLY_FROM {
                return Err(Problem::EditBudget);
            }
            result.push_str(ending);
            previous_ending = ending;
        }
        let mut too_large = false;
        scan(&result, self.delimiter as u8, true, |_, _, span| {
            too_large |= span.content_end - span.start > RECORD_BYTES;
            Ok(())
        })?;
        if too_large {
            return Err(Problem::RecordLimit);
        }
        Ok(result)
    }

    #[allow(clippy::too_many_lines)]
    fn cells_edited(&self, edits: &[CellEdit]) -> Result<String, Problem> {
        let mut changed: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        for edit in edits {
            if edit.row >= self.rows.len() || edit.column >= self.columns {
                return Err(Problem::CellMissing);
            }
            let row = changed
                .entry(edit.row)
                .or_insert_with(|| self.rows[edit.row].clone());
            if row.len() <= edit.column {
                row.resize(edit.column + 1, String::new());
            }
            row[edit.column].clone_from(&edit.value);
        }
        changed.retain(|&row, values| *values != self.rows[row]);
        if changed.is_empty() {
            return Ok(self.source.clone());
        }
        let mut cells = self.cells;
        let mut bytes = self.source.len();
        for &row in changed.keys() {
            bytes -= self.spans[row].content_end - self.spans[row].start;
        }
        let mut records = Vec::new();
        for (&row, values) in &changed {
            let written = serialize_record(
                values,
                self.delimiter,
                &self.rows[row],
                &self.tokens(row),
                false,
                false,
            );
            cells += values.len();
            cells -= self.rows[row].len();
            bytes += written.len();
            if cells > MAX_CELLS {
                return Err(Problem::TooManyCells);
            }
            if written.len() > RECORD_BYTES {
                return Err(Problem::RecordTooLarge);
            }
            if bytes >= READ_ONLY_FROM {
                return Err(Problem::EditBudget);
            }
            records.push((row, written));
        }
        let joined = |records: &[(usize, String)]| {
            let mut text = String::new();
            let mut end = 0;
            for (row, record) in records {
                text.push_str(&self.source[end..self.spans[*row].start]);
                text.push_str(record);
                end = self.spans[*row].content_end;
            }
            text.push_str(&self.source[end..]);
            text
        };
        let result = joined(&records);
        let adds_comma = |row: usize| {
            changed[&row].iter().enumerate().any(|(column, value)| {
                self.rows[row].get(column) != Some(value) && value.contains(',')
            })
        };
        if self.delimiter != ';'
            || !changed.keys().any(|&row| adds_comma(row))
            || detect_delimiter("", &result, false) == ';'
        {
            return Ok(result);
        }
        // A comma that was typed must not make the file read as separated by commas the next time.
        let was_detected = detect_delimiter("", &self.source, false) == ';';
        let (mut sampled, mut edited, mut row) = (0, 0, 0);
        while edited < records.len() && sampled < SNIFF_RECORDS {
            let is_edited = records[edited].0 == row;
            let span = self.spans[row];
            let text = if is_edited {
                records[edited].1.clone()
            } else {
                self.source[span.start..span.content_end].to_owned()
            };
            row += 1;
            let at = edited;
            edited += usize::from(is_edited);
            if text.chars().all(|c| is_blank(c) || c == '\r' || c == '\n') {
                continue;
            }
            sampled += 1;
            if is_edited && (sampled == 1 || was_detected) && adds_comma(row - 1) {
                records[at].1 = serialize_record(
                    &changed[&(row - 1)],
                    self.delimiter,
                    &self.rows[row - 1],
                    &self.tokens(row - 1),
                    false,
                    true,
                );
                // Quoting the header alone is often enough.
                if sampled == 1 {
                    let candidate = joined(&records);
                    if detect_delimiter("", &candidate, false) == ';' {
                        return Ok(candidate);
                    }
                }
            }
        }
        let candidate = joined(&records);
        Ok(if detect_delimiter("", &candidate, false) == ';' {
            candidate
        } else {
            result
        })
    }
}

pub fn serialize_cell(value: &str, delimiter: char, quoted: bool) -> String {
    if quoted || value.contains(['"', '\r', '\n', delimiter]) || value.starts_with('\u{feff}') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// Whether a field as it was written can be written again.
fn valid_token(token: &str) -> bool {
    token.strip_prefix('"').map_or_else(
        || !token.contains(['"', '\r', '\n']),
        |rest| {
            rest.strip_suffix('"')
                .is_some_and(|inside| !inside.replace("\"\"", "").contains('"'))
        },
    )
}

fn serialize_record(
    values: &[String],
    delimiter: char,
    old: &[String],
    tokens: &[String],
    at_start: bool,
    quote_commas: bool,
) -> String {
    let mut written = Vec::with_capacity(values.len());
    for (index, value) in values.iter().enumerate() {
        let token = tokens.get(index);
        let quoted_before = token.is_some_and(|token| token.starts_with('"'));
        let single = values.len() == 1 && (value.is_empty() || value.contains([',', ';', '\t']));
        // An unquoted U+FEFF at the very start of the file would be read as a BOM.
        let token = token.filter(|token| {
            !(at_start && index == 0 && token.starts_with('\u{feff}')) && valid_token(token)
        });
        match token {
            Some(token) if old.get(index) == Some(value) && (!single || token.starts_with('"')) => {
                written.push(token.clone());
            }
            _ => written.push(serialize_cell(
                value,
                delimiter,
                quoted_before || single || (quote_commas && value.contains(',')),
            )),
        }
    }
    written.join(&delimiter.to_string())
}

const fn is_blank(c: char) -> bool {
    matches!(c, '\t' | '\u{b}' | '\u{c}' | ' ' | '\u{a0}')
}

#[derive(Clone, Copy)]
struct Sniffed {
    delimiters: usize,
    semicolons: usize,
}

#[derive(Clone, Copy, Default)]
struct SampleOptions {
    ignore_decimal_commas: bool,
    semicolon_opens_field: bool,
}

fn sample(text: &[char], delimiter: char, truncated: bool, options: SampleOptions) -> Vec<Sniffed> {
    let length = text.len().min(SNIFF_SCAN);
    let mut records = Vec::new();
    let (mut delimiters, mut semicolons) = (0, 0);
    let (mut quoted, mut empty, mut content) = (false, true, false);
    let mut at = 0;
    while at < length && records.len() < SNIFF_RECORDS {
        let c = text[at];
        if quoted {
            if c != '"' {
                empty = false;
            } else if at + 1 < length && text[at + 1] == '"' {
                empty = false;
                at += 1;
            } else {
                quoted = false;
            }
            at += 1;
            continue;
        }
        if c == '"' && empty {
            quoted = true;
            content = true;
            at += 1;
            continue;
        }
        if c == '\r' || c == '\n' {
            if content {
                records.push(Sniffed {
                    delimiters,
                    semicolons,
                });
            }
            (delimiters, semicolons, empty, content) = (0, 0, true, false);
            at += 1 + usize::from(c == '\r' && text.get(at + 1) == Some(&'\n'));
            continue;
        }
        let digit = |at: Option<&char>| at.is_some_and(char::is_ascii_digit);
        let decimal = options.ignore_decimal_commas
            && digit(at.checked_sub(1).and_then(|at| text.get(at)))
            && digit(text.get(at + 1));
        if c == delimiter && !decimal {
            delimiters += 1;
            empty = true;
        } else {
            empty = options.semicolon_opens_field && c == ';';
        }
        semicolons += usize::from(c == ';');
        content = content || !is_blank(c);
        at += 1;
    }
    // A truncated prefix ends mid-record, so its unterminated tail is not a complete row.
    if !truncated && length == text.len() && records.len() < SNIFF_RECORDS && !quoted && content {
        records.push(Sniffed {
            delimiters,
            semicolons,
        });
    }
    records
}

fn consistent(records: &[Sniffed]) -> bool {
    records.first().is_some_and(|first| {
        first.delimiters > 0
            && records.len() > 1
            && records
                .iter()
                .all(|record| record.delimiters == first.delimiters)
    })
}

/// At least two data rows, and none of them holds the delimiter.
fn only_in_header(records: &[Sniffed]) -> bool {
    records.len() > 2 && records[1..].iter().all(|record| record.delimiters == 0)
}

fn first_record(text: &[char]) -> String {
    let length = text.len().min(SNIFF_SCAN);
    let (mut start, mut content, mut quoted) = (0, false, false);
    let (mut empty, mut quote_at_start) = (true, false);
    let mut at = 0;
    while at < length {
        let c = text[at];
        if (c == '\n' || c == '\r') && !(quoted && quote_at_start) {
            if content {
                return text[start..at].iter().collect();
            }
            if c == '\r' && at + 1 < length && text[at + 1] == '\n' {
                at += 1;
            }
            start = at + 1;
            empty = true;
            at += 1;
            continue;
        }
        // Mid-cell quotes shield delimiters, but only field-leading quotes extend the record.
        if c == '"' {
            if quoted && at + 1 < length && text[at + 1] == '"' {
                at += 1;
            } else {
                if !quoted {
                    quote_at_start = empty;
                }
                quoted = !quoted;
            }
            empty = false;
        } else if !quoted {
            empty = matches!(c, ',' | ';' | '\t');
        }
        content = content || !is_blank(c);
        at += 1;
    }
    if content {
        text[start..length].iter().collect()
    } else {
        String::new()
    }
}

fn outside_quotes(line: &str, delimiter: char) -> usize {
    let mut count = 0;
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            if !(quoted && chars.next_if_eq(&'"').is_some()) {
                quoted = !quoted;
            }
        } else if !quoted && c == delimiter {
            count += 1;
        }
    }
    count
}

/// Header counts pick comma or tab; the winner yields only to a challenger with consistent rows.
fn comma_or_tab(text: &[char], first: &str, commas: usize, tabs: usize, truncated: bool) -> char {
    let header = if tabs > commas { '\t' } else { ',' };
    let other = if header == '\t' { ',' } else { '\t' };
    // Tab challenges comma only with a header tab between fields, not edge whitespace.
    if commas == 0 || tabs == 0 || (other == '\t' && !first.trim().contains('\t')) {
        return header;
    }
    let records = sample(text, header, truncated, SampleOptions::default());
    let yields = if tabs == commas {
        !consistent(&records)
    } else {
        only_in_header(&records)
    };
    if yields && consistent(&sample(text, other, truncated, SampleOptions::default())) {
        other
    } else {
        header
    }
}

/// What separates the fields of the file named `path` that starts with `content`.
pub fn detect_delimiter(path: &str, content: &str, truncated: bool) -> char {
    if path.to_lowercase().ends_with(".tsv") {
        return '\t';
    }
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    // One more than is looked at, so that a longer text is known to be longer.
    let text: Vec<char> = content.chars().take(SNIFF_SCAN + 1).collect();
    let first = first_record(&text);
    let tabs = outside_quotes(&first, '\t');
    let semicolons = outside_quotes(&first, ';');
    let commas = outside_quotes(&first, ',');
    let existing = tabs.max(commas);
    let plain = SampleOptions::default();
    let semicolon_rows = || consistent(&sample(&text, ';', truncated, plain));
    if semicolons == 0 || semicolons < existing {
        let delimiter = comma_or_tab(&text, &first, commas, tabs, truncated);
        // A semicolon minority wins only over a header-only delimiter, with consistent semicolon rows.
        let header_only = || {
            let records = sample(&text, delimiter, truncated, plain);
            only_in_header(&records)
                || (delimiter == ','
                    && !consistent(&records)
                    && only_in_header(&sample(
                        &text,
                        ',',
                        truncated,
                        SampleOptions {
                            ignore_decimal_commas: true,
                            ..plain
                        },
                    )))
        };
        return if semicolons > 0 && header_only() && semicolon_rows() {
            ';'
        } else {
            delimiter
        };
    }
    let other = match tabs.cmp(&commas) {
        Ordering::Greater => '\t',
        Ordering::Less => ',',
        Ordering::Equal => comma_or_tab(&text, &first, commas, tabs, truncated),
    };
    let mut samples = vec![sample(&text, other, truncated, plain)];
    if other == ',' {
        // Commas must also hold when `;` opens fields, else quoting `Tea;"1,50"` could not hide its comma.
        samples.push(sample(
            &text,
            ',',
            truncated,
            SampleOptions {
                semicolon_opens_field: true,
                ..plain
            },
        ));
    }
    let steady = samples.iter().all(|records| consistent(records));
    if semicolons > existing {
        // Header punctuation should not replace an otherwise consistent comma/tab table.
        let varying = samples.iter().all(|records| {
            records
                .iter()
                .any(|record| record.semicolons != records[0].semicolons)
        });
        return if steady && varying { other } else { ';' };
    }
    if steady || !semicolon_rows() {
        other
    } else {
        ';'
    }
}

/// A step of the table that can be taken back.
#[derive(Debug, Clone)]
pub struct Step<View> {
    at: usize,
    removed: String,
    inserted: String,
    pub view: View,
}

#[derive(Debug)]
pub struct History<View> {
    /// The text the last step left. Steps never apply to any other text.
    text: String,
    undo: Vec<Step<View>>,
    redo: Vec<Step<View>>,
}

impl<View> Default for History<View> {
    fn default() -> Self {
        Self {
            text: String::new(),
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }
}

impl<View: Clone> History<View> {
    pub fn record(&mut self, before: &str, after: &str, view: View) {
        if before == after {
            return;
        }
        let shorter = before.len().min(after.len());
        let mut at = before
            .bytes()
            .zip(after.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        while !before.is_char_boundary(at) {
            at -= 1;
        }
        let mut tail = before
            .bytes()
            .rev()
            .zip(after.bytes().rev())
            .take(shorter - at)
            .take_while(|(a, b)| a == b)
            .count();
        while !before.is_char_boundary(before.len() - tail) {
            tail -= 1;
        }
        if self.text != before {
            self.undo.clear();
        }
        self.redo.clear();
        self.undo.push(Step {
            at,
            removed: before[at..before.len() - tail].to_owned(),
            inserted: after[at..after.len() - tail].to_owned(),
            view,
        });
        after.clone_into(&mut self.text);
        let mut kept = 0;
        let mut first = self.undo.len();
        for step in self.undo.iter().rev() {
            kept += step.removed.len() + step.inserted.len();
            if kept > HISTORY_BYTES {
                break;
            }
            first -= 1;
        }
        self.undo.drain(..first);
    }

    /// The text one step back or forward from `text`, and what was noted with the step.
    pub fn travel(&mut self, text: &str, undo: bool) -> Option<(String, View)> {
        if self.text != text {
            return None;
        }
        let step = if undo {
            self.undo.pop()
        } else {
            self.redo.pop()
        }?;
        let (present, put) = if undo {
            (&step.inserted, &step.removed)
        } else {
            (&step.removed, &step.inserted)
        };
        let next = format!(
            "{}{put}{}",
            &text[..step.at],
            &text[step.at + present.len()..]
        );
        self.text.clone_from(&next);
        let view = step.view.clone();
        if undo {
            self.redo.push(step);
        } else {
            self.undo.push(step);
        }
        Some((next, view))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// 0 is the heading.
    pub row: usize,
    pub column: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: Position,
    pub focus: Position,
}

impl Selection {
    pub const fn moved(before: Option<Self>, to: Position, extend: bool) -> Self {
        let anchor = match before {
            Some(before) if extend => before.anchor,
            _ => to,
        };
        Self { anchor, focus: to }
    }

    pub fn rows(&self) -> std::ops::RangeInclusive<usize> {
        self.anchor.row.min(self.focus.row)..=self.anchor.row.max(self.focus.row)
    }

    pub fn columns(&self) -> std::ops::RangeInclusive<usize> {
        self.anchor.column.min(self.focus.column)..=self.anchor.column.max(self.focus.column)
    }

    pub fn holds(&self, row: usize, column: usize) -> bool {
        self.rows().contains(&row) && self.columns().contains(&column)
    }

    /// The same cells after the column `from` went to `to`, unless that splits them.
    pub fn after_column_move(self, from: usize, to: usize) -> Option<Self> {
        let moved = |column: usize| {
            if column == from {
                to
            } else if from < to && column > from && column <= to {
                column - 1
            } else if from > to && column >= to && column < from {
                column + 1
            } else {
                column
            }
        };
        let columns = self.columns();
        let span = columns.end() - columns.start();
        let (anchor, focus) = (moved(self.anchor.column), moved(self.focus.column));
        let mapped: BTreeSet<usize> = columns.map(moved).collect();
        (anchor.abs_diff(focus) == span && mapped.last()? - mapped.first()? == span).then_some(
            Self {
                anchor: Position {
                    column: anchor,
                    ..self.anchor
                },
                focus: Position {
                    column: focus,
                    ..self.focus
                },
            },
        )
    }
}

/// The record of the file that the row `row` of the view shows.
pub fn source_row(row: usize, shown: Option<&[usize]>) -> Option<usize> {
    match shown {
        Some(shown) if row > 0 => shown.get(row - 1).copied(),
        _ => Some(row),
    }
}

/// The widths that were chosen for columns, after a change of the columns.
pub fn remapped_widths(
    widths: &BTreeMap<usize, f32>,
    count: usize,
    mutation: &Mutation,
) -> BTreeMap<usize, f32> {
    let mut columns: Vec<Option<usize>> = (0..count).map(Some).collect();
    match mutation {
        Mutation::InsertColumn { at, .. } => columns.insert((*at).min(count), None),
        Mutation::DeleteColumns(deleted) => {
            columns.retain(|column| column.is_none_or(|column| !deleted.contains(&column)));
        }
        Mutation::MoveColumn { from, to } if *from < count && *to < count => {
            let column = columns.remove(*from);
            columns.insert(*to, column);
        }
        _ => return widths.clone(),
    }
    columns
        .iter()
        .enumerate()
        .filter_map(|(index, column)| Some((index, *widths.get(&(*column)?)?)))
        .collect()
}

/// The cells of `selection` as tab separated values.
pub fn copied(
    selection: &Selection,
    rows: &[Vec<String>],
    shown: Option<&[usize]>,
) -> Result<String, Problem> {
    let mut records = Vec::new();
    let mut cells = 0;
    let mut bytes = 0;
    for row in selection.rows() {
        let source = source_row(row, shown)
            .and_then(|row| rows.get(row))
            .ok_or(Problem::RowMissing)?;
        let mut values = Vec::new();
        for column in selection.columns() {
            cells += 1;
            if cells > CLIPBOARD_CELLS {
                return Err(Problem::CopyTooManyCells);
            }
            let value = source.get(column).map_or("", String::as_str);
            values.push(serialize_cell(value, '\t', false));
        }
        let fields = values.join("\t");
        // Paste would read a bare empty last line as the final newline and drop the row.
        let last = row > *selection.rows().start() && row == *selection.rows().end();
        let record = if fields.is_empty() && last {
            "\"\"".to_owned()
        } else {
            fields
        };
        bytes += record.len() + usize::from(!records.is_empty());
        if bytes > CLIPBOARD_BYTES {
            return Err(Problem::CopyTooLarge);
        }
        records.push(record);
    }
    Ok(records.join("\n"))
}

/// What pasting `text` over `selection` writes into which cells.
pub fn pasted(
    text: &str,
    selection: &Selection,
    rows: usize,
    columns: usize,
    shown: Option<&[usize]>,
) -> Result<Vec<CellEdit>, Problem> {
    if text.len() > CLIPBOARD_BYTES {
        return Err(Problem::PasteTooManyCells);
    }
    let pasted = if text.is_empty() {
        vec![vec![String::new()]]
    } else {
        parse(text, '\t')?
    };
    let fill = pasted.len() == 1 && pasted[0].len() == 1;
    let (first_row, first_column) = (*selection.rows().start(), *selection.columns().start());
    let (height, width) = if fill {
        (selection.rows().count(), selection.columns().count())
    } else {
        (
            pasted.len(),
            pasted.iter().map(Vec::len).max().unwrap_or_default(),
        )
    };
    let view_rows = shown.map_or(rows, |shown| shown.len() + 1);
    if first_row + height > view_rows || first_column + width > columns {
        return Err(Problem::PasteExceedsTable);
    }
    if height * width > CLIPBOARD_CELLS {
        return Err(Problem::PasteTooManyCells);
    }
    let mut edits = Vec::new();
    for row in 0..height {
        let target = source_row(first_row + row, shown).ok_or(Problem::RowMissing)?;
        for column in 0..width {
            let value = if fill {
                pasted[0][0].clone()
            } else {
                pasted
                    .get(row)
                    .and_then(|row| row.get(column))
                    .cloned()
                    .unwrap_or_default()
            };
            edits.push(CellEdit {
                row: target,
                column: first_column + column,
                value,
            });
        }
    }
    Ok(edits)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort {
    pub column: usize,
    pub ascending: bool,
}

/// Words by their letters whatever the case, and the numbers in them by their value.
fn collate(a: &str, b: &str) -> Ordering {
    let mut left = a.chars().peekable();
    let mut right = b.chars().peekable();
    loop {
        let (Some(&x), Some(&y)) = (left.peek(), right.peek()) else {
            return left.peek().is_some().cmp(&right.peek().is_some());
        };
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let run = |chars: &mut std::iter::Peekable<std::str::Chars<'_>>| {
                let mut digits = String::new();
                while let Some(digit) = chars.next_if(char::is_ascii_digit) {
                    digits.push(digit);
                }
                digits.trim_start_matches('0').to_owned()
            };
            let (x, y) = (run(&mut left), run(&mut right));
            let order = x.len().cmp(&y.len()).then_with(|| x.cmp(&y));
            if order.is_ne() {
                return order;
            }
        } else {
            // Signs and marks before digits, digits before letters, as the collation of Unicode has them.
            let key = |c: char| {
                let rank = if c.is_alphabetic() {
                    2
                } else {
                    u8::from(c.is_numeric())
                };
                (rank, c.to_lowercase().next().unwrap_or(c))
            };
            let order = key(x).cmp(&key(y));
            if order.is_ne() {
                return order;
            }
            left.next();
            right.next();
        }
    }
}

macro_rules! pattern {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pattern).expect("a pattern"));
    };
}

pattern!(
    PLAIN_NUMBER,
    r"(?i)^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$"
);
// `1,200.50`. A leading 0 (`0,750`) means the comma is a decimal point.
pattern!(
    GROUPED_NUMBER,
    r"^[+-]?(?:[1-9]\d{0,2}(?:,\d{3})+|\d+)(?:\.\d+)?$"
);
// Amounts that sorted by value before units could also follow: `-$5`, `12%`.
pattern!(FORMATTED_NUMBER, r"^[+-]?[$€£¥]?[+-]?[\d.,]+%?$");
// How spreadsheets write amounts: `-$5`, `$-5`, `1 250,50 €`, `(75.00)`, `12 %`, `EUR 9`.
pattern!(
    AMOUNT,
    concat!(
        r"^(\()?([-+−]?)[ \u{a0}\u{2009}\u{202f}]?([\p{Sc}%]|zł|kr|Kč|CHF|EUR|GBP|USD)?",
        r"[ \u{a0}\u{2009}\u{202f}]?(\()?([-+−]?)",
        r"(\d{1,3}(?:[ \u{a0}\u{2009}\u{202f}]\d{3})+(?:[.,]\d+)?|[\d.,]*\d)",
        r"[ \u{a0}\u{2009}\u{202f}]?([\p{Sc}%]|zł|kr|Kč|CHF|EUR|GBP|USD)?(\))?$"
    )
);
pattern!(MAYBE_COMMA_NUMBER, r"(?i)^[-+$€£¥\d.]*,[-+\d.,e%]*$");
pattern!(SHORT_NUMBER, r"^-?\d+(?:\.\d+)?$");
pattern!(THOUSANDS_OR_DECIMAL, r"^-?[1-9]\d{0,2}\.\d{3}$");
pattern!(
    SURELY_DECIMAL,
    r",\d{3}\.|^-?0?\.\d|^-?0\.|^-?\d+\.(?:\d{1,2}|\d{4,})$"
);
pattern!(GROUPED_WITH_POINT, r",\d{3}[.,]");

struct Amount {
    text: String,
    unit: String,
    bracketed: bool,
}

/// The number in an amount without its unit, spaces or parentheses; other text comes back as it is.
fn amount(cell: &str) -> Amount {
    let as_it_is = || Amount {
        text: cell.to_owned(),
        unit: String::new(),
        bracketed: false,
    };
    if SHORT_NUMBER.is_match(cell) {
        return as_it_is();
    }
    let Some(found) = AMOUNT.captures(cell) else {
        return as_it_is();
    };
    let group = |at| found.get(at).map_or("", |m| m.as_str());
    let signs: Vec<&str> = [1, 2, 4, 5]
        .into_iter()
        .map(group)
        .filter(|sign| !sign.is_empty())
        .collect();
    let (before, after) = (group(3), group(7));
    let open = !group(1).is_empty() || !group(4).is_empty();
    let close = !group(8).is_empty();
    if signs.len() > 1 || (!before.is_empty() && !after.is_empty()) || open != close {
        return as_it_is();
    }
    let minus = if signs.first().is_some_and(|&sign| sign != "+") {
        "-"
    } else {
        ""
    };
    let digits: String = group(6).chars().filter(|c| !c.is_whitespace()).collect();
    Amount {
        text: format!("{minus}{digits}"),
        unit: format!("{before}{after}"),
        bracketed: close,
    }
}

fn number(text: &str) -> Option<f64> {
    (PLAIN_NUMBER.is_match(text) || GROUPED_NUMBER.is_match(text))
        .then(|| text.replace(',', "").parse().ok())
        .flatten()
}

/// `1.250,50` as `1,250.50`.
fn swapped(cell: &str) -> String {
    cell.chars()
        .map(|c| match c {
            ',' => '.',
            '.' => ',',
            other => other,
        })
        .collect()
}

/// A numeric cell without rounding: whether it is below zero, how many digits stand before the point, and the
/// digits.
fn exact(cell: &str) -> (bool, i64, String) {
    let cell = cell.replace(',', "").to_lowercase();
    let (mantissa, exponent) = cell.split_once('e').unwrap_or((&cell, "0"));
    let negative = mantissa.starts_with('-');
    let mantissa = mantissa.trim_start_matches(['+', '-']);
    let (whole, part) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let exponent: i64 = exponent.parse().unwrap_or(0).clamp(-400, 400);
    let digits = format!("{whole}{part}");
    let zeros = digits.len() - digits.trim_start_matches('0').len();
    let digits = digits.trim_matches('0').to_owned();
    let magnitude =
        i64::try_from(whole.len()).unwrap_or(0) - i64::try_from(zeros).unwrap_or(0) + exponent;
    if digits.is_empty() {
        (false, i64::MIN, digits)
    } else {
        (negative, magnitude, digits)
    }
}

fn compare_exactly(a: &str, b: &str) -> Ordering {
    let (left, right) = (exact(a), exact(b));
    match (left.0, right.0) {
        (false, true) => Ordering::Greater,
        (true, false) => Ordering::Less,
        (negative, _) => {
            let order = left.1.cmp(&right.1).then_with(|| left.2.cmp(&right.2));
            if negative { order.reverse() } else { order }
        }
    }
}

enum Value {
    Number(f64),
    Text(String),
}

/// How a column of amounts is ordered; none when it is not one.
fn numeric_column(
    rows: &[Vec<String>],
    column: usize,
    delimiter: char,
) -> Option<impl Fn(usize, usize) -> Ordering> {
    let cell = |row: &Vec<String>| row.get(column).map_or("", |cell| cell.trim()).to_owned();
    let amounts: Vec<Amount> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| amount(&if index == 0 { String::new() } else { cell(row) }))
        .collect();
    let written: Vec<&str> = amounts.iter().map(|amount| amount.text.as_str()).collect();
    // One cell that is a number only with a decimal comma (`1,25`) settles how the column is written.
    let mut parsed = BTreeMap::new();
    let decimal_comma = written.iter().enumerate().any(|(index, cell)| {
        if !MAYBE_COMMA_NUMBER.is_match(cell) {
            return false;
        }
        let as_written = number(cell);
        parsed.insert(index, as_written);
        as_written.is_none() && number(&swapped(cell)).is_some()
    });
    let cells: Vec<String> = written
        .iter()
        .map(|&cell| {
            if decimal_comma {
                swapped(cell)
            } else {
                cell.to_owned()
            }
        })
        .collect();
    // In a file separated by semicolons, `1,500` alone could be 1500 or 1.5; `1,200.50` settles it.
    let may_be_decimal_comma = delimiter == ';'
        && !decimal_comma
        && !written.iter().enumerate().any(|(index, cell)| {
            GROUPED_WITH_POINT.is_match(cell) && parsed.get(&index).is_some_and(Option::is_some)
        });
    // Beside `(961)` or `99 €`, `2.050` may be 2050 or 2.05 until a cell such as `5.25` settles it.
    let unclear_point = !decimal_comma
        && amounts.iter().enumerate().any(|(index, amount)| {
            amount.bracketed
                || (!amount.unit.is_empty() && !FORMATTED_NUMBER.is_match(&cell(&rows[index])))
        })
        && written
            .iter()
            .any(|cell| THOUSANDS_OR_DECIMAL.is_match(cell))
        && !written.iter().any(|cell| SURELY_DECIMAL.is_match(cell));
    let mut units = HashSet::new();
    let values: Vec<Value> = cells
        .iter()
        .enumerate()
        .map(|(index, cell)| {
            let found = if may_be_decimal_comma && cell.contains(',') {
                None
            } else {
                match parsed.get(&index) {
                    Some(&before) if !decimal_comma => before,
                    _ => number(cell),
                }
            };
            let unit = &amounts[index].unit;
            if found.is_some() && !unit.is_empty() {
                units.insert(unit.clone());
            }
            found.map_or_else(|| Value::Text(cell.clone()), Value::Number)
        })
        .collect();
    let digit = |text: &str| text.chars().any(|c| c.is_ascii_digit());
    if units.len() > 1
        || unclear_point
        || !amounts
            .iter()
            .any(|amount| digit(&amount.text) && !amount.bracketed)
        || !values.iter().any(|value| matches!(value, Value::Number(_)))
        || values
            .iter()
            .any(|value| matches!(value, Value::Text(text) if digit(text)))
    {
        return None;
    }
    // Text stays on its collation side of the numbers: blanks and dashes before, N/A after.
    let ranks: Vec<u8> = values
        .iter()
        .map(|value| match value {
            Value::Number(_) => 1,
            Value::Text(text) if collate(text, "0").is_lt() => 0,
            Value::Text(_) => 2,
        })
        .collect();
    Some(move |a: usize, b: usize| match (&values[a], &values[b]) {
        (Value::Number(x), Value::Number(y)) if x.partial_cmp(y) != Some(Ordering::Equal) => {
            x.total_cmp(y)
        }
        // Long amounts can share a double.
        (Value::Number(_), Value::Number(_)) => compare_exactly(&cells[a], &cells[b]),
        _ => ranks[a].cmp(&ranks[b]),
    })
}

/// The records that are shown, in their order; none when that is all of them as they stand.
pub fn inspected(
    rows: &[Vec<String>],
    filter: &str,
    sort: Option<Sort>,
    delimiter: char,
) -> Option<Vec<usize>> {
    if filter.is_empty() && sort.is_none() {
        return None;
    }
    let query = filter.to_lowercase();
    let mut shown: Vec<usize> = (1..rows.len())
        .filter(|&row| {
            query.is_empty()
                || rows[row]
                    .iter()
                    .any(|cell| cell.to_lowercase().contains(&query))
        })
        .collect();
    if let Some(sort) = sort {
        let numbers = numeric_column(rows, sort.column, delimiter);
        let cell = |row: usize| rows[row].get(sort.column).map_or("", String::as_str);
        shown.sort_by(|&a, &b| {
            let order = numbers
                .as_ref()
                .map_or(Ordering::Equal, |compare| compare(a, b))
                .then_with(|| collate(cell(a), cell(b)));
            let order = if sort.ascending {
                order
            } else {
                order.reverse()
            };
            order.then(a.cmp(&b))
        });
    }
    Some(shown)
}

#[cfg(test)]
mod tests;
