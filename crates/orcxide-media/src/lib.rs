//! A player of one file of sound or video: it is told what to do, and asked how it stands and for the picture to show.
//! What plays is the platform's; on Linux, `GStreamer`.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::Player;

#[cfg(not(target_os = "linux"))]
mod none;
#[cfg(not(target_os = "linux"))]
pub use none::Player;

/// Where the sound goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    /// To the speakers of the system.
    System,
    /// Nowhere, in the time it would take: for tests.
    Silent,
}

/// One picture of a video.
#[derive(Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// Blue, green, red and alpha of each pixel, row by row with nothing between them.
    pub bgra: Vec<u8>,
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Frame({}x{})", self.width, self.height)
    }
}

/// Whether a player plays.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Run {
    #[default]
    Paused,
    Playing,
    /// It played to the end.
    Ended,
    /// The file cannot be played.
    Failed,
}

/// How a player stands.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct State {
    /// Where it is, in seconds.
    pub position: f64,
    /// How long the file is, in seconds, when that is known.
    pub duration: Option<f64>,
    pub run: Run,
    /// It can be moved to any time in it.
    pub seekable: bool,
    /// The width and height of the pictures of a video.
    pub size: Option<(u32, u32)>,
    /// It has read what the file is.
    pub ready: bool,
    /// It is opening or moving, so what it says is not final.
    pub settling: bool,
}
