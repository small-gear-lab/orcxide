//! The files of a workspace, for finding one by name.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::git;

/// A list this long is enough to search; the rest is left out.
const LIMIT: usize = 50_000;

/// Directories that hold what was fetched or built. Their ignored content would drown the rest.
const BULK: [&str; 4] = [".git", "node_modules", "target", ".venv"];

/// Paths relative to `root`: what git tracks or would track first, then what it ignores. Without git, what is there.
#[must_use]
pub fn files(root: &Path) -> Vec<String> {
    let (mut found, ignored) = files_apart(root);
    found.extend(ignored);
    found
}

/// As [`files`], with what git ignores told apart from the rest.
#[must_use]
pub fn files_apart(root: &Path) -> (Vec<String>, Vec<String>) {
    let mut found = Vec::new();
    let tracked = git::run(
        root,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    );
    let Ok(tracked) = tracked else {
        walk(root, root, &mut found);
        return (found, Vec::new());
    };
    found.extend(names(&tracked));
    // git lists what is not tracked yet before what is.
    found.sort_unstable();
    let exclude: Vec<String> = BULK
        .iter()
        .map(|name| format!(":(exclude,glob)**/{name}/**"))
        .collect();
    let mut arguments = vec![
        "ls-files",
        "-z",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--",
        ".",
    ];
    arguments.extend(exclude.iter().map(String::as_str));
    let mut ignored = Vec::new();
    if let Ok(listed) = git::run(root, &arguments) {
        ignored.extend(names(&listed));
    }
    found.truncate(LIMIT);
    ignored.truncate(LIMIT - found.len());
    (found, ignored)
}

/// The directories with nothing in them, which a list of files leaves out. Paths relative to `root`.
#[must_use]
pub fn empty_directories(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut directories = vec![root.to_path_buf()];
    let mut seen = 0;
    while let Some(directory) = directories.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        let mut empty = true;
        for entry in entries.flatten() {
            empty = false;
            seen += 1;
            if entry.file_type().is_ok_and(|kind| kind.is_dir())
                && !BULK.iter().any(|name| entry.file_name() == *name)
            {
                directories.push(entry.path());
            }
        }
        if empty && let Some(relative) = directory.strip_prefix(root).ok().and_then(Path::to_str) {
            found.extend((!relative.is_empty()).then(|| relative.to_owned()));
        }
        if seen >= LIMIT {
            break;
        }
    }
    found
}

/// Put what is in the linked directories among `paths` in place of the links, to be listed as directories.
pub fn follow_links(root: &Path, paths: &mut Vec<String>) {
    let mut seen: HashSet<PathBuf> = fs::canonicalize(root).into_iter().collect();
    let mut links = Vec::new();
    paths.retain(|path| {
        let at = root.join(path);
        let linked = fs::symlink_metadata(&at).is_ok_and(|m| m.is_symlink()) && at.is_dir();
        if linked {
            links.push(path.clone());
        }
        !linked
    });
    while let Some(link) = links.pop() {
        let at = root.join(&link);
        // A link to what was listed already is left closed, so that there are no loops.
        let fresh = fs::canonicalize(&at).is_ok_and(|real| seen.insert(real));
        let entries = fresh.then(|| fs::read_dir(&at).ok()).flatten();
        let Some(entries) = entries else {
            paths.push(link);
            continue;
        };
        let mut directories = vec![entries];
        while let Some(entries) = directories.pop() {
            for entry in entries.flatten() {
                if paths.len() >= LIMIT {
                    return;
                }
                let path = entry.path();
                let relative = path.strip_prefix(root).ok().and_then(Path::to_str);
                let (Some(relative), Ok(kind)) = (relative, entry.file_type()) else {
                    continue;
                };
                if BULK.iter().any(|name| entry.file_name() == *name) {
                } else if kind.is_dir() {
                    directories.extend(fs::read_dir(&path));
                } else if kind.is_symlink() && path.is_dir() {
                    links.push(relative.to_owned());
                } else {
                    paths.push(relative.to_owned());
                }
            }
        }
    }
}

fn names(output: &str) -> impl Iterator<Item = String> {
    output
        .split('\0')
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// Links are not followed, so that there are no loops.
fn walk(root: &Path, directory: &Path, found: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        if found.len() >= LIMIT {
            return;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            if !BULK.iter().any(|name| entry.file_name() == *name) {
                walk(root, &path, found);
            }
        } else if let Some(relative) = path.strip_prefix(root).ok().and_then(Path::to_str) {
            found.push(relative.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::{files, follow_links};

    #[test]
    fn a_linked_directory_is_listed_only_once_and_without_a_loop() {
        let root = std::env::temp_dir().join(format!("orcxide-follow-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("workspace")).unwrap();
        fs::create_dir_all(root.join("shared/deep")).unwrap();
        fs::write(root.join("shared/deep/note"), "n").unwrap();
        symlink(root.join("shared"), root.join("workspace/linked")).unwrap();
        symlink(root.join("shared"), root.join("shared/deep/back")).unwrap();
        let workspace = root.join("workspace");
        let mut found = files(&workspace);
        assert_eq!(found, ["linked"]);
        follow_links(&workspace, &mut found);
        found.sort();
        assert_eq!(found, ["linked/deep/back", "linked/deep/note"]);
        let _ = fs::remove_dir_all(&root);
    }
}
