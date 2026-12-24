//! What is around the panes: the rail of icons, the row above the sidebar, the status bar and the tabs.
//!
//! The arrangement follows Orca (<https://github.com/stablyai/orca>), as seen running; no code of it is here.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, TitleBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::settings::Section;
use super::side::Side;
use super::tabs::Dragged;
use super::{
    Overlay, ShowActivity, ShowAutomations, ShowBrowser, ShowSettings, ShowSkills, ShowTasks, Tab,
    ToggleSidebar, Workbench, palette,
};
use crate::layout::{Direction, Id};

/// A square button with an icon.
fn button(id: impl Into<ElementId>, icon: IconName) -> Stateful<Div> {
    div()
        .id(id)
        .size_7()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .child(Icon::new(icon).size_4())
}

/// An entry of the rail, filled while what it shows is shown.
fn entry(
    id: &'static str,
    icon: IconName,
    shown: bool,
    action: Box<dyn Action>,
    cx: &App,
) -> Stateful<Div> {
    let filled = cx.theme().sidebar_accent;
    button(id, icon)
        .text_color(cx.theme().muted_foreground)
        .hover(|this| this.bg(filled))
        .when(shown, |this| {
            this.bg(filled)
                .text_color(cx.theme().sidebar_accent_foreground)
        })
        .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
}

/// The shape of a tab.
pub(super) fn pill() -> Div {
    div()
        .h(px(26.))
        .flex_none()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .rounded_md()
        .whitespace_nowrap()
}

/// The title bar of the window, where the compositor draws none (GNOME): it moves the window, and has the buttons
/// that close, maximize and minimize it.
pub(super) fn title_bar(decorations: Decorations) -> Option<TitleBar> {
    matches!(decorations, Decorations::Client { .. }).then(|| TitleBar::new().child("orcxide"))
}

impl Workbench {
    /// The icons at the left edge, and the sidebar toggle above them.
    pub(super) fn rail(&self, cx: &Context<Self>) -> Div {
        let shown = |overlay| self.overlay == Some(overlay);
        div()
            .w_10()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .py_1()
            .border_r_1()
            .border_color(cx.theme().sidebar_border)
            .child(entry(
                "rail-sidebar",
                IconName::PanelLeft,
                false,
                Box::new(ToggleSidebar),
                cx,
            ))
            .child(entry(
                "rail-activity",
                IconName::Bell,
                shown(Overlay::Activity),
                Box::new(ShowActivity),
                cx,
            ))
            .child(entry(
                "rail-tasks",
                IconName::ListTodo,
                shown(Overlay::Tasks),
                Box::new(ShowTasks),
                cx,
            ))
            .child(entry(
                "rail-automations",
                IconName::CalendarClock,
                shown(Overlay::Automations),
                Box::new(ShowAutomations),
                cx,
            ))
            .child(entry(
                "rail-browser",
                IconName::Globe,
                shown(Overlay::Browser),
                Box::new(ShowBrowser),
                cx,
            ))
            .child(entry(
                "rail-skills",
                IconName::Blocks,
                shown(Overlay::Skills),
                Box::new(ShowSkills),
                cx,
            ))
            .child(div().flex_1())
            .child(Self::help_menu(cx))
            .child(entry(
                "rail-settings",
                IconName::Settings,
                shown(Overlay::Settings),
                Box::new(ShowSettings),
                cx,
            ))
    }

    /// The menu of help, as at the foot of Orca's sidebar.
    fn help_menu(cx: &Context<Self>) -> impl IntoElement {
        let workbench = cx.weak_entity();
        gpui_kit::component::button::Button::new("rail-help")
            .debug_selector(|| "rail-help".to_owned())
            .icon(IconName::CircleQuestionMark)
            .ghost()
            .tooltip(crate::i18n::tr("Help"))
            .dropdown_menu(move |menu, _, _| {
                let shortcuts = workbench.clone();
                let onboarding = workbench.clone();
                menu.item(
                    PopupMenuItem::new(crate::i18n::tr("Keyboard shortcuts")).on_click(
                        move |_, window, cx| {
                            let _ = shortcuts.update(cx, |this, cx| {
                                this.open_settings_at(Section::Shortcuts, window, cx);
                            });
                        },
                    ),
                )
                .item(PopupMenuItem::new(crate::i18n::tr("Onboarding")).on_click(
                    move |_, window, cx| {
                        let _ = onboarding.update(cx, |this, cx| {
                            this.show_onboarding(window, cx);
                        });
                    },
                ))
            })
    }

    /// The rail, the sidebar, and the panes floating as a card on the color of the sidebar.
    pub(super) fn body(&self, shown: Option<AnyElement>, cx: &Context<Self>) -> Div {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .child(self.rail(cx))
            .map(|body| {
                let card = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .my_1p5()
                    .mr_1p5()
                    .overflow_hidden()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border);
                // These are pages of their own, without the projects and the tabs.
                if matches!(
                    self.overlay,
                    Some(Overlay::Tasks | Overlay::Automations | Overlay::Skills)
                ) {
                    let page = card.bg(cx.theme().background);
                    return body.child(page.child(self.middle(shown, cx)));
                }
                // The settings are a page of their own, with their sections at the left.
                if self.overlay == Some(Overlay::Settings) {
                    let page = card.bg(cx.theme().background).child(self.middle(shown, cx));
                    return body.child(self.settings_nav(cx)).child(page);
                }
                let panes = card
                    .bg(rgb(self
                        .terminal
                        .palette(crate::terminal_view::scheme(cx))
                        .background()
                        .to_u32()))
                    .child(self.tab_bar(cx))
                    .child(div().flex_1().min_h_0().child(self.middle(shown, cx)));
                body.children(self.sidebar(cx))
                    .child(panes)
                    .children(self.side_panel(cx))
            })
    }

    /// The status bar, and the card that opens from it over the window.
    pub(super) fn foot(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let card = self.usage_card(cx).map(IntoElement::into_any_element);
        std::iter::once(self.status_bar(cx).into_any_element())
            .chain(card)
            .collect()
    }

    /// The line at the foot of the window.
    pub(super) fn status_bar(&self, cx: &Context<Self>) -> Div {
        div()
            .h_6()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .border_t_1()
            .border_color(cx.theme().sidebar_border)
            .child({
                let chips = self.usage_chips(cx);
                let left = div().flex().items_center().gap_2();
                if chips.is_empty() {
                    left.child(
                        div()
                            .id("status-usage")
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .child(Icon::new(IconName::ChartColumn).size_3())
                            .child(crate::i18n::tr("Usage"))
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(ShowActivity), cx);
                            }),
                    )
                } else {
                    left.children(chips)
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    // Only while the machine is kept awake for a working agent.
                    .children(
                        self.awake
                            .is_some()
                            .then(|| Icon::new(IconName::Coffee).size_3()),
                    )
                    .child(
                        div()
                            .id("status-activity")
                            .cursor_pointer()
                            .child(Icon::new(IconName::Activity).size_3())
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(ShowActivity), cx);
                            }),
                    )
                    .child(
                        div()
                            .id("status-ports")
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .child(Icon::new(IconName::Plug).size_3())
                            .child(self.usage.ports().to_string())
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(ShowActivity), cx);
                            }),
                    ),
            )
    }

    /// The line over a pane: what runs in it, and buttons to split it and close it.
    pub(super) fn pane_header(&self, pane: Id, cx: &Context<Self>) -> Div {
        let title = self
            .panes
            .get(&pane)
            .map(|p| p.view.read(cx).title().to_owned())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| crate::i18n::tr("Terminal").to_owned());
        let small = |id: (&'static str, u64), icon: IconName| button(id, icon).size_5();
        div()
            .h_6()
            .flex_none()
            .flex()
            .items_center()
            .gap_1p5()
            .px_1p5()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::SquareTerminal).size_3())
            .child(div().flex_1().min_w_0().truncate().child(title))
            .children(
                self.tab()
                    .filter(|tab| Self::can_chat(tab))
                    .filter(|tab| tab.layout.panes().first() == Some(&pane))
                    .map(|_| {
                        small(("chat-pane", pane), IconName::MessageSquare)
                            .debug_selector(|| "chat-pane".to_owned())
                            .tooltip(|window, cx| {
                                Tooltip::new(crate::i18n::tr("Switch to chat view"))
                                    .build(window, cx)
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                if let Some(tab) = this.tab_mut() {
                                    tab.active = pane;
                                }
                                this.toggle_chat(window, cx);
                            }))
                    }),
            )
            .child(
                small(("split-pane", pane), IconName::Rows2).on_click(cx.listener(
                    move |this, _, window, cx| {
                        cx.stop_propagation();
                        if let Some(tab) = this.tab_mut() {
                            tab.active = pane;
                        }
                        this.split(Direction::Down, window, cx);
                    },
                )),
            )
            .child(
                small(("close-pane", pane), IconName::X).on_click(cx.listener(
                    move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.request_close(vec![pane], window, cx);
                    },
                )),
            )
    }

    /// The tab at `index`, with its menu; `current` is the one that is shown.
    fn tab_pill(
        &self,
        index: usize,
        tab: &Tab,
        current: Option<usize>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let title = self.tab_title(tab, index, cx);
        let status = tab.status;
        let unread = tab.unread;
        let close = tab.layout.panes();
        let id = tab.id;
        let renaming = self.renaming.as_ref().filter(|r| r.tab == id);
        let dragged = Dragged {
            tab: id,
            title: title.clone().into(),
        };
        let workbench = cx.weak_entity();
        pill()
            .id(("tab", tab.id))
            .max_w_64()
            .overflow_hidden()
            .when(current == Some(index), |this| this.bg(cx.theme().muted))
            .when(current != Some(index), |this| {
                this.text_color(cx.theme().muted_foreground)
            })
            // While its title is typed, a tab is a field and nothing else.
            .when(renaming.is_none(), |pill| {
                pill.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.click_count() == 2 {
                        this.rename_tab(id, window, cx);
                    } else {
                        this.show_tab(index, window, cx);
                    }
                }))
                .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            })
            .drag_over::<Dragged>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, dragged: &Dragged, _, cx| {
                this.move_tab(dragged.tab, index, cx);
            }))
            .child(status.map_or_else(
                || Icon::new(IconName::SquareTerminal).size_3p5().flex_none(),
                |status| crate::look::status_icon(status, cx),
            ))
            .child(renaming.map_or_else(
                || {
                    div()
                        .overflow_hidden()
                        .when(unread, |title| title.font_weight(FontWeight::BOLD))
                        .child(title)
                },
                |rename| {
                    div()
                        .w_40()
                        .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                cx.stop_propagation();
                                this.cancel_rename(window, cx);
                            }
                        }))
                        .child(Input::new(&rename.input).xsmall())
                },
            ))
            .child(
                div()
                    .id(("close", tab.id))
                    .flex_none()
                    .cursor_pointer()
                    .child(Icon::new(IconName::X).size_3())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.request_close(close.clone(), window, cx);
                    })),
            )
            .context_menu(move |menu, _, cx| Self::tab_menu(&workbench, id, menu, cx))
    }

    /// The button for a new tab, with the terminal and the agents that it can be.
    fn new_tab_menu(cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        Button::new("new-tab")
            .debug_selector(|| "new-tab".to_owned())
            .ghost()
            .small()
            .icon(IconName::Plus)
            .tooltip(crate::i18n::tr("New tab"))
            .dropdown_menu(move |menu, _, cx| Self::new_tab_entries(&workbench, menu, cx))
    }

    fn new_tab_entries(workbench: &WeakEntity<Self>, menu: PopupMenu, cx: &App) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let terminal = workbench.clone();
        let more = workbench.clone();
        let menu = menu.item(
            PopupMenuItem::new(crate::i18n::tr("New Terminal"))
                .icon(IconName::SquareTerminal)
                .on_click(move |_, window, cx| {
                    let _ = terminal.update(cx, |this, cx| this.open_shell_tab(window, cx));
                }),
        );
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
            Some(name) => menu.label(crate::i18n::trf("{} · Side chats", &[&name])),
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
        // Updating and installing agents, and the SSH hosts, are in the list of all of them.
        menu.separator()
            .item(
                PopupMenuItem::new(crate::i18n::tr("More…")).on_click(move |_, window, cx| {
                    let _ = more.update(cx, |this, cx| {
                        this.open_palette(palette::Kind::Agents, window, cx);
                    });
                }),
            )
    }

    /// The tabs as pills, with the button for a new one.
    pub(super) fn tab_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let terminals = self.workspace().tabs.len();
        let file = (self.overlay == Some(Overlay::File))
            .then(|| {
                self.files_here()
                    .position(|f| Some(f.id) == self.shown_file)
            })
            .flatten();
        let current = file.is_none().then_some(self.workspace().current);
        // A tab that is new or newly chosen is scrolled into view.
        let (at, current_tab) = file.map_or_else(
            || {
                let at = self.workspace().current;
                (at, self.workspace().tabs.get(at).map(|tab| tab.id))
            },
            |file| (terminals + file, self.shown_file),
        );
        if self.revealed_tab.replace(current_tab) != current_tab {
            self.tab_scroll.scroll_to_item(at);
        }
        let files = self.files_here().map(|file| self.file_pill(file, cx));
        let tabs = self
            .workspace()
            .tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| self.tab_pill(index, tab, current, cx));
        let asleep = self
            .workspace()
            .asleep
            .iter()
            .enumerate()
            .map(|(index, asleep)| {
                pill()
                    .id(("asleep", index))
                    .opacity(0.4)
                    .child(format!("zz {}", asleep.name))
                    .on_click(cx.listener(move |this, _, window, cx| this.wake(index, window, cx)))
            });
        div()
            .h_9()
            .flex_none()
            .flex()
            .items_center()
            .gap_1p5()
            .px_1p5()
            .text_sm()
            .border_b_1()
            .border_color(cx.theme().border)
            .children(self.bot_banner(cx))
            .child(
                div()
                    .id("tab-strip")
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    // The wheel moves along the tabs that do not fit.
                    .overflow_x_scroll()
                    .track_scroll(&self.tab_scroll)
                    .children(tabs)
                    .children(files)
                    .children(asleep),
            )
            .child(Self::new_tab_menu(cx))
            .child(Self::quick_button(cx))
            // What is let go past the last tab goes to the end.
            .child(div().id("tab-rest").flex_1().h_full().on_drop(cx.listener(
                |this, dragged: &Dragged, _, cx| {
                    this.move_tab(dragged.tab, usize::MAX, cx);
                },
            )))
            .child(
                button("toggle-side", IconName::PanelRight).on_click(cx.listener(
                    |this, _, window, cx| {
                        let side = this.side.unwrap_or(Side::Files);
                        this.toggle_side(side, window, cx);
                    },
                )),
            )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_title_bar_is_drawn_only_where_the_compositor_draws_none() {
        let client = gpui_kit::Decorations::Client {
            tiling: gpui_kit::Tiling::default(),
        };
        assert!(super::title_bar(client).is_some());
        assert!(super::title_bar(gpui_kit::Decorations::Server).is_none());
    }
}
