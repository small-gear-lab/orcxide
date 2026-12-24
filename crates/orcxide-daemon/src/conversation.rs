//! Which conversation the agent in a terminal is in, to be resumed after a restart.

use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use orcxide_core::agent_of;
use orcxide_protocol::Conversation;
use orcxide_terminal::Session;

/// The longest id that is taken, as by Orca.
const ID: usize = 512;
/// The longest path of a transcript that is taken.
const PATH: usize = 4096;

/// One short line of a file beside `status`.
fn told(status: &Path, extension: &str, limit: usize) -> Option<String> {
    let mut text = String::new();
    let file = File::open(status.with_extension(extension)).ok()?;
    file.take(limit as u64 + 1).read_to_string(&mut text).ok()?;
    let text = text.trim();
    let usable = !text.is_empty() && text.len() <= limit && !text.chars().any(char::is_control);
    usable.then(|| text.to_owned())
}

/// The conversation an agent told of in `status`, while that agent is in front in the terminal.
pub fn conversation(session: &Session, status: Option<&Path>) -> Option<Conversation> {
    let status = status?;
    // It becomes an argument of a command.
    let id = told(status, "session", ID).filter(|id| !id.starts_with('-'))?;
    let agent = told(status, "agent", ID)?;
    let running = session.foreground_programs().iter().any(|words| {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        agent_of(&words).is_some_and(|found| found == agent)
    });
    running.then(|| Conversation {
        agent,
        id,
        transcript: told(status, "transcript", PATH).map(PathBuf::from),
    })
}
