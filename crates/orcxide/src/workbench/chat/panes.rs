// Which pane of a tab is shown as a chat, what turns one on and off, and several chats at once follow Orca
// (https://github.com/stablyai/orca), commit 7873f6ff7:
//   src/renderer/src/components/terminal-pane/chat/use-terminal-pane-chat-state.ts
//   src/renderer/src/components/terminal-pane/chat/use-terminal-pane-chat-projection.ts
//   src/renderer/src/components/terminal-pane/chat/TerminalPaneNativeChatPortal.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A tab is in chat view while one of its panes has a chat, which covers that pane alone. The chat that is in front,
//! which the keys and the actions are for, is `chat`; those of the other tabs wait in `beside`.

use crate::saved::Draft;
use std::collections::HashSet;
use std::path::PathBuf;

use gpui_kit::*;

use super::Chat;
use crate::groups::Item;
use crate::i18n::tr;
use crate::workbench::{Id, Overlay, Tab, Workbench};

/// What a pane can show as a chat.
pub(in crate::workbench) struct OfPane {
    /// `claude` or `codex`, and the account.
    pub(super) agent: String,
    pub(super) status_file: PathBuf,
    /// The agent was typed into the shell, rather than started from the list.
    pub(super) typed: bool,
}

/// Whether a chat can show the conversation of `agent`. Of the agents of a host only those of Claude Code and Codex
/// are fetched from it, as Orca reads the others on its own machine only.
pub(in crate::workbench) fn shows_as_chat(agent: &str, on_host: bool) -> bool {
    let kind = orcxide_core::chat_transcript(agent);
    kind.is_some_and(|kind| !on_host || matches!(kind, "claude" | "codex"))
}

impl Workbench {
    fn chats(&self) -> impl Iterator<Item = &Chat> {
        self.chat.iter().chain(&self.care.beside)
    }

    pub(in crate::workbench) fn chat_in(&self, pane: Id) -> Option<&Chat> {
        self.chats().find(|chat| chat.pane == pane)
    }

    pub(in crate::workbench) fn chat_mut(&mut self, pane: Id) -> Option<&mut Chat> {
        let chats = self.chat.iter_mut().chain(&mut self.care.beside);
        chats.into_iter().find(|chat| chat.pane == pane)
    }

    /// The pane of the tab that is shown as a chat.
    pub(in crate::workbench) fn chat_pane_of(&self, tab: &Tab) -> Option<Id> {
        let panes = tab.layout.panes();
        self.chats()
            .map(|chat| chat.pane)
            .find(|pane| panes.contains(pane))
    }

    /// Do `act` with the chat of `pane` in the place of the one in front.
    pub(in crate::workbench) fn with_chat<T>(
        &mut self,
        pane: Id,
        act: impl FnOnce(&mut Self) -> T,
    ) -> Option<T> {
        if self.chat.as_ref().is_some_and(|chat| chat.pane == pane) {
            return Some(act(self));
        }
        let at = self.care.beside.iter().position(|chat| chat.pane == pane)?;
        let front = self.chat.take();
        self.chat = Some(self.care.beside.remove(at));
        let done = act(self);
        self.care.beside.extend(self.chat.take());
        self.chat = front;
        Some(done)
    }

    /// Make the chat of `pane` the one in front.
    pub(super) fn bring_chat(&mut self, pane: Id) {
        if let Some(at) = self.care.beside.iter().position(|chat| chat.pane == pane) {
            let found = self.care.beside.remove(at);
            self.care.beside.extend(self.chat.replace(found));
        }
    }

    /// Keep the chat in front among those of other tabs, so that another one can take its place.
    pub(in crate::workbench) fn park_chat(&mut self) {
        self.care.beside.extend(self.chat.take());
    }

    /// Show the tab in front as it was left: as a chat when one of its panes has one, else as its terminals.
    pub(in crate::workbench) fn settle_chat(&mut self) {
        if !matches!(self.overlay, None | Some(Overlay::Chat)) {
            return;
        }
        if let Some(pane) = self.tab().and_then(|tab| self.chat_pane_of(tab)) {
            self.bring_chat(pane);
            self.overlay = Some(Overlay::Chat);
        } else {
            self.overlay = None;
        }
    }

    /// Whether the chat of `pane` is on the screen: in front, or in another group.
    pub(super) fn chat_shown(&self, pane: Id) -> bool {
        let tabs = &self.workspace().tabs;
        let Some(tab) = tabs.iter().find(|tab| tab.layout.panes().contains(&pane)) else {
            return false;
        };
        let front = self.tab().is_some_and(|front| front.id == tab.id);
        front && self.overlay == Some(Overlay::Chat)
            || self.split_shown()
                && self
                    .workspace()
                    .groups
                    .iter()
                    .any(|group| group.shown == Some(Item::Terminal(tab.id)))
    }

    pub(in crate::workbench) fn shown_chats(&self) -> Vec<Id> {
        let panes = self.chats().map(|chat| chat.pane);
        panes.filter(|&pane| self.chat_shown(pane)).collect()
    }

    /// Forget the chat of `pane`, but not what was not sent from its field.
    pub(in crate::workbench) fn close_chat_of(&mut self, pane: Id, cx: &App) {
        let chat = if self.chat.as_ref().is_some_and(|chat| chat.pane == pane) {
            self.chat.take()
        } else {
            let at = self.care.beside.iter().position(|chat| chat.pane == pane);
            at.map(|at| self.care.beside.remove(at))
        };
        let Some(chat) = chat else {
            return;
        };
        let draft = Draft {
            text: chat.composer.input.read(cx).value().to_string(),
            attached: chat.composer.attached.clone(),
        };
        if draft.text.trim().is_empty() && draft.attached.is_empty() {
            self.sidebar.drafts.remove(&chat.pane);
        } else {
            self.sidebar.drafts.insert(chat.pane, draft);
        }
    }

    /// Drop the chats whose pane is gone or whose typed agent left, and all but one of a tab that a chat was
    /// dragged into.
    pub(in crate::workbench) fn prune_chats(&mut self, cx: &App) {
        let left = |chat: &Chat| {
            let Some(pane) = self.panes.get(&chat.pane) else {
                return true;
            };
            chat.typed && pane.recognised != Some(chat.kind())
        };
        let mut gone: Vec<Id> = self.chats().filter(|&c| left(c)).map(|c| c.pane).collect();
        let mut taken = HashSet::new();
        for tab in self.workspaces.iter().flat_map(|w| &w.tabs) {
            // The agent of the tab keeps its chat before one that came along.
            let agent = self.agent_pane(tab);
            let mut of_tab: Vec<Id> = tab.layout.panes();
            of_tab.retain(|&id| self.chat_in(id).is_some() && !gone.contains(&id));
            of_tab.sort_by_key(|&id| Some(id) != agent);
            gone.extend(of_tab.into_iter().filter(|_| !taken.insert(tab.id)));
        }
        for pane in gone {
            self.close_chat_of(pane, cx);
        }
    }

    /// What the pane of the tab can show as a chat: the agent of the tab in its own pane, or an agent that was typed
    /// into the shell of any pane.
    pub(in crate::workbench) fn pane_chat_agent(&self, tab: &Tab, pane: Id) -> Option<OfPane> {
        if self.agent_pane(tab) == Some(pane)
            && Self::can_chat(tab)
            && let (Some(agent), Some(status_file)) = (Self::chat_agent(tab), &tab.status_file)
        {
            return Some(OfPane {
                agent,
                status_file: status_file.clone(),
                typed: false,
            });
        }
        let held = self.panes.get(&pane)?;
        let agent = held
            .recognised
            .filter(|agent| shows_as_chat(agent, false))?;
        Some(OfPane {
            agent: agent.to_owned(),
            status_file: held.status_file.clone()?,
            typed: true,
        })
    }

    /// Switch between chat view and terminal, as the shortcut does: a tab in chat view goes back to its terminals,
    /// else the pane that has the keys is shown as a chat.
    pub(in crate::workbench) fn toggle_chat(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = self.overlay == Some(Overlay::Chat);
        if shown && self.tab().and_then(|t| self.chat_pane_of(t)).is_some() {
            self.leave_chat(window, cx);
        } else if let Some(pane) = self.active_pane() {
            self.show_chat_of(pane, window, cx);
        } else {
            self.no_agent_to_chat(cx);
        }
    }

    /// What the button and the menu of a pane do: show its chat, moving it there from another pane of the tab, or
    /// show the terminal again.
    pub(in crate::workbench) fn toggle_chat_of(
        &mut self,
        pane: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = self.overlay == Some(Overlay::Chat);
        if shown && self.tab().and_then(|t| self.chat_pane_of(t)) == Some(pane) {
            self.leave_chat(window, cx);
        } else {
            self.show_chat_of(pane, window, cx);
        }
    }

    /// Show the terminals of the tab in front again.
    pub(in crate::workbench) fn leave_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.overlay != Some(Overlay::Chat) {
            return;
        }
        if let Some(pane) = self.tab().and_then(|tab| self.chat_pane_of(tab)) {
            self.close_chat_of(pane, cx);
            // The keys go to the terminal that the chat was of.
            if let Some(tab) = self.tab_mut() {
                tab.active = pane;
            }
        }
        self.overlay = None;
        self.focus_active(window, cx);
    }

    fn no_agent_to_chat(&mut self, cx: &mut Context<Self>) {
        self.sidebar
            .report(tr("there is no agent in this tab").to_owned());
        cx.notify();
    }

    /// Show the pane of the tab in front as a chat.
    pub(in crate::workbench) fn show_chat_of(
        &mut self,
        pane: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tab().filter(|t| t.layout.panes().contains(&pane)) else {
            return;
        };
        let shown = self.chat_pane_of(tab);
        if shown != Some(pane) {
            let Some(of) = self.pane_chat_agent(tab, pane) else {
                // Where another pane has an agent, a shell beside it is left as it is.
                let panes = tab.layout.panes();
                if !panes
                    .into_iter()
                    .any(|p| self.pane_chat_agent(tab, p).is_some())
                {
                    self.no_agent_to_chat(cx);
                }
                return;
            };
            if let Some(other) = shown {
                self.close_chat_of(other, cx);
            }
            self.park_chat();
            self.open_chat(pane, of, window, cx);
        }
        if let Some(tab) = self.tab_mut() {
            tab.active = pane;
            tab.zoomed = tab.zoomed && tab.layout.panes().len() > 1;
        }
        self.overlay = Some(Overlay::Chat);
        self.cleanup = None;
        self.bring_chat(pane);
        self.focus_active(window, cx);
        self.read_chat(window, cx);
        self.with_chat(pane, |this| this.read_question(window, cx));
    }

    /// Show the pane of a tab that was brought back as a chat again, when its agent is still or again there.
    pub(in crate::workbench) fn restore_chat(
        &mut self,
        tab: Id,
        pane: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let found = tabs
            .find(|t| t.id == tab)
            .and_then(|tab| self.pane_chat_agent(tab, pane));
        if let Some(of) = found {
            self.park_chat();
            self.open_chat(pane, of, window, cx);
            self.park_chat();
        }
    }

    /// Have the boxes of the chats check their spelling, or not, as the setting says.
    pub(in crate::workbench) fn check_spelling(&self, cx: &mut Context<Self>) {
        let on = self.prefs.chat.composer_spellcheck;
        for chat in self.chat.iter().chain(&self.care.beside) {
            chat.composer.check_spelling(on, cx);
        }
    }

    /// Read the conversations anew, after a setting that changes how they are shown.
    pub(in crate::workbench) fn read_chats_again(&mut self) {
        let chats = self.chat.iter_mut().chain(&mut self.care.beside);
        chats.for_each(|chat| chat.read = None);
    }

    /// A press in the chat of `pane` gives that pane the keys.
    pub(super) fn chat_pressed(&mut self, pane: Id, cx: &mut Context<Self>) {
        self.bring_chat(pane);
        if let Some(tab) = self.tab_mut()
            && tab.layout.panes().contains(&pane)
            && tab.active != pane
        {
            tab.active = pane;
            self.remember();
            cx.notify();
        }
    }
}
