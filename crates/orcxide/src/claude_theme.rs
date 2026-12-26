// The theme that Claude Code is given from the colors of the terminal, when the theme of the user may be replaced and
// how it is put back are ported from Orca (https://github.com/stablyai/orca), commit 544803b9c:
//   src/main/claude/theme-sync/claude-code-theme.ts
//   src/main/claude/theme-sync/claude-code-theme-sync.ts
//   src/shared/terminal-themes/terminal-palette-rgba.ts
//   src/shared/color/rgba-contrast.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Claude Code in the colors of the terminal: a custom theme in its configuration directory, selected in its
//! settings. Only `dark`, `light`, `auto` or no theme at all are replaced; any other was picked on purpose.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use orcxide_terminal::{Palette, Rgb};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// How the settings of Claude Code name the theme.
const SELECTED: &str = "custom:orcxide";
const REPLACEABLE: [&str; 3] = ["dark", "light", "auto"];

/// What was replaced, to put it back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Taken {
    /// The configuration directory of Claude Code.
    pub dir: PathBuf,
    /// The theme its settings named; none where they named none.
    pub previous: Option<String>,
}

type Color = [f64; 3];

const BLACK: Color = [0.; 3];
const WHITE: Color = [255.; 3];

fn color(rgb: Rgb) -> Color {
    [rgb.r, rgb.g, rgb.b].map(f64::from)
}

/// `percent` of `a`, the rest of `b`.
fn mix(a: Color, b: Color, percent: f64) -> Color {
    let part = percent / 100.;
    [0, 1, 2].map(|i| b[i].mul_add(1. - part, a[i] * part))
}

fn luminance(color: Color) -> f64 {
    let [r, g, b] = color.map(|value| {
        let c = value / 255.;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    0.0722_f64.mul_add(b, 0.7152_f64.mul_add(g, 0.2126 * r))
}

fn contrast(a: Color, b: Color) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `color`, pushed toward black or white until it reads on every surface.
fn readable(color: Color, surfaces: &[Color], light: bool, minimum: f64) -> Color {
    let extreme = if light { BLACK } else { WHITE };
    (0..=20)
        .map(|step| mix(extreme, color, f64::from(step) * 5.))
        .find(|&c| surfaces.iter().all(|&s| contrast(c, s) >= minimum))
        .unwrap_or(extreme)
}

fn hex(color: Color) -> Value {
    // Parts of a color stay between 0 and 255.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let [r, g, b] = color.map(|part| part.round().clamp(0., 255.) as u8);
    Value::from(format!("#{r:02x}{g:02x}{b:02x}"))
}

/// The custom theme of Claude Code with the colors of the terminal.
pub fn theme(palette: &Palette) -> Value {
    /// Text must read; a hue that only tints a word or a border may read less.
    const TEXT: f64 = 4.5;
    const HUE: f64 = 3.;
    let background = color(palette.background());
    let foreground = color(palette.foreground());
    let light = contrast(WHITE, background) < contrast(BLACK, background);
    let named = |name: &str| palette.get(name).map_or(foreground, color);
    let tint = |name: &str, percent| mix(named(name), background, percent);
    let paled = |percent| mix(foreground, background, percent);
    let surfaces = [
        ("diffAdded", tint("green", 15.)),
        ("diffRemoved", tint("red", 15.)),
        ("diffAddedDimmed", tint("green", 8.)),
        ("diffRemovedDimmed", tint("red", 8.)),
        ("diffAddedWord", tint("green", 32.)),
        ("diffRemovedWord", tint("red", 32.)),
        ("userMessageBackground", paled(6.)),
        ("userMessageBackgroundHover", paled(10.)),
        ("bashMessageBackgroundColor", paled(6.)),
        ("memoryBackgroundColor", paled(6.)),
        ("rate_limit_empty", paled(20.)),
    ];
    let under: Vec<Color> = std::iter::once(background)
        .chain(surfaces.iter().map(|&(_, c)| c))
        .collect();
    let text = readable(foreground, &under, light, TEXT);
    let on_background = |c, minimum| readable(c, &[background], light, minimum);
    let hue = |name: &str| on_background(named(name), HUE);
    let shimmer = |c| on_background(mix(text, c, 35.), HUE);
    let accent = ["blue", "bright_blue"]
        .into_iter()
        .map(named)
        .find(|&c| contrast(c, background) >= HUE)
        .map(|c| on_background(c, HUE));
    let mut overrides = Map::new();
    let mut set = |name: &str, color: Color| overrides.insert(name.to_owned(), hex(color));
    if let Some(accent) = accent {
        for name in [
            "claude",
            "promptBorder",
            "rate_limit_fill",
            "briefLabelClaude",
        ] {
            set(name, accent);
        }
        for name in ["claudeShimmer", "promptBorderShimmer"] {
            set(name, shimmer(accent));
        }
    }
    for (name, from) in [
        ("permission", "blue"),
        ("suggestion", "cyan"),
        ("planMode", "cyan"),
        ("ide", "bright_cyan"),
        ("remember", "yellow"),
        ("warning", "yellow"),
        ("autoAccept", "yellow"),
        ("briefLabelYou", "yellow"),
        ("success", "green"),
        ("error", "red"),
        ("merged", "magenta"),
        ("bashBorder", "bright_magenta"),
    ] {
        set(name, hue(from));
    }
    set("permissionShimmer", shimmer(hue("blue")));
    set("warningShimmer", shimmer(hue("yellow")));
    set("text", text);
    set("inverseText", background);
    set("inactive", on_background(paled(60.), TEXT));
    set("inactiveShimmer", on_background(paled(75.), TEXT));
    set("subtle", on_background(paled(35.), HUE));
    for (name, surface) in surfaces {
        set(name, surface);
    }
    // Selected text keeps the highlight of Claude Code where that of the terminal would hide it.
    let selection = color(palette.selection_background());
    if contrast(text, selection) >= TEXT {
        set("selectionBg", selection);
    }
    json!({ "name": "orcxide", "base": if light { "light" } else { "dark" }, "overrides": overrides })
}

/// What is in the settings of Claude Code; nothing for a file that is not there.
fn settings(dir: &Path) -> Result<Map<String, Value>, String> {
    let file = dir.join("settings.json");
    match std::fs::read(&file) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", file.display()))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Map::new()),
        Err(error) => Err(format!("{}: {error}", file.display())),
    }
}

/// Replace a file at once, so that Claude Code never reads half of it; a link is followed to what it names.
fn replace(file: &Path, value: &Value) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("{}: {error}", file.display());
    let target = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    let content = format!("{value:#}\n");
    if std::fs::read_to_string(&target).is_ok_and(|there| there == content) {
        return Ok(());
    }
    let new = target.with_extension(format!("orcxide-{}.tmp", std::process::id()));
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(failed)?;
    }
    std::fs::write(&new, content).map_err(failed)?;
    // Its own permissions stay.
    if let Ok(metadata) = std::fs::metadata(&target) {
        std::fs::set_permissions(&new, metadata.permissions()).map_err(failed)?;
    }
    std::fs::rename(&new, &target).map_err(failed)
}

fn theme_file(dir: &Path) -> PathBuf {
    dir.join("themes/orcxide.json")
}

/// Give Claude Code `theme`, and select it where `taken` says it was before or the theme there may be replaced.
/// What was chosen in Claude Code since stays.
pub fn apply(dir: &Path, theme: &Value, taken: &mut Option<Taken>) -> Result<(), String> {
    if !dir.is_dir() {
        return Ok(());
    }
    // The file goes first, so that the settings never name a theme that cannot be loaded.
    replace(&theme_file(dir), theme)?;
    let mut settings = settings(dir)?;
    if taken.is_some() {
        return Ok(());
    }
    let previous = match settings.get("theme") {
        None => None,
        Some(Value::String(name)) if REPLACEABLE.contains(&name.as_str()) => Some(name.clone()),
        Some(_) => return Ok(()),
    };
    settings.insert("theme".to_owned(), SELECTED.into());
    replace(&dir.join("settings.json"), &settings.into())?;
    *taken = Some(Taken {
        dir: dir.to_owned(),
        previous,
    });
    Ok(())
}

/// Put the theme that was replaced back into the settings. The record stays while they cannot be read or written.
pub fn restore(taken: &mut Option<Taken>) -> Result<(), String> {
    let Some(was) = taken.as_ref() else {
        return Ok(());
    };
    if was.dir.is_dir() {
        let mut settings = settings(&was.dir)?;
        if settings.get("theme").and_then(Value::as_str) == Some(SELECTED) {
            match &was.previous {
                Some(name) => settings.insert("theme".to_owned(), name.as_str().into()),
                None => settings.remove("theme"),
            };
            replace(&was.dir.join("settings.json"), &settings.into())?;
            // What runs already shows the theme file: it is given the look of what was there.
            let base = match was.previous.as_deref() {
                Some("light") => "light",
                _ => "dark",
            };
            let released = json!({ "name": "orcxide", "base": base, "overrides": {} });
            replace(&theme_file(&was.dir), &released)?;
        }
    }
    *taken = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    use orcxide_terminal::Scheme;

    use super::*;

    fn read(dir: &Path) -> Value {
        Value::Object(settings(dir).expect("settings"))
    }

    #[test]
    fn a_usual_theme_is_replaced_and_put_back_and_a_picked_one_is_left() {
        let dir = std::env::temp_dir().join(format!("orcxide-claude-theme-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("created");
        let file = dir.join("settings.json");
        std::fs::write(&file, r#"{"theme":"light","model":"x"}"#).expect("written");
        let colors = theme(&Palette::of(Scheme::Dark));
        assert_eq!(colors["base"], "dark");
        let mut taken = None;
        apply(&dir, &colors, &mut taken).expect("applied");
        assert_eq!(read(&dir), json!({"theme": SELECTED, "model": "x"}));
        assert!(theme_file(&dir).is_file());
        restore(&mut taken).expect("restored");
        assert_eq!(read(&dir), json!({"theme": "light", "model": "x"}));
        assert_eq!(taken, None);

        // One picked in Claude Code meanwhile stays, and is not replaced again.
        apply(&dir, &colors, &mut taken).expect("applied");
        std::fs::write(&file, r#"{"theme":"dark-daltonized"}"#).expect("written");
        apply(&dir, &colors, &mut taken).expect("applied");
        restore(&mut taken).expect("restored");
        assert_eq!(read(&dir), json!({"theme": "dark-daltonized"}));
        apply(&dir, &colors, &mut taken).expect("applied");
        assert_eq!(taken, None);

        // Settings that cannot be read are not written over.
        std::fs::write(&file, "{").expect("written");
        assert!(apply(&dir, &colors, &mut taken).is_err());
        assert_eq!(std::fs::read_to_string(&file).expect("there"), "{");
        std::fs::remove_dir_all(&dir).expect("removed");
    }

    #[test]
    fn the_text_reads_on_the_background_of_every_theme() {
        for name in Palette::themes() {
            let palette = Palette::theme(name).expect("theme");
            let theme = theme(&palette);
            let text = theme["overrides"]["text"].as_str().expect("text");
            let part = |at| u8::from_str_radix(&text[at..at + 2], 16).expect("hex");
            let text = color(Rgb {
                r: part(1),
                g: part(3),
                b: part(5),
            });
            assert!(contrast(text, color(palette.background())) >= 4.5, "{name}");
        }
    }
}
