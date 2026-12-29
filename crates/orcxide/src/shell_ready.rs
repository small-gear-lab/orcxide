//! When a new shell takes what is typed into it: when its line editor asks for marked pastes, or else when what it
//! drew stays. Text that is sent earlier is echoed ahead of the prompt, is shown a second time behind it, and can be
//! taken by what the start of the shell asks.

use std::time::Duration;

/// How long a new shell is waited for, as long as Orca waits.
const WAIT: Duration = Duration::from_secs(15);
/// How often it is looked at.
pub const LOOK: Duration = Duration::from_millis(50);
/// For how many looks a screen that says something stays as it is, of a shell that does not say it is ready.
const SETTLED: u32 = 20;

/// What was seen of a shell that is waited for.
#[derive(Default)]
pub struct Waiting {
    screen: String,
    still: u32,
    waited: Duration,
}

impl Waiting {
    /// Whether to type now, one [`LOOK`] after the last one.
    pub fn look(&mut self, takes_paste: bool, screen: String) -> bool {
        self.waited += LOOK;
        self.still = if !screen.trim().is_empty() && screen == self.screen {
            self.still + 1
        } else {
            0
        };
        self.screen = screen;
        takes_paste || self.still >= SETTLED || self.waited >= WAIT
    }
}
