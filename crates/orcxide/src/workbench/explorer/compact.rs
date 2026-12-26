// Which folders share a row, the two limits, and that it is on by default follow Orca
// (https://github.com/stablyai/orca), commit 2d3012bf3b93:
//   src/renderer/src/components/right-sidebar/file-explorer/tree/useFileExplorerVisibleRowProjection.ts
//   src/renderer/src/components/right-sidebar/file-explorer/tree/use-compact-folders.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Folders with one child folder shown as one row.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The most folders of one row, and the most characters of their names.
const FOLDERS: usize = 3;
const NAMES: usize = 18;

/// Which folders may share a row.
pub(super) struct Compact<'a> {
    /// The directories that hold one directory and nothing else.
    pub(super) lone: &'a HashSet<String>,
    /// What a name is being typed for, which keeps a row to itself.
    pub(super) editing: Option<&'a str>,
}

impl Compact<'_> {
    /// Whether `child`, the only one in `tail`, goes onto a row that has `folders` folders whose names are
    /// `length` characters.
    pub(super) fn joins(&self, tail: &str, child: &str, (folders, length): (usize, usize)) -> bool {
        folders < FOLDERS
            && length + child.chars().count() <= NAMES
            && self.lone.contains(tail)
            && self
                .editing
                .is_none_or(|editing| editing != tail && editing != format!("{tail}/{child}"))
    }
}

/// The directories of `paths` that hold one directory and nothing else, hidden or not. A link is left by itself.
pub(super) fn lone(root: &Path, paths: &[String]) -> HashSet<String> {
    // The only child of each directory, if it is a directory and there is no other.
    let mut only: HashMap<&str, Option<&str>> = HashMap::new();
    for path in paths {
        for (end, _) in path.match_indices('/') {
            let above = &path[..end];
            let rest = &path[end + 1..];
            if rest.is_empty() {
                continue;
            }
            let child = rest.split_once('/').map(|(child, _)| child);
            only.entry(above)
                .and_modify(|held| {
                    if *held != child {
                        *held = None;
                    }
                })
                .or_insert(child);
        }
    }
    let linked =
        |path: &str| fs::symlink_metadata(root.join(path)).is_ok_and(|meta| meta.is_symlink());
    only.into_iter()
        .filter_map(|(above, child)| Some((above, child?)))
        .filter(|(above, child)| !linked(above) && !linked(&format!("{above}/{child}")))
        .map(|(above, _)| above.to_owned())
        .collect()
}

#[derive(Serialize, Deserialize)]
struct Kept {
    compact_folders: bool,
}

/// Where the choice is kept; nowhere in a test.
pub(super) fn file() -> Option<PathBuf> {
    let places = orcxide_core::Places::of_user().filter(|_| !cfg!(test))?;
    Some(places.registry.with_file_name("explorer.json"))
}

/// What was chosen; on when nothing was.
pub(super) fn kept(file: Option<&Path>) -> bool {
    file.and_then(|file| fs::read(file).ok())
        .and_then(|read| serde_json::from_slice::<Kept>(&read).ok())
        .is_none_or(|kept| kept.compact_folders)
}

pub(super) fn keep(file: Option<&Path>, compact_folders: bool) {
    let Some(file) = file else {
        return;
    };
    let written = serde_json::to_vec(&Kept { compact_folders })
        .map_err(std::io::Error::from)
        .and_then(|text| {
            file.parent().map_or(Ok(()), fs::create_dir_all)?;
            fs::write(file, text)
        });
    if let Err(error) = written {
        eprintln!("orcxide: the choice about compact folders is not kept: {error}");
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::compacted;
    use super::{Compact, keep, kept, lone};

    fn shown(paths: &[&str], open: &[&str], editing: Option<&str>) -> Vec<(String, usize)> {
        let paths: Vec<String> = paths.iter().map(|&p| p.to_owned()).collect();
        let open: BTreeSet<String> = open.iter().map(|&o| o.to_owned()).collect();
        let lone = lone(std::path::Path::new("/nonexistent"), &paths);
        let compact = Compact {
            lone: &lone,
            editing,
        };
        compacted(&paths, &open, Some(&compact))
            .into_iter()
            .map(|row| (row.path, row.depth))
            .collect()
    }

    fn row(path: &str, depth: usize) -> (String, usize) {
        (path.to_owned(), depth)
    }

    #[test]
    fn an_unfolded_folder_takes_its_only_folder_onto_its_row() {
        let paths = ["src/main/java/com/x.rs"];
        assert_eq!(shown(&paths, &[], None), [row("src", 0)]);
        assert_eq!(shown(&paths, &["src"], None), [row("src/main", 0)]);
        // Three folders at most.
        let open = ["src", "src/main", "src/main/java"];
        assert_eq!(
            shown(&paths, &open, None),
            [row("src/main/java", 0), row("src/main/java/com", 1)]
        );
    }

    #[test]
    fn long_names_files_and_a_name_being_typed_keep_rows_apart() {
        let long = ["a-rather-longer-one/b/c"];
        assert_eq!(
            shown(&long, &["a-rather-longer-one"], None),
            [
                row("a-rather-longer-one", 0),
                row("a-rather-longer-one/b", 1)
            ]
        );
        let beside = ["a/b/c", "a/d"];
        assert_eq!(
            shown(&beside, &["a"], None),
            [row("a", 0), row("a/b", 1), row("a/d", 1)]
        );
        assert_eq!(
            shown(&["a/b/c"], &["a"], Some("a/b")),
            [row("a", 0), row("a/b", 1)]
        );
    }

    #[test]
    fn the_choice_is_on_until_it_is_turned_off() {
        let directory =
            std::env::temp_dir().join(format!("orcxide-compact-{}", std::process::id()));
        let file = directory.join("explorer.json");
        assert!(kept(Some(&file)));
        keep(Some(&file), false);
        assert!(!kept(Some(&file)));
        std::fs::remove_dir_all(directory).expect("remove");
    }
}
