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
use gpui_kit::component::color_picker::{ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{Input, InputEvent, InputState, TextareaState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{
    Bot, ChatNotes, HomeChat, MemoryChange, Session, is_bot_opening, memory_facts, models,
    session_cache, sessions_where, soul_description,
};

use super::Workbench;
use super::bot_automations::{Form, Row, automations_of, mark_unheard};
use super::bot_extras::{self, Extras};
use super::bot_field;
use super::bot_github::GitHubPage;
use super::bot_item_list::ItemList;
use super::bot_memory::Edit;
use super::bot_memory::Topic;
use super::bot_share::SharePage;
use super::bot_soul;
use super::palette::SESSIONS;
use super::past::{Found, matches, time_ago};
use super::side::Side;
use super::sidebar::{avatar, small};
use super::sidebar_menu::entry;
use crate::i18n::{tr, trf};
use crate::status::{Status, session_file};

/// How many chats are listed before more are asked for, and how many each step adds.
const STEP: usize = 8;
/// How much of `SOUL.md` is read for the line that says what a bot is for.
const SOUL_BYTES: u64 = 16 * 1024;

/// Which part of the page is shown in place of the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PageView {
    Home,
    Memory,
    Settings,
    /// Parts of the settings.
    Agent,
    Permissions,
    Upkeep,
    Soul,
    GitHub,
    Share,
}

/// What is read for the page of one bot, and what is typed there.
pub(super) struct BotPage {
    /// The first paragraph of its soul.
    description: Option<String>,
    /// Its agent and model, as they are named.
    pub(super) agent: String,
    /// Absent while they are read.
    pub(super) chats: Option<Vec<Found>>,
    /// The names given to chats and those taken off the list, or why they cannot be read.
    notes: ChatNotes,
    filter: Entity<InputState>,
    steps: usize,
    /// Its memory, or why it cannot be read.
    pub(super) memory: Result<String, String>,
    pub(super) view: PageView,
    /// Its `SOUL.md` as it is edited in the settings.
    pub(super) soul: Option<bot_soul::SoulEdit>,
    /// What it watches on GitHub.
    pub(super) github: GitHubPage,
    /// What Google is for it, once its settings were shown.
    pub(super) google: Option<super::bot_connectors::GoogleOfBot>,
    /// What Telegram is for it.
    pub(super) telegram: super::bot_telegram::TelegramCard,
    /// What Feishu/Lark is for it.
    pub(super) lark: super::bot_lark::LarkCard,
    /// What Composio is for it.
    pub(super) composio: super::bot_composio::ComposioCard,
    /// What a copy of it holds.
    pub(super) share: SharePage,
    /// Whether the mascots are shown under its picture.
    pub(super) mascots: bool,
    /// Any color behind the mascot, apart from those offered.
    pub(super) mascot_color: Entity<ColorPickerState>,
    /// What a picture to be made shows.
    pub(super) description_of_look: Entity<InputState>,
    /// The field of its name in the settings.
    pub(super) name: Entity<InputState>,
    /// The field of a new fact.
    pub(super) add: Entity<InputState>,
    pub(super) edit: Option<Edit>,
    /// Those that run in its home, or why they cannot be read.
    pub(super) automations: Result<Vec<Row>, String>,
    /// Where results can be sent beside the bot's Chat.
    pub(super) channels: Vec<String>,
    /// The automation that is being written.
    pub(super) form: Option<Form>,
    /// The command that calls the webhook that was just made.
    pub(super) webhook: Option<String>,
    /// What of the card of the webhooks is open.
    pub(super) hooks: super::bot_automations::Card,
    /// The changes to the memory, newest first, and which one is unfolded.
    pub(super) history: Result<Vec<MemoryChange>, String>,
    pub(super) opened: Option<u64>,
    pub(super) topics: Vec<Topic>,
    /// The item that is unfolded, what is typed to it and which options are picked, each with its question.
    pub(super) item_open: Option<u64>,
    pub(super) item_input: Entity<TextareaState>,
    /// What has the keys of the open item.
    pub(super) item_focus: FocusHandle,
    /// The stop that Ctrl with the arrows has marked in the open item: an option, or the comment box after them.
    pub(super) marked: Option<usize>,
    /// What Look around is to look for.
    pub(super) look_focus: Entity<InputState>,
    pub(super) picked: Vec<(usize, String)>,
    /// What is chosen about the list of its items.
    pub(super) list: ItemList,
    /// The workers it started: the title of each, how far it is and its terminal.
    pub(super) workers: Vec<(String, &'static str, Option<u64>)>,
    /// Its tools and skills, and the field of a new tool.
    pub(super) extras: Extras,
    pub(super) tool_input: Entity<InputState>,
    /// What went wrong with the last change.
    pub(super) problem: Option<String>,
    _events: Subscription,
}

/// One row of the chats of a bot.
struct Chat<'a> {
    /// The tab it runs in, when it is open.
    tab: Option<usize>,
    /// Its record; a chat that has said nothing has none yet.
    found: Option<&'a Found>,
    status: Option<Status>,
    /// Its agent wanted the user, who has not looked since.
    unread: bool,
}

fn described(home: &Path) -> Option<String> {
    let mut soul = Vec::new();
    let file = fs::File::open(home.join("SOUL.md")).ok()?;
    file.take(SOUL_BYTES).read_to_end(&mut soul).ok()?;
    soul_description(&String::from_utf8_lossy(&soul))
}

/// What a chat is called: as the user named it, else by how it began.
pub(super) fn chat_title(session: Option<&Session>, notes: &ChatNotes, home: &Path) -> String {
    let named = |session: &Session| {
        notes
            .name(&session.id)
            .map(str::to_owned)
            .or_else(|| (!is_bot_opening(&session.title, home)).then(|| session.title.clone()))
    };
    session
        .and_then(named)
        .unwrap_or_else(|| tr("New chat").to_owned())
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

    /// The bot whose home is shown, with its page.
    pub(super) fn page_here(&self) -> Option<(&Bot, &BotPage)> {
        let bot = self.bot_here()?;
        Some((bot, self.bots.pages.get(&bot.folder)?))
    }

    pub(super) fn page_mut(&mut self) -> Option<&mut BotPage> {
        let folder = self.bot_here()?.folder.clone();
        self.bots.pages.get_mut(&folder)
    }

    /// A field in which Return does `run`.
    pub(super) fn enter_input(
        run: fn(&mut Self, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let input = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&input, window, move |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                run(this, window, cx);
            }
        })
        .detach();
        input
    }

    /// The comment box of the items: what is written in it is kept for the item.
    fn item_field(window: &mut Window, cx: &mut Context<Self>) -> Entity<TextareaState> {
        let input = bot_field::bot_field("", window, cx);
        cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if bot_field::sends(event) {
                this.send_item_words(window, cx);
            } else if matches!(event, InputEvent::Change) {
                this.keep_item_draft(cx);
            }
        })
        .detach();
        input
    }

    /// What Look around is to look for: kept on Return and when the field is left.
    fn look_focus_field(window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr(
                "PRs waiting on me, questions in #eng, issues due this week",
            ))
        });
        cx.subscribe_in(&input, window, |this, _, event, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.save_look_focus(cx);
            }
        })
        .detach();
        input
    }

    fn new_page(window: &mut Window, cx: &mut Context<Self>) -> BotPage {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search chats")));
        let events = cx.subscribe(&filter, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let add = Self::enter_input(Self::add_fact, window, cx);
        add.update(cx, |input, cx| {
            input.set_placeholder(tr("Remember something new…"), window, cx);
        });
        let name = Self::enter_input(Self::rename_from_settings, window, cx);
        let item_input = Self::item_field(window, cx);
        let mascot_color = cx.new(|cx| ColorPickerState::new(window, cx));
        cx.subscribe_in(&mascot_color, window, |this, _, event, window, cx| {
            let ColorPickerEvent::Change(color) = event;
            if let Some(color) = color {
                this.color_mascot(*color, window, cx);
            }
        })
        .detach();
        BotPage {
            google: None,
            telegram: super::bot_telegram::TelegramCard::default(),
            lark: super::bot_lark::LarkCard::default(),
            composio: super::bot_composio::ComposioCard::default(),
            channels: Vec::new(),
            mascots: false,
            mascot_color,
            description_of_look: cx
                .new(|cx| InputState::new(window, cx).placeholder(tr("Describe a look…"))),
            item_open: None,
            item_input,
            item_focus: cx.focus_handle(),
            marked: None,
            look_focus: Self::look_focus_field(window, cx),
            picked: Vec::new(),
            list: Self::new_item_list(window, cx),
            workers: Vec::new(),
            extras: Extras::default(),
            tool_input: bot_extras::tool_field(window, cx),
            description: None,
            agent: String::new(),
            chats: None,
            notes: ChatNotes::default(),
            filter,
            steps: 0,
            memory: Ok(String::new()),
            view: PageView::Home,
            soul: None,
            github: Self::new_github_page(window, cx),
            share: Self::new_share_page(window, cx),
            name,
            add,
            edit: None,
            automations: Ok(Vec::new()),
            form: None,
            webhook: None,
            hooks: super::bot_automations::Card::default(),
            history: Ok(Vec::new()),
            opened: None,
            topics: Vec::new(),
            problem: None,
            _events: events,
        }
    }

    /// Read what the page of the bot that is shown says; false when no bot is shown.
    pub(super) fn open_bot_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) else {
            return false;
        };
        self.bots
            .pages
            .entry(folder)
            .or_insert_with(|| Self::new_page(window, cx));
        self.read_bot_page(cx);
        true
    }

    /// Read the soul, the memory and, when they are listed, the chats again.
    pub(super) fn read_bot_page(&mut self, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let agent = self.agent_line(&bot);
        let mut automations = automations_of(self.bots.automations.as_ref(), &bot.home);
        // What cannot be told of Google is not held against a row.
        let google = self.settings.google.host();
        let google = google.map_or(true, |host| host.used_by(&bot.folder).is_some());
        if let Ok(rows) = &mut automations {
            mark_unheard(rows, google);
        }
        let workers = self.bots.automations.as_ref();
        let workers = workers.map_or_default(|store| crate::cli::workers_of(store, &bot.folder));
        self.read_items();
        self.read_facts(cx);
        self.read_memory_record(&bot);
        self.read_tidy(&bot);
        self.read_look(&bot.folder);
        self.read_github(&bot);
        self.read_share(&bot);
        self.read_extras(&bot);
        let Some(page) = self.bots.pages.get_mut(&bot.folder) else {
            return;
        };
        page.description = described(&bot.home);
        page.agent = agent;
        page.automations = automations;
        page.channels = crate::result_places::Channels::of_user(&bot.home).names();
        page.workers = workers;
        match ChatNotes::read(&bot.home) {
            Ok(notes) => page.notes = notes,
            Err(error) => page.problem = Some(format!("chats.toml: {error}")),
        }
        cx.notify();
        if self.side != Some(Side::BotChats) {
            return;
        }
        let places = self.distinct_history();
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
                if let Some(page) = this.bots.pages.get_mut(&bot.folder) {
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
        let (_, page) = self.page_here().expect("a page");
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
                .child(avatar(bot))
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
    pub(super) fn bot_home_panel(&self, cx: &Context<Self>) -> AnyElement {
        // The memory and the soul fill the panel with their own editors; the rest is as long as it is.
        let view = self.page_here().map(|(_, page)| page.view);
        if matches!(view, Some(PageView::Memory | PageView::Soul)) {
            return self.bot_home_content(cx).size_full().into_any_element();
        }
        div()
            .id("bot-home-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(self.bot_home_content(cx).w_full())
            .into_any_element()
    }

    fn bot_home_content(&self, cx: &Context<Self>) -> Div {
        let panel = div().flex().flex_col().gap_3().px_3().pt_2();
        let Some((bot, page)) = self.page_here() else {
            return panel;
        };
        if let Some(form) = &page.form {
            return panel.child(Self::automation_form(bot, page, form, cx));
        }
        match page.view {
            PageView::Home => {}
            PageView::Memory => return Self::bot_memory_panel(bot, page, cx),
            PageView::Settings
            | PageView::Agent
            | PageView::Permissions
            | PageView::Upkeep
            | PageView::Soul
            | PageView::GitHub
            | PageView::Share => {
                return panel.child(self.bot_settings_panel(bot, page, cx));
            }
        }
        let muted = cx.theme().muted_foreground;
        let description = page.description.clone().unwrap_or_else(|| {
            trf(
                "Ask {} anything. It remembers what matters across chats.",
                &[&bot.name],
            )
        });
        let header = self.bot_header(bot, page, cx);
        let line = |id: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.to_owned())
                .flex()
                .justify_between()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().sidebar_accent))
        };
        let soul = bot.home.join("SOUL.md");
        let soul =
            line("bot-soul")
                .child("SOUL.md")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.view_file(&soul, window, cx);
                }));
        let facts = page
            .memory
            .as_ref()
            .map_or_default(|text| memory_facts(text).len());
        let memory = line("bot-memory")
            .child(tr("Memory"))
            .child(div().text_color(muted).child(facts.to_string()))
            .on_click(
                cx.listener(|this, _, window, cx| this.show_page(PageView::Memory, window, cx)),
            );
        panel
            .child(header)
            .child(div().line_clamp(4).text_color(muted).child(description))
            .children(
                page.problem
                    .clone()
                    .map(|said| div().text_xs().text_color(cx.theme().danger).child(said)),
            )
            .children(Self::bot_project_section(bot, cx))
            .child(self.item_rows(bot, page, cx))
            .child(Self::bot_automations_section(
                bot,
                page,
                self.tidy_row(bot, cx)
                    .into_iter()
                    .chain(self.look_row(bot, cx))
                    .collect(),
                cx,
            ))
            .children(self.suggestions_section(bot, cx))
            .children(page.webhook.as_deref().map(|c| Self::webhook_note(c, cx)))
            .children(Self::webhooks_card(bot, page, cx))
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
                    .child(soul)
                    .child(memory),
            )
    }

    /// The picture and name of the bot, what it is at, and the way to its settings.
    fn bot_header(&self, bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let folder = bot.folder.clone();
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(avatar(bot).size_9().text_size(px(16.)))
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
                            .debug_selector(|| "bot-now".to_owned())
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(self.bot_now_line(bot, page)),
                    ),
            )
            .child(
                small("bot-gear", IconName::Settings)
                    .debug_selector(|| "bot-gear".to_owned())
                    .tooltip(|window, cx| Tooltip::new(tr("Bot settings…")).build(window, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_bot_settings(&folder, window, cx);
                    })),
            )
            .child(Self::bot_more(&bot.home, cx))
    }

    /// "Paused", "Running <automation>" or "Idle · next <time> · <automation>".
    fn bot_now_line(&self, bot: &Bot, page: &BotPage) -> String {
        if bot.settings.paused {
            return tr("Paused").to_owned();
        }
        let working: Vec<u64> = self
            .panes
            .values()
            .filter(|pane| {
                let status = pane.status_file.as_deref().and_then(Status::read);
                status == Some(Status::Working)
            })
            .filter_map(|pane| pane.session)
            .collect();
        let rows = page.automations.as_deref().unwrap_or_default();
        let now = Timestamp::now().as_second();
        super::bot_automations::quiet_line(rows, &working, now, &TimeZone::system())
    }

    /// The project the bot is bound to, with the way to its settings.
    fn bot_project_section(bot: &Bot, cx: &Context<Self>) -> Option<Div> {
        let project = bot.settings.project.as_deref()?;
        let name = project.file_name()?.to_string_lossy().into_owned();
        let folder = bot.folder.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(cx.theme().muted_foreground)
                        .child(tr("Project")),
                )
                .child(
                    div()
                        .id("bot-page-project")
                        .debug_selector(|| "bot-page-project".to_owned())
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .truncate()
                        .hover(|row| row.bg(cx.theme().sidebar_accent))
                        .child(name)
                        .tooltip(|window, cx| Tooltip::new(tr("Bot settings…")).build(window, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_bot_settings(&folder, window, cx);
                        })),
                ),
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
    fn bot_chats<'a>(&self, bot: &Bot, found: &'a [Found], notes: &ChatNotes) -> Vec<Chat<'a>> {
        let open: Vec<(usize, Option<String>, Option<Status>, bool)> = self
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
                (index, session, file.and_then(Status::read), tab.unread)
            })
            .collect();
        let of = |id: &str| open.iter().find(|(_, s, ..)| s.as_deref() == Some(id));
        let unrecorded = open
            .iter()
            .filter(|(_, session, ..)| {
                !found
                    .iter()
                    .any(|(_, f)| session.as_deref() == Some(f.id.as_str()))
            })
            .map(|&(tab, _, status, unread)| Chat {
                tab: Some(tab),
                found: None,
                status,
                unread,
            });
        let recorded = found.iter().map(|found| {
            let live = of(&found.1.id);
            Chat {
                tab: live.map(|(tab, ..)| *tab),
                found: Some(found),
                status: live.and_then(|(_, _, status, _)| *status),
                unread: live.is_some_and(|(.., unread)| *unread),
            }
        });
        let listed = recorded.filter(|chat| {
            chat.found
                .is_none_or(|(_, session)| !notes.removed(&session.id))
        });
        unrecorded.chain(listed).collect()
    }

    pub(super) fn bot_chats_panel(&self, cx: &Context<Self>) -> Div {
        let panel = div().size_full().flex().flex_col().gap_1().min_h_0();
        let Some((bot, page)) = self.page_here() else {
            return panel;
        };
        let muted = cx.theme().muted_foreground;
        let query = page.filter.read(cx).value().to_string();
        let searching = !query.trim().is_empty();
        let found = page.chats.as_deref().unwrap_or_default();
        let chats = self.bot_chats(bot, found, &page.notes);
        let matched: Vec<&Chat> = chats
            .iter()
            .filter(|chat| {
                !searching
                    || chat.found.is_some_and(|(_, session)| {
                        matches(session, &query)
                            || page.notes.name(&session.id).is_some_and(|name| {
                                name.to_lowercase().contains(&query.trim().to_lowercase())
                            })
                    })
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
            .map(|(at, chat)| self.bot_chat_row(at, bot, chat, &page.notes, cx));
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
                if let Some(page) = this.page_mut() {
                    page.steps += 1;
                    cx.notify();
                }
            }))
        });
        let fewer = stepped.then(|| {
            link("chats-fewer", tr("Show fewer").to_owned()).on_click(cx.listener(
                |this, _, _, cx| {
                    if let Some(page) = this.page_mut() {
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

    fn bot_chat_row(
        &self,
        at: usize,
        bot: &Bot,
        chat: &Chat,
        notes: &ChatNotes,
        cx: &Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let session = chat.found.map(|(_, session)| session);
        let home = HomeChat::read(&bot.home).and_then(|home| home.session);
        let title = match session {
            Some(s) if Some(&s.id) == home.as_ref() && notes.name(&s.id).is_none() => {
                tr("Home Chat").to_owned()
            }
            _ => chat_title(session, notes, &bot.home),
        };
        let said = session.map(|s| s.preview.clone()).filter(|p| !p.is_empty());
        let line = match chat.status {
            Some(Status::Working) => tr("Replying…").to_owned(),
            Some(Status::Waiting) => tr("Waiting for you").to_owned(),
            _ => said.unwrap_or_else(|| tr("No messages yet").to_owned()),
        };
        let age = session.map(|session| time_ago(session.modified, super::now()));
        let tab = chat.tab;
        let resumed = chat.found.cloned();
        let row = div()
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
                            .font_weight(if chat.unread {
                                FontWeight::BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .child(title),
                    )
                    .children(chat.unread.then(|| {
                        div()
                            .id(("chat-unread", at))
                            .debug_selector(move || format!("chat-unread-{at}"))
                            .flex_none()
                            .self_center()
                            .size(px(7.))
                            .rounded_full()
                            .bg(cx.theme().primary)
                            .tooltip(|window, cx| Tooltip::new(tr("Unread")).build(window, cx))
                    }))
                    .children(chat.status.map(|s| crate::look::status_mark(s, cx)))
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
            }));
        let id = chat.found.map(|(_, s)| s.id.clone());
        let in_use = id.is_some() && id == home;
        Self::with_chat_menu(row, id, tab, in_use, cx)
    }
}
