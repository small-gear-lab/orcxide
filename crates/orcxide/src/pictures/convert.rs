// The JPEG copies of HEIC, HEIF and TIFF files are made as Orca (https://github.com/stablyai/orca) makes them, at
// commit ff0a65441080:
//   src/renderer/src/components/native-chat/attachments/intake/conversion/agent-image-convert.worker.ts
//   src/renderer/src/components/native-chat/attachments/intake/native-chat-image-conversion.ts
//   src/shared/file-content/agent-image-container-structure.ts
//   src/shared/file-content/image-file-signature.ts
//   src/shared/clipboard/clipboard-image.ts
//   src/shared/native-chat/input/composer/agent-inline-image-types.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! HEIC, HEIF and TIFF pictures as the JPEG ones that the agents read.

use std::io::Cursor;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder as _, ImageFormat, ImageReader, RgbImage, RgbaImage};

/// The largest file that is read to be converted.
const SOURCE_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// A 48-megapixel phone photo decodes; past this a full-size picture would not fit in memory.
const DECODE_MAX_PIXELS: u64 = 64_000_000;
/// Agents downscale to about this edge anyway.
const MAX_LONG_EDGE: u32 = 2000;
/// Anthropic refuses images over 5 MiB of base64.
const MAX_JPEG_BYTES: usize = 5 * 1024 * 1024 / 4 * 3;

/// Why a file goes as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// A TIFF of several pages, which one JPEG cannot carry.
    Pages,
    Failed,
}

/// Whether the file at `path` is attached as a JPEG copy; neither a browser nor the agents read it as it is.
pub fn convertible(path: &Path) -> bool {
    let extension = path.extension().and_then(|extension| extension.to_str());
    extension.is_some_and(|extension| {
        ["heic", "heif", "tif", "tiff"]
            .iter()
            .any(|converted| extension.eq_ignore_ascii_case(converted))
    })
}

/// The JPEG copy of the file at `path`.
pub fn jpeg_of_file(path: &Path) -> Result<Vec<u8>, Refused> {
    let size = std::fs::metadata(path).map_err(|_| Refused::Failed)?;
    if !size.is_file() || size.len() > SOURCE_MAX_BYTES {
        return Err(Refused::Failed);
    }
    jpeg_of(&std::fs::read(path).map_err(|_| Refused::Failed)?)
}

/// The bytes of a HEIC, HEIF or TIFF picture as those of a JPEG one.
pub fn jpeg_of(bytes: &[u8]) -> Result<Vec<u8>, Refused> {
    // One at a time: each is a decode of a full picture.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let picture = if is_heif(bytes) {
        heif(bytes)?
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        tiff(bytes)?
    } else {
        return Err(Refused::Failed);
    };
    fitted(&picture)
}

fn is_heif(bytes: &[u8]) -> bool {
    const BRANDS: [&[u8]; 8] = [
        b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"mif1", b"msf1",
    ];
    bytes.get(4..8) == Some(b"ftyp") && bytes.get(8..12).is_some_and(|b| BRANDS.contains(&b))
}

fn heif(bytes: &[u8]) -> Result<RgbaImage, Refused> {
    // A decoder may draw a truncated file as a blank picture.
    if boxes(bytes).is_none() {
        return Err(Refused::Failed);
    }
    let options = heic_rs::DecodeOptions::default()
        .with_layout(heic_rs::PixelLayout::Rgba8)
        .with_max_pixels(Some(DECODE_MAX_PIXELS));
    // The rotation and mirroring of the file are applied by the decoder.
    let decoded = heic_rs::decode(bytes, &options).map_err(|_| Refused::Failed)?;
    let mut picture =
        RgbaImage::from_raw(decoded.width, decoded.height, decoded.data).ok_or(Refused::Failed)?;
    if is_display_p3(bytes) {
        to_srgb(&mut picture);
    }
    Ok(picture)
}

fn tiff(bytes: &[u8]) -> Result<RgbaImage, Refused> {
    if several_pages(bytes).ok_or(Refused::Failed)? {
        return Err(Refused::Pages);
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Tiff);
    reader.no_limits();
    let mut decoder = reader.into_decoder().map_err(|_| Refused::Failed)?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > DECODE_MAX_PIXELS {
        return Err(Refused::Failed);
    }
    let orientation = decoder.orientation().map_err(|_| Refused::Failed)?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(|_| Refused::Failed)?;
    picture.apply_orientation(orientation);
    Ok(picture.into_rgba8())
}

/// Whether another page follows the first one of a TIFF; nothing when its directory does not fit the file.
fn several_pages(bytes: &[u8]) -> Option<bool> {
    let little = bytes.starts_with(b"II");
    let number = |at: usize, length: usize| {
        let field = bytes.get(at..at.checked_add(length)?)?;
        let add = |total: usize, byte: &u8| total << 8 | usize::from(*byte);
        Some(if little {
            field.iter().rev().fold(0, add)
        } else {
            field.iter().fold(0, add)
        })
    };
    let first = number(4, 4)?;
    let next = first.checked_add(2 + number(first, 2)? * 12)?;
    Some(number(next, 4)? != 0)
}

/// The ISO media boxes that stand in `bytes`, by type and content; nothing when one runs past the end.
fn boxes(bytes: &[u8]) -> Option<Vec<(&[u8], &[u8])>> {
    let mut found = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let short = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?);
        let kind = rest.get(4..8)?;
        let (header, size) = match short {
            0 => (8, rest.len()),
            1 => {
                let long = u64::from_be_bytes(rest.get(8..16)?.try_into().ok()?);
                (16, usize::try_from(long).ok()?)
            }
            size => (8, usize::try_from(size).ok()?),
        };
        if size < header || found.len() > 4096 {
            return None;
        }
        found.push((kind, rest.get(header..size)?));
        rest = &rest[size..];
    }
    Some(found)
}

/// Whether a colour property names Display P3, by its code or by the primaries of its ICC profile, as the
/// photos of an iPhone do.
fn is_display_p3(bytes: &[u8]) -> bool {
    fn within<'a>(bytes: &'a [u8], kind: &[u8]) -> Option<&'a [u8]> {
        boxes(bytes)?.into_iter().find(|b| b.0 == kind).map(|b| b.1)
    }
    let properties = within(bytes, b"meta")
        // Four bytes of version and flags precede its children.
        .and_then(|meta| within(meta.get(4..)?, b"iprp"))
        .and_then(|iprp| within(iprp, b"ipco"))
        .and_then(boxes);
    properties
        .unwrap_or_default()
        .iter()
        .any(|(kind, content)| {
            *kind == b"colr"
                && match content.get(..4) {
                    // The code of the colour primaries of Display P3.
                    Some(b"nclx") => content.get(4..6) == Some(&[0, 12]),
                    Some(b"prof" | b"rICC") => icc_is_display_p3(&content[4..]),
                    _ => false,
                }
        })
}

/// The D50-adapted Display P3 primaries, as an ICC profile's rXYZ, gXYZ and bXYZ tags carry them.
fn icc_is_display_p3(profile: &[u8]) -> bool {
    const PRIMARIES: [(&[u8], [f64; 3]); 3] = [
        (b"rXYZ", [0.5151, 0.2412, -0.0011]),
        (b"gXYZ", [0.292, 0.6922, 0.0419]),
        (b"bXYZ", [0.1571, 0.0666, 0.7841]),
    ];
    let number = |at: usize| {
        let field = profile.get(at..at.checked_add(4)?)?;
        Some(u32::from_be_bytes(field.try_into().ok()?))
    };
    let Some(tags) = number(128) else {
        return false;
    };
    let mut matched = 0;
    for entry in (132..profile.len()).step_by(12).take(tags as usize) {
        let kind = profile.get(entry..entry + 4);
        let Some((_, primary)) = PRIMARIES.iter().find(|(tag, _)| kind == Some(tag)) else {
            continue;
        };
        let Some(tag) = number(entry + 4).map(|tag| tag as usize) else {
            return false;
        };
        if profile.get(tag..tag.saturating_add(4)) != Some(b"XYZ ") {
            return false;
        }
        for (axis, expected) in primary.iter().enumerate() {
            let near = number(tag + 8 + axis * 4)
                .is_some_and(|v| (f64::from(v.cast_signed()) / 65536. - expected).abs() <= 0.005);
            if !near {
                return false;
            }
        }
        matched += 1;
    }
    matched == PRIMARIES.len()
}

/// Display P3 values as the sRGB ones of the same colours.
fn to_srgb(picture: &mut RgbaImage) {
    // Both use the transfer curve of sRGB.
    let linear: [f32; 256] = std::array::from_fn(|value| {
        #[allow(clippy::cast_precision_loss)]
        let value = value as f32 / 255.;
        if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    });
    let curved = |value: f32| {
        let value = value.clamp(0., 1.);
        let curved = if value <= 0.003_130_8 {
            value * 12.92
        } else {
            1.055f32.mul_add(value.powf(1. / 2.4), -0.055)
        };
        // Within 0 and 255.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let byte = (curved * 255.).round() as u8;
        byte
    };
    for pixel in picture.pixels_mut() {
        let [r, g, b, a] = pixel.0.map(usize::from);
        let (r, g, b) = (linear[r], linear[g], linear[b]);
        let turned = [
            1.224_94f32.mul_add(r, -0.224_94 * g),
            1.042_06f32.mul_add(g, -0.042_06 * r),
            1.098_27f32.mul_add(b, (-0.019_64f32).mul_add(r, -0.078_64 * g)),
        ];
        #[allow(clippy::cast_possible_truncation)]
        let a = a as u8;
        pixel.0 = [curved(turned[0]), curved(turned[1]), curved(turned[2]), a];
    }
}

/// The picture as a JPEG within the limits, on white where it lets through.
fn fitted(picture: &RgbaImage) -> Result<Vec<u8>, Refused> {
    let (mut width, mut height) = picture.dimensions();
    if width == 0 || height == 0 {
        return Err(Refused::Failed);
    }
    let longest = width.max(height);
    if longest > MAX_LONG_EDGE {
        let scaled = |edge: u32| {
            let both = u64::from(edge) * u64::from(MAX_LONG_EDGE);
            let edge = (both + u64::from(longest / 2)) / u64::from(longest);
            u32::try_from(edge).unwrap_or(1).max(1)
        };
        (width, height) = (scaled(width), scaled(height));
    }
    // Each try shrinks the edge by at least 10%, so a few reach the limit.
    for _ in 0..6 {
        let sized = if (width, height) == picture.dimensions() {
            on_white(picture)
        } else {
            on_white(&image::imageops::resize(
                picture,
                width,
                height,
                FilterType::CatmullRom,
            ))
        };
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 85)
            .encode_image(&sized)
            .map_err(|_| Refused::Failed)?;
        if jpeg.len() <= MAX_JPEG_BYTES {
            return Ok(jpeg);
        }
        #[allow(clippy::cast_precision_loss)]
        let scale = 0.9 * (MAX_JPEG_BYTES as f64 / jpeg.len() as f64).sqrt().min(1.);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let shrunk = |edge: u32| ((f64::from(edge) * scale) as u32).max(1);
        (width, height) = (shrunk(width), shrunk(height));
    }
    Err(Refused::Failed)
}

fn on_white(picture: &RgbaImage) -> RgbImage {
    RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [r, g, b, a] = picture.get_pixel(x, y).0.map(u16::from);
        let over = |value: u16| {
            let mixed = (value * a + 255 * (255 - a) + 127) / 255;
            u8::try_from(mixed).unwrap_or(u8::MAX)
        };
        image::Rgb([over(r), over(g), over(b)])
    })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{ImageFormat, Rgba, RgbaImage};

    use super::{Refused, boxes, icc_is_display_p3, is_display_p3, jpeg_of, to_srgb};

    fn size_of(jpeg: &[u8]) -> (u32, u32) {
        let picture = image::load_from_memory_with_format(jpeg, ImageFormat::Jpeg);
        let picture = picture.expect("a JPEG");
        (picture.width(), picture.height())
    }

    #[test]
    fn a_heic_picture_becomes_a_jpeg_one_within_the_edge() {
        let pixels = [200u8, 40, 30].repeat(2200 * 64);
        let image = heic_rs::Image {
            data: pixels,
            width: 2200,
            height: 64,
            layout: heic_rs::PixelLayout::Rgb8,
        };
        let heic = heic_rs::encode(&image, &heic_rs::EncodeOptions::lossy(90)).expect("encoded");
        let jpeg = jpeg_of(&heic).expect("converted");
        assert_eq!(size_of(&jpeg), (2000, 58));
        let seen = image::load_from_memory(&jpeg).expect("read").into_rgb8();
        let [r, g, b] = seen.get_pixel(1000, 30).0;
        assert!(r > 180 && g < 70 && b < 60, "{r} {g} {b}");
        // A file that was cut short is not drawn blank.
        assert_eq!(jpeg_of(&heic[..heic.len() - 9]), Err(Refused::Failed));
    }

    #[test]
    fn a_tiff_picture_stands_on_white_and_one_of_two_pages_stays() {
        let mut tiff = Cursor::new(Vec::new());
        RgbaImage::from_pixel(3, 2, Rgba([0, 0, 0, 0]))
            .write_to(&mut tiff, ImageFormat::Tiff)
            .expect("written");
        let mut tiff = tiff.into_inner();
        let jpeg = jpeg_of(&tiff).expect("converted");
        assert_eq!(size_of(&jpeg), (3, 2));
        assert!(
            image::load_from_memory(&jpeg)
                .expect("read")
                .into_rgb8()
                .get_pixel(0, 0)
                .0[0]
                > 250
        );
        // Say that another page follows the first.
        let first = u32::from_le_bytes(tiff[4..8].try_into().expect("four")) as usize;
        let entries = u16::from_le_bytes(tiff[first..first + 2].try_into().expect("two"));
        let next = first + 2 + usize::from(entries) * 12;
        tiff[next..next + 4].copy_from_slice(&8u32.to_le_bytes());
        assert_eq!(jpeg_of(&tiff), Err(Refused::Pages));
        assert_eq!(jpeg_of(b"not one"), Err(Refused::Failed));
    }

    fn boxed(kind: &[u8], content: &[u8]) -> Vec<u8> {
        let size = u32::try_from(content.len() + 8).expect("short");
        [&size.to_be_bytes()[..], kind, content].concat()
    }

    #[test]
    fn display_p3_is_told_and_turned_into_srgb() {
        let colr = boxed(b"colr", b"nclx\0\x0c\0\x0d\0\x06\x80");
        let meta = boxed(b"iprp", &boxed(b"ipco", &colr));
        let file = boxed(b"meta", &[&[0; 4][..], &meta].concat());
        assert!(is_display_p3(&file));
        assert!(boxes(&file[..file.len() - 1]).is_none());
        assert!(!icc_is_display_p3(&[0; 200]));
        let mut picture = RgbaImage::from_pixel(1, 1, Rgba([128, 128, 128, 7]));
        to_srgb(&mut picture);
        assert_eq!(picture.get_pixel(0, 0).0, [128, 128, 128, 7]);
        let mut picture = RgbaImage::from_pixel(1, 1, Rgba([200, 100, 50, 255]));
        to_srgb(&mut picture);
        let [r, g, b, _] = picture.get_pixel(0, 0).0;
        assert!(r > 200 && g < 100 && b < 50, "{r} {g} {b}");
    }
}
