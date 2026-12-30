// The `★ Insight` blocks of Claude Code follow Orca (https://github.com/stablyai/orca), commit 4215ecffe:
//   src/shared/markdown/claude-insight-quotes.ts
//   src/renderer/src/components/native-chat/markdown/native-chat-insight-callout.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Claude Code's output styles frame an insight between rules of inline code, drawn for a terminal. The lines between
//! them are quoted under a heading, and the chat draws that quote as a callout.

use std::borrow::Cow;

use gpui_kit::assets::IconName;
use gpui_kit::component::text::{MarkdownNode, MarkdownParseContext, MarkdownPlugin, TextView};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;
use markdown::mdast::Node;

const HEADING: &str = "★ Insight";
const TITLE: &str = "Insight";
const NAME: &str = "claude-insight";

/// A rule of box lines in backticks, after `opens` words in the opening one.
fn is_rule(line: &str, after: &str) -> bool {
    let line = line.trim_end();
    line.strip_prefix('`')
        .and_then(|line| line.strip_prefix(after))
        .and_then(|line| line.strip_suffix('`'))
        .is_some_and(|line| {
            let dashes = line.trim_start_matches(' ');
            dashes.chars().count() >= 3 && dashes.chars().all(|c| c == '─')
        })
}

/// `markdown` with each insight quoted under its heading, one line for one line.
pub(super) fn quoted(markdown: &str) -> Cow<'_, str> {
    if !markdown.contains(HEADING) {
        return Cow::Borrowed(markdown);
    }
    let mut lines: Vec<String> = markdown.lines().map(str::to_owned).collect();
    let (mut start, mut fence, mut changed) = (None, None::<(char, usize)>, false);
    for at in 0..lines.len() {
        let line = lines[at].trim_start();
        let mark = line.chars().next().filter(|c| matches!(c, '`' | '~'));
        let run = mark.map_or(0, |mark| line.chars().take_while(|c| *c == mark).count());
        if let Some((open, length)) = fence {
            if mark == Some(open) && run >= length && line[run..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if run >= 3 && !(mark == Some('`') && line[run..].contains('`')) {
            fence = mark.map(|mark| (mark, run));
            continue;
        }
        let line = lines[at].as_str();
        if is_rule(line, HEADING) {
            start = Some(at);
        } else if let Some(from) = start.filter(|_| is_rule(line, "")) {
            lines[from] = format!("> ###### {HEADING}");
            for line in &mut lines[from + 1..at] {
                line.insert_str(0, "> ");
            }
            lines[at].clear();
            (start, changed) = (None, true);
        } else if is_top_level_only(line) {
            start = None;
        }
    }
    if changed {
        Cow::Owned(lines.join("\n"))
    } else {
        Cow::Borrowed(markdown)
    }
}

/// Visuals and alerts only draw at the top level, so an insight holding one stays unquoted.
fn is_top_level_only(line: &str) -> bool {
    let line = line.trim_start();
    let alert = line
        .strip_prefix('>')
        .is_some_and(|rest| rest.trim_start().starts_with("[!"));
    alert || line.starts_with("::orca-")
}

/// Draws the quote that [`quoted`] wrote as a callout.
pub(super) struct Callouts;

struct Block {
    inside: SharedString,
    start: usize,
}

impl MarkdownPlugin for Callouts {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        NAME
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Blockquote(quote) = node else {
            return None;
        };
        let Some(Node::Heading(heading)) = quote.children.first() else {
            return None;
        };
        if !matches!(heading.children.as_slice(), [Node::Text(text)] if text.value == HEADING) {
            return None;
        }
        let written = cx.node_source(node)?.to_owned();
        let inside: Vec<&str> = written
            .lines()
            .skip(1)
            .map(|line| {
                let line = line.trim_start();
                let line = line.strip_prefix('>').unwrap_or(line);
                line.strip_prefix(' ').unwrap_or(line)
            })
            .collect();
        let block = Block {
            inside: inside.join("\n").into(),
            start: quote.position.as_ref()?.start.offset,
        };
        let text = block.inside.to_string();
        Some(MarkdownNode::new(NAME, block).text(text).markdown(written))
    }

    fn render(&self, node: &MarkdownNode, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(block) = node.data::<Block>() else {
            return div();
        };
        let color = cx.theme().success;
        div()
            .debug_selector(|| "chat-insight".to_owned())
            .w_full()
            .my_2()
            .pl_3()
            .border_l_2()
            .border_color(color)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_color(color)
                    .font_weight(FontWeight::MEDIUM)
                    .child(Icon::new(IconName::Lightbulb).small())
                    .child(TITLE),
            )
            .child(TextView::markdown(
                ("insight", block.start),
                block.inside.clone(),
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::quoted;

    #[test]
    fn an_insight_between_its_rules_is_quoted_line_for_line() {
        let said = "Done.\n`★ Insight ─────`\n- one\n\ntwo\n`─────────`\nAfter";
        assert_eq!(
            quoted(said),
            "Done.\n> ###### ★ Insight\n> - one\n> \n> two\n\nAfter"
        );
    }

    #[test]
    fn what_is_in_code_or_not_closed_stays_as_it_was_written() {
        for said in [
            "```\n`★ Insight ─────`\nx\n`─────`\n```",
            "`★ Insight ─────`\nstill going",
            "★ Insight in words",
        ] {
            assert_eq!(quoted(said), said);
        }
    }
}
