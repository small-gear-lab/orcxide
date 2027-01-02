//! The layout of a window as the daemon keeps it: the panes are named by their sessions.

use std::path::PathBuf;
use std::time::SystemTime;

use orcxide_protocol::SessionId;
use serde::{Deserialize, Serialize};

use crate::layout::{Id, Node};

/// Where on an SSH host a terminal was started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnHost {
    pub host: String,
    /// The workspace on it; none for a plain shell of the host.
    pub directory: Option<PathBuf>,
    /// The key of its session in the relay of the host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The agent that was started in it: `claude` or `codex`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// A conversation whose process was stopped, to be continued.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asleep {
    pub name: String,
    pub agent: String,
    pub session: String,
    pub directory: Option<PathBuf>,
}

/// The messages that wait for the agent of one pane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queued {
    pub messages: Vec<String>,
    /// The agent they were written for.
    pub kind: String,
    /// When the agent had reported as one of them was sent: the next waits for it to report again.
    pub sent: Option<SystemTime>,
    /// The user stopped the agent: nothing is sent until they say so.
    pub paused: bool,
}

impl Queued {
    /// Keep a message that could not be sent, first, until the user says to go on.
    pub fn put_back(&mut self, kind: &str, text: String) {
        kind.clone_into(&mut self.kind);
        self.messages.insert(0, text);
        self.paused = true;
    }
}

/// A message that was not sent: its words and the files attached to it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attached: Vec<PathBuf>,
}

#[expect(clippy::struct_excessive_bools, reason = "each is a thing of its own")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTab {
    /// Its agent was cut off by a restart and waits to be asked to carry on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub to_resume: bool,
    /// The agents that were stopped for sitting idle, by the sessions of their panes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hibernated: Vec<(SessionId, Asleep)>,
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
    /// The titles that were given to panes, by their sessions.
    #[serde(default)]
    pub pane_titles: Vec<(Id, String)>,
    /// The messages that wait for the agent of each pane, by its session.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued: Vec<(Id, Queued)>,
    /// What was written and not sent in the message box of each pane, by its session.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub drafts: Vec<(Id, Draft)>,
    pub layout: Node,
    pub active: Id,
    pub zoomed: bool,
    #[serde(default)]
    pub pinned: bool,
    /// The color that was chosen for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// When it was cleared from the activity list, in milliseconds since 1970.
    #[serde(default)]
    pub cleared: Option<u64>,
    /// Its agent was in the middle of a turn.
    #[serde(default)]
    pub working: bool,
    /// The pane that was shown as a chat, by its session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<Id>,
    /// The conversation that its agent, which was stopped for sitting idle, goes on with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resting: Option<String>,
    /// The name that its chat was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_name: Option<String>,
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
    /// The files that have tabs, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<SavedFile>,
    /// The tab groups; none while all tabs stand in one and all are terminals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<SavedGroups>,
}

/// The tab of a file. What was typed there and not saved is kept apart, as a draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedFile {
    pub path: PathBuf,
    /// It gives its tab to the next file that is only looked at.
    #[serde(default)]
    pub preview: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// A new file that was not named yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untitled: Option<Untitled>,
}

/// How a new file that was not named yet was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Untitled {
    /// Empty: it goes with its tab when nothing was ever put into it.
    Empty,
    /// With something in it, from a template or a plugin: it stays.
    Filled,
}

/// A tab of a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SavedItem {
    /// By its place in the list of terminal tabs.
    Terminal(usize),
    /// By its place in the list of files.
    File(usize),
    Diff,
    Browser,
    Graph,
    Emulator,
}

/// The pages of the browser of the window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedBrowser {
    pub pages: Vec<String>,
    /// The place of the page that was shown.
    pub shown: usize,
    /// The "Viewport Size" of each page; none for the pages of a file that says none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub viewports: Vec<Option<String>>,
    /// The directory of the workspace of each page, nothing for the one without; none for a file that says none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workspaces: Vec<String>,
    /// The places of the pages that their workspaces showed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fronts: Vec<usize>,
    /// The profile of each page; none for the pages of a file that says none, which are of the usual one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<String>,
}

/// Tab groups that stand side by side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedGroups {
    /// A tree whose panes are the groups.
    pub layout: Node,
    pub groups: Vec<SavedGroup>,
    pub focused: Id,
}

/// One group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedGroup {
    pub id: Id,
    /// The terminal tabs, by their places in the list of tabs, and the one shown: what was written before the other
    /// tabs were remembered has only these.
    pub tabs: Vec<usize>,
    pub shown: Option<usize>,
    /// All tabs in the order of the strip, and the one shown.
    #[serde(default)]
    pub items: Vec<SavedItem>,
    #[serde(default)]
    pub front: Option<SavedItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub workspaces: Vec<SavedWorkspace>,
    pub active: usize,
    /// Kept while a workspace has a tab of the browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<SavedBrowser>,
    /// The tabs of the floating terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floating: Option<SavedFloating>,
    /// What is in the windows beside the main one, which is what stands above.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<SavedWindow>,
    /// The accounts that automatic switching leaves alone, each as `agent:name`, until when.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub cooldowns: std::collections::BTreeMap<String, u64>,
}

impl Saved {
    /// Leave out every terminal: its session was stopped, and it is not to come back.
    pub fn forget_terminals(&mut self) {
        let windows = self.windows.iter_mut().flat_map(|w| &mut w.workspaces);
        for workspace in self.workspaces.iter_mut().chain(windows) {
            workspace.tabs.clear();
            workspace.current = 0;
            workspace.groups = None;
        }
        self.floating = None;
    }
}

/// A window beside the main one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub workspaces: Vec<SavedWorkspace>,
    pub active: usize,
    /// How large it was, and where.
    #[serde(default)]
    pub bounds: crate::window_state::Kept,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedFloating {
    pub sessions: Vec<Id>,
    /// Its notes, each with the place of its tab.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<(usize, SavedFile)>,
    /// The place of the tab of the browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<usize>,
    pub current: usize,
    pub open: bool,
    pub maximized: bool,
    /// From the right and from the bottom of the window, the width and the height, in pixels.
    pub place: [i32; 4],
}

#[cfg(test)]
mod tests {
    use super::Saved;

    #[test]
    fn terminals_that_were_stopped_are_left_out() {
        let text = r#"{"workspaces":[{"path":"/a","tabs":[{"layout":{"Pane":3},"active":3,"zoomed":false}],
            "current":0}],"active":0,"windows":[{"workspaces":[{"path":"/b","tabs":[{"layout":{"Pane":4},
            "active":4,"zoomed":false}],"current":0}],"active":0}]}"#;
        let mut saved: Saved = serde_json::from_str(text).expect("read");
        saved.forget_terminals();
        assert_eq!(saved.workspaces[0].tabs.len(), 0);
        assert_eq!(saved.windows[0].workspaces[0].tabs.len(), 0);
    }

    #[test]
    fn a_layout_from_before_the_tab_groups_is_read() {
        let before = r#"{"workspaces":[{"path":null,"tabs":[{"layout":{"Pane":3},"active":3,"zoomed":false}],
            "current":0}],"active":0}"#;
        let saved: Saved = serde_json::from_str(before).expect("read");
        assert_eq!(saved.workspaces[0].tabs.len(), 1);
        assert_eq!(saved.workspaces[0].groups, None);
        assert_eq!(saved.workspaces[0].files, []);
        assert_eq!(saved.browser, None);
    }
}
