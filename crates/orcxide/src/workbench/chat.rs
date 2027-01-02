// Stopping a working agent from its chat follows Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/native-chat/composer/controls/NativeChatComposerActions.tsx
//   src/renderer/src/components/native-chat/composer/submit/use-native-chat-composer-interrupt.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The conversation of the agent in a tab as a chat: read from its session file, answered through its terminal.

mod appearance;
pub(super) mod approval;
mod asides;
mod bot_rows;
mod branching;
mod ci;
pub(in crate::workbench) mod commands;
mod context_card;
mod context_menu;
mod details;
mod find;
mod first_look;
mod first_screen;
mod goal;
mod handoff;
mod html_preview;
pub(super) use find::FindInChat;
pub(super) use options::{DecreaseReasoningEffort, IncreaseReasoningEffort};
pub(in crate::workbench) mod host;
pub(super) mod idle;
mod insight;
mod issue_links;
mod link_card;
mod mail;
mod math;
mod mcp_tray;
pub(super) mod meters;
mod model_needs;
mod model_picker;
mod names;
pub(super) mod new_rows;
mod opened;
mod options;
pub(super) mod pasted_text;
pub(super) use options::EFFORTS;
mod panes;
pub(super) use panes::shows_as_chat;
mod paths;
mod place;
mod predict;
pub(super) mod progress;
pub(super) mod queue;
mod rail;
pub(super) mod recall;
mod receipts;
mod reply;
mod rewind;
mod sheet;
mod sign_in;
mod viewer;
pub(in crate::workbench) mod visuals;
mod workers;
mod workflow;
pub(super) use reply::Reply;
mod fold;
pub(in crate::workbench) mod rows;
mod runs;
mod started;
mod subagents;
mod tasks;
mod tools;
mod turns;

use crate::config::ChatWidth;
use crate::i18n::tr;
use crate::terminal_view::DraggedFile;
use crate::workbench::agent_input::Kept;
use crate::workbench::file_view::diagrams;
use orcxide_core::custom_commands;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{
    Message, Question, Roots, chat_modified, chat_transcript, chat_window, codex_questions_in,
    session_file_of,
};

pub(super) use host::forget;
use host::{OnHostChat, fetch};

use super::composer::{Composer, Written};
use super::dialog::button;
use super::question::Asked;
use super::{Id, Tab, Workbench};
use crate::status::{Status, session_file};
use crate::structured::Activity;

/// Between the two presses of Escape that stop `OpenCode`.
const SECOND_ESCAPE: Duration = Duration::from_millis(100);

/// The chat that is shown.
pub(super) struct Chat {
    pub(super) pane: Id,
    /// The id of the agent, and the account.
    pub(super) agent: String,
    pub(super) status_file: PathBuf,
    /// The bot whose chat this is.
    bot: Option<bot_rows::BotChat>,
    /// The agent was typed into the shell of the pane, and the chat goes when it leaves.
    typed: bool,
    /// Takes the keys of the chat when no field has them.
    focus: FocusHandle,
    /// Set when the agent runs on a host.
    pub(super) host: Option<OnHostChat>,
    pub(super) messages: Vec<Message>,
    /// The session file and when it was read last.
    read: Option<(PathBuf, SystemTime)>,
    pub(super) composer: Composer,
    /// What the session of Codex waits to be answered.
    pub(super) codex_asks: Vec<Question>,
    pub(super) asked: Option<Asked>,
    /// What the agent asks permission for, as its hook told it.
    approval: Option<approval::Approval>,
    /// The field in which what to do instead is typed on the card of a request.
    instead: Option<approval::Instead>,
    scroll: ScrollHandle,
    /// Whether the end is kept in sight; a reader who goes up keeps their place.
    following: bool,
    rail: rail::Rail,
    /// What the last right press was on.
    pressed: context_menu::Pressed,
    /// What is selected in the conversation, and where the selection ended.
    selected: Option<(String, Point<Pixels>)>,
    /// The words of each message that names files, with links to them.
    linked: Vec<Option<String>>,
    /// The picture that is enlarged over the chat.
    enlarged: Option<viewer::Place>,
    /// The pasted text that is looked at.
    pub(super) pasted: Option<pasted_text::Preview>,
    /// The picture that is large by itself.
    alone: Option<rows::Ready>,
    /// How the enlarged picture is looked at.
    looking: viewer::Looking,
    /// The workers that the agent of the chat started.
    workers: workers::Docked,
    /// What was answered on the cards of permission requests.
    receipts: Vec<receipts::Receipt>,
    /// The rows of tools that are open, by their calls.
    opened: HashSet<String>,
    /// The sub-agent whose own chat fills the place.
    pub(super) sheet: sheet::Sheet,
    /// The search, while it is open.
    find: Option<find::Find>,
    /// The task list of the agent and what it runs in the background.
    plan: Option<orcxide_core::Plan>,
    background: Vec<orcxide_core::Background>,
    /// The runs of its Workflow tool.
    workflows: workflow::Runs,
    /// The goal it pursues.
    goal: goal::Banner,
    /// How full its context is, and the usage limit it ran into.
    context: Option<orcxide_core::Context>,
    /// The model that answered last.
    model: Option<String>,
    /// The effort that was switched to here, of an agent that does not say which it has.
    effort: Option<String>,
    spent: Option<orcxide_core::UsageLimit>,
    /// The pictures of each message.
    pictures: Vec<Vec<rows::Drawn>>,
    /// How many of the last messages are read, and whether there are earlier ones.
    limit: usize,
    more: bool,
    /// How many messages there were when earlier ones were asked for.
    earlier: Option<usize>,
    /// When a compaction was sent for being idle, in seconds since 1970.
    pub(super) compacted_at: Vec<i64>,
    /// The title the agent gave its conversation.
    pub(super) named: Option<String>,
    /// Why its history can never be taken back, as of an older thread of Codex.
    unrewindable: Option<&'static str>,
    /// The checks of its pull requests.
    ci: ci::Watch,
    /// The MCP servers of a structured chat.
    tray: mcp_tray::Tray,
    /// What the agent of a structured chat reports of its context.
    card: context_card::Card,
    /// What the agent of a structured chat does in place of answering.
    pub(super) activity: Option<Activity>,
    /// When the turn of a structured chat that has not ended yet was told to stop.
    pub(super) stopping: Option<Instant>,
    sign_in: sign_in::SignIn,
    /// How far the next message of the chat is from being asked about.
    predicted: predict::Turn,
}

impl Chat {
    /// The id of the agent.
    pub(super) fn kind(&self) -> &str {
        self.agent.split(':').next().unwrap_or_default()
    }

    /// The agent was typed into the shell of the pane.
    const fn typed(&self) -> bool {
        self.typed
    }

    /// The transcript that was read last.
    fn transcript(&self) -> Option<&std::path::Path> {
        self.read.as_ref().map(|(file, _)| file.as_path())
    }

    /// Take what was read beside the conversation: the questions of Codex, and what the client of a structured
    /// chat says; a page to open.
    fn take_said(&mut self, said: Option<Said>, asks: Option<Vec<Question>>) -> Option<String> {
        self.codex_asks = asks.unwrap_or_default();
        let (mcp, report, activity, signed_out, tasks, goal, workflows) = said?;
        self.goal.told(goal);
        self.workflows.told(workflows);
        self.sheet.told(tasks);
        self.sign_in.told(signed_out);
        self.card.report = report;
        self.activity = activity;
        self.tray.told(mcp)
    }

    /// Show the conversation as it was read.
    fn show_read(
        &mut self,
        shown: orcxide_core::Shown,
        pictures: Vec<Vec<rows::Drawn>>,
        linked: Vec<Option<String>>,
        read: (PathBuf, SystemTime),
    ) {
        self.sheet.follow();
        self.show(shown, pictures);
        self.linked = linked;
        self.read = Some(read);
    }

    /// Whether a card asks for an answer.
    fn waits_for_answer(&self) -> bool {
        self.blocking_question() || self.approval.is_some() || !self.codex_asks.is_empty()
    }

    /// Whether a question holds the agent.
    fn blocking_question(&self) -> bool {
        self.asked.as_ref().is_some_and(Asked::blocks)
    }
}

/// When the first message of each row of the chat was said.
pub(super) fn row_times(chat: &Chat) -> Vec<Option<i64>> {
    let messages = &chat.messages;
    let folds = chat.folds();
    let rows = runs::rows(messages, chat.live(), &folds).into_iter();
    rows.map(|row| {
        let first = match row {
            runs::Row::One(at)
            | runs::Row::Run(at, _)
            | runs::Row::Plan(at, _)
            | runs::Row::Updates(at, _) => at,
            runs::Row::Changes(end) | runs::Row::Opened(end) => end.saturating_sub(1),
        };
        messages.get(first).and_then(|message| message.at)
    })
    .collect()
}

/// Which of what the settings can leave out of a chat is shown.
#[derive(Clone, Copy)]
struct Shown<'a> {
    visuals: bool,
    file_changes: bool,
    /// Whose pictures stand beside what they sent.
    bots: &'a [orcxide_core::Bot],
}

/// Orca's widths of the chat: none for one as wide as its place.
const fn chat_width(width: ChatWidth) -> Option<Rems> {
    match width {
        ChatWidth::Comfortable => Some(rems(46.)),
        ChatWidth::Wide => Some(rems(60.)),
        ChatWidth::Full => None,
    }
}

impl Workbench {
    /// Keep with the chat in `pane` what it knows of its bot.
    fn note_bot_chat(&mut self, pane: Id) {
        // By what was read before, so that a cleared chat does not bring the first screen back.
        self.end_first_screen(pane);
        let bot = self.bot_of_chat();
        if let Some(chat) = self.chat_mut(pane) {
            chat.bot = bot;
        }
    }

    /// What the chat of the shown workspace knows of its bot, when that is a bot's home.
    fn bot_of_chat(&self) -> Option<bot_rows::BotChat> {
        let bot = self.bot_here()?;
        let automations = self.bots.automations.as_ref();
        let automations = automations.and_then(|store| store.automations().ok());
        let prompts = automations
            .into_iter()
            .flatten()
            .filter(|automation| automation.directory == bot.home)
            .map(|automation| (automation.name, automation.prompt))
            .collect();
        Some(bot_rows::BotChat {
            name: bot.name.clone(),
            prompts,
        })
    }

    /// A chat of the agent in `pane`, which takes the place of the one in front.
    fn open_chat(
        &mut self,
        pane: Id,
        of: panes::OfPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let view = self.panes.get(&pane).map(|pane| pane.view.read(cx));
        let host = view.and_then(|view| view.host.clone());
        // The directory of the terminal of a host is not where its agent works.
        let directory = view
            .filter(|_| host.is_none())
            .and_then(crate::terminal_view::TerminalView::working_directory);
        let mut composer = Composer::new(directory, window, cx);
        composer.check_spelling(self.prefs.chat.composer_spellcheck, cx);
        self.give_message_draft(pane, &mut composer, window, cx);
        // What the pane was to be given goes after what was already written.
        if let Some(draft) = self.sidebar.unsent.remove(&pane) {
            composer
                .input
                .update(cx, |input, cx| input.set_value(draft, window, cx));
        }
        if !cx.has_global::<rows::ChatDiagrams>() {
            cx.set_global(rows::ChatDiagrams {
                view: cx.weak_entity(),
                drawn: diagrams::Drawn::default(),
            });
        }
        let receipts = receipts::read(&of.status_file);
        self.chat = Some(Chat {
            pane,
            receipts,
            agent: of.agent,
            status_file: of.status_file,
            bot: None,
            typed: of.typed,
            focus: cx.focus_handle(),
            host: host.map(OnHostChat::new),
            messages: Vec::new(),
            read: None,
            composer,
            codex_asks: Vec::new(),
            asked: None,
            approval: None,
            instead: None,
            scroll: ScrollHandle::new(),
            following: true,
            rail: rail::Rail::default(),
            pressed: context_menu::Pressed::default(),
            selected: None,
            linked: Vec::new(),
            enlarged: None,
            pasted: None,
            alone: None,
            looking: viewer::Looking::default(),
            workers: workers::Docked::default(),
            opened: HashSet::new(),
            sheet: sheet::Sheet::default(),
            find: None,
            goal: goal::Banner::default(),
            workflows: workflow::Runs::default(),
            plan: None,
            background: Vec::new(),
            context: None,
            model: None,
            effort: None,
            stopping: None,
            spent: None,
            pictures: Vec::new(),
            limit: rows::FIRST,
            more: false,
            earlier: None,
            compacted_at: Vec::new(),
            named: None,
            unrewindable: None,
            predicted: predict::Turn::Unseen,
            ci: ci::Watch::default(),
            tray: mcp_tray::Tray::default(),
            card: context_card::Card::default(),
            activity: None,
            sign_in: sign_in::SignIn::default(),
        });
    }

    /// Whether the agent of the tab keeps a conversation that can be shown as a chat.
    pub(super) fn can_chat(tab: &Tab) -> bool {
        let agent = Self::chat_agent(tab);
        let on_host = tab.host.is_some();
        let Some(status_file) = &tab.status_file else {
            return false;
        };
        crate::acp::marker(status_file).exists()
            || crate::structured::marker(status_file).exists()
            || agent.is_some_and(|agent| panes::shows_as_chat(&agent, on_host))
    }

    /// The agent of the tab, also one that was started on a host.
    pub(super) fn chat_agent(tab: &Tab) -> Option<String> {
        let on_host = || tab.host.as_ref()?.agent.clone();
        tab.agent.clone().or_else(on_host)
    }

    /// Where the sessions of the agent of the chat are.
    pub(super) fn chat_roots(&self, agent: &str) -> Option<Roots> {
        let account = agent.split_once(':').map(|(_, name)| name);
        self.session_places()
            .into_iter()
            .find(|(name, _)| name.as_deref() == account)
            .map(|(_, roots)| roots)
    }

    /// The custom commands of the project and of the plugins that the chat's Claude Code finds.
    pub(super) fn command_names(&self, agent: &str) -> Vec<(String, SharedString)> {
        let Some(chat) = self.chat.as_ref().filter(|_| agent == "claude") else {
            return Vec::new();
        };
        let found = if let Some(host) = &chat.host {
            host.commands.clone()
        } else {
            let Some(claude) = self.chat_roots(&chat.agent).map(|roots| roots.claude) else {
                return Vec::new();
            };
            custom_commands(&claude, chat.composer.directory())
        };
        found
            .into_iter()
            .map(|command| (command.name, command.description.into()))
            .collect()
    }

    /// Read the session again when it changed.
    pub(super) fn read_chat(&self, window: &Window, cx: &Context<Self>) {
        for pane in self.shown_chats() {
            self.read_chat_of(pane, window, cx);
        }
    }

    fn read_chat_of(&self, pane: Id, window: &Window, cx: &Context<Self>) {
        let Some(chat) = self.chat_in(pane) else {
            return;
        };
        let remote = chat.host.as_ref().map(OnHostChat::mirror);
        let there = chat.host.as_ref().map(|host| host.files.clone());
        let roots = self.chat_roots(&chat.agent);
        if roots.is_none() && remote.is_none() {
            return;
        }
        let agent = chat.agent.split(':').next().unwrap_or_default().to_owned();
        let (status_file, last) = (chat.status_file.clone(), chat.read.clone());
        let limit = chat.limit;
        let bare = self.prefs.chat.link_issue_numbers;
        let directory = there.as_ref().map_or_else(
            || chat.composer.directory().map(std::path::Path::to_path_buf),
            |files| files.directory.clone(),
        );
        let reading = cx.background_spawn(async move {
            // A chat over the protocol has a record of its own, which the file beside its status names.
            let record = std::fs::read_to_string(crate::acp::marker(&status_file)).ok();
            let agent = record.as_ref().map_or(agent, |_| "acp".to_owned());
            // A structured chat adds to the conversation what the agent has not written down yet.
            let structured = crate::structured::marker(&status_file).exists();
            let live = structured.then(|| crate::structured::live_file(&status_file));
            let is_live = |file: &std::path::Path| live.as_deref() == Some(file);
            let file = if let Some(record) = record {
                Some(record.trim())
                    .filter(|record| !record.is_empty())
                    .map(std::path::PathBuf::from)?
            } else if let Some((reach, ssh, mirror)) = &remote {
                fetch(reach, ssh, mirror, &status_file)?
            } else if let Some((file, _)) = last
                .as_ref()
                .filter(|(file, _)| !is_live(file) && (!structured || holds(file, &status_file)))
            {
                file.clone()
            } else {
                let kept = std::fs::read_to_string(session_file(&status_file)).ok();
                let found = kept.and_then(|id| session_file_of(roots.as_ref()?, &agent, id.trim()));
                // What is live stands alone until the agent has written something down.
                found.or_else(|| live.clone())?
            };
            let added = live.as_deref().and_then(chat_modified);
            let modified = added.into_iter().chain(chat_modified(&file)).max()?;
            if last.is_some_and(|(_, read)| read == modified) {
                return None;
            }
            let asks = (agent == "codex").then(|| codex_questions_in(&file));
            let mut shown = if is_live(&file) {
                orcxide_core::Shown::default()
            } else {
                chat_window(&agent, &file, limit)
            };
            let said = structured
                .then(|| add_structured(&mut shown, &status_file, roots.as_ref(), &agent, limit))
                .flatten();
            // The files that a host names are fetched, not looked for here.
            let pictures = if let Some((reach, ssh, _)) = &remote {
                host::pictures(reach, ssh, &status_file, &shown.messages)
            } else {
                rows::drawn(&shown.messages)
            };
            // The files that a host names are those of the host, which is asked for them when one is named.
            let listed = std::cell::OnceCell::new();
            let is_there = |path: &std::path::Path| {
                let Some(files) = &there else {
                    return path.is_file();
                };
                let listed: &Vec<String> = listed.get_or_init(|| host::files_there(files));
                let within = files.directory.as_deref();
                let within = within.and_then(|d| path.strip_prefix(d).ok()?.to_str());
                within.is_some_and(|within| listed.binary_search_by(|f| (**f).cmp(within)).is_ok())
            };
            let linked = directory.map_or_else(Vec::new, |directory| {
                let mut from = paths::Base::here(&directory);
                from.is_there = &is_there;
                if there.is_some() {
                    from.home = None;
                } else {
                    from.issues = issue_links::Repository::at(&directory)
                        .map(|of| issue_links::Repository { bare, ..of });
                }
                paths::linked_messages(&shown.messages, &from)
            });
            Some(((shown, pictures, linked), (file, modified), asks, said))
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some(((shown, pictures, linked), read, asks, said)) = reading.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.note_bot_chat(pane);
                if let Some(chat) = this.chat_mut(pane) {
                    // What was read before earlier messages were asked for does not answer that.
                    if chat.limit == limit {
                        chat.show_read(shown, pictures, linked, read);
                    }
                    if let Some(url) = chat.take_said(said, asks) {
                        cx.open_url(&url);
                    }
                    this.with_chat(pane, |this| this.read_question(window, cx));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The turn that was told to stop has ended.
    pub(super) fn follow_stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A first Escape is for the turn it was pressed in.
        if let Some(chat) = self.chat.as_mut().filter(|chat| !Self::works(chat)) {
            chat.composer.escape_armed = None;
        }
        let ended = |chat: &&mut Chat| chat.stopping.is_some() && !Self::works(chat);
        let Some(chat) = self.chat.as_mut().filter(ended) else {
            return;
        };
        chat.stopping = None;
        chat.composer.input.clone().update(cx, |input, cx| {
            input.set_placeholder(tr("Message the agent"), window, cx);
        });
        cx.notify();
    }

    /// Whether the agent of the chat is busy with a turn.
    pub(super) fn works(chat: &Chat) -> bool {
        Status::read(&chat.status_file) == Some(Status::Working)
    }

    /// Interrupt the turn of the agent with the key its own interface takes; false when it does not work.
    pub(super) fn stop_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(chat) = self.chat.as_ref().filter(|c| Self::works(c)) else {
            return false;
        };
        let Some(pane) = self.panes.get(&chat.pane) else {
            return false;
        };
        let reader = self.reader(Some(chat.kind()));
        if !pane.view.read(cx).type_to(&reader, &b"\x1b"[..]) {
            return false;
        }
        // `OpenCode` asks to be told twice; together the two would be one other key.
        let over_protocol = crate::acp::marker(&chat.status_file).exists();
        if chat_transcript(&chat.agent) == Some("opencode") && !over_protocol {
            let again = Written::Keys(b"\x1b".to_vec());
            let (pane, kind) = (chat.pane, chat.kind().to_owned());
            self.write_to(pane, &kind, vec![(SECOND_ESCAPE, again)], Kept::Nothing, cx);
        }
        // What waits is not for an agent that was stopped.
        self.pause_queue();
        if let Some(chat) = &mut self.chat
            && (over_protocol || crate::structured::marker(&chat.status_file).exists())
        {
            chat.stopping = Some(Instant::now());
            chat.composer.input.clone().update(cx, |input, cx| {
                input.set_placeholder(tr("Queue a message to run after the stop"), window, cx);
            });
        }
        cx.notify();
        true
    }

    /// The messages as they are shown: runs of calls folded, and after each turn what it changed.
    /// Say in the card of a link that was pressed in the terminal of `pane` where it leads, as Orca's does.
    pub(super) fn preview_terminal_link(&self, pane: Id, address: &str, cx: &mut Context<Self>) {
        let Some(view) = self.panes.get(&pane).map(|held| held.view.clone()) else {
            return;
        };
        if !self.prefs.chat.link_previews {
            return;
        }
        let asking = link_card::Asking {
            gh: self.gh_program.clone(),
            // Issues are asked for in the directory of the workspace, which is not one of a host.
            project: self.workspace().path.clone().filter(|path| path.is_dir()),
        };
        if let Some(card) = link_card::LinkCard::of(address, &asking, cx) {
            view.update(cx, |view, cx| {
                view.set_link_preview(address, card.into(), cx);
            });
        }
    }

    /// Where the cards of the links of `chat` ask GitHub; not in the directory of an agent on a host.
    fn link_asking(&self, chat: &Chat) -> link_card::Asking {
        let directory = chat.composer.directory().filter(|_| chat.host.is_none());
        link_card::Asking {
            gh: self.gh_program.clone(),
            project: directory.map(std::path::Path::to_path_buf),
        }
    }

    fn chat_rows(
        chat: &Chat,
        previews: Option<&link_card::Asking>,
        pulls: Option<&link_card::Asking>,
        found: Option<usize>,
        new: Option<usize>,
        shown: Shown<'_>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let working = chat.live();
        let now = progress::now();
        let folds = chat.folds();
        let mut new = new;
        let one = |index: usize| {
            let message = &chat.messages[index];
            if folds.nothing.contains(&index) {
                return div()
                    .child(bot_rows::nothing_to_report(index, cx))
                    .children(Self::turn_bar(chat, index, &folds, working, now, cx))
                    .into_any_element();
            }
            // What a setup card told the bot: the card itself shows the answer.
            if message.from_user && crate::google::setup::cards::told_by_a_card(&message.text) {
                return div().into_any_element();
            }
            let row = match &message.aside {
                Some(aside) => Self::aside_row(chat, index, aside, message, cx),
                None if message.tool => {
                    let row = Self::given_row(chat, index, message, cx)
                        .unwrap_or_else(|| Self::tool_row(chat, index, message, cx));
                    Self::with_browser_button(index, message, row, cx)
                }
                None => {
                    let pictures = chat.pictures.get(index).map_or(&[][..], Vec::as_slice);
                    let (words, quoted) = Self::said_words(chat, index, message, cx);
                    let words = &*words;
                    let parts = rows::Said {
                        words,
                        opens: Self::link_opener(cx),
                        previews: previews.cloned(),
                        enlarges: Self::picture_opener(index, cx),
                        quoted,
                        reply: (!message.text.is_empty()).then(|| Self::reply_button(index, cx)),
                        noting: Self::noting(chat.pane, cx),
                        shows_visuals: shown.visuals,
                        growing: working && index + 1 == chat.messages.len(),
                    };
                    let bots = shown.bots;
                    Self::said_of_bot(chat, index, message, (words, bots), cx, |words| {
                        let parts = rows::Said { words, ..parts };
                        Self::mail_card(chat, index, message, bots, cx)
                            .unwrap_or_else(|| rows::said_row(index, message, parts, pictures, cx))
                    })
                }
            };
            div()
                .rounded_md()
                .when(found == Some(index), |row| {
                    row.debug_selector(move || format!("found-{index}"))
                        .bg(cx.theme().accent)
                })
                .child(row)
                .children(Self::branch_actions(chat, index, cx))
                .children(Self::turn_bar(chat, index, &folds, working, now, cx))
                .into_any_element()
        };
        runs::rows(&chat.messages, working, &folds)
            .into_iter()
            .map(|row| {
                // The mark of what is new stands before the first row shown from there on.
                let marked = row
                    .end()
                    .is_some_and(|end| new.is_some_and(|new| new < end));
                if marked {
                    new = None;
                }
                let drawn = match row {
                    runs::Row::One(index) => one(index),
                    runs::Row::Run(start, end) => {
                        Self::run_row(chat, start, end, working, found, cx)
                    }
                    runs::Row::Changes(end) if shown.file_changes => {
                        Self::turn_changes(chat, end, cx)
                    }
                    runs::Row::Changes(_) => div().into_any_element(),
                    runs::Row::Opened(end) => Self::turn_pulls(chat, end, pulls, cx),
                    runs::Row::Plan(start, end) => Self::plan_card(chat, start, end, cx),
                    runs::Row::Updates(first, last) => {
                        let members: Vec<usize> = (first..=last)
                            .filter(|at| folds.updates.contains(at) && !folds.hidden.contains(at))
                            .collect();
                        Self::updates_row(chat, &members, found, &one, cx)
                    }
                };
                if !marked {
                    return drawn;
                }
                let mark = Self::new_rows_mark(cx);
                div().child(mark).child(drawn).into_any_element()
            })
            .collect()
    }

    /// The line under a message that says how long its turn took.
    fn turn_bar(
        chat: &Chat,
        index: usize,
        folds: &turns::Folds,
        working: bool,
        now: i64,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let words = progress::turn_line(&chat.messages, index, working, now)?;
        if folds.no_bar.contains(&index) {
            return None;
        }
        let line = div()
            .debug_selector(move || format!("turn-line-{index}"))
            .text_sm()
            .text_color(cx.theme().muted_foreground);
        let turn = folds
            .turns
            .get(&index)
            .zip(turns::key(&chat.messages[index]));
        let Some((&open, key)) = turn else {
            return Some(line.child(words));
        };
        let icon = if open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let button = Button::new(("turn-details", index))
            .debug_selector(move || format!("turn-details-{index}"))
            .ghost()
            .xsmall()
            .label(words)
            .child(Icon::new(icon).xsmall())
            .tooltip(tr("Toggle turn details"))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_row(&key, cx)));
        Some(line.flex().child(button))
    }

    /// The line at the end of a chat whose agent works and asks for nothing.
    fn chat_activity_bar(chat: &Chat, cx: &Context<Self>) -> Option<Div> {
        if !Self::works(chat) || chat.waits_for_answer() {
            return None;
        }
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let now = now.map_or(0, |now| u64::try_from(now.as_millis()).unwrap_or(u64::MAX));
        let agent = super::bot_cards::agent_name(chat.kind());
        let activity = chat.activity.as_ref();
        let words = progress::activity_line(
            &chat.messages,
            activity,
            agent,
            chat.stopping.is_some(),
            now,
        );
        let line = div()
            .debug_selector(|| "activity-line".to_owned())
            .text_sm()
            .text_color(cx.theme().muted_foreground);
        Some(line.child(words))
    }

    // Ported from `src/renderer/src/components/bots/home-chat/BotPausedBanner.tsx` of Orca
    // (https://github.com/stablyai/orca), commit ff0a65441. Copyright (c) 2026 Lovecast Inc., MIT License: see
    // licenses/orca-MIT.txt.
    /// Across the top of a paused bot's chat until it is resumed (Orca's `BotPausedBanner`).
    fn paused_banner(&self, cx: &Context<Self>) -> Option<Div> {
        let bot = self.bot_here().filter(|bot| bot.settings.paused)?;
        let folder = bot.folder.clone();
        let resume = button("bot-resume", tr("Resume"), false, cx)
            .debug_selector(|| "bot-resume".to_owned())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.change_bot_settings(&folder, |settings| settings.paused = false, cx);
            }));
        Some(
            div()
                .debug_selector(|| "bot-paused".to_owned())
                .w_full()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .text_xs()
                .border_b_1()
                .border_color(cx.theme().warning)
                .bg(cx.theme().warning.opacity(0.1))
                .child(
                    Icon::new(IconName::Pause)
                        .size_4()
                        .text_color(cx.theme().warning),
                )
                .child(div().flex_1().min_w_0().child(tr(
                    "Paused. Nothing runs for you until you turn it back on.",
                )))
                .child(resume),
        )
    }

    pub(super) fn chat_view(&self, chat: &Chat, cx: &Context<Self>) -> AnyElement {
        let pane = chat.pane;
        div()
            .id(("chat", pane))
            .debug_selector(|| "chat".to_owned())
            .key_context("NativeChat")
            .on_action(cx.listener(|this, _: &FindInChat, window, cx| {
                this.find_in_chat(window, cx);
            }))
            .track_focus(&chat.focus)
            .capture_any_mouse_down(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                this.chat_pressed(pane, cx);
                // What the press is on says so after this.
                if event.button == MouseButton::Right {
                    this.forget_pressed(pane);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .p_2()
            .gap_2()
            .map(|chat| self.chat_look(chat, cx))
            .items_center()
            .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let keys = &event.keystroke;
                if keys.key == "escape" && !keys.modifiers.modified() && this.close_pasted(cx) {
                    cx.stop_propagation();
                    return;
                }
                if !keys.modifiers.modified() && this.picture_key(&keys.key, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                let in_sheet = this.chat.as_ref().is_some_and(|c| c.sheet.open.is_some());
                if in_sheet && !keys.modifiers.modified() && keys.key == "escape" {
                    cx.stop_propagation();
                    this.open_subagent(None, window, cx);
                    return;
                }
                if keys.key == "down" && keys.modifiers.alt && !keys.modifiers.control {
                    cx.stop_propagation();
                    this.filter_prompts(window, cx);
                }
            }))
            .on_drop(cx.listener(move |this, dropped: &ExternalPaths, _, cx| {
                this.with_chat(pane, |this| this.attach(dropped.paths(), cx));
            }))
            // A file of the explorer.
            .drag_over::<DraggedFile>(|style, _, _, cx| style.bg(cx.theme().drop_target))
            .on_drop(cx.listener(move |this, dragged: &DraggedFile, _, cx| {
                this.with_chat(pane, |this| this.attach(dragged.paths(), cx));
            }))
            // What is shown is as wide as the setting says, in the middle.
            .child(
                div()
                    .debug_selector(|| "chat-column".to_owned())
                    .w_full()
                    .when_some(chat_width(self.prefs.chat.width), |column, width| {
                        column.max_w(width)
                    })
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .map(|column| match self.subagent_sheet(chat, cx) {
                        // The sub-agent's own chat stands where the conversation and the message box are.
                        Some(sheet) => column.child(sheet),
                        None => column
                            .children(self.paused_banner(cx))
                            .child(self.show_terminal_row(chat, cx))
                            .children(
                                chat.find
                                    .as_ref()
                                    .map(|find| Self::chat_find_bar(chat, find, cx)),
                            )
                            .children(
                                chat.more
                                    .then(|| Self::older_row(chat.earlier.is_some(), cx)),
                            )
                            .child(self.under_the_menu(chat, cx))
                            .children(Self::side_mark(chat, cx))
                            .children(Self::workflow_trees(chat, cx))
                            .children(Self::goal_banner(chat, Self::works(chat), cx))
                            .child(Self::composer_view(
                                &chat.composer,
                                Self::works(chat),
                                chat.stopping.is_some(),
                                &self.bots.list,
                                self.composer_controls(),
                                cx,
                            ))
                            .children(self.chat_place(chat, cx)),
                    }),
            )
            .relative()
            .children(Self::enlarged_view(chat, cx))
            .into_any_element()
    }

    /// The conversation and what stands under it. The menu of the chat is of all of this; a field in it keeps the
    /// menu of its own.
    fn under_the_menu(&self, chat: &Chat, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (pane, workbench) = (chat.pane, cx.weak_entity());
        let question = chat
            .asked
            .as_ref()
            .and_then(|asked| self.question_view(asked, cx));
        // A question of the agent also counts as waiting; its keys would choose in it.
        let permission = !chat.blocking_question() && Self::asks_permission(chat);
        let asks = !chat.blocking_question()
            && !permission
            && Status::read(&chat.status_file) == Some(Status::Waiting);
        div()
            .id(("chat-menu", pane))
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_2()
            .children(Self::context_card(chat, cx))
            .map(|menu| match self.first_screen(chat, cx) {
                Some(screen) => menu.child(screen),
                None => menu.child(self.messages_area(chat, cx)),
            })
            .children(asks.then_some(tr(
                "The agent asks for input: answer it in the terminal (Ctrl+Shift+J)",
            )))
            .children(
                permission
                    .then(|| Self::permission_card(chat, cx))
                    .flatten(),
            )
            .children(question)
            .children(Self::mcp_tray(chat, cx))
            .children(self.limit_card(chat, cx))
            // Where the record of the chat does not say it, the watched session does.
            .children(
                chat.spent
                    .is_none()
                    .then(|| self.limit_line(chat.pane, cx))
                    .flatten(),
            )
            .children(Self::agents_at_work(chat))
            .children(Self::docked(chat, cx))
            .children(Self::workers_dock(chat, cx))
            .children(Self::waiting_mail(chat, cx))
            .children(self.queue_view(chat, cx))
            .context_menu(move |menu, window, cx| {
                Self::chat_menu(&workbench, pane, menu, window, cx)
            })
    }

    /// Note the size of the text of code in the chat, after the settings changed.
    pub fn note_chat_code_size(&self, cx: &mut Context<Self>) {
        let size = if self.prefs.chat.match_terminal {
            self.font.size
        } else {
            self.prefs.chat.code_size
        };
        cx.set_global(rows::CodeSize(size));
    }

    /// The font, size, spacing and colors of the chat: its own, or those of the terminal.
    fn chat_look<E: Styled>(&self, chat: E, cx: &Context<Self>) -> E {
        let settings = &self.prefs.chat;
        let chat = chat.line_height(relative(settings.line_height));
        if settings.match_terminal {
            let palette = crate::terminal_view::shown_palette(&self.terminal, cx);
            let family = self.font.family.clone().map(SharedString::from);
            return chat
                .text_size(px(self.font.size))
                .font_family(family.unwrap_or_else(|| cx.theme().mono_font_family.clone()))
                .bg(rgb(palette.background().to_u32()))
                .text_color(rgb(palette.foreground().to_u32()));
        }
        let theme = cx.theme();
        let text = crate::look::contrasted(
            settings.contrast,
            !theme.mode.is_dark(),
            theme.foreground,
            theme.background,
        );
        let chat = chat.text_size(px(settings.text_size)).text_color(text);
        if settings.font_family.is_empty() {
            chat
        } else {
            chat.font_family(SharedString::from(settings.font_family.clone()))
        }
    }

    fn show_terminal_row(&self, chat: &Chat, cx: &Context<Self>) -> Div {
        let row = div().flex().justify_end().items_center().gap_2();
        row.children(self.agent_options(chat, cx))
            .children(Self::context_meter(chat, cx))
            .children(
                self.prefs
                    .chat
                    .continue_in_terminal_button
                    .then(|| Self::terminal_copy_button(chat, cx))
                    .flatten(),
            )
            .child(self.chat_appearance_button(cx))
            .child(
                Button::new("show-terminal")
                    .debug_selector(|| "show-terminal".to_owned())
                    .ghost()
                    .xsmall()
                    .icon(IconName::SquareTerminal)
                    .label(tr("Show terminal"))
                    .on_click(cx.listener(|this, _, window, cx| this.leave_chat(window, cx))),
            )
    }

    fn limit_line(&self, pane: Id, cx: &Context<Self>) -> Option<Div> {
        let line = div()
            .debug_selector(|| "usage-limit".to_owned())
            .text_color(cx.theme().warning);
        self.limit_notice(pane).map(|notice| line.child(notice))
    }

    /// What was said, as far as it is shown.
    fn messages_view(&self, chat: &Chat, cx: &Context<Self>) -> Stateful<Div> {
        let found = Self::found_in(chat, cx).map(|(message, ..)| message);
        let new = self.care.readers.mark(chat.pane, &chat.messages);
        let previews = self.prefs.chat.link_previews;
        let previews = previews.then(|| self.link_asking(chat));
        let pulls = self.prefs.chat.opened_pull_requests;
        let pulls = pulls.then(|| self.link_asking(chat));
        let visuals = self.prefs.chat.inline_visuals && self.prefs.visuals_files.is_some();
        let mut rows = Self::chat_rows(
            chat,
            previews.as_ref(),
            pulls.as_ref(),
            found,
            new,
            Shown {
                visuals,
                file_changes: self.prefs.chat.file_changes,
                bots: &self.bots.list,
            },
            cx,
        );
        // What the automations of a bot left in its Home Chat stands among what was said, by its time.
        let mut notes = self.chat_notes(chat, cx);
        notes.extend(self.ci_notes(chat, cx));
        notes.extend(Self::answered_notes(chat, cx));
        notes.extend(Self::receipt_notes(chat, cx));
        notes.sort_by_key(|(place, _)| *place);
        for (added, (place, note)) in notes.into_iter().enumerate() {
            rows.insert(place + added, note);
        }
        if chat.following {
            chat.scroll.scroll_to_bottom();
        }
        div()
            .id("messages")
            .on_scroll({
                let pane = chat.pane;
                cx.listener(move |this, event, window, cx| {
                    this.with_chat(pane, |this| this.chat_wheeled(event, window, cx));
                })
            })
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_3()
            .overflow_y_scroll()
            .track_scroll(&chat.scroll)
            .children(rows)
            .children(Self::chat_activity_bar(chat, cx))
            .children(Self::chat_sign_in_row(chat, cx))
            .children(
                chat.messages
                    .is_empty()
                    .then_some(tr("Nothing was said yet")),
            )
    }
}

/// What the client of a structured chat says beside the conversation: its MCP servers and its context.
type Said = (
    crate::structured::mcp::Mcp,
    Option<crate::structured::context::Report>,
    Option<Activity>,
    bool,
    Vec<(String, String)>,
    Option<crate::structured::goal::Goal>,
    Vec<crate::structured::workflow::Workflow>,
);

/// Add to what was `shown` of a structured chat what its client says beside it, and above it what was cleared away.
fn add_structured(
    shown: &mut orcxide_core::Shown,
    status: &std::path::Path,
    roots: Option<&Roots>,
    agent: &str,
    limit: usize,
) -> Option<Said> {
    let live = crate::structured::Live::read(status)?;
    live.add_to(&mut shown.messages);
    // What was chosen holds before anything was answered with it.
    shown.model = live.model.or_else(|| shown.model.take());
    add_cleared(shown, &live.earlier, roots, agent, limit);
    Some((
        live.mcp,
        live.context,
        live.activity,
        live.signed_out,
        live.tasks,
        live.goal,
        live.workflows,
    ))
}

/// Put what was said in the `earlier` conversations, which were cleared away, above what was `shown`, each ended by
/// the line that says so, as far as `limit` messages go.
fn add_cleared(
    shown: &mut orcxide_core::Shown,
    earlier: &[String],
    roots: Option<&Roots>,
    agent: &str,
    limit: usize,
) {
    for id in earlier.iter().rev() {
        let room = limit.saturating_sub(shown.messages.len());
        if room == 0 {
            shown.more = true;
            return;
        }
        let file = roots.and_then(|roots| session_file_of(roots, agent, id));
        let before = file.map(|file| chat_window(agent, &file, room));
        let mut before = before.unwrap_or_default();
        shown.more |= before.more;
        // The conversation that runs can not go back into one that was left.
        for message in &mut before.messages {
            message.record = None;
        }
        before.messages.push(Message {
            from_user: false,
            text: String::new(),
            tool: false,
            call: None,
            pictures: Vec::new(),
            at: None,
            aside: Some(orcxide_core::Aside::ContextCleared),
            record: None,
        });
        before.messages.append(&mut shown.messages);
        shown.messages = before.messages;
    }
}

/// Whether `file` is named after the conversation of the tab that reports in `status`, which `/clear` changes.
fn holds(file: &std::path::Path, status: &std::path::Path) -> bool {
    let kept = std::fs::read_to_string(session_file(status));
    let name = file.file_name().and_then(|name| name.to_str());
    kept.is_ok_and(|id| name.is_some_and(|name| name.contains(id.trim())))
}
