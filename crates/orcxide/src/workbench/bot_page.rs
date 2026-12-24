// The page of a bot in the right sidebar (its header, its soul and memory, its chats) and the banner that names it
// follow Orca (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/bots/BotPanelHeader.tsx
//   src/renderer/src/components/bots/BotChatsPanel.tsx
//   src/renderer/src/components/bots/BotChatTreeGroup.tsx
//   src/renderer/src/components/bots/BotNewChatMenuItems.tsx
//   src/renderer/src/components/bots/bot-chat-persona.tsx
//   src/renderer/src/components/bots/home-chat/BotHomeBanner.tsx
//   src/shared/bots/bot-chat-tree-view.ts (botChatListView)
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the home of a bot shows beside its terminals: who the bot is, and the chats it had.

use std::fs;
use std::io::Read as _;
use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Bot, is_bot_opening, models, session_cache, sessions_where, soul_description};

use super::Workbench;
use super::palette::SESSIONS;
use super::past::{Found, matches, time_ago};
use super::side::Side;
use super::sidebar::{badge, small};
use super::sidebar_menu::entry;
use crate::i18n::{tr, trf};
use crate::status::{Status, session_file};

/// How many chats are listed before more are asked for, and how many each step adds.
const STEP: usize = 8;
/// How much of `SOUL.md` is read for the line that says what a bot is for.
const SOUL_BYTES: u64 = 16 * 1024;

/// What is read for the page of one bot.
pub(super) struct BotPage {
    folder: String,
    /// The first paragraph of its soul.
    description: Option<String>,
    /// Its agent and model, as they are named.
    agent: String,
    /// Absent while they are read.
    chats: Option<Vec<Found>>,
    filter: Entity<InputState>,
    steps: usize,
    _events: Subscription,
}

/// One row of the chats of a bot.
struct Chat<'a> {
    /// The tab it runs in, when it is open.
    tab: Option<usize>,
    /// Its record; a chat that has said nothing has none yet.
    found: Option<&'a Found>,
    status: Option<Status>,
}

fn described(home: &Path) -> Option<String> {
    let mut soul = Vec::new();
    let file = fs::File::open(home.join("SOUL.md")).ok()?;
    file.take(SOUL_BYTES).read_to_end(&mut soul).ok()?;
    soul_description(&String::from_utf8_lossy(&soul))
}

impl Workbench {
    /// The bot whose home is shown.
    pub(super) fn bot_here(&self) -> Option<&Bot> {
        let path = self.workspace().path.as_ref()?;
        let shown = self.bots.enabled && self.bots.store.is_some();
        self.bots.list.iter().find(|bot| shown && &bot.home == path)
    }

    fn agent_line(&self, bot: &Bot) -> String {
        let launch = self.bot_launches().into_iter().find(|launch| {
            launch.key.as_deref() == Some(bot.settings.agent.as_str())
                || launch.name == bot.settings.agent
        });
        let agent = launch
            .as_ref()
            .map_or_else(|| bot.settings.agent.clone(), |launch| launch.name.clone());
        let Some(model) = &bot.settings.model else {
            return agent;
        };
        let known = launch.and_then(|launch| launch.id).map_or_default(models);
        let label = known.iter().find(|known| known.id == model);
        format!("{agent} · {}", label.map_or(model.as_str(), |m| m.name))
    }

    /// Read what the page of the bot that is shown says; false when no bot is shown.
    pub(super) fn open_bot_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(bot) = self.bot_here().cloned() else {
            return false;
        };
        if self
            .bots
            .page
            .as_ref()
            .is_none_or(|p| p.folder != bot.folder)
        {
            let filter = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search chats")));
            let events = cx.subscribe(&filter, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            });
            self.bots.page = Some(BotPage {
                folder: bot.folder,
                description: None,
                agent: String::new(),
                chats: None,
                filter,
                steps: 0,
                _events: events,
            });
        }
        self.read_bot_page(cx);
        true
    }

    /// Read the soul and, when they are listed, the chats again.
    pub(super) fn read_bot_page(&mut self, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let agent = self.agent_line(&bot);
        let Some(page) = self.bots.page.as_mut().filter(|p| p.folder == bot.folder) else {
            return;
        };
        page.description = described(&bot.home);
        page.agent = agent;
        cx.notify();
        if self.side != Some(Side::BotChats) {
            return;
        }
        let places = self.session_places();
        let home = bot.home.clone();
        let reading = cx.background_spawn(async move {
            let mut found: Vec<Found> = places
                .into_iter()
                .flat_map(|(account, roots)| {
                    let in_home = |session: &orcxide_core::Session| {
                        session.directory.as_deref() == Some(home.as_path())
                    };
                    sessions_where(&roots, SESSIONS, session_cache().as_deref(), in_home)
                        .into_iter()
                        .map(move |session| (account.clone(), session))
                })
                .collect();
            found.sort_by_key(|(_, session)| std::cmp::Reverse(session.modified));
            found
        });
        cx.spawn(async move |this, cx| {
            let found = reading.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(page) = this.bots.page.as_mut().filter(|p| p.folder == bot.folder) {
                    page.chats = Some(found);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The line of the soul and that of the agent, as the page says them.
    #[cfg(test)]
    pub(super) fn bot_page_says(&self, _: &App) -> (&str, &str) {
        let page = self.bots.page.as_ref().expect("a page");
        (page.description.as_deref().unwrap_or_default(), &page.agent)
    }

    /// The avatar and name of the bot in the row of tabs; a click opens its page.
    pub(super) fn bot_banner(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let bot = self.bot_here()?;
        let said = trf("Open {}'s page", &[&bot.name]);
        Some(
            div()
                .id("bot-banner")
                .debug_selector(|| "bot-banner".to_owned())
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .px_2()
                .py_0p5()
                .rounded_full()
                .border_1()
                .border_color(cx.theme().border)
                .cursor_pointer()
                .font_weight(FontWeight::MEDIUM)
                .child(badge(&bot.name))
                .child(div().max_w(px(140.)).truncate().child(bot.name.clone()))
                .tooltip(move |window, cx| Tooltip::new(said.clone()).build(window, cx))
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.side != Some(Side::BotHome) {
                        this.toggle_side(Side::BotHome, window, cx);
                    }
                })),
        )
    }

    /// Who the bot is, and the files that say it.
    pub(super) fn bot_home_panel(&self, cx: &Context<Self>) -> Div {
        let panel = div().size_full().flex().flex_col().gap_3().px_3().pt_2();
        let Some((bot, page)) = self.bot_here().zip(self.bots.page.as_ref()) else {
            return panel;
        };
        let muted = cx.theme().muted_foreground;
        let description = page.description.clone().unwrap_or_else(|| {
            trf(
                "Ask {} anything. It remembers what matters across chats.",
                &[&bot.name],
            )
        });
        let folder = bot.folder.clone();
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .child(badge(&bot.name).size_9().text_size(px(16.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(bot.name.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(page.agent.clone()),
                    ),
            )
            .child(
                small("bot-gear", IconName::Settings)
                    .debug_selector(|| "bot-gear".to_owned())
                    .tooltip(|window, cx| Tooltip::new(tr("Bot settings…")).build(window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.ask_bot_settings(&folder, window, cx);
                    })),
            )
            .child(Self::bot_more(&bot.home, cx));
        let file = |id: &'static str, name: &'static str| {
            let path = bot.home.join(name);
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().sidebar_accent))
                .child(name)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.view_file(&path, window, cx);
                }))
        };
        panel
            .child(header)
            .child(div().line_clamp(4).text_color(muted).child(description))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(muted)
                            .child(tr("Soul and memory")),
                    )
                    .child(file("bot-soul", "SOUL.md"))
                    .child(file("bot-memory", "MEMORY.md")),
            )
    }

    fn bot_more(home: &Path, cx: &Context<Self>) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        let home = home.to_owned();
        gpui_kit::component::button::Button::new("bot-more")
            .icon(IconName::Ellipsis)
            .xsmall()
            .compact()
            .tooltip(tr("More"))
            .dropdown_menu(move |menu, _, _| {
                let home = home.clone();
                menu.item(entry(&workbench, "Copy Path", move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(home.display().to_string()));
                }))
            })
    }

    /// The chats of the bot: those that are open and have no record yet, and then the recorded ones.
    fn bot_chats<'a>(&self, bot: &Bot, found: &'a [Found]) -> Vec<Chat<'a>> {
        let open: Vec<(usize, Option<String>, Option<Status>)> = self
            .workspace()
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| {
                tab.agent.is_some() && self.workspace().path.as_ref() == Some(&bot.home)
            })
            .map(|(index, tab)| {
                let file = tab.status_file.as_deref();
                let session = file.and_then(|f| fs::read_to_string(session_file(f)).ok());
                let session = session.map(|id| id.trim().to_owned());
                (index, session, file.and_then(Status::read))
            })
            .collect();
        let of = |id: &str| open.iter().find(|(_, s, _)| s.as_deref() == Some(id));
        let unrecorded = open
            .iter()
            .filter(|(_, session, _)| {
                !found
                    .iter()
                    .any(|(_, f)| session.as_deref() == Some(f.id.as_str()))
            })
            .map(|&(tab, _, status)| Chat {
                tab: Some(tab),
                found: None,
                status,
            });
        let recorded = found.iter().map(|found| {
            let live = of(&found.1.id);
            Chat {
                tab: live.map(|(tab, _, _)| *tab),
                found: Some(found),
                status: live.and_then(|(_, _, status)| *status),
            }
        });
        unrecorded.chain(recorded).collect()
    }

    pub(super) fn bot_chats_panel(&self, cx: &Context<Self>) -> Div {
        let panel = div().size_full().flex().flex_col().gap_1().min_h_0();
        let Some((bot, page)) = self.bot_here().zip(self.bots.page.as_ref()) else {
            return panel;
        };
        let muted = cx.theme().muted_foreground;
        let query = page.filter.read(cx).value().to_string();
        let searching = !query.trim().is_empty();
        let chats = self.bot_chats(bot, page.chats.as_deref().unwrap_or_default());
        let matched: Vec<&Chat> = chats
            .iter()
            .filter(|chat| {
                !searching
                    || chat
                        .found
                        .is_some_and(|(_, session)| matches(session, &query))
            })
            .collect();
        let shown = if searching {
            matched.len()
        } else {
            matched.len().min(STEP + page.steps * STEP)
        };
        let older = matched.len() - shown;
        let note = if page.chats.is_none() {
            Some(tr("Loading chats…"))
        } else if searching && matched.is_empty() {
            Some(tr("No chats match."))
        } else {
            chats
                .is_empty()
                .then(|| tr("New chats and automation runs will appear here."))
        };
        let rows = matched
            .iter()
            .take(shown)
            .enumerate()
            .map(|(at, chat)| self.bot_chat_row(at, bot, chat, cx));
        panel
            .child(
                div()
                    .px_2()
                    .pt_1()
                    .child(Input::new(&page.filter).small().cleanable(true)),
            )
            .children(note.map(|note| div().px_3().text_color(muted).child(note)))
            .child(
                div()
                    .id("bot-chats")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows)
                    .child(Self::more_chats(older, page.steps > 0 && !searching, cx)),
            )
    }

    /// The links that show more of the older chats, or fewer.
    fn more_chats(older: usize, stepped: bool, cx: &Context<Self>) -> Div {
        let link = |id: &'static str, label: String| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .cursor_pointer()
                .child(label)
        };
        let more = (older > 0).then(|| {
            let count = older.to_string();
            let label = if older > STEP {
                trf("Show 8 more · {} older", &[&count])
            } else {
                trf("Show {} older", &[&count])
            };
            link("chats-older", label).on_click(cx.listener(|this, _, _, cx| {
                if let Some(page) = &mut this.bots.page {
                    page.steps += 1;
                    cx.notify();
                }
            }))
        });
        let fewer = stepped.then(|| {
            link("chats-fewer", tr("Show fewer").to_owned()).on_click(cx.listener(
                |this, _, _, cx| {
                    if let Some(page) = &mut this.bots.page {
                        page.steps = 0;
                        cx.notify();
                    }
                },
            ))
        });
        div()
            .flex()
            .gap_3()
            .px_3()
            .py_1()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .children(more)
            .children(fewer)
    }

    fn bot_chat_row(&self, at: usize, bot: &Bot, chat: &Chat, cx: &Context<Self>) -> Stateful<Div> {
        let muted = cx.theme().muted_foreground;
        let session = chat.found.map(|(_, session)| session);
        let title = session
            .map(|session| session.title.as_str())
            .filter(|title| !is_bot_opening(title, &bot.home))
            .map_or_else(|| tr("New chat").to_owned(), str::to_owned);
        let said = session.map(|s| s.preview.clone()).filter(|p| !p.is_empty());
        let line = match chat.status {
            Some(Status::Working) => tr("Replying…").to_owned(),
            Some(Status::Waiting) => tr("Waiting for you").to_owned(),
            _ => said.unwrap_or_else(|| tr("No messages yet").to_owned()),
        };
        let age = session.map(|session| time_ago(session.modified, super::now()));
        let tab = chat.tab;
        let resumed = chat.found.cloned();
        div()
            .id(("bot-chat", at))
            .debug_selector(move || format!("bot-chat-{at}"))
            .flex()
            .flex_col()
            .mx_2()
            .px_2()
            .py_1p5()
            .rounded_md()
            .cursor_pointer()
            .hover(|row| row.bg(cx.theme().sidebar_accent))
            .when(tab == Some(self.workspace().current), |row| {
                row.bg(cx.theme().sidebar_accent)
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .children(chat.status.map(|s| crate::look::status_icon(s, cx)))
                    .children(
                        age.map(|age| div().flex_none().text_xs().text_color(muted).child(age)),
                    ),
            )
            .child(div().truncate().text_xs().text_color(muted).child(line))
            .on_click(cx.listener(move |this, _, window, cx| {
                // The open one is only shown; a closed one goes on in a new tab.
                if let Some(tab) = tab {
                    this.show_tab(tab, window, cx);
                } else if let Some((account, session)) = &resumed {
                    this.resume_session(account.as_deref(), session, window, cx);
                }
            }))
    }
}
