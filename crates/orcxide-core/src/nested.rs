// How the repositories under a folder are found is ported from Orca (https://github.com/stablyai/orca),
// commit 5958ef38f8c1:
//   src/main/project-groups/nested-repo-discovery.ts
//   src/main/project-groups/nested-repo-scan-rules.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a folder that is to be added holds: a repository, or repositories under it.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};

/// How many directories deep a repository is looked for.
const DEPTH: usize = 3;
/// How many repositories are offered at most.
pub const REPOSITORIES: usize = 100;

/// Never entered: what builds and package managers fill, and what version control keeps.
const SKIPPED: &[&str] = &[
    "node_modules",
    ".next",
    "dist",
    "build",
    ".cache",
    "vendor",
    "__pycache__",
    ".turbo",
    ".parcel-cache",
    ".git",
    ".svn",
    ".hg",
    ".jj",
    ".sl",
    ".repo",
    "CVS",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Folder {
    /// A repository, or within one and with none under it; or nothing that is a folder, which adding it says.
    Repository,
    /// No repository itself, with these under it, which can be none.
    Plain {
        repositories: Vec<PathBuf>,
        /// There are more than are listed.
        truncated: bool,
    },
}

/// A directory to be looked into, and the `.gitignore` files that hold for it, the outermost first.
struct Pending {
    path: PathBuf,
    depth: usize,
    rules: Vec<Rc<Gitignore>>,
}

fn has_git(path: &Path) -> bool {
    let marker = path.join(".git");
    marker.is_dir()
        || marker.is_file()
        // A repository without a checkout.
        || (path.join("HEAD").is_file() && path.join("objects").is_dir() && path.join("refs").is_dir())
}

/// Whether the last rule that names it, the innermost file first, leaves a directory out.
fn ignored(rules: &[Rc<Gitignore>], path: &Path) -> bool {
    for rules in rules.iter().rev() {
        match rules.matched(path, true) {
            Match::Ignore(_) => return true,
            Match::Whitelist(_) => return false,
            Match::None => {}
        }
    }
    false
}

fn with_rules(mut rules: Vec<Rc<Gitignore>>, directory: &Path) -> Vec<Rc<Gitignore>> {
    let file = directory.join(".gitignore");
    if !file.is_file() {
        return rules;
    }
    let mut builder = GitignoreBuilder::new(directory);
    // What cannot be read or parsed leaves nothing out.
    let _ = builder.add(file);
    if let Ok(found) = builder.build() {
        rules.push(Rc::new(found));
    }
    rules
}

/// Look for the repositories under `folder`, breadth first and without following links, until `stop` is set.
#[must_use]
pub fn scan_folder(folder: &Path, stop: &AtomicBool) -> Folder {
    if !folder.is_dir() || has_git(folder) {
        return Folder::Repository;
    }
    let mut repositories = Vec::new();
    let mut truncated = false;
    let mut pending = VecDeque::from([Pending {
        path: folder.to_owned(),
        depth: 0,
        rules: Vec::new(),
    }]);
    'scan: while let Some(current) = pending.pop_front() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let Ok(entries) = fs::read_dir(&current.path) else {
            continue;
        };
        let rules = with_rules(current.rules, &current.path);
        let mut names: Vec<_> = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.file_name())
            .collect();
        names.sort();
        for name in names {
            if stop.load(Ordering::Relaxed) {
                break 'scan;
            }
            let text = name.to_string_lossy();
            // A hidden directory is looked at only right under the folder.
            if SKIPPED.contains(&&*text) || (current.depth > 0 && text.starts_with('.')) {
                continue;
            }
            let path = current.path.join(&name);
            let ignored = ignored(&rules, &path);
            // A repository right under the folder is found even when the folder ignores everything.
            if ignored && current.depth > 0 {
                continue;
            }
            if has_git(&path) {
                if repositories.len() == REPOSITORIES {
                    truncated = true;
                    break 'scan;
                }
                // What is within it, as a submodule, is left to it.
                repositories.push(path);
            } else if !ignored && current.depth < DEPTH {
                pending.push_back(Pending {
                    path,
                    depth: current.depth + 1,
                    rules: rules.clone(),
                });
            }
        }
    }
    // Only without any under it does the folder stand for the repository around it.
    if repositories.is_empty() && folder.ancestors().any(|a| a.join(".git").exists()) {
        return Folder::Repository;
    }
    Folder::Plain {
        repositories,
        truncated,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::AtomicBool;

    use super::{Folder, scan_folder};

    #[test]
    fn the_repositories_under_a_folder_are_found() {
        let root = std::env::temp_dir().join(format!("orcxide-nested-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for repository in [
            "b",
            "a",
            "a/inner",
            "group/one/two",
            "group/one/two-too/deep/er",
            "node_modules/dependency",
            ".hidden",
            "group/.hidden",
            "ignored",
            "group/ignored",
            "group/kept",
        ] {
            fs::create_dir_all(root.join(repository).join(".git")).expect("directory");
        }
        fs::write(root.join(".gitignore"), "ignored\nkept\n").expect("written");
        fs::write(root.join("group/.gitignore"), "!kept\n").expect("written");
        std::os::unix::fs::symlink(root.join("b"), root.join("link")).expect("linked");
        let found = |path| scan_folder(&root.join(path), &AtomicBool::new(false));
        let Folder::Plain {
            repositories,
            truncated,
        } = found("")
        else {
            panic!("a repository");
        };
        let names: Vec<_> = repositories
            .iter()
            .map(|path| path.strip_prefix(&root).expect("under it").to_str())
            .collect();
        assert_eq!(
            names,
            [
                ".hidden",
                "a",
                "b",
                "ignored",
                "group/kept",
                "group/one/two"
            ]
            .map(Some)
        );
        assert!(!truncated);
        assert_eq!(found("a"), Folder::Repository);
        // Within a repository and with none under it.
        fs::create_dir_all(root.join("a/sub")).expect("directory");
        assert_eq!(found("a/sub"), Folder::Repository);
        fs::remove_dir_all(&root).expect("removed");
    }

    #[test]
    fn a_folder_without_git_is_plain() {
        let root = std::env::temp_dir().join(format!("orcxide-plain-{}", std::process::id()));
        fs::create_dir_all(root.join("src")).expect("directory");
        assert_eq!(
            scan_folder(&root, &AtomicBool::new(false)),
            Folder::Plain {
                repositories: Vec::new(),
                truncated: false
            }
        );
        fs::remove_dir_all(&root).expect("removed");
    }
}
