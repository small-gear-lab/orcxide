// The stacks of undo and redo follow Orca (https://github.com/stablyai/orca), commit 482c3f76:
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/fileExplorerUndoRedo.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What can be undone and redone. It is kept in memory, and is of one directory: the explorer that shows another one
//! starts with none.

use std::collections::VecDeque;

const MAX_STEPS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Way {
    Undo,
    Redo,
}

/// An operation that is being undone or redone.
pub(super) struct Claim<T> {
    pub(super) op: T,
    sequence: u64,
    way: Way,
    mark: u64,
}

pub(super) struct History<T> {
    past: VecDeque<(u64, T)>,
    future: Vec<(u64, T)>,
    committed: u64,
    /// What is at or below this was dropped, so a replay must not write it back.
    floor: u64,
    replaying: bool,
    /// Whether the one that is replayed may still go to the redo stack.
    redoable: bool,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self {
            past: VecDeque::new(),
            future: Vec::new(),
            committed: 0,
            floor: 0,
            replaying: false,
            redoable: false,
        }
    }
}

impl<T> History<T> {
    /// Taken before an operation touches the disk.
    pub(super) const fn mark(&self) -> u64 {
        self.committed
    }

    fn insert(&mut self, at: usize, sequence: u64, op: T) {
        self.past.insert(at, (sequence, op));
        if self.past.len() > MAX_STEPS {
            self.past.pop_front();
        }
    }

    fn clear_future(&mut self) {
        self.future.clear();
        self.redoable = false;
    }

    pub(super) fn commit(&mut self, op: T) {
        self.committed += 1;
        self.insert(self.past.len(), self.committed, op);
        self.clear_future();
    }

    /// Something that cannot be undone was done: undo must not step past it.
    pub(super) fn drop_through(&mut self, mark: u64) {
        self.floor = self.floor.max(mark);
        let floor = self.floor;
        self.past.retain(|(sequence, _)| *sequence > floor);
        self.clear_future();
    }

    /// The operation to undo or redo now; nothing while another one is replayed.
    pub(super) fn take(&mut self, way: Way) -> Option<Claim<T>> {
        if self.replaying {
            return None;
        }
        let (sequence, op) = match way {
            Way::Undo => self.past.pop_back(),
            Way::Redo => self.future.pop(),
        }?;
        self.replaying = true;
        self.redoable = true;
        Some(Claim {
            op,
            sequence,
            way,
            mark: self.committed,
        })
    }

    /// Put a replayed operation where it belongs: on the other stack when it was done, back when it was refused.
    pub(super) fn settle(&mut self, claim: Claim<T>, done: bool) {
        let Claim {
            op,
            sequence,
            way,
            mark,
        } = claim;
        self.replaying = false;
        let to_past = (way == Way::Undo) != done;
        if to_past {
            if sequence > self.floor {
                // What was done since the replay started stays above it.
                let newer = self.past.iter().position(|(sequence, _)| *sequence > mark);
                self.insert(newer.unwrap_or(self.past.len()), sequence, op);
            }
        } else if self.redoable {
            self.future.push((sequence, op));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{History, Way};

    fn replay(history: &mut History<u32>, way: Way, done: bool) -> Option<u32> {
        let claim = history.take(way)?;
        let op = claim.op;
        history.settle(claim, done);
        Some(op)
    }

    #[test]
    fn what_is_undone_can_be_redone_until_something_new_is_done() {
        let mut history = History::default();
        history.commit(1);
        history.commit(2);
        assert_eq!(replay(&mut history, Way::Undo, true), Some(2));
        assert_eq!(replay(&mut history, Way::Redo, true), Some(2));
        assert_eq!(replay(&mut history, Way::Undo, false), Some(2));
        assert_eq!(replay(&mut history, Way::Undo, true), Some(2));
        history.commit(3);
        assert_eq!(replay(&mut history, Way::Redo, true), None);
        assert_eq!(replay(&mut history, Way::Undo, true), Some(3));
        assert_eq!(replay(&mut history, Way::Undo, true), Some(1));
        assert_eq!(replay(&mut history, Way::Undo, true), None);
    }

    #[test]
    fn what_cannot_be_undone_ends_the_history() {
        let mut history = History::default();
        history.commit(1);
        let mark = history.mark();
        history.commit(2);
        history.drop_through(mark);
        assert_eq!(replay(&mut history, Way::Undo, true), Some(2));
        assert_eq!(replay(&mut history, Way::Undo, true), None);
        // Dropped while it is replayed: it does not come back.
        history.commit(3);
        let claim = history.take(Way::Undo).expect("claimed");
        assert!(history.take(Way::Undo).is_none());
        history.drop_through(history.mark());
        history.settle(claim, false);
        assert_eq!(replay(&mut history, Way::Undo, true), None);
    }

    #[test]
    fn only_so_many_steps_are_kept() {
        let mut history = History::default();
        (0..60).for_each(|step| history.commit(step));
        let undone = std::iter::from_fn(|| replay(&mut history, Way::Undo, true)).count();
        assert_eq!(undone, 50);
    }
}
