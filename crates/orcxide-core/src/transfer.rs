// What a drop does with names and links, and what an undo may write back, follow Orca
// (https://github.com/stablyai/orca), commit 482c3f76:
//   src/main/ipc/filesystem/mutations/filesystem-mutations.ts
//   src/shared/file-import/import-copy-name.ts
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/file-explorer-delete-undo-snapshot.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Bringing files and directories into a directory of a workspace, and writing back what was removed.
//!
//! As in [`crate::operations`], nothing that is there is overwritten.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::hash::BuildHasher;
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fs::{CWD, RenameFlags, renameat_with};

use crate::operations::{copy_name, inside};

/// The largest file of which an undo keeps the content.
pub const KEPT: u64 = 5 * 1024 * 1024;

fn refused(why: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, why)
}

fn there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn joined(directory: &str, name: &str) -> String {
    if directory.is_empty() {
        name.to_owned()
    } else {
        format!("{directory}/{name}")
    }
}

/// What has the name that an incoming entry would have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    /// Nothing.
    Free,
    /// Something that can be replaced.
    There,
    /// What comes itself, or one that came before it: it gets the name of a copy.
    Ours,
    /// Something that holds what comes, this or another: replacing it would lose that.
    Holds,
}

/// One entry that is to come into a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Incoming {
    pub source: PathBuf,
    pub name: String,
    pub directory: bool,
    pub taken: Taken,
}

/// Where the last part is, with the links above it followed.
fn resolved(path: &Path) -> PathBuf {
    let above = path.parent().and_then(|above| above.canonicalize().ok());
    above
        .zip(path.file_name())
        .map_or_else(|| path.to_owned(), |(above, name)| above.join(name))
}

/// What would come of bringing `sources` into `directory` of the workspace at `root` (empty for its top).
///
/// # Errors
///
/// When a source is not there, has no name that is text, or holds the directory it would come into.
pub fn incoming(root: &Path, sources: &[PathBuf], directory: &str) -> io::Result<Vec<Incoming>> {
    let into = if directory.is_empty() {
        root.to_owned()
    } else {
        inside(root, directory)?
    };
    let into = into.canonicalize()?;
    let mut claimed = HashSet::new();
    let mut found = Vec::new();
    for source in sources {
        let name = source
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| refused(&crate::words::said("the name is not one of text", &[])))?
            .to_owned();
        if name == ".git" {
            return Err(refused(&crate::words::said(
                "what is in .git belongs to git",
                &[],
            )));
        }
        let kind = fs::symlink_metadata(source)?.file_type();
        let from = resolved(source);
        if kind.is_dir() && into.starts_with(&from) {
            return Err(refused(&crate::words::said(
                "a folder does not go into itself",
                &[],
            )));
        }
        let target = into.join(&name);
        let taken = if from == target || !claimed.insert(name.clone()) {
            Taken::Ours
        } else if !there(&target) {
            Taken::Free
        } else if sources
            .iter()
            .any(|other| resolved(other).starts_with(&target))
        {
            Taken::Holds
        } else {
            Taken::There
        };
        found.push(Incoming {
            source: source.clone(),
            name,
            directory: kind.is_dir(),
            taken,
        });
    }
    Ok(found)
}

/// The path of the first name of a copy of `name` in `directory` that is free and not in `claimed`.
///
/// # Errors
///
/// When [`inside`] refuses it, or no name is free.
pub fn free_name<S: BuildHasher>(
    root: &Path,
    directory: &str,
    name: &str,
    folder: bool,
    claimed: &HashSet<String, S>,
) -> io::Result<String> {
    for copy in 0..10_000 {
        // A folder keeps its whole name as the stem.
        let candidate = match copy {
            0 => name.to_owned(),
            _ if folder => format!("{name}{}", copy_name("", copy)),
            _ => copy_name(name, copy),
        };
        let path = joined(directory, &candidate);
        if !claimed.contains(&path) && !there(&inside(root, &path)?) {
            return Ok(path);
        }
    }
    Err(refused(&crate::words::said("no name is free", &[])))
}

/// What is done with a link that is found in what is copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Links {
    /// It is copied as a link: what is in the workspace already.
    Copy,
    /// Nothing is copied: what comes from outside.
    Refuse,
}

fn copy_tree(from: &Path, to: &Path, links: Links) -> io::Result<()> {
    let metadata = fs::symlink_metadata(from)?;
    let kind = metadata.file_type();
    if kind.is_dir() {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()), links)?;
        }
        // Last, so that a folder that may not be written can be filled.
        fs::set_permissions(to, metadata.permissions())
    } else if kind.is_file() {
        let mut read = fs::File::open(from)?;
        let mut written = OpenOptions::new().write(true).create_new(true).open(to)?;
        io::copy(&mut read, &mut written)?;
        written.set_permissions(metadata.permissions())
    } else if kind.is_symlink() && links == Links::Copy {
        std::os::unix::fs::symlink(fs::read_link(from)?, to)
    } else if kind.is_symlink() {
        Err(refused(&crate::words::said(
            "symbolic links cannot be imported",
            &[],
        )))
    } else {
        Err(refused(&crate::words::said("unsupported file type", &[])))
    }
}

/// Remove a copy that was not finished, whatever permissions it was given.
fn discard(path: &Path) {
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            discard(&entry.path());
        }
        let _ = fs::remove_dir(path);
    } else {
        let _ = fs::remove_file(path);
    }
}

/// A copy that is made under another name and put where it belongs when it is whole.
#[derive(Debug)]
pub struct Staged {
    at: PathBuf,
    to: PathBuf,
}

impl Staged {
    /// Copy `source` beside where `to` of the workspace is.
    ///
    /// # Errors
    ///
    /// When [`inside`] refuses `to`, or `source` cannot be copied whole.
    pub fn new(root: &Path, source: &Path, to: &str, links: Links) -> io::Result<Self> {
        static MADE: AtomicU64 = AtomicU64::new(0);
        let to = inside(root, to)?;
        let at = to.with_file_name(format!(
            ".orcxide-copy-{}-{}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed)
        ));
        if there(&at) {
            return Err(refused(&crate::words::said(
                "the name for the copy is taken",
                &[],
            )));
        }
        let staged = Self { at, to };
        copy_tree(source, &staged.at, links)?;
        Ok(staged)
    }

    /// Give the copy its name.
    ///
    /// # Errors
    ///
    /// When something has the name, which is then left as it is.
    pub fn place(self) -> io::Result<()> {
        match renameat_with(CWD, &self.at, CWD, &self.to, RenameFlags::NOREPLACE) {
            Ok(()) => Ok(()),
            // A file system that cannot promise that: look first.
            Err(
                rustix::io::Errno::INVAL | rustix::io::Errno::NOSYS | rustix::io::Errno::NOTSUP,
            ) if !there(&self.to) => fs::rename(&self.at, &self.to),
            Err(rustix::io::Errno::EXIST) => Err(io::Error::new(
                ErrorKind::AlreadyExists,
                crate::words::said(
                    "{} already exists",
                    &[self
                        .to
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .as_ref()],
                ),
            )),
            Err(error) => Err(error.into()),
        }
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        // Nothing is there once it was placed.
        discard(&self.at);
    }
}

/// What a file held, to write it back.
#[derive(Clone, PartialEq, Eq)]
pub struct Snapshot {
    content: Vec<u8>,
    mode: u32,
}

/// What `relative` holds; nothing for what an undo cannot write back as it was: a folder, a link, or a large file.
#[must_use]
pub fn snapshot(root: &Path, relative: &str) -> Option<Snapshot> {
    let path = inside(root, relative).ok()?;
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > KEPT {
        return None;
    }
    Some(Snapshot {
        content: fs::read(path).ok()?,
        mode: metadata.permissions().mode() & 0o7777,
    })
}

/// Whether `relative` is a file that still holds what `kept` does.
#[must_use]
pub fn unchanged(root: &Path, relative: &str, kept: &Snapshot) -> bool {
    snapshot(root, relative).is_some_and(|now| now.content == kept.content)
}

/// Write the file back. What was made since under its name is left.
///
/// # Errors
///
/// When something else has the name, or it cannot be written.
pub fn restore(root: &Path, relative: &str, kept: &Snapshot) -> io::Result<()> {
    let path = inside(root, relative)?;
    if there(&path) {
        if unchanged(root, relative, kept) {
            return Ok(());
        }
        return Err(io::Error::new(
            ErrorKind::AlreadyExists,
            crate::words::said("{} already exists", &[relative]),
        ));
    }
    if let Some(above) = path.parent() {
        fs::create_dir_all(above)?;
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(kept.mode)
        .open(&path)?;
    file.write_all(&kept.content)?;
    file.set_permissions(fs::Permissions::from_mode(kept.mode))
}

/// Remove what was made empty, if it still is.
///
/// # Errors
///
/// When it holds something by now, or cannot be removed.
pub fn unmake(root: &Path, relative: &str, folder: bool) -> io::Result<()> {
    let path = inside(root, relative)?;
    let metadata = fs::symlink_metadata(&path)?;
    let changed = || refused(&format!("{relative} changed since, so it is kept"));
    if folder {
        if !metadata.is_dir() {
            return Err(changed());
        }
        // The system removes only an empty one.
        fs::remove_dir(path).map_err(|_| changed())
    } else if metadata.is_file() && metadata.len() == 0 {
        fs::remove_file(path)
    } else {
        Err(changed())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    fn places(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let top =
            std::env::temp_dir().join(format!("orcxide-transfer-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        let (root, outside) = (top.join("workspace"), top.join("outside"));
        fs::create_dir_all(&root).expect("directory");
        fs::create_dir_all(&outside).expect("directory");
        (top, root, outside)
    }

    fn write(path: PathBuf, content: &str) {
        fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        fs::write(path, content).expect("write");
    }

    fn read(path: PathBuf) -> String {
        fs::read_to_string(path).expect("read")
    }

    #[test]
    fn what_has_a_name_already_is_told_apart() {
        let (top, root, outside) = places("taken");
        write(root.join("a"), "old");
        write(root.join("x/x/deep"), "deep");
        write(outside.join("a"), "new");
        write(outside.join("b"), "b");
        write(outside.join("more/b"), "b2");
        let sources = ["a", "b", "more/b"].map(|name| outside.join(name));
        let taken = |sources: &[PathBuf], into: &str| {
            let found = incoming(&root, sources, into).expect("incoming");
            found.iter().map(|one| one.taken).collect::<Vec<_>>()
        };
        assert_eq!(
            taken(&sources, ""),
            [Taken::There, Taken::Free, Taken::Ours]
        );
        assert_eq!(taken(&[root.join("a")], ""), [Taken::Ours]);
        // To put x/x in the place of x would lose it.
        assert_eq!(taken(&[root.join("x/x")], ""), [Taken::Holds]);
        // Nor is it replaced when it holds another of those that come.
        write(root.join("z/x"), "z");
        let both = [root.join("z/x"), root.join("x/x")];
        assert_eq!(taken(&both, "")[0], Taken::Holds);
        assert!(incoming(&root, &[root.join("x")], "x/x").is_err());
        assert!(incoming(&root, std::slice::from_ref(&top), "x").is_err());
        assert!(incoming(&root, &[outside.join("none")], "").is_err());
        let claimed = HashSet::from(["a copy".to_owned()]);
        let free = free_name(&root, "", "a", false, &claimed).expect("free");
        assert_eq!(free, "a copy 2");
        let free = free_name(&root, "x", "x", true, &claimed).expect("free");
        assert_eq!(free, "x/x copy");
        let free = free_name(&root, "x", "v.1", true, &claimed).expect("free");
        assert_eq!(free, "x/v.1");
        let _ = fs::remove_dir_all(top);
    }

    #[test]
    fn a_copy_is_whole_or_not_there_and_overwrites_nothing() {
        let (top, root, outside) = places("copy");
        write(outside.join("tree/in/file"), "f");
        fs::set_permissions(outside.join("tree/in"), fs::Permissions::from_mode(0o555))
            .expect("mode");
        let copy = |source: &str, to: &str, links| {
            Staged::new(&root, &outside.join(source), to, links).and_then(Staged::place)
        };
        copy("tree", "tree", Links::Refuse).expect("copy");
        assert_eq!(read(root.join("tree/in/file")), "f");
        write(root.join("kept"), "kept");
        let refused = copy("tree", "kept", Links::Refuse).expect_err("taken");
        assert_eq!(refused.kind(), ErrorKind::AlreadyExists);
        assert_eq!(read(root.join("kept")), "kept");
        write(outside.join("linked/a"), "a");
        symlink(outside.join("tree"), outside.join("linked/out")).expect("link");
        assert!(copy("linked", "linked", Links::Refuse).is_err());
        let names: Vec<_> = fs::read_dir(&root)
            .expect("list")
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(names.len(), 2, "nothing is left behind: {names:?}");
        copy("linked", "linked", Links::Copy).expect("copy");
        assert!(there(&root.join("linked/out")));
        for folder in [outside.join("tree/in"), root.join("tree/in")] {
            fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).expect("mode");
        }
        let _ = fs::remove_dir_all(top);
    }

    #[test]
    fn what_was_changed_since_is_not_written_over_or_removed() {
        let (top, root, _) = places("undo");
        write(root.join("d/a"), "a");
        fs::set_permissions(root.join("d/a"), fs::Permissions::from_mode(0o750)).expect("mode");
        let kept = snapshot(&root, "d/a").expect("kept");
        fs::remove_dir_all(root.join("d")).expect("remove");
        restore(&root, "d/a", &kept).expect("restore");
        let mode = fs::metadata(root.join("d/a")).expect("there").permissions();
        assert_eq!(mode.mode() & 0o7777, 0o750);
        restore(&root, "d/a", &kept).expect("the same is there");
        write(root.join("d/a"), "new");
        assert!(!unchanged(&root, "d/a", &kept));
        assert!(restore(&root, "d/a", &kept).is_err());
        assert_eq!(read(root.join("d/a")), "new");
        assert!(snapshot(&root, "d").is_none());
        assert!(unmake(&root, "d/a", false).is_err());
        assert!(unmake(&root, "d", true).is_err());
        write(root.join("d/a"), "");
        unmake(&root, "d/a", false).expect("empty");
        unmake(&root, "d", true).expect("empty");
        let _ = fs::remove_dir_all(top);
    }
}
