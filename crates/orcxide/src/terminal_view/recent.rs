// Which pictures of a terminal are kept at hand follows Orca (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/renderer/src/components/terminal-pane/input/recent-terminal-images.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The pictures that were last dropped or pasted into a terminal, shown on the title of its pane.

use std::path::{Path, PathBuf};

use super::TerminalView;

/// How many are kept.
const KEPT: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recent {
    pub path: PathBuf,
    /// It came from the clipboard, and its name says nothing.
    pub pasted: bool,
    /// When it was given to the program.
    pub added: jiff::Timestamp,
}

fn remember(kept: &mut Vec<Recent>, path: &Path, pasted: bool) {
    let extension = path.extension().and_then(|extension| extension.to_str());
    let picture = extension.is_some_and(|extension| {
        ["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "ico"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    });
    if !picture || !path.is_absolute() {
        return;
    }
    kept.retain(|image| image.path != path);
    kept.insert(
        0,
        Recent {
            path: path.to_owned(),
            pasted,
            added: jiff::Timestamp::now(),
        },
    );
    kept.truncate(KEPT);
}

impl TerminalView {
    pub(super) fn remember_picture(&mut self, path: &Path, pasted: bool) {
        remember(&mut self.recent, path, pasted);
    }

    /// The pictures that were last given to the program, the latest first.
    pub fn recent_pictures(&self) -> &[Recent] {
        &self.recent
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::remember;

    #[test]
    fn the_last_four_pictures_are_kept_each_once() {
        let mut kept = Vec::new();
        for path in [
            "/a.png",
            "/b.JPG",
            "/notes.txt",
            "c.png",
            "/c.gif",
            "/d.webp",
            "/e.svg",
            "/b.JPG",
        ] {
            remember(&mut kept, Path::new(path), false);
        }
        let paths: Vec<_> = kept
            .iter()
            .map(|image| image.path.display().to_string())
            .collect();
        assert_eq!(paths, ["/b.JPG", "/e.svg", "/d.webp", "/c.gif"]);
    }
}
