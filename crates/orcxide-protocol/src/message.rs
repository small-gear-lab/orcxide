//! The control messages.

use std::path::PathBuf;

use orcxide_core::{BaseNotice, Details, Hooks, NewWorktree, Project, Removal, RepositorySettings};
use serde::{Deserialize, Serialize};

/// The number of a session, never used twice by one daemon.
pub type SessionId = u64;

/// What is thrown away of the screen of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenWipe {
    Clear,
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSize {
    pub columns: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub session: SessionId,
    pub size: TerminalSize,
    /// Where the program is now; a daemon from before this leaves this and the title out.
    #[serde(default)]
    pub working_directory: Option<PathBuf>,
    /// What the program calls the terminal.
    #[serde(default)]
    pub title: Option<String>,
    /// Its first process; a daemon from before this does not say.
    #[serde(default)]
    pub process: Option<u32>,
    /// Whether a window or a command receives its output; unknown to a daemon from before this.
    #[serde(default)]
    pub shown: Option<bool>,
    /// The file in which what runs in it reports, when it was started with one.
    #[serde(default)]
    pub status: Option<std::path::PathBuf>,
}

/// A conversation of an agent that was running in a terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    /// The agent of the catalog.
    pub agent: String,
    /// What the agent calls the conversation.
    pub id: String,
    /// The file the agent writes it to, when it says so.
    #[serde(default)]
    pub transcript: Option<PathBuf>,
}

/// What is known of a session that was lost when the daemon stopped.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lost {
    /// Where the program was.
    #[serde(default)]
    pub directory: Option<PathBuf>,
    #[serde(default)]
    pub conversation: Option<Conversation>,
}

/// Some of the lines that a session wrote, each with a number that stays its own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TailPage {
    pub lines: Vec<String>,
    /// The number of the oldest line that is kept.
    pub oldest: u64,
    /// The number that the line that is asked for next has.
    pub next: u64,
    /// How many lines were ended since the beginning.
    pub latest: u64,
    /// Lines between the cursor and the oldest one that is kept are gone.
    pub truncated: bool,
    /// More lines follow.
    pub limited: bool,
}

/// `request` is a number of the client's choice, repeated in the answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Hello {
        version: u32,
    },
    /// Start a process. The one that asks receives its output.
    Spawn {
        request: u64,
        command: Option<(String, Vec<String>)>,
        working_directory: Option<PathBuf>,
        /// Variables it gets; a daemon from before this leaves them out.
        #[serde(default)]
        environment: Vec<(String, String)>,
        /// Start where the process of this session is, when that is known.
        beside: Option<SessionId>,
        size: TerminalSize,
        /// The lost session this one takes the place of: it starts where that one was. A daemon from before this
        /// loses none.
        #[serde(default)]
        restores: Option<SessionId>,
    },
    /// The lines of a session by their numbers, from `cursor` on; without one, only where they are. A daemon from
    /// before this hangs up on who asks.
    Tail {
        request: u64,
        session: SessionId,
        cursor: Option<u64>,
        limit: usize,
    },
    /// Receive what rebuilds the screen of a session, then its output.
    Attach {
        request: u64,
        session: SessionId,
    },
    Resize {
        session: SessionId,
        size: TerminalSize,
        /// Then clear or reset the screen, which the sender has done itself. A daemon from before this ignores the
        /// field and keeps what it has.
        #[serde(default)]
        wipe: Option<ScreenWipe>,
    },
    /// Hang the process up.
    Close {
        session: SessionId,
    },
    List {
        request: u64,
    },
    /// Keep the layout of the window, for the next window. The daemon does not look into it.
    SetLayout {
        layout: String,
    },
    GetLayout {
        request: u64,
    },
    /// The repositories with their worktrees.
    Projects {
        request: u64,
    },
    AddRepository {
        request: u64,
        directory: PathBuf,
    },
    /// Take a repository off the list; nothing on disk changes.
    ForgetRepository {
        request: u64,
        repository: PathBuf,
    },
    /// The name a repository is shown by, and its settings.
    ConfigureRepository {
        request: u64,
        repository: PathBuf,
        name: String,
        settings: Box<RepositorySettings>,
    },
    CreateWorktree {
        request: u64,
        repository: PathBuf,
        wanted: NewWorktree,
        /// A file for the step it is at; `<watch>.cancel` asks to give it up. A daemon from before this does neither.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        watch: Option<PathBuf>,
    },
    RemoveWorktree {
        request: u64,
        repository: PathBuf,
        path: PathBuf,
        how: Removal,
    },
    SetDetails {
        request: u64,
        path: PathBuf,
        details: Details,
    },
    /// The commands `orca.yaml` wants run for a worktree.
    Hooks {
        request: u64,
        repository: PathBuf,
        path: PathBuf,
    },
    /// The user accepted these commands of a repository.
    AcceptHooks {
        request: u64,
        repository: PathBuf,
        commands: String,
        /// Take back instead everything that was accepted of the repository. A daemon from before this keeps the
        /// approvals, which the client sees.
        #[serde(default)]
        revoke: bool,
    },
    /// End the daemon and every session.
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Hello {
        version: u32,
    },
    Spawned {
        request: u64,
        session: SessionId,
        /// The process that was started; a daemon from before this does not say.
        #[serde(default)]
        process: Option<u32>,
    },
    /// The output that follows, up to `Replayed`, rebuilds the screen.
    Attached {
        request: u64,
        session: SessionId,
        size: TerminalSize,
        #[serde(default)]
        process: Option<u32>,
    },
    Replayed {
        session: SessionId,
    },
    Refused {
        request: u64,
        reason: String,
        /// With the reason `LOST`: what is known of the session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lost: Option<Lost>,
    },
    Sessions {
        request: u64,
        sessions: Vec<SessionInfo>,
    },
    Layout {
        request: u64,
        layout: Option<String>,
    },
    Tail {
        request: u64,
        page: TailPage,
    },
    Projects {
        request: u64,
        projects: Vec<Project>,
    },
    Hooks {
        request: u64,
        hooks: Hooks,
    },
    /// A change to the repositories was made; `path` is what it was about.
    Changed {
        request: u64,
        path: PathBuf,
        /// What is to be said of the base of a worktree that was made.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notice: Option<BaseNotice>,
    },
    /// In a replay: what follows was written for this size.
    Resized {
        session: SessionId,
        size: TerminalSize,
    },
    /// The process ended, and all its output was sent.
    Exited {
        session: SessionId,
    },
}
