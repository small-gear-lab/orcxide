// The menu of a chat of a bot and what deleting one asks follow Orca (https://github.com/stablyai/orca), commit
// f1b33602821c:
//   src/renderer/src/components/bots/BotChatRowMenu.tsx
//   src/renderer/src/lib/agent-session/chat-deletion/orca-chat-delete.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a right click on a chat of a bot offers: to open it, to name it and to delete it from the list.

use std::fs;

use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::*;
use std::path::PathBuf;

use orcxide_core::{ChatNotes, Session, session_cache, sessions_where};

use super::Workbench;
use super::bot_page::chat_title;
use super::confirm::{Choice, Confirmation, Line, listed};
use super::sidebar::Question;
use super::sidebar_menu::entry;
use crate::cli::handover::Why;
use crate::i18n::{tr, trf};
use crate::status::session_file;

pub(super) const DELETED: &str = "It is deleted: the chats of {} and the session history no longer list it, and it can’t be brought back. What the agent recorded stays on this computer.";

impl Workbench {
    /// The row of a chat with its menu; one that has said nothing has no record to name or delete. As in Orca, the
    /// Home Chat in use is not offered for deletion.
    pub(super) fn with_chat_menu(
        row: Stateful<Div>,
        id: Option<String>,
        tab: Option<usize>,
        home: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(id) = id else {
            return row.into_any_element();
        };
        let workbench = cx.weak_entity();
        row.context_menu(move |menu, _, _| {
            let opened = id.clone();
            let open = entry(&workbench, "Open", move |this, window, cx| {
                this.open_bot_chat(&opened, tab, window, cx);
            });
            let named = id.clone();
            let rename = entry(&workbench, "Rename", move |this, window, cx| {
                this.ask_chat_name(&named, window, cx);
            });
            let gone = id.clone();
            let delete = entry(&workbench, "Delete chat", move |this, window, cx| {
                this.ask_chat_deletion(&gone, window, cx);
            });
            let menu = menu.item(open).item(rename);
            if home {
                return menu;
            }
            menu.separator().item(delete)
        })
        .into_any_element()
    }

    /// The record of the chat of the shown bot with this id.
    fn chat_found(&self, id: &str) -> Option<(Option<String>, Session)> {
        let (_, page) = self.page_here()?;
        let chats = page.chats.as_ref()?;
        chats.iter().find(|(_, session)| session.id == id).cloned()
    }

    /// The tab in which the chat runs.
    /// Whether a tab of any workspace shows the chat `id`.
    pub(super) fn tab_of_chat(&self, id: &str) -> bool {
        let mut tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        tabs.any(|tab| {
            let file = tab.status_file.as_deref();
            let said = file.and_then(|f| fs::read_to_string(session_file(f)).ok());
            said.is_some_and(|said| said.trim() == id)
        })
    }

    fn chat_tab(&self, id: &str) -> Option<usize> {
        self.workspace().tabs.iter().position(|tab| {
            let file = tab.status_file.as_deref();
            let said = file.and_then(|f| fs::read_to_string(session_file(f)).ok());
            said.is_some_and(|said| said.trim() == id)
        })
    }

    fn open_bot_chat(
        &mut self,
        id: &str,
        tab: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab) = tab {
            self.show_tab(tab, window, cx);
        } else if let Some((account, session)) = self.chat_found(id) {
            self.resume_session(account.as_deref(), &session, window, cx);
        }
    }

    /// Show the chat `session` of the bot whose home is `home`: its tab when it has one, else it is continued.
    pub(super) fn show_bot_chat(
        &mut self,
        home: PathBuf,
        session: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_holder(&home, window, cx);
        if let Some(tab) = self.chat_tab(session) {
            self.show_tab(tab, window, cx);
            return;
        }
        let places = self.session_places();
        let wanted = session.to_owned();
        let reading = cx.background_spawn(async move {
            places.into_iter().find_map(|(account, roots)| {
                let found = sessions_where(&roots, 1, session_cache().as_deref(), |s| {
                    s.id == wanted && s.directory.as_deref() == Some(home.as_path())
                });
                found.into_iter().next().map(|session| (account, session))
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let found = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some((account, session)) = found {
                    this.resume_session(account.as_deref(), &session, window, cx);
                }
                this.read_bot_page(cx);
            });
        })
        .detach();
    }

    fn ask_chat_name(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let Some((_, session)) = self.chat_found(id) else {
            return;
        };
        if !self.prefs.confirmations.chats {
            self.delete_chat(id, window, cx);
            return;
        }
        let notes = ChatNotes::read(&bot.home).unwrap_or_default();
        let name = chat_title(Some(&session), &notes, &bot.home);
        self.ask(Question::RenameChat(id.to_owned()), tr("Name"), window, cx);
        if let Some(field) = &self.sidebar.field {
            field
                .input
                .update(cx, |input, cx| input.set_value(name, window, cx));
        }
    }

    /// Take the name that the dialog of a chat says.
    pub(super) fn rename_chat(
        &mut self,
        id: &str,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(home) = self.bot_here().map(|bot| bot.home.clone()) else {
            self.close_field(window, cx);
            return;
        };
        match ChatNotes::rename(&home, id, name) {
            Ok(()) => {
                // Its tab goes by the same name.
                if let Some(at) = self.chat_tab(id) {
                    let name = name.trim();
                    self.workspace_mut().tabs[at].custom_title =
                        (!name.is_empty()).then(|| name.to_owned());
                }
                self.close_field(window, cx);
                self.read_bot_page(cx);
            }
            Err(error) => {
                if let Some(field) = &mut self.sidebar.field {
                    field.error = Some(format!("chats.toml: {error}").into());
                }
            }
        }
        cx.notify();
    }

    /// Whether a group room still talks in the chat `id`, which is then not deleted; says so.
    pub(super) fn kept_for_a_room(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let kept = self.bots.groups.iter().any(|group| group.uses_session(id));
        if kept {
            self.sidebar
                .report(tr("A group room’s chat can’t be deleted").to_owned());
            cx.notify();
        }
        kept
    }

    /// Ask before a chat is deleted: what goes, what stays and what would be stopped.
    fn ask_chat_deletion(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.kept_for_a_room(id, cx) {
            return;
        }
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let Some((_, session)) = self.chat_found(id) else {
            return;
        };
        let notes = ChatNotes::read(&bot.home).unwrap_or_default();
        let mut lines = vec![
            Line::Heading(chat_title(Some(&session), &notes, &bot.home)),
            Line::Text(trf(DELETED, &[&bot.name])),
        ];
        let panes = self
            .chat_tab(id)
            .map_or_default(|at| self.workspace().tabs[at].layout.panes());
        lines.extend(listed(
            "Running programs that will be stopped: {}",
            &self.running_in(&panes, cx),
        ));
        let id = id.to_owned();
        let delete = Choice::new("delete-chat", "Delete", true, move |this, window, cx| {
            this.delete_chat(&id, window, cx);
        });
        let ticket = self.next_id();
        let title = tr("Delete this chat?").to_owned();
        let confirmation = Confirmation::new(title, lines, vec![delete], ticket, cx)
            .skippable("confirmations.chats");
        self.ask_confirmation(confirmation, window, cx);
    }

    pub(super) fn delete_chat(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let tab = self.chat_tab(id).map(|at| &self.workspace().tabs[at]);
        let file = tab.and_then(|tab| tab.status_file.clone());
        let panes = tab.map_or_default(|tab| tab.layout.panes());
        // Its name goes with it, and the notice says it.
        self.hand_over_runs(&bot, Some(id), file.as_deref(), Why::Deleted);
        let removed = ChatNotes::delete(&bot.home, id);
        match removed {
            Ok(()) => {
                self.close_panes(&panes, window, cx);
                self.read_bot_page(cx);
            }
            Err(error) => {
                if let Some(page) = self.page_mut() {
                    page.problem = Some(format!("chats.toml: {error}"));
                }
            }
        }
        cx.notify();
    }
}
