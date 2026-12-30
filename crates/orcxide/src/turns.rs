//! Whose turn a chat of a bot is in. The window marks that the owner entered something in a pane; the hook that
//! opens a turn takes the mark, so only a turn of the owner's own message counts as theirs. What orcxide or another
//! agent enters leaves no mark.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long after the owner's Return the hook may open the turn it was for.
const FRESH: Duration = Duration::from_secs(15);

fn typed_file(status: &Path) -> PathBuf {
    status.with_extension("typed")
}

fn turn_file(status: &Path) -> PathBuf {
    status.with_extension("turn")
}

/// The owner entered a message in the pane that reports in `status`.
pub fn mark_typed(status: &Path) {
    // Without the mark the turn counts as not the owner's, which refuses rather than allows.
    let _ = std::fs::write(typed_file(status), "");
}

/// A turn opens in the chat that reports in `status`.
pub fn open_turn(status: &Path) {
    let typed = typed_file(status);
    let fresh = std::fs::metadata(&typed)
        .and_then(|mark| mark.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age < FRESH));
    let _ = std::fs::remove_file(&typed);
    let said = if fresh { "owner" } else { "other" };
    let _ = std::fs::write(turn_file(status), said);
}

/// Whether `input`, given to a hook, is of the prompt that opens a turn.
pub fn prompted(input: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(input)
        .is_ok_and(|given| given["hook_event_name"] == "UserPromptSubmit")
}

/// Whether the owner's own message opened the turn that runs.
#[must_use]
pub fn owners_turn(status: &Path) -> bool {
    std::fs::read_to_string(turn_file(status)).is_ok_and(|said| said.starts_with("owner"))
}

/// Take the one sentence an answer may hold besides what was asked for: true once in a turn of the owner.
pub fn take_sentence(status: &Path) -> bool {
    let free = std::fs::read_to_string(turn_file(status)).is_ok_and(|said| said == "owner");
    free && std::fs::write(turn_file(status), "owner-told").is_ok()
}

#[cfg(test)]
mod tests {
    use super::{mark_typed, open_turn, owners_turn};

    #[test]
    fn a_turn_is_the_owners_only_when_their_entry_opened_it() {
        let root = std::env::temp_dir().join(format!("orcxide-turns-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let status = root.join("one.status");
        assert!(!owners_turn(&status));
        mark_typed(&status);
        open_turn(&status);
        assert!(owners_turn(&status));
        // The next turn was entered by no one the window saw.
        open_turn(&status);
        assert!(!owners_turn(&status));
        let _ = std::fs::remove_dir_all(&root);
    }
}
