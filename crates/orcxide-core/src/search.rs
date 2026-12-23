//! Finding text in the files of a workspace.

use std::fs;
use std::path::Path;

use crate::files::files;
use crate::git::{self, Error};

/// How many matching lines are given.
const HITS: usize = 500;
/// How much of a line is given, in characters.
const WIDTH: usize = 200;
/// The largest file that is looked into without git, in bytes.
const FILE: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// From `root`.
    pub path: String,
    pub line: u32,
    pub text: String,
}

fn hit(path: &str, line: u32, text: &str) -> Hit {
    Hit {
        path: path.to_owned(),
        line,
        text: text.trim().chars().take(WIDTH).collect(),
    }
}

/// The lines under `root` that hold `query`, whatever the case of the letters. Ignored files are not looked into.
///
/// # Errors
///
/// When `git` fails on a repository.
pub fn search(root: &Path, query: &str) -> Result<Vec<Hit>, Error> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    if git::run(root, &["rev-parse", "--is-inside-work-tree"]).is_err() {
        return Ok(walk(root, query));
    }
    let arguments = [
        "grep",
        "--line-number",
        "--null",
        "-I",
        "--untracked",
        "--ignore-case",
        "--fixed-strings",
        "--no-textconv",
        "--no-color",
        "-e",
        query,
    ];
    let found = match git::run_lossy(root, &arguments) {
        Ok(found) => found,
        // It ends with 1 and says nothing when nothing matches.
        Err(Error::Git(said)) if said.is_empty() => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    Ok(found
        .lines()
        .filter_map(|record| {
            let mut fields = record.splitn(3, '\0');
            let (path, line) = (fields.next()?, fields.next()?.parse().ok()?);
            Some(hit(path, line, fields.next()?))
        })
        .take(HITS)
        .collect())
}

fn walk(root: &Path, query: &str) -> Vec<Hit> {
    let wanted = query.to_lowercase();
    let mut hits = Vec::new();
    for path in files(root) {
        let file = root.join(&path);
        if fs::metadata(&file).map_or(true, |m| m.len() > FILE) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let matching = (1..)
            .zip(text.lines())
            .filter(|(_, line)| line.to_lowercase().contains(&wanted));
        hits.extend(matching.map(|(number, line)| hit(&path, number, line)));
        if hits.len() >= HITS {
            hits.truncate(HITS);
            break;
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_found_with_and_without_git() {
        let root = std::env::temp_dir().join(format!("orcxide-search-{}", std::process::id()));
        fs::create_dir_all(root.join("d")).expect("directory");
        fs::write(root.join("d/a:b"), "one\n  Two -e\n").expect("write");
        let found = [hit("d/a:b", 2, "Two -e")];
        assert_eq!(search(&root, "two").expect("plain"), found);
        git::run(&root, &["init", "-q"]).expect("git");
        assert_eq!(search(&root, "two").expect("git"), found);
        assert_eq!(search(&root, "-e").expect("git"), found);
        assert_eq!(search(&root, "absent").expect("git"), []);
        assert_eq!(search(&root, "").expect("git"), []);
        let _ = fs::remove_dir_all(&root);
    }
}
