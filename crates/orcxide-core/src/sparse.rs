// The presets of a sparse checkout, and what they may hold, are ported from Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/worktree/creation/sparse-preset-draft-rules.ts
//   src/shared/worktree/creation/sparse-directory-paths.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Named sets of directories for sparse checkouts.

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
}
