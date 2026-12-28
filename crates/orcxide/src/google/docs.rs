// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-docs.ts
//   src/main/google/google-docs-text.ts
//   src/main/google/google-docs-paragraph-element.ts
//   src/main/google/google-docs-comments.ts
//   src/main/google/google-docs-replacement-preview.ts
//   src/shared/rpc-contract/google-files-params.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A Doc read as text, and edits that name exact text, never places: the text is found in a fresh read, and an edit
//! whose text is not there exactly once is refused, unless all are asked for. With suggestions, the owner accepts or
//! rejects the edits in Docs.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use serde::Serialize;
use serde_json::{Value, json};

use super::api::{Api, Body};
use super::drive::{self, Folder, Part};
use super::markdown;
use super::scopes::Service;

/// The line break of Docs inside a paragraph (Shift+Enter).
const VERTICAL_TAB: char = '\u{b}';
const COMMENTS_BUDGET: usize = 3_000;
const MAX_COMMENT_PAGES: usize = 20;
/// The most that the check of several replacements lets a doc grow to.
const PREVIEW_MOST: usize = 2_000_000;

fn link_of(id: &str) -> String {
    format!("https://docs.google.com/document/d/{id}/edit")
}

fn text_of<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn items<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value
        .get(key)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

struct Doc {
    id: String,
    title: String,
    revision: Option<String>,
    body: Value,
}

fn get_doc(api: &Api, given: &str) -> Result<Doc, String> {
    let id = drive::require_id(given, "doc")?;
    let url = format!(
        "{}/{}?includeTabsContent=true&suggestionsViewMode=SUGGESTIONS_INLINE",
        api.host.ends.docs,
        super::sheets::encoded(&id)
    );
    let body = api
        .find(Service::Docs, &url)?
        .ok_or_else(|| format!("No doc {id} that {} can see.", api.email))?;
    let id = text_of(&body, "documentId")
        .ok_or("Google answered in a shape orcxide does not understand.")?
        .to_owned();
    Ok(Doc {
        id,
        title: text_of(&body, "title").unwrap_or_default().to_owned(),
        revision: text_of(&body, "revisionId").map(str::to_owned),
        body,
    })
}

struct Tab<'a> {
    id: Option<&'a str>,
    title: Option<&'a str>,
    content: &'a Value,
}

/// Every tab, children after their parent; a doc without tabs is its own one.
fn tabs(doc: &Value) -> Vec<Tab<'_>> {
    fn walk<'a>(tabs: &'a [Value], all: &mut Vec<Tab<'a>>) {
        for tab in tabs {
            all.push(Tab {
                id: tab.pointer("/tabProperties/tabId").and_then(Value::as_str),
                title: tab.pointer("/tabProperties/title").and_then(Value::as_str),
                content: &tab["documentTab"],
            });
            walk(items(tab, "childTabs"), all);
        }
    }
    let mut all = Vec::new();
    walk(items(doc, "tabs"), &mut all);
    if all.is_empty() {
        all.push(Tab {
            id: None,
            title: None,
            content: doc,
        });
    }
    all
}

/// What a part of a paragraph reads as, and what holds its suggestions.
fn element(part: &Value) -> Option<(String, &Value)> {
    let labelled = |label: Option<&str>, value: &str| match label {
        Some(label) if !label.is_empty() && label != value => format!("{label} ({value})"),
        _ => value.to_owned(),
    };
    if let Some(run) = part.get("textRun") {
        let content = text_of(run, "content").unwrap_or_default();
        return Some((
            content.strip_suffix('\n').unwrap_or(content).to_owned(),
            run,
        ));
    }
    if let Some(person) = part.get("person")
        && let Some(about) = person.get("personProperties")
        && let Some(email) = text_of(about, "email")
    {
        return Some((labelled(text_of(about, "name"), email), person));
    }
    if let Some(link) = part.get("richLink")
        && let Some(about) = link.get("richLinkProperties")
        && let (Some(title), Some(uri)) = (text_of(about, "title"), text_of(about, "uri"))
    {
        return Some((labelled(Some(title), uri), link));
    }
    let date = part.get("dateElement")?;
    let shown = date.get("dateElementProperties")?;
    Some((
        text_of(shown, "displayText").unwrap_or_default().to_owned(),
        date,
    ))
}

fn render_element(part: &Value, suggestions: &mut BTreeSet<String>) -> String {
    let Some((content, holder)) = element(part) else {
        return String::new();
    };
    let inserted = items(holder, "suggestedInsertionIds");
    let deleted = items(holder, "suggestedDeletionIds");
    suggestions.extend(
        inserted
            .iter()
            .chain(deleted)
            .filter_map(Value::as_str)
            .map(str::to_owned),
    );
    if !deleted.is_empty() {
        format!("[-{content}-]")
    } else if !inserted.is_empty() {
        format!("[+{content}+]")
    } else {
        content
    }
}

struct Render<'a> {
    lists: &'a Value,
    /// The footnotes of the tab, by id, with their labels in the order they were met.
    footnotes: Vec<(String, String)>,
    prefix: String,
    suggestions: BTreeSet<String>,
}

impl Render<'_> {
    fn paragraph(&mut self, paragraph: &Value) -> String {
        let mut text = String::new();
        for part in items(paragraph, "elements") {
            let reference = part.get("footnoteReference");
            let id = reference.and_then(|r| text_of(r, "footnoteId"));
            let (Some(reference), Some(id), None) = (reference, id, part.get("textRun")) else {
                text.push_str(&render_element(part, &mut self.suggestions));
                continue;
            };
            let known = self.footnotes.iter().position(|(known, _)| known == id);
            let at = known.unwrap_or_else(|| {
                let number = text_of(reference, "footnoteNumber")
                    .filter(|n| !n.is_empty())
                    .map_or_else(|| (self.footnotes.len() + 1).to_string(), str::to_owned);
                self.footnotes
                    .push((id.to_owned(), format!("{}{number}", self.prefix)));
                self.footnotes.len() - 1
            });
            let mut run = reference.clone();
            run["content"] = json!(format!("[^{}]", self.footnotes[at].1));
            text.push_str(&render_element(
                &json!({"textRun": run}),
                &mut self.suggestions,
            ));
        }
        text.replace(VERTICAL_TAB, "\n")
    }

    fn content(&mut self, content: &[Value]) -> Vec<String> {
        let mut lines = Vec::new();
        for element in content {
            if let Some(table) = element.get("table") {
                let mut rows = Vec::new();
                for row in items(table, "tableRows") {
                    let cells: Vec<String> = items(row, "tableCells")
                        .iter()
                        .map(|cell| {
                            self.content(items(cell, "content"))
                                .join(" ")
                                // A raw line break inside a cell would end the row.
                                .replace('\n', "<br>")
                                .replace('|', "\\|")
                        })
                        .collect();
                    rows.push(format!("| {} |", cells.join(" | ")));
                }
                if !rows.is_empty() {
                    let width = items(table, "tableRows")
                        .first()
                        .map_or(0, |row| items(row, "tableCells").len());
                    rows.insert(1, format!("|{}", " --- |".repeat(width)));
                }
                lines.append(&mut rows);
                continue;
            }
            let Some(paragraph) = element.get("paragraph") else {
                continue;
            };
            let text = self.paragraph(paragraph);
            let style = paragraph
                .pointer("/paragraphStyle/namedStyleType")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if let Some(bullet) = paragraph.get("bullet") {
                let level = bullet
                    .get("nestingLevel")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let list = text_of(bullet, "listId").unwrap_or_default();
                let glyph = self
                    .lists
                    .get(list)
                    .and_then(|list| {
                        list.pointer(&format!("/listProperties/nestingLevels/{level}/glyphType"))
                    })
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let numbered = ["DECIMAL", "ALPHA", "ROMAN"]
                    .iter()
                    .any(|kind| glyph.contains(kind));
                let mark = if numbered { "1." } else { "-" };
                let indent = "  ".repeat(usize::try_from(level).unwrap_or(0).min(20));
                lines.push(format!("{indent}{mark} {text}"));
                continue;
            }
            let heading = style
                .strip_prefix("HEADING_")
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|n| (1..10).contains(n))
                .or_else(|| (style == "TITLE").then_some(1));
            lines.push(match heading {
                Some(depth) => format!("{} {text}", "#".repeat(depth)),
                None => text,
            });
        }
        lines
    }
}

/// The doc as text like Markdown, and how many open suggestions it has.
fn render(doc: &Value) -> (String, usize) {
    let tabs = tabs(doc);
    let mut suggestions = BTreeSet::new();
    let mut parts = Vec::new();
    for (index, tab) in tabs.iter().enumerate() {
        let mut render = Render {
            lists: &tab.content["lists"],
            footnotes: Vec::new(),
            prefix: if tabs.len() > 1 {
                format!("{}-", index + 1)
            } else {
                String::new()
            },
            suggestions: std::mem::take(&mut suggestions),
        };
        let content = tab
            .content
            .pointer("/body/content")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let mut text = render.content(content).join("\n");
        // A footnote may name further ones, so the list grows while it is gone through.
        let mut at = 0;
        while at < render.footnotes.len() {
            let (id, label) = render.footnotes[at].clone();
            let found = tab
                .content
                .get("footnotes")
                .and_then(|all| all.get(&id))
                .map(|note| render.content(items(note, "content")).join("\n"));
            let note = found.unwrap_or_else(|| "(footnote content unavailable)".to_owned());
            let mut lines = note.split('\n');
            let _ = write!(text, "\n\n[^{label}]: {}", lines.next().unwrap_or_default());
            for line in lines {
                text.push_str("\n    ");
                text.push_str(line);
            }
            at += 1;
        }
        suggestions = render.suggestions;
        match tab.title {
            Some(title) if tabs.len() > 1 && !title.is_empty() => {
                parts.push(format!("=== Tab: {title} ===\n{text}"));
            }
            _ => parts.push(text),
        }
    }
    let mut text = parts.join("\n\n");
    while text.contains("\n\n\n") {
        text = text.replace("\n\n\n", "\n\n");
    }
    (text.trim().to_owned(), suggestions.len())
}

/// A stretch of the exact text of the doc, with the place of each of its characters.
struct DocText {
    tab: Option<String>,
    text: Vec<char>,
    at: Vec<u64>,
    /// In a cell of a table, where a read shows a line break as `<br>`.
    in_cell: bool,
}

fn collect(
    content: &[Value],
    tab: Option<&str>,
    join: bool,
    in_cell: bool,
    texts: &mut Vec<DocText>,
) {
    // Whether what comes next goes on the last stretch.
    let mut open = false;
    for element in content {
        for row in element
            .get("table")
            .map_or(&[][..], |table| items(table, "tableRows"))
        {
            for cell in items(row, "tableCells") {
                collect(items(cell, "content"), tab, join, true, texts);
                open = false;
            }
        }
        let paragraph = element.get("paragraph");
        let (Some(paragraph), None) = (paragraph, element.get("table")) else {
            open = false;
            continue;
        };
        let mut ends_line = false;
        for part in items(paragraph, "elements") {
            // A picture, a footnote or anything else that is no text breaks an exact match.
            let Some(run) = part.get("textRun") else {
                open = false;
                continue;
            };
            let content = text_of(run, "content").unwrap_or_default();
            if content.is_empty() {
                continue;
            }
            if !open {
                texts.push(DocText {
                    tab: tab.map(str::to_owned),
                    text: Vec::new(),
                    at: Vec::new(),
                    in_cell,
                });
                open = true;
            }
            if let Some(found) = texts.last_mut() {
                let mut at = part.get("startIndex").and_then(Value::as_u64).unwrap_or(0);
                for c in content.chars() {
                    found.text.push(c);
                    found.at.push(at);
                    at += c.len_utf16() as u64;
                }
            }
            ends_line = content.ends_with('\n');
        }
        if !join || in_cell || !ends_line {
            open = false;
        }
    }
}

/// The exact text of every body, header, footer and footnote, as Google matches against it; with `join`, that of the
/// bodies only, paragraphs outside tables running on, as a comment is anchored.
fn document_texts(doc: &Value, join: bool) -> Vec<DocText> {
    let mut texts = Vec::new();
    for tab in tabs(doc) {
        let body = tab
            .content
            .pointer("/body/content")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        collect(body, tab.id, join, false, &mut texts);
        if join {
            continue;
        }
        for group in ["headers", "footers", "footnotes"] {
            let Some(segments) = tab.content.get(group).and_then(Value::as_object) else {
                continue;
            };
            for segment in segments.values() {
                collect(items(segment, "content"), tab.id, false, false, &mut texts);
            }
        }
    }
    texts
}

/// One piece of a quote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    One(char),
    /// Two line breaks or more: a read shows any longer gap as one blank line.
    Gap,
    /// `<br>` in a cell: a line break of Docs, or the four characters themselves.
    Break,
}

fn pieces(quote: &str, in_cell: bool) -> Vec<Piece> {
    let quote: Vec<char> = quote.replace("\r\n", "\n").chars().collect();
    let mut pieces = Vec::new();
    let mut at = 0;
    while at < quote.len() {
        if in_cell && quote[at..].starts_with(&['<', 'b', 'r', '>']) {
            pieces.push(Piece::Break);
            at += 4;
            continue;
        }
        let breaks = quote[at..].iter().take_while(|&&c| c == '\n').count();
        if !in_cell && breaks >= 2 {
            pieces.push(Piece::Gap);
            at += breaks;
            continue;
        }
        pieces.push(Piece::One(quote[at]));
        at += 1;
    }
    pieces
}

/// Where the quote that starts at `start` ends, and whether a `<br>` of it was a line break.
fn matched(
    haystack: &[char],
    start: usize,
    pieces: &[Piece],
    tabs_break: bool,
) -> Option<(usize, bool)> {
    let shown = |c: char| {
        if tabs_break && c == VERTICAL_TAB {
            '\n'
        } else {
            c
        }
    };
    let mut at = start;
    let mut broke = false;
    for piece in pieces {
        match piece {
            Piece::One(c) => {
                if haystack.get(at).map(|&found| shown(found)) != Some(*c) {
                    return None;
                }
                at += 1;
            }
            Piece::Gap => {
                if at > 0 && shown(haystack[at - 1]) == '\n' {
                    return None;
                }
                let run = haystack[at..]
                    .iter()
                    .take_while(|&&c| shown(c) == '\n')
                    .count();
                if run < 2 {
                    return None;
                }
                at += run;
            }
            Piece::Break => {
                if haystack.get(at) == Some(&VERTICAL_TAB) {
                    at += 1;
                    broke = true;
                } else if haystack[at.min(haystack.len())..].starts_with(&['<', 'b', 'r', '>']) {
                    at += 4;
                } else {
                    return None;
                }
            }
        }
    }
    Some((at, broke))
}

/// Every passage that a read shows as `quote`, overlapping ones too: which stretch, from and to.
fn find_quote(texts: &[DocText], quote: &str) -> Vec<(usize, usize, usize)> {
    let has_tab = quote.contains(VERTICAL_TAB);
    let mut found = Vec::new();
    for (index, text) in texts.iter().enumerate() {
        let pieces = pieces(quote, text.in_cell);
        if pieces.is_empty() {
            continue;
        }
        let tabs_break = !text.in_cell && !has_tab;
        for start in 0..text.text.len() {
            if let Some((end, _)) = matched(&text.text, start, &pieces, tabs_break) {
                found.push((index, start, end));
            }
        }
    }
    found
}

fn fold(c: char, match_case: bool) -> char {
    if match_case {
        c
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

/// Where `needle` is in `text`, without overlaps.
fn places(text: &[char], needle: &[char], match_case: bool) -> Vec<usize> {
    let mut found = Vec::new();
    let mut at = 0;
    while !needle.is_empty() && at + needle.len() <= text.len() {
        let same = needle
            .iter()
            .zip(&text[at..])
            .all(|(&a, &b)| fold(a, match_case) == fold(b, match_case));
        if same {
            found.push(at);
            at += needle.len();
        } else {
            at += 1;
        }
    }
    found
}

#[derive(Debug, Clone)]
pub struct Pair {
    pub old: String,
    pub new: String,
}

fn brief(text: &str) -> String {
    let flat: Vec<&str> = text.split_whitespace().collect();
    super::text::clip(&flat.join(" "), 60).to_owned()
}

/// Why the pairs cannot all be applied, if so: each old text must be there as asked, after the ones before it.
fn problems(
    texts: &[DocText],
    pairs: &[Pair],
    suggest: bool,
    all: bool,
    case: bool,
) -> Vec<String> {
    // Outside a cell a read shows a line break as a new line, so `<br>` there is only itself.
    let mut shown: Vec<(Vec<char>, bool)> = texts
        .iter()
        .map(|t| {
            let text = t
                .text
                .iter()
                .map(|&c| {
                    if !t.in_cell && c == VERTICAL_TAB {
                        '\n'
                    } else {
                        c
                    }
                })
                .collect();
            (text, t.in_cell)
        })
        .collect();
    let mut size: usize = shown.iter().map(|(text, _)| text.len()).sum();
    let most = size.max(PREVIEW_MOST);
    let mut problems = Vec::new();
    for (index, pair) in pairs.iter().enumerate() {
        let label = if pairs.len() > 1 {
            format!("Pair {} (\"{}\")", index + 1, brief(&pair.old))
        } else {
            format!("\"{}\"", brief(&pair.old))
        };
        let spans = format!("{label} spans a line break; replace one paragraph at a time.");
        if pair.old.contains(['\n', VERTICAL_TAB]) {
            problems.push(spans);
            continue;
        }
        let needle: Vec<char> = pair.old.chars().collect();
        let found: Vec<Vec<usize>> = shown
            .iter()
            .map(|(text, _)| places(text, &needle, case))
            .collect();
        let count: usize = found.iter().map(Vec::len).sum();
        let folded: String = pair.old.chars().map(|c| fold(c, case)).collect();
        let wanted = pieces(&folded, true);
        let across = wanted.contains(&Piece::Break)
            && shown
                .iter()
                .filter(|(_, in_cell)| *in_cell)
                .any(|(text, _)| {
                    let text: Vec<char> = text.iter().map(|&c| fold(c, case)).collect();
                    (0..text.len()).any(|at| {
                        matched(&text, at, &wanted, false).is_some_and(|(_, broke)| broke)
                    })
                });
        if across && (count == 0 || !all) {
            problems.push(spans);
        } else if count == 0 {
            problems.push(format!(
                "{label} isn't in the doc. Copy it exactly from `orcxide docs read`."
            ));
        } else if count > 1 && !all {
            problems.push(format!(
                "{label} is in the doc {count} times. Quote more of the text around it, or pass --all."
            ));
        } else if !suggest && index + 1 < pairs.len() {
            // How Google matches later pairs against open suggestions is unknown, so only direct edits are tried.
            let new: Vec<char> = pair.new.chars().collect();
            size = (size + count * new.len()).saturating_sub(count * needle.len());
            if size > most {
                // Later pairs cannot be checked without this one.
                problems.push(format!(
                    "{label} makes the doc too large to check the later pairs. Use fewer pairs or shorter text."
                ));
                break;
            }
            for ((text, _), starts) in shown.iter_mut().zip(found) {
                for start in starts.into_iter().rev() {
                    text.splice(start..start + needle.len(), new.iter().copied());
                }
            }
        }
    }
    problems
}

#[derive(Debug, Serialize)]
pub struct Reply {
    pub author: String,
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct Comment {
    pub author: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    pub replies: Vec<Reply>,
}

fn ellipsized(text: &str, most: usize) -> String {
    let kept = super::text::clip(text, most);
    if kept.len() == text.len() {
        kept.to_owned()
    } else {
        format!("{}…", super::text::clip(text, most.saturating_sub(1)))
    }
}

fn said(value: &Value, most: usize) -> (String, String) {
    let author = value
        .pointer("/author/displayName")
        .and_then(Value::as_str)
        .unwrap_or("someone");
    (
        ellipsized(author, 80),
        ellipsized(text_of(value, "content").unwrap_or_default(), most),
    )
}

/// The open comments of a doc, and whether there are pages of them that were not read.
fn open_comments(api: &Api, id: &str, pages: usize) -> Result<(Vec<Comment>, bool), String> {
    let mut comments = Vec::new();
    let mut token: Option<String> = None;
    for page in 0..pages {
        let mut query = vec![
            (
                "fields",
                "nextPageToken,comments(content,resolved,deleted,author(displayName),quotedFileContent(value),replies(content,deleted,author(displayName)))",
            ),
            ("pageSize", "100"),
        ];
        if let Some(token) = &token {
            query.push(("pageToken", token));
        }
        let url = drive::address(
            &api.host.ends.drive,
            &format!("/files/{}/comments", super::sheets::encoded(id)),
            &query,
        )?;
        let answer = match api.get(Service::Drive, &url) {
            Ok(answer) => answer,
            // The first page fails the read; a later one keeps what was read as a lower bound.
            Err(error) if page == 0 => return Err(error),
            Err(_) => return Ok((comments, true)),
        };
        let flag = |value: &Value, key| value.get(key).and_then(Value::as_bool) == Some(true);
        for comment in items(&answer, "comments") {
            if flag(comment, "resolved") || flag(comment, "deleted") {
                continue;
            }
            let (author, text) = said(comment, 500);
            let replies: Vec<&Value> = items(comment, "replies")
                .iter()
                .filter(|reply| {
                    !flag(reply, "deleted")
                        && text_of(reply, "content").is_some_and(|c| !c.is_empty())
                })
                .collect();
            comments.push(Comment {
                author,
                text,
                quote: comment
                    .pointer("/quotedFileContent/value")
                    .and_then(Value::as_str)
                    .filter(|quote| !quote.is_empty())
                    .map(|quote| ellipsized(quote, 200)),
                replies: replies[replies.len().saturating_sub(3)..]
                    .iter()
                    .map(|reply| {
                        let (author, text) = said(reply, 300);
                        Reply { author, text }
                    })
                    .collect(),
            });
        }
        token = text_of(&answer, "nextPageToken")
            .filter(|t| !t.is_empty())
            .map(str::to_owned);
        if token.is_none() {
            return Ok((comments, false));
        }
    }
    Ok((comments, true))
}

/// The comments that fit beside the first page of the text, the oldest first.
fn in_budget(comments: Vec<Comment>) -> Vec<Comment> {
    let mut used = 0;
    comments
        .into_iter()
        .take_while(|comment| {
            used += serde_json::to_string(comment).map_or(0, |json| json.chars().count());
            used <= COMMENTS_BUDGET
        })
        .collect()
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Read {
    pub account: String,
    pub id: String,
    pub title: String,
    pub link: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<Part>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
    pub suggestions: usize,
    pub comments: Vec<Comment>,
    pub open_comments: usize,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub more_comments: bool,
}

pub fn read_doc(api: &Api, given: &str, offset: usize) -> Result<Read, String> {
    let doc = get_doc(api, given)?;
    let later = offset > 0;
    // Later pages show no comments, so one page of them is enough for their count.
    let pages = if later { 1 } else { MAX_COMMENT_PAGES };
    let (comments, more) = open_comments(api, &doc.id, pages)?;
    let (text, suggestions) = render(&doc.body);
    let page = drive::page_of(&text, offset);
    Ok(Read {
        account: api.email.clone(),
        link: link_of(&doc.id),
        id: doc.id,
        title: doc.title,
        part: drive::part_of(&page, offset),
        next_offset: page.next(),
        text: page.body,
        suggestions,
        open_comments: comments.len(),
        comments: if later {
            Vec::new()
        } else {
            in_budget(comments)
        },
        more_comments: more,
    })
}

#[derive(Debug, Serialize)]
pub struct Written {
    pub account: String,
    pub id: String,
    pub title: String,
    pub link: String,
    pub done: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<Folder>,
}

fn written(api: &Api, doc: &Doc, done: String) -> Written {
    Written {
        account: api.email.clone(),
        id: doc.id.clone(),
        title: doc.title.clone(),
        link: link_of(&doc.id),
        done,
        folder: None,
    }
}

/// A new doc from Markdown, through Drive's own import of it.
pub fn create(
    api: &Api,
    title: &str,
    source: &str,
    folder: Option<&str>,
) -> Result<Written, String> {
    let folder = folder
        .map(|folder| drive::resolve_folder(api, folder, false))
        .transpose()?;
    let mut metadata = json!({"name": title, "mimeType": drive::DOC_TYPE});
    if let Some(folder) = &folder {
        metadata["parents"] = json!([folder.id]);
    }
    let file = drive::import(api, &metadata, "text/markdown", source.as_bytes())?;
    let summary = drive::summarize(&file);
    Ok(Written {
        account: api.email.clone(),
        link: summary.link.unwrap_or_else(|| link_of(&file.id)),
        id: file.id,
        title: file.name,
        done: "Created".to_owned(),
        folder,
    })
}

/// Apply `requests` to the doc as it was read: Google refuses them if it changed meanwhile.
fn batch_update(api: &Api, doc: &Doc, requests: &[Value], suggest: bool) -> Result<Value, String> {
    let url = format!(
        "{}/{}:batchUpdate",
        api.host.ends.docs,
        super::sheets::encoded(&doc.id)
    );
    let mut body = json!({"requests": requests});
    if let Some(revision) = &doc.revision {
        body["writeControl"]["requiredRevisionId"] = json!(revision);
    }
    if suggest {
        body["writeControl"]["writeMode"] = json!("SUGGEST");
    }
    api.send(Service::Docs, "POST", &url, &Body::Json(body), None)
}

/// Point every range and place of a request at one tab.
fn with_tab(request: &mut Value, tab: &str) {
    match request {
        Value::Object(map) => {
            for (key, value) in map {
                if (key == "range" || key == "location") && value.is_object() {
                    value["tabId"] = json!(tab);
                } else {
                    with_tab(value, tab);
                }
            }
        }
        Value::Array(all) => all.iter_mut().for_each(|value| with_tab(value, tab)),
        _ => {}
    }
}

/// Markdown added at the end of the first tab of the doc, as a new paragraph.
pub fn append(api: &Api, given: &str, source: &str) -> Result<Written, String> {
    if source.is_empty() {
        return Err("Give the text to add with --body or --body-file.".to_owned());
    }
    let doc = get_doc(api, given)?;
    let tabs = tabs(&doc.body);
    let first = tabs.first();
    let content = first
        .and_then(|tab| tab.content.pointer("/body/content"))
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let last = content.last();
    // The body always ends with a new line; the new text goes just before it.
    let end = last
        .and_then(|last| last.get("endIndex"))
        .and_then(Value::as_u64)
        .unwrap_or(2);
    let has_content = last
        .and_then(|last| last.get("paragraph"))
        .is_some_and(|paragraph| {
            items(paragraph, "elements").iter().any(|part| {
                part.get("textRun").is_none_or(|run| {
                    !text_of(run, "content")
                        .unwrap_or_default()
                        .trim()
                        .is_empty()
                })
            })
        });
    let index = usize::try_from(end.saturating_sub(1)).map_err(|error| error.to_string())?;
    let mut requests = markdown::requests(source, index, has_content)?;
    if let Some(tab) = first.and_then(|tab| tab.id) {
        for request in &mut requests {
            with_tab(request, tab);
        }
    }
    if requests.is_empty() {
        return Err(
            "That Markdown has no text to add. Give text with --body or --body-file.".into(),
        );
    }
    batch_update(api, &doc, &requests, false)?;
    Ok(written(api, &doc, "Added to the end".to_owned()))
}

/// Exact replacements in one edit that applies all or none, after each old text was checked.
pub fn replace(
    api: &Api,
    given: &str,
    pairs: &[Pair],
    suggest: bool,
    all: bool,
    match_case: bool,
) -> Result<Written, String> {
    let fits = |text: &str| text.chars().count() <= 10_000;
    if pairs.is_empty()
        || pairs.len() > 500
        || pairs
            .iter()
            .any(|pair| pair.old.is_empty() || !fits(&pair.old) || !fits(&pair.new))
    {
        return Err(
            "Give 1 to 500 pairs, each old text of 1 to 10,000 characters and each new one of at most 10,000."
                .to_owned(),
        );
    }
    let doc = get_doc(api, given)?;
    let texts = document_texts(&doc.body, false);
    let problems = problems(&texts, pairs, suggest, all, match_case);
    if !problems.is_empty() {
        return Err(format!("Nothing changed. {}", problems.join(" ")));
    }
    let requests: Vec<Value> = pairs
        .iter()
        .map(|pair| {
            json!({"replaceAllText": {
                "containsText": {"text": pair.old, "matchCase": match_case},
                "replaceText": pair.new,
            }})
        })
        .collect();
    let answer = batch_update(api, &doc, &requests, suggest)?;
    let changed: u64 = items(&answer, "replies")
        .iter()
        .filter_map(|reply| {
            reply
                .pointer("/replaceAllText/occurrencesChanged")
                .and_then(Value::as_u64)
        })
        .sum();
    let done = format!(
        "{} {changed} change{}{}",
        if suggest { "Suggested" } else { "Made" },
        if changed == 1 { "" } else { "s" },
        if suggest {
            "; the owner accepts or rejects them in Docs"
        } else {
            ""
        }
    );
    Ok(written(api, &doc, done))
}

/// A comment on the doc, anchored to the quoted text when `on` is given.
pub fn comment(api: &Api, given: &str, text: &str, on: Option<&str>) -> Result<Written, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Give the comment with --body or --body-file.".to_owned());
    }
    // Google keeps 2,048.
    if text.encode_utf16().count() > 1_900 {
        return Err("A comment takes up to 1,900 characters.".to_owned());
    }
    if on.is_some_and(|on| on.chars().count() > 10_000) {
        return Err("--on takes up to 10,000 characters.".to_owned());
    }
    let doc = get_doc(api, given)?;
    let Some(on) = on else {
        let url = drive::address(
            &api.host.ends.drive,
            &format!("/files/{}/comments", super::sheets::encoded(&doc.id)),
            &[("fields", "id")],
        )?;
        let body = Body::Json(json!({"content": text}));
        api.send(Service::Drive, "POST", &url, &body, None)?;
        return Ok(written(api, &doc, "Commented on the doc".to_owned()));
    };
    let texts = document_texts(&doc.body, true);
    let found = find_quote(&texts, on);
    let [(index, start, end)] = found[..] else {
        return Err(if found.is_empty() {
            format!(
                "\"{}\" isn't in the doc. Copy it exactly from `orcxide docs read`.",
                brief(on)
            )
        } else {
            format!(
                "\"{}\" is in the doc {} times. Quote more of the text around it.",
                brief(on),
                found.len()
            )
        });
    };
    let stretch = &texts[index];
    let from = stretch.at.get(start).copied().unwrap_or(0);
    let to = stretch
        .at
        .get(end.saturating_sub(1))
        .zip(stretch.text.get(end.saturating_sub(1)))
        .map_or(from + 1, |(at, c)| at + c.len_utf16() as u64);
    let mut range = json!({"startIndex": from, "endIndex": to});
    if let Some(tab) = &stretch.tab {
        range["tabId"] = json!(tab);
    }
    let request = json!({"insertComment": {"content": text, "range": range}});
    let answer = batch_update(api, &doc, &[request], false)?;
    let state = text_of(&answer, "commentUpdateState");
    if state != Some("ALL_SAVED") {
        return Err(format!(
            "Google didn't save the comment ({}). Try again.",
            state.unwrap_or("no answer")
        ));
    }
    Ok(written(
        api,
        &doc,
        "Commented on the quoted text".to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(start: u64, text: &str) -> Value {
        json!({"startIndex": start, "textRun": {"content": text}})
    }

    fn sample() -> Value {
        json!({"documentId": "d", "tabs": [{"tabProperties": {"tabId": "t.0"}, "documentTab": {
            "lists": {"l": {"listProperties": {"nestingLevels": [{"glyphType": "DECIMAL"}]}}},
            "body": {"content": [
                {"paragraph": {"paragraphStyle": {"namedStyleType": "HEADING_2"}, "elements": [run(1, "Plan 😀\n")]}},
                {"paragraph": {"bullet": {"listId": "l"}, "elements": [
                    run(9, "by Friday"),
                    {"startIndex": 18, "textRun": {"content": " maybe\n", "suggestedInsertionIds": ["s1"]}}]}},
                {"table": {"tableRows": [{"tableCells": [
                    {"content": [{"paragraph": {"elements": [run(30, "a\u{b}b\n")]}}]},
                    {"content": [{"paragraph": {"elements": [run(36, "x|y\n")]}}]}]}]}},
            ]},
        }}]})
    }

    #[test]
    fn a_doc_reads_as_markdown_with_its_suggestions_marked() {
        let (text, suggestions) = render(&sample());
        assert_eq!(
            text,
            "## Plan 😀\n1. by Friday[+ maybe+]\n| a<br>b | x\\|y |\n| --- | --- |"
        );
        assert_eq!(suggestions, 1);
    }

    #[test]
    fn a_quote_is_found_with_its_places_and_breaks() {
        let doc = sample();
        let texts = document_texts(&doc, true);
        // The paragraphs outside tables run on.
        let found = find_quote(&texts, "😀\nby");
        assert_eq!(found.len(), 1);
        let (index, start, end) = found[0];
        assert_eq!((texts[index].at[start], texts[index].at[end - 1]), (6, 10));
        assert_eq!(find_quote(&texts, "a<br>b").len(), 1);
        assert_eq!(find_quote(&texts, "nothing").len(), 0);
    }

    #[test]
    fn replacements_are_refused_unless_each_is_there_as_asked() {
        let texts = document_texts(&sample(), false);
        let pair = |old: &str, new: &str| Pair {
            old: old.to_owned(),
            new: new.to_owned(),
        };
        let check = |pairs: &[Pair], all| problems(&texts, pairs, false, all, false);
        assert_eq!(
            check(&[pair("friday", "Monday")], false),
            Vec::<String>::new()
        );
        assert!(check(&[pair("y", "z")], false)[0].contains("4 times"));
        assert_eq!(check(&[pair("y", "z")], true), Vec::<String>::new());
        assert!(check(&[pair("gone", "z")], false)[0].contains("isn't in the doc"));
        assert!(check(&[pair("a<br>b", "z")], false)[0].contains("spans a line break"));
        // The first leaves nothing for the second.
        let after = check(&[pair("Friday", "Monday"), pair("Friday", "x")], false);
        assert!(after[0].starts_with("Pair 2"), "{after:?}");
    }
}
