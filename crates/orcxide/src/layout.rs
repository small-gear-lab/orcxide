//! How the panes of a tab share its space: a tree of splits.

use serde::{Deserialize, Serialize};

/// Which way the children of a split are placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    Right,
    Down,
}

/// The number of a pane or of a split.
pub type Id = u64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Node {
    Pane(Id),
    Split {
        /// Keeps the sizes of the children across changes of the tree.
        id: Id,
        direction: Direction,
        children: Vec<Self>,
        /// The pixels of each child, once a divider was moved; empty for equal shares.
        #[serde(default)]
        sizes: Vec<u32>,
    },
}

impl Node {
    /// The panes in reading order.
    pub fn panes(&self) -> Vec<Id> {
        match self {
            Self::Pane(id) => vec![*id],
            Self::Split { children, .. } => children.iter().flat_map(Self::panes).collect(),
        }
    }

    /// The same tree with other numbers for the panes, without those that have none. Splits get numbers from
    /// `next_split`.
    pub fn renumbered(
        &self,
        pane: &mut impl FnMut(Id) -> Option<Id>,
        next_split: &mut impl FnMut() -> Id,
    ) -> Option<Self> {
        match self {
            Self::Pane(id) => pane(*id).map(Self::Pane),
            Self::Split {
                direction,
                children,
                sizes,
                ..
            } => {
                let before = children.len();
                let mut children: Vec<Self> = children
                    .iter()
                    .filter_map(|child| child.renumbered(pane, next_split))
                    .collect();
                if children.len() > 1 {
                    Some(Self::Split {
                        id: next_split(),
                        direction: *direction,
                        sizes: if children.len() == before {
                            sizes.clone()
                        } else {
                            Vec::new()
                        },
                        children,
                    })
                } else {
                    children.pop()
                }
            }
        }
    }

    /// Put the pane `new` after the pane `target`. A split in the same direction takes one more child; otherwise the
    /// place of `target` becomes the split `split`.
    ///
    /// Returns whether `target` is in the tree.
    pub fn split(&mut self, target: Id, direction: Direction, new: Id, split: Id) -> bool {
        self.split_at(target, direction, new, split, false)
    }

    /// [`Self::split`], with `new` before `target` when `before` says so.
    pub fn split_at(
        &mut self,
        target: Id,
        direction: Direction,
        new: Id,
        split: Id,
        before: bool,
    ) -> bool {
        match self {
            Self::Pane(id) if *id == target => {
                let mut children = vec![Self::Pane(target), Self::Pane(new)];
                if before {
                    children.reverse();
                }
                *self = Self::Split {
                    id: split,
                    direction,
                    children,
                    sizes: Vec::new(),
                };
                true
            }
            Self::Pane(_) => false,
            Self::Split {
                direction: along,
                children,
                sizes,
                ..
            } => {
                if *along == direction
                    && let Some(at) = children.iter().position(|c| *c == Self::Pane(target))
                {
                    children.insert(at + usize::from(!before), Self::Pane(new));
                    sizes.clear();
                    return true;
                }
                children
                    .iter_mut()
                    .any(|child| child.split_at(target, direction, new, split, before))
            }
        }
    }

    /// The tree with the pane `source` on this side of the pane `target`; nothing when that changes nothing or
    /// `target` is not in it. `split` numbers a split that this makes.
    pub fn moved(
        &self,
        source: Id,
        target: Id,
        direction: Direction,
        before: bool,
        split: Id,
    ) -> Option<Self> {
        if source == target {
            return None;
        }
        let mut tree = self.clone().without(source)?;
        let found = tree.split_at(target, direction, source, split, before);
        (found && !tree.same_shape(self)).then_some(tree)
    }

    /// Whether both look the same, whatever the splits are numbered and sized.
    fn same_shape(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Pane(a), Self::Pane(b)) => a == b,
            (
                Self::Split {
                    direction,
                    children,
                    ..
                },
                Self::Split {
                    direction: other_direction,
                    children: others,
                    ..
                },
            ) => {
                direction == other_direction
                    && children.len() == others.len()
                    && children.iter().zip(others).all(|(a, b)| a.same_shape(b))
            }
            _ => false,
        }
    }

    /// The pane that is next to `target` in the split that holds it, one place further `before` or after, along
    /// `direction`.
    pub fn neighbor(&self, target: Id, direction: Direction, before: bool) -> Option<Id> {
        let Self::Split {
            direction: along,
            children,
            ..
        } = self
        else {
            return None;
        };
        if let Some(at) = children.iter().position(|c| *c == Self::Pane(target)) {
            let at = if before {
                at.checked_sub(1)
            } else {
                Some(at + 1)
            };
            let next = at
                .filter(|_| *along == direction)
                .and_then(|at| children.get(at));
            return match next {
                Some(Self::Pane(id)) => Some(*id),
                _ => None,
            };
        }
        children
            .iter()
            .find_map(|child| child.neighbor(target, direction, before))
    }

    /// The same tree with equal shares: a split in a split that goes the same way joins it, so that three beside
    /// each other get a third each. Splits get new numbers from `next_split`, so that nothing of the old sizes stays.
    pub fn equalized(&self, next_split: &mut impl FnMut() -> Id) -> Self {
        let Self::Split {
            direction,
            children,
            ..
        } = self
        else {
            return self.clone();
        };
        let mut joined = Vec::new();
        for child in children {
            match child.equalized(next_split) {
                Self::Split {
                    direction: along,
                    children,
                    ..
                } if along == *direction => joined.extend(children),
                child => joined.push(child),
            }
        }
        Self::Split {
            id: next_split(),
            direction: *direction,
            children: joined,
            sizes: Vec::new(),
        }
    }

    /// Keep the sizes the children of the split `split` were given. Whether it is in the tree.
    pub fn resize(&mut self, split: Id, given: &[u32]) -> bool {
        let Self::Split {
            id,
            children,
            sizes,
            ..
        } = self
        else {
            return false;
        };
        if *id == split && children.len() == given.len() {
            given.clone_into(sizes);
            return true;
        }
        children.iter_mut().any(|child| child.resize(split, given))
    }

    /// The tree without the pane `target`, or nothing when it was the only one. A split left with one child gives its
    /// place to that child.
    pub fn without(self, target: Id) -> Option<Self> {
        match self {
            Self::Pane(id) => (id != target).then_some(Self::Pane(id)),
            Self::Split {
                id,
                direction,
                children,
                sizes,
            } => {
                let before = children.len();
                let mut children: Vec<Self> = children
                    .into_iter()
                    .filter_map(|child| child.without(target))
                    .collect();
                if children.len() > 1 {
                    Some(Self::Split {
                        id,
                        direction,
                        sizes: if children.len() == before {
                            sizes
                        } else {
                            Vec::new()
                        },
                        children,
                    })
                } else {
                    children.pop()
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_moves_beside_another_unless_it_is_there_already() {
        let mut tree = Node::Pane(1);
        tree.split(1, Direction::Right, 2, 10);
        tree.split(2, Direction::Right, 3, 11);
        let moved = |source, target, direction, before| {
            tree.moved(source, target, direction, before, 20)
                .map(|tree| tree.panes())
        };
        assert_eq!(moved(3, 1, Direction::Right, true), Some(vec![3, 1, 2]));
        assert_eq!(moved(1, 3, Direction::Right, false), Some(vec![2, 3, 1]));
        assert_eq!(moved(1, 3, Direction::Down, false), Some(vec![2, 3, 1]));
        // Where it is already, onto itself, and beside a pane that is not there.
        assert_eq!(moved(2, 1, Direction::Right, false), None);
        assert_eq!(moved(2, 3, Direction::Right, true), None);
        assert_eq!(moved(2, 2, Direction::Down, false), None);
        assert_eq!(moved(2, 9, Direction::Down, false), None);
    }

    #[test]
    fn sizes_are_kept_as_long_as_the_children_are() {
        let mut tree = Node::Pane(1);
        tree.split(1, Direction::Right, 2, 10);
        assert!(tree.resize(10, &[300, 500]));
        assert!(!tree.resize(11, &[300, 500]) && !tree.resize(10, &[1]));
        let renumbered = tree.renumbered(&mut |id| Some(id + 100), &mut || 20);
        assert!(matches!(renumbered, Some(Node::Split { sizes, .. }) if sizes == [300, 500]));
        tree.split(2, Direction::Right, 3, 11);
        assert!(matches!(tree, Node::Split { sizes, .. } if sizes.is_empty()));
    }

    #[test]
    fn equal_shares_join_splits_that_go_the_same_way() {
        let split = |id, direction, children| Node::Split {
            id,
            direction,
            children,
            sizes: vec![1, 9],
        };
        let inner = split(2, Direction::Right, vec![Node::Pane(2), Node::Pane(3)]);
        let tree = split(1, Direction::Right, vec![Node::Pane(1), inner]);
        let mut last = 10;
        let equal = tree.equalized(&mut || {
            last += 1;
            last
        });
        assert!(matches!(&equal, Node::Split { children, sizes, id, .. }
            if children.len() == 3 && sizes.is_empty() && *id > 10));
        assert_eq!(equal.panes(), [1, 2, 3]);
    }

    #[test]
    fn splitting_the_same_way_adds_a_sibling() {
        let mut tree = Node::Pane(1);
        assert!(tree.split(1, Direction::Right, 2, 10));
        assert!(tree.split(1, Direction::Right, 3, 11));
        assert!(matches!(&tree, Node::Split { children, .. } if children.len() == 3));
        assert_eq!(tree.panes(), [1, 3, 2]);
        assert!(!tree.split(9, Direction::Down, 4, 12));
    }

    #[test]
    fn a_split_with_one_pane_left_goes_away() {
        let mut tree = Node::Pane(1);
        tree.split(1, Direction::Right, 2, 10);
        tree.split(2, Direction::Down, 3, 11);
        assert_eq!(tree.panes(), [1, 2, 3]);
        let tree = tree.without(2).expect("two panes left");
        assert_eq!(tree.panes(), [1, 3]);
        let tree = tree.without(1).expect("one pane left");
        assert_eq!(tree, Node::Pane(3));
        assert_eq!(tree.without(3), None);
    }
}
