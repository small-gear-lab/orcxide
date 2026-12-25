//! Why the cleanup rules leave a worktree; the window and the command line judge alike.

use orcxide_core::{Loss, State};

/// What is known of a worktree that could go.
pub struct Facts<'a> {
    pub pinned: bool,
    /// A terminal, an agent, a program, review notes or an unsaved file is in it.
    pub in_use: bool,
    /// Absent when git could not say.
    pub state: Option<State>,
    pub loss: Option<&'a Loss>,
    /// The days it has to be left alone.
    pub idle_days: u32,
    /// Whether files that git ignores may go with it.
    pub delete_ignored: bool,
}

/// Why a worktree stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    Pinned,
    InUse,
    Unknown,
    Changes,
    Unmerged,
    Recent,
    Ignored,
}

/// Why it stays; none when the rules would remove it.
pub fn kept_because(facts: &Facts) -> Option<Kept> {
    if facts.pinned {
        return Some(Kept::Pinned);
    }
    if facts.in_use {
        return Some(Kept::InUse);
    }
    let (Some(state), Some(loss)) = (facts.state, facts.loss) else {
        return Some(Kept::Unknown);
    };
    if state.changed || !loss.changed.is_empty() || !loss.untracked.is_empty() {
        return Some(Kept::Changes);
    }
    // `commits` also counts when there is no branch to compare with, as for a detached `HEAD`.
    if state.ahead > 0 || loss.commits > 0 {
        return Some(Kept::Unmerged);
    }
    if state.idle_seconds < u64::from(facts.idle_days) * 86_400 {
        return Some(Kept::Recent);
    }
    (!facts.delete_ignored && !loss.ignored.is_empty()).then_some(Kept::Ignored)
}
