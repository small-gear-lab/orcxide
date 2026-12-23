//! The layout of a window as the daemon keeps it: the panes are named by their sessions.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::layout::{Id, Node};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTab {
    /// A name the tab keeps, rather than the title of its terminal.
    #[serde(default)]
    pub title: Option<String>,
    /// Where the agent of the tab reports.
    #[serde(default)]
    pub status_file: Option<PathBuf>,
    pub layout: Node,
    pub active: Id,
    pub zoomed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedWorkspace {
    pub path: Option<PathBuf>,
    pub tabs: Vec<SavedTab>,
    pub current: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub workspaces: Vec<SavedWorkspace>,
    pub active: usize,
}
