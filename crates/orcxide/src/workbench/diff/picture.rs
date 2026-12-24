// The two sides of a picture, their names and what a missing side says follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/editor/diff/large-files/ImageDiffViewer.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The diff of a picture: what it was and what it is, side by side or one over the other.

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use orcxide_core::{ChangedFile, Scope, Version, file_versions};

use crate::i18n::tr;
use crate::workbench::Workbench;
use crate::workbench::file_view::{is_image, size_text};

/// One side.
pub(super) enum Picture {
    Absent,
    TooLarge,
    Shown {
        image: Arc<Image>,
        /// The width, the height and the number of bytes.
        about: String,
    },
}

/// What the file was, and what it is.
pub(super) type Pictures = [Picture; 2];

fn format_of(path: &str) -> Option<ImageFormat> {
    let kind = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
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

/// Whether the file is shown as pictures: it is one, and not text, as an SVG may be, which has a diff of its lines.
pub(super) fn is_picture(file: &ChangedFile) -> bool {
    file.lines.is_none() && format_of(&file.path).is_some()
}

fn side(version: Version, format: ImageFormat) -> Picture {
    let bytes = match version {
        Version::Absent => return Picture::Absent,
        Version::TooLarge => return Picture::TooLarge,
        Version::Held(bytes) => bytes,
    };
    let size = size_text(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
    let dimensions = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .ok()
        .and_then(|reader| reader.into_dimensions().ok());
    let about = match dimensions {
        Some((width, height)) => format!("{width} x {height} · {size}"),
        None => size,
    };
    Picture::Shown {
        image: Arc::new(Image::from_bytes(format, bytes)),
        about,
    }
}

/// Read both sides of the picture at `path`; this takes a while.
pub(super) fn read(
    directory: &Path,
    scope: Scope,
    path: &str,
) -> Result<Pictures, orcxide_core::Error> {
    let [before, after] = file_versions(directory, scope, path)?;
    let format = format_of(path).unwrap_or(ImageFormat::Png);
    Ok([side(before, format), side(after, format)])
}

impl Workbench {
    pub(super) fn picture_diff(&self, pictures: &Pictures, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let pane = |id: &'static str, label: &'static str, picture: &Picture| {
            let note = |text: &'static str| {
                div()
                    .debug_selector(move || format!("{id}-none"))
                    .text_color(muted)
                    .child(tr(text))
                    .into_any_element()
            };
            let (shown, about) = match picture {
                Picture::Absent => (note("No preview"), None),
                Picture::TooLarge => (note("Too large to show"), None),
                Picture::Shown { image, about } => (
                    img(ImageSource::from(image.clone()))
                        .debug_selector(move || id.to_owned())
                        .size_full()
                        .object_fit(ObjectFit::ScaleDown)
                        .into_any_element(),
                    Some(about.clone()),
                ),
            };
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_xs().text_color(muted).child(tr(label)))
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
                .children(about.map(|about| div().text_xs().text_color(muted).child(about)))
        };
        let [before, after] = pictures;
        let panes = div().size_full().flex().gap_3();
        let panes = if self.side_by_side {
            panes
        } else {
            panes.flex_col()
        };
        panes
            .child(pane("picture-before", "Original", before))
            .child(pane("picture-after", "Modified", after))
    }
}
