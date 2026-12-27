//! Which sections of the sidebar are shown.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 544803b9c3fb:
//! `src/renderer/src/components/sidebar/sidebar-section-visibility.ts`,
//! `src/renderer/src/components/sidebar/sidebar-section-controls.ts` and
//! `src/renderer/src/components/sidebar/SidebarSectionMenus.tsx`.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use super::Workbench;
use crate::i18n::tr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Section {
    Projects,
    Bots,
    Threads,
}

impl Section {
    const fn name(self) -> &'static str {
        match self {
            Self::Projects => "Projects",
            Self::Bots => "Bots",
            Self::Threads => "Threads",
        }
    }
}

/// Which sections are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Listed {
    pub(super) projects: bool,
    pub(super) bots: bool,
    pub(super) threads: bool,
}

/// Projects stays when there is nothing else to show, as when the bots are turned off. Threads are listed only once
/// asked for.
fn listed(hidden: &BTreeSet<Section>, bots_enabled: bool, threads: bool) -> Listed {
    let bots = bots_enabled && !hidden.contains(&Section::Bots);
    Listed {
        projects: !hidden.contains(&Section::Projects) || (!bots && !threads),
        bots,
        threads,
    }
}

impl Workbench {
    /// A window beside the main one lists what it has, whatever was chosen.
    pub(super) fn sections(&self) -> Listed {
        let enabled = self.bots.shown().is_some();
        if self.is_secondary() {
            return listed(&BTreeSet::new(), enabled, false);
        }
        let view = &self.kept.view;
        listed(&view.hidden_sections, enabled, view.show_threads)
    }

    /// Show or hide a section. The only one that is listed stays.
    pub(super) fn show_section(&mut self, section: Section, shown: bool, cx: &mut Context<Self>) {
        if !shown && !self.hideable(section) {
            return;
        }
        self.arrange_window(
            |view| {
                if section == Section::Threads {
                    view.show_threads = shown;
                } else if shown {
                    view.hidden_sections.remove(&section);
                } else {
                    view.hidden_sections.insert(section);
                }
            },
            cx,
        );
        self.note_threads(cx);
    }

    fn hideable(&self, section: Section) -> bool {
        let listed = self.sections();
        match section {
            Section::Projects => listed.bots || listed.threads,
            Section::Bots => listed.projects || listed.threads,
            Section::Threads => listed.projects || listed.bots,
        }
    }

    /// The checkbox of a section: ticked when it is listed, and disabled when it cannot be changed.
    fn section_item(&self, workbench: &WeakEntity<Self>, section: Section) -> PopupMenuItem {
        let listed = self.sections();
        let (shown, disabled) = match section {
            Section::Projects => (listed.projects, listed.projects && !self.hideable(section)),
            Section::Bots => (
                listed.bots,
                self.bots.shown().is_none() || (listed.bots && !self.hideable(section)),
            ),
            Section::Threads => (listed.threads, listed.threads && !self.hideable(section)),
        };
        let label = if section == Section::Bots && self.bots.shown().is_none() {
            tr("Bots are turned off.")
        } else {
            tr(section.name())
        };
        let workbench = workbench.clone();
        let item = if section == Section::Threads {
            PopupMenuItem::element(move |_, cx| {
                div().flex().items_center().gap_2().child(label).child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr("Experimental")),
                )
            })
        } else {
            PopupMenuItem::new(label)
        };
        item.checked(shown)
            .disabled(disabled)
            .on_click(move |_, _, cx| {
                let _ = workbench.update(cx, |this, cx| this.show_section(section, !shown, cx));
            })
    }

    /// "Customize sidebar", at the end of the menus of the sections. Only the main window has it.
    pub(super) fn section_entries(
        workbench: &WeakEntity<Self>,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        if workbench
            .upgrade()
            .is_none_or(|this| this.read(cx).is_secondary())
        {
            return menu;
        }
        let of = workbench.clone();
        menu.separator()
            .submenu(tr("Customize sidebar"), window, cx, move |menu, _, cx| {
                let Some(this) = of.upgrade() else {
                    return menu;
                };
                let this = this.read(cx);
                menu.label(tr("Sidebar sections"))
                    .item(this.section_item(&of, Section::Projects))
                    .item(this.section_item(&of, Section::Bots))
                    .item(this.section_item(&of, Section::Threads))
            })
    }

    /// What a right click on the heading of a section offers.
    pub(super) fn heading_menu(
        workbench: &WeakEntity<Self>,
        section: Section,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        if this.is_secondary() {
            return menu;
        }
        let hideable = this.hideable(section);
        let of = workbench.clone();
        let hide = PopupMenuItem::new(tr("Hide this section"))
            .disabled(!hideable)
            .on_click(move |_, _, cx| {
                let _ = of.update(cx, |this, cx| this.show_section(section, false, cx));
            });
        Self::section_entries(workbench, menu.item(hide), window, cx)
    }
}

#[cfg(test)]
mod tests {
    // Not all of `super`, which has the `test` macro of GPUI.
    use super::{Listed, Section, listed};

    #[test]
    fn projects_stays_when_nothing_else_is_listed() {
        let shown = |projects, bots, threads| Listed {
            projects,
            bots,
            threads,
        };
        let (projects, bots) = (Section::Projects, Section::Bots);
        let of = |hidden: &[Section], enabled, threads| {
            listed(&hidden.iter().copied().collect(), enabled, threads)
        };
        assert_eq!(of(&[], true, false), shown(true, true, false));
        assert_eq!(of(&[projects], true, false), shown(false, true, false));
        assert_eq!(of(&[bots], true, false), shown(true, false, false));
        assert_eq!(
            of(&[projects, bots], true, false),
            shown(true, false, false)
        );
        assert_eq!(of(&[projects], false, false), shown(true, false, false));
        assert_eq!(of(&[projects, bots], true, true), shown(false, false, true));
    }
}
