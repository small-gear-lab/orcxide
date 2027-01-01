//! Where each terminal stands in the window: the groups of tabs of a workspace and the panes of a tab, for
//! `terminal list --include-visual-layouts`.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35ee6, the shape of what is told:
//! `src/shared/terminal/runtime/runtime-terminal-contracts.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::layout::{Direction, Node};
use crate::saved::{Saved, SavedGroups, SavedItem, SavedTab, SavedWorkspace};

fn handle(id: u64) -> String {
    format!("term_{id}")
}

/// A tree of two children at every branch, as Orca has it, of one that may have more.
fn tree(node: &Node, split: &str, leaf: &dyn Fn(u64) -> Option<Value>) -> Option<Value> {
    match node {
        Node::Pane(id) => leaf(*id),
        Node::Split {
            direction,
            children,
            ..
        } => {
            let direction = match direction {
                Direction::Right => "horizontal",
                Direction::Down => "vertical",
            };
            children
                .iter()
                .rev()
                .filter_map(|child| tree(child, split, leaf))
                .reduce(|second, first| {
                    json!({ "type": split, "direction": direction, "first": first, "second": second })
                })
        }
    }
}

fn tab(at: usize, saved: &SavedTab, listed: &BTreeSet<u64>) -> Option<Value> {
    let pane = |id| {
        listed
            .contains(&id)
            .then(|| json!({ "type": "terminal", "handle": handle(id) }))
    };
    let panes = tree(&saved.layout, "pane-split", &pane)?;
    let title = saved.custom_title.as_ref().or(saved.title.as_ref());
    let active = listed.contains(&saved.active).then(|| handle(saved.active));
    Some(json!({ "tabId": at.to_string(), "title": title, "activeLeafId": active, "panes": panes }))
}

fn workspace(saved: &SavedWorkspace, listed: &BTreeSet<u64>) -> Option<Value> {
    let group = |id: Option<u64>, places: &[usize], shown: Option<usize>| {
        let tabs: Vec<Value> = places
            .iter()
            .filter_map(|&at| tab(at, saved.tabs.get(at)?, listed))
            .collect();
        (!tabs.is_empty()).then(|| {
            json!({ "type": "group", "groupId": id.map(|id| id.to_string()),
                "activeTabId": shown.map(|at| at.to_string()), "tabs": tabs })
        })
    };
    let all: Vec<usize> = (0..saved.tabs.len()).collect();
    let ungrouped = || group(None, &all, Some(saved.current));
    let grouped = |groups: &SavedGroups| {
        let leaf = |id| {
            let of = groups.groups.iter().find(|group| group.id == id)?;
            let terminals = of.items.iter().filter_map(|item| match item {
                SavedItem::Terminal(at) => Some(*at),
                _ => None,
            });
            // What was written before the other tabs were remembered has no items.
            let places: Vec<usize> = if of.items.is_empty() {
                of.tabs.clone()
            } else {
                terminals.collect()
            };
            group(Some(of.id), &places, of.shown)
        };
        tree(&groups.layout, "split", &leaf)
    };
    let root = saved.groups.as_ref().map_or_else(ungrouped, grouped)?;
    Some(json!({ "worktreePath": saved.path, "root": root }))
}

/// The layouts of the workspaces that hold any of the `listed` terminals.
pub fn layouts(saved: &Saved, listed: &BTreeSet<u64>) -> Vec<Value> {
    saved
        .workspaces
        .iter()
        .filter_map(|each| workspace(each, listed))
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::layout::{Direction, Node};

    #[test]
    fn panes_side_by_side_are_branches_of_two() {
        let split = Node::Split {
            id: 9,
            direction: Direction::Right,
            children: vec![Node::Pane(1), Node::Pane(2), Node::Pane(3)],
            sizes: Vec::new(),
        };
        // A pane whose terminal is not listed is left out.
        let leaf = |id: u64| (id != 2).then(|| json!(id));
        assert_eq!(
            super::tree(&split, "pane-split", &leaf),
            Some(
                json!({ "type": "pane-split", "direction": "horizontal", "first": 1, "second": 3 })
            )
        );
    }
}
