// The theme of a visual, ported from Orca (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/shared/native-chat/visuals/native-chat-visual-theme.ts
//   src/shared/color/rgba-contrast.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The colors of the window as the variables a page styles itself with. On a dark ground the lines and chart
//! colors are brought to where they can be told from it.

use std::fmt::Write as _;

type Color = [f64; 3];

const CONNECTORS: [&str; 3] = ["--muted-foreground", "--border", "--chart-1"];
const STROKES: [&str; 7] = [
    "--muted-foreground",
    "--border",
    "--chart-1",
    "--chart-2",
    "--chart-3",
    "--chart-4",
    "--chart-5",
];

/// `#rrggbb` or `#rrggbbaa`, and its opacity.
fn parse(text: &str) -> Option<(Color, f64)> {
    let hex = text.strip_prefix('#')?;
    if !hex.is_ascii() || (hex.len() != 6 && hex.len() != 8) {
        return None;
    }
    let part = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok().map(f64::from);
    let alpha = if hex.len() == 8 { part(6)? / 255. } else { 1. };
    Some(([part(0)?, part(2)?, part(4)?], alpha))
}

fn mix(top: Color, bottom: Color, share: f64) -> Color {
    std::array::from_fn(|at| top[at].mul_add(share, bottom[at] * (1. - share)).round())
}

fn luminance(color: Color) -> f64 {
    let [r, g, b] = color.map(|part| {
        let part = part / 255.;
        if part <= 0.040_45 {
            part / 12.92
        } else {
            ((part + 0.055) / 1.055).powf(2.4)
        }
    });
    0.0722f64.mul_add(b, 0.2126f64.mul_add(r, 0.7152 * g))
}

fn contrast(a: Color, b: Color) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn readable(ink: Color, ground: Color, least: f64, others: &[Color]) -> Color {
    let (white, black) = ([255.; 3], [0.; 3]);
    let extreme = if contrast(white, ground) >= contrast(black, ground) {
        white
    } else {
        black
    };
    let (mut best, mut widest) = (extreme, 0.);
    // Both ways, so that even two white keys of a legend can come apart on a dark ground.
    for percent in (0..=100).step_by(2) {
        for target in [extreme, ground] {
            let candidate = if percent == 0 {
                ink
            } else {
                mix(target, ink, f64::from(percent) / 100.)
            };
            if contrast(candidate, ground) < least {
                continue;
            }
            let gap = others
                .iter()
                .map(|&other| contrast(candidate, other))
                .fold(f64::INFINITY, f64::min);
            if gap >= 1.2 {
                return candidate;
            }
            if gap > widest {
                (best, widest) = (candidate, gap);
            }
        }
    }
    best
}

fn hex(color: Color) -> String {
    color.iter().fold("#".to_owned(), |mut out, part| {
        // Each part is from 0 to 255.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let byte = *part as u8;
        let _ = write!(out, "{byte:02x}");
        out
    })
}

fn for_dark(tokens: &mut Vec<(String, String)>) {
    let get = |tokens: &[(String, String)], name: &str| {
        let value = tokens.iter().find(|(own, _)| own == name)?;
        parse(&value.1)
    };
    let Some((ground, alpha)) = get(tokens, "--background") else {
        return;
    };
    if alpha < 1. {
        return;
    }
    let mut connectors = Vec::new();
    for name in STROKES {
        let Some((color, alpha)) = get(tokens, name) else {
            continue;
        };
        let ink = mix(color, ground, alpha);
        let least = if matches!(name, "--muted-foreground" | "--border") {
            4.5
        } else {
            3.
        };
        let connector = CONNECTORS.contains(&name);
        let others: &[Color] = if connector { &connectors } else { &[] };
        let stroke = readable(ink, ground, least, others);
        if name == "--border" {
            tokens.push(("--diagram-line".to_owned(), hex(stroke)));
        } else if (hex(stroke) != hex(ink) || contrast(ink, ground) < least)
            && let Some(own) = tokens.iter_mut().find(|(own, _)| own == name)
        {
            own.1 = hex(stroke);
        }
        if connector {
            connectors.push(stroke);
        }
    }
}

/// Sequence diagrams often draw lifelines with the token of the borders.
const DIAGRAM_LINES: &str = "\n:where(\n  svg :is(.lifeline, .actor-line, .connector, [marker-start], \
[marker-end]),\n  svg:has(marker, [stroke-dasharray][stroke*=\"--chart-1\"], \
[stroke-dasharray][stroke*=\"--muted-foreground\"]) :is(line, path, polyline)\n):where([stroke*=\"--border\"]) \
{ stroke: var(--diagram-line) }";

/// The `:root` of a page with these tokens.
#[must_use]
pub fn theme_css(tokens: &[(&str, String)], dark: bool) -> String {
    let mut tokens: Vec<(String, String)> = tokens
        .iter()
        .map(|(name, value)| ((*name).to_owned(), value.clone()))
        .collect();
    if dark {
        for_dark(&mut tokens);
    }
    let scheme = if dark { "dark" } else { "light" };
    let mut css = format!(":root{{color-scheme:{scheme}");
    let mut lines = false;
    for (name, value) in &tokens {
        // Values land inside a style block, so what would end them is taken out.
        let clean: String = value.chars().filter(|c| !"{}<>;\\".contains(*c)).collect();
        if name.starts_with("--") && !clean.trim().is_empty() {
            let _ = write!(css, ";{name}:{}", clean.trim());
            lines |= name == "--diagram-line";
        }
    }
    css.push('}');
    if lines {
        css.push_str(DIAGRAM_LINES);
    }
    css
}

#[cfg(test)]
mod tests {
    use super::theme_css;

    #[test]
    fn on_a_dark_ground_a_faint_line_is_made_readable() {
        let tokens = [
            ("--background", "#101010ff".to_owned()),
            ("--border", "#202020ff".to_owned()),
            ("--x", "a;}b".to_owned()),
        ];
        let dark = theme_css(&tokens, true);
        assert!(
            dark.contains("--border:#202020ff") && dark.contains("--diagram-line:#"),
            "{dark}"
        );
        assert!(dark.contains("--x:ab"));
        assert!(!theme_css(&tokens, false).contains("--diagram-line"));
    }
}
