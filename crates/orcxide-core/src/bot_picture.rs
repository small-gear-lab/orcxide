//! A picture that is brought for a bot.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) `src/shared/bots/avatars/bot-avatar-square.ts` and the limits
//! of `src/shared/bot-avatar.ts`; the picture of a folder from
//! `src/renderer/src/components/bots/folders/BotFolderIconPicker.tsx`, at 544803b9c. Copyright (c) 2026 Lovecast Inc. MIT: see licenses/orca-MIT.txt.

use std::fs;
use std::io::{Cursor, Read as _};
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder as _, ImageFormat, ImageReader};

use crate::BotError;

/// The most that the file of a picture may have.
const MOST_BYTES: u64 = 10 * 1024 * 1024;
/// The side of the square that is kept.
const SIDE: u32 = 512;
/// The least that the shorter side of what is brought may have.
const LEAST: u32 = 128;

/// `bytes`, a PNG or JPEG, turned as its camera says, cut square from its middle and scaled to 512 px, as a PNG.
pub fn squared(bytes: &[u8]) -> Result<Vec<u8>, BotError> {
    let picture = turned(bytes)?;
    let side = picture.width().min(picture.height());
    if side < LEAST {
        return Err(BotError::PictureTooSmall);
    }
    let left = (picture.width() - side) / 2;
    let top = (picture.height() - side) / 2;
    let square =
        picture
            .crop_imm(left, top, side, side)
            .resize_exact(SIDE, SIDE, FilterType::CatmullRom);
    png(&square)
}

/// The longest side of the picture of a folder, as Orca keeps it.
const FOLDER_SIDE: u32 = 64;

/// The icon of a folder of bots that shows the picture in `path`, a PNG or JPEG: `image:` and a small PNG in base64.
///
/// # Errors
///
/// When it cannot be read, is no PNG or JPEG, or is over 10 MB.
pub fn folder_picture(path: &Path) -> Result<String, BotError> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MOST_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|_| BotError::PictureUnreadable)?;
    if bytes.len() as u64 > MOST_BYTES {
        return Err(BotError::PictureTooBig);
    }
    let mut picture = turned(&bytes)?;
    if picture.width().max(picture.height()) > FOLDER_SIDE {
        picture = picture.resize(FOLDER_SIDE, FOLDER_SIDE, FilterType::CatmullRom);
    }
    Ok(format!("image:{}", STANDARD.encode(png(&picture)?)))
}

/// `bytes`, a PNG or JPEG, turned as its camera says.
fn turned(bytes: &[u8]) -> Result<DynamicImage, BotError> {
    let unreadable = |_| BotError::PictureUnreadable;
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| BotError::PictureUnreadable)?;
    let mut decoder = reader.into_decoder().map_err(unreadable)?;
    let turn = decoder.orientation().map_err(unreadable)?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(unreadable)?;
    picture.apply_orientation(turn);
    Ok(picture)
}

fn png(picture: &DynamicImage) -> Result<Vec<u8>, BotError> {
    let mut png = Cursor::new(Vec::new());
    picture
        .write_to(&mut png, ImageFormat::Png)
        .map_err(|_| BotError::PictureUnreadable)?;
    Ok(png.into_inner())
}

#[cfg(test)]
pub mod tests {
    use image::{Rgb, RgbImage};

    use super::*;

    /// A PNG that is red in its middle square and blue beside it.
    pub fn wide(width: u32, height: u32) -> Vec<u8> {
        let side = width.min(height);
        let left = (width - side) / 2;
        let picture = RgbImage::from_fn(width, height, |x, _| {
            if x >= left && x < left + side {
                Rgb([255, 0, 0])
            } else {
                Rgb([0, 0, 255])
            }
        });
        let mut png = Cursor::new(Vec::new());
        picture
            .write_to(&mut png, ImageFormat::Png)
            .expect("encoded");
        png.into_inner()
    }

    #[test]
    fn a_brought_picture_is_cut_from_its_middle_and_scaled() {
        let kept = squared(&wide(600, 200)).expect("cut");
        let kept = image::load_from_memory(&kept).expect("a picture").to_rgb8();
        assert_eq!(kept.dimensions(), (SIDE, SIDE));
        assert!(kept.pixels().all(|pixel| *pixel == Rgb([255, 0, 0])));
        assert_eq!(squared(&wide(600, 127)), Err(BotError::PictureTooSmall));
        assert_eq!(
            squared(b"\x89PNG\r\n\x1a\n"),
            Err(BotError::PictureUnreadable)
        );
    }

    #[test]
    fn the_picture_of_a_folder_is_small() {
        let file = std::env::temp_dir().join(format!("orcxide-folder-{}.png", std::process::id()));
        fs::write(&file, wide(600, 300)).expect("written");
        let icon = folder_picture(&file).expect("kept");
        let kept = STANDARD.decode(icon.strip_prefix("image:").expect("a picture"));
        let kept = image::load_from_memory(&kept.expect("base64")).expect("a picture");
        assert_eq!((kept.width(), kept.height()), (64, 32));
        fs::write(&file, "text").expect("written");
        assert_eq!(folder_picture(&file), Err(BotError::PictureUnreadable));
        let _ = fs::remove_file(&file);
    }
}
