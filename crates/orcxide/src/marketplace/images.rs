// Ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/shared/plugins/images/plugin-image-format.ts, plugin-image-fields.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The pictures of plugins: an icon, a cover and screenshots. They come from strangers, so their format, size and
//! animation are read from the header, and what does not fit is not shown, before any decoder sees it.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// As many screenshots as a plugin may have.
pub const SCREENSHOTS: usize = 6;
/// All the pictures of one plugin together.
pub const TOTAL: u64 = 8 * 1024 * 1024;
const SIDE: u32 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Icon,
    Cover,
    Screenshot,
}

impl Slot {
    /// The most bytes, the least width and height, and whether it is square.
    const fn rule(self) -> (u64, u32, u32, bool) {
        match self {
            Self::Icon => (256 * 1024, 128, 128, true),
            Self::Cover => (1024 * 1024, 800, 500, false),
            Self::Screenshot => (1536 * 1024, 1280, 800, false),
        }
    }

    pub const fn limit(self) -> u64 {
        self.rule().0
    }
}

/// A picture of a catalog: a file of its repository, pinned by its hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    /// From the root of the repository.
    pub path: String,
    /// What it shows.
    pub alt: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Images {
    pub icon: Option<Image>,
    pub cover: Option<Image>,
    pub screenshots: Vec<Image>,
}

impl Images {
    pub fn all(&self) -> impl Iterator<Item = (Slot, &Image)> {
        let icon = self.icon.iter().map(|image| (Slot::Icon, image));
        let cover = self.cover.iter().map(|image| (Slot::Cover, image));
        let screenshots = self.screenshots.iter().take(SCREENSHOTS);
        icon.chain(cover)
            .chain(screenshots.map(|image| (Slot::Screenshot, image)))
    }
}

/// A picture of a plugin that `plugin.toml` names, a file of the plugin.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageImage {
    pub path: String,
    pub alt: String,
    #[serde(default)]
    pub caption: Option<String>,
    /// Show it only with a light or a dark theme.
    #[serde(default)]
    pub theme: Option<crate::plugins::Mode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    Webp,
}

impl Format {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }
}

fn number(bytes: &[u8], at: usize, length: usize, little: bool) -> u32 {
    let Some(found) = bytes.get(at..at + length) else {
        return 0;
    };
    let join = |sum: u32, byte: &u8| (sum << 8) | u32::from(*byte);
    if little {
        found.iter().rev().fold(0, join)
    } else {
        found.iter().fold(0, join)
    }
}

fn png(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    // An animated PNG says so in an `acTL` chunk before the first data of the picture.
    let mut at = 8;
    while let Some(kind) = bytes.get(at + 4..at + 8) {
        match kind {
            b"acTL" => return None,
            b"IDAT" | b"IEND" => break,
            _ => {}
        }
        at = at.checked_add(12 + number(bytes, at, 4, false) as usize)?;
    }
    Some((number(bytes, 16, 4, false), number(bytes, 20, 4, false)))
}

fn jpeg(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    while at + 9 < bytes.len() {
        if bytes[at] != 0xff {
            return None;
        }
        // Any number of fill bytes may stand before the code of a marker.
        if bytes[at + 1] == 0xff {
            at += 1;
            continue;
        }
        let marker = bytes[at + 1];
        if (0xc0..=0xcf).contains(&marker) && ![0xc4, 0xc8, 0xcc].contains(&marker) {
            return Some((
                number(bytes, at + 7, 2, false),
                number(bytes, at + 5, 2, false),
            ));
        }
        at += 2 + number(bytes, at + 2, 2, false) as usize;
    }
    None
}

fn webp(bytes: &[u8]) -> Option<(u32, u32)> {
    match bytes.get(12..16)? {
        // The second bit of the flags says that it moves.
        b"VP8X" if bytes.get(20)? & 0x02 == 0 => Some((
            number(bytes, 24, 3, true) + 1,
            number(bytes, 27, 3, true) + 1,
        )),
        b"VP8 " => Some((
            number(bytes, 26, 2, true) & 0x3fff,
            number(bytes, 28, 2, true) & 0x3fff,
        )),
        b"VP8L" => {
            let bits = number(bytes, 21, 4, true);
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        _ => None,
    }
}

/// The format of a still picture that fits `slot`; nothing for anything else.
pub fn fits(slot: Slot, bytes: &[u8]) -> Option<Format> {
    let (format, size) = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        (Format::Png, png(bytes))
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        (Format::Jpeg, jpeg(bytes))
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        (Format::Webp, webp(bytes))
    } else {
        return None;
    };
    let (width, height) = size?;
    let (limit, least_width, least_height, square) = slot.rule();
    // An icon is a PNG or a WebP.
    let good = !(slot == Slot::Icon && format == Format::Jpeg)
        && bytes.len() as u64 <= limit
        && (least_width..=SIDE).contains(&width)
        && (least_height..=SIDE).contains(&height)
        && (!square || width == height);
    good.then_some(format)
}

/// The file of a picture of the plugin in `directory`, if it is one of its own and fits `slot`.
pub fn of_package(directory: &Path, image: &PackageImage, slot: Slot) -> Option<PathBuf> {
    let home = directory.canonicalize().ok()?;
    let file = home.join(&image.path).canonicalize().ok()?;
    let meta = file.metadata().ok()?;
    if !file.starts_with(&home) || !meta.is_file() || meta.len() > slot.limit() {
        return None;
    }
    fits(slot, &fs::read(&file).ok()?).map(|_| file)
}

#[cfg(test)]
pub mod tests {
    use super::{Format, Slot, fits};

    /// The header of a PNG of this size, which is all that is read.
    pub fn header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
        bytes.extend(b"\0\0\0\0IEND\0\0\0\0");
        bytes
    }

    #[test]
    fn only_a_still_picture_of_the_right_size_is_taken() {
        assert_eq!(fits(Slot::Icon, &header(128, 128)), Some(Format::Png));
        assert_eq!(fits(Slot::Icon, &header(128, 256)), None);
        assert_eq!(fits(Slot::Icon, &header(64, 64)), None);
        assert_eq!(fits(Slot::Cover, &header(800, 500)), Some(Format::Png));
        assert_eq!(fits(Slot::Screenshot, &header(800, 500)), None);
        assert_eq!(fits(Slot::Cover, &header(8000, 500)), None);
        assert_eq!(fits(Slot::Cover, b"<svg/>"), None);
        let mut moving = header(800, 500);
        moving.truncate(33);
        moving.extend(b"\0\0\0\0acTL\0\0\0\0");
        assert_eq!(fits(Slot::Cover, &moving), None);
        let jpeg = [
            0xff, 0xd8, 0xff, 0xc0, 0, 11, 8, 0x01, 0xf4, 0x03, 0x20, 1, 1, 0x11, 0,
        ];
        assert_eq!(fits(Slot::Cover, &jpeg), Some(Format::Jpeg));
        assert_eq!(fits(Slot::Icon, &jpeg), None);
    }
}
