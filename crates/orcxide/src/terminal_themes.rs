// The search for the themes of Warp and the reading of a theme are ports of parts of Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/warp-themes/ (discovery, theme-file-scanner, parser, index)
//   src/shared/terminal-themes/terminal-custom-themes.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Themes of the terminal that were imported from YAML files in the format of Warp.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use orcxide_terminal::Rgb;
use serde_json::Value;

use crate::config::{CustomTheme, ThemeMode};
use crate::i18n::{tr, trf};

/// The most themes that are kept.
pub const MOST_KEPT: usize = 200;

const MOST_FILES: usize = 200;
const MOST_DEPTH: usize = 3;
const MOST_FOLDERS: usize = 80;
const MOST_ENTRIES: usize = 500;
const LARGEST: u64 = 1_000_000;

const COLORS: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];

/// What a search came to.
#[derive(Debug, Default)]
pub struct Preview {
    /// The folder or the files that were read.
    pub label: String,
    pub themes: Vec<CustomTheme>,
    /// What was passed over, and why.
    pub skipped: Vec<(String, String)>,
}

#[derive(Default)]
struct Search {
    files: Vec<PathBuf>,
    folders: usize,
    skipped: Vec<(String, String)>,
}

fn label_of(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

fn is_yaml(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"))
}

impl Search {
    fn folder(&mut self, folder: &Path, depth: usize) {
        if self.folders >= MOST_FOLDERS {
            let said = trf(
                "Only the first {} folders were scanned.",
                &[&MOST_FOLDERS.to_string()],
            );
            self.skip(label_of(folder), said);
            return;
        }
        self.folders += 1;
        let Ok(read) = fs::read_dir(folder) else {
            self.skip(label_of(folder), tr("Could not read folder.").to_owned());
            return;
        };
        let mut entries: Vec<PathBuf> = read
            .filter_map(Result::ok)
            .take(MOST_ENTRIES + 1)
            .map(|entry| entry.path())
            .collect();
        entries.sort();
        if entries.len() > MOST_ENTRIES {
            entries.truncate(MOST_ENTRIES);
            let said = trf(
                "Only the first {} folder entries were scanned.",
                &[&MOST_ENTRIES.to_string()],
            );
            self.skip(label_of(folder), said);
        }
        for path in entries {
            // A link to a folder is not gone into, so that a ring of links ends.
            let Ok(kind) = fs::symlink_metadata(&path) else {
                continue;
            };
            if kind.is_dir() {
                if depth >= MOST_DEPTH {
                    let said = tr("Nested folder depth limit reached.").to_owned();
                    self.skip(label_of(&path), said);
                } else {
                    self.folder(&path, depth + 1);
                }
            } else if is_yaml(&path) && path.is_file() {
                self.files.push(path);
            }
        }
    }

    fn skip(&mut self, label: String, reason: String) {
        self.skipped.push((label, reason));
    }

    fn read(mut self, label: String) -> Preview {
        if self.files.len() > MOST_FILES {
            self.files.truncate(MOST_FILES);
            let said = trf(
                "Only the first {} theme files were scanned.",
                &[&MOST_FILES.to_string()],
            );
            self.skipped.push((label.clone(), said));
        }
        let mut taken = HashSet::new();
        let mut themes = Vec::new();
        for file in std::mem::take(&mut self.files) {
            match theme_of(&file) {
                Ok(mut theme) => {
                    // Two of one name are both kept.
                    let base = theme.id.clone();
                    let mut number = 1;
                    while !taken.insert(theme.id.clone()) {
                        number += 1;
                        theme.id = format!("{base}-{number}");
                    }
                    themes.push(theme);
                }
                Err(reason) => self.skipped.push((label_of(&file), reason)),
            }
        }
        Preview {
            label,
            themes,
            skipped: self.skipped,
        }
    }
}

/// The themes of the installations of Warp under `data`, which is `$XDG_DATA_HOME` or `~/.local/share`.
pub fn discovered(data: &Path) -> Preview {
    let mut installed: Vec<PathBuf> = fs::read_dir(data)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            let name = label_of(path);
            name == "warp-terminal" || name.starts_with("warp-")
        })
        .collect();
    installed.sort();
    let mut search = Search::default();
    for folder in installed {
        let themes = folder.join("themes");
        if themes.is_dir() {
            search.folder(&themes, 0);
        }
    }
    search.read(tr("Warp themes").to_owned())
}

/// The themes of files that were chosen, or of a folder.
pub fn chosen(paths: &[PathBuf]) -> Preview {
    let mut search = Search::default();
    let label = match paths {
        [only] => label_of(only),
        _ => String::new(),
    };
    for path in paths {
        if path.is_dir() {
            search.folder(path, 0);
        } else {
            search.files.push(path.clone());
        }
    }
    search.read(label)
}

fn theme_of(file: &Path) -> Result<CustomTheme, String> {
    let said = |error: std::io::Error| error.to_string();
    let size = fs::metadata(file).map_err(said)?.len();
    if size > LARGEST {
        return Err(trf(
            "File is too large to import ({} bytes, limit {}).",
            &[&size.to_string(), &LARGEST.to_string()],
        ));
    }
    let text = fs::read_to_string(file).map_err(said)?;
    let stem = file
        .file_stem()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    parsed(&text, &stem)
}

/// `#rrggbb` for a color written with or without the `#`, with six digits or three.
fn color(value: &Value) -> Option<String> {
    let said = value.as_str()?.trim();
    let digits = said.strip_prefix('#').unwrap_or(said);
    let long = match digits.len() {
        3 => digits.chars().flat_map(|c| [c, c]).collect(),
        _ => digits.to_owned(),
    };
    let text = format!("#{}", long.to_lowercase());
    Rgb::parse(&text).map(|_| text)
}

/// A color, or the first side of a gradient.
fn filled(value: &Value) -> Option<String> {
    color(value).or_else(|| {
        ["top", "bottom", "left", "right"]
            .iter()
            .find_map(|side| color(&value[side]))
    })
}

/// Text on one line without control characters or slashes.
fn name_of(text: &str) -> String {
    let kept: String = text
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| if matches!(c, '/' | '\\') { ' ' } else { c })
        .collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn id_of(text: &str) -> String {
    let mut id = String::new();
    for c in text.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() || matches!(c, ':' | '_') {
            id.push(c);
        } else if !matches!(c, '\'' | '"') && !id.ends_with('-') {
            id.push('-');
        }
    }
    id.trim_matches('-').to_owned()
}

/// The theme that `text` is, named `fallback` where it names itself none.
fn parsed(text: &str, fallback: &str) -> Result<CustomTheme, String> {
    let value: Value = serde_saphyr::from_str(text).map_err(|error| error.to_string())?;
    if !value.is_object() {
        return Err(tr("Theme file must contain a YAML object.").to_owned());
    }
    let mut name = name_of(value["name"].as_str().unwrap_or(fallback));
    if name.is_empty() {
        "Imported Theme".clone_into(&mut name);
    }
    let mut colors = BTreeMap::new();
    for (key, said) in [
        ("background", &value["background"]),
        ("foreground", &value["foreground"]),
    ] {
        colors.extend(filled(said).map(|found| (key.to_owned(), found)));
    }
    let cursor = filled(&value["cursor"]).or_else(|| filled(&value["accent"]));
    colors.extend(cursor.map(|found| ("cursor".to_owned(), found)));
    let mut ansi = false;
    for (set, before) in [("normal", ""), ("bright", "bright_")] {
        for one in COLORS {
            if let Some(found) = color(&value["terminal_colors"][set][one]) {
                colors.insert(format!("{before}{one}"), found);
                ansi = true;
            }
        }
    }
    let background = colors.get("background").and_then(|c| Rgb::parse(c));
    let (Some(background), true, true) = (background, colors.contains_key("foreground"), ansi)
    else {
        return Err(
            tr("Theme must include background, foreground, and at least one ANSI color.")
                .to_owned(),
        );
    };
    let luminance = f32::from(background.b).mul_add(
        0.0722,
        f32::from(background.r).mul_add(0.2126, f32::from(background.g) * 0.7152),
    ) / 255.0;
    // As Orca says them, in English.
    let mut unsupported = Vec::new();
    let has = |key: &str| !value[key].is_null();
    if has("background_image") {
        unsupported.push("background image not supported".to_owned());
    }
    if value["background"].is_object() {
        unsupported.push("background gradient not supported".to_owned());
    }
    if value["accent"].is_object() {
        unsupported.push("accent gradient not supported".to_owned());
    }
    if has("background_gradient") || has("gradient") || has("gradients") {
        unsupported.push("gradient not supported".to_owned());
    }
    let id = id_of(&format!("warp:{name}"));
    Ok(CustomTheme {
        id,
        name,
        mode: if luminance >= 0.55 {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        },
        colors,
        unsupported,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEME: &str = "name: My/Theme\nbackground: '#fafafa'\nforeground: '111'\naccent:\n  left: '#ff0000'\nterminal_colors:\n  normal:\n    red: '#aa0000'\n  bright:\n    red: '#ff5555'\n";

    #[test]
    fn a_theme_of_warp_is_read_with_its_mode_and_what_it_cannot_give() {
        let theme = parsed(THEME, "file").expect("a theme");
        assert_eq!(
            (theme.name.as_str(), theme.id.as_str()),
            ("My Theme", "warp:my-theme")
        );
        assert_eq!(theme.mode, ThemeMode::Light);
        assert_eq!(theme.colors["foreground"], "#111111");
        assert_eq!(theme.colors["cursor"], "#ff0000");
        assert_eq!(theme.colors["bright_red"], "#ff5555");
        assert_eq!(theme.unsupported, ["accent gradient not supported"]);
        assert!(parsed("background: '#000'\nforeground: '#fff'\n", "x").is_err());
        assert!(parsed("- a\n", "x").is_err());
    }

    #[test]
    fn installations_and_folders_are_searched_and_what_is_passed_over_is_said() {
        let root = std::env::temp_dir().join(format!("orcxide-themes-{}", std::process::id()));
        let themes = root.join("warp-terminal/themes/mine");
        fs::create_dir_all(&themes).expect("directories");
        fs::write(themes.join("a.yaml"), THEME).expect("write");
        fs::write(themes.join("b.yml"), THEME).expect("write");
        fs::write(themes.join("bad.yaml"), "name: x\n").expect("write");
        fs::write(themes.join("notes.txt"), "no").expect("write");
        let found = discovered(&root);
        let ids: Vec<_> = found.themes.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["warp:my-theme", "warp:my-theme-2"]);
        assert_eq!(found.skipped.len(), 1);
        assert_eq!(found.skipped[0].0, "bad.yaml");
        assert_eq!(chosen(&[themes.join("a.yaml")]).themes.len(), 1);
        assert_eq!(chosen(std::slice::from_ref(&root)).themes.len(), 2);
        let _ = fs::remove_dir_all(&root);
    }
}
