// More than one workspace of a folder project follows Orca (https://github.com/stablyai/orca), commit 544803b9c:
//   src/main/workspaces/creation/folder-workspace-creation.ts
//   src/main/workspaces/creation/remove-folder-workspace.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The workspaces of a folder that is no repository: there are no worktrees of it, so each one is a link to the
//! folder itself. It has a path of its own, by which everything about it is kept, and opens the same files.

use std::fs;
use std::path::{Path, PathBuf};

use crate::git::Error;
use crate::worktree::{Worktree, slug};

/// Make a link to `folder` under `root`, named after the project and the work.
///
/// # Errors
///
/// When the directory or the link cannot be made.
pub fn link(folder: &Path, root: &Path, name: &str) -> Result<PathBuf, Error> {
    let project = folder
        .file_name()
        .map_or_else(Default::default, PathBuf::from);
    let directory = root.join(project);
    fs::create_dir_all(&directory)?;
    let named = Some(slug(name)).filter(|named| !named.is_empty());
    let named = named.unwrap_or_else(|| "workspace".to_owned());
    let mut number = 1;
    loop {
        let path = if number == 1 {
            directory.join(&named)
        } else {
            directory.join(format!("{named}-{number}"))
        };
        // Making it fails where something is, so that nothing is ever replaced.
        match std::os::unix::fs::symlink(folder, &path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(error.into()),
        }
    }
}

/// Take the link away; what it leads to is not touched. Something else that is there now stays.
///
/// # Errors
///
/// When the link is there and cannot be removed.
pub fn unlink(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Ok(found) if found.is_symlink() => Ok(fs::remove_file(path)?),
        _ => Ok(()),
    }
}

/// A workspace of a folder, as it is listed.
pub fn listed(path: PathBuf) -> Worktree {
    Worktree {
        missing: !path.is_dir(),
        path,
        branch: None,
        bare: false,
        locked: false,
    }
}
