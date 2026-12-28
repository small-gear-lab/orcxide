// The table of contents of a Markdown document, its titles, its collapsing and its panel are ported from Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/editor/markdown/navigation/markdown-table-of-contents.ts
//   src/renderer/src/components/editor/markdown/navigation/markdown-toc-collapse-state.ts
//   src/renderer/src/components/editor/markdown/navigation/MarkdownTableOfContentsPanel.tsx
//   src/renderer/src/components/editor/markdown/navigation/MarkdownTableOfContentsRow.tsx
//   src/shared/editor/markdown/markdown-toc-panel-width.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The Markdown preview of a file: its text as it is rendered, and the table of contents beside it.

use super::carousel;
use super::diagrams;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::text::TextViewState;
use gpui_kit::*;
use markdown::mdast::Node;
use markdown::{Constructs, ParseOptions};

use super::super::Workbench;
use super::edit::Editing;
use super::linked::{Linked, linked};
use super::preview_search::Search;
use crate::i18n::tr;
use crate::layout::Id;

/// How wide the table of contents is.
const WIDTH: f32 = 240.0;

/// The deepest level of the headings that are listed.
const DEEPEST: u8 = 5;

/// A heading of the table of contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Heading {
    pub(super) level: u8,
    pub(super) title: String,
    /// Where it is in the source, in bytes.
    at: (usize, usize),
    /// Which of the blocks of the document it is in.
    block: usize,
    /// Tells it from the others, also after the text before it changed.
    key: String,
}

/// The text of a node, as it is rendered.
fn text_of(node: &Node, into: &mut String) {
    match node {
        Node::Text(text) => into.push_str(&text.value),
        Node::InlineCode(code) => into.push_str(&code.value.replace(['\r', '\n'], " ")),
        Node::InlineMath(math) => into.push_str(&math.value),
        Node::Image(image) => into.push_str(&image.alt),
        _ => {
            for child in node.children().into_iter().flatten() {
                text_of(child, into);
            }
        }
    }
}

fn collect(
    node: &Node,
    block: usize,
    counts: &mut BTreeMap<String, usize>,
    into: &mut Vec<Heading>,
) {
    if let Node::Heading(heading) = node {
        let mut text = String::new();
        text_of(node, &mut text);
        let title = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(position) = &heading.position
            && heading.depth <= DEEPEST
            && !title.is_empty()
        {
            let count = counts.entry(title.clone()).or_default();
            *count += 1;
            into.push(Heading {
                level: heading.depth,
                key: format!("{count}:{title}"),
                title,
                at: (position.start.offset, position.end.offset),
                block,
            });
        }
    }
    for child in node.children().into_iter().flatten() {
        collect(child, block, counts, into);
    }
}

pub(super) fn parse(text: &str) -> Option<Node> {
    let options = ParseOptions {
        constructs: Constructs {
            frontmatter: true,
            ..Constructs::gfm()
        },
        ..ParseOptions::gfm()
    };
    markdown::to_mdast(text, &options).ok()
}

/// Where the blocks of a document are in its source, in bytes.
pub(super) fn blocks(text: &str) -> Vec<Range<usize>> {
    let tree = parse(text);
    let nodes = tree.iter().filter_map(Node::children).flatten();
    nodes
        .filter_map(|node| node.position())
        .map(|position| position.start.offset..position.end.offset)
        .collect()
}

/// The headings of a document, the front matter not among them.
pub(super) fn headings(text: &str) -> Vec<Heading> {
    let mut found = Vec::new();
    let mut counts = BTreeMap::new();
    if let Some(tree) = parse(text) {
        for (block, node) in tree.children().into_iter().flatten().enumerate() {
            collect(node, block, &mut counts, &mut found);
        }
    }
    found
}

/// Whether headings below this one follow it.
fn has_children(headings: &[Heading], at: usize) -> bool {
    headings
        .get(at + 1)
        .is_some_and(|next| next.level > headings[at].level)
}

/// The headings that are listed, each with how deep it is: not those under a collapsed one.
fn listed(headings: &[Heading], collapsed: &BTreeSet<String>) -> Vec<(usize, usize)> {
    let mut above: Vec<u8> = Vec::new();
    let mut hidden_under = None;
    let mut listed = Vec::new();
    for (at, heading) in headings.iter().enumerate() {
        while above.last().is_some_and(|&level| level >= heading.level) {
            above.pop();
        }
        let depth = above.len();
        above.push(heading.level);
        if hidden_under.is_some_and(|level| heading.level > level) {
            continue;
        }
        hidden_under = collapsed.contains(&heading.key).then_some(heading.level);
        listed.push((at, depth));
    }
    listed
}

/// Those that are collapsed to show the levels down to `level`.
fn collapsed_to(headings: &[Heading], level: u8) -> BTreeSet<String> {
    (0..headings.len())
        .filter(|&at| headings[at].level >= level && has_children(headings, at))
        .map(|at| headings[at].key.clone())
        .collect()
}

/// What the Markdown preview of a file keeps.
pub(super) struct Reading {
    pub(super) state: Entity<TextViewState>,
    pub(super) text: String,
    pub(super) headings: Vec<Heading>,
    pub(super) contents_shown: bool,
    pub(super) front_matter_hidden: bool,
    /// Which slide each carousel shows.
    pub(super) slides: carousel::Shown,
    /// The Mermaid diagrams of it that were drawn.
    pub(super) diagrams: diagrams::Drawn,
    collapsed: BTreeSet<String>,
    pub(super) editing: Option<Editing>,
    /// What the preview renders: the text with its links between documents written out.
    pub(super) shown: Linked,
    pub(super) search: Option<Search>,
}

impl Reading {
    pub(super) fn new(text: String, cx: &mut Context<Workbench>) -> Self {
        // Hit testing tells which block was pressed.
        let shown = linked(&text);
        let state = cx.new(|cx| TextViewState::markdown(&shown.text, cx).hit_testable(true));
        Self {
            state,
            headings: headings(&text),
            text,
            contents_shown: false,
            front_matter_hidden: false,
            slides: carousel::Shown::default(),
            diagrams: diagrams::Drawn::default(),
            collapsed: BTreeSet::new(),
            editing: None,
            shown,
            search: None,
        }
    }

    /// Show this text.
    pub(super) fn set_text(&mut self, text: String, cx: &mut Context<Workbench>) {
        if text == self.text {
            return;
        }
        self.shown = linked(&text);
        let shown = &self.shown.text;
        self.state.update(cx, |state, cx| state.set_text(shown, cx));
        if let Some(search) = &mut self.search {
            search.show(&self.state, cx);
        }
        self.headings = headings(&text);
        // A heading that is typed again is not collapsed again.
        let parents = collapsed_to(&self.headings, 0);
        self.collapsed.retain(|key| parents.contains(key));
        self.text = text;
    }

    /// Keep what was chosen in the preview of the same file before it was read again.
    pub(super) fn keep_choices(&mut self, old: Self) {
        self.contents_shown = old.contents_shown;
        self.collapsed = old.collapsed;
    }

    /// Scroll the preview to the heading at `at` of the list.
    pub(super) fn go(&self, at: usize, cx: &mut Context<Workbench>) {
        let Some(&Heading {
            at: (start, end),
            block,
            ..
        }) = self.headings.get(at)
        else {
            return;
        };
        let (start, end) = (self.shown.forward(start), self.shown.forward(end));
        self.state.update(cx, |state, cx| {
            // The preview lists one row for each block of the document.
            state.list_state().scroll_to(ListOffset {
                item_ix: block,
                offset_in_item: px(0.),
            });
            // A heading inside a list or a quotation may be further down in its block.
            if let Some(range) = state.rendered_text().range_for_source(start..end) {
                let _ = state.reveal_range(range.start..range.start, cx);
            }
        });
    }
}

impl Workbench {
    /// Change the preview of the file of a tab.
    fn with_reading(
        &mut self,
        id: Id,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Reading, &mut Context<Self>),
    ) {
        let file = self.files.iter_mut().find(|file| file.id == id);
        if let Some(reading) = file.and_then(|file| file.reading.as_mut()) {
            change(reading, cx);
            cx.notify();
        }
    }

    pub(super) fn toggle_front_matter(&mut self, id: Id, cx: &mut Context<Self>) {
        self.with_reading(id, cx, |reading, _| {
            reading.front_matter_hidden = !reading.front_matter_hidden;
        });
    }

    pub(super) fn toggle_contents(&mut self, id: Id, cx: &mut Context<Self>) {
        self.with_reading(id, cx, |reading, _| {
            reading.contents_shown = !reading.contents_shown;
        });
    }

    /// The table of contents beside the preview of the file of the tab `id`.
    pub(super) fn contents(id: Id, reading: &Reading, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let levels = (1..=DEEPEST).map(|level| {
            div()
                .id(("contents-level", usize::from(level)))
                .debug_selector(move || format!("contents-level-{level}"))
                .px_1()
                .cursor_pointer()
                .child(format!("H{level}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.with_reading(id, cx, |reading, _| {
                        reading.collapsed = collapsed_to(&reading.headings, level);
                    });
                }))
        });
        let header = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .text_color(muted)
            .child(div().w_full().child(tr("Table of Contents")))
            .children(levels)
            .child(
                div()
                    .id("contents-close")
                    .px_1()
                    .cursor_pointer()
                    .child("✕")
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_contents(id, cx))),
            );
        // Titles without folding ones beside them need no place for the mark.
        let folds = (0..reading.headings.len()).any(|at| has_children(&reading.headings, at));
        let rows = listed(&reading.headings, &reading.collapsed)
            .into_iter()
            .map(|(at, depth)| {
                let heading = &reading.headings[at];
                let key = heading.key.clone();
                let mark = if !has_children(&reading.headings, at) {
                    ""
                } else if reading.collapsed.contains(&key) {
                    "▸"
                } else {
                    "▾"
                };
                let fold = div()
                    .id(("contents-fold", at))
                    .debug_selector(move || format!("contents-fold-{at}"))
                    .w(px(12.))
                    .flex_none()
                    .cursor_pointer()
                    .child(mark)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.with_reading(id, cx, |reading, _| {
                            if !reading.collapsed.remove(&key) {
                                reading.collapsed.insert(key.clone());
                            }
                        });
                    }));
                let title = div()
                    .id(("contents-title", at))
                    .debug_selector(move || format!("contents-title-{at}"))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .cursor_pointer()
                    .hover(|title| title.bg(cx.theme().sidebar_accent))
                    .child(heading.title.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.with_reading(id, cx, |reading, cx| reading.go(at, cx));
                    }));
                div()
                    .flex()
                    .flex_none()
                    .gap_1()
                    .pl(px(12.0 * f32::from(u8::try_from(depth).unwrap_or(DEEPEST))))
                    .children(folds.then_some(fold))
                    .child(title)
            });
        div()
            .id("contents")
            .debug_selector(|| "contents".to_owned())
            .w(px(WIDTH))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap_1()
            .pr_2()
            .border_r_1()
            .border_color(cx.theme().border)
            .overflow_y_scroll()
            .child(header)
            .children(reading.headings.is_empty().then(|| tr("No headings")))
            .children(rows)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{collapsed_to, headings, listed};

    const DOCUMENT: &str = "---\ntitle: no\n---\n# One `code` ![a picture](x.png)\n\n```\n# not one\n```\n\n\
                            Two\n---\n### Deep &amp; *far*\n\n## Two\n\n###### too deep\n\n# \n";

    #[test]
    fn the_headings_are_those_that_orca_lists() {
        let found = headings(DOCUMENT);
        let found: Vec<(u8, &str, &str)> = found
            .iter()
            .map(|h| (h.level, h.title.as_str(), h.key.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                (1, "One code a picture", "1:One code a picture"),
                (2, "Two", "1:Two"),
                (3, "Deep & far", "1:Deep & far"),
                (2, "Two", "2:Two"),
            ]
        );
    }

    #[test]
    fn a_collapsed_heading_hides_those_below_it() {
        let found = headings("# a\n## b\n### c\n## d\n# e\n");
        let shown = |collapsed: &BTreeSet<String>| listed(&found, collapsed);
        assert_eq!(
            shown(&BTreeSet::new()),
            [(0, 0), (1, 1), (2, 2), (3, 1), (4, 0)]
        );
        assert_eq!(shown(&collapsed_to(&found, 1)), [(0, 0), (4, 0)]);
        assert_eq!(
            shown(&collapsed_to(&found, 2)),
            [(0, 0), (1, 1), (3, 1), (4, 0)]
        );
        assert_eq!(shown(&collapsed_to(&found, 5)).len(), 5);
    }
}
