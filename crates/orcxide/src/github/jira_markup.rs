// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/jira/markdown-adf.ts
//   src/main/jira/adf-wiki-markup.ts (the direction from Markdown to wiki markup)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What is typed for Jira, which is Markdown: a document of Atlassian's format for Cloud, and wiki markup for Server
//! and Data Center.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::LazyLock;

use markdown::mdast::Node;
use regex::Regex;
use serde_json::{Value, json};

struct Context<'a> {
    source: &'a str,
    definitions: HashMap<String, String>,
    /// The definitions a link shows.
    linked: HashSet<String>,
    /// The definitions that text kept as typed names.
    retained: HashSet<String>,
}

fn collect_definitions(node: &Node, definitions: &mut HashMap<String, String>) {
    if let Node::Definition(definition) = node {
        definitions
            .entry(definition.identifier.clone())
            .or_insert_with(|| definition.url.clone());
    }
    for child in node.children().into_iter().flatten() {
        collect_definitions(child, definitions);
    }
}

/// What was typed for `node`, without the marks of the quote or the list it is in.
fn source_text(node: &Node, context: &mut Context) -> String {
    retain_definitions(node, context);
    let Some(position) = node.position() else {
        return node.to_string();
    };
    let indent = position.start.column.saturating_sub(1);
    let typed = context
        .source
        .get(position.start.offset..position.end.offset)
        .unwrap_or_default();
    let lines = typed.split('\n').enumerate().map(|(index, line)| {
        let before = line.get(..indent.min(line.len()));
        let marks = before.is_some_and(|b| b.chars().all(|c| c == ' ' || c == '>'));
        if index > 0 && marks {
            line.get(indent.min(line.len())..).unwrap_or_default()
        } else {
            line
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

fn retain_definitions(node: &Node, context: &mut Context) {
    match node {
        Node::LinkReference(reference) => {
            context.retained.insert(reference.identifier.clone());
        }
        Node::ImageReference(reference) => {
            context.retained.insert(reference.identifier.clone());
        }
        _ => {}
    }
    for child in node.children().into_iter().flatten() {
        retain_definitions(child, context);
    }
}

/// Destinations that can run a script, or are relative, keep their label as plain text.
fn safe(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
}

fn definition_url(identifier: &str, context: &mut Context) -> Option<String> {
    let url = context
        .definitions
        .get(identifier)
        .filter(|u| safe(u))?
        .clone();
    context.linked.insert(identifier.to_owned());
    Some(url)
}

fn kind_of(mark: &Value) -> &str {
    mark["type"].as_str().unwrap_or_default()
}

fn with_mark(marks: &[Value], mark: Value) -> Vec<Value> {
    let mut marks = marks.to_vec();
    if !marks.iter().any(|m| kind_of(m) == kind_of(&mark)) {
        marks.push(mark);
    }
    marks
}

fn link_marks(marks: &[Value], url: &str) -> Vec<Value> {
    if safe(url) {
        with_mark(marks, json!({"type": "link", "attrs": {"href": url}}))
    } else {
        marks.to_vec()
    }
}

/// A single newline is a line break in a body of Jira as it is shown, not the end of a paragraph.
fn text_nodes(text: &str, marks: &[Value]) -> Vec<Value> {
    let mut nodes = Vec::new();
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            nodes.push(json!({"type": "hardBreak"}));
        }
        if line.is_empty() {
            continue;
        }
        nodes.push(if marks.is_empty() {
            json!({"type": "text", "text": line})
        } else {
            json!({"type": "text", "text": line, "marks": marks})
        });
    }
    nodes
}

fn inline_nodes(nodes: &[Node], marks: &[Value], context: &mut Context) -> Vec<Value> {
    nodes
        .iter()
        .flat_map(|node| inline_node(node, marks, context))
        .collect()
}

fn link_nodes(children: &[Node], url: &str, marks: &[Value], context: &mut Context) -> Vec<Value> {
    let linked = link_marks(marks, url);
    let label = inline_nodes(children, &linked, context);
    // An empty label would otherwise drop the destination.
    if label.is_empty() {
        text_nodes(url, &linked)
    } else {
        label
    }
}

fn typed_nodes(node: &Node, marks: &[Value], context: &mut Context) -> Vec<Value> {
    text_nodes(&source_text(node, context), marks)
}

fn inline_node(node: &Node, marks: &[Value], context: &mut Context) -> Vec<Value> {
    static BREAK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^<br\s*/?>$").expect("a pattern"));
    match node {
        Node::Text(text) => text_nodes(&text.value, marks),
        Node::Html(html) if BREAK.is_match(&html.value) => vec![json!({"type": "hardBreak"})],
        Node::InlineCode(code) => {
            // The format lets `code` go with `link` only.
            let mut kept: Vec<Value> = marks.to_vec();
            kept.retain(|m| kind_of(m) == "link");
            kept.push(json!({"type": "code"}));
            text_nodes(&code.value.replace('\n', " "), &kept)
        }
        Node::Break(_) => vec![json!({"type": "hardBreak"})],
        Node::Emphasis(of) => inline_nodes(
            &of.children,
            &with_mark(marks, json!({"type": "em"})),
            context,
        ),
        Node::Strong(of) => inline_nodes(
            &of.children,
            &with_mark(marks, json!({"type": "strong"})),
            context,
        ),
        Node::Delete(of) => inline_nodes(
            &of.children,
            &with_mark(marks, json!({"type": "strike"})),
            context,
        ),
        Node::Link(link) if safe(&link.url) => {
            link_nodes(&link.children, &link.url, marks, context)
        }
        Node::LinkReference(reference) => match definition_url(&reference.identifier, context) {
            Some(url) => link_nodes(&reference.children, &url, marks, context),
            None => typed_nodes(node, marks, context),
        },
        Node::Image(image) if safe(&image.url) => {
            let said = if image.alt.is_empty() {
                &image.url
            } else {
                &image.alt
            };
            text_nodes(said, &link_marks(marks, &image.url))
        }
        Node::ImageReference(reference) => {
            let Some(url) = definition_url(&reference.identifier, context) else {
                return typed_nodes(node, marks, context);
            };
            let said = if reference.alt.is_empty() {
                &url
            } else {
                &reference.alt
            };
            text_nodes(said, &link_marks(marks, &url))
        }
        Node::Html(_) | Node::Link(_) | Node::Image(_) | Node::FootnoteReference(_) => {
            typed_nodes(node, marks, context)
        }
        _ => node.children().map_or_else(
            || text_nodes(&node.to_string(), marks),
            |children| inline_nodes(children, marks, context),
        ),
    }
}

fn paragraph(content: Vec<Value>) -> Value {
    let mut node = json!({"type": "paragraph"});
    node["content"] = Value::Array(content);
    node
}

/// The blocks of a list item or a quote, which the format lets be paragraphs, lists and code only.
fn container_blocks(nodes: &[Node], context: &mut Context) -> Vec<Value> {
    let mut blocks = Vec::new();
    for node in nodes {
        if matches!(node, Node::Paragraph(_) | Node::List(_) | Node::Code(_)) {
            blocks.extend(block_node(node, context));
        } else {
            blocks.push(paragraph(typed_nodes(node, &[], context)));
        }
    }
    if blocks.is_empty() {
        blocks.push(paragraph(Vec::new()));
    }
    blocks
}

fn list_item(node: &Node, context: &mut Context) -> Value {
    let (children, checked) = match node {
        Node::ListItem(item) => (item.children.as_slice(), item.checked),
        _ => (&[][..], None),
    };
    let mut blocks = container_blocks(children, context);
    if blocks[0]["type"] != "paragraph" {
        blocks.insert(0, paragraph(Vec::new()));
    }
    // The format has no box to tick in a list; it stays as text.
    if let Some(checked) = checked {
        let mark = if checked { "[x] " } else { "[ ] " };
        if let Some(inline) = blocks[0]["content"].as_array_mut() {
            inline.insert(0, json!({"type": "text", "text": mark}));
        }
    }
    json!({"type": "listItem", "content": blocks})
}

fn block_node(node: &Node, context: &mut Context) -> Vec<Value> {
    match node {
        Node::Paragraph(of) => vec![paragraph(inline_nodes(&of.children, &[], context))],
        Node::Heading(heading) => vec![json!({
            "type": "heading",
            "attrs": {"level": heading.depth.clamp(1, 6)},
            "content": inline_nodes(&heading.children, &[], context),
        })],
        Node::ThematicBreak(_) => vec![json!({"type": "rule"})],
        Node::Blockquote(quote) => vec![json!({
            "type": "blockquote",
            "content": container_blocks(&quote.children, context),
        })],
        Node::List(list) => {
            let items: Vec<Value> = list
                .children
                .iter()
                .map(|item| list_item(item, context))
                .collect();
            let start = list.start.unwrap_or(1);
            vec![if !list.ordered {
                json!({"type": "bulletList", "content": items})
            } else if start == 1 {
                json!({"type": "orderedList", "content": items})
            } else {
                json!({"type": "orderedList", "attrs": {"order": start}, "content": items})
            }]
        }
        Node::Code(code) => {
            let inside = if code.value.is_empty() {
                json!([])
            } else {
                json!([{"type": "text", "text": code.value}])
            };
            let language = code.lang.as_deref().filter(|l| !l.is_empty());
            let mut block = json!({"type": "codeBlock"});
            if let Some(language) = language {
                block["attrs"] = json!({"language": language});
            }
            block["content"] = inside;
            vec![block]
        }
        Node::Table(table) => {
            let rows: Vec<Value> = table
                .children
                .iter()
                .enumerate()
                .map(|(index, row)| {
                    let kind = if index == 0 {
                        "tableHeader"
                    } else {
                        "tableCell"
                    };
                    let cells: Vec<Value> = row
                        .children()
                        .into_iter()
                        .flatten()
                        .map(|cell| {
                            let inner = cell.children().map_or(&[][..], Vec::as_slice);
                            let said = paragraph(inline_nodes(inner, &[], context));
                            json!({"type": kind, "attrs": {}, "content": [said]})
                        })
                        .collect();
                    json!({"type": "tableRow", "content": cells})
                })
                .collect();
            vec![json!({"type": "table", "content": rows})]
        }
        Node::Definition(_) | Node::Html(_) | Node::FootnoteDefinition(_) => {
            vec![paragraph(typed_nodes(node, &[], context))]
        }
        _ => {
            if let Some(children) = node.children() {
                return children
                    .iter()
                    .flat_map(|child| block_node(child, context))
                    .collect();
            }
            let value = node.to_string();
            if value.is_empty() {
                Vec::new()
            } else {
                vec![paragraph(text_nodes(&value, &[]))]
            }
        }
    }
}

/// The document of Atlassian's format for the Markdown `input`, as Jira Cloud stores it.
#[must_use]
pub fn adf(input: &str) -> Value {
    let source = input.replace("\r\n", "\n").replace('\r', "\n");
    // Without constructs of MDX nothing fails to parse.
    let Ok(root) = markdown::to_mdast(&source, &markdown::ParseOptions::gfm()) else {
        return json!({"type": "doc", "version": 1, "content": [paragraph(text_nodes(&source, &[]))]});
    };
    let mut context = Context {
        source: &source,
        definitions: HashMap::new(),
        linked: HashSet::new(),
        retained: HashSet::new(),
    };
    collect_definitions(&root, &mut context.definitions);
    let blocks: Vec<(&Node, Vec<Value>)> = root
        .children()
        .into_iter()
        .flatten()
        .map(|node| (node, block_node(node, &mut context)))
        .collect();
    // A link can come before or after its definition, so only now is it known which are shown.
    let shown: Vec<Value> = blocks
        .into_iter()
        .filter(|(node, _)| {
            !matches!(node, Node::Definition(d)
                if context.linked.contains(&d.identifier) && !context.retained.contains(&d.identifier))
        })
        .flat_map(|(_, content)| content)
        .collect();
    json!({"type": "doc", "version": 1, "content": shown})
}

/// Private-use characters keep Markdown from reading a mention, such as one with an email address.
const MENTION_OFFSET: u32 = 0xfff00;
/// A backslash before a mention: code keeps it, prose drops it.
const HIDDEN_ESCAPE: char = '\u{fff01}';
/// Stands for a block of code; outside the range of hidden mentions.
const CODE_BLOCK: char = '\u{fff00}';

fn hide_mentions(text: &str) -> String {
    static MENTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(\\?)(\[~[^\s~\[\]|][^\[\]|\n]*\])").expect("a pattern"));
    let mut said = String::new();
    let mut from = 0;
    for found in MENTION.captures_iter(text) {
        let (whole, mention) = (&found[0], &found[2]);
        let range = found.get(0).map_or(0..0, |m| m.range());
        let after = &text[range.end..];
        // The label of a link.
        if ["(http:", "(https:", "(mailto:"]
            .iter()
            .any(|link| after.starts_with(link))
        {
            continue;
        }
        said.push_str(&text[from..range.start]);
        if whole.starts_with('\\') {
            said.push(HIDDEN_ESCAPE);
        }
        said.extend(mention.chars().map(|c| {
            let hidden = c
                .is_ascii_graphic()
                .then(|| char::from_u32(MENTION_OFFSET + u32::from(c)));
            hidden.flatten().unwrap_or(c)
        }));
        from = range.end;
    }
    said.push_str(&text[from..]);
    said
}

fn show_mentions(text: &str) -> String {
    text.chars()
        .filter(|&c| c != HIDDEN_ESCAPE)
        .map(|c| match u32::from(c) {
            code @ 0xfff21..=0xfff7e => char::from_u32(code - MENTION_OFFSET).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// Text as Jira shows it verbatim.
fn escape_text(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let at = |index: usize| chars.get(index).copied();
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    let mut said = String::new();
    for (index, &c) in chars.iter().enumerate() {
        let before = index.checked_sub(1).and_then(at);
        let next = at(index + 1);
        let listed = |c: char| matches!(c, '#' | '*' | '-');
        let special = match c {
            '{' | '[' | ']' | '|' => true,
            // The mark of a list.
            '#' | '*' | '-'
                if chars[..index].iter().all(|c| c.is_whitespace()) && {
                    let mut rest = chars[index + 1..].iter().skip_while(|&&c| listed(c));
                    rest.next().is_some_and(|c| c.is_whitespace())
                } =>
            {
                true
            }
            // Phrases and images.
            '*' | '_' | '+' | '^' | '~' | '!' | '-' | '?' => {
                !word(before)
                    && (c != '?' || next == Some('?'))
                    && next.is_some_and(|c| !c.is_whitespace())
            }
            // Icons.
            '(' => {
                let inner: String = chars[index + 1..].iter().take(4).collect();
                [
                    "-", "+", "/", "!", "?", "i", "x", "y", "n", "*", "*r", "*g", "*b", "*y", "on",
                    "off",
                ]
                .iter()
                .any(|icon| inner.starts_with(&format!("{icon})")))
            }
            ':' | ';' => {
                let face = index + 1 + usize::from(next == Some('-'));
                at(face).is_some_and(|c| "()DPp".contains(c)) && !word(at(face + 1))
            }
            // A heading or a quote of one line.
            '.' => {
                let start: String = chars[..index].iter().collect();
                let start = start.trim_start();
                matches!(start, "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "bq")
            }
            '&' => {
                let rest = &chars[index + 1..];
                let (digits, rest) = match rest.split_first() {
                    Some(('#', rest)) => (true, rest),
                    _ => (false, rest),
                };
                let fits = |c: &char| {
                    if digits {
                        c.is_ascii_digit()
                    } else {
                        c.is_ascii_alphabetic()
                    }
                };
                let length = rest.iter().take_while(|c| fits(c)).count();
                length > 0 && rest.get(length) == Some(&';')
            }
            '\\' => !next.is_some_and(|c| c.is_alphanumeric() || c.is_whitespace()),
            _ => false,
        };
        if !special {
            said.push(c);
        } else if "|&\\:;.".contains(c) {
            // Jira has no backslash escape for these, or ignores it, as for `|` in a link label.
            // Writing into a `String` cannot fail.
            let _ = write!(said, "&#{};", u32::from(c));
        } else {
            said.push('\\');
            said.push(c);
        }
    }
    said
}

fn text_of(node: &Value) -> &str {
    node["text"].as_str().unwrap_or_default()
}

fn children(node: &Value) -> &[Value] {
    node["content"].as_array().map_or(&[], Vec::as_slice)
}

/// Code as typed, where a mention is no mention.
fn code_text(node: &Value) -> String {
    show_mentions(&text_of(node).replace(HIDDEN_ESCAPE, "\\"))
}

fn marks_of(node: &Value) -> &[Value] {
    node["marks"].as_array().map_or(&[], Vec::as_slice)
}

fn href(node: Option<&Value>) -> &str {
    let link = node.and_then(|node| marks_of(node).iter().find(|m| kind_of(m) == "link"));
    link.and_then(|link| link["attrs"]["href"].as_str())
        .unwrap_or_default()
}

fn styled_text(node: &Value, before: &str, after: &str) -> String {
    let marks = marks_of(node);
    let code = marks.iter().any(|m| kind_of(m) == "code");
    let text = if code {
        code_text(node)
    } else {
        text_of(node).to_owned()
    };
    let words = text.trim();
    let styles: Vec<(&str, &str)> = if code {
        vec![("{{", "}}")]
    } else {
        let phrase = marks.iter().filter_map(|m| match kind_of(m) {
            "strong" => Some(("*", "*")),
            "em" => Some(("_", "_")),
            "strike" => Some(("-", "-")),
            _ => None,
        });
        phrase.collect()
    };
    if words.is_empty() || styles.is_empty() {
        return escape_text(&text);
    }
    let start = text.find(words).unwrap_or_default();
    let end = start + words.len();
    // Beside a letter Jira only reads the braced form, as in `{*}bold{*}face`.
    let stop = |c: char| c.is_whitespace() || ".,;:!?()\"'".contains(c);
    let left = format!("{before}{}", &text[..start]);
    let right = format!("{}{after}", &text[end..]);
    let isolated =
        left.chars().next_back().is_none_or(stop) && right.chars().next().is_none_or(stop);
    let mut body = escape_text(words);
    if code {
        // A closing brace would end `{{code}}` early.
        body = body.replace('}', "&#125;");
    }
    for (open, close) in styles {
        body = if isolated {
            format!("{open}{body}{close}")
        } else {
            format!("{{{open}}}{body}{{{close}}}")
        };
    }
    format!("{}{body}{}", &text[..start], &text[end..])
}

fn inline_markup(nodes: &[Value], line_break: &str) -> String {
    let mut markup = String::new();
    let mut link = String::new();
    for (index, node) in nodes.iter().enumerate() {
        if kind_of(node) == "hardBreak" {
            markup.push_str(line_break);
            continue;
        }
        let next = nodes.get(index + 1);
        let here = href(Some(node));
        let next_href = href(next);
        let url: String = show_mentions(here)
            .chars()
            .map(|c| {
                if c.is_whitespace() || "[]{}|\\^".contains(c) {
                    let mut bytes = [0; 4];
                    let mut escaped = String::new();
                    for byte in c.encode_utf8(&mut bytes).bytes() {
                        // Writing into a `String` cannot fail.
                        let _ = write!(escaped, "%{byte:02X}");
                    }
                    escaped
                } else {
                    c.to_string()
                }
            })
            .collect();
        if !here.is_empty() && text_of(node) == here && here != link && here != next_href {
            let _ = write!(markup, "[{url}]");
            continue;
        }
        if !here.is_empty() && here != link {
            markup.push('[');
        }
        let before = if here == link {
            markup.chars().next_back().map_or_default(String::from)
        } else {
            String::new()
        };
        let after: String = if here == next_href {
            let next = next.map_or_default(text_of);
            next.chars().take(1).collect()
        } else {
            String::new()
        };
        markup.push_str(&styled_text(node, &before, &after));
        here.clone_into(&mut link);
        if !here.is_empty() && here != next_href {
            let _ = write!(markup, "|{url}]");
            link.clear();
        }
    }
    markup
}

fn code_markup(node: &Value) -> String {
    /// Jira prints an error above a block of code in any other language.
    const LANGUAGES: &str = "actionscript ada applescript sh bash c cpp c++ c# css erlang go groovy haskell java \
        javascript js json lua objc perl php python r ruby scala sql swift visualbasic xml html yaml";
    let text: String = children(node).iter().map(code_text).collect();
    let language = node["attrs"]["language"].as_str().unwrap_or_default();
    let language = language.to_lowercase();
    let highlighted =
        LANGUAGES.split_whitespace().any(|l| l == language) && !text.contains("{code}");
    let plain = if text.contains("{noformat}") {
        "code"
    } else {
        "noformat"
    };
    if highlighted {
        format!("{{code:{language}}}\n{text}\n{{code}}")
    } else {
        format!("{{{plain}}}\n{text}\n{{{plain}}}")
    }
}

fn list_markup(node: &Value, parent: &str) -> String {
    let ordered = kind_of(node) == "orderedList";
    // Lists of wiki markup always start at 1, so other numbers become text.
    let start = node["attrs"]["order"]
        .as_u64()
        .filter(|_| parent.is_empty());
    let marker = match start {
        None => format!("{parent}{}", if ordered { '#' } else { '*' }),
        Some(_) => parent.to_owned(),
    };
    let items = children(node).iter().zip(0_u64..).map(|(item, index)| {
        let blocks = children(item).iter().map(|b| block_markup(b, &marker));
        let body = blocks.collect::<Vec<_>>().join("\n");
        start.map_or_else(
            || format!("{marker} {body}"),
            |start| format!("{}. {body}", start + index),
        )
    });
    let between = if start.is_none() { "\n" } else { "\n\n" };
    items.collect::<Vec<_>>().join(between)
}

fn table_markup(node: &Value) -> String {
    let rows = children(node).iter().map(|row| {
        let cells = children(row);
        let header = cells.first().is_some_and(|c| kind_of(c) == "tableHeader");
        let border = if header { "||" } else { "|" };
        let mut said = border.to_owned();
        for cell in cells {
            let text: String = children(cell)
                .iter()
                .map(|block| inline_markup(children(block), "\\\\ "))
                .collect();
            said.push_str(if text.is_empty() { " " } else { &text });
            said.push_str(border);
        }
        said
    });
    rows.collect::<Vec<_>>().join("\n")
}

fn block_markup(node: &Value, marker: &str) -> String {
    match kind_of(node) {
        "heading" => format!(
            "h{}. {}",
            node["attrs"]["level"],
            inline_markup(children(node), " ")
        ),
        "rule" => "----".to_owned(),
        "codeBlock" => code_markup(node),
        "bulletList" | "orderedList" => list_markup(node, marker),
        "table" => table_markup(node),
        "blockquote" => format!("{{quote}}\n{}\n{{quote}}", document_markup(node)),
        _ => inline_markup(children(node), "\n"),
    }
}

fn document_markup(node: &Value) -> String {
    let blocks = children(node).iter().map(|b| block_markup(b, ""));
    blocks.collect::<Vec<_>>().join("\n\n")
}

/// `text` without its code spans.
fn without_spans(text: &str) -> String {
    let bytes = text.as_bytes();
    let run = |at: usize| bytes[at..].iter().take_while(|&&b| b == b'`').count();
    let mut said = String::new();
    let (mut kept, mut at) = (0, 0);
    while at < bytes.len() {
        if bytes[at] != b'`' {
            at += 1;
            continue;
        }
        let length = run(at);
        let inside = at + length;
        let end = if length >= 3 {
            let fence = &text[at..inside];
            text[inside..]
                .find(fence)
                .map(|found| inside + found + length)
        } else {
            // A span of one or two does not go over an empty line.
            let mut look = inside;
            loop {
                match bytes.get(look) {
                    None => break None,
                    Some(b'`') if run(look) == length => break Some(look + length),
                    Some(b'`') => look += run(look),
                    Some(b'\n')
                        if text[look + 1..]
                            .trim_start_matches([' ', '\t'])
                            .starts_with('\n') =>
                    {
                        break None;
                    }
                    Some(_) => look += 1,
                }
            }
        };
        match end {
            Some(end) => {
                said.push_str(&text[kept..at]);
                kept = end;
                at = end;
            }
            None => at = inside,
        }
    }
    said.push_str(&text[kept..]);
    said
}

/// Each paired `{code}` or `{noformat}` block becomes one mark; a macro that is not closed is prose.
fn collapse_code_blocks(text: &str) -> String {
    static MACRO: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\{(?:code|noformat)(?::[^{}\n]*)?\}").expect("a pattern"));
    let mut said = String::new();
    let (mut kept, mut from) = (0, 0);
    while let Some(found) = MACRO.find_at(text, from) {
        let closer = if found.as_str().starts_with("{code") {
            "{code}"
        } else {
            "{noformat}"
        };
        from = found.end();
        if let Some(closed) = text[from..].find(closer) {
            said.push_str(&text[kept..found.start()]);
            said.push(CODE_BLOCK);
            kept = from + closed + closer.len();
            from = kept;
        }
    }
    said.push_str(&text[kept..]);
    said
}

fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a pattern")
}

fn markdown_source(text: &str) -> bool {
    static SOURCE: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r"(?m)^ {0,3}(?:```|~~~)|\[[^\[\]\\\n]+\]\((?:https?|mailto):|(?:^|[^\p{L}\p{N}*])\*\*[^\s*](?:[^*\n]*[^\s*])?\*\*(?:[^\p{L}\p{N}*]|$)",
        )
    });
    SOURCE.is_match(text)
}

fn wiki_source(prose: &str) -> bool {
    static SOURCE: LazyLock<Regex> = LazyLock::new(|| {
        pattern(&format!(
            "(?m){}",
            [
                "\u{fff00}",
                r"^[ \t]*\{(?:code|noformat|quote|panel|info|tip|note|warning|expand)[:}]",
                r"\{color:",
                r"\{\{[^{}\n]+\}\}",
                r"^(?:h[1-6]|bq)\. ",
                r"^\*{2,} +\S",
                r"^(?:#+[*-]|[*-]+#)[#*-]* +\S",
                // Not a `-- Bob` signature.
                r"^- [^\n]*\n-{2,} +\S",
                r"^# [^\n]*\n# +\S",
                r"^\|\|",
                r"\[[^\[\]|\n]+\|(?:[a-z][a-z\d+.-]*://|mailto:|[#^])",
                // Attachments, not footnotes.
                r"\[\^[^\[\]\n]+\.\d*[a-zA-Z]\w*\]",
                r"(?:^|[^\p{L}\p{N}!])![^\s\[!|][^!|\n]*\.[a-zA-Z]\w{1,4}(?:\|[^!\n]*)?!(?:[^\p{L}\p{N}]|$)",
            ]
            .join("|")
        ))
    });
    static ROW: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?m)^\|[^|\n]+\|[^\n]*\|[ \t]*$"));
    static DELIMITER: LazyLock<Regex> = LazyLock::new(|| {
        pattern(r"(?m)^ {0,3}\|?(?:[ \t]*:?-+:?[ \t]*\|)+(?:[ \t]*:?-+:?)?[ \t]*$")
    });
    SOURCE.is_match(prose) || (ROW.is_match(prose) && !DELIMITER.is_match(prose))
}

/// The wiki markup that Server and Data Center store for the Markdown `text`; typed wiki markup is kept.
#[must_use]
pub fn wiki(text: &str) -> String {
    static BLOCK_LINE: LazyLock<Regex> =
        LazyLock::new(|| pattern("(?m)^(?:[ \t]*\u{fff00}|h[1-6]\\. )"));
    let prose = collapse_code_blocks(&without_spans(text));
    if BLOCK_LINE.is_match(&prose)
        || (wiki_source(&prose) && !markdown_source(&collapse_code_blocks(text)))
    {
        return text.to_owned();
    }
    show_mentions(&document_markup(&adf(&hide_mentions(text))))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{adf, wiki};

    #[test]
    fn markdown_becomes_a_document_of_atlassian() {
        assert_eq!(
            adf("**a** [b](https://e.example)\nc\n\n- [x] d"),
            json!({"type": "doc", "version": 1, "content": [
                {"type": "paragraph", "content": [
                    {"type": "text", "text": "a", "marks": [{"type": "strong"}]},
                    {"type": "text", "text": " "},
                    {"type": "text", "text": "b",
                     "marks": [{"type": "link", "attrs": {"href": "https://e.example"}}]},
                    {"type": "hardBreak"},
                    {"type": "text", "text": "c"},
                ]},
                {"type": "bulletList", "content": [{"type": "listItem", "content": [
                    {"type": "paragraph", "content": [
                        {"type": "text", "text": "[x] "},
                        {"type": "text", "text": "d"},
                    ]},
                ]}]},
            ]})
        );
        // A definition that a link shows is not typed out again.
        let said = adf("[a][r]\n\n[r]: https://e.example").to_string();
        assert!(!said.contains("[r]"), "{said}");
    }

    #[test]
    fn markdown_becomes_wiki_markup() {
        for (typed, said) in [
            (
                "# Title\n\n**bold** and _it_",
                "h1. Title\n\n*bold* and _it_",
            ),
            ("**bold**face", "{*}bold{*}face"),
            ("- a\n  - b\n- c", "* a\n** b\n* c"),
            ("3. a\n4. b", "3. a\n\n4. b"),
            ("```rust\nx\n```", "{noformat}\nx\n{noformat}"),
            ("```js\nx\n```", "{code:js}\nx\n{code}"),
            ("`a}b`", "{{a&#125;b}}"),
            (
                "[b](<https://e.example/a b>)",
                "[b|https://e.example/a%20b]",
            ),
            ("> q", "{quote}\nq\n{quote}"),
            ("|h|\n|-|\n|c|", "||h||\n|c|"),
            ("a {b} [~bob] :) (y)", "a \\{b} [~bob] &#58;) \\(y)"),
        ] {
            assert_eq!(wiki(typed), said, "{typed}");
        }
        // Wiki markup that was typed stays as it is.
        for typed in ["h2. Title\n**x**", "{code}\n**x**\n{code}", "a {{b}} c"] {
            assert_eq!(wiki(typed), typed);
        }
    }
}
