//! Which of a bot's chats is its Home Chat: the one that opens with the bot and that what is not of another chat goes
//! to. The chat itself is the record of the agent.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const FILE: &str = ".home-chat.toml";

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeChat {
    /// The agent it was started with, as the bot's settings name it.
    pub agent: String,
    /// Where the terminal that holds it reports.
    pub tab: Option<PathBuf>,
    /// Its conversation, once the agent told of it.
    pub session: Option<String>,
}

impl HomeChat {
    /// That of the bot whose home this is, when it has one that can be read.
    #[must_use]
    pub fn read(home: &Path) -> Option<Self> {
        toml::from_str(&fs::read_to_string(home.join(FILE)).ok()?).ok()
    }

    /// Keep this as the Home Chat of the bot whose home is `home`.
    ///
    /// # Errors
    ///
    /// When it cannot be written.
    pub fn write(&self, home: &Path) -> io::Result<()> {
        let text = toml::to_string(self).map_err(io::Error::other)?;
        let next = home.join(format!("{FILE}.next"));
        fs::write(&next, text)?;
        fs::rename(next, home.join(FILE))
    }
}
