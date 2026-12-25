// A history of the shell for each workspace is a port of parts of Orca (https://github.com/stablyai/orca),
// commit 482c3f7633df:
//   src/main/pty/history/terminal-history.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Where Bash, zsh and fish keep what was typed in the terminals of one workspace.

use std::fs;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::Path;

/// The variable that has `shell` keep the history of `workspace` under `root`, made when it is not there. Nothing
/// for another shell, and when the directory cannot be made: the shell then keeps its own.
pub fn variable(shell: &str, workspace: &Path, root: &Path) -> Option<(String, String)> {
    let name = Path::new(shell).file_name()?.to_str()?.to_lowercase();
    let file = if name.starts_with("zsh") {
        Some("zsh_history")
    } else if name.starts_with("bash") {
        Some("bash_history")
    } else if name.starts_with("fish") {
        None
    } else {
        return None;
    };
    // FNV-1a, which stays the same from one build to the next.
    let hash = workspace
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
        });
    // Fish keeps its own files, named after the session.
    let Some(file) = file else {
        return Some(("fish_history".to_owned(), format!("orcxide_{hash:016x}")));
    };
    let directory = root.join(format!("{hash:016x}"));
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)
        .ok()?;
    let path = directory.join(file).to_str()?.to_owned();
    Some(("HISTFILE".to_owned(), path))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::variable;

    #[test]
    fn each_workspace_has_a_history_of_its_own() {
        let root = std::env::temp_dir().join(format!("orcxide-history-{}", std::process::id()));
        let one = variable("/bin/bash", Path::new("/a"), &root).expect("bash");
        let two = variable("bash", Path::new("/b"), &root).expect("bash");
        assert_eq!(one.0, "HISTFILE");
        assert_ne!(one.1, two.1);
        assert!(Path::new(&one.1).parent().is_some_and(Path::is_dir));
        let zsh = variable("/usr/bin/zsh", Path::new("/a"), &root).expect("zsh");
        assert!(zsh.1.ends_with("/zsh_history"), "{}", zsh.1);
        let fish = variable("fish", Path::new("/a"), &root).expect("fish");
        assert_eq!(fish.0, "fish_history");
        assert_eq!(variable("/bin/sh", Path::new("/a"), &root), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
