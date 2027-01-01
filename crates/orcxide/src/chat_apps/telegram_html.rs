// The Markdown of a reply as Telegram draws it follows Orca (https://github.com/stablyai/orca), commit b776a4d281:
//   src/main/telegram/telegram-format.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Telegram draws no Markdown, and of HTML only a few tags: a reply is rewritten into those. Tables become cards,
//! which a phone can show.

use markdown::mdast::Node;

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn attribute(text: &str) -> String {
    escape(text).replace('"', "&quot;")
}

/// The links that Telegram opens.
fn safe(url: &str) -> bool {
    let url = url.to_ascii_lowercase();
    ["http:", "https:", "mailto:", "tg:"]
        .iter()
        .any(|scheme| url.starts_with(scheme))
}

/// `markdown` as Telegram HTML.
pub fn html(markdown: &str) -> String {
    let Ok(tree) = markdown::to_mdast(markdown, &markdown::ParseOptions::gfm()) else {
        return escape(markdown);
    };
    blocks(children(&tree), markdown, false).trim().to_owned()
}

fn children(node: &Node) -> &[Node] {
    node.children().map_or(&[], Vec::as_slice)
}

/// Blocks one under another, with an empty line between them where the text had one.
fn blocks(nodes: &[Node], source: &str, quoted: bool) -> String {
    let mut out = String::new();
    let mut ended = None;
    for node in nodes {
        let text = block(node, source, quoted, 0);
        if text.is_empty() {
            continue;
        }
        let position = node.position();
        if let Some(ended) = ended {
            let apart = position.is_none_or(|p| p.start.line > ended + 1);
            out.push_str(if apart { "\n\n" } else { "\n" });
        }
        out.push_str(&text);
        ended = Some(position.map_or(0, |p| p.end.line));
    }
    out
}

fn block(node: &Node, source: &str, quoted: bool, depth: usize) -> String {
    match node {
        Node::Heading(_) => format!("<b>{}</b>", inline(children(node))),
        Node::Paragraph(_) => inline(children(node)),
        Node::Code(code) => {
            let body = escape(&code.value);
            let class = code.lang.as_ref().map_or_else(String::new, |lang| {
                format!(" class=\"language-{}\"", attribute(lang))
            });
            format!("<pre><code{class}>{body}</code></pre>")
        }
        // Telegram has no quote inside a quote; a deeper one keeps its `>`.
        Node::Blockquote(_) if quoted => blocks(children(node), source, true)
            .lines()
            .map(|line| format!("&gt; {line}"))
            .collect::<Vec<_>>()
            .join("\n"),
        Node::Blockquote(quote) => {
            // Two spaces after `>`: other readers draw an ordinary quote, so only Telegram knows this mark.
            let folded = quote
                .position
                .as_ref()
                .and_then(|p| source.get(p.start.offset..))
                .is_some_and(|rest| rest.starts_with(">  "));
            quote_of(&blocks(children(node), source, true), folded)
        }
        Node::List(list) => {
            let mut lines = Vec::new();
            let mut number = list.start.unwrap_or(1);
            for item in children(node) {
                let checked = match item {
                    Node::ListItem(item) => item.checked,
                    _ => None,
                };
                let check = match checked {
                    Some(true) => "[x] ",
                    Some(false) => "[ ] ",
                    None => "",
                };
                let mark = if list.ordered {
                    number += 1;
                    format!("{}. ", number - 1)
                } else {
                    "\u{2022} ".to_owned()
                };
                let indent = " ".repeat((depth * 2).min(4));
                let mut parts = children(item)
                    .iter()
                    .map(|part| block(part, source, quoted, depth + 1));
                let first = parts.next().unwrap_or_default();
                lines.push(format!("{indent}{mark}{check}{first}"));
                lines.extend(parts);
            }
            lines.join("\n")
        }
        Node::Table(_) => table(children(node)),
        Node::ThematicBreak(_) => "\u{2014}\u{2014}\u{2014}".to_owned(),
        _ => inline(std::slice::from_ref(node)),
    }
}

/// A quote's inside. Telegram allows no code block in a quote, so the quote closes around it.
fn quote_of(inside: &str, folded: bool) -> String {
    let open = if folded {
        "<blockquote expandable>"
    } else {
        "<blockquote>"
    };
    let mut parts = Vec::new();
    let mut rest = inside;
    loop {
        let (before, code) = rest
            .find("<pre>")
            .map_or((rest, ""), |at| rest.split_at(at));
        if !before.trim().is_empty() {
            parts.push(format!("{open}{}</blockquote>", before.trim()));
        }
        if code.is_empty() {
            break;
        }
        let end = code.find("</pre>").map_or(code.len(), |at| at + 6);
        parts.push(code[..end].to_owned());
        rest = &code[end..];
    }
    parts.join("\n")
}

/// A table as a card for each row.
fn table(rows: &[Node]) -> String {
    let cells = |row: &Node| -> Vec<String> {
        children(row)
            .iter()
            .map(|cell| inline(children(cell)))
            .collect()
    };
    let Some((head, body)) = rows.split_first() else {
        return String::new();
    };
    let head = cells(head);
    let mut cards = Vec::new();
    for row in body {
        let mut lines = Vec::new();
        for (i, value) in cells(row).iter().enumerate().take(head.len()) {
            if value.is_empty() {
                continue;
            }
            // Bold sets the first cell apart; the others need their heading.
            if i == 0 {
                lines.push(format!("\u{2022} <b>{value}</b>"));
            } else if head[i].is_empty() {
                lines.push(format!("  {value}"));
            } else {
                lines.push(format!("  {}: {value}", head[i]));
            }
        }
        if !lines.is_empty() {
            cards.push(lines.join("\n"));
        }
    }
    if cards.is_empty() {
        head.join(" | ")
    } else {
        cards.join("\n\n")
    }
}

fn inline(nodes: &[Node]) -> String {
    nodes
        .iter()
        .map(|node| {
            let inside = || inline(children(node));
            match node {
                Node::Text(text) => escape(&text.value),
                Node::Strong(_) => format!("<b>{}</b>", inside()),
                Node::Emphasis(_) => format!("<i>{}</i>", inside()),
                Node::Delete(_) => format!("<s>{}</s>", inside()),
                Node::InlineCode(code) => format!("<code>{}</code>", escape(&code.value)),
                Node::Break(_) => "\n".to_owned(),
                Node::Link(link) => linked(&link.url, &inside()),
                Node::Image(image) => linked(&image.url, &escape(&image.alt)),
                Node::Html(html) if html.value.to_ascii_lowercase().starts_with("<br") => {
                    "\n".to_owned()
                }
                Node::Html(html) => escape(&html.value),
                _ if node.children().is_some() => inside(),
                _ => escape(&node.to_string()),
            }
        })
        .collect()
}

fn linked(url: &str, label: &str) -> String {
    // An address that is its own words is linked by the app.
    if !safe(url) || label == escape(url) || label.is_empty() {
        return if label.is_empty() {
            escape(url)
        } else {
            label.to_owned()
        };
    }
    // Telegram takes only one of code and a link on the same text, and drops the link.
    let label = label.replace("<code>", "").replace("</code>", "");
    format!("<a href=\"{}\">{label}</a>", attribute(url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_becomes_the_tags_that_telegram_draws() {
        assert_eq!(
            html(
                "# Done\n\nIt is **ready**: `a < b`, [here](https://e.example/?a=1&b=2).\n- one\n- *two*"
            ),
            "<b>Done</b>\n\nIt is <b>ready</b>: <code>a &lt; b</code>, \
             <a href=\"https://e.example/?a=1&amp;b=2\">here</a>.\n\u{2022} one\n\u{2022} <i>two</i>"
        );
        assert_eq!(html("2 * 3 * 4 and [x](javascript:1)"), "2 * 3 * 4 and x");
        assert_eq!(
            html("```rs\nlet a = 1 > 0;\n```"),
            "<pre><code class=\"language-rs\">let a = 1 &gt; 0;</code></pre>"
        );
        assert_eq!(
            html("| Name | State |\n|---|---|\n| a | ok |\n| b | |"),
            "\u{2022} <b>a</b>\n  State: ok\n\n\u{2022} <b>b</b>"
        );
        assert_eq!(
            html(">  long\n> quote"),
            "<blockquote expandable>long\nquote</blockquote>"
        );
    }
}
