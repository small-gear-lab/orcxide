// Picking several bots, what their menu does and the filters of the list follow Orca
// (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/renderer/src/components/bots/BotBatchContextMenu.tsx
//   src/renderer/src/components/bots/BotBatchWindowMenuItems.tsx
//   src/renderer/src/components/bots/bot-batch-menu-policy.ts
//   src/shared/bots/bot-sidebar-view.ts (the filters and when a bot sleeps)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Several bots at once, picked with Ctrl or Shift, and the bots that the list leaves out.

use std::path::PathBuf;

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use orcxide_core::{Bot, BotSettings, FolderRow};

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use super::sidebar_menu::entry;
use super::windows::{Destination, Moved};
use crate::i18n::trf;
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

    /// The bots whose rows show, from the top.
    fn shown_bots(&self, cx: &App) -> Vec<String> {
        let mut keys = self.bot_keys();
        let query = self.bot_query(cx);
        if query.is_empty() {
            keys.retain(|key| !self.filtered_out(key, cx));
        }
        let (rows, _) = self.bots.layout.arrange(&keys);
        rows.into_iter()
            .filter_map(|row| match row {
                FolderRow::Entry(key, _) if self.bots.list.iter().any(|b| b.folder == key) => {
                    Some(key)
                }
                _ => None,
            })
            .collect()
    }

    /// A click on the row of a bot: with Ctrl it is picked or let go, with Shift all from the last one to it are
    /// picked, and otherwise the bot opens.
    pub(super) fn click_bot(
        &mut self,
        folder: &str,
        held: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if held.secondary(cx) {
            if !self.bots.selected.remove(folder) {
                self.bots.selected.insert(folder.to_owned());
            }
            self.bots.anchor = Some(folder.to_owned());
        } else if held.shift {
            let shown = self.shown_bots(cx);
            let at = |key: &str| shown.iter().position(|k| k == key);
            let from = self.bots.anchor.as_deref().and_then(at);
            if let (Some(from), Some(to)) = (from, at(folder)) {
                let range = from.min(to)..=from.max(to);
                self.bots.selected = shown[range].iter().cloned().collect();
            } else {
                self.bots.selected = [folder.to_owned()].into();
                self.bots.anchor = Some(folder.to_owned());
            }
        } else {
            self.bots.selected.clear();
            self.bots.anchor = Some(folder.to_owned());
            self.open_bot_row(folder, window, cx);
        }
        cx.notify();
    }

    /// Whether the menu of the row of `folder` is that of the picked bots. A right click on another lets them go.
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

    /// What a right click on one of several picked bots offers.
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
        let folders: Vec<String> = picked.iter().map(|bot| bot.folder.clone()).collect();
        let homes: Vec<PathBuf> = picked.iter().map(|bot| bot.home.clone()).collect();
        let settings = |wanted: fn(&BotSettings) -> bool| -> Vec<String> {
            let of = picked.iter().filter(|bot| wanted(&bot.settings));
            of.map(|bot| bot.folder.clone()).collect()
        };
        let pausable = settings(|s| !s.paused);
        let resumable = settings(|s| s.paused);
        let unmuted = settings(|s| !s.muted);
        let open = |home: &PathBuf| {
            let mut all = this.workspaces.iter();
            all.any(|w| w.path.as_ref() == Some(home) && !w.tabs.is_empty())
        };
        let unread: Vec<PathBuf> = homes
            .iter()
            .filter(|home| this.is_unread(home))
            .cloned()
            .collect();
        let (marks_unread, marked) = if unread.is_empty() {
            (
                true,
                homes.iter().filter(|home| open(home)).cloned().collect(),
            )
        } else {
            (false, unread)
        };
        let destinations = this.destinations(cx);
        let popped = homes.iter().all(|home| this.elsewhere(home, cx).is_some());
        let choices = this.folder_choices(&folders);
        let count = folders.len();

        let mut menu = menu.label(trf("{} selected", &[&count.to_string()]));
        if !popped {
            let moved = Moved::Workspaces(homes.iter().cloned().map(Some).collect());
            let new = moved.clone();
            let label = counted(
                "Open {} Bot in New Window",
                "Open {} Bots in New Window",
                count,
            );
            menu = menu.item(item(workbench, label, move |this, _, cx| {
                this.bots.selected.clear();
                this.move_to_window(new.clone(), Destination::New, cx);
            }));
            menu = Self::destination_entries(workbench, moved, destinations, menu, window, cx);
        }
        menu = Self::move_to_folder_menu(workbench, folders.clone(), choices, menu, window, cx);
        if !pausable.is_empty() {
            let label = counted("Pause {} Bot", "Pause {} Bots", pausable.len());
            menu = menu.item(set(workbench, label, pausable, |s| s.paused = true));
        }
        if !resumable.is_empty() {
            let label = counted("Resume {} Bot", "Resume {} Bots", resumable.len());
            menu = menu.item(set(workbench, label, resumable, |s| s.paused = false));
        }
        let read = if marks_unread {
            trf("Mark {} Unread", &[&marked.len().to_string()])
        } else {
            trf("Mark {} Read", &[&marked.len().to_string()])
        };
        let none = marked.is_empty();
        let read = item(workbench, read, move |this, _, cx| {
            this.bots.selected.clear();
            for home in &marked {
                this.mark_unread(home, marks_unread, cx);
            }
        });
        menu = menu.separator().item(read.disabled(none));
        menu = if unmuted.is_empty() {
            let label = trf("Unmute Notifications for {}", &[&count.to_string()]);
            menu.item(set(workbench, label, folders, |s| s.muted = false))
        } else {
            let label = trf("Mute Notifications for {}", &[&unmuted.len().to_string()]);
            menu.item(set(workbench, label, unmuted, |s| s.muted = true))
        };
        menu.item(entry(workbench, "Clear selection", |this, _, cx| {
            this.bots.selected.clear();
            cx.notify();
        }))
        .separator()
        .item(item(
            workbench,
            counted("Delete {} Bot…", "Delete {} Bots…", count),
            Self::ask_bots_deletion,
        ))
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
