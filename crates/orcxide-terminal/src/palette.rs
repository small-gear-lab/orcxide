//! The colors of the cells, dark or light.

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
            Self::Dark => Rgb::hex(0x00d8_dee9),
            Self::Light => Rgb::hex(0x0038_3a42),
        }
    }

    #[must_use]
    pub const fn background(self) -> Rgb {
        match self {
            Self::Dark => Rgb::hex(0x001e_2127),
            Self::Light => Rgb::hex(0x00fa_fafa),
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
    0x003b_4048,
    0x00e0_6c75,
    0x0098_c379,
    0x00e5_c07b,
    0x0061_afef,
    0x00c6_78dd,
    0x0056_b6c2,
    0x00ab_b2bf,
    0x005c_6370,
    0x00f0_7f88,
    0x00b0_d98c,
    0x00f0_d08f,
    0x007c_c0ff,
    0x00d8_8cec,
    0x0070_cdd8,
    0x00ff_ffff,
];

/// Darker, to be read on a light background; "white" is a grey for the same reason.
const ANSI_LIGHT: [u32; 16] = [
    0x0038_3a42,
    0x00ca_1243,
    0x0042_8c2c,
    0x009a_6700,
    0x0040_6cd6,
    0x00a6_26a4,
    0x0001_7c9a,
    0x0069_6c77,
    0x004f_525e,
    0x00e4_5649,
    0x0050_a14f,
    0x00b4_7a00,
    0x0040_78f2,
    0x00b7_41b5,
    0x0001_84bc,
    0x0090_939c,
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
