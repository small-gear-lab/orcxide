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
                ..
            } => {
                let mut children: Vec<Self> = children
                    .iter()
                    .filter_map(|child| child.renumbered(pane, next_split))
                    .collect();
                if children.len() > 1 {
                    Some(Self::Split {
                        id: next_split(),
                        direction: *direction,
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
        match self {
            Self::Pane(id) if *id == target => {
                *self = Self::Split {
                    id: split,
                    direction,
                    children: vec![Self::Pane(target), Self::Pane(new)],
                };
                true
            }
            Self::Pane(_) => false,
            Self::Split {
                direction: along,
                children,
                ..
            } => {
                if *along == direction
                    && let Some(at) = children.iter().position(|c| *c == Self::Pane(target))
                {
                    children.insert(at + 1, Self::Pane(new));
                    return true;
                }
                children
                    .iter_mut()
                    .any(|child| child.split(target, direction, new, split))
            }
        }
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
            } => {
                let mut children: Vec<Self> = children
                    .into_iter()
                    .filter_map(|child| child.without(target))
                    .collect();
                if children.len() > 1 {
                    Some(Self::Split {
                        id,
                        direction,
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
