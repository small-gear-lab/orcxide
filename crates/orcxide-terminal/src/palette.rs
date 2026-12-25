//! The colors of the cells: a built-in theme, dark or light, with what the user changed.
//!
//! The two default themes and the built-in ones are those of Orca: see [`crate::themes`].

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor};

use crate::themes::THEMES;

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

    /// The color that `#rrggbb` names.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let digits = text.strip_prefix('#')?;
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(digits, 16).ok().map(Self::hex)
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
    /// The theme of the scheme unless another is chosen.
    #[must_use]
    pub const fn theme(self) -> &'static str {
        match self {
            Self::Dark => "Ghostty Default Style Dark",
            Self::Light => "Builtin Tango Light",
        }
    }
}

/// The names of the colors of a theme that can be changed.
pub const COLORS: [&str; 22] = [
    "background",
    "foreground",
    "cursor",
    "cursor_accent",
    "selection_background",
    "selection_foreground",
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright_black",
    "bright_red",
    "bright_green",
    "bright_yellow",
    "bright_blue",
    "bright_magenta",
    "bright_cyan",
    "bright_white",
];

/// The first of the 16 ANSI colors in [`COLORS`].
const ANSI: usize = 6;

/// The colors that a terminal is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    colors: [Rgb; COLORS.len()],
    /// Bold text in one of the eight base ANSI colors is drawn in its bright one, as xterm and Orca do.
    pub bold_is_bright: bool,
}

impl Default for Palette {
    fn default() -> Self {
        Self::of(Scheme::Dark)
    }
}

impl Palette {
    /// The built-in theme of this name.
    #[must_use]
    pub fn theme(name: &str) -> Option<Self> {
        THEMES
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, colors)| Self {
                colors: colors.map(Rgb::hex),
                bold_is_bright: true,
            })
    }

    /// The names of the built-in themes.
    pub fn themes() -> impl Iterator<Item = &'static str> {
        THEMES.iter().map(|&(name, _)| name)
    }

    /// The theme of a scheme unless another is chosen.
    #[must_use]
    pub fn of(scheme: Scheme) -> Self {
        // The test of the themes holds that both are there.
        Self::theme(scheme.theme()).unwrap_or(Self {
            colors: [Rgb::hex(0); COLORS.len()],
            bold_is_bright: true,
        })
    }

    /// The color of this name of [`COLORS`].
    #[must_use]
    pub fn get(&self, name: &str) -> Option<Rgb> {
        let at = COLORS.iter().position(|known| *known == name)?;
        Some(self.colors[at])
    }

    /// Change the color of this name; nothing for a name that is none of [`COLORS`].
    pub fn set(&mut self, name: &str, color: Rgb) {
        if let Some(at) = COLORS.iter().position(|known| *known == name) {
            self.colors[at] = color;
        }
    }

    #[must_use]
    pub const fn background(&self) -> Rgb {
        self.colors[0]
    }

    #[must_use]
    pub const fn foreground(&self) -> Rgb {
        self.colors[1]
    }

    #[must_use]
    pub const fn cursor(&self) -> Rgb {
        self.colors[2]
    }

    /// The color of the character under a block cursor.
    #[must_use]
    pub const fn cursor_accent(&self) -> Rgb {
        self.colors[3]
    }

    #[must_use]
    pub const fn selection_background(&self) -> Rgb {
        self.colors[4]
    }

    #[must_use]
    pub const fn selection_foreground(&self) -> Rgb {
        self.colors[5]
    }

    const fn ansi(&self, index: u8) -> Rgb {
        self.colors[ANSI + index as usize]
    }
}

/// The color of an index of the 256 color table.
fn indexed(index: u8, palette: &Palette) -> Rgb {
    match index {
        0..=15 => palette.ansi(index),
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

/// The color of bold text: the bright one of the eight base colors, and any other as it is.
#[must_use]
pub fn brightened(color: Color) -> Color {
    match color {
        Color::Named(name) if (name as usize) < 8 => Color::Named(name.to_bright()),
        Color::Indexed(index) if index < 8 => Color::Indexed(index + 8),
        other => other,
    }
}

/// The color of a cell. What the program redefined (OSC 4, 10, 11) wins over the theme.
pub fn resolve(color: Color, overrides: &Colors, palette: &Palette) -> Rgb {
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
        Color::Indexed(i) => custom(usize::from(i)).unwrap_or_else(|| indexed(i, palette)),
        Color::Named(name) => custom(name as usize).unwrap_or_else(|| named(name, palette)),
    }
}

fn named(name: NamedColor, palette: &Palette) -> Rgb {
    let index = name as usize;
    match name {
        NamedColor::Background => palette.background(),
        // The dim colors are not told apart yet.
        _ => u8::try_from(index)
            .ok()
            .filter(|i| *i < 16)
            .map_or_else(|| palette.foreground(), |i| indexed(i, palette)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_scheme_has_its_own_named_colors() {
        for scheme in [Scheme::Dark, Scheme::Light] {
            let palette = Palette::theme(scheme.theme()).expect("a theme");
            let none = Colors::default();
            let resolve = |color| resolve(color, &none, &palette);
            assert_eq!(
                resolve(Color::Named(NamedColor::Background)),
                palette.background()
            );
            assert_eq!(
                resolve(Color::Named(NamedColor::Foreground)),
                palette.foreground()
            );
            assert_eq!(resolve(Color::Indexed(1)), palette.get("red").expect("red"));
            // Past the sixteen, a number is the same colour in both.
            assert_eq!(resolve(Color::Indexed(232)), Rgb::hex(0x0008_0808));
        }
        assert_ne!(
            Palette::of(Scheme::Dark).background(),
            Palette::of(Scheme::Light).background()
        );
    }

    #[test]
    fn bold_text_takes_the_bright_of_the_base_colors_only() {
        assert_eq!(
            brightened(Color::Named(NamedColor::Red)),
            Color::Named(NamedColor::BrightRed)
        );
        assert_eq!(brightened(Color::Indexed(7)), Color::Indexed(15));
        for other in [
            Color::Indexed(8),
            Color::Indexed(200),
            Color::Named(NamedColor::Foreground),
            Color::Named(NamedColor::BrightRed),
        ] {
            assert_eq!(brightened(other), other);
        }
    }

    #[test]
    fn a_color_is_changed_by_its_name() {
        let mut palette = Palette::default();
        let red = Rgb::parse("#FF0000").expect("a color");
        palette.set("bright_white", red);
        assert_eq!(palette.get("bright_white"), Some(red));
        assert_eq!(Rgb::parse("#ff00"), None);
        assert_eq!(Rgb::parse("#+f0000"), None);
        assert_eq!(Rgb::parse("ff0000"), None);
    }
}
