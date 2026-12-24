//! The layout of a window as the daemon keeps it: the panes are named by their sessions.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::layout::{Id, Node};

/// Where on an SSH host a terminal was started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnHost {
    pub host: String,
    /// The workspace on it; none for a plain shell of the host.
    pub directory: Option<PathBuf>,
}

/// A conversation whose process was stopped, to be continued.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asleep {
    pub name: String,
    pub agent: String,
    pub session: String,
    pub directory: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTab {
    /// A name the tab keeps, rather than the title of its terminal.
    #[serde(default)]
    pub title: Option<String>,
    /// What the user called the tab.
    #[serde(default)]
    pub custom_title: Option<String>,
    /// The SSH host its terminal is on.
    #[serde(default)]
    pub host: Option<OnHost>,
    /// Where the agent of the tab reports.
    #[serde(default)]
    pub status_file: Option<PathBuf>,
    /// The agent of the catalog that runs in the tab.
    #[serde(default)]
    pub agent: Option<String>,
    /// Where each pane reports, by its session.
    #[serde(default)]
    pub pane_status: Vec<(Id, PathBuf)>,
    pub layout: Node,
    pub active: Id,
    pub zoomed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedWorkspace {
    #[serde(default)]
    pub asleep: Vec<Asleep>,
    pub path: Option<PathBuf>,
    /// When it was last shown, in seconds since 1970.
    #[serde(default)]
    pub used: Option<u64>,
    /// When something last happened in it.
    #[serde(default)]
    pub stirred: Option<u64>,
    pub tabs: Vec<SavedTab>,
    pub current: usize,
    /// The tab groups; none while all tabs stand in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<SavedGroups>,
}

/// Tab groups that stand side by side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedGroups {
    /// A tree whose panes are the groups.
    pub layout: Node,
    pub groups: Vec<SavedGroup>,
    pub focused: Id,
}

/// One group. Its terminal tabs are named by their places in the list of tabs; other tabs are not remembered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedGroup {
    pub id: Id,
    pub tabs: Vec<usize>,
    pub shown: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub workspaces: Vec<SavedWorkspace>,
    pub active: usize,
}

#[cfg(test)]
mod tests {
    use super::Saved;

    #[test]
    fn a_layout_from_before_the_tab_groups_is_read() {
        let before = r#"{"workspaces":[{"path":null,"tabs":[{"layout":{"Pane":3},"active":3,"zoomed":false}],
            "current":0}],"active":0}"#;
        let saved: Saved = serde_json::from_str(before).expect("read");
        assert_eq!(saved.workspaces[0].tabs.len(), 1);
        assert_eq!(saved.workspaces[0].groups, None);
    }
}
