// The two sides of a picture, their names and what a missing side says follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/editor/diff/large-files/ImageDiffViewer.tsx
//   src/renderer/src/components/editor/document-images/ImageViewer.tsx
//   src/renderer/src/components/editor/diff/sections/DiffSectionBody.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The diff of a picture or a PDF: what it was and what it is, side by side or one over the other, each zoomed on
//! its own; and both of them among the diffs of all files.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, StyledExt as _};
use gpui_kit::*;
use orcxide_core::{ChangedFile, Scope, Version, file_versions};

use crate::i18n::tr;
use crate::pages::{self, What};
use crate::workbench::Workbench;
use crate::workbench::file_view::{ZoomOf, is_image, svg_size};

/// The pictures among the diffs of all files are read until they hold this many bytes together.
const ALL_BYTES: u64 = 64 * 1024 * 1024;
/// How tall the pictures of one file are among the diffs of all.
const AMONG: f32 = 320.0;
/// The most PDFs whose pages are kept.
const KEPT: usize = 64;

/// The places and sizes of the pictures of the pages of a PDF.
pub(in crate::workbench) type PageSizes = [(PathBuf, (f32, f32))];

/// A PDF with the places of the pictures of its pages, which are made as they come into view.
#[derive(Debug, PartialEq)]
pub(super) struct Pdf {
    /// A copy of the side that was read.
    source: PathBuf,
    /// Where the pictures go.
    into: PathBuf,
    /// Their places and sizes.
    pages: Vec<(PathBuf, (f32, f32))>,
}

/// One side.
pub(super) enum Picture {
    Absent,
    TooLarge,
    Image {
        image: Arc<Image>,
        /// The width and height, when they could be read.
        natural: Option<(f32, f32)>,
        bytes: u64,
    },
    /// Of a PDF.
    Pages(Pdf),
    /// Why it cannot be shown.
    Failed(SharedString),
}

/// What a file was, and what it is.
pub(super) struct Pictures {
    pub(super) path: String,
    sides: [Picture; 2],
}

/// The pictures of the files among the diffs of all, by their paths.
pub(super) type Among = HashMap<String, Pictures>;

fn kind(path: &str) -> String {
    Path::new(path)
        .extension()
        .map_or_default(|kind| kind.to_string_lossy().to_ascii_lowercase())
}

fn format_of(path: &str) -> Option<ImageFormat> {
    let kind = kind(path);
    if !is_image(&kind) {
        return None;
    }
    Some(match kind.as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" | "jfif" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        "bmp" => ImageFormat::Bmp,
        "ico" => ImageFormat::Ico,
        "svg" => ImageFormat::Svg,
        _ => return None,
    })
}

/// Whether the file is shown as pictures: it is one or a PDF, and not text, as an SVG may be, which has a diff of its
/// lines.
pub(super) fn is_picture(file: &ChangedFile) -> bool {
    file.lines.is_none() && (format_of(&file.path).is_some() || kind(&file.path) == "pdf")
}

/// The PDF that `bytes` are, kept under `base` with the picture of its first page, which stands for it among the
/// diffs of all files. What was made before is taken. `info` says how large the pages are and `draw` draws one.
fn pdf_pages(info: &OsStr, draw: &OsStr, base: &Path, bytes: &[u8]) -> Result<Pdf, String> {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    let directory = base.join(format!("{:016x}", hasher.finish()));
    let source = directory.join("source.pdf");
    let failed = |error: std::io::Error| error.to_string();
    if !source.is_file() {
        let kept = fs::read_dir(base).map(|kept| kept.flatten().collect::<Vec<_>>());
        if let Ok(kept) = kept
            && kept.len() >= KEPT
        {
            for one in kept {
                let _ = fs::remove_dir_all(one.path());
            }
        }
        fs::create_dir_all(&directory).map_err(failed)?;
        // It is there only when it is whole.
        let part = directory.join(format!("source.{}.part", std::process::id()));
        fs::write(&part, bytes).map_err(failed)?;
        fs::rename(&part, &source).map_err(failed)?;
    }
    let sizes = pages::pdf_sizes(info, &source)?;
    if !sizes.is_empty() && !pages::page_file(&directory, 0).is_file() {
        pages::render_page(draw, &source, &directory, 0)?;
    }
    let pages = sizes
        .into_iter()
        .enumerate()
        .map(|(number, (width, height))| {
            // A point is 1/72 of an inch, and a pixel of the screen 1/96.
            let size = (width * 96.0 / 72.0, height * 96.0 / 72.0);
            (pages::page_file(&directory, number), size)
        })
        .collect();
    Ok(Pdf {
        source,
        into: directory,
        pages,
    })
}

fn side(version: Version, path: &str) -> Picture {
    let bytes = match version {
        Version::Absent => return Picture::Absent,
        Version::TooLarge => return Picture::TooLarge,
        Version::Held(bytes) => bytes,
    };
    let Some(format) = format_of(path) else {
        let pdf = orcxide_protocol::runtime_directory().map(|runtime| {
            let base = runtime.path().join("diff-pages");
            let draw = What::Pdf.program();
            pdf_pages("pdfinfo".as_ref(), draw.as_ref(), &base, &bytes)
        });
        return match pdf {
            Some(Ok(pdf)) if !pdf.pages.is_empty() => Picture::Pages(pdf),
            Some(Err(why)) => Picture::Failed(why.into()),
            _ => Picture::Failed(tr("Failed to load PDF preview").into()),
        };
    };
    let natural = if format == ImageFormat::Svg {
        svg_size(&String::from_utf8_lossy(&bytes))
    } else {
        image::ImageReader::new(Cursor::new(&bytes))
            .with_guessed_format()
            .ok()
            .and_then(|reader| reader.into_dimensions().ok())
            .map(|(width, height)| {
                let length = |side: u32| f32::from(u16::try_from(side).unwrap_or(u16::MAX));
                (length(width), length(height))
            })
    };
    Picture::Image {
        natural,
        bytes: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        image: Arc::new(Image::from_bytes(format, bytes)),
    }
}

/// Read both sides of the picture at `path`; this takes a while.
pub(super) fn read(
    directory: &Path,
    scope: Scope,
    path: &str,
) -> Result<Pictures, orcxide_core::Error> {
    let [before, after] = file_versions(directory, scope, path)?;
    Ok(Pictures {
        path: path.to_owned(),
        sides: [side(before, path), side(after, path)],
    })
}

/// The pictures among `files`, as far as they may take memory together; this takes a while.
pub(super) fn read_among(
    directory: &Path,
    scope: Scope,
    files: &[ChangedFile],
) -> Result<Among, orcxide_core::Error> {
    let mut among = Among::new();
    let mut held = 0;
    for file in files.iter().filter(|file| is_picture(file)) {
        if held >= ALL_BYTES {
            break;
        }
        let pictures = read(directory, scope, &file.path)?;
        for side in &pictures.sides {
            if let Picture::Image { bytes, .. } = side {
                held += bytes;
            }
        }
        among.insert(file.path.clone(), pictures);
    }
    Ok(among)
}

const SIDES: [(&str, &str); 2] = [
    ("picture-before", "Original"),
    ("picture-after", "Modified"),
];

/// What is said in the place of a side that has nothing to show.
fn note(id: &'static str, text: SharedString, cx: &App) -> AnyElement {
    div()
        .debug_selector(move || format!("{id}-none"))
        .p_2()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}

/// One side under its name.
fn framed(label: &'static str, shown: AnyElement, cx: &App) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(tr(label)),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .rounded_md()
                .bg(cx.theme().muted)
                .child(shown),
        )
}

/// Both sides of a file among the diffs of all, which are zoomed where the file is shown alone.
pub(super) fn among(
    pictures: &Rc<Among>,
    path: &str,
    side_by_side: bool,
    workbench: &WeakEntity<Workbench>,
    cx: &App,
) -> Option<AnyElement> {
    let found = pictures.get(path)?;
    let [before, after] = [0, 1].map(|number| {
        let (id, label) = SIDES[number];
        let shown = match &found.sides[number] {
            Picture::Absent => note(id, tr("No preview").into(), cx),
            Picture::TooLarge => note(id, tr("Too large to show").into(), cx),
            Picture::Failed(why) => note(id, why.clone(), cx),
            Picture::Image { image, .. } => img(ImageSource::from(image.clone()))
                .debug_selector(move || format!("among-{id}"))
                .size_full()
                .object_fit(ObjectFit::ScaleDown)
                .into_any_element(),
            // The first page stands for the document.
            Picture::Pages(pdf) => pdf.pages.first().map_or_else(
                || note(id, tr("No preview").into(), cx),
                |(page, _)| {
                    img(page.clone())
                        .size_full()
                        .object_fit(ObjectFit::ScaleDown)
                        .into_any_element()
                },
            ),
        };
        framed(label, shown, cx).h(px(AMONG))
    });
    let panes = div().w_full().flex().gap_3();
    let panes = if side_by_side {
        panes
    } else {
        panes.flex_col()
    };
    let (workbench, path) = (workbench.clone(), found.path.clone());
    let expand = Button::new(SharedString::from(format!("expand-{path}")))
        .ghost()
        .xsmall()
        .label(tr("Expand image"))
        .on_click(move |_, window, cx| {
            let path = path.clone();
            let _ = workbench.update(cx, |this, cx| this.show_file(path, window, cx));
        });
    Some(
        div()
            .debug_selector(|| "among-pictures".to_owned())
            .w_full()
            .p_2()
            .flex()
            .flex_col()
            .gap_1()
            .items_end()
            .child(expand)
            .child(panes.child(before).child(after))
            .into_any_element(),
    )
}

impl Workbench {
    pub(super) fn picture_diff(&self, pictures: &Pictures, cx: &Context<Self>) -> Div {
        let name = pictures.path.rsplit('/').next().unwrap_or_default();
        let [before, after] = [0, 1].map(|number| {
            let (id, label) = SIDES[number];
            let of = ZoomOf::Side(number);
            let zoom = &self.diff.zooms[number];
            let shown = match &pictures.sides[number] {
                Picture::Absent => note(id, tr("No preview").into(), cx),
                Picture::TooLarge => note(id, tr("Too large to show").into(), cx),
                Picture::Failed(why) => note(id, why.clone(), cx),
                Picture::Image {
                    image,
                    natural,
                    bytes,
                } => {
                    let source = ImageSource::from(image.clone());
                    let view = natural.map_or_else(
                        || {
                            img(ImageSource::from(image.clone()))
                                .size_full()
                                .object_fit(ObjectFit::ScaleDown)
                                .into_any_element()
                        },
                        |natural| {
                            let vector = image.format == ImageFormat::Svg;
                            let about = (name.to_owned(), *bytes);
                            let place = (("diff-picture", number).into(), of);
                            Self::picture_view(place, zoom, source, natural, vector, about, cx)
                        },
                    );
                    div()
                        .debug_selector(move || id.to_owned())
                        .size_full()
                        .child(view)
                        .into_any_element()
                }
                Picture::Pages(pdf) => div()
                    .debug_selector(move || id.to_owned())
                    .size_full()
                    .capture_any_mouse_down(cx.listener(move |this, _, _, _| {
                        this.diff.find_side = number;
                    }))
                    .child(Self::side_pages(
                        (("diff-pdf", number).into(), of),
                        zoom,
                        &pdf.pages,
                        self.diff.finds[number].as_ref(),
                        cx,
                    ))
                    .into_any_element(),
            };
            // Each side has buttons of its own.
            div()
                .id(("picture-side", number))
                .flex_1()
                .min_w_0()
                .min_h_0()
                .v_flex()
                .child(framed(label, shown, cx))
        });
        let panes = div().size_full().flex().gap_3();
        let panes = if self.side_by_side {
            panes
        } else {
            panes.flex_col()
        };
        panes.child(before).child(after)
    }

    /// Search the PDF of the side that was pressed last, or else of the one that is a PDF.
    pub(super) fn find_in_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pressed = self.diff.find_side;
        let side = if self.side_pdf(pressed).is_some() {
            pressed
        } else {
            1 - pressed
        };
        self.open_pdf_find(ZoomOf::Side(side), window, cx);
    }

    /// The copy and the pages of a side of the diff that is shown, when it is a PDF.
    pub(in crate::workbench) fn side_pdf(&self, side: usize) -> Option<(&Path, &PageSizes)> {
        match self.diff.pictures.as_ref()?.sides.get(side)? {
            Picture::Pages(pdf) => Some((&pdf.source, &pdf.pages)),
            _ => None,
        }
    }

    /// Show `pictures` in place of the diff. A side that did not change keeps its size, its place and its search.
    pub(super) fn show_pictures(&mut self, pictures: Option<Pictures>) {
        // Another file starts fitted to its place.
        let path = |pictures: &Option<Pictures>| pictures.as_ref().map(|p| p.path.clone());
        if path(&self.diff.pictures) != path(&pictures) {
            self.diff.zooms = Default::default();
            self.diff.finds = Default::default();
            self.diff.find_side = 0;
        }
        for side in 0..2 {
            let held = |pictures: &Option<Pictures>| match pictures.as_ref().map(|p| &p.sides[side])
            {
                Some(Picture::Pages(pdf)) => Some((pdf.source.clone(), pdf.into.clone())),
                _ => None,
            };
            let now = held(&pictures);
            let new =
                held(&self.diff.pictures) != now || self.diff.zooms[side].lazy.borrow().is_idle();
            if let Some((source, into)) = now.filter(|_| new) {
                (self.diff.zooms[side].lazy.borrow_mut()).take_from(source, into);
                self.diff.finds[side] = None;
            }
        }
        self.diff.pictures = pictures;
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::pdf_pages;

    #[test]
    fn only_the_first_page_of_a_pdf_is_made_before_it_is_seen() {
        let base = std::env::temp_dir().join(format!("orcxide-diff-pages-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).expect("directory");
        // Stand in for pdfinfo, which tells of two pages, and pdftoppm, which says how often it was run.
        let info = base.join("pdfinfo");
        crate::stand_in::write(
            &info,
            "#!/bin/sh\necho 'Page    1 size: 72 x 144 pts'\necho 'Page    2 size: 72 x 72 pts'\n",
        );
        let draw = base.join("pdftoppm");
        let script = format!(
            "#!/bin/sh\nfor a; do last=$a; done\necho >> {}\n: > \"$last.png\"\n",
            base.join("runs").display()
        );
        crate::stand_in::write(&draw, &script);
        let kept = base.join("made");
        let pdf = pdf_pages(info.as_os_str(), draw.as_os_str(), &kept, b"%PDF one").expect("pdf");
        let again = pdf_pages(info.as_os_str(), draw.as_os_str(), &kept, b"%PDF one").expect("pdf");
        assert_eq!(pdf, again);
        assert_eq!(fs::read(&pdf.source).expect("source"), b"%PDF one");
        assert_eq!(pdf.pages.len(), 2);
        assert!(pdf.pages[0].0.is_file() && !pdf.pages[1].0.exists());
        assert_eq!(fs::read(base.join("runs")).expect("runs"), b"\n");
        let _ = fs::remove_dir_all(&base);
    }
}
