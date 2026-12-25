// The files that quick open lists first. The scope of a history, its two limits and the order of the matches are
// ported from Orca (https://github.com/stablyai/orca), commit 2f15851a3:
//   src/renderer/src/lib/files/search/quick-open-file-history.ts
//   src/renderer/src/components/file-actions/quick-open/quick-open-history-ranking.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The files that were shown, by workspace, the last first.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// How many workspaces have a history, and how many files each keeps.
const SCOPES: usize = 64;
const FILES: usize = 100;

#[derive(Debug, Serialize, Deserialize)]
struct Scope {
    /// The SSH host; nothing for this computer.
    host: Option<String>,
    root: PathBuf,
    /// Relative to the root, the last shown first.
    files: Vec<String>,
}

/// The one used last is at the end.
#[derive(Debug)]
pub(super) struct RecentFiles {
    scopes: Vec<Scope>,
    /// Where they are kept; nowhere without it.
    file: Option<PathBuf>,
}

impl Default for RecentFiles {
    fn default() -> Self {
        Self::of_user()
    }
}

impl RecentFiles {
    /// What is kept in `file`, which need not be there.
    pub(super) fn read(file: Option<PathBuf>) -> Self {
        let mut scopes: Vec<Scope> = file
            .as_deref()
            .and_then(|file| fs::read(file).ok())
            .and_then(|read| serde_json::from_slice(&read).ok())
            .unwrap_or_default();
        scopes.drain(..scopes.len().saturating_sub(SCOPES));
        for scope in &mut scopes {
            scope.files.truncate(FILES);
        }
        Self { scopes, file }
    }

    /// The history of the user; none in a test.
    fn of_user() -> Self {
        let places = orcxide_core::Places::of_user().filter(|_| !cfg!(test));
        Self::read(places.map(|places| places.registry.with_file_name("quick-open-history.json")))
    }

    pub(super) fn of(&self, host: Option<&str>, root: &Path) -> &[String] {
        let scope = self.scopes.iter();
        let mut scope = scope.filter(|s| s.host.as_deref() == host && s.root == root);
        scope.next().map_or(&[], |scope| &scope.files)
    }

    /// `file` of the workspace at `root` was shown.
    pub(super) fn visit(&mut self, host: Option<&str>, root: &Path, file: &str) {
        if self.of(host, root).first().is_some_and(|last| last == file) {
            return;
        }
        let at = self
            .scopes
            .iter()
            .position(|s| s.host.as_deref() == host && s.root == root);
        let mut scope = at.map_or_else(
            || Scope {
                host: host.map(str::to_owned),
                root: root.to_owned(),
                files: Vec::new(),
            },
            |at| self.scopes.remove(at),
        );
        scope.files.retain(|kept| kept != file);
        scope.files.insert(0, file.to_owned());
        scope.files.truncate(FILES);
        self.scopes.push(scope);
        self.scopes
            .drain(..self.scopes.len().saturating_sub(SCOPES));
        // A history that cannot be kept is that of this run alone.
        if let Err(error) = self.write() {
            eprintln!("orcxide: the recent files are not kept: {error}");
        }
    }

    fn write(&self) -> std::io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        fs::create_dir_all(file.parent().unwrap_or_else(|| Path::new(".")))?;
        // Never half a file.
        let beside = file.with_extension("new");
        fs::write(&beside, serde_json::to_vec(&self.scopes)?)?;
        fs::rename(&beside, file)
    }
}

/// `order`, the places in `labels` of what fits, with those of `recent` first, the last shown leading.
pub(super) fn recent_first(order: Vec<usize>, labels: &[String], recent: &[String]) -> Vec<usize> {
    let age = |&at: &usize| recent.iter().position(|file| *file == labels[at]);
    let (mut first, rest): (Vec<usize>, Vec<usize>) =
        order.into_iter().partition(|at| age(at).is_some());
    first.sort_by_key(age);
    first.into_iter().chain(rest).collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{FILES, RecentFiles, SCOPES, recent_first};

    #[test]
    fn the_last_shown_leads_and_only_what_fits_is_listed() {
        let labels: Vec<String> = ["a", "b", "c", "d"].map(str::to_owned).into();
        let recent = ["c", "gone", "a"].map(str::to_owned);
        assert_eq!(
            recent_first(vec![0, 1, 2, 3], &labels, &recent),
            [2, 0, 1, 3]
        );
        assert_eq!(recent_first(vec![1, 0], &labels, &recent), [0, 1]);
    }

    #[test]
    fn a_history_is_of_one_workspace_of_one_host_and_is_kept() {
        let directory = std::env::temp_dir().join(format!("orcxide-recent-{}", std::process::id()));
        let file = directory.join("history.json");
        let root = Path::new("/w");
        let mut recent = RecentFiles::read(Some(file.clone()));
        for name in ["a", "b", "a"] {
            recent.visit(None, root, name);
        }
        recent.visit(Some("box"), root, "c");
        let recent = RecentFiles::read(Some(file));
        assert_eq!(recent.of(None, root), ["a", "b"]);
        assert_eq!(recent.of(Some("box"), root), ["c"]);
        assert_eq!(recent.of(None, Path::new("/other")), [] as [String; 0]);
        std::fs::remove_dir_all(directory).expect("remove");
    }

    #[test]
    fn the_oldest_go_past_the_limits() {
        let mut recent = RecentFiles::read(None);
        for n in 0..=FILES {
            recent.visit(None, Path::new("/w"), &n.to_string());
        }
        assert_eq!(recent.of(None, Path::new("/w")).len(), FILES);
        for n in 0..SCOPES {
            recent.visit(None, Path::new(&format!("/{n}")), "a");
        }
        assert_eq!(recent.of(None, Path::new("/w")), [] as [String; 0]);
        assert_eq!(recent.of(None, Path::new("/0")), ["a"]);
    }
}
