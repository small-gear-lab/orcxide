// The Bots section of the sidebar, the card while there is no bot, and what opening and making a bot does follow Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/sidebar/SidebarBotsSplit.tsx
//   src/renderer/src/components/bots/SidebarBotsSectionContent.tsx
//   src/renderer/src/components/bots/SidebarBotsEmptyState.tsx
//   src/renderer/src/components/bots/NewBotDialog.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The bots beside the projects: each has a home, shown as a workspace whose terminals are its chats.

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{BOT_NAME_MAX_LENGTH, Bot, BotError, BotSettings, Bots, bot_kickoff};

use super::Workbench;
use super::dialog::button;
use super::sidebar::{Question, badge, small};
use crate::i18n::{tr, trf};
use crate::launch::{Launch, bots_of_user};

pub(super) struct Roster {
    /// Where the homes of the bots are; absent without a home directory.
    pub(super) store: Option<Bots>,
    pub(super) list: Vec<Bot>,
    /// Whether bots are shown at all.
    pub(super) enabled: bool,
    folded: bool,
}

impl Default for Roster {
    fn default() -> Self {
        Self {
            // Tests must not read or make the bots of whoever runs them.
            store: bots_of_user().filter(|_| !cfg!(test)),
            list: Vec::new(),
            enabled: true,
            folded: false,
        }
    }
}

impl Roster {
    fn shown(&self) -> Option<&Bots> {
        self.store.as_ref().filter(|_| self.enabled)
    }
}

/// What went wrong with a bot, in the language of the window.
pub(super) fn said(error: &BotError) -> String {
    match error {
        BotError::NameTaken => tr("Another bot already has that name.").to_owned(),
        BotError::NameTooLong => trf(
            "A name of at most {} characters",
            &[&BOT_NAME_MAX_LENGTH.to_string()],
        ),
        BotError::NameHasControls => tr("Bot names cannot contain control characters").to_owned(),
        BotError::NoSuchBot(name) => trf("There is no bot {}", &[name]),
        BotError::File(error) => error.clone(),
    }
}

impl Workbench {
    pub const fn set_bots_enabled(&mut self, enabled: bool) {
        self.bots.enabled = enabled;
    }

    /// Read the bots again: the command line may have changed them.
    pub(super) fn read_bots(&mut self) {
        self.bots.list = self.bots.shown().map_or_default(Bots::list);
    }

    /// The agents that a bot can run on: those of the catalog.
    pub(super) fn bot_launches(&self) -> Vec<Launch> {
        self.launches()
            .into_iter()
            .filter(|launch| launch.id.is_some())
            .collect()
    }

    /// Show the home of a bot, and start its chat when it has none.
    pub(super) fn open_bot(&mut self, folder: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bots.shown().and_then(|store| store.get(folder).ok()) else {
            self.sidebar.report(trf("There is no bot {}", &[folder]));
            self.read_bots();
            cx.notify();
            return;
        };
        self.enter_workspace(Some(bot.home.clone()));
        if self.workspace().tabs.is_empty() {
            self.start_bot_chat(&bot, None, window, cx);
        } else {
            self.focus_active(window, cx);
        }
        self.refresh_side(window, cx);
    }

    /// A new chat of a bot in the workspace that is shown, which is its home.
    pub(super) fn start_bot_chat(
        &mut self,
        bot: &Bot,
        first: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let agent = &bot.settings.agent;
        let found = self
            .bot_launches()
            .into_iter()
            .find(|launch| launch.key.as_deref() == Some(agent.as_str()) || &launch.name == agent);
        let Some(mut launch) = found else {
            self.sidebar
                .report(trf("{} is not installed", &[&bot.settings.agent]));
            // Its home is not left without a terminal.
            if self.workspace().tabs.is_empty() {
                self.open_shell_tab(window, cx);
            }
            cx.notify();
            return;
        };
        launch.directory = Some(
            bot.settings
                .directory
                .clone()
                .unwrap_or_else(|| bot.home.clone()),
        );
        launch.prompt = first.map(str::to_owned);
        self.start_agent(launch, window, cx);
    }

    /// The bot whose home a new agent is started in: of the workspace that is shown, or of its directory.
    pub(super) fn bot_of(&self, directory: Option<&Path>) -> Option<Bot> {
        let store = self.bots.shown()?;
        let shown = self.workspace().path.as_deref();
        shown
            .and_then(|path| store.of_home(path))
            .or_else(|| store.of_home(directory?))
    }

    /// Make the bot that the dialog asks for, and start its first chat.
    pub(super) fn create_bot(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = self
            .bot_launches()
            .into_iter()
            .find(|launch| Some(&launch.name) == self.sidebar.agent.as_ref());
        let made = self.bots.shown().zip(chosen).map(|(store, launch)| {
            let settings = BotSettings {
                agent: launch.key.unwrap_or_default(),
                model: self.sidebar.model.map(str::to_owned),
                directory: None,
            };
            store.create(name, settings)
        });
        match made {
            Some(Ok(bot)) => {
                self.close_field(window, cx);
                self.bots.folded = false;
                self.read_bots();
                self.enter_workspace(Some(bot.home.clone()));
                self.start_bot_chat(&bot, Some(&bot_kickoff()), window, cx);
                self.refresh_side(window, cx);
            }
            Some(Err(error)) => {
                if let Some(field) = &mut self.sidebar.field {
                    field.error = Some(said(&error).into());
                }
            }
            None => {
                if let Some(field) = &mut self.sidebar.field {
                    field.error = Some(tr("Choose an agent that is installed.").into());
                }
            }
        }
        cx.notify();
    }

    pub(super) fn ask_new_bot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask(Question::Bot, tr("Name"), window, cx);
        self.sidebar.agent = self
            .bot_launches()
            .first()
            .map(|launch| launch.name.clone());
        self.sidebar.model = None;
    }

    /// The bots above the projects.
    pub(super) fn bots_section(&self, cx: &Context<Self>) -> Option<Div> {
        self.bots.shown()?;
        let muted = cx.theme().muted_foreground;
        let folded = self.bots.folded;
        let heading = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_4()
            .pt_2()
            .text_color(muted)
            .child(
                div()
                    .id("bots-fold")
                    .debug_selector(|| "bots-fold".to_owned())
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Bots"))
                    .child(
                        Icon::new(if folded {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .size_3p5(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.bots.folded = !this.bots.folded;
                        cx.notify();
                    })),
            )
            .child(
                small("new-bot", IconName::Plus)
                    .debug_selector(|| "new-bot".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.ask_new_bot(window, cx))),
            );
        let section = div()
            .flex()
            .flex_col()
            .flex_none()
            // The projects keep most of the height.
            .max_h(relative(0.4))
            .pb_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(heading);
        if folded {
            return Some(section);
        }
        if self.bots.list.is_empty() {
            return Some(section.child(Self::first_bot_card(cx)));
        }
        let rows = self
            .bots
            .list
            .iter()
            .enumerate()
            .map(|(number, bot)| self.bot_row(number, bot, cx));
        Some(
            section.child(
                div()
                    .id("bots-list")
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .gap_1()
                    .overflow_y_scroll()
                    .children(rows),
            ),
        )
    }

    fn bot_row(&self, number: usize, bot: &Bot, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let shown = self.workspace().path.as_ref() == Some(&bot.home);
        let status = self.agent_status(&bot.home);
        let folder = bot.folder.clone();
        div()
            .id(("bot", number))
            .debug_selector(move || format!("bot-{number}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .min_h(px(32.))
            .mx_2()
            .px_2()
            .rounded_lg()
            .cursor_pointer()
            .when(shown, |row| row.bg(cx.theme().sidebar_accent))
            .on_click(cx.listener(move |this, _, window, cx| this.open_bot(&folder, window, cx)))
            .child(badge(&bot.name))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(self.is_unread(&bot.home), |name| {
                        name.font_weight(FontWeight::BOLD)
                    })
                    .child(bot.name.clone()),
            )
            .children(status.map(|status| crate::look::status_icon(status, cx)))
            .children(
                self.age_of(&bot.home)
                    .map(|age| div().text_xs().text_color(muted).child(age)),
            )
            .into_any_element()
    }

    /// Before the first bot: a card to make one, or to turn bots off.
    fn first_bot_card(cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .mx_2()
            .mt_1()
            .p_2p5()
            .rounded_xl()
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Your AI teammate")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(tr("Assign tasks or schedule work.")),
            )
            .child(
                div()
                    .flex()
                    .gap_1()
                    .mt_1()
                    .child(
                        button("first-bot", tr("New bot"), true, cx)
                            .debug_selector(|| "first-bot".to_owned())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.ask_new_bot(window, cx)),
                            ),
                    )
                    .child(
                        button("skip-bots", tr("Skip"), false, cx)
                            .debug_selector(|| "skip-bots".to_owned())
                            .tooltip(|window, cx| {
                                Tooltip::new(tr("Turn off bots on this computer")).build(window, cx)
                            })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.turn_off_bots(window, cx)),
                            ),
                    ),
            )
    }
}
