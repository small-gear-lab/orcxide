// What a chat app is told of a turn follows Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/main/telegram/telegram-bridge.ts
//   src/main/telegram/telegram-bridge-delivery.ts
//   src/main/telegram/telegram-bridge-slots.ts
//   src/main/local-connectors/turn-ui.ts
//   src/main/local-connectors/plan-steps.ts
//   src/shared/bots/automations/bot-automation-result-note.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Between a chat app and the chats of a bot: a message that arrives is given to the chat that continues its
//! conversation, or to a new one, and what the agent answers to it is sent back.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use orcxide_core::{Bot, Bots, is_quiet_bot_reply, redact_secrets};

mod prompts;
pub use prompts::Tap;

use super::context::{self, Recent};
use super::document;
use super::files::{self, Unfetched};
use super::lark;
use super::{
    App, Attachment, Card, Connection, Connections, Conversation, Decision, GROUP_AGE, Incoming,
    Left, Role, Running, Target, admit, pieces, telegram,
};
use super::{Press, Stop};
use crate::said::{Said, last_request};
use crate::status::session_file;

/// How often the same refusal is said in a chat, in seconds.
const NOTICE_AGAIN: i64 = 3600;
/// How long a post that could not be sent waits, and after how long it is given up, in seconds.
const AGAIN: i64 = 60;
const GIVEN_UP: i64 = 86_400;

/// The agents of the daemon, as the bridge uses them.
pub trait Agents: Send + Sync {
    /// Start a chat of `bot` with `prompt`, which continues the session `resume` when there is one.
    fn start(&self, bot: &Bot, resume: Option<&str>, prompt: &str) -> Result<Running, String>;
    /// Whether the terminal is of this daemon and its program runs.
    fn runs(&self, running: &Running) -> bool;
    fn give(&self, running: &Running, prompt: &str) -> Result<(), String>;
    /// Stop the turn that runs, as Escape does.
    fn interrupt(&self, running: &Running) -> Result<(), String>;
    /// Press `keys` in the dialog that the agent shows.
    fn press(&self, running: &Running, keys: &[u8]) -> Result<(), String>;
}

/// The side of the app.
pub trait Channel {
    /// The most characters of one message.
    fn most(&self) -> usize;
    /// Send `text`, and give the number of the message where the app tells it.
    fn send(&self, target: &Target, text: &str) -> Result<Option<String>, String>;
    fn typing(&self, target: &Target);
    /// What the person `id` of the chat `chat` is called, where a message does not say it.
    fn name_of(&self, _: &str, _: &str) -> Option<String> {
        None
    }
    /// Say that the agent is at work, with a Stop button named by `number`, and give the number of that message.
    /// None where the app has no such message.
    fn working(&self, _: &Target, _: u64) -> Option<String> {
        None
    }
    /// Take away the message that said so.
    fn done_working(&self, _: &Target, _: &str) {}
    /// Answer a press with a passing word.
    fn toast(&self, _: &str, _: &str) {}
    /// Put on the message `id`, or take from it, the sign that it was taken, where the app has one.
    fn seen(&self, _: &Target, _: &str, _: bool) {}
    /// Send the file at `file` as `name`, with `caption` beside it, and give the number of its message.
    fn document(
        &self,
        target: &Target,
        file: &Path,
        name: &str,
        caption: &str,
    ) -> Result<Option<String>, String>;
    /// The bytes of `file` of the message `message`, at most `limit` of them.
    fn fetch(&self, message: &str, file: &Attachment, limit: u64) -> Result<Vec<u8>, Unfetched>;
    /// Send `text` with a button for each of `labels` under it, named by `number`.
    fn choices(&self, _: &Target, _: &str, _: u64, _: &[String]) -> Result<Option<String>, String> {
        Err("this app takes no buttons".to_owned())
    }
    /// Answer a press, with a word to the presser where `text` is one.
    fn answer_press(&self, _: &str, _: Option<&str>) {}
    /// Leave under the message only the button that was chosen.
    fn close_choices(&self, _: &Target, _: &str, _: u64, _: &str) {}
    /// Send what the agent asks with a button for each answer; the id of the message.
    fn prompt(&self, _: &Target, _: u64, _: &Card) -> Result<Option<String>, String> {
        Err("this app takes no buttons".to_owned())
    }
    /// Rewrite the message of a prompt, without its buttons.
    fn retire(&self, _: &Target, _message: &str, _title: &str, _text: &str, _status: &str) {}
}

impl Channel for telegram::Api {
    fn most(&self) -> usize {
        telegram::MOST
    }

    fn send(&self, target: &Target, text: &str) -> Result<Option<String>, String> {
        Self::send(self, target, text).map_err(|error| error.to_string())
    }

    fn typing(&self, target: &Target) {
        // It is only a sign of life.
        let _ = Self::typing(self, target);
    }

    fn seen(&self, target: &Target, id: &str, on: bool) {
        // It is only a sign of life.
        let _ = self.react(target, id, on.then_some("\u{1f440}"));
    }

    fn working(&self, target: &Target, number: u64) -> Option<String> {
        Self::working(self, target, number)
            .inspect_err(|error| eprintln!("orcxide: telegram: {error}"))
            .ok()
            .flatten()
    }

    fn done_working(&self, target: &Target, id: &str) {
        if let Err(error) = self.delete(target, id) {
            eprintln!("orcxide: telegram: {error}");
        }
    }

    fn toast(&self, press: &str, text: &str) {
        // The Stop goes on either way.
        let _ = Self::toast(self, press, text);
    }

    fn document(
        &self,
        target: &Target,
        file: &Path,
        name: &str,
        caption: &str,
    ) -> Result<Option<String>, String> {
        self.send_attachment(target, file, name, caption)
            .map_err(|error| error.to_string())
    }

    fn fetch(&self, _: &str, file: &Attachment, limit: u64) -> Result<Vec<u8>, Unfetched> {
        self.download(&file.key, limit)
    }

    fn choices(
        &self,
        target: &Target,
        text: &str,
        number: u64,
        labels: &[String],
    ) -> Result<Option<String>, String> {
        self.send_choices(target, text, number, labels)
            .map_err(|error| error.to_string())
    }

    fn answer_press(&self, press: &str, text: Option<&str>) {
        // The press is taken either way: what is lost is the word to the presser.
        if let Err(error) = self.answer_callback(press, text) {
            eprintln!("orcxide: telegram: {error}");
        }
    }

    fn prompt(&self, target: &Target, number: u64, card: &Card) -> Result<Option<String>, String> {
        self.send_prompt(target, &card.text, number, &card.labels, card.approval)
            .map_err(|error| error.to_string())
    }

    fn retire(&self, target: &Target, message: &str, _: &str, text: &str, _: &str) {
        if let Err(error) = self.edit_prompt(target, message, text) {
            eprintln!("orcxide: telegram: {error}");
        }
    }

    fn close_choices(&self, target: &Target, message: &str, number: u64, label: &str) {
        if let Err(error) = self.edit_choices(target, message, number, label) {
            eprintln!("orcxide: telegram: {error}");
        }
    }
}

/// The most messages of one group conversation that a reply to still continues it.
const ITEMS: usize = 100;

fn remember(conversation: &mut Conversation, id: String) {
    conversation.items.push(id);
    let extra = conversation.items.len().saturating_sub(ITEMS);
    conversation.items.drain(..extra);
}

impl Channel for lark::Api {
    fn prompt(&self, target: &Target, number: u64, card: &Card) -> Result<Option<String>, String> {
        self.send_prompt(target, number, card)
            .map_err(|error| error.to_string())
    }

    fn retire(&self, _: &Target, message: &str, title: &str, _: &str, status: &str) {
        if let Err(error) = self.edit_prompt(message, title, status) {
            eprintln!("orcxide: lark: {error}");
        }
    }

    fn most(&self) -> usize {
        lark::MOST
    }

    fn send(&self, target: &Target, text: &str) -> Result<Option<String>, String> {
        Self::send(self, target, text).map_err(|error| error.to_string())
    }

    /// Feishu and Lark show no typing.
    fn typing(&self, _: &Target) {}

    fn name_of(&self, chat: &str, id: &str) -> Option<String> {
        self.member_name(chat, id)
    }

    fn seen(&self, _: &Target, id: &str, on: bool) {
        // It is only a sign of life.
        let _ = self.pickup(id, on);
    }

    /// A file of Feishu/Lark is a message of its own, after the words beside it.
    fn document(
        &self,
        target: &Target,
        file: &Path,
        name: &str,
        caption: &str,
    ) -> Result<Option<String>, String> {
        if !caption.is_empty() {
            Self::send(self, target, caption).map_err(|error| error.to_string())?;
        }
        self.send_file(target, file, name)
            .map_err(|error| error.to_string())
    }

    fn fetch(&self, message: &str, file: &Attachment, limit: u64) -> Result<Vec<u8>, Unfetched> {
        self.download(message, file, limit)
    }
}

pub struct Bridge {
    pub bots: Bots,
    pub connections: Connections,
    pub agents: Box<dyn Agents>,
    /// One message or one answer at a time, and when each refusal was said last.
    turns: Mutex<HashMap<(String, String), i64>>,
    /// What was said in the groups.
    recent: Mutex<Recent>,
}

/// The first word of a status file.
fn state(status: &Path) -> String {
    let written = fs::read_to_string(status).unwrap_or_default();
    written
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_owned()
}

/// What the agent of `status` said last, with when it was written.
fn said(status: &Path) -> Option<(Said, u128)> {
    let file = status.with_extension("said");
    let said = serde_json::from_str(&fs::read_to_string(&file).ok()?).ok()?;
    let written = fs::metadata(&file).ok()?.modified().ok()?;
    Some((said, written.duration_since(UNIX_EPOCH).ok()?.as_nanos()))
}

/// Whether an agent in this state takes what is typed to it: while it starts or asks to be allowed something, what
/// is typed would answer that instead.
fn takes_input(state: &str) -> bool {
    matches!(state, "working" | "done" | "idle")
}

/// How the agent is told of a message, after `before`: what was said and replied to before it.
fn prompt(app: App, number: u64, message: &Incoming, role: Role, before: &[String]) -> String {
    let who: String = message
        .author
        .name
        .chars()
        .filter(|c| !c.is_control() && *c != '[' && *c != ']')
        .collect();
    let role = match role {
        Role::Owner => "your owner",
        Role::Member => "whom your owner lets ask you",
    };
    let text: String = message
        .text
        .chars()
        .filter(|&c| !c.is_control() || c == '\n' || c == '\t')
        .collect();
    let text = context::after(before, &text);
    let app = app.name();
    format!(
        "[Message {number} from {app} by {who}, {role}. Your reply to it is sent back to {app}.]\n{text}"
    )
}

/// What the chat of the owner's conversation is told of the posts the bot sent there from elsewhere.
fn told_of(posted: &[String]) -> String {
    if posted.is_empty() {
        return String::new();
    }
    let mut posts = String::new();
    for post in posted {
        posts.push_str("\n- ");
        posts.push_str(&post.replace('\n', " "));
    }
    format!("[orcxide: since the last message here, you posted this to your owner:{posts}]\n")
}

impl Bridge {
    pub fn new(bots: Bots, connections: Connections, agents: Box<dyn Agents>) -> Self {
        Self {
            bots,
            connections,
            agents,
            turns: Mutex::default(),
            recent: Mutex::default(),
        }
    }

    /// Send `text` as a file when it is too long for the messages of `app`, and give the numbers of the messages.
    /// None when it is not, or the file was not taken: it then goes as messages.
    fn as_document(
        &self,
        app: App,
        channel: &dyn Channel,
        target: &Target,
        text: &str,
    ) -> Option<Vec<String>> {
        let caption = document::summary(app, text, channel.most())?;
        let file = self.connections.outgoing(text.as_bytes());
        let sent = file.map_err(|error| error.to_string()).and_then(|file| {
            let sent = channel.document(target, &file, document::NAME, &caption);
            let _ = fs::remove_file(file);
            sent
        });
        sent.inspect_err(|error| eprintln!("orcxide: chat app: {error}"))
            .ok()
            .map(|id| id.into_iter().collect())
    }

    /// Send `text`, and give the numbers of the messages it went out as.
    fn tell(channel: &dyn Channel, target: &Target, text: &str) -> Vec<String> {
        let mut sent = Vec::new();
        for piece in pieces(text, channel.most()) {
            match channel.send(target, &piece) {
                Ok(id) => sent.extend(id),
                Err(error) => {
                    eprintln!("orcxide: chat app: {error}");
                    break;
                }
            }
        }
        sent
    }

    /// Take a message that arrived for the bot in `folder`.
    pub fn handle(
        &self,
        folder: &str,
        app: App,
        account: &str,
        message: &Incoming,
        channel: &dyn Channel,
        now: i64,
    ) -> Result<bool, String> {
        let named = self.named(folder, app, account, message, channel);
        let message = named.as_ref().unwrap_or(message);
        let mut notices = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        let taken = self.take(&mut notices, folder, app, account, message, channel, now);
        drop(notices);
        let Some((bot, mut message, role)) = taken? else {
            return Ok(false);
        };
        // What came with it is fetched only for one who may ask, and while other turns are followed.
        if !message.files.is_empty() {
            let chat = format!("{}-{}-{}", app.key(), message.target.chat, message.id);
            let chat = chat.replace(|c: char| !c.is_ascii_alphanumeric() && c != '_', "-");
            let directory = bot.home.join(".chat-files").join(chat);
            let taken = files::take(&directory, &message.files, |file| {
                channel.fetch(&message.id, file, files::MOST_BYTES)
            });
            if let Some(notice) = taken.notice {
                Self::tell(channel, &message.target, &notice);
            }
            let lines = taken.lines.join("\n");
            message.text = [message.text.as_str(), &lines]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
        }
        let _turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        self.ask(&bot, app, account, &message, role, channel, now)?;
        Ok(true)
    }

    /// `message` with the name of who wrote it, where the app leaves it out: from the chat, or else as they were
    /// known before.
    fn named(
        &self,
        folder: &str,
        app: App,
        account: &str,
        message: &Incoming,
        channel: &dyn Channel,
    ) -> Option<Incoming> {
        if app != App::Lark || message.from_program {
            return None;
        }
        let id = &message.author.id;
        // Asked outside the lock of the turns: it is a call of the app.
        let name = channel.name_of(&message.target.chat, id).or_else(|| {
            let connection = self.connections.of(folder, app)?;
            let known = connection.people.into_iter().find(|p| p.id == *id)?;
            Some(known.name)
        })?;
        let mut message = message.clone();
        message.author.name = name;
        // The owner who was claimed without a name gets it too.
        let _ = self.connections.update(folder, app, account, |connection| {
            if let Some(owner) = connection
                .owner
                .as_mut()
                .filter(|o| o.id == message.author.id)
            {
                owner.name.clone_from(&message.author.name);
            }
        });
        Some(message)
    }

    /// Stop was pressed under the message that says the agent is at work.
    pub fn stop(
        &self,
        folder: &str,
        account: &str,
        stop: &Stop,
        channel: &dyn Channel,
    ) -> Result<(), String> {
        let app = App::Telegram;
        let _turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        let connection = self.connections.of(folder, app);
        let Some(connection) = connection.filter(|c| c.account == account) else {
            return Ok(());
        };
        if connection.role(&stop.person).is_none() {
            let refused = "Only the bot\u{2019}s owner and people they added can stop this. Ask the owner to add you.";
            channel.answer_press(&stop.id, Some(refused));
            return Ok(());
        }
        let found = connection
            .conversations
            .into_iter()
            .find(|c| c.asked == stop.number && c.status.is_some() && c.target.chat == stop.chat);
        let Some(mut conversation) = found else {
            channel.toast(&stop.id, "No active turn to stop.");
            return Ok(());
        };
        channel.toast(&stop.id, "Stopping\u{2026}");
        if let Some(running) = conversation.running.clone().filter(|r| self.agents.runs(r))
            && state(&running.status) != "done"
        {
            self.agents.interrupt(&running)?;
        }
        // What waited behind the turn is still asked.
        conversation.waiting = !conversation.queued.is_empty();
        Self::settle(&mut conversation, channel);
        self.keep(folder, app, account, conversation)
    }

    /// Take away what says that a message of `conversation` is being answered.
    fn settle(conversation: &mut Conversation, channel: &dyn Channel) {
        for id in std::mem::take(&mut conversation.eyes) {
            channel.seen(&conversation.target, &id, false);
        }
        if let Some(id) = conversation.status.take() {
            channel.done_working(&conversation.target, &id);
        }
    }

    /// A button under a reply was pressed: its label is the next message of who pressed it. The first press that
    /// is taken answers; one that is refused leaves the buttons open.
    pub fn pressed(
        &self,
        folder: &str,
        account: &str,
        press: &Press,
        channel: &dyn Channel,
        now: i64,
    ) -> Result<(), String> {
        let app = App::Telegram;
        let connection = self.connections.of(folder, app);
        let connection = connection.filter(|c| c.account == account);
        let found = connection.as_ref().and_then(|connection| {
            let offered = connection
                .offered
                .iter()
                .find(|o| o.number == press.number)?;
            let label = offered.labels.get(press.index)?;
            let target = &connection
                .conversations
                .iter()
                .find(|c| c.id == offered.conversation)?
                .target;
            let here = target.chat == press.message.target.chat
                && target.thread == press.message.target.thread;
            here.then_some((offered, label))
        });
        let Some((offered, label)) = found else {
            let expired = "These choices have expired; write your answer in the chat instead.";
            channel.answer_press(&press.id, Some(expired));
            return Ok(());
        };
        if offered.prompt.is_some() {
            let author = &press.message.author;
            let tap = Tap {
                number: press.number,
                index: press.index,
                person: &author.id,
                name: &author.name,
                chat: &press.message.target.chat,
                press: &press.id,
            };
            return self.answered(folder, app, account, &tap, channel);
        }
        if offered.chosen {
            channel.answer_press(&press.id, Some("Already answered."));
            return Ok(());
        }
        channel.answer_press(&press.id, None);
        let mut message = press.message.clone();
        message.conversation.clone_from(&offered.conversation);
        message.text.clone_from(label);
        message.sent_at = now;
        let question: String = offered.question.trim().chars().take(1000).collect();
        let note = if question.is_empty() {
            "They chose this with a button under your reply.".to_owned()
        } else {
            format!("They chose this with a button under your reply, which said:\n{question}")
        };
        message.note = Some(note);
        if self.handle(folder, app, account, &message, channel, now)? {
            self.connections
                .update(folder, app, account, |c| {
                    if let Some(kept) = c.offered.iter_mut().find(|o| o.number == press.number) {
                        kept.chosen = true;
                    }
                })
                .map_err(|error| error.to_string())?;
            channel.close_choices(&message.target, &message.id, press.number, label);
        }
        Ok(())
    }

    /// [`Self::handle`], while no other turn is followed.
    #[allow(clippy::too_many_arguments)]
    fn take(
        &self,
        notices: &mut HashMap<(String, String), i64>,
        folder: &str,
        app: App,
        account: &str,
        message: &Incoming,
        channel: &dyn Channel,
        now: i64,
    ) -> Result<Option<(Bot, Incoming, Role)>, String> {
        let Ok(bot) = self.bots.get(folder) else {
            return Ok(None);
        };
        let failed = |error: std::io::Error| error.to_string();
        // An answer that is ready is sent before the next message is given.
        self.send_answers(&bot, app, account, channel, now)?;
        let mut message = message.clone();
        let decision = self
            .connections
            .update(folder, app, account, |connection| {
                // A reply to a message of a conversation continues it.
                if let Some(answered) = &message.answers
                    && let Some(known) = connection
                        .conversations
                        .iter()
                        .find(|c| c.items.contains(answered))
                {
                    message.conversation.clone_from(&known.id);
                }
                let command = message.text.split('@').next();
                if command == Some("/start")
                    && connection.role(&message.author.id).is_some()
                    && !message.place.is_group()
                {
                    return Decision::Say(format!(
                        "Hi {}! Send me a message anytime to ask {}.",
                        message.author.name, bot.name
                    ));
                }
                let decision = admit(connection, &bot.name, bot.settings.paused, &message, now);
                if connection
                    .owner
                    .as_ref()
                    .is_some_and(|owner| owner.id == message.author.id)
                {
                    connection.owner_used = now;
                    if !message.place.is_group() {
                        connection.owner_chat = Some(message.target.chat.clone());
                    }
                }
                decision
            })
            .map_err(failed)?;
        let asked = matches!(decision, Some(Decision::Ask(_)));
        let heard = message.place.is_group()
            && !bot.settings.paused
            && now - message.sent_at <= GROUP_AGE
            && self
                .connections
                .of(folder, app)
                .is_some_and(|c| c.account == account && c.owner.is_some());
        // One that is asked is kept after the prompt is made.
        if heard && !asked {
            self.hear(account, &message);
        }
        match decision {
            None | Some(Decision::Ignore) => {
                self.keep_passed_by(folder, app, account, &message);
                Ok(None)
            }
            Some(Decision::Say(text)) => {
                let key = (account.to_owned(), message.target.chat.clone());
                let again = !text.starts_with("Hi ")
                    && notices.get(&key).is_some_and(|&at| now - at < NOTICE_AGAIN);
                if !again {
                    notices.insert(key, now);
                    Self::tell(channel, &message.target, &text);
                }
                Ok(None)
            }
            Some(Decision::Ask(role)) => Ok(Some((bot, message, role))),
        }
    }

    /// A reply in a thread that the bot left stays part of it, so that a later reply to it is of the thread too.
    fn keep_passed_by(&self, folder: &str, app: App, account: &str, message: &Incoming) {
        let kept = self.connections.update(folder, app, account, |connection| {
            let mut known = connection.conversations.iter_mut();
            if let Some(known) = known.find(|c| c.id == message.conversation && c.left.is_some())
                && !known.items.is_empty()
                && !known.items.contains(&message.id)
            {
                remember(known, message.id.clone());
            }
        });
        if let Err(error) = kept {
            eprintln!("orcxide: {}: {error}", app.key());
        }
    }

    fn hear(&self, account: &str, message: &Incoming) {
        self.recent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .hear(&context::place(account, message), message);
    }

    /// What a conversation is told of the talk before `message`: a reply in a chain that goes on has it already.
    fn before(&self, folder: &str, app: App, account: &str, message: &Incoming) -> Vec<String> {
        if !message.place.is_group() {
            return Vec::new();
        }
        let Some(connection) = self.connections.of(folder, app) else {
            return Vec::new();
        };
        let known = connection
            .conversations
            .iter()
            .find(|c| c.id == message.conversation);
        let talk = known.is_none() || message.target.thread.is_some();
        let mut told = message.clone();
        // Its own answer is in its session.
        if known.is_some() && told.quoted.as_ref().is_some_and(|q| q.author.id == account) {
            told.quoted = None;
        }
        self.recent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .parts(
                &context::place(account, &told),
                &told,
                talk,
                known.and_then(|c| c.heard.as_deref()),
                |author| connection.role(author).is_some(),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn ask(
        &self,
        bot: &Bot,
        app: App,
        account: &str,
        message: &Incoming,
        role: Role,
        channel: &dyn Channel,
        now: i64,
    ) -> Result<(), String> {
        let failed = |error: std::io::Error| error.to_string();
        let taken = self
            .connections
            .update(&bot.folder, app, account, |connection| {
                connection.messages += 1;
                let number = connection.messages;
                let known = connection
                    .conversations
                    .iter()
                    .find(|c| c.id == message.conversation);
                let conversation = known.cloned().unwrap_or_else(|| Conversation {
                    id: message.conversation.clone(),
                    ..Conversation::default()
                });
                let posted = if role == Role::Owner && !message.place.is_group() {
                    std::mem::take(&mut connection.posted)
                } else {
                    Vec::new()
                };
                (number, conversation, posted)
            })
            .map_err(failed)?;
        let Some((number, mut conversation, posted)) = taken else {
            return Ok(());
        };
        let before = self.before(&bot.folder, app, account, message);
        let mut words = told_of(&posted) + &prompt(app, number, message, role, &before);
        if let Some(note) = &message.note {
            words = format!("{words}\n\n{note}");
        }
        conversation.target = message.target.clone();
        let running = conversation
            .running
            .clone()
            .filter(|running| self.agents.runs(running));
        let given = if let Some(running) = &running {
            // What it said before is not the answer to this.
            if let Some((_, written)) = said(&running.status) {
                conversation.sent = conversation.sent.max(written);
            }
            if takes_input(&state(&running.status)) && conversation.queued.is_empty() {
                self.agents.give(running, &words)
            } else {
                conversation.queued.push(words);
                Ok(())
            }
        } else {
            conversation.queued.clear();
            conversation.sent = 0;
            self.agents
                .start(bot, conversation.session.as_deref(), &words)
                .map(|running| conversation.running = Some(running))
        };
        if message.place.is_group() {
            self.hear(account, message);
        }
        if let Err(error) = given {
            eprintln!("orcxide: {}: {}: {error}", app.key(), bot.folder);
            let why = format!(
                "{} couldn\u{2019}t start. Open orcxide on the computer to see why.",
                bot.name
            );
            Self::tell(channel, &message.target, &why);
            return Ok(());
        }
        // A message that got this far in a thread it left names it, which brings it back.
        conversation.left = None;
        conversation.asked = number;
        conversation.waiting = true;
        conversation.told = false;
        conversation.at = now;
        channel.seen(&message.target, &message.id, true);
        conversation.eyes.push(message.id.clone());
        if conversation.status.is_none() {
            conversation.status = channel.working(&message.target, number);
        } else if let Some(id) = conversation.status.take() {
            // The button is of the message that was asked last.
            channel.done_working(&message.target, &id);
            conversation.status = channel.working(&message.target, number);
        }
        channel.typing(&message.target);
        if message.place.is_group() {
            conversation.heard = Some(message.id.clone());
            remember(&mut conversation, message.id.clone());
            // A reply to it continues the conversation too.
            if let Some(id) = conversation.status.clone() {
                remember(&mut conversation, id);
            }
        }
        self.keep(&bot.folder, app, account, conversation)
    }

    fn keep(
        &self,
        folder: &str,
        app: App,
        account: &str,
        conversation: Conversation,
    ) -> Result<(), String> {
        self.connections
            .update(folder, app, account, |connection| {
                let all = &mut connection.conversations;
                all.retain(|c| c.id != conversation.id);
                all.push(conversation);
                // The oldest are forgotten; a later message of one starts a new chat.
                let extra = all.len().saturating_sub(100);
                all.drain(..extra);
            })
            .map(drop)
            .map_err(|error| error.to_string())
    }

    /// Send what the agents of the conversations of `connection` answered since the last look.
    pub fn deliver(
        &self,
        connection: &Connection,
        channel: &dyn Channel,
        now: i64,
    ) -> Result<(), String> {
        let _turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        let Ok(bot) = self.bots.get(&connection.bot) else {
            return Ok(());
        };
        self.send_answers(&bot, connection.app, &connection.account, channel, now)?;
        self.send_posts(&bot, connection.app, &connection.account, channel, now)
    }

    /// Send the posts to the owner that are queued, in their order.
    fn send_posts(
        &self,
        bot: &Bot,
        app: App,
        account: &str,
        channel: &dyn Channel,
        now: i64,
    ) -> Result<(), String> {
        let posts = self
            .connections
            .of(&bot.folder, app)
            .filter(|c| c.account == account)
            .map_or_default(|c| c.posts);
        for mut post in posts {
            // One that could not be sent waits a minute before it is tried again, and those after it with it.
            if now - post.tried < AGAIN {
                break;
            }
            let target = Target {
                chat: post.chat.clone(),
                thread: None,
                reply: None,
            };
            let parts = match self.as_document(app, channel, &target, &post.text) {
                Some(_) => Vec::new(),
                None => pieces(&post.text, channel.most()),
            };
            let mut waiting = parts.into_iter();
            let mut unsent = None;
            for piece in waiting.by_ref() {
                if let Err(error) = channel.send(&target, &piece) {
                    eprintln!("orcxide: chat app: {error}");
                    unsent = Some(piece);
                    break;
                }
            }
            let failed = unsent.is_some();
            let text = post.text.clone();
            if let Some(first) = unsent {
                post.text = std::iter::once(first)
                    .chain(waiting)
                    .collect::<Vec<_>>()
                    .join("\n\n");
                post.tried = now;
            }
            self.connections
                .update(&bot.folder, app, account, |connection| {
                    // One that failed for a day is given up.
                    if failed && now - post.made < GIVEN_UP {
                        if let Some(kept) = connection
                            .posts
                            .iter_mut()
                            .find(|p| p.number == post.number)
                        {
                            kept.clone_from(&post);
                        }
                    } else {
                        connection.posts.retain(|p| p.number != post.number);
                        if !failed {
                            connection.sent_to_owner(&text);
                        }
                    }
                })
                .map_err(|error| error.to_string())?;
            if failed {
                break;
            }
        }
        Ok(())
    }

    fn send_answers(
        &self,
        bot: &Bot,
        app: App,
        account: &str,
        channel: &dyn Channel,
        now: i64,
    ) -> Result<(), String> {
        let Some(connection) = self.connections.of(&bot.folder, app) else {
            return Ok(());
        };
        if connection.account != account {
            return Ok(());
        }
        // What the bot posted while it worked goes before its answer.
        if !connection.replies.is_empty() {
            self.send_replies(bot, &connection, channel)?;
        }
        let Some(connection) = self.connections.of(&bot.folder, app) else {
            return Ok(());
        };
        let account = connection.account.clone();
        for before in connection.conversations {
            if !before.waiting && before.queued.is_empty() {
                continue;
            }
            let mut after = before.clone();
            self.follow(bot, app, &account, &mut after, channel);
            if !after.waiting {
                Self::settle(&mut after, channel);
            }
            if after != before {
                after.at = now;
                self.keep(&bot.folder, app, &account, after)?;
            }
        }
        Ok(())
    }

    /// Send what `bot reply` queued, in its order. What cannot be sent is said there and given up: the bot has
    /// gone on.
    fn send_replies(
        &self,
        bot: &Bot,
        connection: &Connection,
        channel: &dyn Channel,
    ) -> Result<(), String> {
        for reply in &connection.replies {
            let found = connection
                .conversations
                .iter()
                .find(|c| c.id == reply.conversation);
            let mut sent = Vec::new();
            if let Some(conversation) = found {
                let target = &conversation.target;
                let offered = reply
                    .choices
                    .and_then(|n| connection.offered.iter().find(|o| o.number == n));
                // A reply whose buttons are refused still says its words.
                let buttons = offered.and_then(|offered| {
                    channel
                        .choices(target, &reply.text, offered.number, &offered.labels)
                        .map_err(|error| eprintln!("orcxide: chat app: {error}"))
                        .ok()
                });
                sent = buttons.map_or_else(
                    || Self::tell(channel, target, &reply.text),
                    |id| id.into_iter().collect(),
                );
                for file in &reply.files {
                    match channel.document(target, &file.copy, &file.name, "") {
                        Ok(id) => sent.extend(id),
                        Err(error) => {
                            eprintln!("orcxide: chat app: {error}");
                            let why = format!("{} couldn\u{2019}t send {}.", bot.name, file.name);
                            sent.extend(Self::tell(channel, target, &why));
                        }
                    }
                }
            }
            self.connections
                .update(&bot.folder, connection.app, &connection.account, |c| {
                    c.replies.retain(|r| r.number != reply.number);
                    // A reply to one of these continues the conversation of a group.
                    let known = c.conversations.iter_mut();
                    if let Some(known) = { known }.find(|c| c.id == reply.conversation)
                        && !known.items.is_empty()
                    {
                        for id in sent {
                            remember(known, id);
                        }
                    }
                })
                .map_err(|error| error.to_string())?;
            for file in &reply.files {
                let _ = fs::remove_file(&file.copy);
            }
        }
        Ok(())
    }

    fn follow(
        &self,
        bot: &Bot,
        app: App,
        account: &str,
        conversation: &mut Conversation,
        channel: &dyn Channel,
    ) {
        let Some(running) = conversation.running.clone() else {
            conversation.waiting = false;
            conversation.queued.clear();
            return;
        };
        let status = &running.status;
        if let Ok(id) = fs::read_to_string(session_file(status))
            && !id.trim().is_empty()
        {
            conversation.session = Some(id.trim().to_owned());
        }
        let now = state(status);
        if self.retire_prompts(&bot.folder, app, account, conversation, channel) {
            conversation.told = false;
        }
        let heard = said(status).filter(|(_, written)| *written > conversation.sent);
        if let Some((Said::Reply(reply), written)) = &heard {
            let text = redact_secrets(reply.trim());
            if !is_quiet_bot_reply(&text) && !text.is_empty() {
                let target = &conversation.target;
                let sent = self
                    .as_document(app, channel, target, &text)
                    .unwrap_or_else(|| Self::tell(channel, target, &text));
                if !conversation.items.is_empty() {
                    for id in sent {
                        remember(conversation, id);
                    }
                }
            }
            conversation.sent = *written;
            let marker = format!("[Message {} from ", conversation.asked);
            // An answer to an earlier message leaves this one still to be answered.
            let answered = conversation.queued.is_empty()
                && last_request(status).is_none_or(|request| request.contains(&marker));
            conversation.waiting = !answered;
        }
        if !self.agents.runs(&running) {
            if conversation.waiting {
                let why = format!(
                    "{} stopped before answering. Send your message again to have it continued.",
                    bot.name
                );
                Self::tell(channel, &conversation.target, &why);
            }
            conversation.waiting = false;
            conversation.running = None;
            conversation.queued.clear();
            return;
        }
        // The line that says it left goes after its answer.
        let ended =
            matches!(heard, Some((Said::Reply(_), _))) || matches!(now.as_str(), "done" | "idle");
        if conversation.left == Some(Left::Owed) && ended {
            Self::tell(channel, &conversation.target, super::LEFT_LINE);
            conversation.left = Some(Left::Said);
        }
        if now != "waiting" {
            conversation.told = false;
        } else if !conversation.told {
            // The dialogs of Claude Code are those whose keys are known.
            let posted = bot.settings.agent == "claude"
                && self.offer_prompt(&bot.folder, app, account, conversation, status, channel);
            if !posted {
                let question = match &heard {
                    Some((Said::Question(question), _)) => {
                        format!("\n\n{}", redact_secrets(question))
                    }
                    _ => String::new(),
                };
                let why = format!(
                    "{} is waiting for its owner in orcxide on the computer.{question}",
                    bot.name
                );
                Self::tell(channel, &conversation.target, &why);
            }
            conversation.told = true;
        }
        if takes_input(&now) && !conversation.queued.is_empty() {
            let words = conversation.queued.join("\n\n");
            match self.agents.give(&running, &words) {
                Ok(()) => conversation.queued.clear(),
                Err(error) => eprintln!("orcxide: {}: {error}", bot.folder),
            }
        }
        if conversation.waiting && now == "working" {
            channel.typing(&conversation.target);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::PathBuf;
    use std::sync::Arc;

    use orcxide_core::{BotSettings, SecretTools};

    use super::*;
    use crate::chat_apps::{Person, Place};

    #[derive(Default)]
    struct Stand {
        directory: PathBuf,
        did: Mutex<Vec<String>>,
        dead: Mutex<bool>,
    }

    impl Stand {
        fn status(&self) -> PathBuf {
            self.directory.join("agent")
        }
    }

    struct Fake(Arc<Stand>);

    impl Agents for Fake {
        fn start(&self, bot: &Bot, resume: Option<&str>, prompt: &str) -> Result<Running, String> {
            fs::write(self.0.status(), "running").expect("status");
            let did = format!("start {} {resume:?}: {prompt}", bot.folder);
            self.0.did.lock().expect("lock").push(did);
            *self.0.dead.lock().expect("lock") = false;
            Ok(Running {
                terminal: 1,
                daemon: "d".to_owned(),
                status: self.0.status(),
            })
        }

        fn runs(&self, _: &Running) -> bool {
            !*self.0.dead.lock().expect("lock")
        }

        fn interrupt(&self, _: &Running) -> Result<(), String> {
            let did = "interrupt".to_owned();
            self.0.did.lock().expect("lock").push(did);
            Ok(())
        }

        fn press(&self, _: &Running, keys: &[u8]) -> Result<(), String> {
            let did = format!("press {:?}", String::from_utf8_lossy(keys));
            self.0.did.lock().expect("lock").push(did);
            Ok(())
        }

        fn give(&self, _: &Running, prompt: &str) -> Result<(), String> {
            let did = format!("give: {prompt}");
            self.0.did.lock().expect("lock").push(did);
            Ok(())
        }
    }

    #[derive(Default)]
    struct Sent {
        said: RefCell<Vec<String>>,
        signs: RefCell<Vec<String>>,
        name: Option<String>,
        /// It shows that the agent is at work.
        works: bool,
    }

    impl Channel for Sent {
        fn name_of(&self, _: &str, _: &str) -> Option<String> {
            self.name.clone()
        }

        fn working(&self, _: &Target, number: u64) -> Option<String> {
            self.works.then(|| {
                self.signs.borrow_mut().push(format!("working {number}"));
                format!("status-{number}")
            })
        }

        fn done_working(&self, _: &Target, id: &str) {
            self.signs.borrow_mut().push(format!("done {id}"));
        }

        fn toast(&self, _: &str, text: &str) {
            self.said.borrow_mut().push(format!("toast: {text}"));
        }

        fn most(&self) -> usize {
            4096
        }

        fn send(&self, target: &Target, text: &str) -> Result<Option<String>, String> {
            let mut sent = self.said.borrow_mut();
            sent.push(format!("{}: {text}", target.chat));
            Ok(Some(format!("sent-{}", sent.len())))
        }

        fn typing(&self, _: &Target) {}

        fn seen(&self, _: &Target, id: &str, on: bool) {
            self.signs.borrow_mut().push(format!("{id} {on}"));
        }

        fn document(
            &self,
            target: &Target,
            file: &Path,
            name: &str,
            caption: &str,
        ) -> Result<Option<String>, String> {
            if caption.starts_with("refused") {
                return Err("no documents here".to_owned());
            }
            let text = fs::read_to_string(file).map_err(|error| error.to_string())?;
            let sent = format!("{}: {name} of {} bytes: {caption}", target.chat, text.len());
            self.said.borrow_mut().push(sent);
            Ok(Some("document".to_owned()))
        }

        fn fetch(&self, message: &str, file: &Attachment, _: u64) -> Result<Vec<u8>, Unfetched> {
            self.said
                .borrow_mut()
                .push(format!("fetch {message} {}", file.key));
            Ok(b"bytes".to_vec())
        }

        fn choices(
            &self,
            target: &Target,
            text: &str,
            _: u64,
            labels: &[String],
        ) -> Result<Option<String>, String> {
            let sent = format!("{}: {text} [{}]", target.chat, labels.join("|"));
            self.said.borrow_mut().push(sent);
            Ok(Some("choices".to_owned()))
        }

        fn answer_press(&self, _: &str, text: Option<&str>) {
            if let Some(text) = text {
                self.said.borrow_mut().push(format!("answered: {text}"));
            }
        }

        fn close_choices(&self, _: &Target, _: &str, _: u64, label: &str) {
            self.said.borrow_mut().push(format!("closed {label}"));
        }

        fn prompt(
            &self,
            target: &Target,
            number: u64,
            card: &Card,
        ) -> Result<Option<String>, String> {
            let sent = format!(
                "{}: {number} {} [{}]",
                target.chat,
                card.text,
                card.labels.join("|")
            );
            self.said.borrow_mut().push(sent);
            Ok(Some(format!("prompt-{number}")))
        }

        fn retire(&self, _: &Target, message: &str, _: &str, _: &str, status: &str) {
            self.said
                .borrow_mut()
                .push(format!("retired {message}: {status}"));
        }
    }

    fn message(from: &str, text: &str) -> Incoming {
        Incoming {
            conversation: format!("telegram:9:{from}:dm"),
            target: Target {
                chat: from.to_owned(),
                ..Target::default()
            },
            author: Person {
                id: from.to_owned(),
                name: "Ann".to_owned(),
                username: None,
            },
            text: text.to_owned(),
            sent_at: 100,
            ..Incoming::default()
        }
    }

    fn keep_said(status: &Path, said: &Said, request: &str) {
        fs::write(status.with_extension("last-prompt"), request).expect("request");
        // The time of a file may not move within one tick of the clock.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let text = serde_json::to_string(said).expect("json");
        fs::write(status.with_extension("said"), text).expect("said");
    }

    struct Setup {
        root: PathBuf,
        bot: Bot,
        stand: Arc<Stand>,
        bridge: Bridge,
        sent: Sent,
    }

    impl Setup {
        fn ask(&self, from: &str, text: &str) {
            let message = message(from, text);
            self.bridge
                .handle(
                    &self.bot.folder,
                    App::Telegram,
                    "9",
                    &message,
                    &self.sent,
                    100,
                )
                .expect("handled");
        }

        fn tick(&self) {
            let connection = self.bridge.connections.of(&self.bot.folder, App::Telegram);
            self.bridge
                .deliver(&connection.expect("there"), &self.sent, 101)
                .expect("delivered");
        }

        fn did(&self) -> Vec<String> {
            std::mem::take(&mut *self.stand.did.lock().expect("lock"))
        }

        fn sent(&self) -> Vec<String> {
            self.sent.said.take()
        }

        fn state(&self, state: &str) {
            fs::write(self.stand.status(), state).expect("status");
        }

        fn gone(&self) {
            *self.stand.dead.lock().expect("lock") = true;
        }
    }

    /// Scout with a Telegram bot that `1` owns.
    fn setup(name: &str) -> Setup {
        let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        let bots = Bots::new(root.join("bots"));
        let settings = BotSettings {
            agent: "claude".to_owned(),
            model: None,
            effort: None,
            work: orcxide_core::OwnWork::default(),
            directory: None,
            permissions: None,
            project: None,
            secret_grants: Vec::new(),
            paused: false,
            muted: false,
            notifications: orcxide_core::BotNotifications::default(),
            items_stale: None,
        };
        let bot = bots.create("Scout", settings).expect("made");
        let connections = Connections::new(&bots, SecretTools::default());
        let mut connection = Connection::new(&bot.folder, App::Telegram, "9", "scout_bot");
        connection.owner = Some(message("1", "").author);
        connections
            .change(|list| list.push(connection))
            .expect("kept");
        let stand = Arc::new(Stand {
            directory: root.clone(),
            ..Stand::default()
        });
        let bridge = Bridge::new(bots, connections, Box::new(Fake(stand.clone())));
        Setup {
            root,
            bot,
            stand,
            bridge,
            sent: Sent::default(),
        }
    }

    #[test]
    fn a_post_goes_to_the_owner_and_their_chat_hears_of_it_next() {
        let it = setup("bridge-post");
        let queued =
            it.bridge
                .connections
                .post_to_owner(&it.bot.folder, "The build is green.", 100);
        assert_eq!(queued, Ok(App::Telegram));
        let preamble = it.bridge.bots.write_preamble(&it.bot).expect("preamble");
        let preamble = fs::read_to_string(preamble).expect("read");
        assert!(
            preamble.contains("`orcxide bot post --to owner`"),
            "{preamble}"
        );
        it.tick();
        assert_eq!(it.sent(), ["1: The build is green."]);
        it.tick();
        assert_eq!(it.sent(), [""; 0]);
        it.ask("1", "which build?");
        let started = it.did();
        assert!(
            started[0]
                .contains("you posted this to your owner:\n- The build is green.]\n[Message 1 "),
            "{started:?}"
        );
        assert!(
            it.bridge
                .connections
                .post_to_owner("nobody", "hi", 100)
                .is_err()
        );
        let _ = fs::remove_dir_all(&it.root);
    }

    #[test]
    fn a_message_is_asked_of_a_chat_and_one_more_waits_until_it_can_take_it() {
        let it = setup("bridge-ask");
        let bot = &it.bot;
        // A stranger is told once, and no chat is started.
        it.ask("2", "let me in");
        it.ask("2", "please");
        assert_eq!(
            it.sent(),
            [format!("2: {}", super::super::refused("Scout"))]
        );
        assert_eq!(it.did(), [""; 0]);

        it.ask("1", "what changed?\u{1b}[31m");
        assert_eq!(
            it.did(),
            [format!(
                "start {} None: [Message 1 from Telegram by Ann, your owner. Your reply to it is sent back to \
                 Telegram.]\nwhat changed?[31m",
                bot.folder
            )]
        );
        // While it starts, the next message waits.
        it.ask("1", "and why?");
        assert_eq!(it.did(), [""; 0]);
        it.state("working");
        it.tick();
        let queued = it.did();
        assert!(
            queued[0].starts_with("give: [Message 2 ") && queued[0].ends_with("and why?"),
            "{queued:?}"
        );

        // It asks to be allowed something: the owner is told once.
        it.state("waiting");
        it.tick();
        it.tick();
        assert_eq!(
            it.sent(),
            ["1: Scout is waiting for its owner in orcxide on the computer."]
        );
        let _ = fs::remove_dir_all(&it.root);
    }

    #[test]
    fn what_was_said_in_a_group_is_told_to_the_one_who_is_asked_there() {
        let it = setup("bridge-heard");
        let say = |id: &str, place: Place, text: &str| {
            let message = Incoming {
                id: id.to_owned(),
                conversation: format!("telegram:9:-7:chain:{id}"),
                place,
                ..message("1", text)
            };
            it.bridge
                .handle(&it.bot.folder, App::Telegram, "9", &message, &it.sent, 100)
                .expect("handled");
        };
        say("1", Place::Unnamed, "the build is red");
        assert!(it.did().is_empty(), "not asked");
        say("2", Place::Named, "why?");
        let started = it.did()[0].clone();
        assert!(started.contains("the build is red"), "{started}");
        assert!(started.contains("[orcxide: their message]"), "{started}");
        let _ = fs::remove_dir_all(&it.root);
    }

    #[test]
    fn a_message_bears_a_sign_until_it_is_answered() {
        let it = setup("bridge-eyes");
        let message = Incoming {
            id: "4".to_owned(),
            ..message("1", "hi")
        };
        it.bridge
            .handle(&it.bot.folder, App::Telegram, "9", &message, &it.sent, 100)
            .expect("handled");
        assert_eq!(it.sent.signs.take(), ["4 true"]);
        it.state("working");
        it.tick();
        assert_eq!(it.sent.signs.take(), Vec::<String>::new());
        it.state("done");
        keep_said(
            &it.stand.status(),
            &Said::Reply("Hello.".to_owned()),
            "[Message 1 from Telegram",
        );
        it.tick();
        assert_eq!(it.sent.signs.take(), ["4 false"]);
        let _ = fs::remove_dir_all(&it.root);
    }

    #[test]
    fn the_files_of_a_message_are_fetched_only_for_one_who_may_ask() {
        let it = setup("bridge-files");
        let send = |from: &str| {
            let message = Incoming {
                id: "7".to_owned(),
                files: vec![Attachment {
                    key: "k".to_owned(),
                    name: "a.txt".to_owned(),
                    ..Attachment::default()
                }],
                ..message(from, "")
            };
            it.bridge
                .handle(&it.bot.folder, App::Telegram, "9", &message, &it.sent, 100)
                .expect("handled");
        };
        send("2");
        assert!(!it.sent().iter().any(|line| line.starts_with("fetch")));
        send("1");
        assert_eq!(it.sent(), ["fetch 7 k"]);
        let path = it.bot.home.join(".chat-files/telegram-1-7/a.txt");
        assert_eq!(fs::read(&path).expect("kept"), b"bytes");
        let did = it.did();
        assert!(
            did[0].ends_with(&format!(
                "\n[file: a.txt (5 bytes), saved at {}]",
                path.display()
            )),
            "{did:?}"
        );
        let _ = fs::remove_dir_all(&it.root);
    }

    #[test]
    fn what_a_bot_replies_while_it_works_is_sent_to_the_conversation_that_woke_it() {
        let it = setup("bridge-replies");
        it.ask("1", "make a report");
        it.state("working");
        let report = it.root.join("report.txt");
        fs::write(&report, "numbers").expect("write");
        let queued = it.bridge.connections.queue_reply(
            &it.bot.folder,
            &it.stand.status(),
            "Here it is.",
            &[report],
            &[],
        );
        assert_eq!(queued, Ok(App::Telegram));
        it.sent();
        it.tick();
        assert_eq!(it.sent(), ["1: Here it is.", "1: report.txt of 7 bytes: "]);
        it.tick();
        assert_eq!(it.sent(), [""; 0]);
        let kept = it.bridge.connections.file.with_extension("outgoing");
        assert_eq!(fs::read_dir(kept).expect("directory").count(), 0);
        let _ = fs::remove_dir_all(&it.root);
    }

    #[test]
    fn a_button_under_a_reply_is_the_next_message_of_who_presses_it_once() {
        let it = setup("bridge-choices");
        it.ask("1", "deploy?");
        it.state("working");
        let labels = ["Yes".to_owned(), "No".to_owned()];
        it.bridge
            .connections
            .queue_reply(&it.bot.folder, &it.stand.status(), "Go on?", &[], &labels)
            .expect("queued");
        it.sent();
        it.tick();
        assert_eq!(it.sent(), ["1: Go on? [Yes|No]"]);
        let press = |from: &str, number: u64| Press {
            id: "q".to_owned(),
            number,
            index: 1,
            message: Incoming {
                target: message("1", "").target,
                ..message(from, "pressed")
            },
        };
        let pressed = |press: &Press| {
            it.bridge
                .pressed(&it.bot.folder, "9", press, &it.sent, 200)
                .expect("pressed");
            it.sent()
        };
        assert_eq!(
            pressed(&press("1", 7)),
            ["answered: These choices have expired; write your answer in the chat instead."]
        );
        // One who may not ask leaves the buttons open.
        let refused = pressed(&press("2", 1));
        assert!(
            !refused.iter().any(|s| s.starts_with("closed")),
            "{refused:?}"
        );
        let taken = pressed(&press("1", 1));
        assert!(taken.contains(&"closed No".to_owned()), "{taken:?}");
        assert_eq!(pressed(&press("1", 1)), ["answered: Already answered."]);
        let _ = fs::remove_dir_all(&it.root);
    }

    #[test]
    fn a_long_answer_goes_as_a_file_and_as_messages_where_the_file_is_not_taken() {
        let it = setup("bridge-document");
        let answer = |number: u64, text: String| {
            it.ask("1", "tell me");
            it.state("done");
            let request = format!("[Message {number} from Telegram");
            keep_said(&it.stand.status(), &Said::Reply(text), &request);
            it.tick();
        };
        let long = "word ".repeat(4000);
        answer(1, long.clone());
        let sent = it.sent();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert!(
            sent[0].starts_with("1: reply.md of 19999 bytes: word word"),
            "{sent:?}"
        );
        // The file is not kept.
        let kept = it.bridge.connections.file.with_extension("outgoing");
        assert_eq!(fs::read_dir(kept).expect("directory").count(), 0);
        answer(2, format!("refused {long}"));
        let sent = it.sent();
        assert!(
            sent.len() > 1 && sent[0].starts_with("1: refused word"),
            "{}",
            sent.len()
        );
        let _ = fs::remove_dir_all(&it.root);
    }

    #[test]
    fn a_reply_to_a_message_of_a_group_continues_its_conversation() {
        let it = setup("bridge-group");
        let ask = |id: &str, answers: Option<&str>, text: &str| {
            let message = Incoming {
                id: id.to_owned(),
                answers: answers.map(str::to_owned),
                conversation: format!("telegram:9:-7:chain:{id}"),
                place: Place::Named,
                ..message("1", text)
            };
            it.bridge
                .handle(&it.bot.folder, App::Telegram, "9", &message, &it.sent, 100)
                .expect("handled");
        };
        ask("1", None, "what changed?");
        it.state("working");
        it.tick();
        it.state("done");
        keep_said(
            &it.stand.status(),
            &Said::Reply("Two files.".to_owned()),
            "[Message 1 from Telegram",
        );
        it.tick();
        it.did();
        it.sent();
        // The reply to the answer goes to the same agent.
        ask("2", Some("sent-1"), "which?");
        assert!(it.did()[0].starts_with("give: "), "not continued");
        ask("3", None, "something else");
        assert!(it.did()[0].starts_with("start "), "not a new chat");
        let _ = fs::remove_dir_all(&it.root);
    }

    #[test]
    fn a_bot_leaves_a_group_thread_and_only_its_name_brings_it_back() {
        let it = setup("bridge-leave");
        let say = |id: &str, place: Place, answers: Option<&str>| {
            let message = Incoming {
                id: id.to_owned(),
                answers: answers.map(str::to_owned),
                conversation: format!("telegram:9:-7:chain:{id}"),
                place,
                target: Target {
                    chat: "-7".to_owned(),
                    ..Target::default()
                },
                ..message("1", "hello")
            };
            it.bridge
                .handle(&it.bot.folder, App::Telegram, "9", &message, &it.sent, 100)
                .expect("handled");
        };
        say("1", Place::Named, None);
        it.state("working");
        let leave = |working: bool, request: &str| {
            let connections = &it.bridge.connections;
            let status = it.stand.status();
            connections.leave_thread(&it.bot.folder, &status, working, Some(request))
        };
        let asked = "[Message 1 from Telegram by Ann, your owner.]\nleave";
        assert!(leave(false, asked).is_err(), "no turn runs");
        assert!(
            leave(true, "a worker's report").is_err(),
            "not from the app"
        );
        assert_eq!(leave(true, asked), Ok(false));
        assert_eq!(leave(true, asked), Ok(true));
        it.did();
        it.state("done");
        keep_said(
            &it.stand.status(),
            &Said::Reply("NO_REPLY".to_owned()),
            asked,
        );
        it.tick();
        it.tick();
        assert_eq!(
            it.sent(),
            ["-7: Left this thread. @mention the agent to bring it back."]
        );
        // A reply that does not name it is passed by, and stays part of the thread.
        say("2", Place::Unnamed, Some("1"));
        assert!(it.did().is_empty(), "asked though it left");
        say("3", Place::Named, Some("2"));
        assert!(it.did()[0].starts_with("give: "), "not brought back");
        say("4", Place::Unnamed, Some("3"));
        assert!(!it.did().is_empty(), "the thread is followed again");
        let _ = fs::remove_dir_all(&it.root);
    }

    #[test]
    fn a_direct_chat_cannot_be_left() {
        let it = setup("bridge-leave-direct");
        it.ask("1", "bye");
        let status = it.stand.status();
        let refused = it.bridge.connections.leave_thread(
            &it.bot.folder,
            &status,
            true,
            Some("[Message 1 from Telegram by Ann"),
        );
        assert!(refused.is_err_and(|why| why.contains("a DM")));
        let _ = fs::remove_dir_all(&it.root);
    }

    #[test]
    fn someone_of_lark_is_named_from_the_chat_and_remembered() {
        let it = setup("bridge-names");
        let bot = it.bot.folder.clone();
        let mut connection = Connection::new(&bot, App::Lark, "cli_1", "Scout");
        connection.owner = Some(message("ou_1", "").author);
        it.bridge
            .connections
            .change(|list| list.push(connection))
            .expect("kept");
        let say = |id: &str, channel: &Sent| {
            let mut written = message("ou_1", "hi");
            written.id = id.to_owned();
            written.conversation = "lark:cli_1:oc_1:dm".to_owned();
            written.author.name = "Feishu/Lark user ou_1".to_owned();
            it.bridge
                .handle(&bot, App::Lark, "cli_1", &written, channel, 100)
                .expect("handled");
        };
        let named = Sent {
            name: Some("Ann Lee".to_owned()),
            ..Sent::default()
        };
        say("om_1", &named);
        assert!(it.did()[0].contains("from Feishu/Lark by Ann Lee, your owner"));
        let owner = it
            .bridge
            .connections
            .of(&bot, App::Lark)
            .and_then(|c| c.owner);
        assert_eq!(owner.map(|o| o.name).as_deref(), Some("Ann Lee"));
        // A chat that gives no names leaves the one that is known.
        it.state("done");
        say("om_2", &it.sent);
        assert!(it.did()[0].contains("by Ann Lee"));
        let _ = fs::remove_dir_all(&it.root);
    }

    #[test]
    fn a_message_says_that_it_is_worked_on_and_can_be_stopped() {
        let it = setup("bridge-status");
        let shows = Sent {
            works: true,
            ..Sent::default()
        };
        let folder = &it.bot.folder;
        it.bridge
            .handle(folder, App::Telegram, "9", &message("1", "go"), &shows, 100)
            .expect("handled");
        assert_eq!(shows.signs.take(), [" true", "working 1"]);
        it.state("working");
        it.did();
        let press = |person: &str, number: u64| {
            let stop = Stop {
                id: "q".to_owned(),
                number,
                chat: "1".to_owned(),
                person: person.to_owned(),
            };
            it.bridge.stop(folder, "9", &stop, &shows).expect("stopped");
        };
        press("2", 1);
        press("1", 7);
        assert_eq!(it.did(), Vec::<String>::new());
        let said = shows.said.take();
        assert!(said[0].starts_with("answered: Only the bot"), "{said:?}");
        assert_eq!(said[1], "toast: No active turn to stop.");
        press("1", 1);
        assert_eq!(it.did(), ["interrupt"]);
        assert_eq!(shows.signs.take(), [" false", "done status-1"]);
        press("1", 1);
        assert!(it.did().is_empty(), "stopped twice");
        let _ = fs::remove_dir_all(&it.root);
    }

    #[test]
    fn each_answer_is_sent_once_and_a_gone_terminal_is_continued() {
        let it = setup("bridge-answer");
        let (bot, stand) = (&it.bot, &it.stand);
        it.ask("1", "what changed?");
        it.ask("1", "and why?");
        it.state("working");
        it.tick();
        it.did();

        // The answer to the first message, then to the second, each once.
        it.state("done");
        fs::write(session_file(&stand.status()), "s-1\n").expect("session");
        keep_said(
            &stand.status(),
            &Said::Reply("Two files.".to_owned()),
            "[Message 1 from Telegram",
        );
        it.tick();
        keep_said(
            &stand.status(),
            &Said::Reply("A fix.".to_owned()),
            "[Message 2 from Telegram",
        );
        it.tick();
        it.tick();
        assert_eq!(it.sent(), ["1: Two files.", "1: A fix."]);

        // A terminal that is gone is continued from the session.
        it.gone();
        it.ask("1", "again");
        let again = it.did();
        assert!(
            again[0].starts_with(&format!("start {} Some(\"s-1\"): [Message 3 ", bot.folder)),
            "{again:?}"
        );
        it.gone();
        fs::remove_file(stand.status().with_extension("said")).expect("removed");
        it.tick();
        it.tick();
        assert_eq!(
            it.sent(),
            [
                "1: Scout stopped before answering. Send your message again to have it continued."
                    .to_owned()
            ]
        );
        let _ = fs::remove_dir_all(&it.root);
    }

    #[test]
    fn what_the_agent_asks_is_answered_by_the_buttons_of_the_chat_app() {
        let it = setup("chat-prompts");
        it.ask("1", "tidy up");
        it.did();
        it.sent();
        let permission = crate::status::permission_file(&it.stand.status());
        let question = crate::status::question_file(&it.stand.status());
        let tap = |number, index, person: &str| {
            let tap = Tap {
                number,
                index,
                person,
                name: "Ann",
                chat: "1",
                press: "p",
            };
            it.bridge
                .answered(&it.bot.folder, App::Telegram, "9", &tap, &it.sent)
                .expect("answered");
            it.sent()
        };

        fs::write(
            &permission,
            r#"{"tool_name":"Bash","tool_input":{"command":"ls"}}"#,
        )
        .expect("asked");
        it.state("waiting");
        it.tick();
        assert_eq!(it.sent(), ["1: 1 Bash\n\nls [Allow|Deny]"]);
        it.tick();
        assert_eq!(it.sent(), [] as [String; 0]);
        let refused = tap(1, 0, "2");
        assert!(
            refused[0].starts_with("answered: Only the bot"),
            "{refused:?}"
        );
        assert_eq!(it.did(), [] as [String; 0]);
        assert_eq!(tap(1, 0, "1"), ["retired prompt-1: ✓ Allow by Ann"]);
        assert_eq!(it.did(), ["press \"1\""]);
        assert_eq!(tap(1, 1, "1"), ["answered: Already answered."]);

        // A question that takes its place is asked in turn, and one answered on the computer loses its buttons.
        fs::remove_file(&permission).expect("answered");
        let asked = r#"{"questions":[{"question":"Which?","header":"Pick","options":[{"label":"One"},{"label":"Two"}]}]}"#;
        fs::write(&question, asked).expect("asked");
        it.tick();
        assert_eq!(it.sent(), ["1: 2 Pick\n\nWhich? [One|Two]"]);
        it.state("working");
        it.tick();
        assert_eq!(it.sent(), ["retired prompt-2: ✓ Answered in orcxide"]);
        assert_eq!(
            tap(2, 0, "1"),
            ["answered: Already answered."],
            "a closed prompt takes no press"
        );
        assert_eq!(it.did(), [] as [String; 0]);
    }
}
