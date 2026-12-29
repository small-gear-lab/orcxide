// The folders of the sidebar of the bots and the order set by hand follow Orca (https://github.com/stablyai/orca),
// commit f1b33602821c:
//   src/renderer/src/components/bots/bot-sidebar-folders.ts
//   src/renderer/src/components/bots/bot-folder-drop-plan.ts
//   src/shared/bots/bot-sidebar-view.ts (the order is by hand unless another is chosen)
// and the pinned rows, at commit ac959917bc5a:
//   src/renderer/src/components/bots/sidebar/ordering/bot-pins.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Folders of bots and group chats, and their order. A bot or a group is told apart by a key; a folder lists the keys
//! in it, and `loose` the order set by hand of what is in none, folders among them as `folder:ID`.

use std::collections::BTreeSet;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::kept;

/// The longest name of a folder, as Orca's dialog takes.
pub const FOLDER_NAME_MAX_LENGTH: usize = 55;
/// The icon of a new folder.
pub const FOLDER_ICON: &str = "layers";

const FOLDER: &str = "folder:";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BotSort {
    #[default]
    Manual,
    /// What needs the owner, then what ran last.
    Smart,
    /// What was shown last.
    Recent,
    Name,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotFolder {
    pub id: String,
    pub name: String,
    pub icon: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default)]
    pub folded: bool,
    #[serde(default)]
    pub keys: Vec<String>,
}

impl BotFolder {
    /// As the order of the top level names it.
    #[must_use]
    pub fn row_key(&self) -> String {
        format!("{FOLDER}{}", self.id)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderLayout {
    #[serde(default)]
    pub sort: BotSort,
    #[serde(default)]
    pub folders: Vec<BotFolder>,
    /// The order by hand from the first entry that is in no folder.
    #[serde(default)]
    pub loose: Vec<String>,
    /// The pinned bots, group chats and folders (`folder:ID`), in the order of the owner.
    #[serde(default)]
    pub pins: Vec<String>,
    /// Whether the pinned rows are folded away under their heading.
    #[serde(default)]
    pub pins_folded: bool,
    /// Which bots the list leaves out.
    #[serde(default)]
    pub hidden: HiddenBots,
    /// The bots whose chats and workers are not listed under them.
    #[serde(default)]
    pub folded_bots: BTreeSet<String>,
    /// Leave out the workspaces of workers that have nothing running.
    #[serde(default)]
    pub hide_sleeping_workers: bool,
    /// The parts of a worker's line that are not as they are by default.
    #[serde(default)]
    pub worker_parts: BTreeSet<WorkerPart>,
    /// The bots that the owner marked unread while no chat of theirs was open.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub unread: BTreeSet<String>,
}

/// A part of the line of a worker under its bot, which may be shown or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WorkerPart {
    ProjectBadge,
    ProjectName,
    AgentIcon,
    /// When something last happened there.
    Timestamp,
    Status,
}

impl FolderLayout {
    /// Whether the lines of workers have `part`.
    #[must_use]
    pub fn shows(&self, part: WorkerPart) -> bool {
        let by_default = !matches!(part, WorkerPart::ProjectBadge | WorkerPart::ProjectName);
        by_default != self.worker_parts.contains(&part)
    }

    /// Show `part` if it is not shown, and the other way round.
    pub fn toggle_part(&mut self, part: WorkerPart) {
        if !self.worker_parts.remove(&part) {
            self.worker_parts.insert(part);
        }
    }
}

/// The filters of the list of bots.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HiddenBots {
    /// Those with nothing running, waiting on the owner or unread, and none of them shown.
    #[serde(default)]
    pub sleeping: bool,
    #[serde(default)]
    pub paused: bool,
    /// Those whose home is in another window.
    #[serde(default)]
    pub popped_out: bool,
}

impl HiddenBots {
    /// How many filters are on.
    #[must_use]
    pub fn count(self) -> usize {
        usize::from(self.sleeping) + usize::from(self.paused) + usize::from(self.popped_out)
    }
}

/// Where keys are moved to: into a folder or out of all, beside another key when one is said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderPlace {
    pub folder: Option<String>,
    pub beside: Option<String>,
    pub after: bool,
}

/// A row of the top level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderRow {
    /// An entry; true when it is in the folder above it.
    Entry(String, bool),
    /// A folder and what is in it.
    Folder(BotFolder, Vec<String>),
}

fn folder_name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

impl FolderLayout {
    /// Whether a folder other than `except` has this name.
    #[must_use]
    pub fn name_taken(&self, name: &str, except: Option<&str>) -> bool {
        let name = folder_name_key(name);
        self.folders
            .iter()
            .any(|f| Some(f.id.as_str()) != except && folder_name_key(&f.name) == name)
    }

    #[must_use]
    pub fn folder(&self, id: &str) -> Option<&BotFolder> {
        self.folders.iter().find(|f| f.id == id)
    }

    fn folder_mut(&mut self, id: &str) -> Option<&mut BotFolder> {
        self.folders.iter_mut().find(|f| f.id == id)
    }

    /// The folder that lists `key`.
    #[must_use]
    pub fn folder_of(&self, key: &str) -> Option<&str> {
        let folder = self
            .folders
            .iter()
            .find(|f| f.keys.iter().any(|k| k == key));
        folder.map(|f| f.id.as_str())
    }

    /// Set the folder slots of `order` to the folders in their order.
    fn slotted(&mut self, order: &[String]) {
        let is_folder = |key: &String| key.starts_with(FOLDER);
        let Some(first) = order.iter().position(|key| !is_folder(key)) else {
            self.loose.clear();
            return;
        };
        let suffix = &order[first..];
        let slots = suffix.iter().filter(|key| is_folder(key)).count();
        let mut next = self
            .folders
            .iter()
            .skip(self.folders.len().saturating_sub(slots));
        self.loose = suffix
            .iter()
            .filter_map(|key| {
                if is_folder(key) {
                    next.next().map(BotFolder::row_key)
                } else {
                    Some(key.clone())
                }
            })
            .collect();
    }

    /// The top level in the order set by hand; `unplaced` are entries that no order names yet.
    fn root_order(&self, unplaced: &[String]) -> Vec<String> {
        let slotted = self.loose.iter().filter(|k| k.starts_with(FOLDER)).count();
        let leading = self.folders.len().saturating_sub(slotted);
        let leading = self.folders.iter().take(leading).map(BotFolder::row_key);
        leading
            .chain(unplaced.iter().cloned())
            .chain(self.loose.iter().cloned())
            .collect()
    }

    /// What no order names yet and no folder lists, of `entries`.
    fn unplaced(&self, entries: &[String]) -> Vec<String> {
        let known: HashSet<&String> = self
            .loose
            .iter()
            .chain(self.folders.iter().flat_map(|f| &f.keys))
            .collect();
        let new = entries.iter().filter(|k| !known.contains(k));
        new.cloned().collect()
    }

    /// Delete a folder; what was in it returns to the top level.
    pub fn delete(&mut self, id: &str) {
        let order: Vec<String> = self
            .loose
            .iter()
            .filter(|key| key.strip_prefix(FOLDER) != Some(id))
            .cloned()
            .collect();
        self.folders.retain(|f| f.id != id);
        self.slotted(&order);
    }

    /// Move `keys` to `place`. `entries` is every entry in the order shown, so that the first move by hand
    /// keeps the others where they are.
    pub fn move_to(&mut self, keys: &[String], place: &FolderPlace, entries: &[String]) {
        let dest = match &place.folder {
            Some(id) if self.folder(id).is_none() => return,
            dest => dest.clone(),
        };
        if self.folders.is_empty() && self.loose.is_empty() && place.beside.is_none() {
            return;
        }
        let filed: HashSet<&String> = self
            .folders
            .iter()
            .filter(|f| dest.as_ref().is_none_or(|d| &f.id == d))
            .flat_map(|f| &f.keys)
            .collect();
        // A drop beside another moves every key; joining or leaving skips those already there.
        let moving: Vec<String> = keys
            .iter()
            .filter(|key| {
                place.beside.is_some()
                    || if dest.is_some() {
                        !filed.contains(key)
                    } else {
                        filed.contains(key)
                    }
            })
            .cloned()
            .collect();
        if moving.is_empty() || place.beside.as_ref().is_some_and(|b| moving.contains(b)) {
            return;
        }
        let remove = |items: &mut Vec<String>| items.retain(|k| !moving.contains(k));
        // Leaving a folder alone does not set an order by hand where there was none.
        if dest.is_none() && place.beside.is_none() && self.loose.is_empty() {
            self.folders.iter_mut().for_each(|f| remove(&mut f.keys));
            return;
        }
        let unplaced = self.unplaced(entries);
        let before = dest.as_ref().map_or_else(
            || self.root_order(&unplaced),
            |id| self.folder(id).map_or_default(|f| f.keys.clone()),
        );
        let mut next = before.clone();
        remove(&mut next);
        let at = match &place.beside {
            Some(beside) => match next.iter().position(|k| k == beside) {
                Some(at) => at + usize::from(place.after),
                None => return,
            },
            None => next.len(),
        };
        next.splice(at..at, moving.iter().cloned());
        if next == before {
            return;
        }
        for folder in &mut self.folders {
            if Some(&folder.id) == dest.as_ref() {
                folder.keys.clone_from(&next);
            } else {
                remove(&mut folder.keys);
            }
        }
        if dest.is_some() {
            let mut order = self.loose.clone();
            if order.iter().any(|k| k.starts_with(FOLDER)) {
                order = unplaced.into_iter().chain(order).collect();
            }
            remove(&mut order);
            self.slotted(&order);
            return;
        }
        if moving.iter().any(|k| k.starts_with(FOLDER)) {
            let mut by_key: HashMap<String, BotFolder> =
                self.folders.drain(..).map(|f| (f.row_key(), f)).collect();
            self.folders = next.iter().filter_map(|k| by_key.remove(k)).collect();
        }
        self.slotted(&next);
    }

    /// Move the folder `id` one place up or down among the top level as `roots` shows it.
    pub fn shift_folder(&mut self, id: &str, down: bool, roots: &[String], entries: &[String]) {
        let key = format!("{FOLDER}{id}");
        let Some(at) = roots.iter().position(|k| *k == key) else {
            return;
        };
        let to = if down {
            roots.get(at + 1)
        } else {
            at.checked_sub(1).and_then(|at| roots.get(at))
        };
        let Some(target) = to else {
            return;
        };
        self.drop_folder(&key, target, down, entries);
    }

    /// Put the folder of `key` beside the top-level row `target`.
    pub fn drop_folder(&mut self, key: &str, target: &str, after: bool, entries: &[String]) {
        let by_hand = self.sort == BotSort::Manual;
        if by_hand && (!self.loose.is_empty() || !target.starts_with(FOLDER)) {
            let place = FolderPlace {
                folder: None,
                beside: Some(target.to_owned()),
                after,
            };
            self.move_to(&[key.to_owned()], &place, entries);
            return;
        }
        let at = |k: &str| self.folders.iter().position(|f| f.row_key() == k);
        let (Some(from), Some(to)) = (at(key), at(target)) else {
            return;
        };
        let index = (to + usize::from(after)).saturating_sub(usize::from(from < to));
        if from == index || from == to {
            return;
        }
        let folder = self.folders.remove(from);
        self.folders.insert(index.min(self.folders.len()), folder);
        let order = self.loose.clone();
        self.slotted(&order);
    }

    /// Drop an entry beside another one, or into a folder or out of all. Beside another, the order becomes the
    /// one set by hand, with the rest where `shown` has it.
    pub fn drop_entry(&mut self, key: &str, place: &FolderPlace, shown: &[String]) {
        self.drop_entries(&[key.to_owned()], place, shown);
    }

    /// [`Self::drop_entry`] for several entries dragged together, which keep their order.
    pub fn drop_entries(&mut self, keys: &[String], place: &FolderPlace, shown: &[String]) {
        let folder = place.folder.clone().or_else(|| {
            let beside = place.beside.as_ref()?;
            self.folder_of(beside).map(str::to_owned)
        });
        // Into or out of a folder keeps the sort that was chosen.
        let stays = keys
            .iter()
            .all(|key| self.folder_of(key) == folder.as_deref());
        let keeps = place.beside.is_some() && (self.sort == BotSort::Manual || stays);
        if keeps && self.sort != BotSort::Manual {
            self.take_order(shown);
            self.sort = BotSort::Manual;
        }
        let place = FolderPlace {
            folder,
            beside: place.beside.clone().filter(|_| keeps),
            after: place.after,
        };
        self.move_to(keys, &place, shown);
    }

    /// Make the order that is shown the one set by hand.
    fn take_order(&mut self, shown: &[String]) {
        let rank: HashMap<&String, usize> = shown.iter().zip(0..).collect();
        for folder in &mut self.folders {
            folder
                .keys
                .sort_by_key(|k| rank.get(k).copied().unwrap_or(usize::MAX));
        }
        let filed: HashSet<&String> = self.folders.iter().flat_map(|f| &f.keys).collect();
        let order: Vec<String> = self
            .folders
            .iter()
            .map(BotFolder::row_key)
            .chain(shown.iter().filter(|k| !filed.contains(k)).cloned())
            .collect();
        self.slotted(&order);
    }

    /// The rows to show, and the keys of the top level. `entries` come sorted as the chosen sort has them, and by
    /// hand with the newest first.
    #[must_use]
    pub fn arrange(&self, entries: &[String]) -> (Vec<FolderRow>, Vec<String>) {
        let by_hand = self.sort == BotSort::Manual;
        let mut loose: Vec<String> = Vec::new();
        let mut inside: HashMap<&str, Vec<String>> = HashMap::new();
        for entry in entries {
            match self.folder_of(entry) {
                Some(id) => inside.entry(id).or_default().push(entry.clone()),
                None => loose.push(entry.clone()),
            }
        }
        let folders: HashMap<String, &BotFolder> =
            self.folders.iter().map(|f| (f.row_key(), f)).collect();
        let order = if by_hand {
            self.root_order(&self.unplaced(&loose))
        } else {
            let folders = self.folders.iter().map(BotFolder::row_key);
            folders.chain(loose.iter().cloned()).collect()
        };
        let mut rows = Vec::new();
        let mut roots = Vec::new();
        let mut seen = HashSet::new();
        for key in order {
            if !seen.insert(key.clone()) {
                continue;
            }
            if let Some(folder) = folders.get(&key) {
                let mut members = inside.remove(folder.id.as_str()).unwrap_or_default();
                if by_hand {
                    let at = |k: &String| folder.keys.iter().position(|o| o == k);
                    members.sort_by_key(at);
                }
                roots.push(key);
                rows.push(FolderRow::Folder((*folder).clone(), members.clone()));
                if !folder.folded {
                    rows.extend(members.into_iter().map(|m| FolderRow::Entry(m, true)));
                }
            } else if loose.contains(&key) {
                roots.push(key.clone());
                rows.push(FolderRow::Entry(key, false));
            }
        }
        (rows, roots)
    }
}

/// The rows with the pinned ones above the others.
#[derive(Debug, Clone)]
pub struct Pinned {
    /// The pins that are listed, in their order.
    pub listed: Vec<String>,
    pub rows: Vec<FolderRow>,
    /// How many of `rows`, from the first, stand under "Pinned".
    pub top: usize,
}

impl FolderLayout {
    /// Pin, or unpin. A new pin opens the folded section when nothing was listed in it.
    pub fn toggle_pin(&mut self, key: &str, opens: bool) {
        if let Some(at) = self.pins.iter().position(|pin| pin == key) {
            self.pins.remove(at);
        } else {
            self.pins.push(key.to_owned());
        }
        self.pins_folded &= !opens;
    }

    /// Move the pin `key` to the place `to` among those `listed`. Pins that are not listed keep their places.
    pub fn move_pin(&mut self, listed: &[String], key: &str, to: usize) {
        let mut next: Vec<&String> = listed.iter().filter(|one| *one != key).collect();
        let Some(moved) = listed.iter().find(|one| *one == key) else {
            return;
        };
        next.insert(to.min(next.len()), moved);
        let mut next = next.into_iter();
        for pin in &mut self.pins {
            if listed.contains(pin)
                && let Some(one) = next.next()
            {
                pin.clone_from(one);
            }
        }
    }

    /// List each pin once, above the rest of `rows`. A pinned folder brings its open members, less those pinned
    /// themselves. `entries` are all bots and group chats that are shown. None when nothing pinned is shown.
    #[must_use]
    pub fn arrange_pins(&self, rows: &[FolderRow], entries: &[String]) -> Option<Pinned> {
        let folder = |key: &str| {
            rows.iter()
                .find(|row| matches!(row, FolderRow::Folder(folder, _) if folder.row_key() == key))
        };
        let listed: Vec<String> = (self.pins.iter())
            .filter(|key| entries.contains(key) || folder(key).is_some())
            .cloned()
            .collect();
        if listed.is_empty() {
            return None;
        }
        let mut above: HashSet<&str> = listed.iter().map(String::as_str).collect();
        let mut top = Vec::new();
        for key in &listed {
            let Some(FolderRow::Folder(pinned, members)) = folder(key) else {
                above.insert(key);
                if !self.pins_folded {
                    top.push(FolderRow::Entry(key.clone(), false));
                }
                continue;
            };
            above.extend(members.iter().map(String::as_str));
            if self.pins_folded {
                continue;
            }
            top.push(FolderRow::Folder(pinned.clone(), members.clone()));
            if !pinned.folded {
                let own = members.iter().filter(|member| !self.pins.contains(member));
                top.extend(own.map(|member| FolderRow::Entry(member.clone(), true)));
            }
        }
        let count = top.len();
        top.extend(
            (rows.iter())
                .filter(|row| match row {
                    FolderRow::Folder(folder, _) => !above.contains(folder.row_key().as_str()),
                    FolderRow::Entry(key, _) => !above.contains(key.as_str()),
                })
                .cloned(),
        );
        Some(Pinned {
            listed,
            rows: top,
            top: count,
        })
    }
}

/// The folders as they are kept beside the homes of the bots.
#[derive(Debug, Clone)]
pub struct Folders {
    file: PathBuf,
}

impl Folders {
    pub(crate) const fn new(file: PathBuf) -> Self {
        Self { file }
    }

    /// # Errors
    ///
    /// When the file cannot be read.
    pub fn read(&self) -> std::io::Result<FolderLayout> {
        kept::read(&self.file)
    }

    /// Change the folders as they are on disk now.
    ///
    /// # Errors
    ///
    /// What `act` says, or why the file cannot be written.
    pub fn change(
        &self,
        act: impl FnOnce(&mut FolderLayout) -> Result<(), String>,
    ) -> Result<(), String> {
        kept::change(&self.file, act)
    }

    /// Make a folder with these keys in it, above the others; its id.
    ///
    /// # Errors
    ///
    /// When the name is not allowed or taken, or the file cannot be written.
    pub fn add(
        &self,
        name: &str,
        icon: &str,
        color: Option<&str>,
        keys: &[String],
        entries: &[String],
        id: &str,
    ) -> Result<(), String> {
        let name = allowed(name)?;
        self.change(|layout| {
            if layout.name_taken(&name, None) {
                return Err(crate::words::said("This name is already in use.", &[]));
            }
            let folder = BotFolder {
                id: id.to_owned(),
                name,
                icon: icon.to_owned(),
                color: color.map(str::to_owned),
                folded: false,
                keys: Vec::new(),
            };
            layout.folders.insert(0, folder);
            let place = FolderPlace {
                folder: Some(id.to_owned()),
                ..FolderPlace::default()
            };
            layout.move_to(keys, &place, entries);
            Ok(())
        })
    }

    /// # Errors
    ///
    /// When the name is not allowed or taken, or there is no such folder.
    pub fn rename(&self, id: &str, name: &str) -> Result<(), String> {
        let name = allowed(name)?;
        self.change(|layout| {
            if layout.name_taken(&name, Some(id)) {
                return Err(crate::words::said("This name is already in use.", &[]));
            }
            let folder = layout.folder_mut(id).ok_or_else(gone)?;
            folder.name = name;
            Ok(())
        })
    }

    /// # Errors
    ///
    /// When there is no such folder.
    pub fn look(&self, id: &str, icon: &str, color: Option<&str>) -> Result<(), String> {
        self.change(|layout| {
            let folder = layout.folder_mut(id).ok_or_else(gone)?;
            icon.clone_into(&mut folder.icon);
            folder.color = color.map(str::to_owned);
            Ok(())
        })
    }

    /// # Errors
    ///
    /// When there is no such folder.
    pub fn fold(&self, id: &str, folded: bool) -> Result<(), String> {
        self.change(|layout| {
            layout.folder_mut(id).ok_or_else(gone)?.folded = folded;
            Ok(())
        })
    }
}

fn gone() -> String {
    "The destination folder no longer exists.".to_owned()
}

fn allowed(name: &str) -> Result<String, String> {
    let name = name.trim();
    let plain = !name.is_empty() && !name.chars().any(char::is_control);
    if !plain || name.chars().count() > FOLDER_NAME_MAX_LENGTH {
        return Err(crate::words::said(
            "A folder has a name of at most 55 characters.",
            &[],
        ));
    }
    Ok(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workers_line_shows_its_agent_time_and_state_until_told_otherwise() {
        let mut layout = FolderLayout::default();
        assert!(!layout.shows(WorkerPart::ProjectBadge) && !layout.shows(WorkerPart::ProjectName));
        assert!(layout.shows(WorkerPart::AgentIcon) && layout.shows(WorkerPart::Status));
        layout.toggle_part(WorkerPart::ProjectName);
        layout.toggle_part(WorkerPart::Status);
        assert!(layout.shows(WorkerPart::ProjectName) && !layout.shows(WorkerPart::Status));
        layout.toggle_part(WorkerPart::Status);
        assert!(layout.shows(WorkerPart::Status));
    }

    fn keys(all: &[&str]) -> Vec<String> {
        all.iter().map(|&k| k.to_owned()).collect()
    }

    fn folder(id: &str, holds: &[&str]) -> BotFolder {
        BotFolder {
            id: id.to_owned(),
            name: id.to_uppercase(),
            icon: FOLDER_ICON.to_owned(),
            keys: keys(holds),
            ..BotFolder::default()
        }
    }

    fn shown(layout: &FolderLayout, entries: &[&str]) -> Vec<String> {
        let (rows, _) = layout.arrange(&keys(entries));
        rows.into_iter()
            .map(|row| match row {
                FolderRow::Entry(key, false) => key,
                FolderRow::Entry(key, true) => format!("-{key}"),
                FolderRow::Folder(f, members) => format!("{}({})", f.id, members.len()),
            })
            .collect()
    }

    #[test]
    fn folders_are_above_what_is_in_none_and_hold_theirs() {
        let mut layout = FolderLayout {
            folders: vec![folder("f", &["b"])],
            ..FolderLayout::default()
        };
        assert_eq!(shown(&layout, &["c", "b", "a"]), ["f(1)", "-b", "c", "a"]);
        layout.folders[0].folded = true;
        assert_eq!(shown(&layout, &["c", "b", "a"]), ["f(1)", "c", "a"]);
    }

    #[test]
    fn a_drop_beside_another_sets_the_order_by_hand_and_new_ones_go_on_top() {
        let entries = keys(&["c", "b", "a"]);
        let mut layout = FolderLayout::default();
        let place = FolderPlace {
            beside: Some("c".to_owned()),
            ..FolderPlace::default()
        };
        layout.drop_entry("a", &place, &entries);
        assert_eq!(shown(&layout, &["c", "b", "a"]), ["a", "c", "b"]);
        assert_eq!(shown(&layout, &["d", "c", "b", "a"]), ["d", "a", "c", "b"]);
        // Under another sort the drop takes what is shown and goes back to the order by hand.
        layout.sort = BotSort::Name;
        let place = FolderPlace {
            beside: Some("c".to_owned()),
            after: true,
            ..FolderPlace::default()
        };
        layout.drop_entry("a", &place, &keys(&["a", "b", "c"]));
        assert_eq!(layout.sort, BotSort::Manual);
        assert_eq!(shown(&layout, &["c", "b", "a"]), ["b", "c", "a"]);
    }

    #[test]
    fn pins_stand_above_the_rest_and_move_among_themselves() {
        let mut layout = FolderLayout {
            folders: vec![folder("f", &["a", "b"])],
            ..FolderLayout::default()
        };
        let entries = keys(&["a", "b", "c", "d"]);
        let said = |rows: &[FolderRow]| -> Vec<String> {
            rows.iter()
                .map(|row| match row {
                    FolderRow::Folder(folder, _) => folder.row_key(),
                    FolderRow::Entry(key, _) => key.clone(),
                })
                .collect()
        };
        let (rows, _) = layout.arrange(&entries);
        assert!(layout.arrange_pins(&rows, &entries).is_none());
        layout.pins_folded = true;
        layout.toggle_pin("d", true);
        assert!(!layout.pins_folded);
        layout.toggle_pin("gone", false);
        layout.toggle_pin("folder:f", false);
        layout.toggle_pin("a", false);
        let pinned = layout.arrange_pins(&rows, &entries).expect("pinned");
        assert_eq!(pinned.listed, keys(&["d", "folder:f", "a"]));
        // The member that is pinned itself is listed once, in its own place.
        assert_eq!(said(&pinned.rows), keys(&["d", "folder:f", "b", "a", "c"]));
        assert_eq!(pinned.top, 4);
        layout.move_pin(&pinned.listed, "a", 0);
        assert_eq!(layout.pins, keys(&["a", "gone", "d", "folder:f"]));
        layout.pins_folded = true;
        let pinned = layout.arrange_pins(&rows, &entries).expect("pinned");
        assert_eq!((said(&pinned.rows), pinned.top), (keys(&["c"]), 0));
    }

    #[test]
    fn keys_move_into_and_out_of_folders_and_a_deleted_folder_keeps_them() {
        let entries = keys(&["a", "b", "c"]);
        let mut layout = FolderLayout {
            folders: vec![folder("f", &[]), folder("g", &[])],
            ..FolderLayout::default()
        };
        let into = |id: &str| FolderPlace {
            folder: Some(id.to_owned()),
            ..FolderPlace::default()
        };
        layout.move_to(&keys(&["c", "a"]), &into("f"), &entries);
        assert_eq!(layout.folders[0].keys, ["c", "a"]);
        layout.move_to(&keys(&["a"]), &into("g"), &entries);
        assert_eq!(layout.folders[0].keys, ["c"]);
        assert_eq!(layout.folders[1].keys, ["a"]);
        layout.move_to(&keys(&["a"]), &into("gone"), &entries);
        assert_eq!(layout.folders[1].keys, ["a"]);
        layout.move_to(&keys(&["a"]), &FolderPlace::default(), &entries);
        assert_eq!(layout.folders[1].keys, [] as [String; 0]);
        layout.delete("f");
        assert_eq!(layout.folders.len(), 1);
        assert_eq!(shown(&layout, &["a", "b", "c"]), ["g(0)", "a", "b", "c"]);
    }

    #[test]
    fn folders_move_up_and_down_among_each_other_and_among_entries() {
        let entries = keys(&["a"]);
        let mut layout = FolderLayout {
            folders: vec![folder("f", &[]), folder("g", &[])],
            ..FolderLayout::default()
        };
        let roots = |layout: &FolderLayout| layout.arrange(&keys(&["a"])).1;
        let now = roots(&layout);
        layout.shift_folder("g", false, &now, &entries);
        assert_eq!(roots(&layout), ["folder:g", "folder:f", "a"]);
        let now = roots(&layout);
        layout.shift_folder("f", true, &now, &entries);
        assert_eq!(roots(&layout), ["folder:g", "a", "folder:f"]);
    }

    #[test]
    fn names_of_folders_are_unique_and_kept() {
        let root = std::env::temp_dir().join(format!("orcxide-folders-{}", std::process::id()));
        let folders = Folders::new(root.join("bots.folders.json"));
        folders
            .add(" Work ", "star", Some("#ff0000"), &[], &[], "1")
            .expect("made");
        let taken = folders.add("work", "star", None, &[], &[], "2");
        assert_eq!(taken, Err("This name is already in use.".to_owned()));
        assert!(folders.add("", "star", None, &[], &[], "2").is_err());
        folders.rename("1", "Home").expect("renamed");
        folders.fold("1", true).expect("folded");
        folders.look("1", "heart", None).expect("changed");
        let kept = folders.read().expect("read").folders;
        assert_eq!(
            (kept[0].name.as_str(), kept[0].icon.as_str(), kept[0].folded),
            ("Home", "heart", true)
        );
        assert!(folders.rename("9", "x").is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn entries_dragged_together_keep_their_order() {
        let shown: Vec<String> = ["a", "b", "c", "d"].map(str::to_owned).to_vec();
        let mut layout = FolderLayout::default();
        let place = FolderPlace {
            folder: None,
            beside: Some("d".to_owned()),
            after: true,
        };
        layout.drop_entries(&["a".to_owned(), "c".to_owned()], &place, &shown);
        assert_eq!(layout.sort, BotSort::Manual);
        assert_eq!(layout.arrange(&shown).1, ["b", "d", "a", "c"]);
    }
}
