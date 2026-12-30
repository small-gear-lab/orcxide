// The preview of a whole HTML page in a block of code follows Orca (https://github.com/stablyai/orca), commit
// ff0a65441080:
//   src/renderer/src/components/native-chat/markdown/code/NativeChatCodeBlock.tsx
//   src/renderer/src/components/native-chat/markdown/code/NativeChatHtmlPreview.tsx
//   src/renderer/src/lib/inert-html-frame-head.ts
//   src/shared/markdown/html-document-fences.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A block of code that holds a whole HTML page can be looked at as the page. The page is untrusted: a browser of
//! orcxide's own draws it once, with no script and no network, and the chat shows that drawing.

use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use markdown::mdast::Node;

use super::context_menu::Noting;
use super::rows;
use super::visuals::Visuals;
use crate::browser::visual::snapshot;
use crate::i18n::tr;
use crate::workbench::file_view;

/// The height of the preview, which Orca's frame has.
const HEIGHT: Pixels = px(200.);
/// What a page may load and run: nothing.
const HEAD: &str = "<!doctype html><meta charset=\"utf-8\">\n\
    <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data:; style-src \
    'unsafe-inline'\">\n<base target=\"_blank\">\n<style>:root{color-scheme:light}html{background:#fff}</style>\n";

/// `code` without what would send the drawing elsewhere; Orca's frame does not follow a refresh either.
fn without_refresh(code: &str) -> String {
    let lower = code.to_ascii_lowercase();
    let mut kept = String::with_capacity(code.len());
    let mut from = 0;
    for (start, _) in lower.match_indices("<meta") {
        let Some(length) = lower[start..].find('>') else {
            break;
        };
        let end = start + length + 1;
        if start >= from && lower[start..end].contains("refresh") {
            kept.push_str(&code[from..start]);
            from = end;
        }
    }
    kept.push_str(&code[from..]);
    kept
}

/// A block of code with a whole page.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Document {
    /// The block as it was written, with its fences.
    pub(super) fence: String,
    pub(super) code: String,
    /// The block has its closing fence.
    pub(super) closed: bool,
}

/// Whether `code` is a whole page, not a piece of one.
fn whole_page(code: &str) -> bool {
    let start = code.trim_start().to_ascii_lowercase();
    let after = |tag: &str| {
        start
            .strip_prefix(tag)
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_whitespace() || c == '>'))
    };
    after("<html")
        || start.strip_prefix("<!doctype").is_some_and(|rest| {
            rest.starts_with(char::is_whitespace) && rest.trim_start().starts_with("html")
        })
}

/// The pages that `text` holds, each with the words before it, and the words after the last.
pub(super) fn split_html(text: &str) -> (Vec<(String, Document)>, String) {
    let mut found = Vec::new();
    let mut taken = 0;
    let tree = text
        .to_ascii_lowercase()
        .contains("html")
        .then(|| markdown::to_mdast(text, &markdown::ParseOptions::gfm()).ok())
        .flatten();
    let blocks = tree.as_ref().and_then(Node::children);
    for node in blocks.into_iter().flatten() {
        let Node::Code(block) = node else {
            continue;
        };
        let html = block
            .lang
            .as_deref()
            .is_some_and(|lang| lang.eq_ignore_ascii_case("html"));
        let Some(place) = block.position.as_ref() else {
            continue;
        };
        if !html || !whole_page(&block.value) {
            continue;
        }
        let fence = &text[place.start.offset..place.end.offset];
        let closed = fence.lines().skip(1).last().is_some_and(|line| {
            let line = line.trim();
            line.starts_with("```") || line.starts_with("~~~")
        });
        let before = text[taken..place.start.offset].to_owned();
        found.push((
            before,
            Document {
                fence: fence.to_owned(),
                code: block.value.clone(),
                closed,
            },
        ));
        taken = place.end.offset;
    }
    (found, text[taken..].to_owned())
}

enum Drawing {
    None,
    Coming,
    Drawn(Arc<RenderImage>),
    Unavailable,
}

struct Shown {
    previewing: bool,
    /// The width the page was drawn for, and what was drawn.
    drawn: (u32, Drawing),
    of: String,
}

/// One such block of a message.
#[derive(IntoElement)]
pub(super) struct HtmlBlock {
    pub(super) key: usize,
    pub(super) document: Document,
    /// The block may still grow, so that it cannot be previewed yet.
    pub(super) growing: bool,
    pub(super) noting: Noting,
}

/// Draw the page of `code` for a room `width` wide, in the background.
fn draw(state: &Entity<Shown>, code: &str, width: u32, window: &Window, cx: &mut App) {
    let visuals = cx.try_global::<Visuals>().cloned();
    let Some(visuals) = visuals else {
        state.update(cx, |shown, cx| {
            shown.drawn = (width, Drawing::Unavailable);
            cx.notify();
        });
        return;
    };
    state.update(cx, |shown, cx| {
        // The drawing of another width stays until the new one is there.
        shown.drawn.0 = width;
        if !matches!(shown.drawn.1, Drawing::Drawn(_)) {
            shown.drawn.1 = Drawing::Coming;
        }
        cx.notify();
    });
    let document = format!("{HEAD}{}", without_refresh(code));
    let scale = window.scale_factor();
    let program = visuals.browser.clone().or_else(file_view::browser);
    let profile = visuals.preview_profile();
    let drawing = cx.background_spawn(async move {
        snapshot(&profile, program.as_deref(), &document, (width, scale))
    });
    let state = state.downgrade();
    cx.spawn(async move |cx| {
        let drawing = drawing.await;
        let _ = state.update(cx, |shown, cx| {
            shown.drawn.1 = drawing.map_or(Drawing::Unavailable, |pixels| {
                Drawing::Drawn(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])))
            });
            cx.notify();
        });
    })
    .detach();
}

impl RenderOnce for HtmlBlock {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            key,
            document,
            growing,
            noting,
        } = self;
        let state = window.use_keyed_state(("html", key), cx, |_, _| Shown {
            previewing: false,
            drawn: (0, Drawing::None),
            of: document.code.clone(),
        });
        // Another page stands here now.
        state.update(cx, |shown, _| {
            if shown.of != document.code {
                shown.of.clone_from(&document.code);
                shown.drawn = (0, Drawing::None);
            }
        });
        let ready = !growing || document.closed;
        let previewing = ready && state.read(cx).previewing;
        let choice = |id: &'static str, name: &'static str, preview: bool| {
            let state = state.clone();
            Button::new((id, key))
                .debug_selector(move || format!("{id}-{key}"))
                .ghost()
                .xsmall()
                .label(tr(name))
                .selected(previewing == preview)
                .on_click(move |_, _, cx| {
                    state.update(cx, |shown, cx| {
                        shown.previewing = preview;
                        cx.notify();
                    });
                })
        };
        let preview = choice("html-preview", "Preview", true).disabled(!ready);
        let preview = if ready {
            preview
        } else {
            preview.tooltip(tr("Preview is available when this code block finishes."))
        };
        let head = div()
            .flex()
            .items_center()
            .gap_1()
            .child(choice("html-code", "Code", false))
            .child(preview)
            .child(div().flex_1())
            .when(previewing, |head| {
                head.child(
                    Clipboard::new(("html-copy", key))
                        .value(document.code.clone())
                        .tooltip(tr("Copy code")),
                )
            });
        let body = if previewing {
            page(key, &state, &document.code, cx).into_any_element()
        } else {
            rows::words(key, &document.fence, noting).into_any_element()
        };
        div()
            .debug_selector(move || format!("html-block-{key}"))
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(head)
            .child(body)
    }
}

/// The drawing of the page, on the white that a page is written for.
fn page(key: usize, state: &Entity<Shown>, code: &str, cx: &App) -> impl IntoElement + use<> {
    let shown = state.read(cx);
    let body = match &shown.drawn.1 {
        Drawing::Drawn(picture) => img(picture.clone()).w_full().into_any_element(),
        Drawing::Unavailable => div()
            .debug_selector(move || format!("html-unavailable-{key}"))
            .p_2()
            .text_color(rgb(0x0064_6464))
            .child(tr("Visualization unavailable"))
            .into_any_element(),
        Drawing::None | Drawing::Coming => div().into_any_element(),
    };
    let (state, code) = (state.clone(), code.to_owned());
    // The page is drawn once its width is known, and anew when that changes.
    let measure = canvas(
        move |bounds, window, cx| {
            // A width in whole pixels of a page, far below the range of the type.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let width = f32::from(bounds.size.width).round() as u32;
            let drawn = &state.read(cx).drawn;
            if width > 0 && drawn.0 != width && !matches!(drawn.1, Drawing::Coming) {
                window.defer(cx, move |window, cx| {
                    draw(&state, &code, width, window, cx);
                });
            }
        },
        |_, (), _, _| {},
    )
    .absolute()
    .size_full();
    div()
        .relative()
        .w_full()
        .h(HEIGHT)
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(rgb(0x00ff_ffff))
        .child(
            div()
                .id(("html-page", key))
                .debug_selector(move || format!("html-page-{key}"))
                .size_full()
                .overflow_y_scroll()
                .child(body),
        )
        .child(measure)
}

#[cfg(test)]
mod tests {
    use super::{split_html, without_refresh};

    #[test]
    fn a_page_is_drawn_without_its_refresh() {
        let code = "<META HTTP-EQUIV=Refresh content=0><meta charset=utf-8><p>a</p>";
        assert_eq!(without_refresh(code), "<meta charset=utf-8><p>a</p>");
        assert_eq!(without_refresh("<p>refresh<meta"), "<p>refresh<meta");
    }

    #[test]
    fn only_a_whole_page_of_a_fence_marked_html_is_split_out() {
        let text = "See:\n\n```html\n<!DOCTYPE html>\n<p>a</p>\n```\n\nand\n\n```html\n<div></div>\n```\n\n\
                    ```\n<html></html>\n```\n\n~~~HTML\n<html lang=en>\n~~~\n";
        let (pages, after) = split_html(text);
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].0, "See:\n\n");
        assert_eq!(pages[0].1.code, "<!DOCTYPE html>\n<p>a</p>");
        assert!(pages[0].1.closed && pages[1].1.closed);
        assert!(pages[1].0.contains("<div></div>") && pages[1].0.contains("<html></html>"));
        assert_eq!(pages[1].1.code, "<html lang=en>");
        assert_eq!(after, "\n");
        let (growing, _) = split_html("```html\n<!doctype html>\n<p>");
        assert!(!growing[0].1.closed);
    }
}
