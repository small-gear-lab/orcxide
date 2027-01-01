// The Bots section of the sidebar, the card while there is no bot, and what opening and making a bot does follow Orca
// (https://github.com/stablyai/orca), commit 5958ef38f8c1:
//   src/renderer/src/components/sidebar/SidebarBotsSplit.tsx
//   src/renderer/src/components/bots/SidebarBotsSectionContent.tsx
//   src/renderer/src/components/bots/SidebarBotsEmptyState.tsx
//   src/renderer/src/components/bots/NewBotDialog.tsx
//   src/renderer/src/components/bots/BotRowContextMenu.tsx
//   src/renderer/src/components/bots/use-delete-bot.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The bots beside the projects: each has a home, shown as a workspace whose terminals are its chats.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui_kit::component::input::{InputState, TextareaState};

use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    BOT_NAME_MAX_LENGTH, BOT_PURPOSE_MAX_LENGTH, Bot, BotError, BotOffer, BotOffers, BotSettings,
    Bots, ImportApp, Permissions, Template, bot_kickoff,
};

use super::Workbench;
use super::bot_cards::offered_settings;
use super::bot_groups::Room;
use super::bot_page::BotPage;
use super::confirm::{Choice, Confirmation, Line, listed};
use super::dialog::button;
use super::sections::Section;
use super::sidebar::{Question, small};
use super::sidebar_menu::entry;
use crate::automations::Store;
use crate::cli::automation::store;
use crate::i18n::{tr, trf};
use crate::launch::{Launch, bots_of_user};

/// What happens with what is written to a bot while it works.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FollowUps {
    /// Typed at once, and read at the next step of the bot.
    Steer,
    /// Kept until the bot is done.
    Queue,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum IntroCard {
    #[default]
    None,
    /// It is owed, and shown until it is closed.
    Owed,
}

pub(super) struct Roster {
    /// The automations, to name those of a bot that is about to be deleted. `None` under test.
    pub(super) automations: Option<Store>,
    /// Where the homes of the bots are; absent without a home directory.
    pub(super) store: Option<Bots>,
    /// Where the tokens of the chat apps are kept.
    pub(super) keyring: orcxide_core::SecretTools,
    pub(super) telegram_api: String,
    pub(super) lark: super::bot_lark::LarkServers,
    pub(super) composio_api: String,
    pub(super) list: Vec<Bot>,
    /// The card on how bots work.
    pub(super) intro_card: IntroCard,
    /// Whether bots are shown at all.
    pub(super) enabled: bool,
    /// The setting "Queue follow-ups while a bot works".
    pub(super) follow_ups: FollowUps,
    pub(super) folded: bool,
    /// The faces on the heading of the folded section.
    pub(super) strip: super::bot_faces::Strip,
    /// The tallest the section was dragged to, in pixels.
    pub(super) height: Option<u16>,
    /// The field that searches the bots, while it is open.
    pub(super) search: Option<Entity<InputState>>,
    /// What the first paragraph of each soul says, by folder, to search it.
    pub(super) purposes: HashMap<String, String>,
    /// The pages of the bots that were shown, by folder: what is typed there stays.
    pub(super) pages: HashMap<String, BotPage>,
    /// What the dialog of a new bot says the bot is for.
    pub(super) purpose: Option<Entity<TextareaState>>,
    /// The template the bot that is asked for is made from.
    pub(super) template: Option<&'static Template>,
    /// The skills of the template that are left out.
    pub(super) skills_off: Vec<&'static str>,
    /// The list of templates, while it is open.
    pub(super) browser: Option<super::bot_templates::Browser>,
    /// The home under which other apps keep their bots; `None` under test.
    pub(super) apps_home: Option<std::path::PathBuf>,
    /// The app whose bots the dialog of a first bot offers to bring over, and how many.
    pub(super) nudge: Option<(ImportApp, usize)>,
    /// What the dialog of an import has chosen.
    pub(super) import: Option<super::bot_import::ImportAsk>,
    /// The project that the bot that is asked for is linked to.
    pub(super) new_project: Option<std::path::PathBuf>,
    /// What the dialog of a bot lets it do.
    pub(super) permissions: Option<Permissions>,
    /// The workspace that the bot being made takes over, and what it should do with it.
    pub(super) hand_over: Option<(std::path::PathBuf, String)>,
    /// The filter of the bots in "Hand to bot", when they are many.
    pub(super) hand_filter: Option<Entity<gpui_kit::component::input::InputState>>,
    /// The chats and workers listed under each bot, by folder.
    pub(super) trees: HashMap<String, Vec<super::bot_tree::ChatRow>>,
    /// The chats whose workers are listed, how often "Show more" was pressed for each, and the bots whose older
    /// chats are listed.
    pub(super) open_chats: std::collections::BTreeSet<String>,
    pub(super) steps: HashMap<String, usize>,
    pub(super) older_shown: std::collections::BTreeSet<String>,
    /// What each bot last had as the shown line of its workers, and whether only it listed them.
    /// The name that is typed in a row.
    pub(super) renaming: Option<super::bot_rename::Renaming>,
    pub(super) active_lines: std::collections::HashMap<String, (bool, Option<std::path::PathBuf>)>,
    /// The bots picked to act on together, and the one a range starts at.
    pub(super) selected: std::collections::BTreeSet<String>,
    pub(super) anchor: Option<String>,
    /// What the row of each bot says, by folder.
    pub(super) facts: HashMap<String, super::bot_row::Facts>,
    /// The automation results of each bot's Home Chat, by folder, and the rows that are open.
    pub(super) results: HashMap<String, super::bot_results::HomeNotes>,
    pub(super) opened_results: std::collections::BTreeSet<String>,
    /// Chats that were started for mail: where each reports, its bot's home and the name it gets once its
    /// conversation is known.
    pub(super) chat_names: Vec<(PathBuf, PathBuf, String)>,
    /// The tabs that hold a Home Chat: each is "Home", and leads its strip.
    pub(super) pinned_homes: std::collections::BTreeSet<u64>,
    /// The items of all bots, the last changed first.
    pub(super) items: Vec<orcxide_core::Item>,
    /// The items that a bot asked about since they were first read, to be told of; `None` until then, so that what was
    /// already asked is not told again.
    pub(super) newly_asked: Option<Vec<u64>>,
    /// When the owner was told of a run or a webhook, by what it was of; `None` until they were first read.
    pub(super) run_news: Option<std::collections::BTreeMap<String, i64>>,
    /// What GitHub said of the links of items, and when; nothing of one that could not be read.
    pub(super) linked: HashMap<String, (Option<crate::link_facts::Fact>, std::time::Instant)>,
    pub(super) reading_facts: bool,
    /// The folders, and how the bots are sorted.
    pub(super) layout: orcxide_core::FolderLayout,
    pub(super) groups: Vec<orcxide_core::Group>,
    /// The rooms of groups that have a window of their own, and the main window while there are some.
    pub(super) popped: super::bot_group_window::Popped,
    pub(super) main_window: Option<gpui_kit::AnyWindowHandle>,
    /// What is picked in the dialog of a folder or of a group.
    pub(super) picked: Vec<String>,
    /// The icon and the color that the dialog of a folder has chosen.
    pub(super) appearance: (String, Option<String>),
    pub(super) folder_fields: Option<super::bot_folders::FolderFields>,
    pub(super) generation: super::bot_generate::Generation,
    /// Who replies, as the dialog of a group has it.
    pub(super) reply: orcxide_core::ReplyMode,
    pub(super) room: Room,
    /// What was written to a group or an item and not sent.
    pub(super) drafts: super::bot_field::Drafts,
    /// The bot whose items are on screen, with the mark of them as they were opened.
    pub(super) items_looked: Option<(String, i64)>,
    /// The bot that was just made, whose first screen stands until it answers.
    pub(super) fresh: Option<String>,
    /// The tidy-up of the bots whose page was read, by folder.
    pub(super) tidies: HashMap<String, orcxide_core::Tidy>,
    /// The bot whose memory is being tidied.
    pub(super) tidying: Option<String>,
    /// What the bots whose looks were read found, by folder.
    pub(super) looks: HashMap<String, orcxide_core::Look>,
    /// The bots that are looking around.
    pub(super) looking: std::collections::BTreeSet<String>,
    /// The bot whose page is shown and what had been seen of its suggestions when it was opened.
    pub(super) seen: Option<(String, i64)>,
    /// The latest steps of the looks, by folder.
    pub(super) heard: HashMap<String, Vec<orcxide_core::LookStep>>,
    /// The bot whose running look shows its steps.
    pub(super) steps_of: Option<String>,
    /// The offer whose Details are unfolded: the folder of its proposer and its number.
    pub(super) open_offer: Option<(String, u64)>,
    /// When the looks left running by an earlier process were ended.
    pub(super) looks_closed: Option<i64>,
    /// What each bot proposes, by folder.
    pub(super) offers: HashMap<String, Vec<orcxide_core::BotOffer>>,
    /// The turns that run in chats of bots, by the status file of the chat.
    pub(super) turns: HashMap<std::path::PathBuf, super::bot_chat_cards::Turn>,
    /// The items of a plan that are not ticked, by the folder of the bot and the number of the card.
    pub(super) unticked: HashMap<(String, u64), std::collections::BTreeSet<usize>>,
    /// The sign-ins to Google that cards started, by the folder of the bot.
    pub(super) sign_ins: HashMap<String, super::bot_connector_cards::SignIn>,
    /// The card of a chat that is opened, by the folder of its bot and its number.
    pub(super) open_card: Option<(String, u64)>,
    /// The webhooks whose URL a card of a chat copied.
    pub(super) copied_hooks: HashSet<String>,
    /// What else the chats of the bots show, by the folder of the bot.
    pub(super) cards: HashMap<String, Vec<orcxide_core::ChatCard>>,
    /// The setups of Google that the chats show.
    pub(super) setups: super::bot_google_setup::Setups,
    /// The offer that the dialog of a new bot was opened from.
    pub(super) offer_edit: Option<OfferEdit>,
    /// What waits for the message box of a Home Chat.
    pub(super) unsent: Option<super::bot_look::Unsent>,
}

/// The dialog of a new bot as "Edit" of an offer opened it.
pub(super) struct OfferEdit {
    pub(super) proposer: String,
    pub(super) id: u64,
    /// Who proposed the bot.
    pub(super) origin: String,
    /// What it watches, does and reports.
    pub(super) lines: [Entity<TextareaState>; 3],
    /// What the dialog held when it was opened.
    pub(super) opened: Vec<String>,
}

/// The keyring of the desktop; tests must not reach the one of whoever runs them, and give their own.
fn keyring() -> orcxide_core::SecretTools {
    let mut tools = orcxide_core::SecretTools::default();
    if cfg!(test) {
        tools.secret_tool = "/nonexistent/secret-tool".into();
    }
    tools
}

/// Where Feishu and Lark are called; tests give a stand-in, and reach nothing otherwise.
fn lark_servers() -> super::bot_lark::LarkServers {
    let mut servers = super::bot_lark::LarkServers::default();
    if cfg!(test) {
        let nowhere = "http://127.0.0.1:9".to_owned();
        servers.api = Some(nowhere.clone());
        servers.accounts.feishu.clone_from(&nowhere);
        servers.accounts.lark = nowhere;
    }
    servers
}

/// Where Composio is called; tests give a stand-in, and reach nothing otherwise.
fn composio_api() -> String {
    let real = crate::composio::api();
    if cfg!(test) {
        "http://127.0.0.1:9"
    } else {
        real
    }
    .to_owned()
}

/// Where Telegram is called; tests give a stand-in.
fn telegram_api() -> String {
    let real = "https://api.telegram.org";
    if cfg!(test) {
        "http://127.0.0.1:9"
    } else {
        real
    }
    .to_owned()
}

impl Default for Roster {
    fn default() -> Self {
        Self {
            // Tests must not read or make the bots of whoever runs them.
            store: bots_of_user().filter(|_| !cfg!(test)),
            keyring: keyring(),
            telegram_api: telegram_api(),
            lark: lark_servers(),
            composio_api: composio_api(),
            automations: store().ok().filter(|_| !cfg!(test)),
            list: Vec::new(),
            enabled: true,
            intro_card: IntroCard::None,
            follow_ups: FollowUps::Steer,
            tidies: HashMap::new(),
            results: HashMap::new(),
            opened_results: std::collections::BTreeSet::new(),
            chat_names: Vec::new(),
            pinned_homes: std::collections::BTreeSet::new(),
            tidying: None,
            looks: HashMap::new(),
            looking: std::collections::BTreeSet::new(),
            looks_closed: None,
            open_offer: None,
            heard: HashMap::new(),
            steps_of: None,
            seen: None,
            unsent: None,
            offers: HashMap::new(),
            cards: HashMap::new(),
            turns: HashMap::new(),
            unticked: HashMap::new(),
            sign_ins: HashMap::new(),
            setups: super::bot_google_setup::Setups::default(),
            open_card: None,
            copied_hooks: HashSet::new(),
            offer_edit: None,
            folded: false,
            strip: super::bot_faces::Strip::default(),
            height: None,
            search: None,
            purposes: HashMap::new(),
            pages: HashMap::new(),
            purpose: None,
            template: None,
            new_project: None,
            skills_off: Vec::new(),
            browser: None,
            apps_home: std::env::home_dir().filter(|_| !cfg!(test)),
            import: None,
            nudge: None,
            permissions: None,
            facts: HashMap::new(),
            selected: std::collections::BTreeSet::new(),
            anchor: None,
            trees: HashMap::new(),
            open_chats: std::collections::BTreeSet::new(),
            steps: HashMap::new(),
            older_shown: std::collections::BTreeSet::new(),
            active_lines: std::collections::HashMap::new(),
            renaming: None,
            hand_over: None,
            hand_filter: None,
            items: Vec::new(),
            newly_asked: None,
            run_news: None,
            linked: HashMap::new(),
            reading_facts: false,
            layout: orcxide_core::FolderLayout::default(),
            groups: Vec::new(),
            popped: super::bot_group_window::Popped::new(),
            main_window: None,
            picked: Vec::new(),
            appearance: (orcxide_core::FOLDER_ICON.to_owned(), None),
            folder_fields: None,
            generation: super::bot_generate::Generation::new(),
            reply: orcxide_core::ReplyMode::default(),
            room: Room::default(),
            drafts: super::bot_field::Drafts::default(),
            items_looked: None,
            fresh: None,
        }
    }
}

impl Roster {
    pub(super) fn shown(&self) -> Option<&Bots> {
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
        BotError::PictureTooBig => tr("That image is over 10 MB.").to_owned(),
        BotError::PictureTooSmall => tr("That image is under 128 pixels on a side.").to_owned(),
        BotError::PictureUnreadable => tr("That image can’t be read. Try PNG or JPEG.").to_owned(),
        BotError::File(error) => error.clone(),
    }
}

impl Workbench {
    pub const fn set_bots_enabled(&mut self, enabled: bool) {
        self.bots.enabled = enabled;
    }

    /// What the bots without their own answer do, for the chats that start from now on.
    pub const fn set_bot_work_choices(&mut self, work: orcxide_core::WorkChoices) {
        if let Some(store) = &mut self.bots.store {
            store.set_work_choices(work);
        }
    }

    pub const fn set_bot_follow_ups(&mut self, queued: bool) {
        self.bots.follow_ups = if queued {
            FollowUps::Queue
        } else {
            FollowUps::Steer
        };
    }

    /// Read the bots again: the command line may have changed them.
    pub(super) fn read_bots(&mut self) {
        self.bots.list = self.bots.shown().map_or_default(Bots::list);
        self.bots.folded = self.bots.shown().is_some_and(Bots::folded);
        self.bots.height = self.bots.shown().and_then(Bots::section_height);
        self.read_items();
        self.read_layout();
        self.read_groups();
        self.read_bot_rows();
        self.read_work_intro();
    }

    /// Fold or open the section, for the next start too.
    /// Whether the section is folded.
    pub(super) const fn bots_folded(&self) -> bool {
        self.bots.folded
    }

    pub(super) fn fold_bots(&mut self, folded: bool) {
        self.bots.folded = folded;
        if let Some(Err(error)) = self.bots.shown().map(|store| store.set_folded(folded)) {
            self.sidebar.report(said(&error));
        }
    }

    /// The agents that a bot can run on: those of the catalog.
    pub(super) fn bot_launches(&self) -> Vec<Launch> {
        self.launches()
            .into_iter()
            .filter(|launch| {
                let id = launch.id;
                id.is_some_and(|id| orcxide_core::AGENTS.iter().any(|a| a.id == id))
            })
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
        self.open_home_chat(&bot, window, cx);
        self.focus_active(window, cx);
        self.refresh_side(window, cx);
    }

    /// What a click on the row of a bot does: show its workspace as it was left, else open its Home Chat.
    pub(super) fn open_bot_row(
        &mut self,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mark_bot_read(folder, cx);
        let bot = self.bots.list.iter().find(|bot| bot.folder == folder);
        let home = bot.map(|bot| bot.home.clone());
        let left = home.filter(|home| {
            let mut workspaces = self.workspaces.iter();
            workspaces.any(|w| w.path.as_ref() == Some(home) && !w.tabs.is_empty())
        });
        match left {
            Some(home) => self.show_workspace(Some(home), window, cx),
            None => self.open_bot(folder, window, cx),
        }
    }

    fn mark_bot_read(&mut self, folder: &str, cx: &mut Context<Self>) {
        if self.bots.layout.unread.contains(folder) {
            let folder = folder.to_owned();
            self.change_folders(
                move |layout| {
                    layout.unread.remove(&folder);
                },
                cx,
            );
        }
    }

    /// What starts the agent of `bot`, in the directory it works in, when it is installed.
    pub(super) fn bot_launch(&self, bot: &Bot) -> Option<Launch> {
        let agent = &bot.settings.agent;
        let mut launch = self.bot_launches().into_iter().find(|launch| {
            launch.key.as_deref() == Some(agent.as_str()) || &launch.name == agent
        })?;
        let directory = bot.settings.directory.clone();
        launch.directory = Some(directory.unwrap_or_else(|| bot.home.clone()));
        Some(launch)
    }

    /// A new chat of a bot in the workspace that is shown, which is its home.
    pub(super) fn start_bot_chat(
        &mut self,
        bot: &Bot,
        first: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.start_bot_chat_with(bot, first, None, window, cx)
    }

    /// The same, for a chat that takes the turn of a group chat first.
    pub(super) fn start_bot_chat_with(
        &mut self,
        bot: &Bot,
        first: Option<&str>,
        turn: Option<crate::structured::Turn>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(mut launch) = self.bot_launch(bot) else {
            self.sidebar
                .report(trf("{} is not installed", &[&bot.settings.agent]));
            // Its home is not left without a terminal.
            if self.workspace().tabs.is_empty() {
                self.open_shell_tab(window, cx);
            }
            cx.notify();
            return false;
        };
        launch.prompt = first.map(str::to_owned);
        crate::structured::into_bot_chat(&mut launch, &self.hook_program);
        if let Some(turn) = turn {
            crate::structured::add_turn(&mut launch.arguments, &turn);
            launch.head = launch.arguments.len();
        }
        self.start_agent(launch, window, cx);
        true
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
        let purpose = self
            .bots
            .purpose
            .as_ref()
            .map_or_default(|input| input.read(cx).value().to_string());
        if purpose.trim().chars().count() > BOT_PURPOSE_MAX_LENGTH {
            if let Some(field) = &mut self.sidebar.field {
                field.error = Some(
                    trf(
                        "An identity of at most {} characters",
                        &[&BOT_PURPOSE_MAX_LENGTH.to_string()],
                    )
                    .into(),
                );
            }
            cx.notify();
            return;
        }
        // The offer the dialog was opened from, with what was changed in it.
        let edited = self.edited_offer(&purpose, cx);
        let made = self.make_asked_bot(name, chosen, &purpose, edited.as_ref());
        match made {
            Some(Ok(bot)) => {
                self.start_made_bot(&bot, edited.as_ref(), window, cx);
                self.refresh_side(window, cx);
                // Asked for from the settings of Google, which had no bot to set it up with.
                if let Some(new_app) = self.bots.setups.for_new_bot.take() {
                    self.start_google_setup(&bot, "settings", new_app, window, cx);
                }
            }
            Some(Err(error)) => {
                if let Some(field) = &mut self.sidebar.field {
                    field.error = Some(error.into());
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

    /// The bot that the dialog asks for; nothing when no agent is chosen.
    fn make_asked_bot(
        &self,
        name: &str,
        chosen: Option<Launch>,
        purpose: &str,
        edited: Option<&(Bot, u64, BotOffer)>,
    ) -> Option<Result<Bot, String>> {
        self.bots.shown().zip(chosen).map(|(store, launch)| {
            let mut settings = BotSettings {
                agent: launch.key.unwrap_or_default(),
                model: self.sidebar.model.map(str::to_owned),
                effort: None,
                work: orcxide_core::OwnWork::default(),
                directory: None,
                permissions: self.bots.permissions,
                project: self.bots.new_project.clone(),
                paused: false,
                muted: false,
                notifications: orcxide_core::BotNotifications::default(),
                secret_grants: Vec::new(),
                items_stale: None,
            };
            if let Some((proposer, _, offer)) = edited {
                let own = offered_settings(proposer, offer);
                settings.notifications = own.notifications;
                settings.secret_grants = own.secret_grants;
                // A model that the choices do not have stays, on the agent it was proposed for.
                if settings.model.is_none() && settings.agent == offer.agent {
                    settings.model.clone_from(&own.model);
                }
                // The effort goes with the agent and the model it was proposed for.
                if settings.agent == offer.agent && settings.model == own.model {
                    settings.effort = own.effort;
                }
            }
            if let Some(template) = self.bots.template {
                // What still shows the template's line is kept in English, as the bot's own words are.
                let purpose = if purpose == tr(template.line) {
                    ""
                } else {
                    purpose
                };
                let automations = self.bots.automations.as_ref();
                return crate::bot_template::make(
                    store,
                    automations,
                    name,
                    settings,
                    purpose,
                    template,
                    &self.bots.skills_off,
                );
            }
            if let Some((_, _, offer)) = edited {
                return store
                    .create_with(name, settings, |name| offer.soul(name))
                    .map_err(|error| said(&error));
            }
            store
                .create_for(name, settings, purpose)
                .map_err(|error| said(&error))
        })
    }

    /// Show the new bot and start its first chat, which is told of the workspaces that are for it.
    fn start_made_bot(
        &mut self,
        bot: &Bot,
        edited: Option<&(Bot, u64, BotOffer)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut kickoff = bot_kickoff();
        kickoff.extend(self.bots.template.map(Template::kickoff));
        // A bot made for a workspace is told of it instead, which is its setup.
        let hand_over = self.bots.hand_over.take();
        if let Some((path, goal)) = &hand_over {
            kickoff = self.hand_over_words(path, goal);
        }
        let offered = edited.and_then(|(_, _, offer)| self.offered_workspaces(offer));
        if let Some((words, _)) = &offered {
            kickoff.clone_from(words);
        }
        self.give_a_mascot(&bot.folder);
        self.bots.browser = None;
        self.close_field(window, cx);
        self.fold_bots(false);
        self.read_bots();
        self.enter_workspace(Some(bot.home.clone()));
        // One made for workspaces is set up by taking them over.
        self.bots.fresh = (hand_over.is_none() && offered.is_none()).then(|| bot.folder.clone());
        let started = self.start_home_chat(bot, Some(&kickoff), window, cx);
        if started && let Some((path, _)) = &hand_over {
            self.keep_handed(path, &bot.folder);
        }
        if let Some((proposer, id, _)) = edited {
            let mut took = 0;
            if started && let Some((_, paths)) = offered {
                took = paths.len();
                for path in paths {
                    self.keep_handed(&path, &bot.folder);
                }
            }
            self.offer_was_made(proposer, *id, &bot.folder, took);
            self.read_cards();
        }
    }

    /// The proposer, the number and the offer that the dialog was opened from, as the dialog has it now.
    fn edited_offer(&self, purpose: &str, cx: &Context<Self>) -> Option<(Bot, u64, BotOffer)> {
        let edit = self.bots.offer_edit.as_ref()?;
        let proposer = self.bots.list.iter().find(|b| b.folder == edit.proposer)?;
        let offers = BotOffers::new(&proposer.home).list().ok()?;
        let mut offer = offers.into_iter().find(|offer| offer.id == edit.id)?;
        let [watches, does, reports] = edit
            .lines
            .each_ref()
            .map(|line| line.read(cx).value().trim().to_owned());
        // A cleared identity keeps the proposed one, which its other lines need.
        if !purpose.trim().is_empty() {
            purpose.trim().clone_into(&mut offer.purpose);
        }
        offer.watches = watches;
        offer.does = does;
        offer.reports = reports;
        Some((proposer.clone(), edit.id, offer))
    }

    pub(super) fn ask_new_bot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.bots.setups.for_new_bot = None;
        self.ask(Question::Bot, tr("Name"), window, cx);
        self.bots.hand_over = None;
        self.bots.offer_edit = None;
        self.sidebar.agent = self
            .bot_launches()
            .first()
            .map(|launch| launch.name.clone());
        self.sidebar.model = None;
        self.bots.permissions = None;
        self.bots.new_project = None;
        self.bots.template = None;
        self.bots.skills_off.clear();
        self.bots.nudge = self.import_nudge();
        self.bots.purpose = Some(cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 6)
                .placeholder(tr("Who it is and what it does"))
        }));
    }

    /// `name` with the first number that no bot holds, when a bot holds `name`.
    pub(super) fn free_bot_name(&self, name: &str) -> Option<String> {
        let taken = |name: &str| {
            let name = name.to_lowercase();
            self.bots.list.iter().any(|b| b.name.to_lowercase() == name)
        };
        if !taken(name) {
            return None;
        }
        (2..=self.bots.list.len() + 2)
            .map(|n| format!("{name} {n}"))
            .find(|name| !taken(name))
    }

    /// A new bot has one of the mascots for its picture, as in Orca.
    fn give_a_mascot(&mut self, folder: &str) {
        let given = self.bots.shown().map(|store| store.give_a_mascot(folder));
        if let Some(Err(error)) = given {
            self.sidebar.report(said(&error));
        }
    }

    /// Fill the dialog with what `template` proposes: a name no bot has, and what the bot is for.
    pub(super) fn choose_template(
        &mut self,
        template: Option<&'static Template>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bots.template = template;
        self.bots.skills_off.clear();
        let name = template.map_or_default(|template| {
            let shown = tr(template.name);
            self.free_bot_name(shown)
                .unwrap_or_else(|| shown.to_owned())
        });
        let purpose = template.map_or("", |template| tr(template.line));
        if let Some(field) = &self.sidebar.field {
            let input = field.input.clone();
            input.update(cx, |input, cx| input.set_value(name, window, cx));
        }
        if let Some(input) = self.bots.purpose.clone() {
            input.update(cx, |input, cx| input.set_value(purpose, window, cx));
        }
        cx.notify();
    }

    /// What a right click on the row of a bot offers.
    pub(super) fn bot_menu(
        workbench: &WeakEntity<Self>,
        folder: &str,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(this) = workbench.upgrade() else {
            return menu;
        };
        let this = this.read(cx);
        let Some(bot) = this.bots.list.iter().find(|bot| bot.folder == folder) else {
            return menu;
        };
        let home = bot.home.clone();
        let unread = this.is_unread(&home);
        let of = |run: fn(&mut Self, &str, &mut Window, &mut Context<Self>)| {
            let folder = folder.to_owned();
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                run(this, &folder, window, cx);
            }
        };
        let rename =
            entry(workbench, "Rename", of(Self::rename_bot_in_place)).icon(IconName::Pencil);
        let at = home.clone();
        let read = entry(
            workbench,
            if unread { "Mark Read" } else { "Mark Unread" },
            move |this, _, cx| this.mark_unread(&at, !unread, cx),
        )
        .icon(if unread {
            IconName::BellOff
        } else {
            IconName::Bell
        });
        let settings = entry(workbench, "Bot settings…", of(Self::open_bot_settings));
        let settings = settings.icon(IconName::Settings);
        let copy = entry(workbench, "Copy Path", move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(home.display().to_string()));
        })
        .icon(IconName::Copy);
        let delete =
            entry(workbench, "Delete bot", of(Self::ask_bot_deletion)).icon(IconName::Trash);
        let (paused, muted) = (bot.settings.paused, bot.settings.muted);
        let toggle = |label, icon, edit: fn(&mut BotSettings)| {
            let folder = folder.to_owned();
            entry(workbench, label, move |this, _, cx| {
                this.change_bot_settings(&folder, edit, cx);
            })
            .icon(icon)
        };
        let pause = if paused {
            toggle("Resume bot", IconName::Play, |settings| {
                settings.paused = false;
            })
        } else {
            toggle("Pause bot", IconName::Pause, |settings| {
                settings.paused = true;
            })
        };
        let mute = if muted {
            toggle("Unmute Notifications", IconName::BellRing, |settings| {
                settings.muted = false;
            })
        } else {
            toggle("Mute Notifications", IconName::BellMinus, |settings| {
                settings.muted = true;
            })
        };
        let at_window = bot.home.clone();
        let keys = vec![folder.to_owned()];
        let folders = this.folder_choices(&keys);
        let menu = Self::window_entries(workbench, &at_window, menu, window, cx);
        let menu = menu.separator().item(rename);
        let menu = Self::move_to_folder_menu(workbench, keys, folders, menu, window, cx);
        menu.item(settings)
            .item(pause)
            .separator()
            .item(copy)
            .item(read)
            .item(mute)
            .separator()
            .item(delete)
    }

    /// Change the settings of a bot as `edit` says, as its menu does.
    pub(super) fn change_bot_settings(
        &mut self,
        folder: &str,
        edit: impl FnOnce(&mut BotSettings),
        cx: &mut Context<Self>,
    ) {
        let done = self.bots.shown().map(|store| {
            let bot = store.get(folder)?;
            let mut settings = bot.settings;
            edit(&mut settings);
            store.change(folder, &bot.name, settings)
        });
        if let Some(Err(error)) = done {
            self.sidebar.report(said(&error));
        }
        self.read_bots();
        self.read_bot_page(cx);
        cx.notify();
    }

    /// Ask before a bot is deleted: what goes, what stays and what would be stopped.
    pub(super) fn ask_bot_deletion(
        &mut self,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((bot, losses, automations)) = self.losses_of(folder, cx) else {
            return;
        };
        let mut lines = vec![Line::Text(trf(
            "Its folder stays at {}, with its soul and memory.",
            &[&bot.home.display().to_string()],
        ))];
        lines.extend(losses);
        let title = trf("Delete {}?", &[&bot.name]);
        let delete = Choice::new("delete-bot", "Delete bot", true, move |this, window, cx| {
            this.delete_bot(&bot, &automations, window, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![delete], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// The bot of `folder`, what goes with it when it is deleted, and the names of its automations. None, having
    /// said why, when it cannot be deleted now.
    pub(super) fn losses_of(
        &mut self,
        folder: &str,
        cx: &mut Context<Self>,
    ) -> Option<(Bot, Vec<Line>, Vec<String>)> {
        let bot = self.bots.shown().and_then(|store| store.get(folder).ok())?;
        // Closing its terminals would close its files too.
        if self
            .files
            .iter()
            .any(|file| file.path.starts_with(&bot.home) && file.unsaved(cx))
        {
            self.sidebar.report(
                tr("Its folder has unsaved editor changes. Save or close them, then delete again.")
                    .to_owned(),
            );
            cx.notify();
            return None;
        }
        let panes: Vec<_> = self
            .workspaces
            .iter()
            .filter(|w| w.path.as_ref() == Some(&bot.home))
            .flat_map(|w| &w.tabs)
            .flat_map(|tab| tab.layout.panes())
            .collect();
        let mut lines = Vec::new();
        lines.extend(listed(
            "Running programs that will be stopped: {}",
            &self.running_in(&panes, cx),
        ));
        let automations = match self.automations_in(&bot.home) {
            Ok(automations) => automations,
            // What would be left behind cannot be named.
            Err(error) => {
                self.sidebar.report(error);
                cx.notify();
                return None;
            }
        };
        lines.extend(listed(
            "Its automations, which are removed: {}",
            &automations,
        ));
        let history = self
            .bots
            .shown()
            .map(|store| store.memory_history(&bot.folder));
        if history.is_some_and(|h| h.changes().is_ok_and(|changes| !changes.is_empty())) {
            let said = tr("The history of the changes to its memory is removed.");
            lines.push(Line::Text(said.to_owned()));
        }
        let open = self.bots.items.iter();
        let open: Vec<String> = open
            .filter(|item| item.bot == bot.folder && item.status.open())
            .map(|item| item.title.clone())
            .collect();
        lines.extend(listed("Its open items are canceled: {}", &open));
        let groups = self.bots.groups.iter();
        let groups: Vec<String> = groups
            .filter(|group| group.member(&bot.folder).is_some())
            .map(|group| group.name.clone())
            .collect();
        lines.extend(listed("It leaves its group chats: {}", &groups));
        let handed = self
            .bots
            .shown()
            .and_then(|store| store.handed().read().ok());
        let handed: Vec<String> = handed
            .into_iter()
            .flatten()
            .filter(|(_, folder)| *folder == bot.folder)
            .map(|(path, _)| path.display().to_string())
            .collect();
        lines.extend(listed(
            "It no longer holds these workspaces, which stay: {}",
            &handed,
        ));
        let signed: Vec<String> = crate::bot_tools::sign_ins(&bot.home).into_keys().collect();
        lines.extend(listed("Its tools are signed out: {}", &signed));
        let channels = crate::result_places::Channels::of_user(&bot.home).names();
        lines.extend(listed("Its channels are forgotten: {}", &channels));
        let apps: Vec<String> = self
            .chat_connections()
            .into_iter()
            .flat_map(|connections| connections.list())
            .filter(|connection| connection.bot == bot.folder)
            .map(|connection| format!("{} @{}", connection.app.name(), connection.handle))
            .collect();
        lines.extend(listed("Its chat app connections are removed: {}", &apps));
        let composio = crate::composio::Store(self.bots.keyring.clone());
        if composio.session(&bot.home).is_some() {
            lines.push(Line::Text(
                tr("Its app sign-ins at Composio are deleted.").to_owned(),
            ));
        }
        let google = crate::google::Host::of_user().ok();
        let google = google.and_then(|host| host.used_by(&bot.folder));
        let google: Vec<String> = google.into_iter().collect();
        lines.extend(listed("It can no longer use Google as {}", &google));
        Some((bot, lines, automations))
    }

    /// The names of the automations that run in `home`.
    fn automations_in(&self, home: &Path) -> Result<Vec<String>, String> {
        let Some(store) = &self.bots.automations else {
            return Ok(Vec::new());
        };
        let all = store.automations()?.into_iter();
        Ok(all
            .filter(|automation| automation.directory == home)
            .map(|automation| automation.name)
            .collect())
    }

    /// Delete the bot and the automations that the question named.
    pub(super) fn delete_bot(
        &mut self,
        bot: &Bot,
        automations: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // First, so that none is left to run without its bot.
        if !automations.is_empty()
            && let Some(Err(error)) = self.bots.automations.as_ref().map(|store| {
                store.change(|all| {
                    all.retain(|a| a.directory != bot.home || !automations.contains(&a.name));
                    Ok(())
                })
            })
        {
            self.sidebar.report(error);
            cx.notify();
            return;
        }
        let Some(removed) = self.bots.shown().map(|store| {
            let removed = store.remove(&bot.folder);
            if removed.is_ok()
                && let Err(error) = store.memory_history(&bot.folder).remove()
            {
                eprintln!("orcxide: the history of {}'s memory: {error}", bot.name);
            }
            let now = jiff::Timestamp::now().as_second();
            if removed.is_ok()
                && let Err(error) = store.items().cancel_all(&bot.folder, now)
            {
                eprintln!("orcxide: the items of {}: {error}", bot.name);
            }
            if removed.is_ok()
                && let Err(error) = store.groups().remove_bot(&bot.folder)
            {
                eprintln!("orcxide: the group chats of {}: {error}", bot.name);
            }
            if removed.is_ok()
                && let Err(error) = store.handed().remove_bot(&bot.folder)
            {
                eprintln!("orcxide: the workspaces of {}: {error}", bot.name);
            }
            if removed.is_ok()
                && let Err(error) = store.github().remove(&bot.folder)
            {
                eprintln!("orcxide: GitHub of {}: {error}", bot.name);
            }
            if removed.is_ok()
                && let Err(error) = store.tidies().remove(&bot.folder)
            {
                eprintln!("orcxide: the tidy-up of {}: {error}", bot.name);
            }
            if removed.is_ok()
                && let Err(error) = store.looks().remove(&bot.folder)
            {
                eprintln!("orcxide: the looks of {}: {error}", bot.name);
            }
            removed
        }) else {
            return;
        };
        match removed {
            Ok(home) => {
                let signed = crate::bot_tools::sign_ins(&bot.home).into_keys().collect();
                self.forget_sign_ins(bot, signed, cx);
                for name in crate::bot_tools::sign_ins(&bot.home).keys() {
                    let _ = crate::bot_tools::set_sign_in(&bot.home, name, None);
                }
                // The keyring can be slow.
                let channels = crate::result_places::Channels::of_user(&bot.home);
                let apps = self.chat_connections();
                let composio = crate::composio::Store(self.bots.keyring.clone());
                let composio_at = self.bots.composio_api.clone();
                let (gone, folder) = (home.clone(), bot.folder.clone());
                cx.background_spawn(async move {
                    channels.forget();
                    if let Some(Err(error)) = apps.map(|apps| apps.forget(&gone, &folder)) {
                        eprintln!("orcxide: the chat apps of {folder}: {error}");
                    }
                    let gone_apps =
                        crate::composio::forget(&composio_at, &composio, &gone, &folder);
                    if let Err(error) = gone_apps {
                        eprintln!("orcxide: Composio of {folder}: {error}");
                    }
                })
                .detach();
                // A bot that is made later with the same folder does not get its use of Google.
                if let Ok(google) = crate::google::Host::of_user()
                    && let Err(error) = google
                        .store
                        .set_bot(&bot.folder, None)
                        .and_then(|()| google.store.forget_setup_run(&bot.folder))
                {
                    eprintln!("orcxide: the use of Google by {}: {error}", bot.name);
                }
                self.drop_workspace(&home, window, cx);
            }
            Err(error) => self.sidebar.report(said(&error)),
        }
        self.read_bots();
        cx.notify();
    }

    /// The bots whose rows are shown: the folder and the home of each.
    pub(super) fn listed_bots(&self) -> Vec<(String, std::path::PathBuf)> {
        let shown = self.bots.shown().is_some() && !self.bots.folded;
        let list = self.bots.list.iter().filter(|_| shown);
        list.map(|bot| (bot.folder.clone(), bot.home.clone()))
            .collect()
    }

    /// The bots above the projects.
    pub(super) fn bots_section(&self, cx: &Context<Self>) -> Option<Div> {
        if !self.sections().bots {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        // A search shows its results although the section is folded.
        let folded = self.bots.folded && self.bots.search.is_none();
        let search = (!self.bots.list.is_empty()).then(|| {
            small("search-bots", IconName::Search)
                .debug_selector(|| "search-bots".to_owned())
                .tooltip(|window, cx| Tooltip::new(tr("Search bots")).build(window, cx))
                .on_click(cx.listener(|this, _, window, cx| this.toggle_bot_search(window, cx)))
        });
        let workbench = cx.weak_entity();
        let heading = div()
            .id("bots-heading")
            .debug_selector(|| "bots-heading".to_owned())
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
                    .children((!folded).then(|| self.collapse_all_button(cx)).flatten())
                    .child(
                        Icon::new(if folded {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        })
                        .size_3p5(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.fold_bots(!this.bots.folded);
                        cx.notify();
                    }))
                    .when(folded, |heading| heading.child(self.bot_faces(cx))),
            )
            .children(search)
            .child(self.bot_options_menu(cx))
            .child(self.new_bot_menu(cx))
            .context_menu(move |menu, window, cx| {
                Self::heading_menu(&workbench, Section::Bots, menu, window, cx)
            });
        // Until it is dragged, the projects keep most of the height.
        let section = div().flex().flex_col().flex_none();
        let section = match self.bots.height {
            Some(height) => section.max_h(px(f32::from(height))),
            None => section.max_h(relative(0.4)),
        };
        let section = section
            .relative()
            .pb_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .on_drag_move(cx.listener(Self::drag_bots_height))
            .child(heading);
        if folded {
            return Some(section);
        }
        if self.bots.list.is_empty() {
            return Some(section.child(Self::first_bot_card(cx)));
        }
        let query = self.bot_query(cx);
        let rows = self.bot_rows(&query, cx);
        let none = self.filter_hint(&query, !rows.is_empty(), cx);
        Some(
            section
                .children(self.bot_search_field(cx))
                .child(
                    div()
                        .id("bots-list")
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .gap_1()
                        .overflow_y_scroll()
                        .children(rows),
                )
                .children(none)
                .child(Self::bots_resize_handle(cx)),
        )
    }

    pub(super) fn bot_row(&self, number: usize, bot: &Bot, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let shown = self.workspace().path.as_ref() == Some(&bot.home);
        let folder = bot.folder.clone();
        let (menued, workbench) = (bot.folder.clone(), cx.weak_entity());
        let group = SharedString::from(format!("bot-row-{number}"));
        let fold = self.tree_fold(bot, &group, cx);
        let folds = fold.is_some();
        let end = self.bot_row_end(bot, cx);
        // Hovered, the arrow takes the place of the time; the count of what waits stays.
        let counted = self
            .bots
            .facts
            .get(&bot.folder)
            .is_some_and(|facts| facts.needing() > 0);
        let row = div()
            .id(("bot", number))
            .debug_selector(move || format!("bot-{number}"))
            .group(group.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .min_h(px(48.))
            .py(px(5.))
            .mx_2()
            .pl(px(5.))
            .pr_2p5()
            .rounded_lg()
            .cursor_pointer()
            .when(shown, |row| row.bg(cx.theme().sidebar_accent))
            .when(self.bots.selected.contains(&bot.folder), |row| {
                row.bg(cx.theme().sidebar_accent)
                    .border_1()
                    .border_color(cx.theme().primary)
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() > 1 && !event.modifiers().modified() {
                    this.rename_bot_in_place(&folder, window, cx);
                } else {
                    this.click_row(&folder, event.modifiers(), window, cx);
                }
            }))
            .when(bot.settings.paused, |row| row.opacity(0.6))
            .child(self.bot_picture(bot, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(self.row_name_field(&bot.folder, cx).unwrap_or_else(|| {
                                div()
                                    .truncate()
                                    .text_size(px(13.))
                                    .when(self.is_unread(&bot.home), |name| {
                                        name.font_weight(FontWeight::BOLD)
                                    })
                                    .child(bot.name.clone())
                                    .into_any_element()
                            }))
                            .when(bot.settings.muted, |line| {
                                let folder = bot.folder.clone();
                                line.child(
                                    div()
                                        .debug_selector(move || format!("muted-{folder}"))
                                        .flex_none()
                                        .text_color(muted)
                                        .child(Icon::new(IconName::BellOff).size_3()),
                                )
                            })
                            .children(self.new_suggestions(&bot.folder, cx)),
                    )
                    .children(self.bot_line(bot, cx)),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_end()
                    .min_w(px(14.))
                    .children(end.map(|end| {
                        div()
                            .when(folds && !counted, |end| {
                                end.group_hover(group.clone(), |end| end.opacity(0.))
                            })
                            .child(end)
                    }))
                    .children(fold),
            )
            .context_menu(move |menu, window, cx| {
                if Self::picked_with(&workbench, &menued, cx) {
                    return Self::batch_menu(&workbench, menu, window, cx);
                }
                Self::bot_menu(&workbench, &menued, menu, window, cx)
            });
        self.bot_card(bot, row, cx)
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

#[cfg(test)]
impl Workbench {
    pub(super) fn type_identity(
        &self,
        words: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.bots.purpose.clone().expect("the dialog of a new bot");
        input.update(cx, |input, cx| input.set_value(words, window, cx));
    }
}
