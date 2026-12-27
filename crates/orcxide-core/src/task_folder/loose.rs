// Linking the files of a plain folder that no repository holds follows Orca (https://github.com/stablyai/orca),
// commit 7873f6ff7468:
//   src/main/runtime/workspaces/task-folder/link-loose-files.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The files of a project's folder that are in no repository, linked into its task folder.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::MANIFEST;

/// A directory with more in it than this, all below it counted, is left out as a whole.
const MOST: usize = 4096;

fn real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

/// The names in a directory, and whether it is one.
fn entries(directory: &Path) -> Vec<(std::ffi::OsString, fs::FileType)> {
    let Ok(read) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut found: Vec<_> = read
        .filter_map(Result::ok)
        .filter_map(|entry| Some((entry.file_name(), entry.file_type().ok()?)))
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// Whether what is in a directory is not loose: a repository, or a task folder.
fn kept_together(found: &[(std::ffi::OsString, fs::FileType)]) -> bool {
    let has = |wanted: &str| {
        found
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(wanted))
    };
    has(".git") || has(MANIFEST) || has("head") && has("refs") && has("objects")
}

/// Every loose file below `directory`, or none where there is too much to walk.
fn files_below(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![directory.to_owned()];
    let mut left = MOST;
    let mut at = 0;
    while let Some(directory) = pending.get(at).cloned() {
        at += 1;
        let found = entries(&directory);
        let Some(rest) = left.checked_sub(found.len() + 1) else {
            return Vec::new();
        };
        left = rest;
        if kept_together(&found) {
            continue;
        }
        for (name, kind) in found {
            if kind.is_dir() && !name.eq_ignore_ascii_case(".orca") {
                pending.push(directory.join(name));
            } else if kind.is_file() {
                files.push(directory.join(name));
            }
        }
    }
    files
}

struct Linking {
    source: PathBuf,
    target: PathBuf,
    linked: Vec<PathBuf>,
    failed: bool,
}

impl Linking {
    /// Link one file; what is there already stays.
    fn file(&mut self, relative: &Path) {
        let link = self.target.join(relative);
        let made = link
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| std::os::unix::fs::symlink(self.source.join(relative), &link));
        match made {
            Ok(()) => self.linked.push(relative.to_owned()),
            Err(_) => self.failed = true,
        }
    }

    /// Go through `relative`, a directory that holds members, and link what is beside them.
    fn visit(&mut self, relative: &Path, members: &BTreeSet<PathBuf>) {
        let directory = self.source.join(relative);
        let found = entries(&directory);
        if found
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(".git"))
        {
            return;
        }
        for (name, kind) in found {
            let path = relative.join(&name);
            let holds = members.iter().any(|m| m.starts_with(&path) && *m != path);
            if kind.is_dir() && holds && real_directory(&self.target.join(&path)) {
                self.visit(&path, members);
            }
            if members.contains(&path)
                || holds
                || name.eq_ignore_ascii_case(MANIFEST)
                || name.eq_ignore_ascii_case(".orca")
            {
                continue;
            }
            if kind.is_file() {
                self.file(&path);
            } else if kind.is_dir() && fs::symlink_metadata(self.target.join(&path)).is_err() {
                // Real directories keep what is deleted or added there with the task.
                for file in files_below(&self.source.join(&path)) {
                    if let Ok(below) = file.strip_prefix(&self.source) {
                        self.file(below);
                    }
                }
            }
        }
    }
}

/// Link the loose files of `source` into `target`, beside `members`, which are paths from it. Returns what was linked
/// and whether something could not be.
pub(super) fn link(
    source: &Path,
    target: &Path,
    members: &BTreeSet<PathBuf>,
) -> (Vec<PathBuf>, bool) {
    let mut linking = Linking {
        source: source.to_owned(),
        target: target.to_owned(),
        linked: Vec::new(),
        failed: false,
    };
    // A task folder inside the folder, or the other way, would link into itself.
    if !target.starts_with(source) && !source.starts_with(target) {
        linking.visit(Path::new(""), members);
    }
    (linking.linked, linking.failed)
}
