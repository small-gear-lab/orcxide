//! The links of the screen: which of them lead somewhere, and opening them.

use std::env;
use std::path::{Path, PathBuf};

use gpui_kit::*;
use orcxide_terminal::{Position, Session, Target};

use super::{PaneEvent, TerminalView, WebLinks};
use crate::browser::links::web;

/// Where a link of the screen leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Destination {
    Address(String),
    File {
        path: PathBuf,
        line: Option<u32>,
        column: Option<u32>,
    },
    /// The handle of a terminal, which leads to it.
    Terminal(String),
    /// The ID of an orchestration task, which leads to the terminal it was dispatched to.
    Task(String),
}

/// A link that leads somewhere, and the cells that show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Found {
    pub cells: Vec<(u16, u16)>,
    pub destination: Destination,
}

/// The link at a place of the screen: a web address, a file that is there, a terminal or a task.
pub(super) fn found_at(session: &Session, position: Position) -> Option<Found> {
    let readings = session.links_at(position);
    // Asked of the system only when there is something to look for.
    let directory = readings
        .iter()
        .any(|link| matches!(link.target, Target::File { .. }))
        .then(|| session.working_directory())
        .flatten();
    let home = env::var_os("HOME").map(PathBuf::from);
    readings.into_iter().find_map(|link| {
        let destination = match link.target {
            Target::Address(address) => Destination::Address(address),
            Target::File {
                path,
                line,
                column,
                from_root,
            } => Destination::File {
                path: file(&path, from_root, directory.as_deref(), home.as_deref())?,
                line,
                column,
            },
            Target::Terminal(handle) => Destination::Terminal(handle),
            Target::Task(id) => Destination::Task(id),
        };
        Some(Found {
            cells: link.cells,
            destination,
        })
    })
}

/// The file that a written path names, seen from `directory`, when there is one.
fn file(
    written: &str,
    from_root: bool,
    directory: Option<&Path>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let path = match written.strip_prefix("~/") {
        Some(rest) => home?.join(rest),
        None => PathBuf::from(written),
    };
    let path = if path.is_absolute() {
        path
    } else if from_root {
        directory?
            .ancestors()
            .find(|at| at.join(".git").exists())?
            .join(path)
    } else {
        directory?.join(path)
    };
    // Without the `.` of `./src`.
    let path: PathBuf = path.components().collect();
    // A directory too, but not the root, which every lone slash would name.
    (path.is_file() || path.is_dir() && path.parent().is_some()).then_some(path)
}

impl TerminalView {
    /// The link under a point of the window.
    pub(super) fn link_at(&self, point: Point<Pixels>) -> Option<Found> {
        let Some((position, 0)) = self.position_at(point) else {
            return None;
        };
        let session = self.session.as_ref()?;
        found_at(session, position)
    }

    /// Open what is under a point of the window, if that is a link.
    pub(super) fn open_link(
        &self,
        point: Point<Pixels>,
        shift: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.link_at(point).map(|found| found.destination) {
            // Which browser a web page opens in is a setting of the window.
            Some(Destination::Address(url)) if self.web_links == WebLinks::Window && web(&url) => {
                cx.emit(PaneEvent::OpenLink { url, shift });
            }
            Some(Destination::Address(address)) => cx.open_url(&address),
            // With Shift a file goes to its own application.
            Some(Destination::File { path, .. }) if shift => cx.open_with_system(&path),
            Some(Destination::File { path, line, column }) => {
                cx.emit(PaneEvent::OpenFile { path, line, column });
            }
            Some(Destination::Terminal(handle)) => cx.emit(PaneEvent::OpenTerminal(handle)),
            Some(Destination::Task(id)) => cx.emit(PaneEvent::OpenTask(id)),
            None => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::env;

    use super::file;

    #[test]
    fn a_path_leads_somewhere_only_when_the_file_is_there() {
        let root = env::temp_dir().join(format!("orcxide-link-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".git")).expect("created");
        std::fs::create_dir_all(root.join("src")).expect("created");
        std::fs::write(root.join("src/a.rs"), "").expect("written");
        let there = Some(root.join("src/a.rs"));
        let inside = root.join("src");
        assert_eq!(file("./a.rs", false, Some(&inside), None), there);
        assert_eq!(file("src/a.rs", true, Some(&inside), None), there);
        assert_eq!(file("~/src/a.rs", false, None, Some(&root)), there);
        assert_eq!(file("src", false, Some(&root), None), Some(inside));
        assert_eq!(file("/", false, None, None), None);
        assert_eq!(file("src/b.rs", false, Some(&root), None), None);
        assert_eq!(file("src/a.rs", false, None, None), None);
        std::fs::remove_dir_all(root).expect("removed");
    }
}
