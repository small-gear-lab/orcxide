// Which fonts get ligatures, the two floors of the automatic contrast and what is trimmed on copy are ported from
// Orca (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/shared/terminal/appearance/terminal-ligatures.ts
//   src/shared/terminal-themes/terminal-contrast-correction.ts
//   src/shared/terminal/output/terminal-selection-gutter.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the settings make of the colors, the text and the selection of a terminal.

use orcxide_terminal::Rgb;

use crate::config::{Contrast, Ligatures, TerminalConfig};

const LIGATURE_FONTS: [&str; 20] = [
    "fira code",
    "fira mono",
    "jetbrains mono",
    "jetbrainsmono",
    "cascadia code",
    "cascadia mono",
    "iosevka",
    "victor mono",
    "hasklig",
    "monoid",
    "operator mono",
    "dank mono",
    "mononoki",
    "pragmatapro",
    "recursive",
    "monolisa",
    "commit mono",
    "geist mono",
    "maple mono",
    "departure mono",
];

/// Whether characters that the font joins are drawn joined.
pub(super) fn ligatures(setting: Ligatures, family: &str) -> bool {
    let family = family.to_lowercase();
    match setting {
        Ligatures::On => true,
        Ligatures::Off => false,
        Ligatures::Auto => LIGATURE_FONTS.iter().any(|known| family.contains(known)),
    }
}

/// Whether a cell may be drawn with its neighbours as one piece: the signs that fonts make ligatures of. Letters
/// and digits stay cell by cell, so that nothing moves out of its column.
pub(super) fn joins(text: &str) -> bool {
    let mut characters = text.chars();
    let sign = characters.next().is_some_and(|c| {
        c.is_ascii_punctuation() && !matches!(c, '"' | '\'' | '`' | ',' | '(' | ')')
    });
    sign && characters.next().is_none()
}

fn channel(value: u8) -> f32 {
    let value = f32::from(value) / 255.0;
    if value <= 0.039_28 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

/// The relative luminance of WCAG.
fn luminance(color: Rgb) -> f32 {
    0.2126f32.mul_add(
        channel(color.r),
        0.7152f32.mul_add(channel(color.g), 0.0722 * channel(color.b)),
    )
}

fn ratio(one: f32, other: f32) -> f32 {
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}

/// `from` moved `share` of the way to `to`.
pub(super) fn mix(from: Rgb, to: Rgb, share: f32) -> Rgb {
    let part = |from: u8, to: u8| {
        let moved = f32::from(to) - f32::from(from);
        // Between the two, so within a byte.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let part = moved
            .mul_add(share.clamp(0.0, 1.0), f32::from(from))
            .round() as u8;
        part
    };
    Rgb {
        r: part(from.r, to.r),
        g: part(from.g, to.g),
        b: part(from.b, to.b),
    }
}

/// The contrast that text is to have on `background`; 1 leaves it as it is.
pub(super) fn floor(settings: &TerminalConfig, background: Rgb) -> f32 {
    match settings.contrast {
        Contrast::Off => 1.0,
        Contrast::Custom => settings.contrast_ratio.clamp(1.0, 21.0),
        // White text is lost on a light background, a text near the background on a dark one.
        Contrast::Auto if luminance(background) > 0.5 => 4.5,
        Contrast::Auto => 3.0,
    }
}

/// `text`, or else the nearest color towards black or white that has `wanted` contrast on `background`.
pub(super) fn readable(text: Rgb, background: Rgb, wanted: f32) -> Rgb {
    let behind = luminance(background);
    let enough = |color: Rgb| ratio(luminance(color), behind) >= wanted;
    if wanted <= 1.0 || enough(text) {
        return text;
    }
    let white = Rgb {
        r: 255,
        g: 255,
        b: 255,
    };
    let black = Rgb { r: 0, g: 0, b: 0 };
    // Away from the background first, so that light text stays light.
    let ends = if luminance(text) >= behind {
        [white, black]
    } else {
        [black, white]
    };
    let moved = ends.iter().find_map(|&end| {
        (1..=10u8)
            .map(|step| mix(text, end, f32::from(step) / 10.0))
            .find(|&color| enough(color))
    });
    // Neither reaches it: the one that goes farthest.
    moved.unwrap_or_else(|| {
        if ratio(1.0, behind) >= ratio(0.0, behind) {
            white
        } else {
            black
        }
    })
}

/// The selection without the spaces that all its lines start with.
pub(super) fn without_gutter(selection: &str) -> String {
    let indent = |line: &str| {
        let text = line.strip_suffix('\r').unwrap_or(line);
        let spaces = text.len() - text.trim_start_matches(' ').len();
        (spaces < text.len()).then_some(spaces)
    };
    let gutter = selection.split('\n').filter_map(indent).min().unwrap_or(0);
    let lines = selection.split('\n').map(|line| {
        let spaces = line.len() - line.trim_start_matches(' ').len();
        &line[spaces.min(gutter)..]
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// Halfway from `color` to `background`, which is how text of SGR 2 looks.
pub(super) const fn faint(color: Rgb, background: Rgb) -> Rgb {
    Rgb {
        r: color.r.midpoint(background.r),
        g: color.g.midpoint(background.g),
        b: color.b.midpoint(background.b),
    }
}

#[cfg(test)]
mod tests {
    use orcxide_terminal::Rgb;

    use super::{joins, ligatures, luminance, ratio, readable, without_gutter};
    use crate::config::Ligatures;

    #[test]
    fn only_the_shared_spaces_are_taken_off() {
        assert_eq!(without_gutter("  a\n    b\n\n  c"), "a\n  b\n\nc");
        assert_eq!(without_gutter("a\n  b"), "a\n  b");
        assert_eq!(without_gutter("   "), "   ");
    }

    #[test]
    fn ligatures_go_by_the_font_unless_told() {
        assert!(ligatures(Ligatures::Auto, "JetBrainsMono Nerd Font"));
        assert!(!ligatures(Ligatures::Auto, "DejaVu Sans Mono"));
        assert!(ligatures(Ligatures::On, "DejaVu Sans Mono"));
        assert!(!ligatures(Ligatures::Off, "Fira Code"));
        assert!(joins("=") && joins(">") && !joins("a") && !joins("==") && !joins(" "));
    }

    #[test]
    fn a_text_that_cannot_be_read_is_moved_until_it_can() {
        let dark = Rgb {
            r: 10,
            g: 10,
            b: 10,
        };
        let near = Rgb {
            r: 30,
            g: 30,
            b: 30,
        };
        let moved = readable(near, dark, 4.5);
        assert!(ratio(luminance(moved), luminance(dark)) >= 4.5, "{moved:?}");
        assert_eq!(readable(near, dark, 1.0), near);
    }
}
