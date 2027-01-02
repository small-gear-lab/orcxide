// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/right-sidebar/activity-bar/activity-bar-arrangement.ts
//   src/renderer/src/components/right-sidebar/activity-bar/activity-bar-position-menu.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The tabs of the right sidebar: their order, which is dragged or moved from their menu, and whether they stand above
//! the panel or beside it.

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use super::Side;
use crate::i18n::tr;
use crate::workbench::Workbench;

/// How wide the tabs are that stand beside the panel.
pub(in crate::workbench) const BESIDE: f32 = 40.;

/// Where the tabs are: Orca's "Activity Bar Position".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::workbench) enum BarPosition {
    #[default]
    Top,
    Side,
}

#[derive(Debug, Clone, Copy)]
struct Tab {
    id: &'static str,
    icon: IconName,
    side: Side,
    name: &'static str,
}

const fn tab(id: &'static str, icon: IconName, side: Side, name: &'static str) -> Tab {
    Tab {
        id,
        icon,
        side,
        name,
    }
}

/// What is under the pointer while a tab is dragged.
#[derive(Clone)]
struct Dragged {
    id: &'static str,
    name: &'static str,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .text_sm()
            .bg(cx.theme().sidebar_accent)
            .child(tr(self.name))
    }
}

/// The tabs in the order they were put in. One that is not in it yet stands after the one it follows by itself.
fn arrange<'a>(items: &[&'a str], order: &[String]) -> Vec<&'a str> {
    let mut result: Vec<&str> = Vec::new();
    for id in order {
        if let Some(item) = items.iter().find(|item| *item == id)
            && !result.contains(item)
        {
            result.push(item);
        }
    }
    let saved = result.clone();
    let (mut anchor, mut tail) = (None, None);
    for &item in items {
        if saved.contains(&item) {
            (anchor, tail) = (Some(item), None);
            continue;
        }
        let at = tail.or(anchor).map_or_else(
            || result.iter().position(|one| saved.contains(one)),
            |previous| {
                result
                    .iter()
                    .position(|one| *one == previous)
                    .map(|at| at + 1)
            },
        );
        result.insert(at.unwrap_or(result.len()), item);
        tail = Some(item);
    }
    result
}

/// The order to keep once the shown tabs are in `reordered`: what is not shown here keeps its place.
fn merge_order(saved: &[String], reordered: &[&str]) -> Vec<String> {
    let mut slots: Vec<&str> = Vec::new();
    for id in saved
        .iter()
        .map(String::as_str)
        .chain(reordered.iter().copied())
    {
        if !slots.contains(&id) {
            slots.push(id);
        }
    }
    let mut next = reordered.iter();
    slots
        .into_iter()
        .map(|id| {
            if reordered.contains(&id) {
                next.next().copied().unwrap_or(id)
            } else {
                id
            }
            .to_owned()
        })
        .collect()
}

impl Workbench {
    /// The tabs that there are here, in their order.
    fn side_tabs(&self) -> Vec<Tab> {
        let bot = self.bot_here().is_some();
        // Orca's order; the pages of a bot are only in its home.
        let all = [
            tab("side-files", IconName::Files, Side::Files, "Explorer"),
            tab("side-home", IconName::House, Side::BotHome, "Home"),
            tab(
                "side-connectors",
                IconName::Cable,
                Side::BotConnectors,
                "Connectors",
            ),
            tab(
                "side-chats",
                IconName::MessagesSquare,
                Side::BotChats,
                "Chats",
            ),
            tab(
                "side-activity",
                IconName::Activity,
                Side::Activity,
                "Activity",
            ),
            tab(
                "side-sessions",
                IconName::RotateCcwClock,
                Side::Sessions,
                "Agents",
            ),
            tab(
                "side-attached",
                IconName::Workflow,
                Side::Attached,
                "Attached worktrees",
            ),
            tab(
                "side-pr-checks",
                IconName::ListChecks,
                Side::PrChecks,
                "PR Checks",
            ),
            tab(
                "side-changes",
                IconName::GitBranch,
                Side::Changes,
                "Source Control",
            ),
            tab("side-checks", IconName::ListChecks, Side::Checks, "Checks"),
            tab("side-ports", IconName::Plug, Side::Ports, "Ports"),
        ];
        let activity = !self.activity_workers().is_empty();
        let folder = self.folder_here().is_some();
        let here: Vec<Tab> = all
            .into_iter()
            .filter(|tab| folder || !matches!(tab.side, Side::Attached | Side::PrChecks))
            .filter(|tab| activity || tab.side != Side::Activity)
            .filter(|tab| {
                let of_bot = [Side::BotHome, Side::BotChats, Side::BotConnectors];
                bot || !of_bot.contains(&tab.side)
            })
            .collect();
        let ids: Vec<&str> = here.iter().map(|tab| tab.id).collect();
        let order = if bot {
            &self.kept.view.side_bot_order
        } else {
            &self.kept.view.side_order
        };
        arrange(&ids, order)
            .into_iter()
            .filter_map(|id| here.iter().find(|tab| tab.id == id).copied())
            .collect()
    }

    /// Put the tab `from` where `to` is.
    pub(super) fn move_side_tab(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        let mut ids: Vec<&str> = self.side_tabs().iter().map(|tab| tab.id).collect();
        let place = |id| ids.iter().position(|one| *one == id);
        let (Some(at), Some(wanted)) = (place(from), place(to)) else {
            return;
        };
        if at == wanted {
            return;
        }
        let moved = ids.remove(at);
        ids.insert(wanted, moved);
        let bot = self.bot_here().is_some();
        self.arrange_window(
            |view| {
                let order = if bot {
                    &mut view.side_bot_order
                } else {
                    &mut view.side_order
                };
                *order = merge_order(order, &ids);
            },
            cx,
        );
    }

    /// The menu of a tab, or of the room beside the tabs without one.
    fn side_tab_menu(
        workbench: &WeakEntity<Self>,
        menu: PopupMenu,
        of: Option<&'static str>,
        cx: &App,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        let position = this.kept.view.side_bar;
        let ids: Vec<&str> = this.side_tabs().iter().map(|tab| tab.id).collect();
        let mut menu = menu;
        if let Some((id, at)) = of.and_then(|id| Some((id, ids.iter().position(|one| *one == id)?)))
        {
            let beside = position == BarPosition::Side;
            let moves = [
                (
                    if beside { "Move up" } else { "Move left" },
                    at.checked_sub(1).and_then(|to| ids.get(to)),
                ),
                (
                    if beside { "Move down" } else { "Move right" },
                    ids.get(at + 1),
                ),
            ];
            for (label, to) in moves {
                let to = to.map(|to| (*to).to_owned());
                let workbench = workbench.clone();
                menu = menu.item(
                    PopupMenuItem::new(tr(label))
                        .disabled(to.is_none())
                        .on_click(move |_, _, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                if let Some(to) = &to {
                                    this.move_side_tab(id, to, cx);
                                }
                            });
                        }),
                );
            }
            menu = menu.separator();
        }
        menu = menu.label(tr("Activity Bar Position"));
        for (label, wanted) in [("Top", BarPosition::Top), ("Side", BarPosition::Side)] {
            let workbench = workbench.clone();
            menu = menu.item(
                PopupMenuItem::new(tr(label))
                    .checked(position == wanted)
                    .on_click(move |_, _, cx| {
                        let _ = workbench.update(cx, |this, cx| {
                            this.arrange_window(|view| view.side_bar = wanted, cx);
                        });
                    }),
            );
        }
        menu
    }

    /// How many of the bot's connectors wait for their owner: tools to sign in to.
    fn connectors_needing_owner(&self) -> usize {
        self.page_here()
            .map_or(0, |(_, page)| page.extras.needing_sign_in())
    }

    /// The tabs, in a row or in a column.
    pub(super) fn side_bar(&self, side: Side, cx: &Context<Self>) -> Div {
        let beside = self.kept.view.side_bar == BarPosition::Side;
        let owed = self.connectors_needing_owner();
        let tabs = self.side_tabs().into_iter().map(|tab| {
            let Tab {
                id,
                icon,
                side: wanted,
                name,
            } = tab;
            let workbench = cx.weak_entity();
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .size_7()
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .when(side == wanted, |tab| tab.bg(cx.theme().sidebar_accent))
                .when(side != wanted, |tab| {
                    tab.text_color(cx.theme().muted_foreground)
                })
                .child(Icon::new(icon).size_4())
                .when(wanted == Side::BotConnectors && owed > 0, |tab| {
                    tab.relative().child(
                        div()
                            .debug_selector(|| "side-connectors-count".to_owned())
                            .absolute()
                            .top_0()
                            .right_0()
                            .px_1()
                            .rounded_full()
                            .text_size(px(9.))
                            .bg(cx.theme().warning)
                            .text_color(cx.theme().warning_foreground)
                            .child(owed.to_string()),
                    )
                })
                .tooltip(move |window, cx| Tooltip::new(tr(name)).build(window, cx))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.shown_side() != Some(wanted) {
                        this.toggle_side(wanted, window, cx);
                    }
                }))
                .on_drag(Dragged { id, name }, |dragged, _, _, cx| {
                    cx.new(|_| dragged.clone())
                })
                .on_drop(cx.listener(move |this, dragged: &Dragged, _, cx| {
                    this.move_side_tab(dragged.id, id, cx);
                }))
                .context_menu(move |menu, _, cx| {
                    Self::side_tab_menu(&workbench, menu, Some(id), cx)
                })
        });
        let workbench = cx.weak_entity();
        let room = div()
            .id("side-tabs-room")
            .flex_1()
            .self_stretch()
            .context_menu(move |menu, _, cx| Self::side_tab_menu(&workbench, menu, None, cx));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .border_color(cx.theme().sidebar_border)
            .when(beside, |bar| {
                bar.flex_col().w(px(BESIDE)).pt_1p5().border_l_1()
            })
            .when(!beside, |bar| bar.h_9().mt_1p5().px_2().border_b_1())
            // The close button of a window without a title bar lies over the end of this bar.
            .when(self.chromeless(), |bar| {
                if beside {
                    bar.pt(px(super::super::frame::CLOSE_ROOM))
                } else {
                    bar.pr(px(super::super::frame::CLOSE_ROOM))
                }
            })
            .children(tabs)
            .child(room)
    }
}

#[cfg(test)]
mod tests {
    use super::{arrange, merge_order};

    #[test]
    fn a_tab_that_is_new_keeps_to_its_neighbour_and_one_that_is_away_keeps_its_place() {
        let order = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            arrange(&["a", "b", "c"], &order(&["c", "a"])),
            ["c", "a", "b"]
        );
        assert_eq!(
            arrange(&["new", "a", "b"], &order(&["b", "a"])),
            ["new", "b", "a"]
        );
        assert_eq!(arrange(&["a", "b"], &[]), ["a", "b"]);
        assert_eq!(
            merge_order(&order(&["a", "bot", "b"]), &["b", "a"]),
            order(&["b", "bot", "a"])
        );
    }
}
