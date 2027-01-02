//! What is around the panes: the row above the sidebar, the status bar and the tabs.
//!
//! The arrangement follows Orca (<https://github.com/stablyai/orca>), as seen running. The order in which the line
//! over a pane takes its words is ported from its `src/shared/agent-status/presentation/pane-header-title.ts` at
//! commit 16eda7de0; no other code of it is here.
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Selectable as _, Sizable as _, TitleBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::Bot;

use super::pane_drag::DraggedPane;
use super::pins::close_glyph;
use super::side::Side;
use super::sidebar::avatar_of;
use super::sidebar::badge;
use super::tab_card::{Card, with_card};
use super::tabs::{Dragged, Named, Rename};
use super::tours::TourTarget;
use super::{Overlay, ShowActivity, ShowSettings, Tab, Workbench, tray_icon};
use crate::groups::{Group, Item};
use crate::layout::{Direction, Id, Node};
use crate::look::work_icon;
use crate::title_status::conversation_name;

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
/// that close, maximize and minimize it. With a tiling window manager there is none.
pub(super) fn title_bar(decorations: Decorations, named: bool, tiling: bool) -> Option<TitleBar> {
    (!tiling && matches!(decorations, Decorations::Client { .. }))
        .then(|| TitleBar::new().children(named.then_some("orcxide")))
}

/// The room the close button of a window without a title bar takes from what lies under it.
pub(super) const CLOSE_ROOM: f32 = 34.;

/// The group whose strip reaches the upper right corner.
fn top_right(node: &Node) -> Option<Id> {
    match node {
        Node::Pane(id) => Some(*id),
        Node::Split {
            direction,
            children,
            ..
        } => match direction {
            Direction::Right => children.last().and_then(top_right),
            Direction::Down => children.first().and_then(top_right),
        },
    }
}

impl Workbench {
    /// Whether the window goes without a title bar and draws its own close button.
    pub(super) const fn chromeless(&self) -> bool {
        self.prefs.tiling
    }

    /// Ask the compositor for no decorations of its own, or for them again, as the setting has changed.
    pub(super) fn follow_chrome(&mut self, window: &Window) {
        if self.prefs.asked_bare != self.chromeless() {
            self.prefs.asked_bare = self.chromeless();
            window.request_decorations(if self.prefs.asked_bare {
                WindowDecorations::Client
            } else {
                WindowDecorations::Server
            });
        }
    }

    /// The title bar, where the window draws one.
    pub(super) fn title_bar(&self, window: &Window, cx: &Context<Self>) -> Option<TitleBar> {
        let named = !self.prefs.hidden.app_name;
        title_bar(window.window_decorations(), named, self.chromeless()).map(|bar| {
            bar.on_close_window(cx.listener(|this, _, window, cx| this.close_pressed(window, cx)))
        })
    }

    /// What closing the window from the program does: to the tray, or away once nothing would be lost.
    pub(super) fn close_pressed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tray.leaving = tray_icon::Leaving::No;
        if !self.close_to_tray(window, cx) && self.may_close_window(window, cx) {
            window.remove_window();
        }
    }

    /// The only window control of the tiling mode, at the upper right.
    pub(super) fn window_close(&self, cx: &Context<Self>) -> Option<AnyElement> {
        self.chromeless().then(|| {
            button("window-close", IconName::Close)
                .debug_selector(|| "window-close".to_owned())
                .absolute()
                .top(px(7.))
                .right(px(8.))
                .hover(|close| {
                    close
                        .bg(cx.theme().danger)
                        .text_color(cx.theme().danger_foreground)
                })
                .tooltip(|window, cx| Tooltip::new(crate::i18n::tr("Close")).build(window, cx))
                .on_click(cx.listener(|this, _, window, cx| this.close_pressed(window, cx)))
                .into_any_element()
        })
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

    /// The one button at the foot of the rail, as Orca's when nobody is signed in: the gear, whose menu has the
    /// milestones that are left, the settings and the links of the project.
    pub(super) fn account_menu(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        gpui_kit::component::button::Button::new("rail-settings")
            .debug_selector(|| "rail-settings".to_owned())
            .icon(IconName::Settings)
            .ghost()
            .selected(self.overlay == Some(Overlay::Settings))
            .tooltip(crate::i18n::tr("Settings"))
            .dropdown_menu(move |menu, window, cx| {
                let milestones = workbench
                    .upgrade()
                    .and_then(|this| this.read(cx).milestones());
                let checklist = workbench.clone();
                let menu = menu.when_some(milestones, |menu, (done, total)| {
                    let label = format!("{}  {done}/{total}", crate::i18n::tr("Milestones"));
                    menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        let _ = checklist.update(cx, |this, cx| {
                            this.show_setup_guide(None, window, cx);
                        });
                    }))
                });
                menu.menu(crate::i18n::tr("Settings"), Box::new(ShowSettings))
                    .submenu(crate::i18n::tr("Resources"), window, cx, |menu, _, _| {
                        menu.item(Self::help_link(
                            "Docs",
                            concat!(env!("CARGO_PKG_REPOSITORY"), "#readme"),
                        ))
                        .item(Self::help_link(
                            "Changelog",
                            concat!(env!("CARGO_PKG_REPOSITORY"), "/releases"),
                        ))
                        .item(Self::help_link("GitHub", env!("CARGO_PKG_REPOSITORY")))
                    })
            })
    }

    /// The rail, the sidebar, and the panes floating as a card on the color of the sidebar.
    pub(super) fn body(
        &self,
        shown: Option<AnyElement>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Div {
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .relative()
            .child(crate::look::solid(
                self.rail(window, cx),
                cx.theme().sidebar,
                cx,
            ))
            .map(|body| {
                let card = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    // Margins and corners would be holes in a see-through window.
                    .when(!crate::look::see_through(cx), |card| {
                        card.my_1p5().mr_1p5().rounded_lg().border_1()
                    })
                    .border_color(cx.theme().border);
                // These are pages of their own, without the projects and the tabs.
                if matches!(
                    self.overlay,
                    Some(
                        Overlay::Tasks
                            | Overlay::Automations
                            | Overlay::Skills
                            | Overlay::Artifacts
                    )
                ) {
                    let page = card
                        .bg(cx.theme().background)
                        .when(self.chromeless(), |page| page.pt(px(CLOSE_ROOM)));
                    return body.child(page.child(self.middle(shown, cx)));
                }
                // The settings are a page of their own, with their sections at the left.
                if self.overlay == Some(Overlay::Settings) {
                    let page = card
                        .bg(cx.theme().background)
                        .when(self.chromeless(), |page| page.pt(px(CLOSE_ROOM)))
                        .child(self.middle(shown, cx));
                    let nav = Self::on_settings_escape(self.settings_nav(cx), cx);
                    return body
                        .child(crate::look::solid(nav, cx.theme().sidebar, cx))
                        .child(page);
                }
                let groups = &self.workspace().groups;
                let palette = crate::terminal_view::shown_palette(&self.terminal, cx);
                // In a see-through window the terminals fill themselves, and the rest fills what it covers.
                let panes = card.when(!crate::look::see_through(cx), |card| {
                    card.bg(rgb(palette.background().to_u32()))
                });
                let landed = self.nothing_here();
                let panes = if let Some(panel) = self.pending_panel(cx) {
                    panes.child(div().size_full().child(panel))
                } else if landed {
                    panes.child(div().size_full().child(self.middle(shown, cx)))
                } else if self.split_shown() {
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
                let beside = cx.theme().sidebar;
                let sidebar = self.sidebar(cx);
                let side = self.side_panel(cx).filter(|_| !landed);
                body.children(sidebar.map(|it| crate::look::solid(it, beside, cx)))
                    .child(panes)
                    .children(side.map(|it| crate::look::solid(it, beside, cx)))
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
            .when(crate::look::see_through(cx), |bar| {
                bar.bg(cx.theme().sidebar)
            })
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
                    .children(self.resume_offer_segment(cx))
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
        let (title, agent) = self.pane_title(pane, cx);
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
            .when(crate::look::see_through(cx), |header| {
                header.bg(cx.theme().background)
            })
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
            // Where Orca shows the logo of the agent, orcxide, which carries none, shows its badge.
            .child(self.agent_of_pane(pane).map_or_else(
                || {
                    Icon::new(IconName::SquareTerminal)
                        .size_3()
                        .into_any_element()
                },
                |agent| {
                    let selector = format!("pane-logo-{pane}: {agent}");
                    let badge = badge(super::bot_cards::agent_name(&agent)).size_4();
                    badge.debug_selector(move || selector).into_any_element()
                },
            ))
            .child(renaming.map_or_else(
                || {
                    let shown = div().min_w_0().truncate().child(title.clone());
                    shown.debug_selector(move || format!("pane-title-{pane}: {title}"))
                },
                |rename| Self::name_field(rename, cx).flex_1(),
            ))
            // The agent, where the title does not name it already.
            .children(agent.map(|agent| {
                let line = div().flex_none().opacity(0.7).child(agent.clone());
                line.debug_selector(move || format!("pane-agent-{pane}: {agent}"))
            }))
            .child(div().flex_1())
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

    /// The id of the agent of `pane`: that of its chat, of its tab, or the one that was typed into it.
    fn agent_of_pane(&self, pane: Id) -> Option<String> {
        let tabs = self.workspace().tabs.iter();
        let tab = tabs
            .filter(|tab| tab.layout.panes().contains(&pane))
            .find(|tab| self.agent_pane(tab) == Some(pane));
        let held = self.panes.get(&pane);
        let agent = self
            .chat_in(pane)
            .map(|chat| chat.agent.clone())
            .or_else(|| tab.and_then(Self::chat_agent))
            .or_else(|| held.and_then(|held| held.recognised.map(str::to_owned)))?;
        let base = agent
            .split_once(':')
            .map_or(agent.as_str(), |(base, _)| base);
        Some(base.to_owned())
    }

    /// Keep the name that the title of the terminal of `pane` now gives its conversation.
    pub(super) fn keep_conversation_name(&mut self, pane: Id, cx: &Context<Self>) {
        let held = self.panes.get(&pane);
        let launched = || {
            let tabs = self.workspaces.iter().flat_map(|w| &w.tabs);
            let tab = tabs
                .filter(|tab| held.is_some_and(|held| tab.status_file == held.status_file))
                .find(|tab| tab.layout.panes().contains(&pane))?;
            tab.agent.as_deref()?.split(':').next()
        };
        let Some(agent) = held.and_then(|held| held.recognised.or_else(launched)) else {
            return;
        };
        let name = held.and_then(|held| {
            let title = held.view.read(cx).title();
            conversation_name(title, agent, super::bot_cards::agent_name(agent)).map(str::to_owned)
        });
        if let Some(name) = name
            && let Some(held) = self.panes.get_mut(&pane)
        {
            held.conversation = Some(name);
        }
    }

    /// What the line over a pane says: its title and, for the pane of an agent, the agent where the title does not
    /// name it. In the order of Orca's `resolvePaneHeaderTitle`: the name the user gave, the task of a worker, the
    /// name of the conversation (of a chat, else the last one the terminal's title gave), that made of its prompt,
    /// and the agent's.
    pub(super) fn pane_title(&self, pane: Id, cx: &Context<Self>) -> (String, Option<String>) {
        let held = self.panes.get(&pane);
        let tab = self
            .workspace()
            .tabs
            .iter()
            .find(|tab| tab.layout.panes().contains(&pane));
        // A name of the whole tab is that of the pane whose agent it speaks for.
        let tab = tab.filter(|tab| self.agent_pane(tab) == Some(pane));
        let chat = self.chat_in(pane);
        let agent = chat
            .map(|chat| chat.agent.clone())
            .or_else(|| tab.and_then(Self::chat_agent))
            .or_else(|| held.and_then(|held| held.recognised.map(str::to_owned)))
            .map(|agent| {
                let base = agent
                    .split_once(':')
                    .map_or(agent.as_str(), |(base, _)| base);
                super::bot_cards::agent_name(base).to_owned()
            });
        let own = held.and_then(|held| held.title.clone());
        let title = own.or_else(|| {
            let Some(agent) = &agent else {
                return held.map(|held| held.view.read(cx).title().to_owned());
            };
            let made = self.agents.name_tabs;
            let made = tab
                .filter(|_| made)
                .and_then(|tab| self.inbox.titles.get(&tab.id));
            let task = held
                .and_then(|held| held.session)
                .and_then(|session| self.sidebar.tasks.get(&session));
            task.cloned()
                .or_else(|| chat.and_then(|chat| chat.named.clone()))
                .or_else(|| tab.and_then(|tab| tab.chat_name.clone()))
                .or_else(|| held.and_then(|held| held.conversation.clone()))
                .or_else(|| made.cloned())
                .or_else(|| Some(agent.clone()))
        });
        let title = title
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| crate::i18n::tr("Terminal").to_owned());
        let agent = agent.filter(|agent| !agent.eq_ignore_ascii_case(&title));
        (title, agent)
    }

    /// The bot whose chat the tab is: one of an agent in the bot's home.
    fn bot_of_tab(&self, tab: &Tab) -> Option<&Bot> {
        self.bot_here().filter(|_| Self::chat_agent(tab).is_some())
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

    /// The picture that the user gave the agent of `tab`.
    fn icon_of_tab(&self, tab: &Tab) -> Option<Div> {
        let url = crate::custom_agents::icon_of(&self.agents, tab.agent.as_deref()?)?;
        let id = tab.id;
        Some(
            div()
                .debug_selector(move || format!("tab-agent-icon-{id}"))
                .flex_none()
                .child(super::web_picture::agent_icon(url)),
        )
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
            .children(self.bot_of_tab(tab).map(|bot| {
                let selector = format!("tab-bot-{id}");
                let picture = avatar_of(bot, px(12.)).text_size(px(8.));
                picture
                    .debug_selector(move || selector)
                    .when(!shown, |picture| picture.opacity(0.7))
            }))
            .children(self.icon_of_tab(tab))
            // The picture of the bot or of the agent takes the place of that of a terminal, beside what it does.
            .children(status.map_or_else(
                || {
                    let terminal = || Icon::new(IconName::SquareTerminal).size_3p5().flex_none();
                    let pictured =
                        self.bot_of_tab(tab).is_some() || self.icon_of_tab(tab).is_some();
                    (!pictured).then(terminal)
                },
                |status| Some(work_icon(status, tab.status_file.as_deref(), cx)),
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
        Self::takes_files(div(), id, cx)
            .when(crate::look::see_through(cx), |bar| {
                bar.bg(cx.theme().background)
            })
            .h_9()
            .flex_none()
            .flex()
            .items_center()
            .gap_1p5()
            .px_1p5()
            .text_sm()
            .border_b_1()
            .border_color(cx.theme().border)
            .when(
                self.chromeless()
                    && self.shown_side().is_none()
                    && top_right(self.workspace().groups.layout())
                        .is_some_and(|corner| !self.split_shown() || corner == id),
                |row| row.pr(px(CLOSE_ROOM)),
            )
            .children(self.bot_banner(cx).filter(|_| first))
            .children(self.home_pill(group, cx))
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
            .children(self.group_menu(id, cx))
            .children(self.has_side_button(id).then(|| {
                button("toggle-side", IconName::PanelRight).on_click(cx.listener(
                    |this, _, window, cx| {
                        let side = this.side.unwrap_or(Side::Files);
                        this.toggle_side(side, window, cx);
                    },
                ))
            }))
    }

    /// The pill of the Home Chat of a bot, when this group has it.
    fn home_pill(&self, group: &Group, cx: &Context<Self>) -> Option<Div> {
        let tabs = &self.workspace().tabs;
        let (place, id) = group
            .items
            .iter()
            .enumerate()
            .find_map(|(place, &item)| match item {
                Item::Terminal(id) if self.bots.pinned_homes.contains(&id) => Some((place, id)),
                _ => None,
            })?;
        let (index, tab) = tabs.iter().enumerate().find(|(_, tab)| tab.id == id)?;
        let pill = self.tab_pill(index, tab, (group, place), cx);
        Some(
            div()
                .flex_none()
                .debug_selector(|| "home-tab".to_owned())
                .child(pill),
        )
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
                // It stands before the strip, where it is not scrolled away.
                Item::Terminal(id) if self.bots.pinned_homes.contains(&id) => None,
                Item::Terminal(id) => {
                    let (index, tab) = tabs.iter().enumerate().find(|(_, tab)| tab.id == id)?;
                    let pill = self.tab_pill(index, tab, (group, place), cx);
                    Some(pill.into_any_element())
                }
                Item::File(id) => {
                    let file = self.files_here().find(|file| file.id == id)?;
                    Some(self.file_pill(file, (group, place), cx).into_any_element())
                }
                Item::Diff | Item::Graph | Item::Browser | Item::Emulator => {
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
        assert!(super::title_bar(client, true, false).is_some());
        assert!(super::title_bar(client, true, true).is_none());
        assert!(super::title_bar(gpui_kit::Decorations::Server, true, false).is_none());
    }
}
