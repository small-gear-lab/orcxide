// The box of the front matter in the preview of Markdown is ported from Orca (https://github.com/stablyai/orca),
// commit ac959917b:
//   src/shared/markdown/markdown-front-matter.ts
//   src/renderer/src/components/editor/markdown-preview/surface/MarkdownPreviewSurface.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The `---` or `+++` block at the head of a Markdown file, shown in a box of its own.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::text::{MarkdownNode, MarkdownParseContext, MarkdownPlugin};
use gpui_kit::*;
use markdown::mdast::Node;

use crate::i18n::tr;

/// Whether `text` starts with a block that is closed by the line that opened it.
pub(super) fn has(text: &str) -> bool {
    let mut lines = text.strip_prefix('\u{feff}').unwrap_or(text).split('\n');
    let fence = |line: &str| {
        line.trim_end_matches('\r')
            .trim_end_matches([' ', '\t'])
            .to_owned()
    };
    let open = lines.next().map(fence);
    match open.as_deref() {
        Some(open @ ("---" | "+++")) => lines.any(|line| fence(line) == open),
        _ => false,
    }
}

struct Text(String);

/// One of the two kinds of block, as the box or, hidden, as nothing.
pub(super) struct Block {
    pub(super) name: &'static str,
    pub(super) shown: bool,
}

impl MarkdownPlugin for Block {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        self.name
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let value = match node {
            Node::Yaml(yaml) if self.name == "yaml-front-matter" => &yaml.value,
            Node::Toml(toml) if self.name == "toml-front-matter" => &toml.value,
            _ => return None,
        };
        let written = cx.node_source(node).unwrap_or(value).to_owned();
        let node = MarkdownNode::new(self.name, Text(value.trim().to_owned()));
        Some(node.text(written.clone()).markdown(written))
    }

    fn render(&self, node: &MarkdownNode, _: &mut Window, cx: &mut App) -> impl IntoElement {
        if !self.shown {
            return div();
        }
        let theme = cx.theme();
        let inner = node.data::<Text>().map_or("", |text| text.0.as_str());
        div().w_full().pb_4().child(
            div()
                .debug_selector(|| "front-matter".to_owned())
                .w_full()
                .rounded_sm()
                .border_1()
                .border_color(theme.border)
                .bg(theme.muted)
                .px_3()
                .py_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(
                    div()
                        .mb_1()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr("Front Matter").to_uppercase()),
                )
                .child(
                    div()
                        .id("front-matter-text")
                        .max_h_48()
                        .overflow_y_scroll()
                        .font_family(theme.mono_font_family.clone())
                        .child(inner.to_owned()),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::has;

    #[test]
    fn a_block_is_one_only_when_it_is_closed_and_leads() {
        assert!(has("---\ntitle: x\n---\nbody"));
        assert!(has("\u{feff}+++ \r\na = 1\r\n+++"));
        assert!(has("---\n---\n"));
        assert!(!has("---\ntitle: x\n+++\n"));
        assert!(!has("text\n---\na\n---\n"));
        assert!(!has("---\nno end"));
    }
}
