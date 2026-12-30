// The listed places of worktrees made elsewhere, and whether each is shown, follow Orca
// (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/shared/worktree/visibility/visibility-source-matcher.ts
//   src/shared/worktree/visibility/visibility-sources.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The tool or folder a worktree made elsewhere comes from.

use std::path::{Path, PathBuf};

use crate::registry::OutsideWorktrees;

/// The tools whose worktrees are known by where they are: the key, the name and the folder of a checkout.
pub const BUILT_IN_PLACES: [(&str, &str, &str); 2] = [
    ("claude", "Claude Code", ".claude/worktrees"),
    ("gsd", "GSD", ".gsd-workspaces"),
];

/// As many folders as can be added.
pub const MAX_PLACES: usize = 32;

/// The listed place `worktree` is under: its key and its folder. A tool's is looked for under the `checkouts` of the
/// project; `added` are the folders that were added, each known by its path.
#[must_use]
pub fn place_of<'a>(
    worktree: &Path,
    checkouts: &[PathBuf],
    added: impl IntoIterator<Item = &'a PathBuf>,
) -> Option<(String, PathBuf)> {
    let under = |root: &Path| worktree != root && worktree.starts_with(root);
    let built_in = BUILT_IN_PLACES.iter().find_map(|(key, _, folder)| {
        let roots = checkouts.iter().map(|checkout| checkout.join(folder));
        roots
            .into_iter()
            .find(|root| under(root))
            .map(|root| ((*key).to_owned(), root))
    });
    built_in.or_else(|| {
        let root = added.into_iter().find(|root| under(root))?;
        Some((root.display().to_string(), root.clone()))
    })
}

/// Whether what the place `key` makes is shown. A place is hidden until it is said otherwise, and one added for the
/// project is not shown by the general setting.
#[must_use]
pub fn is_place_shown(key: &str, said: &OutsideWorktrees, shown: &[String]) -> bool {
    said.sources.get(key).copied().unwrap_or_else(|| {
        let own = said
            .custom
            .iter()
            .any(|root| root.display().to_string() == key);
        !own && shown.iter().any(|shown| shown == key)
    })
}

/// The folder that `typed` adds, or why it cannot be added beside those that are `listed`.
///
/// # Errors
/// The words that say why.
pub fn added_place<'a>(
    typed: &str,
    listed: impl IntoIterator<Item = &'a PathBuf>,
) -> Result<PathBuf, &'static str> {
    let root: PathBuf = Path::new(typed.trim()).components().collect();
    if !root.is_absolute() {
        return Err("Enter an absolute path for this host.");
    }
    let listed: Vec<&PathBuf> = listed.into_iter().collect();
    if listed.contains(&&root) {
        return Err("This location is already listed.");
    }
    if listed.len() >= MAX_PLACES {
        return Err("Remove a custom location before adding another.");
    }
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worktree_is_known_by_the_tool_or_folder_it_is_under() {
        let checkouts = [PathBuf::from("/code/repo")];
        let added = [PathBuf::from("/scratch")];
        let of = |path: &str| place_of(Path::new(path), &checkouts, &added).map(|(key, _)| key);
        assert_eq!(
            of("/code/repo/.claude/worktrees/a").as_deref(),
            Some("claude")
        );
        assert_eq!(of("/code/repo/.gsd-workspaces/b/c").as_deref(), Some("gsd"));
        assert_eq!(of("/scratch/x").as_deref(), Some("/scratch"));
        // Only under a checkout of the project, and only below the folder.
        assert_eq!(of("/elsewhere/.claude/worktrees/a"), None);
        assert_eq!(of("/code/repo/.claude/worktrees"), None);
        assert_eq!(of("/scratch"), None);
    }

    #[test]
    fn a_place_is_hidden_until_it_is_said_otherwise() {
        let mut said = OutsideWorktrees::default();
        let shown = ["claude".to_owned(), "/scratch".to_owned()];
        assert!(!is_place_shown("claude", &said, &[]));
        assert!(is_place_shown("claude", &said, &shown));
        said.sources.insert("claude".to_owned(), false);
        assert!(!is_place_shown("claude", &said, &shown));
        said.custom.push(PathBuf::from("/scratch"));
        assert!(!is_place_shown("/scratch", &said, &shown));
    }

    #[test]
    fn only_a_new_absolute_folder_is_added() {
        let listed = [PathBuf::from("/a")];
        assert_eq!(added_place(" /b/ ", &listed), Ok(PathBuf::from("/b")));
        assert!(added_place("b", &listed).is_err());
        assert!(added_place("/a/", &listed).is_err());
    }
}
