// The entries of the menu and their order follow Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/terminal-pane/context-menu/TerminalContextMenu.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The menu of a right click on a terminal.

use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use orcxide_terminal::Session;
use std::rc::Rc;

use super::{PaneEvent, TerminalView};
use crate::i18n::tr;
use crate::layout::Direction;

/// Entries that are added to the menu of a pane.
pub type Extra = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

impl TerminalView {
    /// What the menu offers for the pane of `view`.
    pub(super) fn menu(view: &Entity<Self>, menu: PopupMenu, cx: &App) -> PopupMenu {
        let selected = view
            .read(cx)
            .session
            .as_ref()
            .is_some_and(|session| session.selected_text().is_some());
        let item = |label: &'static str, run: fn(&mut Self, &mut Context<Self>)| {
            let view = view.clone();
            PopupMenuItem::new(tr(label)).on_click(move |_, _, cx| view.update(cx, run))
        };
        menu.item(item("Copy", |this, cx| this.copy(cx)).disabled(!selected))
            .item(item("Paste", Self::paste_clipboard))
            .item(
                item("Add to chat", |this, cx| {
                    let session = this.session.as_ref();
                    if let Some(text) = session.and_then(Session::selected_text) {
                        cx.emit(PaneEvent::AddToChat(text));
                    }
                })
                .disabled(!selected),
            )
            .separator()
            .item(item("Split Terminal Right", |_, cx| {
                cx.emit(PaneEvent::Split(Direction::Right));
            }))
            .item(item("Split Terminal Down", |_, cx| {
                cx.emit(PaneEvent::Split(Direction::Down));
            }))
            .separator()
            .item(item("Close Pane", |_, cx| cx.emit(PaneEvent::Close)))
    }
}
