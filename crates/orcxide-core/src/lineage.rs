// Which workspace is nested under which follows Orca (https://github.com/stablyai/orca), commit 544803b9c3fb:
//   src/shared/worktree/lineage/resolved-worktree-lineage.ts
//   src/shared/sidebar-list/lineage/worktree-lineage-projection.ts
//   src/renderer/src/components/sidebar/workspace-actions/parenting/worktree-parent-eligibility.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Workspaces nested under others: a child names its parent, and nothing else is kept.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The parent of each child, of what was said: only where both are among `listed`, and not on a loop.
#[must_use]
pub fn resolved_parents(
    said: &BTreeMap<PathBuf, PathBuf>,
    listed: &BTreeSet<PathBuf>,
) -> BTreeMap<PathBuf, PathBuf> {
    let edges: BTreeMap<&PathBuf, &PathBuf> = said
        .iter()
        .filter(|(child, parent)| listed.contains(*child) && listed.contains(*parent))
        .collect();
    edges
        .iter()
        .filter(|(child, parent)| !reaches(&edges, parent, child))
        .map(|(&child, &parent)| (child.clone(), parent.clone()))
        .collect()
}

/// Whether `target` is `from` or one of those above it.
fn reaches(edges: &BTreeMap<&PathBuf, &PathBuf>, from: &Path, target: &Path) -> bool {
    let mut seen = BTreeSet::new();
    let mut at = from;
    while seen.insert(at) {
        if at == target {
            return true;
        }
        let Some(&parent) = edges.get(&at.to_path_buf()) else {
            return false;
        };
        at = parent;
    }
    false
}

/// Whether `child` can be put under `parent`: not under itself, one below it, or where it already is.
#[must_use]
pub fn can_nest(parents: &BTreeMap<PathBuf, PathBuf>, child: &Path, parent: &Path) -> bool {
    let edges: BTreeMap<&PathBuf, &PathBuf> = parents.iter().collect();
    parents.get(child).map(PathBuf::as_path) != Some(parent) && !reaches(&edges, parent, child)
}

/// Everything nested under `root`, the deepest first, so that removing in this order takes a child before what holds
/// it.
#[must_use]
pub fn descendants(parents: &BTreeMap<PathBuf, PathBuf>, root: &Path) -> Vec<PathBuf> {
    let mut children: BTreeMap<&Path, Vec<&PathBuf>> = BTreeMap::new();
    for (child, parent) in parents {
        children.entry(parent).or_default().push(child);
    }
    let mut found = Vec::new();
    let mut seen: BTreeSet<&Path> = BTreeSet::from([root]);
    let mut waiting: Vec<&Path> = vec![root];
    while let Some(at) = waiting.pop() {
        for &child in children.get(at).into_iter().flatten() {
            if seen.insert(child) {
                found.push(child.clone());
                waiting.push(child);
            }
        }
    }
    // Deeper ones were found after those that hold them.
    found.reverse();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(edges: &[(&str, &str)]) -> BTreeMap<PathBuf, PathBuf> {
        edges
            .iter()
            .map(|&(child, parent)| (child.into(), parent.into()))
            .collect()
    }

    fn set(names: &str) -> BTreeSet<PathBuf> {
        names.split(' ').map(PathBuf::from).collect()
    }

    #[test]
    fn a_parent_that_is_gone_or_on_a_loop_nests_nothing() {
        let said = map(&[
            ("b", "a"),
            ("c", "gone"),
            ("d", "e"),
            ("e", "d"),
            ("f", "d"),
        ]);
        let found = resolved_parents(&said, &set("a b c d e f"));
        // What hangs under a loop keeps its own parent, which is then a top one.
        assert_eq!(found, map(&[("b", "a"), ("f", "d")]));
    }

    #[test]
    fn nothing_is_nested_under_itself_or_below_itself() {
        let parents = map(&[("b", "a"), ("c", "b")]);
        let can = |child: &str, parent: &str| can_nest(&parents, child.as_ref(), parent.as_ref());
        assert!(!can("a", "a"));
        assert!(!can("a", "c"));
        assert!(!can("b", "a"), "it is there already");
        assert!(can("c", "a"));
        assert!(can("d", "c"));
    }

    #[test]
    fn descendants_come_deepest_first() {
        let parents = map(&[("b", "a"), ("c", "b"), ("d", "c"), ("e", "a"), ("x", "y")]);
        let found = descendants(&parents, "a".as_ref());
        let at = |name: &str| found.iter().position(|p| p == Path::new(name)).expect(name);
        assert_eq!(found.len(), 4);
        assert!(at("d") < at("c") && at("c") < at("b"));
    }
}
