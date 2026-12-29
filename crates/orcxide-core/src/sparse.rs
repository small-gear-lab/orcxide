// The presets of a sparse checkout, and what they may hold, are ported from Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/worktree/creation/sparse-preset-draft-rules.ts
//   src/shared/worktree/creation/sparse-directory-paths.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Named sets of directories for sparse checkouts.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// The longest name of a preset.
const LONGEST_NAME: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SparsePreset {
    /// No two of a project have the same, whatever the case of the letters.
    pub name: String,
    /// From the root of the repository.
    pub directories: Vec<String>,
}

/// Why a preset cannot be saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresetProblem {
    NameRequired,
    NameTooLong,
    /// The name of another preset.
    NameExists(String),
    NotInTheRepository,
    NoDirectory,
}

fn absolute(entry: &str) -> bool {
    let drive = entry.as_bytes().get(1) == Some(&b':') && entry.as_bytes()[0].is_ascii_alphabetic();
    entry.starts_with(['/', '\\']) || drive
}

/// The directories of one a line, each once, in the order they were typed.
///
/// # Errors
///
/// When there is none, or one is not under the root of the repository.
pub fn sparse_directories(text: &str) -> Result<Vec<String>, PresetProblem> {
    let mut directories: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        // Before the slashes are taken off, which would make it look relative.
        if absolute(line) {
            return Err(PresetProblem::NotInTheRepository);
        }
        let entry = line.replace('\\', "/").trim_matches('/').to_owned();
        if entry == "." || entry.split('/').any(|part| part == "..") {
            return Err(PresetProblem::NotInTheRepository);
        }
        if !entry.is_empty() && !directories.contains(&entry) {
            directories.push(entry);
        }
    }
    if directories.is_empty() {
        return Err(PresetProblem::NoDirectory);
    }
    Ok(directories)
}

impl SparsePreset {
    /// The preset of what was typed, beside `others`. `replaces` is the name of the one that is edited.
    ///
    /// # Errors
    ///
    /// When the name or the directories cannot be saved.
    pub fn typed(
        name: &str,
        directories: &str,
        others: &[Self],
        replaces: Option<&str>,
    ) -> Result<Self, PresetProblem> {
        let name = name.trim();
        if name.is_empty() {
            return Err(PresetProblem::NameRequired);
        }
        if name.chars().count() > LONGEST_NAME {
            return Err(PresetProblem::NameTooLong);
        }
        let lower = name.to_lowercase();
        let taken = others
            .iter()
            .filter(|other| Some(other.name.as_str()) != replaces)
            .find(|other| other.name.to_lowercase() == lower);
        if let Some(taken) = taken {
            return Err(PresetProblem::NameExists(taken.name.clone()));
        }
        Ok(Self {
            name: name.to_owned(),
            directories: sparse_directories(directories)?,
        })
    }
}

/// What the git configuration `file` says of `core.sparseCheckout`, if anything.
fn sparse_in(file: &Path) -> Option<bool> {
    let text = fs::read_to_string(file).ok()?.to_lowercase();
    for line in text.lines().rev() {
        if let Some((name, value)) = line.split_once('=')
            && name.trim() == "sparsecheckout"
        {
            return Some(value.trim() == "true");
        }
    }
    None
}

/// The folders that the worktree at `worktree` has checked out, when only a part of it is (`git sparse-checkout`).
#[must_use]
pub fn checked_out_folders(worktree: &Path) -> Option<Vec<String>> {
    let dot = worktree.join(".git");
    let git = if dot.is_dir() {
        dot
    } else {
        let said = fs::read_to_string(dot).ok()?;
        worktree.join(said.strip_prefix("gitdir:")?.trim())
    };
    let common = fs::read_to_string(git.join("commondir"))
        .map_or_else(|_| git.clone(), |said| git.join(said.trim()));
    // What the worktree says of itself goes before what all of the repository say.
    if !sparse_in(&git.join("config.worktree")).or_else(|| sparse_in(&common.join("config")))? {
        return None;
    }
    let patterns = fs::read_to_string(git.join("info/sparse-checkout")).unwrap_or_default();
    let lines: Vec<&str> = patterns.lines().collect();
    // In a cone, a folder whose own folders are left out again only leads to another.
    let folders = lines.iter().filter_map(|line| {
        let folder = line.strip_prefix('/')?.strip_suffix('/')?;
        let leads = lines.contains(&format!("!/{folder}/*/").as_str());
        (!leads).then(|| folder.to_owned())
    });
    Some(folders.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preset_takes_directories_of_the_repository_once() {
        let web = SparsePreset::typed("  Web ", "apps/web/\n\napps\\web\nui\r\n", &[], None)
            .expect("preset");
        assert_eq!(web.name, "Web");
        assert_eq!(web.directories, ["apps/web", "ui"]);
        for bad in ["/etc", "C:\\x", "a/../b", "."] {
            assert_eq!(
                sparse_directories(bad),
                Err(PresetProblem::NotInTheRepository),
                "{bad}"
            );
        }
        assert_eq!(sparse_directories("\n"), Err(PresetProblem::NoDirectory));
        let others = [web];
        assert_eq!(
            SparsePreset::typed("web", "a", &others, None),
            Err(PresetProblem::NameExists("Web".to_owned()))
        );
        assert!(SparsePreset::typed("web", "a", &others, Some("Web")).is_ok());
    }

    #[test]
    fn the_folders_of_a_sparse_checkout_are_read() {
        let root = std::env::temp_dir().join(format!("orcxide-cone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".git/info")).expect("directory");
        assert_eq!(super::checked_out_folders(&root), None);
        std::fs::write(
            root.join(".git/config"),
            "[core]\n\tsparseCheckout = true\n",
        )
        .expect("write");
        let cone = "/*\n!/*/\n/docs/\n/src/\n!/src/*/\n/src/app/\n";
        std::fs::write(root.join(".git/info/sparse-checkout"), cone).expect("write");
        let found = super::checked_out_folders(&root);
        assert_eq!(found, Some(vec!["docs".to_owned(), "src/app".to_owned()]));
        let _ = std::fs::remove_dir_all(&root);
    }
}
