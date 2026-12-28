//! What is around the panes: the rail of icons, the row above the sidebar, the status bar and the tabs.
//!
//! The arrangement follows Orca (<https://github.com/stablyai/orca>), as seen running; no code of it is here.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, TitleBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::pane_drag::DraggedPane;
use super::pins::close_glyph;
use super::settings::Section;
use super::side::Side;
use super::tab_card::{Card, with_card};
use super::tabs::{Dragged, Named, Rename};
use super::tours::TourTarget;
use super::{
    Overlay, ShowActivity, ShowAutomations, ShowBrowser, ShowSettings, ShowSkills, ShowTasks, Tab,
    ToggleBoard, ToggleSidebar, Workbench,
};
use crate::groups::{Group, Item};
use crate::layout::{Direction, Id};

/// A square button with an icon.
pub(super) fn button(id: impl Into<ElementId>, icon: IconName) -> Stateful<Div> {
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
        .debug_selector(move || id.to_owned())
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
pub(super) fn title_bar(decorations: Decorations, named: bool) -> Option<TitleBar> {
    matches!(decorations, Decorations::Client { .. })
        .then(|| TitleBar::new().children(named.then_some("orcxide")))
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
            // Also where the compositor draws the title bar, so that it is always in one place.
            .child(Self::app_menu_button(cx))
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
            .children((!self.prefs.hidden.tasks).then(|| {
                entry(
                    "rail-tasks",
                    IconName::ListTodo,
                    shown(Overlay::Tasks),
                    Box::new(ShowTasks),
                    cx,
                )
            }))
            .children((!self.prefs.hidden.automations).then(|| {
                entry(
                    "rail-automations",
                    IconName::CalendarClock,
                    shown(Overlay::Automations),
                    Box::new(ShowAutomations),
                    cx,
                )
            }))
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
            // As on Orca's rail, while the list of workspaces is in front: Reveal current, then the board.
            .children(
                self.reveal_current_in_front()
                    .then(|| self.reveal_button(cx)),
            )
            .children(
                (self.prefs.board.available && !self.sidebar.hidden).then(|| self.board_entry(cx)),
            )
            .child(Self::help_menu(cx))
            .child(entry(
                "rail-settings",
                IconName::Settings,
                shown(Overlay::Settings),
                Box::new(ShowSettings),
                cx,
            ))
    }

    /// Whether the list of workspaces is in front, which a page in the place of the panes takes from it.
    const fn reveal_current_in_front(&self) -> bool {
        !self.sidebar.hidden
            && !matches!(
                self.overlay,
                Some(
                    Overlay::Activity
                        | Overlay::Tasks
                        | Overlay::Automations
                        | Overlay::Skills
                        | Overlay::Settings
                        | Overlay::Guide
                        | Overlay::SetupGuide
                )
            )
    }

    /// The button that opens the workspace board and closes it.
    fn board_entry(&self, cx: &Context<Self>) -> Stateful<Div> {
        let open = self.overlay == Some(Overlay::Board);
        let said = if open {
            "Close workspace board"
        } else {
            "Workspace board"
        };
        entry(
            "rail-board",
            IconName::Kanban,
            open,
            Box::new(ToggleBoard),
            cx,
        )
        .tooltip(move |window, cx| Tooltip::new(crate::i18n::tr(said)).build(window, cx))
    }

    /// The menu of help, as at the foot of Orca's sidebar.
    fn help_link(label: &'static str, url: &'static str) -> PopupMenuItem {
        PopupMenuItem::new(crate::i18n::tr(label)).on_click(move |_, _, cx| cx.open_url(url))
    }

    /// Start the program again, unless changes of a file would be lost by it.
    pub(super) fn restart(&mut self, cx: &mut Context<Self>) {
        let elsewhere = self
            .other_windows(cx)
            .iter()
            .any(|other| !other.workbench.read(cx).unsaved_files(cx).is_empty());
        if elsewhere || !self.unsaved_files(cx).is_empty() || !self.unsaved_on_hosts(cx).is_empty()
        {
            let said = crate::i18n::tr("Save your changes before restarting orcxide.");
            self.sidebar.report(said.to_owned());
            cx.notify();
            return;
        }
        self.save_souls(cx);
        self.keep_drafts(cx);
        self.remember();
        cx.restart();
    }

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
                let checklist = workbench.clone();
                let updates = workbench.clone();
                let restart = workbench.clone();
                menu.item(
                    PopupMenuItem::new(crate::i18n::tr("Keyboard shortcuts")).on_click(
                        move |_, window, cx| {
                            let _ = shortcuts.update(cx, |this, cx| {
                                this.open_settings_at(Section::Shortcuts, window, cx);
                            });
                        },
                    ),
                )
                .item(PopupMenuItem::new(crate::i18n::tr("Setup guide")).on_click(
                    move |_, window, cx| {
                        let _ = checklist.update(cx, |this, cx| {
                            this.show_setup_guide(None, window, cx);
                        });
                    },
                ))
                .item(PopupMenuItem::new(crate::i18n::tr("Onboarding")).on_click(
                    move |_, window, cx| {
                        let _ = onboarding.update(cx, |this, cx| {
                            this.show_onboarding(window, cx);
                        });
                    },
                ))
                .separator()
                .item(Self::help_link(
                    "Docs",
                    concat!(env!("CARGO_PKG_REPOSITORY"), "#readme"),
                ))
                .item(Self::help_link(
                    "Changelog",
                    concat!(env!("CARGO_PKG_REPOSITORY"), "/releases"),
                ))
                .item(Self::help_link("GitHub", env!("CARGO_PKG_REPOSITORY")))
                .separator()
                .item(
                    PopupMenuItem::new(crate::i18n::tr("Check for Updates")).on_click(
                        move |_, window, cx| {
                            let _ = updates.update(cx, |this, cx| {
                                this.check_for_updates_in_settings(window, cx);
                            });
                        },
                    ),
                )
                .item(
                    PopupMenuItem::new(crate::i18n::tr("Restart orcxide")).on_click(
                        move |_, _, cx| {
                            let _ = restart.update(cx, Self::restart);
                        },
                    ),
                )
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
                let groups = &self.workspace().groups;
                let palette = crate::terminal_view::shown_palette(&self.terminal, cx);
                let panes = card.bg(rgb(palette.background().to_u32()));
                let panes = if self.split_shown() {
                    panes.child(
                        div()
                            .size_full()
                            .child(self.group_tree(groups.layout(), cx)),
                    )
                } else {
                    panes
                        .children(groups.focused().map(|group| self.tab_bar(group, cx)))
                        .child(self.sole_body(shown, cx))
                };
                // The dashboard lies over the panes, beside the sidebar.
                let panes = match self.dashboard_drawer() {
                    Some(board) => panes
                        .relative()
                        .child(div().absolute().inset_0().child(board.clone())),
                    None => panes,
                };
                body.children(self.sidebar(cx))
                    .child(panes)
                    .children(self.side_panel(cx))
            })
    }

    /// What is under the only strip: tabs can be dragged to its edges, to split it, unless a page covers it.
    fn sole_body(&self, shown: Option<AnyElement>, cx: &Context<Self>) -> Div {
        let middle = self.middle(shown, cx);
        if self.covers() {
            div().flex_1().min_h_0().child(middle)
        } else {
            self.drop_body(self.workspace().groups.focused_id(), middle, cx)
        }
    }

    /// The status bar, and the card that opens from it over the window.
    pub(super) fn foot(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let card = self.usage_card(cx).map(IntoElement::into_any_element);
        let ports = self.ports_card(cx).map(IntoElement::into_any_element);
        let resources = self.resources_card(cx).map(IntoElement::into_any_element);
        let line = (!self.prefs.hidden.status_bar).then(|| self.status_bar(cx).into_any_element());
        line.into_iter()
            .chain(card)
            .chain(resources)
            .chain(ports)
            .chain(self.agent_updates_popups(cx))
            .collect()
    }

    /// The line at the foot of the window.
    pub(super) fn status_bar(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        div()
            .debug_selector(|| "status-bar".to_owned())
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
                    .children(self.agent_updates_segment(cx))
                    .children(self.floating_status(cx))
                    .children(self.blame_segment())
                    .children(self.pet_segment(cx))
                    .child(self.keep_awake_segment(cx))
                    .children(
                        (!self.prefs.hidden.status_ssh)
                            .then(|| self.hosts_segment(cx))
                            .flatten(),
                    )
                    .children(
                        (!self.prefs.hidden.status_resources).then(|| self.terminals_segment(cx)),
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
                    .children((!self.prefs.hidden.status_ports).then(|| {
                        div()
                            .id("status-ports")
                            .flex()
                            .items_center()
                            .gap_1()
                            .cursor_pointer()
                            .child(Icon::new(IconName::Plug).size_3())
                            .child(self.usage.ports().to_string())
                            .debug_selector(|| "status-ports".to_owned())
                            .tooltip({
                                let said = crate::i18n::trf(
                                    "Ports — {} workspace ports",
                                    &[&self.usage.ports().to_string()],
                                );
                                move |window, cx| Tooltip::new(said.clone()).build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_ports_card(window, cx);
                            }))
                    })),
            )
            .context_menu(self.usage_menu(cx))
    }

    /// How many terminals run, which opens the Resource Manager.
    fn terminals_segment(&self, cx: &Context<Self>) -> Stateful<Div> {
        let (terminals, orphans) = self.terminal_counts();
        div()
            .id("status-resources")
            .debug_selector(|| "status-resources".to_owned())
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .child(Icon::new(IconName::Cpu).size_3())
            .child(terminals.to_string())
            .children((orphans > 0).then(|| {
                div()
                    .text_color(cx.theme().warning)
                    .child(format!("({orphans})"))
            }))
            .tooltip(|window, cx| {
                Tooltip::new(crate::i18n::tr("Resource Manager")).build(window, cx)
            })
            .on_click(cx.listener(|this, _, window, cx| this.toggle_resources(window, cx)))
    }

    /// The line over a pane: what runs in it, and buttons to split it and close it.
    pub(super) fn pane_header(&self, pane: Id, cx: &Context<Self>) -> Stateful<Div> {
        let title = self
            .panes
            .get(&pane)
            .and_then(|p| {
                let own = p.title.clone();
                own.or_else(|| Some(p.view.read(cx).title().to_owned()))
            })
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| crate::i18n::tr("Terminal").to_owned());
        let renaming = self.renaming.as_ref();
        let renaming = renaming.filter(|r| r.of == Named::Pane(pane));
        let small = |id: (&'static str, u64), icon: IconName| button(id, icon).size_5();
        let dragged = DraggedPane {
            pane,
            title: title.clone().into(),
        };
        div()
            .id(("pane-header", pane))
            .debug_selector(move || format!("pane-header-{pane}"))
            // Not while its title is typed.
            .when(renaming.is_none(), |header| {
                header
                    .cursor_grab()
                    .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            })
            .h_6()
            .flex_none()
            .flex()
            .items_center()
            .gap_1p5()
            .px_1p5()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(Icon::new(IconName::SquareTerminal).size_3())
            .child(renaming.map_or_else(
                || div().flex_1().min_w_0().truncate().child(title),
                |rename| Self::name_field(rename, cx).flex_1(),
            ))
            .children(self.picture_chips(pane, cx))
            .children(
                self.workspace()
                    .tabs
                    .iter()
                    .find(|tab| tab.layout.panes().contains(&pane))
                    .filter(|tab| self.pane_chat_agent(tab, pane).is_some())
                    .map(|_| {
                        small(("chat-pane", pane), IconName::MessageSquare)
                            .debug_selector(|| "chat-pane".to_owned())
                            .tooltip(|window, cx| {
                                Tooltip::new(crate::i18n::tr("Switch to chat view"))
                                    .build(window, cx)
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.toggle_chat_of(pane, window, cx);
                            }))
                    }),
            )
            .child(
                small(("split-pane", pane), IconName::Rows2)
                    .relative()
                    .child(self.tour_anchor(TourTarget::SplitPane))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if let Some(tab) = this.tab_mut() {
                            tab.active = pane;
                        }
                        this.split(Direction::Down, window, cx);
                    })),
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

    /// The field a name is typed into; Escape leaves the name as it was.
    pub(super) fn name_field(rename: &Rename, cx: &Context<Self>) -> Div {
        div()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.cancel_rename(window, cx);
                }
            }))
            .child(Input::new(&rename.input).xsmall())
    }

    /// The tab at `index`, with its menu, at the place `place` of a group.
    fn tab_pill(
        &self,
        index: usize,
        tab: &Tab,
        (group, place): (&Group, usize),
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let shown = group.shown == Some(Item::Terminal(tab.id));
        let group = group.id;
        let title = self.tab_title(tab, index, cx);
        let status = tab.status;
        let unread = tab.unread;
        let close = tab.layout.panes();
        let id = tab.id;
        let renaming = self.renaming.as_ref().filter(|r| r.of == Named::Tab(id));
        let dragged = Dragged {
            item: Item::Terminal(id),
            title: title.clone().into(),
        };
        let workbench = cx.weak_entity();
        let over = SharedString::from(format!("tab-{id}"));
        let card = Card {
            title: title.clone().into(),
            description: None,
            program: self.tab_program(tab),
        };
        pill()
            .id(("tab", tab.id))
            .group(over.clone())
            .max_w_64()
            .overflow_hidden()
            .map(|pill| self.pill_look(pill, shown, group, cx))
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
                // On release, as in Orca: a press would leave the release to what comes under the pointer.
                .on_aux_click(cx.listener({
                    let close = close.clone();
                    move |this, event: &ClickEvent, window, cx| {
                        let pinned = this.workspace().tabs.iter().any(|t| t.id == id && t.pinned);
                        if event.is_middle_click() && !pinned {
                            this.request_close(close.clone(), window, cx);
                        }
                    }
                }))
            })
            .drag_over::<Dragged>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, dragged: &Dragged, window, cx| {
                this.move_item(dragged.item, group, place, window, cx);
            }))
            .drag_over::<DraggedPane>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, dragged: &DraggedPane, window, cx| {
                this.drop_pane_on_tab(dragged.pane, (group, place), id, window, cx);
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
                |rename| Self::name_field(rename, cx).w_40(),
            ))
            .children(
                (tab.color.as_deref())
                    .filter(|_| renaming.is_none())
                    .and_then(super::tab_color::dot),
            )
            .child(
                div()
                    .id(("close", tab.id))
                    .flex_none()
                    .cursor_pointer()
                    .child(close_glyph(tab.pinned, over))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.request_close(close.clone(), window, cx);
                    })),
            )
            // Not over the field in which the title is typed.
            .map(|pill| match renaming {
                None => with_card(pill, card, IconName::SquareTerminal),
                Some(_) => pill,
            })
            .context_menu(move |menu, window, cx| Self::tab_menu(&workbench, id, menu, window, cx))
    }

    /// How a tab looks that is shown by its group or not. With several groups, a line marks the one with the focus.
    pub(super) fn pill_look(
        &self,
        pill: Stateful<Div>,
        shown: bool,
        group: Id,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let marked = shown && self.split_shown() && self.workspace().groups.focused_id() == group;
        pill.when(shown, |this| this.bg(cx.theme().muted))
            .when(!shown, |this| this.text_color(cx.theme().muted_foreground))
            .when(marked, |this| {
                this.border_b_2().border_color(cx.theme().primary)
            })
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
            .dropdown_menu(move |menu, window, cx| {
                Self::new_tab_entries(&workbench, menu, window, cx)
            })
    }

    /// The tabs of a group as pills, with the button for a new one.
    pub(super) fn tab_bar(&self, group: &Group, cx: &Context<Self>) -> impl IntoElement + use<> {
        let id = group.id;
        // What is of the whole workspace stands in the first group only.
        let first =
            !self.split_shown() || self.workspace().groups.layout().panes().first() == Some(&id);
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
            .children(self.bot_banner(cx).filter(|_| first))
            .child(Self::scrolled_strip(
                id,
                self.strip(group, first, cx),
                &group.scroll,
                cx,
            ))
            .child(
                div()
                    .relative()
                    .child(Self::new_tab_menu(cx))
                    .child(self.tour_anchor(TourTarget::NewTab)),
            )
            .child(self.quick_button(id, cx))
            // What is let go past the last tab goes to the end.
            .child(
                div()
                    .id("tab-rest")
                    .debug_selector(move || format!("tab-rest-{id}"))
                    .flex_1()
                    .h_full()
                    .on_drop(cx.listener(move |this, dragged: &Dragged, window, cx| {
                        this.move_item(dragged.item, id, usize::MAX, window, cx);
                    }))
                    .on_drop(cx.listener(move |this, dragged: &DraggedPane, window, cx| {
                        this.pane_to_new_tab(dragged.pane, id, usize::MAX, window, cx);
                    })),
            )
            .children(self.split_shown().then(|| Self::group_menu(id, cx)))
            .children(self.has_side_button(id).then(|| {
                button("toggle-side", IconName::PanelRight).on_click(cx.listener(
                    |this, _, window, cx| {
                        let side = this.side.unwrap_or(Side::Files);
                        this.toggle_side(side, window, cx);
                    },
                ))
            }))
    }

    /// The pills of a group, scrolled to the one that is new or newly chosen.
    fn strip(&self, group: &Group, first: bool, cx: &Context<Self>) -> Stateful<Div> {
        if group.revealed.replace(group.shown) != group.shown
            && let Some(at) = group.items.iter().position(|&i| Some(i) == group.shown)
        {
            group.scroll.scroll_to_item(at);
        }
        let tabs = &self.workspace().tabs;
        let pills = group
            .items
            .iter()
            .enumerate()
            .filter_map(|(place, &item)| match item {
                Item::Terminal(id) => {
                    let (index, tab) = tabs.iter().enumerate().find(|(_, tab)| tab.id == id)?;
                    let pill = self.tab_pill(index, tab, (group, place), cx);
                    Some(pill.into_any_element())
                }
                Item::File(id) => {
                    let file = self.files_here().find(|file| file.id == id)?;
                    Some(self.file_pill(file, (group, place), cx).into_any_element())
                }
                Item::Diff | Item::Graph | Item::Browser => {
                    Some(self.view_pill(item, (group, place), cx).into_any_element())
                }
            });
        let asleep = self
            .workspace()
            .asleep
            .iter()
            .enumerate()
            .filter(|_| first)
            .map(|(index, asleep)| {
                pill()
                    .id(("asleep", index))
                    .opacity(0.4)
                    .child(format!("zz {}", asleep.name))
                    .on_click(cx.listener(move |this, _, window, cx| this.wake(index, window, cx)))
            });
        div()
            .id("tab-strip")
            .min_w_0()
            .flex()
            .items_center()
            .gap_1p5()
            // The wheel moves along the tabs that do not fit.
            .overflow_x_scroll()
            .track_scroll(&group.scroll)
            .children(pills)
            .children(asleep)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_title_bar_is_drawn_only_where_the_compositor_draws_none() {
        let client = gpui_kit::Decorations::Client {
            tiling: gpui_kit::Tiling::default(),
        };
        assert!(super::title_bar(client, true).is_some());
        assert!(super::title_bar(gpui_kit::Decorations::Server, true).is_none());
    }
}
