// The tab groups of a workspace (what a group shows, what takes the place of a tab that goes, and which move into a
// new split changes nothing) follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/workspace-layout/tab-groups/tab-types.ts
//   src/shared/workspace-layout/tab-groups/pane-column-split-drop-no-op.ts
//   src/renderer/src/store/slices/tabs/tabs-drop-actions.ts
//   src/renderer/src/components/tab-group/drag/tab-drop-zone.ts
//   src/renderer/src/lib/pane-manager/pane-layout/pane-drag-pointer.ts (commit 51bdb5677fed)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The groups of tabs that stand side by side: which tabs each has, which it shows, and how they share the space.
//! A workspace has at least one group, which may be empty when it is the only one.

use serde::{Deserialize, Serialize};
use std::cell::Cell;

use gpui_kit::ScrollHandle;

use crate::layout::{Direction, Id, Node};
use crate::saved::{SavedGroup, SavedGroups, SavedItem};

/// What a tab shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    /// A tab of terminals, by its number.
    Terminal(Id),
    /// The tab of a file, by its number.
    File(Id),
    /// The diffs of the changes of the workspace.
    Diff,
    /// The graph of the commits of the workspace.
    Graph,
    /// The browser of the window.
    Browser,
    /// The screen of an Android device.
    Emulator,
}

impl Item {
    /// Whether it is opened and closed as a tab of its own, rather than made from a terminal or a file.
    pub const fn is_view(self) -> bool {
        matches!(
            self,
            Self::Diff | Self::Graph | Self::Browser | Self::Emulator
        )
    }

    /// Whether both are of one type, as the keys for the next tab of the same type see it: what is edited is one.
    pub const fn same_type(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Terminal(_), Self::Terminal(_))
                | (Self::File(_) | Self::Diff, Self::File(_) | Self::Diff)
                | (Self::Graph, Self::Graph)
                | (Self::Browser, Self::Browser)
        )
    }
}

/// Where a new group goes, seen from the one it is made beside.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    Right,
    Left,
    Down,
    Up,
}

impl Side {
    pub const fn direction(self) -> Direction {
        match self {
            Self::Right | Self::Left => Direction::Right,
            Self::Down | Self::Up => Direction::Down,
        }
    }

    pub const fn before(self) -> bool {
        matches!(self, Self::Left | Self::Up)
    }
}

/// What letting go of a tab over a group does with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    /// It moves into the group.
    Into,
    /// It gets a group of its own on this side.
    Split(Side),
}

/// How much of the width and of the height at each edge of a group splits it.
const EDGE: f32 = 0.2;
/// How far into a group a tab of its own has to be dragged, in pixels: a press on a tab drifts a little.
const PULLED_OUT: f32 = 18.;

/// The zone at the point `(x, y)` of what a group shows, which is `size` wide and high; `own` when the dragged tab
/// is one of its own. None where nothing is done.
pub fn drop_zone((x, y): (f32, f32), bounds: (f32, f32), own: bool) -> Option<Zone> {
    let (width, height) = bounds;
    let inside = x >= 0. && x <= width && y >= 0. && y <= height;
    if !inside || (own && y < PULLED_OUT) {
        return None;
    }
    let side = if x < width * EDGE {
        Side::Left
    } else if x > width * (1. - EDGE) {
        Side::Right
    } else if y < height * EDGE {
        Side::Up
    } else if y > height * (1. - EDGE) {
        Side::Down
    } else {
        return (!own).then_some(Zone::Into);
    };
    Some(Zone::Split(side))
}

/// The side of a pane that the point `(x, y)` of it is nearest to, when it is in the pane.
pub fn nearest_side((x, y): (f32, f32), (width, height): (f32, f32)) -> Option<Side> {
    let inside = x >= 0. && x <= width && y >= 0. && y <= height;
    if !inside || width <= 0. || height <= 0. {
        return None;
    }
    let (right, down) = (x / width, y / height);
    let sides = [
        (down, Side::Up),
        (1. - down, Side::Down),
        (right, Side::Left),
        (1. - right, Side::Right),
    ];
    let nearest = sides.into_iter().min_by(|a, b| a.0.total_cmp(&b.0));
    nearest.map(|(_, side)| side)
}

#[derive(Debug, Default)]
pub struct Group {
    pub id: Id,
    /// The tabs in the order of the strip.
    pub items: Vec<Item>,
    pub shown: Option<Item>,
    /// How far the strip is scrolled, and the tab that was last brought into view.
    pub scroll: ScrollHandle,
    pub revealed: Cell<Option<Item>>,
}

impl Group {
    fn empty(id: Id) -> Self {
        Self {
            id,
            ..Self::default()
        }
    }

    /// Take a tab out. The one after it is shown in its place, or else the one before.
    fn take(&mut self, item: Item) -> bool {
        let Some(at) = self.items.iter().position(|&i| i == item) else {
            return false;
        };
        self.items.remove(at);
        if self.shown == Some(item) {
            self.shown = self.items.get(at).or_else(|| self.items.last()).copied();
        }
        true
    }
}

#[derive(Debug)]
pub struct Groups {
    /// A tree whose panes are the groups.
    layout: Node,
    list: Vec<Group>,
    focused: Id,
    /// The last number that was given to a group or a split.
    last: Id,
}

impl Default for Groups {
    fn default() -> Self {
        Self {
            layout: Node::Pane(0),
            list: vec![Group::empty(0)],
            focused: 0,
            last: 0,
        }
    }
}

/// The highest number of the groups and splits of a tree.
fn highest(node: &Node) -> Id {
    match node {
        Node::Pane(id) => *id,
        Node::Split { id, children, .. } => children.iter().map(highest).fold(*id, Id::max),
    }
}

impl Groups {
    /// What is remembered of the groups, the tabs named as `place` says; nothing while there is one group of
    /// terminals.
    pub fn saved(&self, place: impl Fn(Item) -> Option<SavedItem>) -> Option<SavedGroups> {
        let terminal = |item| match place(item) {
            Some(SavedItem::Terminal(at)) => Some(at),
            _ => None,
        };
        let groups = self.list.iter().map(|group| SavedGroup {
            id: group.id,
            tabs: group.items.iter().filter_map(|&i| terminal(i)).collect(),
            shown: group.shown.and_then(terminal),
            items: group.items.iter().filter_map(|&i| place(i)).collect(),
            front: group.shown.and_then(&place),
        });
        let mut items = self.list.iter().flat_map(|group| &group.items);
        let others = items.any(|item| !matches!(item, Item::Terminal(_)));
        (self.is_split() || others).then(|| SavedGroups {
            layout: self.layout.clone(),
            groups: groups.collect(),
            focused: self.focused,
        })
    }

    /// The groups that were remembered, with the tabs that `item` finds again. A group without any is gone. What
    /// does not hold together gives one group.
    pub fn restored(saved: &SavedGroups, item: impl Fn(SavedItem) -> Option<Item>) -> Self {
        let mut panes = saved.layout.panes();
        let ordered = panes.clone();
        panes.sort_unstable();
        panes.dedup();
        if panes.len() != ordered.len() {
            return Self::default();
        }
        let mut taken = Vec::new();
        let list = ordered.iter().map(|&id| {
            let mut group = Group::empty(id);
            if let Some(was) = saved.groups.iter().find(|group| group.id == id) {
                let terminals = was.tabs.iter().map(|&at| SavedItem::Terminal(at));
                let items = if was.items.is_empty() {
                    terminals.collect()
                } else {
                    was.items.clone()
                };
                for found in items.into_iter().filter_map(&item) {
                    // A tab stands in one group only.
                    if !taken.contains(&found) {
                        taken.push(found);
                        group.items.push(found);
                    }
                }
                let front = was.front.or_else(|| was.shown.map(SavedItem::Terminal));
                let shown = front.and_then(&item);
                group.shown = shown
                    .filter(|shown| group.items.contains(shown))
                    .or_else(|| group.items.first().copied());
            }
            group
        });
        let list: Vec<Group> = list.collect();
        let mut groups = Self {
            focused: if ordered.contains(&saved.focused) {
                saved.focused
            } else {
                ordered[0]
            },
            last: highest(&saved.layout),
            layout: saved.layout.clone(),
            list,
        };
        groups.collapse();
        groups
    }

    pub const fn layout(&self) -> &Node {
        &self.layout
    }

    pub const fn focused_id(&self) -> Id {
        self.focused
    }

    pub const fn is_split(&self) -> bool {
        self.list.len() > 1
    }

    pub fn get(&self, id: Id) -> Option<&Group> {
        self.list.iter().find(|group| group.id == id)
    }

    fn get_mut(&mut self, id: Id) -> Option<&mut Group> {
        self.list.iter_mut().find(|group| group.id == id)
    }

    pub fn focused(&self) -> Option<&Group> {
        self.get(self.focused)
    }

    /// Every group, in reading order.
    pub fn iter(&self) -> impl Iterator<Item = &Group> {
        self.layout
            .panes()
            .into_iter()
            .filter_map(|id| self.get(id))
    }

    /// The group that has the tab.
    pub fn of(&self, item: Item) -> Option<Id> {
        let holds = |group: &&Group| group.items.contains(&item);
        self.list.iter().find(holds).map(|group| group.id)
    }

    pub fn focus(&mut self, id: Id) {
        if self.get(id).is_some() {
            self.focused = id;
        }
    }

    /// Put the tab at the head of the group that has it.
    pub fn lead(&mut self, item: Item) {
        if let Some(group) = self.of(item).and_then(|id| self.get_mut(id))
            && let Some(at) = group.items.iter().position(|&one| one == item)
        {
            group.items[..=at].rotate_right(1);
        }
    }

    /// Give the focused group the tab, when no group has it.
    pub fn add(&mut self, item: Item) {
        if self.of(item).is_none()
            && let Some(group) = self.get_mut(self.focused)
        {
            group.items.push(item);
        }
    }

    /// Show the tab, in the group that has it, which gets the focus; a new one goes to the focused group.
    pub fn show(&mut self, item: Item) {
        self.add(item);
        if let Some(id) = self.of(item) {
            self.focused = id;
            if let Some(group) = self.get_mut(id) {
                group.shown = Some(item);
            }
        }
    }

    /// Drop the tabs that `keep` does not name, and the groups that are left without any.
    ///
    /// When the tab that the focused group showed went, gives what is to be shown in its place.
    pub fn retain(&mut self, keep: impl Fn(Item) -> bool) -> Option<Item> {
        let shown = self.focused().and_then(|group| group.shown);
        for group in &mut self.list {
            let gone: Vec<Item> = group.items.iter().copied().filter(|&i| !keep(i)).collect();
            for item in gone {
                group.take(item);
            }
        }
        self.collapse();
        let went = shown.is_some_and(|item| !keep(item));
        self.focused()
            .and_then(|group| group.shown)
            .filter(|_| went)
    }

    /// Take the empty groups away. The last one stays.
    fn collapse(&mut self) {
        let empty: Vec<Id> = self
            .list
            .iter()
            .filter(|group| group.items.is_empty())
            .map(|group| group.id)
            .collect();
        for id in empty {
            if self.list.len() < 2 {
                return;
            }
            let order = self.layout.panes();
            let at = order.iter().position(|&pane| pane == id).unwrap_or(0);
            let Some(layout) = self.layout.clone().without(id) else {
                return;
            };
            self.layout = layout;
            self.list.retain(|group| group.id != id);
            if self.focused == id {
                let order = self.layout.panes();
                self.focused = order[at.saturating_sub(1).min(order.len() - 1)];
            }
        }
    }

    /// Move the tabs that `leads` names to the front of their strips; the rest keep their order.
    pub fn first(&mut self, leads: impl Fn(Item) -> bool) {
        for group in &mut self.list {
            group.items.sort_by_key(|&item| !leads(item));
        }
    }

    /// Put `new` where the tab `old` is.
    pub fn replace(&mut self, old: Item, new: Item) {
        for group in &mut self.list {
            if let Some(at) = group.items.iter().position(|&i| i == old) {
                group.items[at] = new;
                if group.shown == Some(old) {
                    group.shown = Some(new);
                }
            }
        }
    }

    /// Put the tab at this place of the strip of a group, which gets the focus and shows it.
    pub fn place(&mut self, item: Item, to: Id, at: usize) {
        if self.get(to).is_none() {
            return;
        }
        let from = self.of(item);
        for group in &mut self.list {
            // Within its own strip a tab only changes its place: what is shown stays.
            if Some(group.id) == from && group.id == to {
                group.items.retain(|&i| i != item);
            } else {
                group.take(item);
            }
        }
        if let Some(group) = self.get_mut(to) {
            group.items.insert(at.min(group.items.len()), item);
            if from != Some(to) {
                group.shown = Some(item);
                self.focused = to;
            }
        }
        self.collapse();
    }

    /// Whether moving the tab into a new group beside `target` changes anything.
    pub fn can_split(&self, item: Item, target: Id, side: Side) -> bool {
        let (Some(from), Some(_)) = (self.of(item), self.get(target)) else {
            return false;
        };
        let alone = self.get(from).is_some_and(|group| group.items.len() == 1);
        let beside = self
            .layout
            .neighbor(target, side.direction(), side.before());
        !(alone && (from == target || beside == Some(from)))
    }

    /// Move the tab into a new group beside `target`, which gets the focus.
    pub fn split(&mut self, item: Item, target: Id, side: Side) -> bool {
        if !self.can_split(item, target, side) {
            return false;
        }
        let (new, split) = (self.last + 1, self.last + 2);
        if !self
            .layout
            .split_at(target, side.direction(), new, split, side.before())
        {
            return false;
        }
        self.last = split;
        self.list.push(Group::empty(new));
        self.place(item, new, 0);
        true
    }

    /// Keep the sizes that the groups of a split were given. Whether it is in the tree.
    pub fn resize(&mut self, split: Id, sizes: &[u32]) -> bool {
        self.layout.resize(split, sizes)
    }
}

#[cfg(test)]
mod tests {
    use super::{Group, Groups, Item, Side, Zone, drop_zone};
    use crate::saved::SavedItem;

    const fn t(id: u64) -> Item {
        Item::Terminal(id)
    }

    #[test]
    fn a_tab_is_put_at_the_head_of_its_strip() {
        let mut groups = with(&[1, 2, 3]);
        groups.lead(t(3));
        assert_eq!(groups.focused().expect("a group").items, [t(3), t(1), t(2)]);
    }

    fn with(items: &[u64]) -> Groups {
        let mut groups = Groups::default();
        for &item in items {
            groups.show(t(item));
        }
        groups
    }

    fn strips(groups: &Groups) -> Vec<Vec<Item>> {
        groups.iter().map(|group| group.items.clone()).collect()
    }

    fn shown(groups: &Groups) -> Vec<Option<Item>> {
        groups.iter().map(|group: &Group| group.shown).collect()
    }

    #[test]
    fn a_tab_moves_into_a_new_group_on_any_side() {
        let mut groups = with(&[1, 2, 3]);
        assert!(groups.split(t(3), 0, Side::Right));
        assert_eq!(strips(&groups), [vec![t(1), t(2)], vec![t(3)]]);
        assert_eq!(shown(&groups), [Some(t(2)), Some(t(3))]);
        assert!(groups.split(t(1), 0, Side::Left));
        assert_eq!(strips(&groups), [vec![t(1)], vec![t(2)], vec![t(3)]]);
        assert_eq!(groups.focused().map(|g| g.shown), Some(Some(t(1))));
    }

    #[test]
    fn a_move_that_changes_nothing_is_not_made() {
        let mut groups = with(&[1]);
        assert!(!groups.split(t(1), 0, Side::Right));
        groups.show(t(2));
        assert!(groups.split(t(2), 0, Side::Right));
        // It is there already, and on the other side it is not.
        assert!(!groups.can_split(t(2), 0, Side::Right));
        assert!(groups.can_split(t(2), 0, Side::Left));
        assert!(groups.can_split(t(2), 0, Side::Down));
    }

    #[test]
    fn a_group_that_loses_its_last_tab_goes_and_a_neighbor_takes_the_focus() {
        let mut groups = with(&[1, 2, 3]);
        groups.split(t(3), 0, Side::Down);
        assert_eq!(groups.retain(|item| item != t(3)), Some(t(2)));
        assert!(!groups.is_split());
        assert_eq!(groups.retain(|item| item != t(2)), Some(t(1)));
        assert_eq!(groups.retain(|_| false), None);
        assert_eq!(strips(&groups), [Vec::new()]);
    }

    #[test]
    fn a_tab_is_placed_in_its_strip_without_being_shown() {
        let mut groups = with(&[1, 2, 3]);
        groups.place(t(1), 0, 9);
        assert_eq!(strips(&groups), [vec![t(2), t(3), t(1)]]);
        assert_eq!(shown(&groups), [Some(t(3))]);
        groups.split(t(1), 0, Side::Right);
        let other = groups.focused_id();
        groups.place(t(2), other, 0);
        assert_eq!(strips(&groups), [vec![t(3)], vec![t(2), t(1)]]);
        assert_eq!(shown(&groups), [Some(t(3)), Some(t(2))]);
    }

    #[test]
    fn groups_are_remembered_and_one_without_terminals_is_gone() {
        let mut groups = with(&[1, 2, 3]);
        assert!(groups.saved(|_| Some(SavedItem::Terminal(0))).is_none());
        groups.show(Item::Browser);
        groups.split(t(3), 0, Side::Right);
        groups.split(Item::Browser, 0, Side::Down);
        let place = |item| match item {
            Item::Terminal(id) => Some(SavedItem::Terminal(usize::try_from(id - 1).ok()?)),
            Item::Browser => Some(SavedItem::Browser),
            _ => None,
        };
        let saved = groups.saved(place).expect("split");
        let back = |item| match item {
            SavedItem::Terminal(at) => Some(t(at as u64 + 11)),
            SavedItem::Browser => Some(Item::Browser),
            _ => None,
        };
        let all = Groups::restored(&saved, back);
        assert_eq!(
            strips(&all),
            [vec![t(11), t(12)], vec![Item::Browser], vec![t(13)]]
        );
        assert_eq!(shown(&all), [Some(t(12)), Some(Item::Browser), Some(t(13))]);
        assert_eq!(all.focused().and_then(|g| g.shown), Some(Item::Browser));
        // What is not found again is left out, and a group goes with its last tab.
        let terminals = |item| back(item).filter(|&item| item != Item::Browser);
        let without = Groups::restored(&saved, terminals);
        assert_eq!(strips(&without), [vec![t(11), t(12)], vec![t(13)]]);
        assert_eq!(without.focused().and_then(|g| g.shown), Some(t(12)));
        // What was written before the other tabs were remembered names terminals only.
        let mut old = saved.clone();
        for group in &mut old.groups {
            group.items.clear();
            group.front = None;
        }
        assert_eq!(strips(&Groups::restored(&old, back)), strips(&without));
        // A tree that names a group twice is not one.
        let mut broken = saved;
        broken
            .layout
            .split(broken.focused, super::Direction::Right, broken.focused, 99);
        assert!(!Groups::restored(&broken, |_| Some(t(1))).is_split());
    }

    #[test]
    fn the_edges_of_a_group_split_it_and_its_middle_takes_a_tab_in() {
        let at = |x, y, own| drop_zone((x, y), (1000., 500.), own);
        assert_eq!(at(500., 250., false), Some(Zone::Into));
        assert_eq!(at(500., 250., true), None);
        assert_eq!(at(100., 250., true), Some(Zone::Split(Side::Left)));
        assert_eq!(at(900., 10., false), Some(Zone::Split(Side::Right)));
        assert_eq!(at(500., 50., false), Some(Zone::Split(Side::Up)));
        assert_eq!(at(500., 450., true), Some(Zone::Split(Side::Down)));
        // A press on a tab of the group that drifts below the strip does nothing.
        assert_eq!(at(100., 10., true), None);
        assert_eq!(at(1100., 250., false), None);
    }
}
