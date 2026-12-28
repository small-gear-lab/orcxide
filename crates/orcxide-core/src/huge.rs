// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/shared/git/status/git-status-limit.ts
//   src/main/git/source-control/ignores/huge-folder-ignore.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A checkout with too many changes to list: how much of it is listed, and the folder that is likely the cause.

use std::io::Write as _;
use std::path::Path;

use crate::ChangedFile;
use crate::git::{self, Error};

/// How many changes are listed.
pub const CHANGES_LIMIT: usize = 1_000;

/// Folders of dependencies and of builds that are offered to be ignored.
const KNOWN_HUGE_FOLDERS: [&str; 10] = [
    "node_modules",
    ".next",
    "dist",
    "build",
    "target",
    "vendor",
    ".dart_tool",
    ".gradle",
    ".turbo",
    "Pods",
];

/// Leave out what is past the limit, what git knows before what it does not. What `must_stay` picks is never left out.
/// Says whether there were too many.
pub fn cap(
    files: &mut Vec<ChangedFile>,
    limit: usize,
    must_stay: impl Fn(&ChangedFile) -> bool,
) -> bool {
    if files.len() <= limit {
        return false;
    }
    let mut keep: Vec<bool> = files.iter().map(&must_stay).collect();
    let mut room = limit.saturating_sub(keep.iter().filter(|keep| **keep).count());
    for untracked in [false, true] {
        for (file, keep) in files.iter().zip(&mut keep) {
            if room > 0 && !*keep && (file.status == '?') == untracked {
                *keep = true;
                room -= 1;
            }
        }
    }
    let mut keep = keep.into_iter();
    files.retain(|_| keep.next().unwrap_or_default());
    true
}

/// Whether the rules of the repository ignore the folder `name`. The index is not asked, so that this and what is
/// added to the rules agree.
fn ignored(top: &Path, name: &str) -> bool {
    let folder = format!("{name}/");
    git::run(top, &["check-ignore", "--no-index", "-q", "--", &folder]).is_ok()
}

/// The known folders that are there and not ignored.
#[must_use]
pub fn huge_folders(top: &Path) -> Vec<String> {
    KNOWN_HUGE_FOLDERS
        .iter()
        // A link is not matched by a rule for a folder.
        .filter(|name| {
            top.join(name)
                .symlink_metadata()
                .is_ok_and(|found| found.is_dir())
        })
        .filter(|name| !ignored(top, name))
        .map(|name| (*name).to_owned())
        .collect()
}

/// Add the folder `name` to `.gitignore`, once.
///
/// # Errors
///
/// When it is not one of the known folders, or the file cannot be written.
pub fn ignore_folder(top: &Path, name: &str) -> Result<(), Error> {
    if !KNOWN_HUGE_FOLDERS.contains(&name) {
        return Err(Error::Invalid(crate::words::said(
            "Refusing to add unrecognized folder to .gitignore: {}",
            &[name],
        )));
    }
    if ignored(top, name) {
        return Ok(());
    }
    let file = top.join(".gitignore");
    let failed = |error: std::io::Error| Error::Invalid(error.to_string());
    let newline = std::fs::read(&file).is_ok_and(|text| !text.is_empty() && !text.ends_with(b"\n"));
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&file)
        .map_err(failed)?;
    let start = if newline { "\n" } else { "" };
    writeln!(file, "{start}{name}/").map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, status: char) -> ChangedFile {
        ChangedFile {
            path: path.to_owned(),
            status,
            lines: None,
        }
    }

    #[test]
    fn what_git_knows_and_what_must_stay_come_first() {
        let mut files = vec![
            file("a", '?'),
            file("b", 'M'),
            file("c", '?'),
            file("d", 'M'),
            file("e", 'A'),
        ];
        assert!(cap(&mut files, 3, |file| file.path == "c"));
        let paths: Vec<&str> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["b", "c", "d"]);
        assert!(!cap(&mut files, 3, |_| false));
    }

    #[test]
    fn a_folder_of_dependencies_is_offered_until_it_is_ignored() {
        let top = std::env::temp_dir().join(format!("orcxide-huge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        std::fs::create_dir_all(top.join("node_modules")).expect("directory");
        git::run(&top, &["init", "-q"]).expect("init");
        std::fs::write(top.join(".gitignore"), "*.log").expect("write");
        assert_eq!(huge_folders(&top), ["node_modules"]);
        ignore_folder(&top, "node_modules").expect("added");
        ignore_folder(&top, "node_modules").expect("once");
        let text = std::fs::read_to_string(top.join(".gitignore")).expect("read");
        assert_eq!(text, "*.log\nnode_modules/\n");
        assert_eq!(huge_folders(&top), [] as [String; 0]);
        assert!(ignore_folder(&top, "../x").is_err());
        let _ = std::fs::remove_dir_all(&top);
    }
}
