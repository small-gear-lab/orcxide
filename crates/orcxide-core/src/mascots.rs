//! The mascots that a bot can have for its picture, and the colors behind them.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) `src/shared/bot-avatar.ts`,
//! `src/shared/bots/avatars/bot-avatar-color.ts` and
//! `src/renderer/src/components/bots/avatars/bot-mascot-look.ts` at 2d3012bf3, with the pictures of
//! `src/shared/bot-mascots`. Copyright (c) 2026 Lovecast Inc. MIT: see licenses/orca-MIT.txt.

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

/// The mascot and color of a picture that was made from one, by the name of its file.
#[must_use]
pub fn mascot_of(picture: &std::path::Path) -> Option<(&'static str, String)> {
    let name = picture.file_name()?.to_str()?.strip_suffix(".svg")?;
    let mut parts = name.strip_prefix("mascot-")?.split('-');
    let id = parts.next()?;
    let (id, _) = MASCOTS.iter().find(|(known, _)| *known == id)?;
    let color = format!("#{}", parts.next()?);
    is_color(&color).then_some((*id, color))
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
        assert_eq!(mascot_of(file), Some(("S2", "#ffffff".to_owned())));
        assert_eq!(mascot_of(std::path::Path::new("/h/picture-12.png")), None);
    }
}
