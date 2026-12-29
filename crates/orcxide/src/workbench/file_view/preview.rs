// Which files have a second view beside their source, what it is called and which of the two a file opens in follow
// Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/editor/view-mode/markdown-preview-controls.ts
//   src/renderer/src/components/editor/view-mode/EditorViewToggle.tsx
//   src/shared/editor/markdown/markdown-default-view-mode.ts
//   src/renderer/src/components/editor/markdown-preview/links/markdown-preview-local-images.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The view of a file other than its source.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use gpui_kit::{Image, ImageFormat, ImageSource, SharedUri};

use super::language;
use crate::i18n::tr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Preview {
    Markdown,
    Mermaid,
    Notebook,
    /// Values that this character separates.
    Table(char),
    Svg,
    Html,
}

impl Preview {
    pub(super) fn of(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy().to_lowercase();
        let extension = path.extension();
        if extension.is_some_and(|extension| extension.eq_ignore_ascii_case("svg")) {
            return Some(Self::Svg);
        }
        match language::detect(&name, "") {
            "markdown" => Some(Self::Markdown),
            "mermaid" => Some(Self::Mermaid),
            "notebook" => Some(Self::Notebook),
            "csv" => Some(Self::Table(',')),
            "tsv" => Some(Self::Table('\t')),
            "html" => Some(Self::Html),
            _ => None,
        }
    }

    /// What the choice of this view is called.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Notebook => tr("Notebook"),
            Self::Table(_) => tr("Table"),
            Self::Markdown | Self::Mermaid | Self::Svg | Self::Html => tr("Preview"),
        }
    }

    /// Whether a file opens in this view. A page of HTML is source first.
    pub(super) const fn first(self) -> bool {
        !matches!(self, Self::Html)
    }
}

/// The file that a picture of a document in `directory` names, when it is not on the network.
pub(super) fn named_file(directory: &Path, url: &str) -> Option<PathBuf> {
    let path = url.strip_prefix("file://").unwrap_or(url);
    if path.contains("://") || path.starts_with("data:") {
        return None;
    }
    let path = path.split(['?', '#']).next().unwrap_or_default();
    Some(directory.join(unescaped(path)))
}

/// `%20` and the like as the bytes they stand for.
pub(super) fn unescaped(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        let hex = (byte == b'%')
            .then(|| after.get(..2))
            .flatten()
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        bytes.push(hex.unwrap_or(byte));
        rest = if hex.is_some() { &after[2..] } else { after };
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The picture that a `data:` address holds.
pub(in crate::workbench) fn held(url: &str) -> Option<Image> {
    let (kind, data) = url.strip_prefix("data:")?.split_once(";base64,")?;
    let format = ImageFormat::from_mime_type(kind)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    Some(Image::from_bytes(format, bytes))
}

/// Where the picture `uri` of a document in `directory` comes from.
pub(super) fn picture(directory: &Path, uri: &SharedUri) -> ImageSource {
    named_file(directory, uri)
        .map(ImageSource::from)
        .or_else(|| held(uri).map(|image| ImageSource::from(Arc::new(image))))
        .unwrap_or_else(|| ImageSource::from(uri.clone()))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{Preview, held, named_file};

    #[test]
    fn the_pictures_of_a_document_are_looked_for_beside_it() {
        let named = |url| named_file(Path::new("/doc"), url);
        assert_eq!(named("a%20b.png?x#y"), Some(PathBuf::from("/doc/a b.png")));
        assert_eq!(named("/abs/a.png"), Some(PathBuf::from("/abs/a.png")));
        assert_eq!(named("https://example.com/a.png"), None);
        assert_eq!(named("data:image/png;base64,AA=="), None);
        assert_eq!(named("100%.png"), Some(PathBuf::from("/doc/100%.png")));
        assert!(held("data:image/png;base64,AA==").is_some());
        assert!(held("data:text/plain;base64,AA==").is_none());
    }

    #[test]
    fn the_views_of_a_file_are_those_of_orca() {
        for (file, name) in [
            ("a.md", Some("Preview")),
            ("a.MDX", Some("Preview")),
            ("a.svg", Some("Preview")),
            ("a.mmd", Some("Preview")),
            ("a.html", Some("Preview")),
            ("a.csv", Some("Table")),
            ("a.tsv", Some("Table")),
            ("a.ipynb", Some("Notebook")),
            ("a.qmd", None),
            ("a.rs", None),
        ] {
            let view = Preview::of(Path::new(file));
            assert_eq!(view.map(Preview::name), name, "{file}");
        }
        assert!(Preview::of(Path::new("a.md")).is_some_and(Preview::first));
        assert!(!Preview::of(Path::new("a.html")).is_some_and(Preview::first));
    }
}
