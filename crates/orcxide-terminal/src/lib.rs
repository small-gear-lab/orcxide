//! A process in a PTY and the state of its screen, without any user interface.
//!
//! The emulation is `alacritty_terminal`. Nothing of it appears in the public types, so that the user interface (and later
//! the protocol between processes) does not depend on it.

mod graphics;
mod keeping;
mod keys;
mod kitty_files;
mod kitty_keys;
mod layers;
mod links;
mod mouse;
mod palette;
mod pictures;
mod placeholders;
mod pr_links;
mod predict;
mod program_status;
mod restore;
mod running;
mod scrollback;
mod search;
mod selection;
mod session;
mod snapshot;
mod themes;
mod wipe;

pub use graphics::{Picture, Placed};
pub use keys::{Modifiers, encode_key};
pub use kitty_keys::{Keyboard, Modifier, Stroke, encode_modifier, encode_stroke};
pub use links::{ScreenLink, Target, mentions};
pub use mouse::{MouseAction, MouseButton, MouseReport};
pub use palette::{COLORS, Palette, Rgb, Scheme};
pub use pr_links::PullLink;
pub use predict::{Grid, Mode as EchoMode, Overlay, Predictor};
pub use program_status::ProgramState;
pub use restore::Restoring;
pub use running::{Running, foreground_programs, running};
pub use scrollback::{SCROLLBACK_BYTES, SCROLLBACK_ROWS};
pub use search::{BadPattern, Found, MOST, Query, Towards};
pub use selection::{Position, SelectionKind};
pub use session::{
    Event, Feeder, IMAGES_VARIABLE, LIMIT_VARIABLE, Options, Remote, Session, Size, SpawnOptions,
    limit, reached, said_full,
};
pub use snapshot::{Cell, Cursor, Match, Slice, Snapshot};
pub use wipe::Wipe;
