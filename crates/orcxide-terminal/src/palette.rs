//! The colors of the cells, dark or light.
//!
//! The two sets are ported from Orca (<https://github.com/stablyai/orca>, commit 825c89df):
//! src/shared/terminal-themes/defaults.ts, its "Ghostty Default Style Dark" and "Builtin Tango Light".
//! Copyright (c) 2026 Lovecast Inc. MIT License, see licenses/orca-MIT.txt.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    const fn hex(value: u32) -> Self {
        let [_, r, g, b] = value.to_be_bytes();
        Self { r, g, b }
    }

    /// The color as `0xRRGGBB`.
    #[must_use]
    pub const fn to_u32(self) -> u32 {
        u32::from_be_bytes([0, self.r, self.g, self.b])
    }
}

/// Which colors the terminal and the window around it have.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Scheme {
    #[default]
    Dark,
    Light,
}

impl Scheme {
    #[must_use]
    pub const fn foreground(self) -> Rgb {
        match self {
            Self::Dark => Rgb::hex(0x00ff_ffff),
            Self::Light => Rgb::hex(0x002e_3434),
        }
    }

    #[must_use]
    pub const fn background(self) -> Rgb {
        match self {
            Self::Dark => Rgb::hex(0x0028_2c34),
            Self::Light => Rgb::hex(0x00ff_ffff),
        }
    }

    const fn ansi(self) -> &'static [u32; 16] {
        match self {
            Self::Dark => &ANSI,
            Self::Light => &ANSI_LIGHT,
        }
    }
}

/// The 16 ANSI colors: black to white, then their bright forms.
const ANSI: [u32; 16] = [
    0x001d_1f21,
    0x00cc_6666,
    0x00b5_bd68,
    0x00f0_c674,
    0x0081_a2be,
    0x00b2_94bb,
    0x008a_beb7,
    0x00c5_c8c6,
    0x0066_6666,
    0x00d5_4e53,
    0x00b9_ca4a,
    0x00e7_c547,
    0x007a_a6da,
    0x00c3_97d8,
    0x0070_c0b1,
    0x00ea_eaea,
];

/// Darker, to be read on a light background; "white" is a grey for the same reason.
const ANSI_LIGHT: [u32; 16] = [
    0x002e_3436,
    0x00cc_0000,
    0x004e_9a06,
    0x008e_7700,
    0x0034_65a4,
    0x0075_507b,
    0x0005_727e,
    0x006a_6a6a,
    0x0055_5753,
    0x00ef_2929,
    0x001b_7a1b,
    0x006d_5a00,
    0x0020_4a87,
    0x00ad_7fa8,
    0x0003_4b50,
    0x003d_3d3d,
];

/// The color of an index of the 256 color table.
fn indexed(index: u8, scheme: Scheme) -> Rgb {
    match index {
        0..=15 => Rgb::hex(scheme.ansi()[usize::from(index)]),
        16..=231 => {
            let i = index - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Rgb {
                r: level(i / 36),
                g: level(i / 6 % 6),
                b: level(i % 6),
            }
        }
        232..=255 => {
            let v = 8 + (index - 232) * 10;
            Rgb { r: v, g: v, b: v }
        }
    }
}

/// The color of a cell. What the program redefined (OSC 4, 10, 11) wins over the theme.
pub fn resolve(color: Color, overrides: &Colors, scheme: Scheme) -> Rgb {
    let custom = |index: usize| {
        overrides[index].map(|c| Rgb {
            r: c.r,
            g: c.g,
            b: c.b,
        })
    };
    match color {
        Color::Spec(c) => Rgb {
            r: c.r,
            g: c.g,
            b: c.b,
        },
        Color::Indexed(i) => custom(usize::from(i)).unwrap_or_else(|| indexed(i, scheme)),
        Color::Named(name) => custom(name as usize).unwrap_or_else(|| named(name, scheme)),
    }
}

fn named(name: NamedColor, scheme: Scheme) -> Rgb {
    let index = name as usize;
    match name {
        NamedColor::Background => scheme.background(),
        // The dim colors are not told apart yet.
        _ => u8::try_from(index)
            .ok()
            .filter(|i| *i < 16)
            .map_or_else(|| scheme.foreground(), |i| indexed(i, scheme)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_scheme_has_its_own_named_colors() {
        for scheme in [Scheme::Dark, Scheme::Light] {
            let none = Colors::default();
            let resolve = |color| resolve(color, &none, scheme);
            assert_eq!(
                resolve(Color::Named(NamedColor::Background)),
                scheme.background()
            );
            assert_eq!(
                resolve(Color::Named(NamedColor::Foreground)),
                scheme.foreground()
            );
            assert_eq!(resolve(Color::Indexed(1)), Rgb::hex(scheme.ansi()[1]));
            // Past the sixteen, a number is the same colour in both.
            assert_eq!(resolve(Color::Indexed(232)), Rgb::hex(0x0008_0808));
        }
        assert_ne!(Scheme::Dark.background(), Scheme::Light.background());
    }
}
