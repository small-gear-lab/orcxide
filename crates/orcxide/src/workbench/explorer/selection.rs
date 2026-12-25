// Which rows are chosen follows Orca (https://github.com/stablyai/orca), commit 482c3f76:
//   src/renderer/src/components/right-sidebar/file-explorer/selection/file-explorer-selection.ts
//   src/renderer/src/components/right-sidebar/file-explorer/mutations/file-explorer-batch-deletion.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The rows that are chosen: one, several that were pressed with Ctrl, or a range with Shift.

use std::collections::BTreeSet;

/// How a press changes what is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Replace,
    Toggle,
    Range,
    AdditiveRange,
}

impl Mode {
    pub(super) const fn of(control: bool, shift: bool) -> Self {
        match (control, shift) {
            (true, true) => Self::AdditiveRange,
            (false, true) => Self::Range,
            (true, false) => Self::Toggle,
            (false, false) => Self::Replace,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Selection {
    /// The row the keys act on.
    pub(super) active: Option<String>,
    /// Where a range starts.
    anchor: Option<String>,
    pub(super) paths: BTreeSet<String>,
}

impl Selection {
    pub(super) fn one(path: String) -> Self {
        Self {
            active: Some(path.clone()),
            anchor: Some(path.clone()),
            paths: BTreeSet::from([path]),
        }
    }

    /// What a press on `target` leaves chosen; `ordered` are the rows from the top.
    pub(super) fn press(&mut self, ordered: &[String], target: String, mode: Mode) {
        match mode {
            Mode::Replace => *self = Self::one(target),
            Mode::Toggle => {
                if !self.paths.remove(&target) {
                    self.paths.insert(target.clone());
                }
                let active = if self.paths.contains(&target) {
                    Some(target)
                } else {
                    let first = ordered.iter().find(|path| self.paths.contains(*path));
                    first.cloned()
                };
                self.anchor.clone_from(&active);
                self.active = active;
            }
            Mode::Range | Mode::AdditiveRange => {
                let anchor = self
                    .anchor
                    .clone()
                    .filter(|anchor| ordered.contains(anchor))
                    .unwrap_or_else(|| target.clone());
                if mode == Mode::Range {
                    self.paths.clear();
                }
                let at = |path: &String| ordered.iter().position(|row| row == path);
                match (at(&anchor), at(&target)) {
                    (Some(from), Some(to)) => self
                        .paths
                        .extend(ordered[from.min(to)..=from.max(to)].iter().cloned()),
                    _ => {
                        self.paths.insert(target.clone());
                    }
                }
                self.anchor = Some(anchor);
                self.active = Some(target);
            }
        }
    }

    /// Give every chosen path the one `update` says, or drop it.
    pub(super) fn follow(&mut self, update: impl Fn(&str) -> Option<String>) {
        self.paths = self.paths.iter().filter_map(|path| update(path)).collect();
        self.active = self.active.as_deref().and_then(&update);
        self.anchor = self.anchor.as_deref().and_then(&update);
    }
}

/// Without what is inside a folder that is there too: the folder takes it along.
pub(super) fn roots<'a>(paths: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let paths: BTreeSet<&String> = paths.into_iter().collect();
    let within = |path: &str| {
        path.match_indices('/')
            .any(|(at, _)| paths.contains(&path[..at].to_owned()))
    };
    let top = paths.iter().filter(|path| !within(path));
    top.map(|&path| path.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::{Mode, Selection, roots};

    fn chosen(selection: &Selection) -> Vec<&str> {
        selection.paths.iter().map(String::as_str).collect()
    }

    #[test]
    fn a_press_replaces_toggles_or_takes_a_range() {
        let rows = ["a", "b", "c", "d"].map(str::to_owned);
        let mut selection = Selection::default();
        let press = |selection: &mut Selection, row: &str, control, shift| {
            selection.press(&rows, row.to_owned(), Mode::of(control, shift));
        };
        press(&mut selection, "c", false, false);
        press(&mut selection, "a", false, true);
        assert_eq!(chosen(&selection), ["a", "b", "c"]);
        press(&mut selection, "b", true, false);
        assert_eq!(chosen(&selection), ["a", "c"]);
        assert_eq!(selection.active.as_deref(), Some("a"));
        press(&mut selection, "d", true, false);
        press(&mut selection, "c", true, true);
        assert_eq!(chosen(&selection), ["a", "c", "d"]);
        press(&mut selection, "b", false, false);
        assert_eq!(selection, Selection::one("b".to_owned()));
    }

    #[test]
    fn a_folder_takes_along_what_is_in_it() {
        let paths = ["a/b/c", "a", "a.rs", "d/e"].map(str::to_owned);
        assert_eq!(roots(&paths), ["a", "a.rs", "d/e"]);
    }
}
