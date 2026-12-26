//! A picture that is brought for a bot.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) `src/shared/bots/avatars/bot-avatar-square.ts` and the limits
//! of `src/shared/bot-avatar.ts`, at 544803b9c. Copyright (c) 2026 Lovecast Inc. MIT: see licenses/orca-MIT.txt.

use std::io::Cursor;

use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder as _, ImageFormat, ImageReader};

use crate::BotError;

/// The side of the square that is kept.
const SIDE: u32 = 512;
/// The least that the shorter side of what is brought may have.
const LEAST: u32 = 128;

/// `bytes`, a PNG or JPEG, turned as its camera says, cut square from its middle and scaled to 512 px, as a PNG.
pub fn squared(bytes: &[u8]) -> Result<Vec<u8>, BotError> {
    let unreadable = |_| BotError::PictureUnreadable;
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| BotError::PictureUnreadable)?;
    let mut decoder = reader.into_decoder().map_err(unreadable)?;
    let turned = decoder.orientation().map_err(unreadable)?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(unreadable)?;
    picture.apply_orientation(turned);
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
    let mut png = Cursor::new(Vec::new());
    square
        .write_to(&mut png, ImageFormat::Png)
        .map_err(unreadable)?;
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
}
