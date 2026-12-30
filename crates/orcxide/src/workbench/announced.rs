// When a notification is taken back follows Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/main/ipc/notifications/notifications.ts
//   src/main/notifications/announced-notification-registry.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The notifications that are on the desktop, to be closed once what they say was seen or answered.

use std::process::Command;
use std::sync::{Arc, Mutex, PoisonError};

use super::attention::run;
use super::{Id, Workbench};
use crate::status::Status;

/// As many as Orca keeps the handles of.
const KEPT: usize = 256;

/// What is known of one notification; its number is told by the program that shows it, a moment later.
#[derive(Default)]
struct Shown {
    number: Option<u32>,
    retired: bool,
}

/// The number of one notification, to close it by.
#[derive(Clone)]
pub(super) struct Handle {
    shown: Arc<Mutex<Shown>>,
    close: Arc<[String]>,
}

impl Handle {
    fn close(close: &[String], number: u32) {
        if let Some((program, arguments)) = close.split_first() {
            let mut command = Command::new(program);
            command.args(arguments).arg(number.to_string());
            run(command);
        }
    }

    /// The notification is on the desktop under `number`.
    pub(super) fn numbered(&self, number: u32) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        shown.number = Some(number);
        if shown.retired {
            Self::close(&self.close, number);
        }
    }

    fn retire(&self) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        if !std::mem::replace(&mut shown.retired, true)
            && let Some(number) = shown.number
        {
            Self::close(&self.close, number);
        }
    }
}

struct Announcement {
    tab: Id,
    handle: Handle,
    /// Whether it says that something waits to be looked at.
    unread: bool,
    /// Whether the tab was in front of the user when it was last looked at here.
    seen: bool,
}

#[derive(Default)]
pub(super) struct Announced {
    of_tabs: Vec<Announcement>,
    /// Those of the questions of the bots, by the number of the item.
    of_items: Vec<(u64, Handle)>,
}

impl Announced {
    /// Close what was told of the items that no longer wait, as `waits` says.
    pub(super) fn retire_items(&mut self, waits: impl Fn(u64) -> bool) {
        self.of_items.retain(|(number, handle)| {
            let waits = waits(*number);
            if !waits {
                handle.retire();
            }
            waits
        });
    }

    /// Keep what is told of the item `number`, in place of what was told of it before.
    pub(super) fn of_item(&mut self, number: u64, handle: Handle) {
        self.retire_items(|other| other != number);
        self.of_items.push((number, handle));
    }
}

impl Workbench {
    /// Keep the notification of the tab `tab`, to close it later; what is shown names its number to the handle.
    pub(super) fn announce(&mut self, tab: Id, looking: bool) -> Handle {
        let handle = self.handle();
        let found = self.tab_state(tab, looking);
        self.attention.announced.of_tabs.push(Announcement {
            tab,
            handle: handle.clone(),
            unread: found.is_some_and(|found| found.unread),
            seen: found.is_some_and(|found| found.seen),
        });
        if self.attention.announced.of_tabs.len() > KEPT {
            self.attention.announced.of_tabs.remove(0).handle.retire();
        }
        handle
    }

    /// The handle of a notification that is about to be shown.
    pub(super) fn handle(&self) -> Handle {
        Handle {
            shown: Arc::default(),
            close: self.programs.close.clone().into(),
        }
    }

    /// Close what was told of a tab that the user has come to, has read, has answered or has closed.
    pub(super) fn retire_announced(&mut self, looking: bool) {
        let mut kept = std::mem::take(&mut self.attention.announced.of_tabs);
        kept.retain_mut(|told| {
            let done = self.tab_state(told.tab, looking).is_none_or(|found| {
                let came = found.seen && !told.seen;
                told.seen = found.seen;
                came || found.answered || told.unread && !found.unread
            });
            if done {
                told.handle.retire();
            }
            !done
        });
        self.attention.announced.of_tabs = kept;
    }

    fn tab_state(&self, id: Id, looking: bool) -> Option<TabState> {
        self.workspaces.iter().enumerate().find_map(|(at, w)| {
            let index = w.tabs.iter().position(|tab| tab.id == id)?;
            let tab = &w.tabs[index];
            Some(TabState {
                seen: looking && self.on_screen(at, index),
                unread: tab.unread,
                answered: tab.status == Some(Status::Working),
            })
        })
    }
}

#[derive(Clone, Copy)]
struct TabState {
    seen: bool,
    unread: bool,
    answered: bool,
}
