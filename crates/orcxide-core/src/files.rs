//! The files of a workspace, for finding one by name.

use std::fs;
use std::path::Path;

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
