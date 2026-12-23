//! The layout of a window as the daemon keeps it: the panes are named by their sessions.

use serde::{Deserialize, Serialize};

use crate::layout::{Id, Node};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTab {
    pub layout: Node,
    pub active: Id,
    pub zoomed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub tabs: Vec<SavedTab>,
    pub current: usize,
}
