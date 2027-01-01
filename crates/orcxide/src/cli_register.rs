//! The `orcxide` command in `~/.local/bin`, for terminals other than orcxide's own.
//!
//! The states are those of Orca (<https://github.com/stablyai/orca>), commit 219953a35,
//! `src/main/cli/installation/cli-command-inspection.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::io;
use std::path::{Path, PathBuf};

/// What is at the place of the command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// A link to this program.
    Installed,
    /// This program itself, installed there: there is nothing to register or remove.
    Itself,
    Missing,
    /// A link to something else, as to an orcxide that has moved.
    Stale(PathBuf),
    /// A file or a directory, which is never replaced.
    Conflict,
}

pub fn state(link: &Path, program: &Path) -> State {
    let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    };
    match std::fs::symlink_metadata(link) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => State::Missing,
        Ok(found) if found.is_symlink() => match std::fs::read_link(link) {
            Ok(target) if same(link, program) || target == program => State::Installed,
            Ok(target) => State::Stale(target),
            Err(_) => State::Conflict,
        },
        Ok(_) if same(link, program) => State::Itself,
        _ => State::Conflict,
    }
}

/// Link `link` to `program`, where there is nothing or an older link.
pub fn register(link: &Path, program: &Path) -> io::Result<()> {
    match state(link, program) {
        State::Installed | State::Itself => return Ok(()),
        State::Conflict => return Err(io::ErrorKind::AlreadyExists.into()),
        State::Stale(_) => std::fs::remove_file(link)?,
        State::Missing => {}
    }
    if let Some(directory) = link.parent() {
        std::fs::create_dir_all(directory)?;
    }
    std::os::unix::fs::symlink(program, link)
}

/// Take the link away; what is no link of this program stays.
pub fn remove(link: &Path, program: &Path) -> io::Result<()> {
    match state(link, program) {
        State::Installed => std::fs::remove_file(link),
        State::Missing => Ok(()),
        _ => Err(io::ErrorKind::AlreadyExists.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::{State, register, remove, state};

    #[test]
    fn a_link_is_made_and_taken_away_and_a_file_of_another_stays() {
        let root = std::env::temp_dir().join(format!("orcxide-register-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let program = root.join("program");
        std::fs::write(&program, "").expect("write");
        let link = root.join("bin/orcxide");
        assert_eq!(state(&link, &program), State::Missing);
        register(&link, &program).expect("linked");
        assert_eq!(state(&link, &program), State::Installed);
        remove(&link, &program).expect("removed");
        assert_eq!(state(&link, &program), State::Missing);
        std::os::unix::fs::symlink(root.join("gone"), &link).expect("link");
        assert_eq!(state(&link, &program), State::Stale(root.join("gone")));
        assert!(remove(&link, &program).is_err());
        register(&link, &program).expect("replaced");
        assert_eq!(state(&link, &program), State::Installed);
        std::fs::remove_file(&link).expect("unlinked");
        std::fs::write(&link, "another's").expect("write");
        assert_eq!(state(&link, &program), State::Conflict);
        assert!(register(&link, &program).is_err() && remove(&link, &program).is_err());
        assert_eq!(std::fs::read_to_string(&link).expect("read"), "another's");
        let _ = std::fs::remove_dir_all(&root);
    }
}
