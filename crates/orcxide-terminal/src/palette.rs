//! The colors of the cells: a fixed dark theme until themes exist.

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

pub const FOREGROUND: Rgb = Rgb::hex(0x00d8_dee9);
pub const BACKGROUND: Rgb = Rgb::hex(0x001e_2127);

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

/// The color of an index of the 256 color table.
fn indexed(index: u8) -> Rgb {
    match index {
        0..=15 => Rgb::hex(ANSI[usize::from(index)]),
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
pub fn resolve(color: Color, overrides: &Colors) -> Rgb {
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
        Color::Indexed(i) => custom(usize::from(i)).unwrap_or_else(|| indexed(i)),
        Color::Named(name) => custom(name as usize).unwrap_or_else(|| named(name)),
    }
}

fn named(name: NamedColor) -> Rgb {
    let index = name as usize;
    match name {
        NamedColor::Background => BACKGROUND,
        // The dim colors are not told apart yet.
        _ => u8::try_from(index)
            .ok()
            .filter(|i| *i < 16)
            .map_or(FOREGROUND, indexed),
    }
}
