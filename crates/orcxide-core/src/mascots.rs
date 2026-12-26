//! The mascots that a bot can have for its picture, the colors behind them and what they wear.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) `src/shared/bot-avatar.ts`,
//! `src/shared/bots/avatars/bot-avatar-color.ts` and
//! `src/renderer/src/components/bots/avatars/bot-mascot-look.ts` at 2d3012bf3, with the pictures of
//! `src/shared/bot-mascots`; the outfits from `src/shared/bots/avatars/bot-avatar-outfit.ts`, `faceMascotSvg` of
//! `bot-mascot-look.ts` and the art in `src/shared/bot-mascots/outfits` (the large sheets) at 544803b9c. Copyright (c) 2026 Lovecast Inc. MIT: see licenses/orca-MIT.txt.

use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::Value;

/// The mascots' own sky blue, behind a mascot whose color was not chosen.
pub const MASCOT_SKY: &str = "#b3dbf4";

/// The colors of the picker, the default first, with their names.
pub const MASCOT_COLORS: [(&str, &str); 11] = [
    (MASCOT_SKY, "Sky"),
    ("#ffffff", "White"),
    ("#c9b8e8", "Lavender"),
    ("#f4c4cf", "Pink"),
    ("#f8cfa8", "Peach"),
    ("#f6e3a1", "Butter"),
    ("#c5dfb5", "Sage"),
    ("#b5e3d8", "Mint"),
    ("#8fa3b8", "Slate"),
    ("#3a3f4b", "Graphite"),
    ("#1f2126", "Ink"),
];

/// Retired from the picker; a bot that has it keeps it.
const RETIRED: &str = "S2";

macro_rules! mascots {
    ($($id:literal),*) => {
        const MASCOTS: &[(&str, &str)] = &[
            $(($id, include_str!(concat!("../assets/mascots/", $id, ".svg")))),*
        ];
    };
}
mascots!(
    "A1", "B1", "D1", "E1", "F1", "G1", "H1", "H2", "I1", "J1", "K2", "L2", "M1", "N1", "O1", "P3",
    "Q1", "R3", "S2", "T1"
);

/// The mascots that a new picture is picked from, in the order of the picker.
pub fn pickable_mascots() -> impl Iterator<Item = &'static str> {
    MASCOTS
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| *id != RETIRED)
}

macro_rules! outfits {
    ($(($id:literal, $name:literal)),*) => {
        const OUTFITS: &[Outfit] = &[
            $(Outfit {
                id: $id,
                name: $name,
                placed: include_str!(concat!("../assets/outfits/", $id, ".json")),
                sliced: include_str!(concat!("../assets/outfits/", $id, ".large.json")),
                sheet: include_bytes!(concat!("../assets/outfits/", $id, ".webp")),
            }),*
        ];
    };
}

struct Outfit {
    id: &'static str,
    name: &'static str,
    /// Where each mascot wears it on the tile of 128, and the face it redraws.
    placed: &'static str,
    /// Where each mascot's art is in the sheet.
    sliced: &'static str,
    sheet: &'static [u8],
}

outfits!(
    ("tie", "Tie"),
    ("detective", "Detective"),
    ("hard-hat", "Hard hat"),
    ("reviewer", "Reviewer"),
    ("night-shift", "Night shift"),
    ("artist", "Artist"),
    ("scientist", "Scientist"),
    ("party", "Party"),
    ("security", "Security")
);

/// What a mascot can wear, as ids and names, in the order of the picker.
pub fn mascot_outfits() -> impl Iterator<Item = (&'static str, &'static str)> {
    OUTFITS.iter().map(|outfit| (outfit.id, outfit.name))
}

const FACE: &str = "<g id=\"face\">";
const FACE_TAIL: &str = "</g></g></g></svg>";

/// The mascot's picture `svg` with `outfit` over it; unchanged when the outfit has nothing for `id`.
fn dressed(svg: &str, id: &str, outfit: &Outfit) -> Option<String> {
    let placed: Value = serde_json::from_str(outfit.placed).ok()?;
    let sliced: Value = serde_json::from_str(outfit.sliced).ok()?;
    let layer = &placed["layers"][id];
    let numbers = |value: &Value| {
        let numbers = value.as_array()?.iter().map(Value::as_f64);
        numbers.collect::<Option<Vec<f64>>>()
    };
    let at = numbers(&layer["at"])?;
    let rect = numbers(&sliced["layers"][id]["rect"])?;
    let sheet = numbers(&sliced["sheet"])?;
    let (&[x, y, width, height], &[left, top, wide, high], &[across, down]) =
        (&at[..], &rect[..], &sheet[..])
    else {
        return None;
    };
    let mut svg = svg.trim_end().to_owned();
    // The eyes that look down, and the body lines that are then not drawn.
    if let Some(face) = layer["face"].as_str()
        && svg.ends_with(FACE_TAIL)
        && let Some(face_at) = svg.find(FACE)
    {
        svg.truncate(face_at);
        if let Some(body) = svg.find("</defs>") {
            let mut drawn = svg.split_off(body);
            for swap in layer["redraw"].as_array().into_iter().flatten() {
                if let (Some(from), Some(to)) = (swap[0].as_str(), swap[1].as_str()) {
                    drawn = drawn.replace(&format!("d=\"{from}\""), &format!("d=\"{to}\""));
                }
            }
            svg.push_str(&drawn);
        }
        svg = svg + FACE + face + FACE_TAIL;
    }
    svg.truncate(svg.rfind("</svg>")?);
    let art = STANDARD.encode(outfit.sheet);
    // Only the mascot's part of the sheet shows: the view of the inner picture is that part.
    let _ = write!(
        svg,
        "<svg x=\"{x}\" y=\"{y}\" width=\"{width}\" height=\"{height}\" viewBox=\"{left} {top} {wide} {high}\" \
         preserveAspectRatio=\"none\"><image width=\"{across}\" height=\"{down}\" \
         href=\"data:image/webp;base64,{art}\"/></svg></svg>"
    );
    Some(svg)
}

/// The picture of the mascot `id` on `color`, wearing `outfit`; an outfit there is not draws as none.
#[must_use]
pub fn outfitted_svg(id: &str, color: &str, outfit: Option<&str>) -> Option<String> {
    let svg = mascot_svg(id, color)?;
    let worn = OUTFITS.iter().find(|known| Some(known.id) == outfit);
    Some(
        worn.and_then(|outfit| dressed(&svg, id, outfit))
            .unwrap_or(svg),
    )
}

/// Whether a dark mascot would sink into `color`, so that it gets a light rim.
fn dark(color: &str) -> bool {
    let channel = |at: usize| {
        let value = color.get(at..at + 2);
        let value = value.and_then(|hex| u8::from_str_radix(hex, 16).ok());
        let c = f64::from(value.unwrap_or(0)) / 255.;
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.0722f64.mul_add(
        channel(5),
        0.2126f64.mul_add(channel(1), 0.7152 * channel(3)),
    ) < 0.18
}

/// Whether `color` is written as the colors of a mascot are: `#` and six lowercase hex digits.
fn is_color(color: &str) -> bool {
    color.strip_prefix('#').is_some_and(|digits| {
        digits.len() == 6
            && digits
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// The picture of the mascot `id` on `color`; `None` for an id or a color that there is not.
#[must_use]
pub fn mascot_svg(id: &str, color: &str) -> Option<String> {
    let (_, svg) = MASCOTS.iter().find(|(known, _)| *known == id)?;
    if !is_color(color) {
        return None;
    }
    let filled = svg.replace(&format!("var(--avatar-bg,{MASCOT_SKY})"), color);
    Some(if dark(color) {
        filled.replace("var(--avatar-rim,0)", "1")
    } else {
        filled.replace("var(--avatar-rim,0)", "0")
    })
}

/// What a picture that was made from a mascot shows, by the name of its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worn {
    pub id: &'static str,
    pub color: String,
    pub outfit: Option<&'static str>,
}

/// The mascot, color and outfit of a picture that was made from one.
#[must_use]
pub fn mascot_of(picture: &std::path::Path) -> Option<Worn> {
    let name = picture.file_name()?.to_str()?.strip_suffix(".svg")?;
    let name = name.strip_prefix("mascot-")?;
    let (id, rest) = name.split_once('-')?;
    let (id, _) = MASCOTS.iter().find(|(known, _)| *known == id)?;
    let color = format!("#{}", rest.get(..6)?);
    let after = &rest[6..];
    let outfit = mascot_outfits().map(|(outfit, _)| outfit).find(|outfit| {
        let worn = after.strip_prefix('-').and_then(|a| a.strip_prefix(outfit));
        worn.is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    });
    is_color(&color).then_some(Worn { id, color, outfit })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mascot_is_filled_with_its_color_and_rimmed_on_a_dark_one() {
        assert_eq!(pickable_mascots().count(), 19);
        for id in pickable_mascots() {
            let light = mascot_svg(id, MASCOT_SKY).expect("a mascot");
            let inked = mascot_svg(id, "#1f2126").expect("a mascot");
            assert!(!light.contains("var(--"), "{id}");
            assert!(
                light.contains("opacity:0") && inked.contains("opacity:1"),
                "{id}"
            );
            assert!(inked.contains("#1f2126"), "{id}");
        }
        assert_eq!(mascot_svg("Z9", MASCOT_SKY), None);
        assert_eq!(mascot_svg("A1", "red\"/><script>"), None);
        let file = std::path::Path::new("/h/mascot-S2-ffffff-12.svg");
        let worn = |outfit| Worn {
            id: "S2",
            color: "#ffffff".to_owned(),
            outfit,
        };
        assert_eq!(mascot_of(file), Some(worn(None)));
        let file = std::path::Path::new("/h/mascot-S2-ffffff-hard-hat-12.svg");
        assert_eq!(mascot_of(file), Some(worn(Some("hard-hat"))));
        assert_eq!(mascot_of(std::path::Path::new("/h/picture-12.png")), None);
    }

    #[test]
    fn every_mascot_has_art_of_every_outfit() {
        assert_eq!(mascot_outfits().count(), 9);
        for id in pickable_mascots() {
            let plain = mascot_svg(id, MASCOT_SKY).expect("a mascot");
            for (outfit, _) in mascot_outfits() {
                let worn = outfitted_svg(id, MASCOT_SKY, Some(outfit)).expect("dressed");
                assert!(
                    worn.contains("data:image/webp;base64,") && worn.ends_with("</svg></svg>"),
                    "{id} {outfit}"
                );
            }
            assert_eq!(outfitted_svg(id, MASCOT_SKY, Some("cape")), Some(plain));
        }
    }
}
