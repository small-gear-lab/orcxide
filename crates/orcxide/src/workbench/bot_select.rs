// Picking several bots, what their menu does and the filters of the list follow Orca
// (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/renderer/src/components/bots/BotBatchContextMenu.tsx
//   src/renderer/src/components/bots/BotBatchWindowMenuItems.tsx
//   src/renderer/src/components/bots/bot-batch-menu-policy.ts
//   src/shared/bots/bot-sidebar-view.ts (the filters and when a bot sleeps)
// and, at commit 544803b9c, group chats among the picked and dragging them together:
//   src/renderer/src/components/bots/sidebar/use-bot-sidebar-selection.ts
//   src/renderer/src/components/bots/sidebar/ordering/use-bot-multi-drag.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Several bots and group chats at once, picked with Ctrl or Shift, and the bots that the list leaves out.

use std::path::PathBuf;

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use orcxide_core::{Bot, BotSettings, FolderRow, Group};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::sidebar_menu::entry;
use super::windows::{Destination, MAIN, Moved};
use crate::i18n::{tr, trf};
use crate::status::Status;

/// The most names a question about several bots spells out.
const NAMED: usize = 5;

/// An entry whose label is made as the menu opens.
fn item(
    workbench: &WeakEntity<Workbench>,
    label: String,
    run: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> PopupMenuItem {
    let workbench = workbench.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| {
        // The window may be gone by then.
        let _ = workbench.update(cx, |this, cx| run(this, window, cx));
    })
}

/// An entry that changes the settings of the bots of `folders`.
fn set(
    workbench: &WeakEntity<Workbench>,
    label: String,
    folders: Vec<String>,
    edit: fn(&mut BotSettings),
) -> PopupMenuItem {
    item(workbench, label, move |this, _, cx| {
        this.bots.selected.clear();
        for folder in &folders {
            this.change_bot_settings(folder, edit, cx);
        }
    })
}

/// "{}" of `many`, or `one` of a single one.
fn counted(one: &'static str, many: &'static str, count: usize) -> String {
    trf(if count == 1 { one } else { many }, &[&count.to_string()])
}

impl Workbench {
    /// Whether the list leaves the row of `key` out.
    pub(super) fn filtered_out(&self, key: &str, cx: &App) -> bool {
        let hidden = self.bots.layout.hidden;
        if hidden.count() == 0 {
            return false;
        }
        let Some(bot) = self.bots.list.iter().find(|bot| bot.folder == key) else {
            // Group chats are rooms the owner made on purpose; only bots pause or sleep.
            return false;
        };
        (hidden.paused && bot.settings.paused)
            || (hidden.popped_out && self.elsewhere(&bot.home, cx).is_some())
            || (hidden.sleeping && self.sleeps(bot))
    }

    /// Nothing of it or its workers runs, waits on the owner or is unread, and it is not shown.
    fn sleeps(&self, bot: &Bot) -> bool {
        let busy = self.bots.facts.get(&bot.folder).is_some_and(|facts| {
            facts.asks.is_some() || facts.replying.is_some() || facts.working_workers > 0
        });
        !busy
            && self.need_you(&bot.folder) == 0
            && !self.is_unread(&bot.home)
            && !matches!(
                self.agent_status(&bot.home),
                Some(Status::Working | Status::Waiting)
            )
            && self.workspace().path.as_ref() != Some(&bot.home)
    }

    /// The keys of the rows of bots and group chats that show, from the top.
    fn shown_rows(&self, cx: &App) -> Vec<String> {
        let mut keys = self.bot_keys();
        let query = self.bot_query(cx);
        if query.is_empty() {
            keys.retain(|key| !self.filtered_out(key, cx));
        }
        let (rows, _) = self.bots.layout.arrange(&keys);
        rows.into_iter()
            .filter_map(|row| match row {
                FolderRow::Entry(key, _) => Some(key),
                FolderRow::Folder(..) => None,
            })
            .collect()
    }

    /// The rows that go along when the row of `key` is dragged: all picked ones when it is one of several.
    pub(super) fn dragged_keys(&self, key: &str) -> Vec<String> {
        if self.bots.selected.len() < 2 || !self.bots.selected.contains(key) {
            return vec![key.to_owned()];
        }
        let mut keys = self.bot_keys();
        keys.retain(|key| self.bots.selected.contains(key));
        keys
    }

    /// A click on the row of a bot or of a group chat: with Ctrl it is picked or let go, with Shift all from the
    /// last one to it are picked, and otherwise it opens.
    pub(super) fn click_row(
        &mut self,
        key: &str,
        held: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if held.secondary(cx) {
            if !self.bots.selected.remove(key) {
                self.bots.selected.insert(key.to_owned());
            }
            self.bots.anchor = Some(key.to_owned());
        } else if held.shift {
            let shown = self.shown_rows(cx);
            let at = |key: &str| shown.iter().position(|k| k == key);
            let from = self.bots.anchor.as_deref().and_then(at);
            if let (Some(from), Some(to)) = (from, at(key)) {
                let range = from.min(to)..=from.max(to);
                self.bots.selected = shown[range].iter().cloned().collect();
            } else {
                self.bots.selected = [key.to_owned()].into();
                self.bots.anchor = Some(key.to_owned());
            }
        } else {
            self.bots.selected.clear();
            self.bots.anchor = Some(key.to_owned());
            match self.group_of_key(key).map(|group| group.id) {
                Some(id) => self.open_group(id, window, cx),
                None => self.open_bot_row(key, window, cx),
            }
        }
        cx.notify();
    }

    /// Whether the menu of the row of `folder` is that of the picked rows. A right click on another lets them go.
    pub(super) fn picked_with(
        workbench: &WeakEntity<Self>,
        folder: &str,
        cx: &mut Context<PopupMenu>,
    ) -> bool {
        let folder = folder.to_owned();
        workbench
            .update(cx, |this, cx| {
                let picked = this.bots.selected.contains(&folder);
                if !picked && !this.bots.selected.is_empty() {
                    this.bots.selected.clear();
                    cx.notify();
                }
                picked && this.bots.selected.len() > 1
            })
            .unwrap_or_default()
    }

    /// The picked bots that are still there.
    fn picked(&self) -> Vec<&Bot> {
        let list = self.bots.list.iter();
        list.filter(|bot| self.bots.selected.contains(&bot.folder))
            .collect()
    }

    /// The picked group chats that are still there.
    fn picked_groups(&self) -> Vec<&Group> {
        let groups = self.bots.groups.iter();
        groups
            .filter(|group| self.bots.selected.contains(&group.row_key()))
            .collect()
    }

    /// The entries of the batch menu for windows: all go to a new one, or come back from others.
    fn batch_window_entries(
        workbench: &WeakEntity<Self>,
        mut menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(entity) = workbench.upgrade() else {
            return menu;
        };
        let this = entity.read(cx);
        let homes: Vec<PathBuf> = this.picked().iter().map(|bot| bot.home.clone()).collect();
        let groups: Vec<u64> = this.picked_groups().iter().map(|group| group.id).collect();
        let destinations = this.destinations(cx);
        let secondary = this.is_secondary();
        let total = homes.len() + groups.len();
        let away: Vec<(u32, PathBuf)> = homes
            .iter()
            .filter_map(|home| Some((this.elsewhere(home, cx)?.number, home.clone())))
            .collect();
        let popped: Vec<u64> = groups
            .iter()
            .copied()
            .filter(|id| this.bots.popped.contains_key(id))
            .collect();
        let out = away.len() + popped.len();
        // All of them are what one other window holds: it is shown rather than a new one opened.
        let one_window = out == total
            && popped.is_empty()
            && away.iter().all(|(number, _)| *number == away[0].0);
        if one_window && let Some((_, home)) = away.first().cloned() {
            menu = menu.item(item(
                workbench,
                tr("Show Window").to_owned(),
                move |this, window, cx| {
                    this.show_workspace(Some(home.clone()), window, cx);
                },
            ));
        } else {
            let label = if groups.is_empty() {
                counted(
                    "Open {} Bot in New Window",
                    "Open {} Bots in New Window",
                    total,
                )
            } else {
                trf("Open {} in New Window", &[&total.to_string()])
            };
            let moved = Moved::Workspaces(homes.iter().cloned().map(Some).collect());
            let (new, rooms) = (moved.clone(), groups.clone());
            menu = menu.item(item(workbench, label, move |this, window, cx| {
                this.bots.selected.clear();
                // Each room has a window of its own.
                for id in &rooms {
                    if !this.bots.popped.contains_key(id) {
                        this.open_group(*id, window, cx);
                        this.pop_out_group(*id, window, cx);
                    }
                }
                if !matches!(&new, Moved::Workspaces(homes) if homes.is_empty()) {
                    this.move_to_window(new.clone(), Destination::New, cx);
                }
            }));
            if groups.is_empty() {
                menu = Self::destination_entries(workbench, moved, destinations, menu, window, cx);
            }
        }
        // A window of its own gives nothing back to the main one.
        let away: Vec<(u32, PathBuf)> = away
            .into_iter()
            .filter(|(number, _)| *number != MAIN && !secondary)
            .collect();
        let back = away.len() + popped.len();
        if back > 0 {
            let label = if back == total {
                tr("Move to Main Window").to_owned()
            } else {
                trf("Move {} to Main Window", &[&back.to_string()])
            };
            menu = menu.item(item(workbench, label, move |this, window, cx| {
                this.bots.selected.clear();
                for (number, home) in &away {
                    this.bring_back(*number, home.clone(), cx);
                }
                for id in &popped {
                    this.bring_group_back(*id, window, cx);
                }
            }));
        }
        menu
    }

    /// What a right click on one of several picked rows offers.
    pub(super) fn batch_menu(
        workbench: &WeakEntity<Self>,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        let picked = this.picked();
        let groups = this.picked_groups();
        let folders: Vec<String> = picked.iter().map(|bot| bot.folder.clone()).collect();
        let keys: Vec<String> = folders
            .iter()
            .cloned()
            .chain(groups.iter().map(|group| group.row_key()))
            .collect();
        let settings = |wanted: fn(&BotSettings) -> bool| -> Vec<String> {
            let of = picked.iter().filter(|bot| wanted(&bot.settings));
            of.map(|bot| bot.folder.clone()).collect()
        };
        let pausable = settings(|s| !s.paused);
        let resumable = settings(|s| s.paused);
        let choices = this.folder_choices(&keys);
        let count = folders.len();

        let marks = this.batch_marks(workbench);
        let menu = menu.label(trf("{} selected", &[&keys.len().to_string()]));
        let menu = Self::batch_window_entries(workbench, menu, window, cx);
        let mut menu = Self::move_to_folder_menu(workbench, keys, choices, menu, window, cx);
        if !pausable.is_empty() {
            let label = counted("Pause {} Bot", "Pause {} Bots", pausable.len());
            menu = menu.item(set(workbench, label, pausable, |s| s.paused = true));
        }
        if !resumable.is_empty() {
            let label = counted("Resume {} Bot", "Resume {} Bots", resumable.len());
            menu = menu.item(set(workbench, label, resumable, |s| s.paused = false));
        }
        if count == 0 {
            menu = menu.item(PopupMenuItem::new(tr("Pause Bots")).disabled(true));
        }
        let [read, mute] = marks;
        let delete = if count == 0 {
            PopupMenuItem::new(tr("Delete Bots…")).disabled(true)
        } else {
            item(
                workbench,
                counted("Delete {} Bot…", "Delete {} Bots…", count),
                Self::ask_bots_deletion,
            )
        };
        menu.separator()
            .item(read)
            .item(mute)
            .item(entry(workbench, "Clear selection", |this, _, cx| {
                this.bots.selected.clear();
                cx.notify();
            }))
            .separator()
            .item(delete)
    }

    /// "Mark {} Read" and "Mute Notifications for {}" of the picked rows, or their opposites.
    fn batch_marks(&self, workbench: &WeakEntity<Self>) -> [PopupMenuItem; 2] {
        let picked = self.picked();
        let groups = self.picked_groups();
        let open = |home: &PathBuf| {
            let mut all = self.workspaces.iter();
            all.any(|w| w.path.as_ref() == Some(home) && !w.tabs.is_empty())
        };
        let homes = picked.iter().map(|bot| &bot.home);
        let unread_homes: Vec<PathBuf> = homes
            .clone()
            .filter(|home| self.is_unread(home))
            .cloned()
            .collect();
        let unread_groups: Vec<u64> = groups
            .iter()
            .filter(|group| self.group_unread(group))
            .map(|group| group.id)
            .collect();
        let marks_unread = unread_homes.is_empty() && unread_groups.is_empty();
        let (homes, rooms) = if marks_unread {
            (
                homes.filter(|home| open(home)).cloned().collect(),
                groups.iter().map(|group| group.id).collect(),
            )
        } else {
            (unread_homes, unread_groups)
        };
        let marked = (homes.len() + rooms.len()).to_string();
        let label = if marks_unread {
            trf("Mark {} Unread", &[&marked])
        } else {
            trf("Mark {} Read", &[&marked])
        };
        let none = homes.is_empty() && rooms.is_empty();
        let read = item(workbench, label, move |this, _, cx| {
            this.bots.selected.clear();
            for home in &homes {
                this.mark_unread(home, marks_unread, cx);
            }
            for id in &rooms {
                this.mark_group(*id, marks_unread, cx);
            }
        });

        let unmuted: Vec<String> = picked
            .iter()
            .filter(|bot| !bot.settings.muted)
            .map(|bot| bot.folder.clone())
            .collect();
        let unmuted_rooms: Vec<u64> = groups
            .iter()
            .filter(|group| !group.muted)
            .map(|group| group.id)
            .collect();
        let mutes = !unmuted.is_empty() || !unmuted_rooms.is_empty();
        let (folders, rooms): (Vec<String>, Vec<u64>) = if mutes {
            (unmuted, unmuted_rooms)
        } else {
            (
                picked.iter().map(|bot| bot.folder.clone()).collect(),
                groups.iter().map(|group| group.id).collect(),
            )
        };
        let count = (folders.len() + rooms.len()).to_string();
        let label = if mutes {
            trf("Mute Notifications for {}", &[&count])
        } else {
            trf("Unmute Notifications for {}", &[&count])
        };
        let mute = item(workbench, label, move |this, _, cx| {
            this.bots.selected.clear();
            for folder in &folders {
                this.change_bot_settings(folder, |settings| settings.muted = mutes, cx);
            }
            for id in &rooms {
                this.mute_group(*id, mutes, cx);
            }
        });
        [read.disabled(none), mute]
    }

    /// Ask before the picked bots are deleted, naming what goes with each.
    pub(super) fn ask_bots_deletion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folders: Vec<String> = self.picked().iter().map(|bot| bot.folder.clone()).collect();
        let mut doomed = Vec::new();
        let mut losses = Vec::new();
        for folder in &folders {
            // One that cannot be deleted now leaves all of them.
            let Some((bot, lost, automations)) = self.losses_of(folder, cx) else {
                return;
            };
            if !lost.is_empty() {
                losses.push(Line::Heading(bot.name.clone()));
                losses.extend(lost);
            }
            doomed.push((bot, automations));
        }
        if doomed.is_empty() {
            return;
        }
        let count = doomed.len();
        let mut names: Vec<&str> = doomed.iter().map(|(bot, _)| bot.name.as_str()).collect();
        let more = names.len().saturating_sub(NAMED);
        names.truncate(NAMED);
        let mut names = names.join(", ");
        if more > 0 {
            names = trf("{} and {} more", &[&names, &more.to_string()]);
        }
        let mut lines = vec![Line::Text(trf(
            "Their folders stay on disk, with their soul and memory: {}.",
            &[&names],
        ))];
        lines.append(&mut losses);
        let title = counted("Delete {} bot?", "Delete {} bots?", count);
        let delete = Choice::new(
            "delete-bots",
            if count == 1 {
                "Delete bot"
            } else {
                "Delete bots"
            },
            true,
            move |this, window, cx| {
                this.bots.selected.clear();
                for (bot, automations) in &doomed {
                    this.delete_bot(bot, automations, window, cx);
                }
            },
        );
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![delete], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }
}
