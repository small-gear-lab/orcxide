//! What the daemon and its clients say to each other over a Unix socket. See `docs/ARCHITECTURE.md`.

mod connection;
mod frame;
mod message;
mod paths;

pub use connection::{ConnectError, connect};
pub use frame::{Frame, MAX_FRAME, read_frame, write_frame};
pub use message::{ClientMessage, ServerMessage, SessionId, SessionInfo, TerminalSize};
pub use paths::{RuntimeDirectory, profile, profile_part, runtime_directory};

/// Both sides must speak the same version.
pub const VERSION: u32 = 8;

/// Why a session cannot be attached to when its program has ended.
pub const ENDED: &str = "the program of this session has ended";

/// Why a session cannot be attached to when it ran before the daemon restarted, and can be brought back.
pub const LOST: &str = "this session was lost when the daemon stopped";
