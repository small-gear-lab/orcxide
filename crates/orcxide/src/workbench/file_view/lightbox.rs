// A picture of a preview shown large is ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/editor/document-images/PanZoomImageDialog.tsx
//   src/renderer/src/components/editor/document-images/PanZoomImageSurface.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A picture of the preview of Markdown, over the preview, where it is zoomed and dragged about.

use std::path::Path;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use markdown::mdast::Node;

use super::carousel::Gallery;
use super::diagrams;
use super::viewer::{self, Zoom, ZoomOf};
use super::{FileView, preview, reading};
use crate::i18n::tr;
use crate::layout::Id;
use crate::workbench::Workbench;

/// The size a picture is taken to have where it is not known before it has come.
const UNKNOWN: (f32, f32) = (800.0, 600.0);

pub(super) struct Lightbox {
    source: ImageSource,
    natural: (f32, f32),
    vector: bool,
    title: String,
    bytes: u64,
    /// What "Copy" puts on the clipboard; `None` where the picture cannot be read here.
    png: Option<Arc<Vec<u8>>>,
    pub(super) zoom: Zoom,
    /// The slides it is one of, when it is of a carousel.
    gallery: Option<Gallery>,
}

/// The address and the alternative text of the picture that starts at `at` in `text`, unless it is a link, which
/// a press follows instead.
fn picture_at(text: &str, at: usize) -> Option<(String, String)> {
    fn find(node: &Node, at: usize, linked: bool) -> Option<(&Node, bool)> {
        let here = node
            .position()
            .is_some_and(|p| p.start.offset <= at && at < p.end.offset);
        if here
            && matches!(
                node,
                Node::Image(_) | Node::ImageReference(_) | Node::Html(_)
            )
        {
            return Some((node, linked));
        }
        let linked = linked || matches!(node, Node::Link(_) | Node::LinkReference(_));
        node.children()?
            .iter()
            .find_map(|child| find(child, at, linked))
    }
    fn defined<'a>(node: &'a Node, name: &str) -> Option<&'a str> {
        match node {
            Node::Definition(definition) if definition.identifier == name => Some(&definition.url),
            _ => node
                .children()?
                .iter()
                .find_map(|child| defined(child, name)),
        }
    }
    let tree = reading::parse(text)?;
    let (node, linked) = find(&tree, at, false)?;
    if linked {
        return None;
    }
    match node {
        Node::Image(image) => Some((image.url.clone(), image.alt.clone())),
        Node::ImageReference(image) => {
            defined(&tree, &image.identifier).map(|url| (url.to_owned(), image.alt.clone()))
        }
        // A tag: what it names is inside it.
        Node::Html(html) => {
            let rest = &html.value[at.checked_sub(html.position.as_ref()?.start.offset)?..];
            let tag = rest.strip_prefix("<img")?.split('>').next()?;
            let src = viewer::attribute(tag, "src")?;
            Some((
                src.to_owned(),
                viewer::attribute(tag, "alt").unwrap_or_default().to_owned(),
            ))
        }
        _ => None,
    }
}

/// The picture `url` of a document in `directory`, ready to be shown large.
fn of(directory: &Path, url: &str, alt: &str) -> Lightbox {
    let source = preview::picture(directory, &url.to_owned().into());
    let read = preview::named_file(directory, url)
        .and_then(|file| std::fs::read(file).ok())
        .or_else(|| preview::held(url).map(|image| image.bytes));
    let vector = url.to_lowercase().contains(".svg") || url.starts_with("data:image/svg");
    let title = if alt.trim().is_empty() {
        tr("Image")
    } else {
        alt.trim()
    };
    shown(source, read, vector, title.to_owned())
}

/// A picture from `source`, of which `read` are the bytes where they are at hand.
fn shown(source: ImageSource, read: Option<Vec<u8>>, vector: bool, title: String) -> Lightbox {
    let natural = read.as_ref().and_then(|bytes| {
        if vector {
            viewer::svg_size(&String::from_utf8_lossy(bytes))
        } else {
            viewer::dimensions_of(bytes)
        }
    });
    let png = read.as_ref().filter(|_| !vector).and_then(|bytes| {
        let picture = image::load_from_memory(bytes).ok()?;
        let mut png = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut png, image::ImageFormat::Png).ok()?;
        Some(Arc::new(png.into_inner()))
    });
    Lightbox {
        source,
        natural: natural.unwrap_or(UNKNOWN),
        vector,
        title,
        bytes: read.map_or(0, |bytes| u64::try_from(bytes.len()).unwrap_or(u64::MAX)),
        png,
        zoom: Zoom::default(),
        gallery: None,
    }
}

/// The slide that a carousel shows, large.
fn of_slide(gallery: Gallery) -> Lightbox {
    let slide = gallery.slides.get(gallery.at());
    let (src, caption) = slide.map_or(("", ""), |slide| (&slide.src, slide.caption()));
    of(&gallery.directory, src, caption).among(gallery)
}

impl Lightbox {
    fn among(mut self, gallery: Gallery) -> Self {
        self.gallery = Some(gallery);
        self
    }
}

impl Workbench {
    pub(super) fn show_slides(
        &mut self,
        id: Id,
        gallery: Gallery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        file.lightbox = Some(Box::new(of_slide(gallery)));
        self.overlay_focus.focus(window, cx);
        cx.notify();
    }

    /// Show large the slide `by` further on, if the picture that is large is one of a carousel.
    pub(super) fn step_preview_picture(
        &mut self,
        id: Id,
        by: isize,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return false;
        };
        let gallery = file
            .lightbox
            .as_ref()
            .and_then(|shown| shown.gallery.clone())
            .filter(|gallery| gallery.slides.len() > 1);
        let Some(gallery) = gallery else {
            return false;
        };
        gallery.step(by);
        file.lightbox = Some(Box::new(of_slide(gallery)));
        cx.notify();
        true
    }

    /// Show large the picture of the preview that was pressed at `point`, if one was.
    pub(super) fn show_picture_at(
        &mut self,
        id: Id,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        let Some(reading) = &file.reading else {
            return;
        };
        let Some(at) = reading
            .state
            .read(cx)
            .source_offset_for_point(point)
            .and_then(|hit| hit.atom())
        else {
            return;
        };
        let Some((url, alt)) = picture_at(&reading.shown.text, at.start) else {
            return;
        };
        let directory = file.path.parent().map_or_default(Path::to_path_buf);
        file.lightbox = Some(Box::new(of(&directory, &url, &alt)));
        // Escape closes it.
        self.overlay_focus.focus(window, cx);
        cx.notify();
    }

    /// Show large one of the pictures that a diagram file was drawn as.
    pub(super) fn show_diagram(
        &mut self,
        id: Id,
        picture: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        let read = std::fs::read(picture).ok();
        let vector = picture.extension().is_some_and(|ext| ext == "svg");
        let title = tr("Diagram").to_owned();
        file.lightbox = Some(Box::new(shown(
            picture.to_path_buf().into(),
            read,
            vector,
            title,
        )));
        self.overlay_focus.focus(window, cx);
        cx.notify();
    }

    /// Show large a diagram of the preview of Markdown.
    pub(super) fn show_drawn_diagram(
        &mut self,
        id: Id,
        picture: &diagrams::Picture,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.iter_mut().find(|file| file.id == id) else {
            return;
        };
        let source = ImageSource::Image(picture.image.clone());
        let read = Some(picture.image.bytes.clone());
        let title = tr("Diagram").to_owned();
        file.lightbox = Some(Box::new(shown(source, read, false, title)));
        self.overlay_focus.focus(window, cx);
        cx.notify();
    }

    /// The keys of a picture that is large: the arrows step through a carousel and Escape closes it.
    pub(super) fn preview_picture_key(
        &mut self,
        id: Id,
        stroke: &Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        match stroke.key.as_str() {
            "left" => self.step_preview_picture(id, -1, cx),
            "right" => self.step_preview_picture(id, 1, cx),
            "escape" => self.close_preview_picture(id, cx),
            _ => false,
        }
    }

    pub(super) fn close_preview_picture(&mut self, id: Id, cx: &mut Context<Self>) -> bool {
        let closed = self
            .files
            .iter_mut()
            .find(|file| file.id == id)
            .is_some_and(|file| file.lightbox.take().is_some());
        if closed {
            cx.notify();
        }
        closed
    }

    pub(super) fn lightbox(file: &FileView, cx: &Context<Self>) -> Option<Div> {
        let shown = file.lightbox.as_ref()?;
        let id = file.id;
        let copy = shown.png.clone().map(|png| {
            Button::new("picture-copy")
                .debug_selector(|| "picture-copy".to_owned())
                .ghost()
                .xsmall()
                .icon(IconName::Copy)
                .tooltip(tr("Copy"))
                .on_click(move |_, _, cx| {
                    let image = Image::from_bytes(ImageFormat::Png, png.to_vec());
                    cx.write_to_clipboard(ClipboardItem::new_image(&image));
                })
        });
        let bar = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(shown.title.clone()),
            )
            .children(shown.gallery.as_ref().and_then(|gallery| {
                let count = gallery.slides.len();
                let step = |name: &'static str, icon, label: &'static str, by: isize| {
                    Button::new(name)
                        .debug_selector(move || name.to_owned())
                        .ghost()
                        .xsmall()
                        .icon(icon)
                        .tooltip(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.step_preview_picture(id, by, cx);
                        }))
                };
                (count > 1).then(|| {
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(step(
                            "picture-previous",
                            IconName::ChevronLeft,
                            tr("Previous image"),
                            -1,
                        ))
                        .child(format!("{} / {count}", gallery.at() + 1))
                        .child(step(
                            "picture-next",
                            IconName::ChevronRight,
                            tr("Next image"),
                            1,
                        ))
                })
            }))
            .children(copy)
            .child(
                Button::new("picture-close")
                    .debug_selector(|| "picture-close".to_owned())
                    .ghost()
                    .xsmall()
                    .icon(IconName::Close)
                    .tooltip(tr("Close"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.close_preview_picture(id, cx);
                    })),
            );
        let picture = Self::picture_view(
            (("lightbox", id).into(), ZoomOf::Lightbox),
            &shown.zoom,
            shown.source.clone(),
            shown.natural,
            shown.vector,
            (shown.title.clone(), shown.bytes),
            cx,
        );
        Some(
            div()
                .debug_selector(|| "lightbox".to_owned())
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .bg(cx.theme().background)
                .child(bar)
                .child(div().flex_1().min_h_0().child(picture)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::picture_at;

    #[test]
    fn the_picture_that_was_pressed_is_found_unless_it_is_a_link() {
        let at = |text: &str, part: &str| picture_at(text, text.find(part).expect("part"));
        let named = |url: &str, alt: &str| Some((url.to_owned(), alt.to_owned()));
        assert_eq!(at("a ![b](c.png) d", "![b]"), named("c.png", "b"));
        assert_eq!(at("![b][r]\n\n[r]: c.png\n", "![b]"), named("c.png", "b"));
        assert_eq!(
            at("<img src=\"c.png\" alt=\"b\">\n", "<img"),
            named("c.png", "b")
        );
        assert_eq!(at("[![b](c.png)](https://x)", "![b]"), None);
        assert_eq!(at("plain", "plain"), None);
    }
}
