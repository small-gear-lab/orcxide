// Pinned tabs, their order and what is asked before one is closed follow Orca (https://github.com/stablyai/orca),
// commit f1b33602821c:
//   src/renderer/src/store/slices/tabs/tab-pin-actions.ts
//   src/renderer/src/store/slices/tabs/closing/pinned-tab-close-guard.ts
//   src/renderer/src/components/terminal/tab-lifecycle/use-terminal-bulk-close-actions.ts
//   src/renderer/src/components/tab-bar/strip/TabCloseGlyph.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Pinned tabs: they come first, closing many tabs passes them over, and closing one asks first.

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::*;

use super::Workbench;
use super::confirm::{Choice, Confirmation, Line};
use crate::groups::Item;
use crate::i18n::tr;
use crate::layout::Id;

/// What a button that closes a tab shows: a pinned one has its pin until the pointer is over the tab, which is
/// the group `group`.
pub(super) fn close_glyph(pinned: bool, group: SharedString) -> AnyElement {
    let cross = Icon::new(IconName::X).size_3();
    if !pinned {
        return cross.into_any_element();
    }
    div()
        .relative()
        .child(
            div()
                .group_hover(group.clone(), Styled::invisible)
                .child(Icon::new(IconName::Pin).size_3()),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .invisible()
                .group_hover(group, Styled::visible)
                .child(cross),
        )
        .into_any_element()
}

impl Workbench {
    /// Pin the tab of a terminal, or unpin it; it moves to where the pinned ones of its group end.
    pub(super) fn toggle_tab_pin(&mut self, id: Id, _: &mut Window, cx: &mut Context<Self>) {
        let tabs = &mut self.workspace_mut().tabs;
        let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        tab.pinned = !tab.pinned;
        self.pins_changed(cx);
    }

    fn pins_changed(&mut self, cx: &mut Context<Self>) {
        self.sync_groups();
        self.order_tabs();
        self.remember();
        cx.notify();
    }

    /// The pinned tabs come first in the strip of each group.
    pub(super) fn pins_first(&mut self) {
        let terminals = self.workspace().tabs.iter().filter(|tab| tab.pinned);
        let files = self.files_here().filter(|file| file.pinned);
        let pinned: Vec<Item> = terminals
            .map(|tab| Item::Terminal(tab.id))
            .chain(files.map(|file| Item::File(file.id)))
            .collect();
        self.workspaces[self.active]
            .groups
            .first(|item| pinned.contains(&item));
    }

    /// Give a file that was brought back its pin again.
    pub(super) fn restore_pin(&mut self, id: Id, pinned: bool) {
        if let Some(file) = self.files.iter_mut().find(|file| file.id == id) {
            file.pinned |= pinned;
        }
    }

    pub(super) fn toggle_file_pin(&mut self, id: Id, cx: &mut Context<Self>) {
        if let Some(file) = self.files.iter_mut().find(|file| file.id == id) {
            file.pinned = !file.pinned;
            // A pinned tab is not given to the next file that is looked at.
            file.preview &= !file.pinned;
            self.pins_changed(cx);
        }
    }

    /// Whether closing `panes` would take a pinned tab away.
    pub(super) fn closes_a_pinned_tab(&self, panes: &[Id]) -> bool {
        self.workspaces
            .iter()
            .flat_map(|workspace| &workspace.tabs)
            .any(|tab| tab.pinned && tab.layout.panes().iter().all(|p| panes.contains(p)))
    }

    /// Do `close`, once the user agreed to lose a pinned tab, unless they said not to be asked.
    pub(super) fn confirm_pinned(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        close: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + Clone + 'static,
    ) {
        if self.switching.close_pinned_unasked {
            close(self, window, cx);
            return;
        }
        let once = close.clone();
        let choices = vec![
            Choice::new("close-pinned", "Close", false, once),
            Choice::new(
                "close-pinned-unasked",
                "Don't ask again for pinned tabs",
                false,
                move |this, window, cx| {
                    this.stop_asking("tabs.confirm_close_pinned");
                    close(this, window, cx);
                },
            ),
        ];
        let lines = vec![Line::Text(
            tr("This tab is pinned. Are you sure you want to close it?").to_owned(),
        )];
        let ticket = self.next_id();
        let title = tr("Close pinned tab?").to_owned();
        // Orca gives "Close" the focus.
        let asked = Confirmation::new(title, lines, choices, ticket, cx).answer_first();
        self.ask_confirmation(asked, window, cx);
    }

    /// Close the tab of a file, as asked for that one.
    pub(super) fn request_close_file(
        &mut self,
        id: Id,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.files.iter().any(|file| file.id == id && file.pinned) {
            self.confirm_pinned(window, cx, move |this, window, cx| {
                this.close_files(vec![id], window, cx);
            });
        } else {
            self.close_files(vec![id], window, cx);
        }
    }
}
