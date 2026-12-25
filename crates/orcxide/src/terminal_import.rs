// The import of the themes of Warp is a port of parts of Orca (https://github.com/stablyai/orca),
// commit 482c3f7633df:
//   src/main/warp-themes/ (discovery, parser)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
//
// The import of the settings of Ghostty and Kitty is a port of parts of Orca (https://github.com/stablyai/orca),
// commit f1b33602821c:
//   src/main/ghostty/ (discovery, parser, mapper, theme resolution)
//   src/main/kitty/ (discovery, parser, mapper)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the config of Ghostty or of Kitty, or a theme of Warp, says, as settings of orcxide.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use orcxide_terminal::{Palette, Rgb};

use crate::config::FontConfig;
use crate::i18n::trf;

/// Whose config is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Ghostty,
    Kitty,
    /// One theme of Warp, or a YAML file in its format.
    Warp,
}

/// Where the configs are.
#[derive(Debug, Clone, Default)]
pub struct Places {
    pub home: Option<PathBuf>,
    /// `$XDG_CONFIG_HOME`.
    pub config_home: Option<PathBuf>,
    /// `$KITTY_CONFIG_DIRECTORY`.
    pub kitty: Option<PathBuf>,
    /// Where the themes that come with Ghostty are.
    pub ghostty_themes: Option<PathBuf>,
    /// `$XDG_DATA_HOME`, or `~/.local/share`.
    pub data_home: Option<PathBuf>,
}

impl Places {
    /// Those of the user; none in a test, which must not read what is theirs.
    pub fn of_user() -> Self {
        if cfg!(test) {
            return Self::default();
        }
        let path = |name| {
            std::env::var_os(name)
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        };
        Self {
            home: path("HOME"),
            config_home: path("XDG_CONFIG_HOME"),
            kitty: path("KITTY_CONFIG_DIRECTORY"),
            ghostty_themes: Some("/usr/share/ghostty/themes".into()),
            data_home: path("XDG_DATA_HOME")
                .filter(|data| data.is_absolute())
                .or_else(|| path("HOME").map(|home| home.join(".local/share"))),
        }
    }

    fn config(&self) -> Option<PathBuf> {
        self.config_home
            .clone()
            .or_else(|| self.home.as_ref().map(|home| home.join(".config")))
    }

    /// The files of the config of `source` that are there.
    pub fn found(&self, source: Source) -> Vec<PathBuf> {
        if source == Source::Warp {
            return self.data_home.as_deref().map_or_default(warp_themes);
        }
        let files = match source {
            // A later file stands over an earlier one.
            Source::Ghostty => self
                .config()
                .map(|config| config.join("ghostty"))
                .map(|ghostty| vec![ghostty.join("config"), ghostty.join("config.ghostty")]),
            Source::Kitty => self
                .kitty
                .clone()
                .or_else(|| self.config().map(|config| config.join("kitty")))
                .map(|kitty| vec![kitty.join("kitty.conf")]),
            Source::Warp => None,
        };
        files
            .unwrap_or_default()
            .into_iter()
            .filter(|file| file.is_file())
            .collect()
    }
}

/// The settings that a config gives.
#[derive(Debug, Default)]
pub struct Imported {
    /// Keys of the settings file, with what they get.
    pub set: BTreeMap<&'static str, toml_edit::Value>,
    /// Colors of the dark theme and of the light one, by the names of the settings.
    pub colors: BTreeMap<&'static str, String>,
    pub colors_light: BTreeMap<&'static str, String>,
    /// What the config says that orcxide has no setting for.
    pub left: Vec<String>,
}

impl Imported {
    pub fn is_empty(&self) -> bool {
        self.set.is_empty() && self.colors.is_empty() && self.colors_light.is_empty()
    }

    fn leave(&mut self, what: &str) {
        if !self.left.iter().any(|known| known == what) {
            self.left.push(what.to_owned());
        }
    }

    fn put(&mut self, key: &'static str, value: impl Into<toml_edit::Value>) {
        self.set.insert(key, value.into());
    }

    fn color(&mut self, name: &'static str, said: &str, what: &str) {
        match color(said) {
            Some(color) => {
                self.colors.insert(name, color.clone());
                self.colors_light.insert(name, color);
            }
            None => self.leave(what),
        }
    }

    /// A number between `range`; what is none is left out.
    fn number(&mut self, key: &'static str, said: &str, range: (f64, f64), what: &str) {
        match said.parse::<f64>().ok().filter(|n| n.is_finite()) {
            Some(number) => {
                let number = (number.clamp(range.0, range.1) * 100.0).round() / 100.0;
                #[allow(clippy::cast_possible_truncation)]
                let whole = number as i64;
                #[allow(clippy::cast_precision_loss)]
                if (whole as f64 - number).abs() < f64::EPSILON {
                    self.put(key, whole);
                } else {
                    self.put(key, number);
                }
            }
            None => self.leave(what),
        }
    }
}

/// `#rrggbb` for a color written with or without the `#`, with six digits or three.
fn color(said: &str) -> Option<String> {
    let digits = said.strip_prefix('#').unwrap_or(said);
    let long = match digits.len() {
        3 => digits.chars().flat_map(|c| [c, c]).collect(),
        _ => digits.to_owned(),
    };
    let text = format!("#{}", long.to_lowercase());
    Rgb::parse(&text).map(|_| text)
}

/// Read what `files` of `source` say.
///
/// # Errors
///
/// A file cannot be read, or is larger than a config is.
pub fn read(source: Source, files: &[PathBuf], places: &Places) -> Result<Imported, String> {
    if source == Source::Warp {
        let file = files
            .first()
            .ok_or_else(|| trf("{}: too large to import", &[""]))?;
        return warp(&text_of(file)?).map_err(|problem| format!("{}: {problem}", file.display()));
    }
    let mut lines = Vec::new();
    for file in files {
        match source {
            Source::Warp => {}
            Source::Ghostty => lines.extend(ghostty_lines(&text_of(file)?)),
            Source::Kitty => kitty_lines(file, &mut lines, &mut 0)?,
        }
    }
    Ok(match source {
        Source::Ghostty => ghostty(&lines, places),
        Source::Kitty => kitty(&lines),
        Source::Warp => Imported::default(),
    })
}

/// The largest config that is read, and the most files that one is made of.
const LARGEST: u64 = 4 * 1024 * 1024;
const MOST_FILES: usize = 64;

fn text_of(file: &Path) -> Result<String, String> {
    let said = |error| format!("{}: {error}", file.display());
    let size = fs::metadata(file).map_err(said)?.len();
    if size > LARGEST {
        return Err(trf(
            "{}: too large to import",
            &[&file.display().to_string()],
        ));
    }
    fs::read_to_string(file).map_err(said)
}

type Line = (String, String);

/// The keys and the values of a config of Ghostty: `key = value`, and lines that start with `#` are comments.
fn ghostty_lines(text: &str) -> Vec<Line> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (key, value) = line.split_once('=').unwrap_or((line, "true"));
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(value);
            (key.trim().to_owned(), value.to_owned())
        })
        .collect()
}

fn ghostty(lines: &[Line], places: &Places) -> Imported {
    let mut imported = Imported::default();
    // The colors of a theme are under those that the config names itself.
    if let Some((_, theme)) = lines.iter().rfind(|(key, _)| key == "theme") {
        ghostty_theme(&mut imported, theme, places);
    }
    let mut families = Vec::new();
    for (key, value) in lines {
        match key.as_str() {
            "theme" => {}
            // An empty one starts the list again.
            "font-family" if value.is_empty() => families.clear(),
            "font-family" => families.push(value.clone()),
            "split-divider-color" => match color(value) {
                Some(color) => {
                    imported.put("terminal.divider_color_dark", color.clone());
                    imported.put("terminal.divider_color_light", color);
                }
                None => imported.leave(key),
            },
            _ => ghostty_line(&mut imported, key, value),
        }
    }
    if let Some((first, rest)) = families.split_first() {
        imported.put("font.family", first.as_str());
        if !rest.is_empty() {
            imported.leave("font-family (more than one)");
        }
    }
    imported
}

fn ghostty_line(imported: &mut Imported, key: &str, value: &str) {
    let flag = value == "true";
    match key {
        "font-size" => imported.number("font.size", value, (1.0, 200.0), key),
        "font-weight" => imported.number("font.weight", value, (100.0, 900.0), key),
        "adjust-cell-height" => {
            let percent = value.strip_suffix('%').and_then(|v| v.parse::<f64>().ok());
            match percent {
                Some(percent) => {
                    let usual = f64::from(FontConfig::default().line_height);
                    let height = usual * (1.0 + percent / 100.0);
                    let said = height.to_string();
                    imported.number("font.line_height", &said, (1.0, 3.0), key);
                }
                None => imported.leave(key),
            }
        }
        "cursor-style" if ["bar", "block", "underline"].contains(&value) => {
            imported.put("terminal.cursor_style", value);
        }
        "cursor-style-blink" => imported.put("terminal.cursor_blink", flag),
        "cursor-opacity" => {
            imported.number("terminal.cursor_opacity", value, (0.0, 1.0), key);
        }
        "mouse-hide-while-typing" => imported.put("terminal.hide_mouse_while_typing", flag),
        "focus-follows-mouse" => imported.put("terminal.focus_follows_mouse", flag),
        "window-padding-x" => padding(imported, "terminal.padding_x", value, key),
        "window-padding-y" => padding(imported, "terminal.padding_y", value, key),
        "unfocused-split-opacity" => {
            let value = if value.is_empty() { "0.7" } else { value };
            imported.number("terminal.inactive_pane_opacity", value, (0.15, 1.0), key);
        }
        "palette" => match value.split_once('=') {
            Some((number, said)) => palette(imported, number.trim(), said.trim(), key),
            None => imported.leave(key),
        },
        "background" => imported.color("background", value, key),
        "foreground" => imported.color("foreground", value, key),
        "cursor-color" => imported.color("cursor", value, key),
        "cursor-text" => imported.color("cursor_accent", value, key),
        "selection-background" => imported.color("selection_background", value, key),
        "selection-foreground" => imported.color("selection_foreground", value, key),
        _ => imported.leave(key),
    }
}

/// One of the sixteen colors, by its number.
fn palette(imported: &mut Imported, number: &str, said: &str, what: &str) {
    let name = number
        .parse::<usize>()
        .ok()
        .filter(|&n| n < 16)
        .and_then(|n| orcxide_terminal::COLORS.get(n + 6));
    match name {
        Some(name) => imported.color(name, said, what),
        None => imported.leave(what),
    }
}

/// One number, or two for the two sides, whose mean is taken.
fn padding(imported: &mut Imported, key: &'static str, value: &str, what: &str) {
    let sides: Vec<f64> = value
        .split(',')
        .filter_map(|side| side.trim().parse().ok())
        .collect();
    if sides.is_empty() {
        imported.leave(what);
        return;
    }
    #[allow(clippy::cast_precision_loss)]
    let mean = (sides.iter().sum::<f64>() / sides.len() as f64).round();
    imported.number(key, &mean.to_string(), (0.0, 512.0), what);
}

/// `name`, or `light:name,dark:name`. A theme that orcxide has is chosen; the colors of a theme file are copied.
fn ghostty_theme(imported: &mut Imported, said: &str, places: &Places) {
    let slot = |mode: &str| {
        said.split(',')
            .find_map(|part| part.trim().strip_prefix(mode))
    };
    let (dark, light) = match (slot("dark:"), slot("light:")) {
        (None, None) => (Some(said), None),
        both => both,
    };
    for (name, key, is_light) in [
        (dark, "terminal.theme_dark", false),
        (light, "terminal.theme_light", true),
    ] {
        let Some(name) = name.map(str::trim) else {
            continue;
        };
        if Palette::theme(name).is_some() {
            imported.put(key, name);
            continue;
        }
        let own = places.config().map(|c| c.join("ghostty/themes"));
        let file = [own, places.ghostty_themes.clone()]
            .into_iter()
            .flatten()
            .map(|dir| dir.join(name))
            .chain(Path::new(name).is_absolute().then(|| PathBuf::from(name)))
            .find(|file| file.is_file());
        let Some(text) = file.and_then(|file| text_of(&file).ok()) else {
            imported.leave(&format!("theme {name}"));
            continue;
        };
        let mut theme = Imported::default();
        for (key, value) in ghostty_lines(&text) {
            ghostty_line(&mut theme, &key, &value);
        }
        if is_light {
            imported.colors_light.extend(theme.colors_light);
        } else {
            // With one theme, both modes have it.
            if light.is_none() {
                imported.colors_light.extend(theme.colors_light);
            }
            imported.colors.extend(theme.colors);
        }
    }
}

/// The keys and the values of a config of Kitty, with those of the files that it includes: `key value`, and a line
/// that starts with `\` goes on the line before.
fn kitty_lines(file: &Path, lines: &mut Vec<Line>, read: &mut usize) -> Result<(), String> {
    *read += 1;
    if *read > MOST_FILES {
        return Ok(());
    }
    let mut whole: Vec<String> = Vec::new();
    for line in text_of(file)?.lines() {
        match (line.trim_start().strip_prefix('\\'), whole.last_mut()) {
            (Some(rest), Some(before)) => before.push_str(rest),
            _ => whole.push(line.trim().to_owned()),
        }
    }
    // Where the files that it includes are.
    let from = file.parent().unwrap_or_else(|| Path::new("/"));
    for line in whole {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once(char::is_whitespace).unwrap_or((&line, ""));
        let value = value.trim();
        match key {
            "include" => {
                let path = from.join(value);
                // One that is not there is passed over, as Kitty does.
                if path.is_file() {
                    kitty_lines(&path, lines, read)?;
                }
            }
            "globinclude" => {
                for path in matching(from, value) {
                    kitty_lines(&path, lines, read)?;
                }
            }
            _ => lines.push((key.to_owned(), value.to_owned())),
        }
    }
    Ok(())
}

/// The files under `from` that a pattern with one `*` in the name names.
fn matching(from: &Path, pattern: &str) -> Vec<PathBuf> {
    let pattern = from.join(pattern);
    let (Some(dir), Some(name)) = (pattern.parent(), pattern.file_name()) else {
        return Vec::new();
    };
    let name = name.to_string_lossy();
    let Some((start, end)) = name.split_once('*') else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            let file = entry.file_name();
            let file = file.to_string_lossy();
            file.len() >= start.len() + end.len() && file.starts_with(start) && file.ends_with(end)
        })
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    found.sort();
    found
}

fn kitty(lines: &[Line]) -> Imported {
    let mut imported = Imported::default();
    for (key, value) in lines {
        match key.as_str() {
            "foreground" => imported.color("foreground", value, key),
            "background" => imported.color("background", value, key),
            "cursor" => imported.color("cursor", value, key),
            "cursor_text_color" => imported.color("cursor_accent", value, key),
            "selection_foreground" => imported.color("selection_foreground", value, key),
            "selection_background" => imported.color("selection_background", value, key),
            "font_family" => kitty_family(&mut imported, value),
            "font_size" => imported.number("font.size", value, (1.0, 200.0), key),
            "cursor_shape" => match value.as_str() {
                "block" => imported.put("terminal.cursor_style", "block"),
                "beam" => imported.put("terminal.cursor_style", "bar"),
                "underline" => imported.put("terminal.cursor_style", "underline"),
                _ => imported.leave(key),
            },
            "cursor_blink_interval" => {
                let never = value.parse::<f64>().is_ok_and(|n| n == 0.0);
                imported.put("terminal.cursor_blink", !never);
            }
            "window_padding_width" => kitty_padding(&mut imported, value, key),
            _ => match key.strip_prefix("color") {
                Some(number) => palette(&mut imported, number, value, key),
                None => imported.leave(key),
            },
        }
    }
    imported
}

/// A name, or `family="name" …`.
fn kitty_family(imported: &mut Imported, value: &str) {
    let quotes = ['"', '\''];
    let family = value.split_once("family=").map_or(value, |(_, rest)| {
        let mut words = match rest.strip_prefix(quotes) {
            Some(inside) => return inside.split(quotes).next().unwrap_or(""),
            None => rest.split_whitespace(),
        };
        words.next().unwrap_or("")
    });
    if !["", "monospace", "auto"].contains(&family) {
        imported.put("font.family", family);
    }
}

/// One to four widths, in the order of CSS: top, right, bottom, left.
fn kitty_padding(imported: &mut Imported, value: &str, what: &str) {
    let sides: Vec<f64> = value
        .split_whitespace()
        .filter_map(|side| side.parse().ok())
        .collect();
    let (x, y) = match sides[..] {
        [all] => (all, all),
        [y, x] => (x, y),
        [top, x, bottom] => (x, f64::midpoint(top, bottom)),
        [top, right, bottom, left] => (f64::midpoint(left, right), f64::midpoint(top, bottom)),
        _ => {
            imported.leave(what);
            return;
        }
    };
    imported.number(
        "terminal.padding_x",
        &x.round().to_string(),
        (0.0, 512.0),
        what,
    );
    imported.number(
        "terminal.padding_y",
        &y.round().to_string(),
        (0.0, 512.0),
        what,
    );
}

/// The theme files of the installations of Warp under `data`.
fn warp_themes(data: &Path) -> Vec<PathBuf> {
    let entries = |directory: &Path| {
        let read = fs::read_dir(directory).into_iter().flatten();
        let mut found: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).collect();
        found.sort();
        found
    };
    let mut themes = Vec::new();
    for installed in entries(data) {
        let name = installed.file_name().unwrap_or_default().to_string_lossy();
        if !name.starts_with("warp-") {
            continue;
        }
        // Themes may be kept in directories of their own, one level down.
        for path in entries(&installed.join("themes")) {
            let inside = if path.is_dir() {
                entries(&path)
            } else {
                vec![path]
            };
            themes.extend(inside.into_iter().filter(|file| {
                let yaml = file.extension().is_some_and(|e| e == "yaml" || e == "yml");
                yaml && file.is_file()
            }));
        }
    }
    themes.truncate(MOST_FILES);
    themes
}

const WARP_COLORS: [(&str, &str, &str); 8] = [
    ("black", "black", "bright_black"),
    ("red", "red", "bright_red"),
    ("green", "green", "bright_green"),
    ("yellow", "yellow", "bright_yellow"),
    ("blue", "blue", "bright_blue"),
    ("magenta", "magenta", "bright_magenta"),
    ("cyan", "cyan", "bright_cyan"),
    ("white", "white", "bright_white"),
];

/// A theme of Warp. A gradient gives its first color. The colors go to the light theme when the background is
/// light, else to the dark one.
fn warp(text: &str) -> Result<Imported, String> {
    let theme: serde_json::Value =
        serde_saphyr::from_str(text).map_err(|error| error.to_string())?;
    let mut imported = Imported::default();
    let mut colors = BTreeMap::new();
    let read = |value: &serde_json::Value| {
        value.as_str().and_then(color).or_else(|| {
            let sides = ["top", "bottom", "left", "right"].iter();
            sides
                .filter_map(|side| value[side].as_str())
                .find_map(color)
        })
    };
    for (name, said) in [
        ("background", "background"),
        ("foreground", "foreground"),
        ("cursor", "cursor"),
    ] {
        let mut found = read(&theme[said]);
        if found.is_none() && name == "cursor" {
            found = read(&theme["accent"]);
        }
        colors.extend(found.map(|found| (name, found)));
    }
    for (said, normal, bright) in WARP_COLORS {
        for (set, name) in [("normal", normal), ("bright", bright)] {
            let found = theme["terminal_colors"][set][said].as_str().and_then(color);
            colors.extend(found.map(|found| (name, found)));
        }
    }
    let ansi = WARP_COLORS
        .iter()
        .any(|(_, normal, bright)| colors.contains_key(normal) || colors.contains_key(bright));
    let (Some(background), true, true) = (
        colors.get("background").and_then(|c| Rgb::parse(c)),
        colors.contains_key("foreground"),
        ansi,
    ) else {
        return Ok(imported);
    };
    for unsupported in ["background_image", "background_gradient"] {
        if !theme[unsupported].is_null() {
            imported.leave(unsupported);
        }
    }
    let lightness = u32::from(background.r) * 299
        + u32::from(background.g) * 587
        + u32::from(background.b) * 114;
    if lightness > 128_000 {
        imported.colors_light = colors;
    } else {
        imported.colors = colors;
    }
    Ok(imported)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{Places, Source, read};

    fn said(imported: &super::Imported, key: &str) -> Option<String> {
        imported
            .set
            .get(key)
            .map(|v| v.to_string().trim().to_owned())
    }

    #[test]
    fn the_config_of_ghostty_becomes_settings() {
        let root = std::env::temp_dir().join(format!("orcxide-ghostty-{}", std::process::id()));
        let ghostty = root.join(".config/ghostty");
        fs::create_dir_all(ghostty.join("themes")).unwrap();
        fs::write(
            ghostty.join("themes/mine"),
            "background = 101010\npalette = 1=#aa0000\n",
        )
        .unwrap();
        fs::write(
            ghostty.join("config"),
            "# a comment\ntheme = mine\nfont-family = \"Iosevka\"\nfont-size = 15\n\
             window-padding-x = 2,6\nbackground = #202020\nfocus-follows-mouse\n\
             unfocused-split-opacity = 0.05\nbold-color = #fff\n",
        )
        .unwrap();
        fs::write(ghostty.join("config.ghostty"), "font-size = 16\n").unwrap();
        let places = Places {
            home: Some(root.clone()),
            ..Places::default()
        };

        let files = places.found(Source::Ghostty);
        let imported = read(Source::Ghostty, &files, &places).unwrap();

        assert_eq!(
            said(&imported, "font.family").as_deref(),
            Some("\"Iosevka\"")
        );
        assert_eq!(said(&imported, "font.size").as_deref(), Some("16"));
        assert_eq!(said(&imported, "terminal.padding_x").as_deref(), Some("4"));
        assert_eq!(
            said(&imported, "terminal.focus_follows_mouse").as_deref(),
            Some("true")
        );
        assert_eq!(
            said(&imported, "terminal.inactive_pane_opacity").as_deref(),
            Some("0.15")
        );
        assert_eq!(imported.colors["background"], "#202020");
        assert_eq!(imported.colors["red"], "#aa0000");
        assert_eq!(imported.left, ["bold-color"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_config_of_kitty_and_what_it_includes_become_settings() {
        let root = std::env::temp_dir().join(format!("orcxide-kitty-{}", std::process::id()));
        fs::create_dir_all(root.join("more")).unwrap();
        fs::write(
            root.join("kitty.conf"),
            "font_family family=\"Fira Code\" style=Regular\ncursor_shape beam\n\
             include theme.conf\nglobinclude more/*.conf\nwindow_padding_width 2 4\n\
             map ctrl+a\n  \\ new_window\n",
        )
        .unwrap();
        fs::write(
            root.join("theme.conf"),
            "color0 #000\ncursor_blink_interval 0\n",
        )
        .unwrap();
        fs::write(root.join("more/a.conf"), "font_size 13.5\n").unwrap();
        let places = Places {
            kitty: Some(root.clone()),
            ..Places::default()
        };

        let imported = read(Source::Kitty, &places.found(Source::Kitty), &places).unwrap();

        assert_eq!(
            said(&imported, "font.family").as_deref(),
            Some("\"Fira Code\"")
        );
        assert_eq!(said(&imported, "font.size").as_deref(), Some("13.5"));
        assert_eq!(
            said(&imported, "terminal.cursor_style").as_deref(),
            Some("\"bar\"")
        );
        assert_eq!(
            said(&imported, "terminal.cursor_blink").as_deref(),
            Some("false")
        );
        assert_eq!(said(&imported, "terminal.padding_x").as_deref(), Some("4"));
        assert_eq!(said(&imported, "terminal.padding_y").as_deref(), Some("2"));
        assert_eq!(imported.colors["black"], "#000000");
        assert_eq!(imported.left, ["map"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_theme_of_warp_becomes_the_colors_of_its_mode() {
        let root = std::env::temp_dir().join(format!("orcxide-warp-{}", std::process::id()));
        let themes = root.join("warp-terminal/themes/mine");
        fs::create_dir_all(&themes).unwrap();
        let theme = themes.join("night.yaml");
        fs::write(
            &theme,
            "name: Night\naccent: '#ff0000'\nbackground: '#101010'\nforeground: '#eee'\n\
             terminal_colors:\n  normal:\n    red: '#aa0000'\n  bright:\n    red: '#ff5555'\n",
        )
        .unwrap();
        let places = Places {
            data_home: Some(root.clone()),
            ..Places::default()
        };
        assert_eq!(places.found(Source::Warp), std::slice::from_ref(&theme));
        let imported = read(Source::Warp, std::slice::from_ref(&theme), &places).unwrap();
        assert_eq!(imported.colors["foreground"], "#eeeeee");
        assert_eq!(imported.colors["cursor"], "#ff0000");
        assert_eq!(imported.colors["bright_red"], "#ff5555");
        assert!(imported.colors_light.is_empty());

        fs::write(&theme, "background: '#fafafa'\n").unwrap();
        assert!(read(Source::Warp, &[theme], &places).unwrap().is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}
