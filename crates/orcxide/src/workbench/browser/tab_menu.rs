// "Duplicate" and "Close others" of a browser tab follow Orca (https://github.com/stablyai/orca), commit
// 219953a35ee6:
//   src/renderer/src/components/tab-bar/browser-tabs/BrowserTabContextMenu.tsx
// "Copy Tab ID" follows, at commit b776a4d281:
//   src/renderer/src/components/tab-bar/pane-actions/tab-reference.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the menu of a page tab does with the pages.

use gpui_kit::*;

use super::{Ask, tab_title};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line};

impl Workbench {
    /// Open the address of the page `id` in a tab of its own.
    pub(super) fn duplicate_page(&mut self, id: &str, window: &Window, cx: &mut Context<Self>) {
        let own = self.browser.tabs_of(&self.browser.spot.key);
        let Some(url) = own
            .iter()
            .find(|tab| tab.id == id)
            .map(|tab| tab.url.clone())
        else {
            return;
        };
        self.browse(Ask::Link(url), window, cx);
    }

    /// "Pin" or "Unpin" of the menu of a page tab. It is kept in the profile, as whose the tab is.
    /// Put what names the page tab on the clipboard, in Orca's form: the page is what `--page` takes.
    pub(in crate::workbench) fn copy_page_tab_id(&mut self, id: &str, cx: &mut Context<Self>) {
        let reference = format!("orcxideTabId: {id}\ntabKind: browser\nbrowserPageId: {id}");
        self.copy_tab_reference(reference, cx);
    }

    pub(in crate::workbench) fn pin_page(
        &mut self,
        id: &str,
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(slot) = self.browser.pin(id, pinned) else {
            return;
        };
        let kept = self.directory_of(&slot).and_then(|profile| {
            let mut kept = crate::browser::tabs::Tabs::read(&profile);
            kept.pin(id, pinned);
            kept.keep(&profile)
        });
        if let Err(error) = kept {
            self.sidebar.problem = Some(error.into());
        }
        cx.notify();
    }

    /// Ask before the pages of the workspace beside `keep` are closed: what is typed into them goes.
    pub(in crate::workbench) fn ask_close_other_pages(
        &mut self,
        keep: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let own = self.browser.tabs_of(&self.browser.spot.key);
        let others: Vec<(String, String)> = own
            .iter()
            .filter(|tab| tab.id != keep && !self.browser.is_pinned(&tab.id))
            .map(|tab| (tab.id.clone(), tab_title(tab)))
            .collect();
        if others.is_empty() {
            return;
        }
        let mut lines = vec![Line::Text(trf(
            "These pages are closed, and what is typed into them is lost: {}",
            &[&others.len().to_string()],
        ))];
        lines.extend(others.iter().map(|(_, title)| Line::Item(title.clone())));
        let keep = keep.to_owned();
        let close = Choice::new(
            "close-others",
            "Close others",
            true,
            move |this, window, cx| {
                this.browse(Ask::ShowTab(keep.clone()), window, cx);
                for (id, _) in &others {
                    let slot = this.browser.slot_holding(id);
                    if let Some(slot) = slot.filter(|slot| *slot != this.browser.at) {
                        this.close_elsewhere(&slot, id.clone(), cx);
                    } else {
                        let next = Some(keep.clone());
                        this.browse(
                            Ask::CloseTab {
                                id: id.clone(),
                                next,
                            },
                            window,
                            cx,
                        );
                    }
                }
            },
        );
        let ticket = self.next_id();
        let title = tr("Close others").to_owned();
        let confirmation = Confirmation::new(title, lines, vec![close], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }
}
