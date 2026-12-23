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
        return found;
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
    if let Ok(ignored) = git::run(root, &arguments) {
        found.extend(names(&ignored));
    }
    found.truncate(LIMIT);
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
