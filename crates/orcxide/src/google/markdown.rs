// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/google/google-docs-markdown.ts
//   src/main/google/google-docs-markdown-scan.ts
//   src/main/google/google-docs-hard-breaks.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Markdown as edits of a Doc, whose API takes no Markdown: headings, bulleted and numbered lists, bold, italic, code
//! and links. Tables and quotes go in as plain lines. Places are counted in UTF-16 units, as Google counts.

use markdown::mdast::Node;
use markdown::{Constructs, ParseOptions};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Style {
    Bold,
    Italic,
    Code,
    Link(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub style: Style,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Heading(u8),
    Bullet,
    Numbered,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paragraph {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Document {
    pub text: String,
    length: usize,
    pub paragraphs: Vec<Paragraph>,
    pub spans: Vec<Span>,
}

impl Document {
    /// Add to the last paragraph.
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.length += text.encode_utf16().count();
    }

    fn begin(&mut self) -> usize {
        if !self.paragraphs.is_empty() {
            self.push("\n");
        }
        self.length
    }

    fn end(&mut self, start: usize, kind: Kind) {
        self.paragraphs.push(Paragraph {
            start,
            end: self.length,
            kind,
        });
    }

    fn inline(&mut self, nodes: &[Node]) {
        for node in nodes {
            let start = self.length;
            match node {
                // A wrap is a space; only a hard break breaks the line, inside the same paragraph.
                Node::Text(text) => self.push(&text.value.replace('\n', " ")),
                Node::Break(_) => self.push("\u{b}"),
                Node::InlineCode(code) => {
                    self.push(&code.value.replace('\n', " "));
                    self.span(start, Style::Code);
                }
                Node::Strong(strong) => {
                    self.inline(&strong.children);
                    self.span(start, Style::Bold);
                }
                Node::Emphasis(emphasis) => {
                    self.inline(&emphasis.children);
                    self.span(start, Style::Italic);
                }
                // Only an address of the web is linked; anything else keeps its words.
                Node::Link(link) => {
                    self.inline(&link.children);
                    self.link(start, &link.url);
                }
                // A picture goes in as a link on its words; a linked one keeps only the outer link.
                Node::Image(image) => {
                    self.push(&image.alt);
                    self.link(start, &image.url);
                }
                other => {
                    if let Some(children) = other.children() {
                        self.inline(children);
                    }
                }
            }
        }
    }

    fn span(&mut self, start: usize, style: Style) {
        self.spans.push(Span {
            start,
            end: self.length,
            style,
        });
    }

    fn link(&mut self, start: usize, url: &str) {
        let lower = url.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            self.spans
                .retain(|span| span.start < start || !matches!(span.style, Style::Link(_)));
            self.span(start, Style::Link(url.to_owned()));
        }
    }

    fn paragraph(&mut self, nodes: &[Node], kind: Kind, indent: usize) {
        let start = self.begin();
        // Nesting goes in as leading tabs, which Docs turns into levels of a list.
        self.push(&"\t".repeat(indent));
        self.inline(nodes);
        self.end(start, kind);
    }

    fn blocks(&mut self, nodes: &[Node], list: usize) {
        for node in nodes {
            match node {
                Node::Paragraph(paragraph) => {
                    self.paragraph(&paragraph.children, Kind::Plain, 0);
                }
                Node::Heading(heading) => {
                    self.paragraph(&heading.children, Kind::Heading(heading.depth), 0);
                }
                Node::List(found) => {
                    let kind = if found.ordered {
                        Kind::Numbered
                    } else {
                        Kind::Bullet
                    };
                    for item in &found.children {
                        let Some(children) = item.children() else {
                            continue;
                        };
                        let rest = if let Some(Node::Paragraph(first)) = children.first() {
                            self.paragraph(&first.children, kind, list);
                            &children[1..]
                        } else {
                            self.paragraph(&[], kind, list);
                            &children[..]
                        };
                        self.blocks(rest, list + 1);
                    }
                }
                Node::Code(code) => {
                    for line in code.value.split('\n') {
                        let start = self.begin();
                        self.push(line);
                        self.end(start, Kind::Plain);
                        self.span(start, Style::Code);
                    }
                }
                Node::Table(table) => {
                    for row in &table.children {
                        let start = self.begin();
                        self.push("|");
                        for cell in row.children().map_or(&[][..], Vec::as_slice) {
                            self.push(" ");
                            self.inline(cell.children().map_or(&[][..], Vec::as_slice));
                            self.push(" |");
                        }
                        self.end(start, Kind::Plain);
                    }
                }
                other => {
                    if let Some(children) = other.children() {
                        self.blocks(children, list);
                    }
                }
            }
        }
    }
}

/// The text and the styles of a piece of Markdown.
pub fn document(source: &str) -> Result<Document, String> {
    let options = ParseOptions {
        constructs: Constructs {
            // Text is taken as written: no HTML, no entities, no links by reference, and no code by indentation.
            autolink: false,
            character_reference: false,
            code_indented: false,
            definition: false,
            html_flow: false,
            html_text: false,
            gfm_table: true,
            ..Constructs::default()
        },
        ..ParseOptions::default()
    };
    let source = source.replace("\r\n", "\n").replace('\r', "\n");
    let tree = markdown::to_mdast(&source, &options).map_err(|error| error.to_string())?;
    let mut document = Document::default();
    if let Some(children) = tree.children() {
        document.blocks(children, 0);
    }
    Ok(document)
}

/// The requests that insert `source` at `index`, styled, after a new line when `new_paragraph` is asked. Empty when
/// there is no text to add.
pub fn requests(source: &str, index: usize, new_paragraph: bool) -> Result<Vec<Value>, String> {
    let converted = document(source)?;
    if converted.text.is_empty() {
        return Ok(Vec::new());
    }
    let base = index + usize::from(new_paragraph);
    let all = json!({"startIndex": base, "endIndex": base + converted.length});
    let range = |start: usize, end: usize| json!({"startIndex": base + start, "endIndex": base + end.max(start + 1)});
    let lead = if new_paragraph { "\n" } else { "" };
    // Inserted text takes the style around it: that is cleared first, then the Markdown's own applied.
    let mut requests = vec![
        json!({"insertText": {"location": {"index": index}, "text": format!("{lead}{}", converted.text)}}),
        json!({"updateParagraphStyle": {"range": all, "paragraphStyle": {"namedStyleType": "NORMAL_TEXT"}, "fields": "namedStyleType"}}),
        json!({"deleteParagraphBullets": {"range": all}}),
        json!({"updateTextStyle": {"range": all, "textStyle": {}, "fields": "bold,italic,link,weightedFontFamily"}}),
    ];
    for paragraph in &converted.paragraphs {
        if let Kind::Heading(depth) = paragraph.kind {
            requests.push(json!({"updateParagraphStyle": {
                "range": range(paragraph.start, paragraph.end),
                "paragraphStyle": {"namedStyleType": format!("HEADING_{depth}")},
                "fields": "namedStyleType",
            }}));
        }
    }
    for span in converted.spans.iter().filter(|span| span.end > span.start) {
        let (style, fields) = match &span.style {
            Style::Bold => (json!({"bold": true}), "bold"),
            Style::Italic => (json!({"italic": true}), "italic"),
            Style::Link(url) => (json!({"link": {"url": url}}), "link"),
            Style::Code => (
                json!({"weightedFontFamily": {"fontFamily": "Roboto Mono"}}),
                "weightedFontFamily",
            ),
        };
        requests.push(json!({"updateTextStyle": {
            "range": range(span.start, span.end), "textStyle": style, "fields": fields,
        }}));
    }
    // Runs of items become one list each; the last first, since each takes its leading tabs away.
    let mut lists: Vec<Paragraph> = Vec::new();
    for paragraph in &converted.paragraphs {
        if !matches!(paragraph.kind, Kind::Bullet | Kind::Numbered) {
            continue;
        }
        match lists.last_mut() {
            Some(last) if last.kind == paragraph.kind && last.end + 1 == paragraph.start => {
                last.end = paragraph.end;
            }
            _ => lists.push(paragraph.clone()),
        }
    }
    for list in lists.iter().rev() {
        let preset = if list.kind == Kind::Numbered {
            "NUMBERED_DECIMAL_ALPHA_ROMAN"
        } else {
            "BULLET_DISC_CIRCLE_SQUARE"
        };
        requests.push(json!({"createParagraphBullets": {
            "range": range(list.start, list.end), "bulletPreset": preset,
        }}));
    }
    Ok(requests)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_becomes_text_with_the_places_of_its_styles() {
        let source = "# Title 😀\n\nSome **bold** and *it*\nwrapped `a_b` [x](https://x.test) [y](notes.md) &amp; <b>.\n\n- one\n  - two\n1. three\n\n> quoted\n\n```\ncode\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |";
        let found = document(source).expect("markdown");
        assert_eq!(
            found.text,
            "Title 😀\nSome bold and it wrapped a_b x y &amp; <b>.\none\n\ttwo\nthree\nquoted\ncode\n| a | b |\n| 1 | 2 |"
        );
        // The face is two units.
        assert_eq!(
            found.paragraphs[0],
            Paragraph {
                start: 0,
                end: 8,
                kind: Kind::Heading(1)
            }
        );
        let styles: Vec<&Style> = found.spans.iter().map(|span| &span.style).collect();
        assert_eq!(
            styles,
            [
                &Style::Bold,
                &Style::Italic,
                &Style::Code,
                &Style::Link("https://x.test".to_owned()),
                &Style::Code
            ]
        );
        let kinds: Vec<Kind> = found.paragraphs[2..5].iter().map(|p| p.kind).collect();
        assert_eq!(kinds, [Kind::Bullet, Kind::Bullet, Kind::Numbered]);
    }

    #[test]
    fn requests_clear_the_style_around_and_make_lists_last_first() {
        let requests = requests("- a\n\n1. b", 5, true).expect("markdown");
        assert_eq!(requests[0]["insertText"]["text"], "\na\nb");
        assert_eq!(
            requests[1]["updateParagraphStyle"]["range"]["startIndex"],
            6
        );
        let lists: Vec<&Value> = requests
            .iter()
            .filter_map(|r| r.get("createParagraphBullets"))
            .collect();
        assert_eq!(lists[0]["bulletPreset"], "NUMBERED_DECIMAL_ALPHA_ROMAN");
        assert_eq!(lists[1]["range"]["startIndex"], 6);
        assert_eq!(super::requests("  \n", 1, false), Ok(Vec::new()));
    }
}
