// The names of copies follow Orca (https://github.com/stablyai/orca), commit 825c89df6db8:
//   src/shared/file-import/import-copy-name.ts
//   src/shared/file-names/bounded-filename-suffix.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Making, renaming, copying and deleting the files of a workspace.
//!
//! Every name is taken relative to the top of the workspace, nothing outside of it is reached through a link, and
//! nothing that is there is overwritten.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};

use rustix::fs::{CWD, RenameFlags, renameat_with};

/// The longest name of a file, in bytes.
const NAME: usize = 255;

fn refused(why: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, why)
}

fn taken(path: &Path) -> io::Error {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    io::Error::new(ErrorKind::AlreadyExists, format!("{name} already exists"))
}

/// Whether something has the name, a link that leads nowhere included.
fn there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// That `relative` names something in a workspace: names only, none of them `..` or `.git`.
///
/// # Errors
///
/// When it is no such name.
pub fn named(relative: &str) -> io::Result<()> {
    let mut parts = Path::new(relative).components().peekable();
    if parts.peek().is_none() {
        return Err(refused(&crate::words::said("there is no name", &[])));
    }
    for part in parts {
        match part {
            Component::Normal(name) if name == ".git" => {
                return Err(refused(&crate::words::said(
                    "what is in .git belongs to git",
                    &[],
                )));
            }
            Component::Normal(_) => {}
            _ => {
                return Err(refused(&crate::words::said(
                    "the name leads out of the workspace",
                    &[],
                )));
            }
        }
    }
    Ok(())
}

/// Where `relative` is in the workspace at `root`. The last part may be a link, which is then itself meant; the
/// directories before it must not lead out of the workspace. What is not there yet is allowed.
///
/// # Errors
///
/// When the name is not one inside the workspace, is of `.git`, or a link on the way leads out.
pub fn inside(root: &Path, relative: &str) -> io::Result<PathBuf> {
    named(relative)?;
    let path = root.join(relative);
    let mut above = path.parent().unwrap_or(root);
    while !there(above) {
        above = above.parent().unwrap_or(root);
    }
    if !above.canonicalize()?.starts_with(root.canonicalize()?) {
        return Err(refused(&crate::words::said(
            "a link leads out of the workspace",
            &[],
        )));
    }
    Ok(path)
}

/// The same for what has to be there.
///
/// # Errors
///
/// As [`inside`], and when there is nothing of that name.
pub fn existing(root: &Path, relative: &str) -> io::Result<PathBuf> {
    let path = inside(root, relative)?;
    fs::symlink_metadata(&path)?;
    Ok(path)
}

/// Make an empty file or directory, with the directories above it that the name has.
///
/// # Errors
///
/// When something has the name already, or [`inside`] refuses it.
pub fn create(root: &Path, relative: &str, directory: bool) -> io::Result<PathBuf> {
    let path = inside(root, relative)?;
    if there(&path) {
        return Err(taken(&path));
    }
    if let Some(above) = path.parent() {
        fs::create_dir_all(above)?;
    }
    if directory {
        fs::create_dir(&path)?;
    } else {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
    }
    Ok(path)
}

/// Give a file or directory another name.
///
/// # Errors
///
/// When something has the new name already, or [`inside`] refuses one of the two.
pub fn rename(root: &Path, from: &str, to: &str) -> io::Result<PathBuf> {
    let from = existing(root, from)?;
    let to = inside(root, to)?;
    // The system refuses a name that is taken, also one taken just now.
    match renameat_with(CWD, &from, CWD, &to, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(to),
        Err(rustix::io::Errno::EXIST) => Err(taken(&to)),
        // A file system that cannot promise that: look first.
        Err(rustix::io::Errno::INVAL | rustix::io::Errno::NOSYS | rustix::io::Errno::NOTSUP)
            if !to.starts_with(&from) =>
        {
            if there(&to) {
                return Err(taken(&to));
            }
            fs::rename(&from, &to)?;
            Ok(to)
        }
        Err(error) => Err(error.into()),
    }
}

/// The name of the `copy`th copy: `name copy.ext`, then `name copy 2.ext`. A name that starts with its only dot has
/// no extension.
#[must_use]
pub fn copy_name(name: &str, copy: u32) -> String {
    let at = name.rfind('.').filter(|&at| at > 0).unwrap_or(name.len());
    let (stem, extension) = name.split_at(at);
    let suffix = if copy <= 1 {
        " copy".to_owned()
    } else {
        format!(" copy {copy}")
    };
    // The stem gives way when the whole would be longer than a name may be.
    let mut end = NAME.saturating_sub(suffix.len() + extension.len());
    end = end.min(stem.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{suffix}{extension}", &stem[..end])
}

/// Copy a file beside itself, under the first name of a copy that is free. A link is copied as a link.
///
/// # Errors
///
/// When it is a directory, no name is free, or it cannot be read or written.
pub fn duplicate(root: &Path, relative: &str) -> io::Result<PathBuf> {
    let from = existing(root, relative)?;
    let kind = fs::symlink_metadata(&from)?.file_type();
    if !kind.is_file() && !kind.is_symlink() {
        return Err(refused(&crate::words::said(
            "only a file is duplicated",
            &[],
        )));
    }
    let name = from.file_name().unwrap_or_default().to_string_lossy();
    for copy in 1..10_000 {
        let to = from.with_file_name(copy_name(&name, copy));
        let made = if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&from)?, &to)
        } else {
            copy_file(&from, &to)
        };
        match made {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            made => return made.map(|()| to),
        }
    }
    Err(taken(&from))
}

/// Copy the content and the permissions into a file that is not there yet.
fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
    let mut read = fs::File::open(from)?;
    let mut written = OpenOptions::new().write(true).create_new(true).open(to)?;
    let done = io::copy(&mut read, &mut written)
        .and_then(|_| written.set_permissions(read.metadata()?.permissions()));
    if done.is_err() {
        // Not half of a copy.
        let _ = fs::remove_file(to);
    }
    done
}

/// Remove for good. A link is removed, not what it leads to.
///
/// # Errors
///
/// When [`existing`] refuses it, or it cannot be removed.
pub fn delete(root: &Path, relative: &str) -> io::Result<()> {
    let path = existing(root, relative)?;
    if fs::symlink_metadata(&path)?.is_dir() {
        // Links in it are removed, not followed.
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

/// The files and links in the directory `relative`, by their names from there; no more than `most`.
#[must_use]
pub fn contents(root: &Path, relative: &str, most: usize) -> Vec<String> {
    let mut found = Vec::new();
    let Ok(top) = existing(root, relative) else {
        return found;
    };
    if fs::symlink_metadata(&top).is_ok_and(|m| m.is_dir()) {
        let mut directories = vec![top.clone()];
        while let Some(directory) = directories.pop() {
            for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
                if found.len() >= most {
                    return found;
                }
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    directories.push(entry.path());
                } else if let Ok(name) = entry.path().strip_prefix(&top) {
                    found.push(name.to_string_lossy().into_owned());
                }
            }
        }
    }
    found.sort_unstable();
    found
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;

    /// A directory with a workspace and something beside it.
    fn places(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let top =
            std::env::temp_dir().join(format!("orcxide-operations-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&top);
        let (root, outside) = (top.join("workspace"), top.join("outside"));
        fs::create_dir_all(&root).expect("directory");
        fs::create_dir_all(&outside).expect("directory");
        fs::write(outside.join("kept"), "kept").expect("write");
        (top, root, outside)
    }

    #[test]
    fn nothing_that_is_there_is_overwritten() {
        let (top, root, _) = places("overwrite");
        let read = |name: &str| fs::read_to_string(root.join(name)).expect("read");
        create(&root, "a/b/c.txt", false).expect("create");
        fs::write(root.join("a/b/c.txt"), "c").expect("write");
        fs::write(root.join("d"), "d").expect("write");
        for directory in [false, true] {
            let refused = create(&root, "d", directory).expect_err("taken");
            assert_eq!(refused.kind(), ErrorKind::AlreadyExists);
        }
        let refused = rename(&root, "d", "a/b/c.txt").expect_err("taken");
        assert_eq!(refused.kind(), ErrorKind::AlreadyExists);
        assert!(rename(&root, "a", "d").is_err());
        assert!(rename(&root, "a", "a/b/a").is_err());
        assert_eq!((read("d"), read("a/b/c.txt")), ("d".into(), "c".into()));
        rename(&root, "a/b", "a/e").expect("rename");
        assert_eq!(read("a/e/c.txt"), "c");
        let _ = fs::remove_dir_all(top);
    }

    #[test]
    fn a_copy_takes_the_first_free_name() {
        let (top, root, outside) = places("copy");
        fs::write(root.join("a.tar.gz"), "a").expect("write");
        fs::set_permissions(root.join("a.tar.gz"), fs::Permissions::from_mode(0o750))
            .expect("mode");
        let named = |path: PathBuf| path.file_name().map(|n| n.to_string_lossy().into_owned());
        let copy = duplicate(&root, "a.tar.gz").expect("copy");
        assert_eq!(fs::read_to_string(&copy).expect("read"), "a");
        let mode = fs::metadata(&copy).expect("metadata").permissions().mode();
        assert_eq!(mode & 0o777, 0o750);
        assert_eq!(named(copy).as_deref(), Some("a.tar copy.gz"));
        let copy = duplicate(&root, "a.tar.gz").expect("copy");
        assert_eq!(named(copy).as_deref(), Some("a.tar copy 2.gz"));
        assert_eq!(copy_name(".env", 1), ".env copy");
        assert_eq!(copy_name(&"é".repeat(127), 1).len(), NAME);
        symlink(outside.join("kept"), root.join("link")).expect("link");
        let copy = duplicate(&root, "link").expect("copy");
        assert!(fs::symlink_metadata(copy).expect("metadata").is_symlink());
        assert!(duplicate(&root, ".").is_err());
        let _ = fs::remove_dir_all(top);
    }

    #[test]
    fn links_are_not_followed_out_of_the_workspace() {
        let (top, root, outside) = places("links");
        symlink(&outside, root.join("out")).expect("link");
        fs::create_dir(root.join("folder")).expect("directory");
        symlink(&outside, root.join("folder/deep")).expect("link");
        for name in ["out/kept", "../outside/kept", "/etc/hostname", "", ".git/x"] {
            assert!(delete(&root, name).is_err(), "{name:?}");
            assert!(rename(&root, name, "here").is_err(), "{name:?}");
            assert!(duplicate(&root, name).is_err(), "{name:?}");
        }
        assert!(create(&root, "out/new/deeper", false).is_err());
        assert!(!outside.join("new").exists());
        assert_eq!(contents(&root, "folder", 10), ["deep"]);
        assert_eq!(contents(&root, "out", 10), [] as [String; 0]);
        delete(&root, "folder").expect("folder");
        delete(&root, "out").expect("link");
        assert!(!there(&root.join("out")));
        assert_eq!(
            fs::read_to_string(outside.join("kept")).expect("read"),
            "kept"
        );
        let _ = fs::remove_dir_all(top);
    }
}
