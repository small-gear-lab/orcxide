// Where a pasted picture is saved, what its file is named and how large it may be are ported from Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/main/window/clipboard/clipboard-image-temp-file.ts
//   src/main/native-chat/paste-files/native-chat-paste-files.ts
//   src/shared/native-chat/input/composer/native-chat-paste-folder.ts
//   src/shared/clipboard/clipboard-image.ts
//   src/shared/agent-session/agent-session-attachments.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The files that pasted pictures are saved in. None of them is removed here: a message that was sent, a document or
//! a program may still name one.

use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::{App, Global, Image, ImageFormat};

use crate::i18n::tr;

/// The largest picture that is saved.
pub const MAX_BYTES: usize = 18 * 1024 * 1024;

/// The folder of the pictures pasted into chats, which stay over restarts.
struct ChatFolder(PathBuf);

impl Global for ChatFolder {}

/// Keep the pictures of chats beside the list of projects, in the data of the user.
pub fn keep_chat_pictures_beside(registry: &Path, cx: &mut App) {
    cx.set_global(ChatFolder(registry.with_file_name("native-chat-pastes")));
}

pub fn chat_folder(cx: &App) -> Option<PathBuf> {
    cx.try_global::<ChatFolder>().map(|folder| folder.0.clone())
}

/// A name no other picture has. Nothing in it needs to be quoted or encoded.
fn name(format: ImageFormat) -> String {
    static SAVED: AtomicU32 = AtomicU32::new(0);
    let extension = match format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Webp => "webp",
        ImageFormat::Gif => "gif",
        ImageFormat::Svg => "svg",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Tiff => "tiff",
        ImageFormat::Ico => "ico",
        ImageFormat::Pnm => "pnm",
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    format!(
        "orcxide-paste-{now}-{}-{}.{extension}",
        std::process::id(),
        SAVED.fetch_add(1, Ordering::Relaxed)
    )
}

/// A TIFF picture as a JPEG one, which the agents read; nothing for bytes that are none.
pub fn jpeg_of_tiff(bytes: &[u8]) -> Option<Vec<u8>> {
    let picture = image::load_from_memory_with_format(bytes, image::ImageFormat::Tiff).ok()?;
    let mut jpeg = io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(picture.to_rgb8())
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .ok()?;
    Some(jpeg.into_inner())
}

/// Save the picture in a new file of `directory`, which is made when it is missing. A file that is private is read by
/// its owner only; the others are as any file the user writes.
pub fn save(directory: &Path, picture: &Image, private: bool) -> io::Result<PathBuf> {
    if picture.bytes.len() > MAX_BYTES {
        return Err(io::Error::other(tr("Clipboard image is too large")));
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    let path = directory.join(name(picture.format));
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(if private { 0o600 } else { 0o666 })
        .open(&path)?
        .write_all(&picture.bytes)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_tiff_picture_becomes_a_jpeg_one() {
        let mut tiff = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(2, 2)
            .write_to(&mut tiff, image::ImageFormat::Tiff)
            .expect("encoded");
        let jpeg = super::jpeg_of_tiff(tiff.get_ref()).expect("converted");
        assert!(jpeg.starts_with(&[0xff, 0xd8]));
        assert_eq!(super::jpeg_of_tiff(b"not one"), None);
    }

    use gpui_kit::{Image, ImageFormat};

    use super::{MAX_BYTES, save};

    #[test]
    fn a_picture_gets_a_new_file_and_one_that_is_too_large_none() {
        let directory =
            std::env::temp_dir().join(format!("orcxide-pictures-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let small = Image::from_bytes(ImageFormat::Jpeg, b"jpg".to_vec());
        let first = save(&directory, &small, true).expect("saved");
        let second = save(&directory, &small, true).expect("saved");
        assert_ne!(first, second);
        assert_eq!(std::fs::read(&first).expect("read"), b"jpg");
        let large = Image::from_bytes(ImageFormat::Png, vec![0; MAX_BYTES + 1]);
        assert!(save(&directory, &large, true).is_err());
        assert_eq!(std::fs::read_dir(&directory).expect("directory").count(), 2);
        let _ = std::fs::remove_dir_all(&directory);
    }
}
