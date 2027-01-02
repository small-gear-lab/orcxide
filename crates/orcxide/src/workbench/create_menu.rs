// What the menu of the button for a new tab offers, its order and wording, and how its entries are arranged, follow
// Orca (https://github.com/stablyai/orca), commit 51bdb5677fed:
//   src/renderer/src/components/tab-bar/create-menu/tab-bar-static-create-menu.tsx
//   src/renderer/src/components/tab-bar/create-menu/TabBarCreateRowCustomizer.tsx
//   src/shared/new-tab-menu/new-tab-menu-layout.ts
//   src/renderer/src/components/tab-bar/create-entry/open-tab-search.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The menu of the button for a new tab: the search, the kinds of tabs, which are arranged by the user, and the agents.

use gpui_kit::component::IconName;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;

use super::Workbench;
use super::palette::Kind;
use crate::config::NewTabMenuConfig;
use crate::i18n::{tr, trf};

/// A kind of tab that the menu offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Terminal,
    Browser,
    Emulator,
    Markdown,
    OpenMarkdown,
}

impl Row {
    const ALL: [Self; 5] = [
        Self::Terminal,
        Self::Browser,
        Self::Emulator,
        Self::Markdown,
        Self::OpenMarkdown,
    ];

    /// As the settings name it: the names of Orca.
    const fn id(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Browser => "browser",
            Self::Emulator => "simulator",
            Self::Markdown => "markdown",
            Self::OpenMarkdown => "open-markdown",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Terminal => "New Terminal",
            Self::Browser => "New Browser Tab",
            Self::Emulator => "New Mobile Emulator",
            Self::Markdown => "New Markdown",
            Self::OpenMarkdown => "Open Markdown...",
        }
    }
}

/// The rows as the settings arrange them: those shown, and those hidden. A terminal is always offered.
fn arrange(layout: &NewTabMenuConfig) -> (Vec<Row>, Vec<Row>) {
    let saved = |row: Row| layout.order.iter().position(|id| id == row.id());
    let mut rows: Vec<Row> = Row::ALL
        .into_iter()
        .filter(|&r| saved(r).is_some())
        .collect();
    rows.sort_by_key(|&row| saved(row));
    // One that the order does not know of goes after the one that it follows by default.
    for (at, row) in Row::ALL.into_iter().enumerate() {
        if saved(row).is_none() {
            let after = at
                .checked_sub(1)
                .and_then(|before| rows.iter().position(|&r| r == Row::ALL[before]));
            rows.insert(after.map_or(0, |after| after + 1), row);
        }
    }
    rows.into_iter()
        .partition(|&row| row == Row::Terminal || !layout.hidden.iter().any(|id| id == row.id()))
}

/// What the Customize menu does to the arrangement.
#[derive(Debug, Clone, Copy)]
enum Arrange {
    Up(Row),
    Down(Row),
    Hide(Row),
    Show(Row),
    Reset,
}

fn arranged(layout: &NewTabMenuConfig, change: Arrange) -> NewTabMenuConfig {
    let (mut shown, mut hidden) = arrange(layout);
    let at = |rows: &[Row], row| rows.iter().position(|&r| r == row);
    match change {
        Arrange::Up(row) => {
            if let Some(at) = at(&shown, row).filter(|&at| at > 0) {
                shown.swap(at, at - 1);
            }
        }
        Arrange::Down(row) => {
            if let Some(at) = at(&shown, row).filter(|&at| at + 1 < shown.len()) {
                shown.swap(at, at + 1);
            }
        }
        Arrange::Hide(row) if row != Row::Terminal => {
            shown.retain(|&r| r != row);
            hidden.insert(0, row);
        }
        Arrange::Hide(_) => {}
        Arrange::Show(row) => {
            hidden.retain(|&r| r != row);
            shown.push(row);
        }
        Arrange::Reset => return NewTabMenuConfig::default(),
    }
    let ids = |rows: &[Row]| rows.iter().map(|r| r.id().to_owned()).collect::<Vec<_>>();
    NewTabMenuConfig {
        order: ids(&shown).into_iter().chain(ids(&hidden)).collect(),
        hidden: ids(&hidden),
    }
}

impl Workbench {
    pub(super) fn new_tab_entries(
        workbench: &WeakEntity<Self>,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let (shown, hidden) = arrange(&this.read(cx).prefs.new_tab_menu);
        let search = workbench.clone();
        let menu = menu
            .item(
                PopupMenuItem::new(tr("Search open tabs, history, files, URLs, agents…"))
                    .icon(IconName::Search)
                    .on_click(move |_, window, cx| {
                        let _ = search.update(cx, |this, cx| {
                            this.open_palette(Kind::Create, window, cx);
                        });
                    }),
            )
            .separator();
        let menu = shown.iter().fold(menu, |menu, &row| {
            let target = workbench.clone();
            let entry = |icon| {
                PopupMenuItem::new(tr(row.label()))
                    .icon(icon)
                    .on_click(move |_, window, cx| {
                        let _ = target.update(cx, |this, cx| match row {
                            Row::Terminal => this.open_shell_tab(window, cx),
                            Row::Browser => this.open_browser_tab(window, cx),
                            Row::Emulator => this.open_emulator(window, cx),
                            Row::OpenMarkdown => Self::pick_markdown(window, cx),
                            Row::Markdown => {}
                        });
                    })
            };
            match row {
                Row::Terminal => menu.item(entry(IconName::SquareTerminal)),
                Row::Browser => menu.item(entry(IconName::Globe)),
                Row::Emulator if this.read(cx).mobile_emulator_offered() => {
                    menu.item(entry(IconName::Frame))
                }
                Row::Emulator => menu,
                Row::OpenMarkdown => menu.item(entry(IconName::File)),
                Row::Markdown => this.read(cx).new_markdown_entries(workbench, menu, cx),
            }
        });
        // In the home of a bot, its side chats are offered in place of every agent.
        let (agents, bot) = {
            let this = this.read(cx);
            this.bot_here().map_or_else(
                || (this.launches(), None),
                |bot| (this.bot_launches(), Some(bot.name.clone())),
            )
        };
        let menu = menu.separator();
        let menu = match bot {
            Some(name) => menu.label(trf("{} · Side chats", &[&name])),
            None => menu,
        };
        let menu = agents.into_iter().fold(menu, |menu, launch| {
            let workbench = workbench.clone();
            let name = launch.name.clone();
            menu.item(PopupMenuItem::new(name).on_click(move |_, window, cx| {
                let launch = launch.clone();
                let _ = workbench.update(cx, |this, cx| this.start_agent(launch, window, cx));
            }))
        });
        let picker = workbench.clone();
        let menu = menu.item(PopupMenuItem::new(tr("Start with options…")).on_click(
            move |_, window, cx| {
                let _ = picker.update(cx, |this, cx| this.open_launch_picker(window, cx));
            },
        ));
        // Updating and installing agents, and the SSH hosts, are in the list of all of them.
        let more = workbench.clone();
        let menu = menu
            .separator()
            .item(
                PopupMenuItem::new(tr("More…")).on_click(move |_, window, cx| {
                    let _ = more.update(cx, |this, cx| {
                        this.open_palette(Kind::Agents, window, cx);
                    });
                }),
            );
        let workbench = workbench.clone();
        menu.submenu(tr("Customize"), window, cx, move |menu, window, cx| {
            Self::customize_entries(&workbench, (&shown, &hidden), menu, window, cx)
        })
    }

    fn customize_entries(
        workbench: &WeakEntity<Self>,
        (shown, hidden): (&[Row], &[Row]),
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let entry = |label: &'static str, change: Arrange, enabled: bool| {
            let workbench = workbench.clone();
            PopupMenuItem::new(tr(label))
                .disabled(!enabled)
                .on_click(move |_, _, cx| {
                    let _ = workbench.update(cx, |this, cx| this.arrange_new_tab_menu(change, cx));
                })
        };
        let last = shown.len() - 1;
        let menu =
            shown
                .iter()
                .enumerate()
                .fold(menu.label(tr("In the + menu")), |menu, (at, &row)| {
                    let locked = row == Row::Terminal;
                    let entries = [
                        entry("Move Up", Arrange::Up(row), at > 0),
                        entry("Move Down", Arrange::Down(row), at < last),
                        if locked {
                            entry("Always shown", Arrange::Hide(row), false)
                        } else {
                            entry("Hide", Arrange::Hide(row), true)
                        },
                    ];
                    let entries = std::rc::Rc::new(std::cell::RefCell::new(Some(entries)));
                    menu.submenu(tr(row.label()), window, cx, move |menu, _, _| {
                        let taken = entries.borrow_mut().take().into_iter().flatten();
                        taken.fold(menu, PopupMenu::item)
                    })
                });
        let menu = if hidden.is_empty() {
            menu
        } else {
            hidden
                .iter()
                .fold(menu.separator().label(tr("Hidden")), |menu, &row| {
                    let show = entry("Show", Arrange::Show(row), true);
                    let show = std::rc::Rc::new(std::cell::RefCell::new(Some(show)));
                    menu.submenu(tr(row.label()), window, cx, move |menu, _, _| {
                        show.borrow_mut()
                            .take()
                            .into_iter()
                            .fold(menu, PopupMenu::item)
                    })
                })
        };
        menu.separator()
            .item(entry("Reset Order", Arrange::Reset, true))
    }

    fn arrange_new_tab_menu(&mut self, change: Arrange, cx: &mut Context<Self>) {
        let layout = arranged(&self.prefs.new_tab_menu, change);
        self.keep_new_tab_menu(&layout);
        self.prefs.new_tab_menu = layout;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Arrange, Row, arrange, arranged};
    use crate::config::NewTabMenuConfig;

    #[test]
    fn the_entries_are_moved_and_hidden_and_the_terminal_stays() {
        let mut layout = NewTabMenuConfig::default();
        assert_eq!(arrange(&layout), (Row::ALL.to_vec(), Vec::new()));
        for change in [
            Arrange::Up(Row::Markdown),
            Arrange::Hide(Row::OpenMarkdown),
            Arrange::Hide(Row::Terminal),
        ] {
            layout = arranged(&layout, change);
        }
        let shown = vec![Row::Terminal, Row::Browser, Row::Markdown, Row::Emulator];
        assert_eq!(arrange(&layout), (shown, vec![Row::OpenMarkdown]));
        layout = arranged(&layout, Arrange::Show(Row::OpenMarkdown));
        assert_eq!(arrange(&layout).1, []);
        assert_eq!(
            arranged(&layout, Arrange::Reset),
            NewTabMenuConfig::default()
        );
        // A name that is not one is passed over, and what the order lacks takes its usual place.
        let layout = NewTabMenuConfig {
            order: ["markdown", "gone", "terminal"].map(String::from).to_vec(),
            hidden: Vec::new(),
        };
        let shown = vec![
            Row::Markdown,
            Row::OpenMarkdown,
            Row::Terminal,
            Row::Browser,
            Row::Emulator,
        ];
        assert_eq!(arrange(&layout).0, shown);
    }
}
