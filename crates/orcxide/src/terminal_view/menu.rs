// The entries of the menu and their order follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/terminal-pane/context-menu/TerminalContextMenu.tsx
//     ("Expand Pane", "Copy Terminal ID", "Copy Pane ID" and "Continue in chat" at commit 482c3f7633df)
//   src/renderer/src/components/terminal-pane/titles/ClearPaneTitleMenuItem.tsx
//   src/renderer/src/components/terminal-pane/clipboard/AgentSessionContextCopyMenuItem.tsx (commit 219953a35e)
// "Hand off to agent" is as at commit f1b336028.
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The menu of a right click on a terminal.

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use orcxide_terminal::{Session, Wipe};
use std::rc::Rc;

use super::{PaneEvent, TerminalView};
use crate::i18n::tr;
use crate::layout::Direction;

/// Entries that are added to the menu of a pane.
pub type Extra = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

/// What the holder of a pane knows about it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Facts {
    /// The tab has other panes.
    pub beside_others: bool,
    /// The pane has a title of its own.
    pub titled: bool,
    /// The pane is shown over the whole tab.
    pub expanded: bool,
    pub conversation: Conversation,
}

/// What is known of the conversation in a pane.
#[derive(Debug, Clone, Copy, Default)]
pub struct Conversation {
    /// The agent in it told which one it holds.
    pub session: bool,
    /// An agent was started in its tab, whose conversation can be handed off.
    pub agent: bool,
    /// The conversation can be gone on with as a chat.
    pub chat: bool,
}

pub type Known = Rc<dyn Fn(&App) -> Facts>;

/// What the menu asks of the holder of the pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    Equalize,
    SetTitle,
    ClearTitle,
    CopySessionId,
    HandOff,
    Fork,
    Expand,
    CopyTerminalId,
    CopyPaneId,
    Chat,
    /// Copy what the pane shows and keeps, to paste it into another tool.
    CopyContext,
}

impl TerminalView {
    /// What the menu offers for the pane of `view`.
    pub(super) fn menu(
        view: &Entity<Self>,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let this = view.read(cx);
        let selected = this
            .session
            .as_ref()
            .is_some_and(|session| session.selected_text().is_some());
        let facts = this
            .menu_known
            .as_ref()
            .map_or_else(Facts::default, |known| known(cx));
        let extra = this.menu_extra.clone();
        let item = |label, run| Self::entry(view, label, run);
        // As tall as the window lets it be, as in Orca: the component would cap a long menu at half of it.
        let menu = menu
            .max_h(window.viewport_size().height - px(24.))
            .item(
                item("Copy", |this, cx| {
                    this.copy(cx);
                })
                .disabled(!selected),
            )
            .item(
                item("Add to chat", |this, cx| {
                    let session = this.session.as_ref();
                    if let Some(text) = session.and_then(Session::selected_text) {
                        cx.emit(PaneEvent::AddToChat(text));
                    }
                })
                .disabled(!selected),
            )
            .item(item("Select All", |this, cx| this.select_all(cx)))
            .item(item("Paste", Self::paste_clipboard));
        let menu = match extra {
            Some(extra) => extra(menu, window, cx),
            None => menu,
        };
        let mut menu = menu;
        if facts.conversation.chat {
            menu = menu.separator().item(item("Continue in chat", |_, cx| {
                cx.emit(PaneEvent::Ask(Asked::Chat));
            }));
        }
        menu = menu
            .separator()
            .item(item("Split Terminal Right", |_, cx| {
                cx.emit(PaneEvent::Split(Direction::Right));
            }))
            .item(item("Split Terminal Down", |_, cx| {
                cx.emit(PaneEvent::Split(Direction::Down));
            }));
        if facts.beside_others {
            menu = menu.item(item("Equalize Pane Sizes", |_, cx| {
                cx.emit(PaneEvent::Ask(Asked::Equalize));
            }));
            let label = if facts.expanded {
                "Collapse Pane"
            } else {
                "Expand Pane"
            };
            menu = menu.item(item(label, |_, cx| {
                cx.emit(PaneEvent::Ask(Asked::Expand));
            }));
        }
        menu = menu.separator().item(item("Set Title…", |_, cx| {
            cx.emit(PaneEvent::Ask(Asked::SetTitle));
        }));
        if facts.titled {
            menu = menu.item(item("Clear Pane Title", |_, cx| {
                cx.emit(PaneEvent::Ask(Asked::ClearTitle));
            }));
        }
        if facts.conversation.session {
            menu = menu.item(item("Copy Session ID", |_, cx| {
                cx.emit(PaneEvent::Ask(Asked::CopySessionId));
            }));
        }
        if facts.conversation.agent {
            menu = menu.item(item("Hand off to agent", |_, cx| {
                cx.emit(PaneEvent::Ask(Asked::HandOff));
            }));
        }
        menu = menu
            .item(item("Fork Agent", |_, cx| {
                cx.emit(PaneEvent::Ask(Asked::Fork));
            }))
            .item(item("Copy Context", |_, cx| {
                cx.emit(PaneEvent::Ask(Asked::CopyContext));
            }))
            .item(item("Copy Terminal ID", |_, cx| {
                cx.emit(PaneEvent::Ask(Asked::CopyTerminalId));
            }))
            .item(item("Copy Pane ID", |_, cx| {
                cx.emit(PaneEvent::Ask(Asked::CopyPaneId));
            }));
        Self::closing_entries(view, menu)
    }

    fn entry(
        view: &Entity<Self>,
        label: &'static str,
        run: fn(&mut Self, &mut Context<Self>),
    ) -> PopupMenuItem {
        let view = view.clone();
        PopupMenuItem::new(tr(label)).on_click(move |_, _, cx| view.update(cx, run))
    }

    /// The last entries: the pane is closed, or its screen wiped.
    fn closing_entries(view: &Entity<Self>, menu: PopupMenu) -> PopupMenu {
        let item = |label, run| Self::entry(view, label, run);
        menu.separator()
            .item(item("Close Pane", |_, cx| cx.emit(PaneEvent::Close)))
            .separator()
            .item(item("Clear Screen", |this, cx| this.wipe(Wipe::Clear, cx)))
            .item(item("Reset Terminal", |this, cx| {
                this.wipe(Wipe::Reset, cx);
            }))
    }
}
