//! The workspaces that the owner handed to bots, one bot to a workspace.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::kept;

/// The file of the workspaces that bots hold, which the window and the command line both read.
pub struct Handed {
    file: PathBuf,
}

impl Handed {
    #[must_use]
    pub const fn new(file: PathBuf) -> Self {
        Self { file }
    }

    /// The folder of the bot that holds each workspace.
    ///
    /// # Errors
    ///
    /// When the file cannot be read.
    pub fn read(&self) -> Result<BTreeMap<PathBuf, String>, String> {
        kept::read(&self.file).map_err(|error| format!("{}: {error}", self.file.display()))
    }

    /// The bot in `folder` holds `workspace` now, and none else.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or written.
    pub fn give(&self, workspace: &Path, folder: &str) -> Result<(), String> {
        self.change_released(|released| {
            released.remove(workspace);
        })?;
        let (workspace, folder) = (workspace.to_owned(), folder.to_owned());
        self.change(move |held| {
            held.insert(workspace, folder);
        })
    }

    /// The workspaces that were moved out from under their bot, back to their project.
    ///
    /// # Errors
    ///
    /// When the file cannot be read.
    pub fn released(&self) -> Result<BTreeSet<PathBuf>, String> {
        let file = self.released_file();
        kept::read(&file).map_err(|error| format!("{}: {error}", file.display()))
    }

    /// No bot has `workspace` under it any more, however it came to it.
    ///
    /// # Errors
    ///
    /// When a file cannot be read or written.
    pub fn release(&self, workspace: &Path) -> Result<(), String> {
        self.change(|held| {
            held.remove(workspace);
        })?;
        self.change_released(|released| {
            released.insert(workspace.to_owned());
        })
    }

    fn released_file(&self) -> PathBuf {
        self.file.with_extension("released.json")
    }

    fn change_released(&self, act: impl FnOnce(&mut BTreeSet<PathBuf>)) -> Result<(), String> {
        kept::change(&self.released_file(), |released| {
            act(released);
            Ok(())
        })
    }

    /// Let go of all that the bot in `folder` held, as when it is deleted.
    ///
    /// # Errors
    ///
    /// When the file cannot be read or written.
    pub fn remove_bot(&self, folder: &str) -> Result<(), String> {
        self.change(|held| held.retain(|_, of| of != folder))
    }

    fn change(&self, act: impl FnOnce(&mut BTreeMap<PathBuf, String>)) -> Result<(), String> {
        kept::change(&self.file, |held| {
            act(held);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::Handed;

    #[test]
    fn a_workspace_has_one_bot_and_a_deleted_bot_holds_none() {
        let root = std::env::temp_dir().join(format!("orcxide-handed-{}", std::process::id()));
        let handed = Handed::new(root.join("bots.handed.json"));
        assert!(handed.read().expect("none yet").is_empty());
        let work = Path::new("/srv/code/api-fix");
        handed.give(work, "scout").expect("given");
        handed.give(work, "sage").expect("moved");
        assert_eq!(handed.read().expect("read")[work], "sage");
        handed.remove_bot("sage").expect("removed");
        assert!(handed.read().expect("read").is_empty());
        handed.give(work, "scout").expect("given");
        handed.release(work).expect("released");
        assert!(handed.read().expect("read").is_empty());
        assert!(handed.released().expect("read").contains(work));
        handed.give(work, "scout").expect("given again");
        assert!(handed.released().expect("read").is_empty());
        let _ = std::fs::remove_dir_all(root);
    }
}
