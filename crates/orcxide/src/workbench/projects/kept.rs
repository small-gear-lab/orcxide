// What is kept of the Projects view follows Orca (https://github.com/stablyai/orca), commit 9e2ada721b08:
//   src/renderer/src/components/github-project/picker/ProjectPicker.tsx
//   src/renderer/src/components/github-project/picker/ProjectPickerBrowse.tsx
//   src/renderer/src/components/github-project/table/columns.ts
//   src/renderer/src/components/github-project/table/column-widths.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The pinned and recently opened projects, and which columns of each view are hidden and how wide they are.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::github::projects::Summary;

/// How many recently opened projects are kept.
const RECENT: usize = 10;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Kept {
    pub(super) pinned: Vec<Summary>,
    pub(super) recent: Vec<Summary>,
    /// By the address of a view, the numbers of the fields that are not shown.
    pub(super) hidden: BTreeMap<String, BTreeSet<String>>,
    /// By the address of a view and the number of a field, how wide its column was made.
    pub(super) widths: BTreeMap<String, BTreeMap<String, f32>>,
    /// How far apart the columns of a roadmap are: `Month`, `Quarter` or `Year`.
    pub(super) zoom: String,
}

pub(super) fn same(a: &Summary, b: &Summary) -> bool {
    a.number == b.number && a.owner.eq_ignore_ascii_case(&b.owner)
}

impl Kept {
    pub(super) fn read(file: &Path) -> Self {
        let text = fs::read_to_string(file).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub(super) fn write(&self, file: &Path) -> std::io::Result<()> {
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string(self).map_err(std::io::Error::other)?;
        fs::write(file, text)
    }

    /// Put `project` first among the recent ones.
    pub(super) fn opened(&mut self, project: Summary) {
        self.recent.retain(|held| !same(held, &project));
        self.recent.insert(0, project);
        self.recent.truncate(RECENT);
    }

    pub(super) fn pin(&mut self, project: Summary) {
        if self.pinned.iter().any(|held| same(held, &project)) {
            self.pinned.retain(|held| !same(held, &project));
        } else {
            self.pinned.push(project);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Kept;
    use crate::github::projects::Summary;

    #[::core::prelude::v1::test]
    fn the_recent_projects_are_the_last_ten_and_a_pin_is_taken_back() {
        let project = |number| Summary {
            owner: "me".to_owned(),
            organization: false,
            number,
            title: String::new(),
        };
        let mut kept = Kept::default();
        for number in 1..=12 {
            kept.opened(project(number));
        }
        kept.opened(project(5));
        let numbers: Vec<u32> = kept.recent.iter().map(|held| held.number).collect();
        assert_eq!(numbers, [5, 12, 11, 10, 9, 8, 7, 6, 4, 3]);
        kept.pin(project(3));
        assert_eq!(kept.pinned.len(), 1);
        kept.pin(project(3));
        assert_eq!(kept.pinned, [] as [Summary; 0]);
    }
}
