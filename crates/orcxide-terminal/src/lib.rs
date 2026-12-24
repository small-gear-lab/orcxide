//! A process in a PTY and the state of its screen, without any user interface.
//!
//! The emulation is `alacritty_terminal`. Nothing of it appears in the public types, so that the user interface (and later
//! the protocol between processes) does not depend on it.

mod keys;
mod links;
mod mouse;
mod palette;
mod restore;
mod running;
mod scrollback;
mod search;
mod selection;
mod session;
mod snapshot;
mod themes;
mod wipe;

pub use keys::{Modifiers, encode_key};
pub use links::{ScreenLink, Target};
pub use mouse::{MouseAction, MouseButton, MouseReport};
pub use palette::{COLORS, Palette, Rgb, Scheme};
pub use restore::Restoring;
pub use running::Running;
pub use scrollback::{SCROLLBACK_BYTES, SCROLLBACK_ROWS};
pub use search::{BadPattern, Found, MOST, Query, Towards};
pub use selection::{Position, SelectionKind};
pub use session::{Event, Feeder, Options, Remote, Session, Size, SpawnOptions};
pub use snapshot::{Cell, Cursor, Match, Snapshot};
pub use wipe::Wipe;
