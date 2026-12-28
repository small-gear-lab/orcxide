// Pictures and the pages of a PDF with their zoom, and the size of an SVG, follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/editor/document-images/ImageViewer.tsx
//   src/renderer/src/components/editor/viewer-viewport/image-viewer-zoom.ts
//   src/renderer/src/components/editor/pdf/PdfViewer.tsx
//   src/shared/document-preview/pan-zoom-view.ts
//   src/shared/file-preview/svg-document.ts
//   src/shared/text/format-bytes.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A picture in the place of a file, fitted to it or at the size that was chosen.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, ElementExt as _, Sizable as _};
use gpui_kit::*;

use super::super::Workbench;
use super::find::{self, Find};
use crate::i18n::{tr, trf};

const STEP: f32 = 1.25;
const PADDING: f32 = 16.0;
/// The sizes that a picture can be given, as parts of its own.
const PICTURE: (f32, f32) = (0.25, 8.0);
const PAGE: (f32, f32) = (0.25, 5.0);

/// Where the pointer went down and how the place was scrolled then.
type Drag = (Point<Pixels>, Point<Pixels>);

/// The size that was chosen for the pictures of a tab.

#[derive(Default)]
pub(in crate::workbench) struct Zoom {
    /// None fits them to their place.
    pub(in crate::workbench) scale: Option<f32>,
    /// The width and height of the place, as it was drawn last.
    room: Rc<Cell<(f32, f32)>>,
    /// Where the place is scrolled to.
    pub(super) scroll: ScrollHandle,
    /// Where a drag of the picture started, and how the place was scrolled then.
    dragged: Rc<Cell<Option<Drag>>>,
}

impl Zoom {
    pub(super) fn room(&self) -> (f32, f32) {
        self.room.get()
    }

    /// The scale that fits pages of these widths to the width of the place.
    fn fitted_to_width(&self, widths: &[f32]) -> f32 {
        let widest = widths.iter().copied().fold(0.0, f32::max);
        let room = self.room.get().0;
        if widest > 0.0 && room > PADDING * 2.0 {
            PADDING.mul_add(-2.0, room) / widest
        } else {
            1.0
        }
    }

    /// The scale that pages of these widths are shown at.
    pub(super) fn scale_of(&self, widths: &[f32]) -> f32 {
        self.scale.unwrap_or_else(|| self.fitted_to_width(widths))
    }
}

/// Which pictures a size is chosen for.
#[derive(Debug, Clone, Copy)]
pub(in crate::workbench) enum ZoomOf {
    /// The file of the tab that is shown.
    File,
    /// A picture of the preview of the tab that is shown, shown large.
    Lightbox,
    /// One side of the diff of a picture.
    Side(usize),
}

/// A pixel count as a length. Pictures are far smaller than what this cannot hold.
fn length(pixels: u32) -> f32 {
    f32::from(u16::try_from(pixels).unwrap_or(u16::MAX))
}

/// The width and height of the picture in `path`, in pixels.
pub(super) fn dimensions(path: &Path) -> Option<(f32, f32)> {
    let reader = image::ImageReader::open(path).ok()?;
    let (width, height) = reader.with_guessed_format().ok()?.into_dimensions().ok()?;
    Some((length(width), length(height)))
}

/// The width and height of the picture that `bytes` are, in pixels.
pub(super) fn dimensions_of(bytes: &[u8]) -> Option<(f32, f32)> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes));
    let (width, height) = reader.with_guessed_format().ok()?.into_dimensions().ok()?;
    Some((length(width), length(height)))
}

/// The value of the attribute `name` in the inside of a start tag.
pub(super) fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    loop {
        let (before, after) = rest.split_once('=')?;
        let after = after.trim_start();
        let quote = after.chars().next().filter(|&c| c == '"' || c == '\'')?;
        let (value, next) = after[1..].split_once(quote)?;
        if before.split_whitespace().last() == Some(name) {
            return Some(value);
        }
        rest = next;
    }
}

/// An absolute CSS length in pixels; a percentage has no size outside a page.
fn pixels(value: &str) -> Option<f32> {
    let value = value.trim();
    let unit = value.trim_start_matches(|c: char| !c.is_ascii_alphabetic() && c != '%');
    let number: f32 = value[..value.len() - unit.len()].trim().parse().ok()?;
    let each = match unit.to_ascii_lowercase().as_str() {
        "" | "px" => 1.0,
        "pt" => 4.0 / 3.0,
        "pc" => 16.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "q" => 96.0 / 101.6,
        _ => return None,
    };
    (number > 0.0).then_some(number * each)
}

/// The size that an SVG draws at: its `width` and `height`, what is missing from the `viewBox`.
pub(in crate::workbench) fn svg_size(markup: &str) -> Option<(f32, f32)> {
    let after = markup.split_once("<svg")?.1;
    let tag = after.split_once('>')?.0;
    let width = attribute(tag, "width").and_then(pixels);
    let height = attribute(tag, "height").and_then(pixels);
    if let (Some(width), Some(height)) = (width, height) {
        return Some((width, height));
    }
    let mut view = attribute(tag, "viewBox")?
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .skip(2)
        .map(|part| part.parse::<f32>().ok().filter(|&n| n > 0.0));
    let (across, down) = (view.next()??, view.next()??);
    Some(match (width, height) {
        (Some(width), _) => (width, width * down / across),
        (_, Some(height)) => (height * across / down, height),
        _ => (across, down),
    })
}

/// "512 B", "1.5 KB", "12.3 MB".
pub(in crate::workbench) fn size_text(bytes: u64) -> String {
    let tenths = |unit: u64| {
        let tenths = (bytes.saturating_mul(10) + unit / 2) / unit;
        format!("{}.{}", tenths / 10, tenths % 10)
    };
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 - 51 {
        format!("{} KB", tenths(1024))
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{} MB", tenths(1024 * 1024))
    } else {
        format!("{} GB", tenths(1024 * 1024 * 1024))
    }
}

/// The part of its size at which `content` fits in `room`. Only a `vector` is made larger to fill it.
fn fit(content: (f32, f32), room: (f32, f32), vector: bool) -> f32 {
    let available = |room: f32| PADDING.min(room / 4.0).mul_add(-2.0, room);
    let (across, down) = (available(room.0), available(room.1));
    if across <= 0.0 || down <= 0.0 || content.0 <= 0.0 || content.1 <= 0.0 {
        return 1.0;
    }
    let fill = (across / content.0).min(down / content.1);
    if vector { fill } else { fill.min(1.0) }
}

/// The next size from `scale`, larger or smaller. The fitted size and the own size stay within reach.
fn stepped(scale: f32, larger: bool, fitted: f32, bounds: (f32, f32)) -> f32 {
    let next = if larger { scale * STEP } else { scale / STEP };
    next.clamp(bounds.0.min(fitted), bounds.1.max(fitted).max(1.0))
}

/// A button of the bar under a picture.
/// The picture of one page, with what is found on it marked.
fn page_of(
    number: usize,
    (picture, natural): &(PathBuf, (f32, f32)),
    scale: f32,
    find: Option<&Find>,
    cx: &Context<Workbench>,
) -> Div {
    let (width, height) = (px(natural.0 * scale), px(natural.1 * scale));
    let found = find.into_iter().flat_map(|find| {
        let here = find.hits.iter().enumerate();
        here.filter(move |(_, hit)| hit.page == number)
            .flat_map(|(at, hit)| {
                let opacity = if at == find.at { 0.6 } else { 0.3 };
                let color = cx.theme().warning.opacity(opacity);
                hit.areas.iter().map(move |area| area.mark(scale, color))
            })
    });
    div()
        .relative()
        .flex_none()
        .w(width)
        .h(height)
        .child(img(picture.clone()).w(width).h(height))
        .children(found)
}

fn button(
    id: &'static str,
    icon: IconName,
    name: &'static str,
    (of, to): (ZoomOf, Option<f32>),
    enabled: bool,
    cx: &Context<Workbench>,
) -> Button {
    Button::new(id)
        .ghost()
        .xsmall()
        .icon(icon)
        .tooltip(name)
        .disabled(!enabled)
        .on_click(cx.listener(move |this, _, _, cx| this.zoom_to(of, to, cx)))
}

/// A place for `content` that scrolls, notes its size, and zooms under the wheel with control held.
fn stage(
    (id, of): (ElementId, ZoomOf),
    zoom: &Zoom,
    scale: f32,
    fitted: f32,
    bounds: (f32, f32),
    content: Div,
    cx: &Context<Workbench>,
) -> impl IntoElement + use<> {
    let room = zoom.room.clone();
    let view = cx.weak_entity();
    // What is larger than its place is moved by dragging it.
    let (grab, held, scroll) = (
        zoom.dragged.clone(),
        zoom.dragged.clone(),
        zoom.scroll.clone(),
    );
    let from = zoom.scroll.clone();
    let content = content.on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
        let turned = f32::from(event.delta.pixel_delta(window.line_height()).y);
        if event.modifiers.control && turned != 0.0 {
            let next = stepped(scale, turned > 0.0, fitted, bounds);
            this.zoom_to(of, Some(next), cx);
            cx.stop_propagation();
        }
    }));
    div()
        .flex_1()
        .min_h_0()
        .on_prepaint(move |drawn, window, cx| {
            let size = (f32::from(drawn.size.width), f32::from(drawn.size.height));
            if room.replace(size) != size {
                // Draw again with the size that fits.
                window.defer(cx, move |_, cx| {
                    let _ = view.update(cx, |_, cx| cx.notify());
                });
            }
        })
        .child(
            div()
                .id(id)
                .size_full()
                .overflow_scroll()
                .track_scroll(&zoom.scroll)
                .on_mouse_down(MouseButton::Left, move |event: &MouseDownEvent, _, _| {
                    grab.set(Some((event.position, from.offset())));
                })
                .on_mouse_move(move |event: &MouseMoveEvent, window, _| {
                    let dragged = event.pressed_button == Some(MouseButton::Left);
                    if let Some((at, offset)) = held.get().filter(|_| dragged) {
                        scroll.set_offset(offset + (event.position - at));
                        window.refresh();
                    }
                })
                .child(content),
        )
}

impl Workbench {
    fn zoom_to(&mut self, of: ZoomOf, scale: Option<f32>, cx: &mut Context<Self>) {
        let zoom = match of {
            ZoomOf::File => self.file_mut().map(|file| &mut file.zoom),
            ZoomOf::Lightbox => self
                .file_mut()
                .and_then(|file| file.lightbox.as_mut())
                .map(|lightbox| &mut lightbox.zoom),
            ZoomOf::Side(side) => self.diff.zooms.get_mut(side),
        };
        if let Some(zoom) = zoom {
            zoom.scale = scale;
        }
        cx.notify();
    }

    /// One picture with what it is: its name, its width and height, and its size.
    pub(in crate::workbench) fn picture_view(
        (id, of): (ElementId, ZoomOf),
        zoom: &Zoom,
        source: ImageSource,
        natural: (f32, f32),
        vector: bool,
        about: (String, u64),
        cx: &Context<Self>,
    ) -> AnyElement {
        let fitted = fit(natural, zoom.room.get(), vector);
        let scale = zoom.scale.unwrap_or(fitted);
        let (width, height) = (natural.0 * scale, natural.1 * scale);
        let room = zoom.room.get();
        let picture = div()
            .min_w(px(width.max(room.0)))
            .min_h(px(height.max(room.1)))
            .flex()
            .items_center()
            .justify_center()
            .child(img(source).flex_none().w(px(width)).h(px(height)));
        let smaller = stepped(scale, false, fitted, PICTURE);
        let larger = stepped(scale, true, fitted, PICTURE);
        let fit_name = tr("Fit to view");
        let bar = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_3()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(button(
                        "zoom-out",
                        IconName::ZoomOut,
                        tr("Zoom out"),
                        (of, Some(smaller)),
                        smaller < scale,
                        cx,
                    ))
                    .child(button(
                        "zoom-fit",
                        IconName::RotateCcw,
                        fit_name,
                        (of, None),
                        zoom.scale.is_some(),
                        cx,
                    ))
                    .child(button(
                        "zoom-in",
                        IconName::ZoomIn,
                        tr("Zoom in"),
                        (of, Some(larger)),
                        larger > scale,
                        cx,
                    ))
                    .child(
                        Button::new("zoom-actual")
                            .ghost()
                            .xsmall()
                            .label(format!("{:.0}%", scale * 100.0))
                            .tooltip(tr("Actual size"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.zoom_to(of, Some(1.0), cx);
                            })),
                    ),
            )
            .child(div().min_w_0().truncate().child(about.0))
            .child(format!("{:.0} x {:.0}", natural.0, natural.1))
            .child(size_text(about.1));
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(stage((id, of), zoom, scale, fitted, PICTURE, picture, cx))
            .child(bar)
            .into_any_element()
    }

    /// The pages of one side of a PDF that was changed.
    pub(in crate::workbench) fn side_pages(
        place: (ElementId, ZoomOf),
        zoom: &Zoom,
        pages: &[(PathBuf, (f32, f32))],
        cx: &Context<Self>,
    ) -> AnyElement {
        let about = (tr("PDF preview").to_owned(), None);
        Self::pages_view(place, zoom, None, pages, None, about, cx)
    }

    /// The pictures of the pages of a file, one under the other, fitted to the width.
    pub(super) fn pages_view(
        (id, of): (ElementId, ZoomOf),
        zoom: &Zoom,
        find: Option<&Find>,
        pages: &[(PathBuf, (f32, f32))],
        kind: Option<&'static str>,
        about: (String, Option<SharedString>),
        cx: &Context<Self>,
    ) -> AnyElement {
        let widths: Vec<f32> = pages.iter().map(|page| page.1.0).collect();
        let widest = widths.iter().copied().fold(0.0, f32::max);
        let room = zoom.room.get().0;
        let fitted = zoom.fitted_to_width(&widths);
        let scale = zoom.scale.unwrap_or(fitted);
        let column = div()
            .min_w(px((widest * scale).max(room)))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(find::BETWEEN))
            .children(
                pages
                    .iter()
                    .enumerate()
                    .map(|(number, page)| page_of(number, page, scale, find, cx)),
            )
            .children(about.1);
        let smaller = stepped(scale, false, fitted, PAGE);
        let larger = stepped(scale, true, fitted, PAGE);
        let bar = div()
            .flex()
            .items_center()
            .gap_3()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(button(
                        "zoom-out",
                        IconName::ZoomOut,
                        tr("Zoom out"),
                        (of, Some(smaller)),
                        smaller < scale,
                        cx,
                    ))
                    .child(button(
                        "zoom-fit",
                        IconName::RotateCcw,
                        tr("Fit to width"),
                        (of, None),
                        zoom.scale.is_some(),
                        cx,
                    ))
                    .child(button(
                        "zoom-in",
                        IconName::ZoomIn,
                        tr("Zoom in"),
                        (of, Some(larger)),
                        larger > scale,
                        cx,
                    )),
            )
            .children(kind.is_some().then(|| {
                Button::new("pdf-find")
                    .ghost()
                    .xsmall()
                    .icon(IconName::Search)
                    .tooltip(trf("Find in PDF ({})", &["Ctrl+F"]))
                    .on_click(cx.listener(|this, _, window, cx| this.open_pdf_find(window, cx)))
            }))
            .child(div().min_w_0().truncate().child(about.0))
            .children(kind);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(stage((id, of), zoom, scale, fitted, PAGE, column, cx))
                    .children(Self::pdf_find_bar(find, cx)),
            )
            .child(bar)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{PICTURE, dimensions, fit, size_text, stepped, svg_size};

    #[test]
    fn a_picture_is_fitted_and_only_a_vector_is_made_larger() {
        let room = (232.0, 132.0);
        assert!((fit((400.0, 100.0), room, false) - 0.5).abs() < 1e-6);
        assert!((fit((20.0, 10.0), room, false) - 1.0).abs() < 1e-6);
        assert!((fit((20.0, 10.0), room, true) - 10.0).abs() < 1e-6);
        assert!((stepped(1.0, true, 1.0, PICTURE) - 1.25).abs() < 1e-6);
        assert!((stepped(8.0, true, 1.0, PICTURE) - 8.0).abs() < 1e-6);
        // Fitted far below the smallest size, it can still be there.
        assert!((stepped(0.125, false, 0.1, PICTURE) - 0.1).abs() < 1e-6);
    }

    #[test]
    fn the_size_of_an_svg_is_read_from_its_first_tag() {
        let size = |tag: &str| svg_size(&format!("<?xml version=\"1.0\"?>\n<svg {tag}></svg>"));
        assert_eq!(size(r#"width="200" height='120px'"#), Some((200.0, 120.0)));
        assert_eq!(size(r#"viewBox="0 0 30,40""#), Some((30.0, 40.0)));
        assert_eq!(
            size(r#"width="60" viewBox="0 0 30 40""#),
            Some((60.0, 80.0))
        );
        assert_eq!(size(r#"width="100%" stroke-width="3""#), None);
    }

    #[test]
    fn sizes_are_said_as_orca_says_them() {
        assert_eq!(size_text(512), "512 B");
        assert_eq!(size_text(1536), "1.5 KB");
        assert_eq!(size_text(1_048_575), "1.0 MB");
    }

    #[test]
    fn what_is_no_picture_has_no_size() {
        assert_eq!(dimensions(std::path::Path::new("/nowhere.png")), None);
    }
}
