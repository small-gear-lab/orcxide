// The carousel of pictures is ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/shared/markdown/markdown-carousel.ts
//   src/renderer/src/components/editor/document-images/MarkdownImageCarousel.tsx
//   src/renderer/src/components/editor/document-images/markdown-image-carousel-export.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A `carousel` block of code whose slides are pictures, shown one at a time.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::text::{MarkdownNode, MarkdownParseContext, MarkdownPlugin};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use markdown::mdast::Node;

use super::export::{escaped, unescaped};
use super::preview;
use crate::i18n::tr;
use crate::layout::Id;
use crate::workbench::Workbench;

const NAME: &str = "image-carousel";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Slide {
    pub(super) src: String,
    alt: String,
    title: Option<String>,
}

impl Slide {
    /// What is written under the picture.
    pub(super) fn caption(&self) -> &str {
        let title = self.title.as_deref().map_or("", str::trim);
        if title.is_empty() {
            self.alt.trim()
        } else {
            title
        }
    }
}

/// Which slide each carousel of a preview shows, by where its block starts.
pub(super) type Shown = Arc<Mutex<HashMap<usize, usize>>>;

/// The slides that a carousel shows and which of them.
#[derive(Clone)]
pub(super) struct Gallery {
    pub(super) directory: PathBuf,
    pub(super) slides: Arc<[Slide]>,
    shown: Shown,
    start: usize,
}

impl Gallery {
    pub(super) fn at(&self) -> usize {
        let lock = || self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let at = lock().get(&self.start).copied().unwrap_or(0);
        at.min(self.slides.len().saturating_sub(1))
    }

    /// Show the slide `by` further on, around from the last to the first.
    pub(super) fn step(&self, by: isize) {
        let count = self.slides.len();
        let back = by.rem_euclid(count.cast_signed().max(1)).cast_unsigned();
        let next = (self.at() + back) % count.max(1);
        let lock = || self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        lock().insert(self.start, next);
    }
}

/// Whether a picture of a carousel may come from `src`: the web, or a file.
fn allowed(src: &str) -> bool {
    if src.is_empty() || src.chars().any(|c| c.is_ascii_control()) {
        return false;
    }
    let Some(colon) = src.find(':') else {
        return true;
    };
    let scheme = src[..colon].to_ascii_lowercase();
    src.find(['/', '?', '#']).is_some_and(|at| colon > at)
        || matches!(scheme.as_str(), "http" | "https" | "file")
}

/// The one picture that a slide is, with nothing but it.
fn slide(text: &str) -> Option<Slide> {
    let Node::Root(root) = markdown::to_mdast(text.trim(), &markdown::ParseOptions::gfm()).ok()?
    else {
        return None;
    };
    let [Node::Paragraph(paragraph)] = root.children.as_slice() else {
        return None;
    };
    let [Node::Image(image)] = paragraph.children.as_slice() else {
        return None;
    };
    let src = image.url.trim();
    allowed(src).then(|| Slide {
        src: src.to_owned(),
        alt: image.alt.clone(),
        title: image.title.clone(),
    })
}

/// The slides of the body of a block, when each of them is one picture.
fn slides(source: &str) -> Option<Vec<Slide>> {
    let separator = |line: &str| {
        let inner = line
            .trim()
            .strip_prefix("<!--")
            .and_then(|line| line.strip_suffix("-->"));
        inner.is_some_and(|inner| inner.trim().eq_ignore_ascii_case("slide"))
    };
    let mut parts = vec![String::new()];
    for line in source.split('\n') {
        if separator(line) {
            parts.push(String::new());
        } else if let Some(part) = parts.last_mut() {
            part.push_str(line);
            part.push('\n');
        }
    }
    parts.iter().map(|part| slide(part)).collect()
}

/// The HTML `page` of a document in `directory` with each carousel as its pictures one below the other. What cannot
/// be shown is named instead.
pub(super) fn exported(page: &str, directory: &Path) -> String {
    const OPEN: &str = "<pre><code class=\"language-";
    const CLOSE: &str = "</code></pre>";
    let mut done = String::with_capacity(page.len());
    let mut rest = page;
    while let Some(at) = rest.find(OPEN) {
        let (before, from) = rest.split_at(at);
        done.push_str(before);
        let Some(end) = from.find(CLOSE).map(|end| end + CLOSE.len()) else {
            rest = from;
            break;
        };
        let (block, after) = from.split_at(end);
        let parts = block[OPEN.len()..block.len() - CLOSE.len()].split_once("\">");
        let shown = parts
            .filter(|(language, _)| language.eq_ignore_ascii_case("carousel"))
            .and_then(|(_, source)| slides(&unescaped(source)));
        match shown {
            Some(slides) => {
                for slide in slides {
                    write_slide(&mut done, &slide, directory);
                }
            }
            None => done.push_str(block),
        }
        rest = after;
    }
    done.push_str(rest);
    done
}

fn write_slide(into: &mut String, slide: &Slide, directory: &Path) {
    let missing = preview::named_file(directory, &slide.src).is_some_and(|file| !file.is_file());
    if missing {
        let named = if slide.alt.is_empty() {
            &slide.src
        } else {
            &slide.alt
        };
        let _ = writeln!(into, "<p>{}</p>", escaped(named));
        return;
    }
    let title = slide.title.as_ref().map_or_else(String::new, |title| {
        format!(" title=\"{}\"", escaped(title))
    });
    let _ = writeln!(
        into,
        "<p><img src=\"{}\" alt=\"{}\"{title} /></p>",
        escaped(&slide.src),
        escaped(&slide.alt)
    );
}

/// The picture of the slide that is shown.
fn picture(start: usize, source: ImageSource, muted: Hsla) -> Stateful<Div> {
    let unavailable = move || {
        div()
            .py_6()
            .text_xs()
            .text_color(muted)
            .child(tr("Image unavailable"))
            .into_any_element()
    };
    div()
        .id(("carousel-picture", start))
        .w_full()
        .min_h_24()
        .flex()
        .justify_center()
        .items_center()
        .cursor_pointer()
        .child(
            img(source)
                .max_w_full()
                .max_h(rems(24.))
                .object_fit(ObjectFit::Contain)
                .with_fallback(unavailable),
        )
}

/// The arrows under the picture, with which of how many it is.
fn steps(
    start: usize,
    at: usize,
    count: usize,
    muted: Hsla,
    step: &(impl Fn(isize, &mut App) + Clone + 'static),
) -> Div {
    let arrow = |name: &'static str, icon, label: &'static str, by: isize| {
        let step = step.clone();
        Button::new((name, start))
            .debug_selector(move || name.to_owned())
            .ghost()
            .xsmall()
            .icon(icon)
            .tooltip(label)
            .on_click(move |_, _, cx| step(by, cx))
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(arrow(
            "carousel-previous",
            IconName::ChevronLeft,
            tr("Previous image"),
            -1,
        ))
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(format!("{} / {count}", at + 1)),
        )
        .child(arrow(
            "carousel-next",
            IconName::ChevronRight,
            tr("Next image"),
            1,
        ))
}

struct Block {
    slides: Arc<[Slide]>,
    start: usize,
}

pub(super) struct Carousel {
    pub(super) directory: PathBuf,
    pub(super) view: WeakEntity<Workbench>,
    pub(super) id: Id,
    pub(super) shown: Shown,
}

impl MarkdownPlugin for Carousel {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        NAME
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Code(code) = node else {
            return None;
        };
        if !code.lang.as_deref()?.eq_ignore_ascii_case("carousel") {
            return None;
        }
        let block = Block {
            slides: slides(&code.value)?.into(),
            start: code.position.as_ref()?.start.offset,
        };
        let written = cx.node_source(node).unwrap_or(&code.value).to_owned();
        let node = MarkdownNode::new(NAME, block);
        Some(node.text(code.value.clone()).markdown(written))
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(block) = node.data::<Block>() else {
            return div();
        };
        let start = block.start;
        let gallery = Gallery {
            directory: self.directory.clone(),
            slides: block.slides.clone(),
            shown: self.shown.clone(),
            start,
        };
        let (at, count) = (gallery.at(), gallery.slides.len());
        let Some(slide) = gallery.slides.get(at) else {
            return div();
        };
        let focus = window
            .use_keyed_state(("carousel-focus", start), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let (view, id) = (self.view.clone(), self.id);
        let step = {
            let (view, gallery) = (view.clone(), gallery.clone());
            move |by: isize, cx: &mut App| {
                gallery.step(by);
                let _ = view.update(cx, |_, cx| cx.notify());
            }
        };
        let expand = {
            let (view, gallery) = (view, gallery.clone());
            move |window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    this.show_slides(id, gallery.clone(), window, cx);
                });
            }
        };
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let source = preview::picture(&gallery.directory, &slide.src.clone().into());
        let caption = slide.caption().to_owned();
        let steps = (count > 1).then(|| steps(start, at, count, muted, &step));
        let on_picture = expand.clone();
        let keys = step.clone();
        let pressed = focus.clone();
        div().w_full().py_3().child(
            div()
                .id(("carousel", start))
                .debug_selector(|| "carousel".to_owned())
                .aria_label(tr("Image carousel"))
                .track_focus(&focus)
                .on_key_down(move |event: &KeyDownEvent, _, cx| {
                    let held = event.keystroke.modifiers;
                    let by = match event.keystroke.key.as_str() {
                        "left" => -1,
                        "right" => 1,
                        _ => return,
                    };
                    if count > 1 && !(held.control || held.alt || held.platform) {
                        cx.stop_propagation();
                        keys(by, cx);
                    }
                })
                // A second press on a control is not one that edits the block.
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    pressed.focus(window, cx);
                    cx.stop_propagation();
                })
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .child(
                    div().flex().w_full().justify_end().child(
                        Button::new(("carousel-expand", start))
                            .debug_selector(|| "carousel-expand".to_owned())
                            .ghost()
                            .xsmall()
                            .icon(IconName::Maximize2)
                            .tooltip(tr("Expand image"))
                            .on_click(move |_, window, cx| expand(window, cx)),
                    ),
                )
                .child(
                    picture(start, source, muted).on_click(move |_, window, cx| {
                        on_picture(window, cx);
                    }),
                )
                .children((!caption.is_empty()).then(|| {
                    div()
                        .max_w_full()
                        .truncate()
                        .text_xs()
                        .text_color(muted)
                        .child(caption)
                }))
                .children(steps),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{exported, slides};

    #[test]
    fn a_printed_carousel_is_all_of_its_pictures() {
        let page = "<p>a</p>\n<pre><code class=\"language-carousel\">![one](https://x/a.png?b&amp;c)\n\
                    &lt;!-- slide --&gt;\n![&lt;gone&gt;](no-such.png &quot;Two&quot;)\n</code></pre>\n\
                    <pre><code class=\"language-carousel\">text\n</code></pre>\n";
        let done = exported(page, Path::new("/nowhere"));
        assert!(done.contains("<p><img src=\"https://x/a.png?b&amp;c\" alt=\"one\" /></p>"));
        assert!(done.contains("<p>&lt;gone&gt;</p>"));
        // One that is no carousel stays code.
        assert!(done.contains("<code class=\"language-carousel\">text"));
    }

    #[test]
    fn a_carousel_is_pictures_and_nothing_else() {
        let found = slides("![one](a.png)\n<!-- slide -->\n![two](https://x/b.png \"Two\")")
            .expect("carousel");
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].caption(), "one");
        assert_eq!(found[1].caption(), "Two");
        assert!(slides("![one](a.png)\n<!-- slide -->\ntext").is_none());
        assert!(slides("![one](a.png) and more").is_none());
        assert!(slides("![one](a.png)\n![two](b.png)").is_none());
        assert!(slides("![bad](javascript:x)").is_none());
        assert!(slides("![one](a.png)\n<!-- slide -->\n").is_none());
    }
}
