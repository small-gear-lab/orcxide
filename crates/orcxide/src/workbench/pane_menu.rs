// What is done with one pane follows Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/terminal-pane/context-menu/use-terminal-pane-context-menu.ts
//   src/renderer/src/components/terminal-pane/clipboard/terminal-pane-menu-copy-actions.ts
//   src/renderer/src/lib/pane-manager/pane-layout/pane-tree-equalization.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the menu of a pane and its shortcuts ask of the window: equal sizes, a title and the id of a conversation.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::*;
use orcxide_protocol::SessionId;

use super::tabs::Named;
use super::{ClearPaneTitle, CopySessionId, EqualizePanes, SetPaneTitle, Workbench};
use crate::i18n::tr;
use crate::layout::{Id, Node};
use crate::saved::SavedTab;
use crate::status::session_file;
use crate::terminal_view::{Asked, Conversation, Facts, Known};

impl Workbench {
    /// What the menu of the pane `id` is told about it.
    pub(super) fn pane_facts(workbench: WeakEntity<Self>, id: Id) -> Known {
        Rc::new(move |cx| {
            let Some(this) = workbench.upgrade() else {
                return Facts::default();
            };
            let this = this.read(cx);
            let tabs = this.workspaces.iter().flat_map(|w| &w.tabs);
            Facts {
                beside_others: tabs
                    .clone()
                    .map(|tab| tab.layout.panes())
                    .any(|panes| panes.len() > 1 && panes.contains(&id)),
                titled: this.panes.get(&id).is_some_and(|p| p.title.is_some()),
                expanded: tabs.clone().any(|tab| tab.zoomed && tab.active == id),
                conversation: Conversation {
                    session: this.conversation_of(id).is_some(),
                    agent: tabs
                        .clone()
                        .any(|tab| tab.agent.is_some() && this.agent_pane(tab) == Some(id)),
                    chat: tabs.clone().any(|tab| {
                        tab.layout.panes().contains(&id) && this.pane_chat_agent(tab, id).is_some()
                    }),
                },
            }
        })
    }

    pub(super) fn pane_asked(
        &mut self,
        id: Id,
        asked: Asked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match asked {
            Asked::Equalize => self.equalize_panes(id, window, cx),
            Asked::SetTitle => {
                let title = self.panes.get(&id).and_then(|pane| pane.title.clone());
                self.type_name(Named::Pane(id), title.unwrap_or_default(), window, cx);
            }
            Asked::ClearTitle => self.title_pane(id, None, cx),
            Asked::CopySessionId => self.copy_conversation_id(id, cx),
            Asked::HandOff => self.hand_off_pane(id, window, cx),
            Asked::Fork => {
                self.make_active(id, window, cx);
                self.ask_fork(id, window, cx);
            }
            Asked::Expand => self.expand_pane(id, window, cx),
            Asked::CopyTerminalId => self.copy_terminal_id(id, cx),
            Asked::CopyPaneId => self.copy_pane_id(id, cx),
            Asked::CopyContext => self.copy_pane_context(id, cx),
            Asked::Chat => {
                self.make_active(id, window, cx);
                self.show_chat_of(id, window, cx);
            }
        }
    }

    /// Make the pane `id` the one of its tab that has the keys.
    fn make_active(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = &mut self.workspace_mut().tabs;
        if let Some(tab) = tabs.iter_mut().find(|tab| tab.layout.panes().contains(&id)) {
            tab.active = id;
        }
        self.focus_active(window, cx);
    }

    /// Show the pane `id` over its whole tab, or beside the others again.
    fn expand_pane(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = &mut self.workspace_mut().tabs;
        if let Some(tab) = tabs.iter_mut().find(|tab| tab.layout.panes().contains(&id)) {
            tab.zoomed = !(tab.zoomed && tab.active == id);
            tab.active = id;
        }
        self.focus_active(window, cx);
    }

    /// The handle of the terminal, which the command line takes.
    pub(super) fn copy_terminal_id(&mut self, id: Id, cx: &mut Context<Self>) {
        // Without a daemon the command line knows no terminals.
        let session = self.panes.get(&id).and_then(|pane| pane.session);
        self.copy_session_id(session, cx);
    }

    /// Copy the handle of the terminal of `session`, by which the command line names it.
    pub(super) fn copy_session_id(&mut self, session: Option<SessionId>, cx: &mut Context<Self>) {
        let said = session.map_or("Unable to copy terminal ID", |session| {
            let handle = format!("term_{session}");
            cx.write_to_clipboard(ClipboardItem::new_string(handle));
            "Terminal ID copied"
        });
        self.sidebar.report(tr(said).to_owned());
        cx.notify();
    }

    fn copy_pane_id(&mut self, id: Id, cx: &mut Context<Self>) {
        let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
        let tab = tabs
            .clone()
            .find(|tab| tab.layout.panes().contains(&id))
            .map(|tab| tab.id);
        if let Some(tab) = tab {
            cx.write_to_clipboard(ClipboardItem::new_string(format!("{tab}:{id}")));
            self.sidebar.report(tr("Pane ID copied").to_owned());
            cx.notify();
        }
    }

    /// Give the pane `id` a title of its own, or take it away.
    pub(super) fn title_pane(&mut self, id: Id, title: Option<String>, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.title = title;
            self.remember();
            cx.notify();
        }
    }

    /// Give the panes of the tab that holds the pane `id`, in the workspace at `at`, equal shares.
    pub(super) fn equalize_in(&mut self, at: usize, id: Id) -> bool {
        let mut last = self.last_id;
        let tabs = &mut self.workspaces[at].tabs;
        let Some(tab) = tabs.iter_mut().find(|tab| tab.layout.panes().contains(&id)) else {
            return false;
        };
        tab.layout = tab.layout.equalized(&mut || {
            last += 1;
            last
        });
        self.last_id = last;
        true
    }

    pub(super) fn equalize_panes(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        if !self.equalize_in(self.active, id) {
            return;
        }
        self.remember();
        self.focus_active(window, cx);
        cx.notify();
    }

    /// The id of the conversation of the agent in the pane, as its hooks told it.
    pub(super) fn conversation_of(&self, id: Id) -> Option<String> {
        let file = self.panes.get(&id)?.status_file.as_deref()?;
        let session = std::fs::read_to_string(session_file(file)).ok()?;
        Some(session.trim().to_owned()).filter(|session| !session.is_empty())
    }

    fn copy_conversation_id(&mut self, id: Id, cx: &mut Context<Self>) {
        let session = self.conversation_of(id);
        let said = if session.is_some() {
            "Session ID copied"
        } else {
            "No session ID to copy"
        };
        if let Some(session) = session {
            cx.write_to_clipboard(ClipboardItem::new_string(session));
        }
        self.sidebar.report(tr(said).to_owned());
        cx.notify();
    }

    /// Take the actions about the pane that has the focus.
    pub(super) fn pane_actions(root: Div, cx: &Context<Self>) -> Div {
        let ask = |asked: Asked| {
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                if let Some(id) = this.active_pane() {
                    this.pane_asked(id, asked, window, cx);
                }
            }
        };
        let (equalize, set, clear, copy) = (
            ask(Asked::Equalize),
            ask(Asked::SetTitle),
            ask(Asked::ClearTitle),
            ask(Asked::CopySessionId),
        );
        root.on_action(
            cx.listener(move |this, _: &EqualizePanes, window, cx| equalize(this, window, cx)),
        )
        .on_action(cx.listener(move |this, _: &SetPaneTitle, window, cx| set(this, window, cx)))
        .on_action(cx.listener(move |this, _: &ClearPaneTitle, window, cx| clear(this, window, cx)))
        .on_action(cx.listener(move |this, _: &CopySessionId, window, cx| copy(this, window, cx)))
    }

    /// The titles of the panes of `layout`, by their sessions.
    pub(super) fn titles_to_save(&self, layout: &Node) -> Vec<(Id, String)> {
        layout
            .panes()
            .into_iter()
            .filter_map(|id| {
                let pane = self.panes.get(&id)?;
                Some((pane.session?, pane.title.clone()?))
            })
            .collect()
    }

    pub(super) fn restore_pane_titles(&mut self, saved: &SavedTab, panes: &HashMap<Id, Id>) {
        for (session, title) in &saved.pane_titles {
            if let Some(pane) = panes.get(session).and_then(|id| self.panes.get_mut(id)) {
                pane.title = Some(title.clone());
            }
        }
    }
}
