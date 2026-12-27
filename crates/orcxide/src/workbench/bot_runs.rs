// Which chats of a bot hand their orchestration Runs to its Home Chat follows Orca
// (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/main/bots/chats/bot-chat-replacement.ts
//   src/main/bots/runs/bot-side-chat-handover.ts
//   src/main/native-chat/chat-deletion/orca-chat-delete.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The Runs of a chat of a bot that will not read for them again go to the bot's Home Chat: here when that happens,
//! and when the Home Chat has its terminal.

use std::fs;
use std::path::Path;

use gpui_kit::App;
use orcxide_core::{Bot, ChatNotes, HomeChat};

use super::Workbench;
use super::bot_items::To;
use crate::automations::{Outcome, Store};
use crate::backend::Backend;
use crate::cli::handover::{self, Left, Why};
use crate::layout::Id;
use crate::status::session_file;

impl Workbench {
    /// The orchestration state and the daemon whose terminals it names. Without a daemon no command knows one.
    fn orchestration(&self) -> Option<(&Store, &str)> {
        match (&self.backend, &self.bots.automations) {
            (Backend::Daemon(client), Some(store)) => Some((store, &client.since)),
            _ => None,
        }
    }

    /// The chat of `bot` with the conversation `session`, in the terminal that reports in `status_file`, will not
    /// read for its Runs again.
    pub(super) fn hand_over_runs(
        &mut self,
        bot: &Bot,
        session: Option<&str>,
        status_file: Option<&Path>,
        why: Why,
    ) {
        let Some((store, daemon)) = self.orchestration() else {
            return;
        };
        let notes = ChatNotes::read(&bot.home).unwrap_or_default();
        let title = session.and_then(|id| notes.name(id));
        let left = Left {
            session,
            status_file,
            title,
        };
        if let Err(error) = handover::hand_over_chat(store, daemon, &bot.home, left, why) {
            self.sidebar.report(error);
        }
    }

    /// The pane `id` is about to be closed for good, not to sleep or to come back with the window. A side chat of a
    /// bot that is closed leaves its open Runs to the Home Chat, which keeps its own.
    pub(super) fn hand_over_closed(&mut self, id: Id) {
        let found = self.workspaces.iter().find_map(|w| {
            let mut tabs = w.tabs.iter();
            let tab = tabs.find(|tab| tab.layout.panes().contains(&id))?;
            let alone = tab.layout.panes().len() == 1;
            let of_tab = tab.status_file.clone().filter(|_| alone);
            Some((w.path.clone()?, of_tab))
        });
        let Some((path, of_tab)) = found else {
            return;
        };
        let of_pane = self
            .panes
            .get(&id)
            .and_then(|pane| pane.status_file.clone());
        let Some(status_file) = of_pane.or(of_tab) else {
            return;
        };
        let status_file = status_file.as_path();
        let Some(bot) = self.bots.shown().and_then(|bots| bots.of_home(&path)) else {
            return;
        };
        let session = fs::read_to_string(session_file(status_file))
            .ok()
            .map(|said| said.trim().to_owned())
            .filter(|said| !said.is_empty());
        let home = HomeChat::read(&bot.home);
        let is_home = home.is_some_and(|home| {
            home.tab.as_deref() == Some(status_file) || session.is_some() && home.session == session
        });
        // The chat goes on where it is open a second time.
        let open_elsewhere = session.as_ref().is_some_and(|session| {
            self.panes.iter().any(|(&other, pane)| {
                other != id
                    && pane.status_file.as_deref().is_some_and(|file| {
                        fs::read_to_string(session_file(file))
                            .is_ok_and(|said| said.trim() == session)
                    })
            })
        });
        if is_home || open_elsewhere || self.of_an_automation(id) {
            return;
        }
        self.hand_over_runs(&bot, session.as_deref(), Some(status_file), Why::Closed);
    }

    /// Whether the pane is that of a run of an automation, which is no side chat.
    fn of_an_automation(&self, id: Id) -> bool {
        let Some((store, daemon)) = self.orchestration() else {
            return false;
        };
        let Some(session) = self.panes.get(&id).and_then(|pane| pane.session) else {
            return false;
        };
        store.history().is_ok_and(|history| {
            history.runs.values().flatten().any(|run| {
                run.daemon.as_deref() == Some(daemon)
                    && matches!(run.outcome, Outcome::Started(terminal) if terminal == session)
            })
        })
    }

    /// Give what waits for a Home Chat to the terminal that it has now.
    pub(super) fn follow_runs(&mut self, cx: &App) {
        let Some((store, daemon)) = self.orchestration() else {
            return;
        };
        let Some(bots) = self.bots.shown() else {
            return;
        };
        let mut failed = None;
        for home in handover::waiting_homes(store) {
            let Some(bot) = bots.of_home(Path::new(&home)) else {
                if !self.is_secondary() {
                    failed = handover::drop_waiting(store, &home).err().or(failed);
                }
                continue;
            };
            // A chat whose agent has ended is continued first, by what it is told.
            if matches!(self.home_chat_of(&bot, cx), To::Gone) {
                continue;
            }
            let Some(file) = Self::home_of(&bot).and_then(|chat| chat.tab) else {
                continue;
            };
            let session = self
                .panes
                .values()
                .find(|pane| pane.status_file.as_ref() == Some(&file))
                .and_then(|pane| pane.session);
            if let Some(session) = session {
                let handle = format!("term_{session}");
                failed = handover::take(store, daemon, &home, &handle, &file)
                    .err()
                    .or(failed);
            }
        }
        if let Some(error) = failed {
            self.sidebar.report(error);
        }
    }
}
