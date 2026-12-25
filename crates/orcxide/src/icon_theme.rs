// Icon themes of plugins are a port of parts of Orca (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/shared/plugins/artifacts/plugin-icon-theme-artifact.ts
//   src/renderer/src/lib/file-icons/file-type-icons.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The pictures that a plugin gives files and folders in the explorer, from a file in the format of Orca.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// What a theme may hold, as Orca bounds it.
const MOST_ENTRIES: usize = 512;
const MOST_FILE: u64 = 256 * 1024;
const MOST_ICON: u64 = 64 * 1024;

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Written {
    schema_version: u32,
    icons: HashMap<String, String>,
    file_names: HashMap<String, String>,
    file_extensions: HashMap<String, String>,
    folder_names: HashMap<String, String>,
    folder_names_expanded: HashMap<String, String>,
}

/// The names are in lower case; each leads to a picture inside the plugin.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct IconTheme {
    icons: HashMap<String, PathBuf>,
    file_names: HashMap<String, PathBuf>,
    file_extensions: HashMap<String, PathBuf>,
    folder_names: HashMap<String, PathBuf>,
    folder_names_expanded: HashMap<String, PathBuf>,
}

/// The file at `relative` when it is a file inside `directory` of at most `most` bytes.
fn inside(directory: &Path, relative: &str, most: u64) -> Result<PathBuf, String> {
    let wrong = |problem: &str| format!("{relative}: {problem}");
    let found =
        fs::canonicalize(directory.join(relative)).map_err(|error| wrong(&error.to_string()))?;
    let held = fs::canonicalize(directory).map_err(|error| wrong(&error.to_string()))?;
    let size = fs::metadata(&found).map_err(|error| wrong(&error.to_string()))?;
    if !found.starts_with(held) {
        return Err(wrong("outside of the plugin"));
    }
    if !size.is_file() || size.len() > most {
        return Err(wrong("not a file, or too large"));
    }
    Ok(found)
}

/// The theme in the file `path` of the plugin at `directory`.
pub fn read(directory: &Path, path: &str) -> Result<IconTheme, String> {
    let file = inside(directory, path, MOST_FILE)?;
    let text = fs::read_to_string(file).map_err(|error| format!("{path}: {error}"))?;
    let written: Written =
        serde_json::from_str(&text).map_err(|error| format!("{path}: {error}"))?;
    if written.schema_version != 1 {
        return Err(format!("{path}: schemaVersion is not 1"));
    }
    let maps = [
        &written.icons,
        &written.file_names,
        &written.file_extensions,
        &written.folder_names,
        &written.folder_names_expanded,
    ];
    if maps.iter().map(|map| map.len()).sum::<usize>() > MOST_ENTRIES {
        return Err(format!("{path}: more than {MOST_ENTRIES} entries"));
    }
    let pictures = |map: HashMap<String, String>| {
        map.into_iter()
            .map(|(name, picture)| {
                if Path::new(&picture).extension().is_none_or(|e| e != "svg") {
                    return Err(format!("{picture}: not an SVG file"));
                }
                let found = inside(directory, &picture, MOST_ICON)?;
                Ok((name.to_lowercase(), found))
            })
            .collect::<Result<HashMap<_, _>, String>>()
    };
    Ok(IconTheme {
        icons: pictures(written.icons)?,
        file_names: pictures(written.file_names)?,
        file_extensions: pictures(written.file_extensions)?,
        folder_names: pictures(written.folder_names)?,
        folder_names_expanded: pictures(written.folder_names_expanded)?,
    })
}

impl IconTheme {
    /// The picture of a file: by its name, else by the longest of its endings, else that of any file.
    pub fn file(&self, name: &str) -> Option<&PathBuf> {
        let name = name.to_lowercase();
        let ending = || {
            let mut endings = name.match_indices('.').map(|(at, _)| &name[at + 1..]);
            endings.find_map(|ending| self.file_extensions.get(ending))
        };
        self.file_names
            .get(&name)
            .or_else(ending)
            .or_else(|| self.icons.get("file"))
    }

    pub fn folder(&self, name: &str, open: bool) -> Option<&PathBuf> {
        let name = name.to_lowercase();
        let opened = || {
            let named = self.folder_names_expanded.get(&name);
            named.or_else(|| self.icons.get("folder-open"))
        };
        open.then(opened)
            .flatten()
            .or_else(|| self.folder_names.get(&name))
            .or_else(|| self.icons.get("folder"))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::read;

    #[test]
    fn a_name_an_ending_and_a_folder_have_their_pictures() {
        let root = std::env::temp_dir().join(format!("orcxide-icons-{}", std::process::id()));
        let plugin = root.join("plugin");
        fs::create_dir_all(&plugin).unwrap();
        for picture in ["f", "d", "ts", "tar"] {
            fs::write(plugin.join(format!("{picture}.svg")), "<svg/>").unwrap();
        }
        fs::write(root.join("out.svg"), "<svg/>").unwrap();
        let theme = r#"{"schemaVersion":1,"icons":{"file":"f.svg","folder":"d.svg"},
            "fileExtensions":{"d.ts":"ts.svg","GZ":"tar.svg"}}"#;
        fs::write(plugin.join("icons.json"), theme).unwrap();
        let read_theme = read(&plugin, "icons.json").unwrap();
        let picture = |found: Option<&std::path::PathBuf>| {
            found.and_then(|f| Some(f.file_stem()?.to_str()?.to_owned()))
        };
        assert_eq!(picture(read_theme.file("a.D.ts")).as_deref(), Some("ts"));
        assert_eq!(picture(read_theme.file("a.tar.gz")).as_deref(), Some("tar"));
        assert_eq!(picture(read_theme.file("a.rs")).as_deref(), Some("f"));
        assert_eq!(
            picture(read_theme.folder("src", true)).as_deref(),
            Some("d")
        );

        let out = r#"{"schemaVersion":1,"icons":{"file":"../out.svg"}}"#;
        fs::write(plugin.join("icons.json"), out).unwrap();
        assert!(read(&plugin, "icons.json").unwrap_err().contains("outside"));
        let _ = fs::remove_dir_all(&root);
    }
}
