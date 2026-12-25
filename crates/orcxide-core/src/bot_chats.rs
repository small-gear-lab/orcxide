//! What the user did to the chats of a bot: the names given to them and those taken off its list. The chats themselves
//! are the records of the agents, which are not touched.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

const FILE: &str = "chats.toml";
/// The longest name a chat can be given.
const NAME: usize = 200;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChatNotes {
    /// Of those that are no longer listed.
    removed: BTreeSet<String>,
    /// A table: it is written after the plain values.
    names: BTreeMap<String, String>,
}

impl ChatNotes {
    /// The notes of the bot whose home this is.
    ///
    /// # Errors
    ///
    /// When the file is there and cannot be read.
    pub fn read(home: &Path) -> io::Result<Self> {
        match fs::read_to_string(home.join(FILE)) {
            Ok(text) => toml::from_str(&text).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    fn change(home: &Path, change: impl FnOnce(&mut Self)) -> io::Result<()> {
        let mut notes = Self::read(home)?;
        change(&mut notes);
        let text = toml::to_string(&notes).map_err(io::Error::other)?;
        let next = home.join(format!("{FILE}.next"));
        fs::write(&next, text)?;
        fs::rename(next, home.join(FILE))
    }

    /// Call the chat `id` by `name`; an empty name gives it back its own.
    ///
    /// # Errors
    ///
    /// When the notes cannot be read or written.
    pub fn rename(home: &Path, id: &str, name: &str) -> io::Result<()> {
        let name: String = name.trim().chars().take(NAME).collect();
        Self::change(home, |notes| {
            if name.is_empty() {
                notes.names.remove(id);
            } else {
                notes.names.insert(id.to_owned(), name);
            }
        })
    }

    /// Take the chat `id` off the list.
    ///
    /// # Errors
    ///
    /// When the notes cannot be read or written.
    pub fn remove(home: &Path, id: &str) -> io::Result<()> {
        Self::change(home, |notes| {
            notes.names.remove(id);
            notes.removed.insert(id.to_owned());
        })
    }

    /// Take the chat `id` off the list and keep what it is called, so that [`Self::reopen`] brings it back as it was.
    ///
    /// # Errors
    ///
    /// When the notes cannot be read or written.
    pub fn close(home: &Path, id: &str) -> io::Result<()> {
        Self::change(home, |notes| {
            notes.removed.insert(id.to_owned());
        })
    }

    /// List the chat `id` again.
    ///
    /// # Errors
    ///
    /// When the notes cannot be read or written.
    pub fn reopen(home: &Path, id: &str) -> io::Result<()> {
        if !Self::read(home)?.removed(id) {
            return Ok(());
        }
        Self::change(home, |notes| {
            notes.removed.remove(id);
        })
    }

    #[must_use]
    pub fn name(&self, id: &str) -> Option<&str> {
        self.names.get(id).map(String::as_str)
    }

    #[must_use]
    pub fn removed(&self, id: &str) -> bool {
        self.removed.contains(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_is_named_and_taken_off_the_list() {
        let home = std::env::temp_dir().join(format!("orcxide-chats-{}", std::process::id()));
        fs::create_dir_all(&home).expect("directory");
        assert_eq!(ChatNotes::read(&home).expect("none"), ChatNotes::default());
        ChatNotes::rename(&home, "a", "  Triage  ").expect("named");
        ChatNotes::rename(&home, "b", "Other").expect("named");
        ChatNotes::remove(&home, "b").expect("removed");
        let notes = ChatNotes::read(&home).expect("read");
        assert_eq!((notes.name("a"), notes.name("b")), (Some("Triage"), None));
        assert!(notes.removed("b") && !notes.removed("a"));
        ChatNotes::close(&home, "a").expect("closed");
        assert!(ChatNotes::read(&home).expect("read").removed("a"));
        ChatNotes::reopen(&home, "a").expect("reopened");
        let notes = ChatNotes::read(&home).expect("read");
        assert_eq!(
            (notes.removed("a"), notes.name("a")),
            (false, Some("Triage"))
        );
        ChatNotes::rename(&home, "a", " ").expect("unnamed");
        assert_eq!(ChatNotes::read(&home).expect("read").name("a"), None);
        // What cannot be read is not written over.
        fs::write(home.join(FILE), "not toml [").expect("written");
        assert!(ChatNotes::rename(&home, "a", "x").is_err());
        drop(fs::remove_dir_all(home));
    }
}
