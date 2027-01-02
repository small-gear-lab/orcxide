// Who may ask a bot through a chat app, and how its first owner claims it, follow Orca
// (https://github.com/stablyai/orca), commit 219953a35e:
//   src/main/local-connectors/claim-codes.ts
//   src/main/local-connectors/sender-role.ts
//   src/main/local-connectors/admission.ts
//   src/main/local-connectors/message-age.ts
//   src/main/local-connectors/text-break.ts
//   src/main/local-connectors/post-to-owner.ts
//   src/main/external-conversations/external-conversation-leave-eligibility.ts
//   src/main/external-conversations/external-conversation-leave-lines.ts
//   src/shared/connectors/connector-leave-thread-copy.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The chat apps that reach a bot from this computer: what is kept of each connection, and what is done with a
//! message that arrives. A token is in the keyring only; the file beside the homes says which bot it is of, who may
//! ask and which chat continues which conversation.

pub mod bridge;
mod context;
mod document;
mod files;
pub mod lark;
pub mod telegram;
mod telegram_html;

pub use files::Unfetched;
use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use orcxide_core::{Bots, SecretTools};
use serde::{Deserialize, Serialize};

/// A code that claims a connection lasts this long, in seconds.
const CODE_TIME: i64 = 3600;
/// After this many wrong codes in an hour, every guess is ignored until the hour is over.
const MOST_WRONG: u32 = 5;
/// A direct message that waited this long in the app is not asked any more; one of a group, less.
const DIRECT_AGE: i64 = 86_400;
const GROUP_AGE: i64 = 1_800;
/// How many of the people who wrote are kept.
const PEOPLE: usize = 200;
/// How many posts to the owner are kept for the conversation to be told of.
const POSTED: usize = 5;

/// A message a bot posts to its owner by itself, until it is sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Post {
    pub number: u64,
    pub chat: String,
    pub text: String,
    /// When it was queued, and when sending it failed last, in seconds since 1970.
    pub made: i64,
    #[serde(default)]
    pub tried: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum App {
    Telegram,
    /// Feishu, or Lark as it is called outside China.
    Lark,
}

impl App {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Telegram => "telegram",
            Self::Lark => "lark",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Telegram => "Telegram",
            Self::Lark => "Feishu/Lark",
        }
    }
}

/// Someone who wrote in the app.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
}

/// Whether the app still delivers messages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Listening {
    #[default]
    Ok,
    /// Another program reads the same bot.
    Conflict,
    /// The app did not take the token.
    Rejected,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guesses {
    since: i64,
    wrong: u32,
}

/// The agent that answers a conversation, while its terminal is there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Running {
    pub terminal: u64,
    /// Terminals are numbered anew by every daemon.
    pub daemon: String,
    pub status: PathBuf,
}

/// Where in the app an answer goes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub chat: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<i64>,
    /// The message that is replied to, in a group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
}

/// A file that a bot sends, as it was when it was given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outgoing {
    pub name: String,
    /// The copy that is sent, beside the connections.
    pub copy: PathBuf,
}

/// What a bot posts into a conversation while it works, until it is sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub number: u64,
    pub conversation: String,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Outgoing>,
    /// The number of the buttons that go under the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choices: Option<u64>,
}

/// A press of a button under a reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Press {
    /// Names the press, to answer it.
    pub id: String,
    /// The number of the buttons and which of them.
    pub number: u64,
    pub index: usize,
    /// The message that bears them, as one that the presser sent.
    pub message: Incoming,
}

/// The buttons that went, or are to go, under a reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offered {
    /// Names the reply in its buttons.
    pub number: u64,
    pub conversation: String,
    pub labels: Vec<String>,
    /// The words of the reply.
    pub question: String,
    /// One was pressed and given to the bot.
    #[serde(default)]
    pub chosen: bool,
    /// The buttons answer what the agent asks, and are no message to the bot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<Prompt>,
}

/// An approval or a question of the agent, posted with buttons.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prompt {
    /// What the hook of the agent kept of it.
    pub kept: String,
    pub approval: bool,
    pub title: String,
    /// The message that bears the buttons.
    pub message: String,
}

/// What a prompt shows: Telegram the whole `text`, Feishu / Lark a card of `title` and `body`.
pub struct Card {
    pub title: String,
    pub body: String,
    pub text: String,
    pub labels: Vec<String>,
    pub approval: bool,
}

/// How far a bot is in leaving a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Left {
    /// [`LEFT_LINE`] is still to be said there.
    Owed,
    Said,
}

/// A press of the Stop button under the message that says the agent is at work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stop {
    /// Names the press, to answer it.
    pub id: String,
    /// The number of the message that was given to the agent last, when the button was put up.
    pub number: u64,
    pub chat: String,
    pub person: String,
}

/// A conversation of the app and the chat of the bot that continues it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub target: Target,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<Running>,
    /// The id of the agent's own session, which a new terminal continues.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The number of the last message that was given to the agent.
    #[serde(default)]
    pub asked: u64,
    /// An answer to it is still to be sent.
    #[serde(default)]
    pub waiting: bool,
    /// Messages that wait until the agent can take them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued: Vec<String>,
    /// When the answer that was sent last was written, in nanoseconds.
    #[serde(default)]
    pub sent: u128,
    /// It was told that the agent waits for its owner.
    #[serde(default)]
    pub told: bool,
    /// When a message of it was last handled.
    #[serde(default)]
    pub at: i64,
    /// The message of a group given to it last: of what was said there, only what came later is given again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heard: Option<String>,
    /// The messages that bear the sign that they were taken, until they are answered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub eyes: Vec<String>,
    /// The messages of a group that belong to it, so that a reply to one of them continues it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<String>,
    /// The message that says the agent is at work, with its Stop button, while it is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    /// The bot left this thread of a group: only a message that names it brings it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Left>,
}

/// One bot of an app, connected to one bot of orcxide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connection {
    /// The folder of the bot of orcxide.
    pub bot: String,
    pub app: App,
    /// The id the app gives its bot.
    pub account: String,
    /// What it is called there, without `@`.
    pub handle: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<Person>,
    /// The code that claims it while it has no owner, and when it was made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<(String, i64)>,
    #[serde(default)]
    pub guesses: Guesses,
    /// The people the owner added.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<Person>,
    /// The first update that was not handled yet.
    #[serde(default)]
    pub offset: i64,
    #[serde(default)]
    pub listening: Listening,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conversations: Vec<Conversation>,
    /// The app gives the bot only the messages of a group that name it or reply to it.
    #[serde(default)]
    pub privacy: bool,
    /// Of a Feishu/Lark app: `feishu` or `lark`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    /// Of a Feishu/Lark app: the id of its bot, which a mention names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_id: Option<String>,
    /// The messages that arrived last, which an app may deliver again.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seen: Vec<String>,
    /// Counts the messages given to agents.
    #[serde(default)]
    pub messages: u64,
    /// The owner's direct chat with it, once they wrote there, and when they last wrote anywhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_chat: Option<String>,
    #[serde(default)]
    pub owner_used: i64,
    /// The posts to the owner that are still to be sent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub posts: Vec<Post>,
    /// What `bot reply` queued, which is still to be sent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<Reply>,
    /// The buttons that can still be pressed, the oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offered: Vec<Offered>,
    /// The number of the buttons offered last.
    #[serde(default)]
    pub offers: u64,
    /// Those sent since the owner last wrote, which the chat of that conversation has not heard of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub posted: Vec<String>,
}

impl Connection {
    pub fn new(bot: &str, app: App, account: &str, handle: &str) -> Self {
        Self {
            bot: bot.to_owned(),
            app,
            account: account.to_owned(),
            handle: handle.to_owned(),
            owner: None,
            code: None,
            guesses: Guesses::default(),
            members: Vec::new(),
            people: Vec::new(),
            offset: 0,
            listening: Listening::Ok,
            conversations: Vec::new(),
            privacy: false,
            region: None,
            open_id: None,
            seen: Vec::new(),
            messages: 0,
            owner_chat: None,
            owner_used: 0,
            posts: Vec::new(),
            replies: Vec::new(),
            offered: Vec::new(),
            offers: 0,
            posted: Vec::new(),
        }
    }

    /// Keep that `text` was sent to the owner.
    pub fn sent_to_owner(&mut self, text: &str) {
        self.posted.push(text.chars().take(1000).collect());
        let extra = self.posted.len().saturating_sub(POSTED);
        self.posted.drain(..extra);
    }

    /// The code to send to claim it, made anew when the last one is an hour old.
    pub fn claim_code(&mut self, now: i64) -> io::Result<String> {
        match &self.code {
            Some((code, made)) if now - made < CODE_TIME => Ok(code.clone()),
            _ => {
                let mut bytes = [0_u8; 8];
                File::open("/dev/urandom")?.read_exact(&mut bytes)?;
                let code = format!("pair {:06}", u64::from_le_bytes(bytes) % 1_000_000);
                self.code = Some((code.clone(), now));
                Ok(code)
            }
        }
    }

    /// Whether `text` is the code, from whoever claims it then.
    fn claims(&mut self, text: &str, now: i64) -> bool {
        let mut words = text.split_whitespace();
        let digits = match (words.next(), words.next(), words.next()) {
            (Some(pair), Some(digits), None)
                if pair.eq_ignore_ascii_case("pair")
                    && digits.len() <= 12
                    && digits.bytes().all(|b| b.is_ascii_digit()) =>
            {
                digits
            }
            _ => return false,
        };
        if now - self.guesses.since >= CODE_TIME {
            self.guesses = Guesses {
                since: now,
                wrong: 0,
            };
        }
        if self.guesses.wrong >= MOST_WRONG {
            return false;
        }
        let right = self.code.as_ref().is_some_and(|(code, made)| {
            now - made < CODE_TIME && *code == format!("pair {digits}")
        });
        if right {
            self.code = None;
            self.guesses = Guesses::default();
        } else {
            self.guesses.wrong += 1;
        }
        right
    }

    pub fn role(&self, person: &str) -> Option<Role> {
        if self.owner.as_ref().is_some_and(|owner| owner.id == person) {
            return Some(Role::Owner);
        }
        self.members
            .iter()
            .any(|member| member == person)
            .then_some(Role::Member)
    }

    /// Whether the message `id` is here for the first time.
    pub fn first(&mut self, id: &str) -> bool {
        if self.seen.iter().any(|seen| seen == id) {
            return false;
        }
        self.seen.push(id.to_owned());
        let extra = self.seen.len().saturating_sub(100);
        self.seen.drain(..extra);
        true
    }

    /// Keep who wrote, so that the owner can add them.
    fn saw(&mut self, person: &Person) {
        self.people.retain(|one| one.id != person.id);
        self.people.push(person.clone());
        let extra = self.people.len().saturating_sub(PEOPLE);
        self.people.drain(..extra);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Owner,
    Member,
}

/// A message that arrived.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Incoming {
    /// The number the app gives the message.
    pub id: String,
    /// The message it replies to.
    pub answers: Option<String>,
    /// Which conversation of the app it belongs to.
    pub conversation: String,
    pub target: Target,
    pub author: Person,
    /// Another program of the app wrote it.
    pub from_program: bool,
    pub text: String,
    /// Where it was written, and whom it is for there.
    pub place: Place,
    /// When it was written, in seconds since 1970.
    pub sent_at: i64,
    /// The message it replies to, where the app gives it whole.
    pub quoted: Option<Quoted>,
    /// The files that came with it, which are fetched when the bot is asked.
    pub files: Vec<Attachment>,
    /// What the agent is told besides the message.
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Quoted {
    pub author: Person,
    pub from_program: bool,
    pub text: String,
}

/// A file of a message, as the app names it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attachment {
    /// What the app asks it to be fetched by.
    pub key: String,
    pub name: String,
    pub mime: String,
    /// Its bytes, where the app says them.
    pub size: Option<u64>,
    pub picture: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    Direct,
    /// A group, where the bot is named or replied to.
    Named,
    /// A group, where the message is for no one in particular.
    Unnamed,
    /// A group, where it replies to someone else or opens by naming someone else.
    ToOther,
}

impl Place {
    pub const fn is_group(self) -> bool {
        !matches!(self, Self::Direct)
    }

    /// In a group, without the bot's name.
    pub const fn is_unnamed(self) -> bool {
        matches!(self, Self::Unnamed | Self::ToOther)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Ignore,
    /// It is answered without asking the bot.
    Say(String),
    Ask(Role),
}

/// What someone who may not ask is told.
pub fn refused(bot: &str) -> String {
    format!(
        "Only the bot\u{2019}s owner and people they added can ask {bot}. Ask the owner to add you."
    )
}

/// What the message is, of a bot called `name` that may be paused.
pub fn admit(
    connection: &mut Connection,
    name: &str,
    paused: bool,
    message: &Incoming,
    now: i64,
) -> Decision {
    if message.author.id.is_empty() || message.author.id == connection.account {
        return Decision::Ignore;
    }
    // Other programs would answer each other without end.
    if message.from_program {
        return Decision::Ignore;
    }
    // Until someone claims it the bot answers no one, and only the code in a direct message is read.
    if connection.owner.is_none() {
        if message.place.is_group() || !connection.claims(&message.text, now) {
            return Decision::Ignore;
        }
        connection.owner = Some(message.author.clone());
        connection.saw(&message.author);
        return Decision::Say(format!(
            "Hi {}! Send me a message anytime to ask {name}.",
            message.author.name
        ));
    }
    connection.saw(&message.author);
    let age = now - message.sent_at;
    if age
        > if message.place.is_group() {
            GROUP_AGE
        } else {
            DIRECT_AGE
        }
    {
        return Decision::Ignore;
    }
    let known = connection
        .conversations
        .iter()
        .find(|c| c.id == message.conversation);
    let continued = known.is_some();
    // Only a person who names it brings the bot back into a thread that it left.
    if known.is_some_and(|c| c.left.is_some()) && message.place != Place::Named {
        return Decision::Ignore;
    }
    let passed_by = if continued {
        message.place == Place::ToOther
    } else {
        message.place.is_unnamed()
    };
    if passed_by {
        return Decision::Ignore;
    }
    let role = connection.role(&message.author.id);
    if paused {
        return match role {
            _ if message.place.is_unnamed() => Decision::Ignore,
            Some(Role::Owner) => {
                Decision::Say(format!("{name} is paused. Turn it back on in orcxide."))
            }
            Some(Role::Member) => Decision::Say(format!(
                "{name} is paused. Ask the owner to turn it back on."
            )),
            None => Decision::Ignore,
        };
    }
    match role {
        Some(role) => Decision::Ask(role),
        // Teammates talking among themselves in a thread are not told off.
        None if message.place.is_unnamed() => Decision::Ignore,
        None => Decision::Say(refused(name)),
    }
}

/// The line that opened the block of code that `text` ends in.
fn open_fence(text: &str) -> Option<String> {
    let mut open = None;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            open = match open {
                Some(_) => None,
                None => Some(line.to_owned()),
            };
        }
    }
    open
}

/// Whether a file of this name is a picture that the apps show.
fn is_picture(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|extension| {
        ["png", "jpg", "jpeg", "webp"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// `text` in pieces of at most `most` characters, cut after a paragraph, a line or a word when one is near the end.
pub fn pieces(text: &str, most: usize) -> Vec<String> {
    let mut rest = text.trim().to_owned();
    let mut pieces = Vec::new();
    // Room to close a block of code that is cut, and to open it again.
    let room = if most > 40 && text.contains("```") {
        most - 4
    } else {
        most
    };
    while rest.chars().count() > most
        && let Some((limit, _)) = rest.char_indices().nth(room)
    {
        let least = limit * 2 / 5;
        let cut = ["\n\n", "\n", " "]
            .iter()
            .filter_map(|separator| rest[..limit].rfind(separator))
            .find(|&at| at >= least && at > 0)
            .unwrap_or(limit);
        let mut piece = rest[..cut].trim_end().to_owned();
        let mut left = rest[cut..].trim_start().to_owned();
        if let Some(fence) = open_fence(&piece).filter(|_| room < most) {
            // The block of code goes on in the next piece.
            if fence.chars().count() < cut / 2 {
                left = format!("{fence}\n{}", rest[cut..].trim_start_matches('\n'));
                piece.push_str("\n```");
            }
        }
        pieces.push(piece);
        rest = left;
    }
    if !rest.is_empty() {
        pieces.push(rest);
    }
    pieces
}

/// What is said in a thread once the bot left it; never the agent's words.
const LEFT_LINE: &str = "Left this thread. @mention the agent to bring it back.";

// Why `bot reply --leave-thread` changes nothing, in Orca's words.
const NOT_A_THREAD: &str = "Nothing changed: this chat doesn't answer a thread you follow (a DM, iMessage, \
                            GitHub or Linear can't be left this way).";
const LEAVE_STALE: &str = "Nothing changed: no request is running in this thread's chat now, so there's nothing \
                           to leave from.";
const LEAVE_MIXED: &str = "Nothing changed: this turn includes a message that isn't from a person who can ask \
                           you, so it can't be used to leave. Ask them to say it again on its own.";

/// The file of the connections of all bots, beside their homes, and the tokens in the keyring.
#[derive(Debug, Clone)]
pub struct Connections {
    file: PathBuf,
    secrets: SecretTools,
}

impl Connections {
    /// Write `bytes` into a file beside the connections that only the owner reads, to be sent and then removed.
    fn outgoing(&self, bytes: &[u8]) -> io::Result<PathBuf> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = self.file.with_extension("outgoing");
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&directory)?;
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let name = format!("{}-{}-{number}", std::process::id(), now.as_nanos());
        let file = directory.join(name);
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&file)?
            .write_all(bytes)?;
        Ok(file)
    }

    pub fn new(bots: &Bots, secrets: SecretTools) -> Self {
        Self {
            file: bots.chat_apps_file(),
            secrets,
        }
    }

    pub fn of_user(bots: &Bots) -> Self {
        Self::new(bots, SecretTools::default())
    }

    fn read(&self) -> io::Result<Vec<Connection>> {
        match fs::read(&self.file) {
            // One that cannot be read is not written over.
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    pub fn list(&self) -> Vec<Connection> {
        self.read().unwrap_or_default()
    }

    pub fn of(&self, bot: &str, app: App) -> Option<Connection> {
        self.list()
            .into_iter()
            .find(|c| c.bot == bot && c.app == app)
    }

    /// Queue `text` for the owner of `bot`, in the direct chat of the app they used last.
    pub fn post_to_owner(&self, bot: &str, text: &str, now: i64) -> Result<App, String> {
        let none = || {
            "No paired Feishu, Telegram or iMessage owner DM is connected for this bot on this host."
                .to_owned()
        };
        self.change(|list| {
            let connection = list
                .iter_mut()
                .filter(|c| c.bot == bot && c.owner.is_some())
                .max_by_key(|c| c.owner_used)?;
            // A private chat of Telegram has its person's number; Feishu/Lark takes the person's id too.
            let chat = match connection.app {
                App::Telegram => None,
                App::Lark => connection.owner_chat.clone(),
            }
            .or_else(|| connection.owner.as_ref().map(|owner| owner.id.clone()))?;
            let number = connection.posts.iter().map(|p| p.number).max().unwrap_or(0) + 1;
            connection.posts.push(Post {
                number,
                chat,
                text: text.to_owned(),
                made: now,
                tried: 0,
            });
            Some(connection.app)
        })
        .map_err(|error| error.to_string())?
        .ok_or_else(none)
    }

    /// The app of the conversation that woke the chat that reports in `status`.
    pub fn woken_app(&self, bot: &str, status: &Path) -> Option<App> {
        let woken = |c: &Conversation| c.running.as_ref().is_some_and(|r| r.status == status);
        self.list()
            .iter()
            .find(|c| c.bot == bot && c.conversations.iter().any(woken))
            .map(|c| c.app)
    }

    /// Queue `text` and copies of `files` for the conversation that the chat of `status` answers.
    pub fn queue_reply(
        &self,
        bot: &str,
        status: &Path,
        text: &str,
        files: &[PathBuf],
        choices: &[String],
    ) -> Result<App, String> {
        let woken = |c: &Conversation| c.running.as_ref().is_some_and(|r| r.status == status);
        let app = self
            .woken_app(bot, status)
            .ok_or("Run this from the chat that a chat app woke.")?;
        if !choices.is_empty() && text.encode_utf16().count() > telegram::MOST {
            return Err("Nothing was posted: the text is too long to carry buttons.".to_owned());
        }
        // The most bytes of a file that the app takes.
        let most: u64 = match app {
            App::Telegram => 50,
            App::Lark => 30,
        };
        for file in files {
            let shown = file.display();
            let size = fs::metadata(file)
                .ok()
                .filter(fs::Metadata::is_file)
                .ok_or_else(|| format!("Nothing was posted: can't read {shown}"))?
                .len();
            if size == 0 || size > most * 1024 * 1024 {
                return Err(format!(
                    "Nothing was posted: {shown} is empty or over {most} MB."
                ));
            }
        }
        let copies = files
            .iter()
            .map(|file| {
                let name = file.file_name().unwrap_or_default().to_string_lossy();
                let copy = self.outgoing(b"")?;
                fs::copy(file, &copy)?;
                Ok(Outgoing {
                    name: name.into_owned(),
                    copy,
                })
            })
            .collect::<io::Result<Vec<_>>>()
            .map_err(|error| format!("Nothing was posted: {error}"))?;
        self.change(|list| {
            let connection = list.iter_mut().find(|c| c.bot == bot && c.app == app)?;
            let conversation = connection.conversations.iter().find(|c| woken(c))?;
            let offered = (!choices.is_empty()).then(|| {
                connection.offers += 1;
                connection.offered.push(Offered {
                    number: connection.offers,
                    conversation: conversation.id.clone(),
                    labels: choices.to_vec(),
                    question: text.to_owned(),
                    chosen: false,
                    prompt: None,
                });
                // The oldest buttons expire.
                let extra = connection.offered.len().saturating_sub(50);
                connection.offered.drain(..extra);
                connection.offers
            });
            let conversation = connection.conversations.iter().find(|c| woken(c))?;
            let reply = Reply {
                number: connection
                    .replies
                    .iter()
                    .map(|r| r.number)
                    .max()
                    .unwrap_or(0)
                    + 1,
                conversation: conversation.id.clone(),
                text: text.to_owned(),
                files: copies,
                choices: offered,
            };
            connection.replies.push(reply);
            Some(app)
        })
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "Nothing was posted: the chat app is no longer connected.".to_owned())
    }

    /// Stop the bot from being asked in the thread that the chat of `status` answers, until a person names it there
    /// again. `working` says that a turn runs, and `request` is what it was given. Says whether it had left already.
    pub fn leave_thread(
        &self,
        bot: &str,
        status: &Path,
        working: bool,
        request: Option<&str>,
    ) -> Result<bool, String> {
        let left = self.change(|list| {
            let (app, conversation) =
                list.iter_mut()
                    .filter(|c| c.bot == bot)
                    .find_map(|c| {
                        let app = c.app;
                        let woken = c.conversations.iter_mut().find(|known| {
                            known.running.as_ref().is_some_and(|r| r.status == status)
                        })?;
                        Some((app, woken))
                    })
                    .ok_or(NOT_A_THREAD)?;
            // A private chat of Telegram has a number above zero, and its topics are no threads of a group.
            let group = !conversation.id.ends_with(":dm")
                && (app == App::Lark || conversation.target.chat.starts_with('-'));
            if !group {
                return Err(NOT_A_THREAD);
            }
            if !working || !conversation.waiting {
                return Err(LEAVE_STALE);
            }
            // What the owner types, and the mail of another agent, are not told apart: neither can leave.
            let from_the_app = format!(" from {} by ", app.name());
            if !request.is_some_and(|words| words.contains(&from_the_app)) {
                return Err(LEAVE_MIXED);
            }
            let already = conversation.left.is_some();
            conversation.left.get_or_insert(Left::Owed);
            Ok(already)
        });
        left.map_err(|error| {
            format!(
                "Nothing changed: orcxide couldn't save that you left, so replies here still wake you. Say it \
                 didn't work. ({error})"
            )
        })?
        .map_err(str::to_owned)
    }

    /// Read, change and write the list, one at a time.
    pub fn change<T>(&self, act: impl FnOnce(&mut Vec<Connection>) -> T) -> io::Result<T> {
        if let Some(directory) = self.file.parent() {
            fs::create_dir_all(directory)?;
        }
        let held = File::create(self.file.with_extension("lock"))?;
        held.lock()?;
        let mut list = self.read()?;
        let before = list.clone();
        let answer = act(&mut list);
        if list != before {
            let beside = self.file.with_extension("next");
            OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&beside)?
                .write_all(&serde_json::to_vec(&list)?)?;
            fs::rename(beside, &self.file)?;
        }
        Ok(answer)
    }

    /// Change the connection of `bot` to `app`, when there is one with this `account`.
    pub fn update<T>(
        &self,
        bot: &str,
        app: App,
        account: &str,
        act: impl FnOnce(&mut Connection) -> T,
    ) -> io::Result<Option<T>> {
        self.change(|list| {
            list.iter_mut()
                .find(|c| c.bot == bot && c.app == app && c.account == account)
                .map(act)
        })
    }

    fn attributes(app: App, home: &Path) -> [(&'static str, &OsStr); 2] {
        [
            ("chat-app", OsStr::new(app.key())),
            ("bot-home", home.as_os_str()),
        ]
    }

    pub fn token(&self, app: App, home: &Path) -> Result<String, String> {
        self.secrets.lookup_entry(&Self::attributes(app, home))
    }

    /// Keep `connection` and its token, in place of the one that the bot had of this app.
    pub fn connect(
        &self,
        home: &Path,
        mut connection: Connection,
        token: &str,
    ) -> Result<(), String> {
        let (app, bot) = (connection.app, connection.bot.clone());
        let elsewhere = self
            .list()
            .iter()
            .any(|c| c.app == app && c.account == connection.account && c.bot != bot);
        if elsewhere {
            return Err(crate::i18n::trf(
                "Another bot here is already connected to this {} bot.",
                &[app.name()],
            ));
        }
        self.secrets.store_entry(
            "orcxide chat app",
            &Self::attributes(app, home),
            token.trim(),
        )?;
        self.change(|list| {
            // The same bot connected again keeps whoever claimed it and whom they added.
            if let Some(known) = list
                .iter()
                .find(|c| c.bot == bot && c.app == app && c.account == connection.account)
            {
                connection = Connection {
                    handle: connection.handle.clone(),
                    listening: Listening::Ok,
                    privacy: connection.privacy,
                    region: connection.region.clone(),
                    open_id: connection.open_id.clone(),
                    owner: known.owner.clone().or_else(|| connection.owner.clone()),
                    code: known.code.clone().filter(|_| connection.owner.is_none()),
                    ..known.clone()
                };
            }
            list.retain(|c| !(c.bot == bot && c.app == app));
            list.push(connection);
        })
        .map_err(|error| error.to_string())
    }

    /// Forget the connection of `bot` to `app` and its token.
    pub fn disconnect(&self, home: &Path, bot: &str, app: App) -> Result<(), String> {
        self.secrets.clear_entry(&Self::attributes(app, home))?;
        self.change(|list| list.retain(|c| !(c.bot == bot && c.app == app)))
            .map_err(|error| error.to_string())
    }

    /// Forget every connection of a bot that is deleted.
    pub fn forget(&self, home: &Path, bot: &str) -> Result<(), String> {
        self.list()
            .into_iter()
            .filter(|c| c.bot == bot)
            .try_for_each(|c| self.disconnect(home, bot, c.app))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A stand-in of the server of an app on this computer: it answers one request with each of `answers`, and
    /// gives what was asked, head and body.
    pub fn stand_server(answers: Vec<String>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{BufRead as _, BufReader};
        let server = std::net::TcpListener::bind("127.0.0.1:0").expect("listener");
        let base = format!("http://{}", server.local_addr().expect("address"));
        let answering = std::thread::spawn(move || {
            let answered = answers.into_iter().map(|answer| {
                let (mut stream, _) = server.accept().expect("asked");
                let mut reader = BufReader::new(stream.try_clone().expect("stream"));
                let mut asked = String::new();
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).expect("head");
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("content-length")
                    {
                        length = value.trim().parse().expect("length");
                    }
                    let end = line.trim().is_empty();
                    asked.push_str(&line);
                    if end {
                        break;
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).expect("body");
                asked.push_str(&String::from_utf8_lossy(&body));
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    answer.len()
                );
                stream.write_all(head.as_bytes()).expect("answered");
                stream.write_all(answer.as_bytes()).expect("answered");
                asked
            });
            answered.collect()
        });
        (base, answering)
    }

    fn person(id: &str) -> Person {
        Person {
            id: id.to_owned(),
            name: format!("P{id}"),
            username: None,
        }
    }

    fn said(from: &str, text: &str) -> Incoming {
        Incoming {
            conversation: "c".to_owned(),
            author: person(from),
            text: text.to_owned(),
            sent_at: 1000,
            ..Incoming::default()
        }
    }

    #[test]
    fn a_connection_answers_no_one_until_its_code_claims_it() {
        let mut connection = Connection::new("scout", App::Telegram, "9", "scout_bot");
        let code = connection.claim_code(1000).expect("code");
        assert_eq!(connection.claim_code(1001).expect("same"), code);
        assert!(code.len() == 11 && code.starts_with("pair "), "{code}");
        let mut ask = |from: &str, text: &str| {
            admit(&mut connection, "Scout", false, &said(from, text), 1002)
        };
        assert_eq!(ask("1", "hello"), Decision::Ignore);
        let wrong = if code.ends_with('0') {
            "pair 1"
        } else {
            "pair 0"
        };
        for _ in 0..MOST_WRONG {
            assert_eq!(ask("2", wrong), Decision::Ignore);
        }
        // Locked: even the right code is not read for the rest of the hour.
        assert_eq!(ask("1", &code), Decision::Ignore);
        connection.guesses = Guesses::default();
        let greeted = admit(&mut connection, "Scout", false, &said("1", &code), 1002);
        assert_eq!(
            greeted,
            Decision::Say("Hi P1! Send me a message anytime to ask Scout.".to_owned())
        );
        assert_eq!(connection.role("1"), Some(Role::Owner));
        assert_eq!(connection.role("2"), None);
    }

    #[test]
    fn only_the_owner_and_those_added_ask_and_a_group_needs_the_name() {
        let mut connection = Connection::new("scout", App::Telegram, "9", "scout_bot");
        connection.owner = Some(person("1"));
        connection.members.push("2".to_owned());
        let mut ask = |message: &Incoming, paused| {
            admit(&mut connection, "Scout", paused, message, message.sent_at)
        };
        assert_eq!(ask(&said("1", "hi"), false), Decision::Ask(Role::Owner));
        assert_eq!(ask(&said("2", "hi"), false), Decision::Ask(Role::Member));
        assert_eq!(
            ask(&said("3", "hi"), false),
            Decision::Say(refused("Scout"))
        );
        assert!(matches!(ask(&said("1", "hi"), true), Decision::Say(_)));
        assert_eq!(ask(&said("3", "hi"), true), Decision::Ignore);
        assert_eq!(ask(&said("9", "hi"), false), Decision::Ignore);
        let program = Incoming {
            from_program: true,
            ..said("1", "hi")
        };
        assert_eq!(ask(&program, false), Decision::Ignore);
        let mut group = said("1", "hi");
        group.place = Place::Unnamed;
        assert_eq!(ask(&group, false), Decision::Ignore);
        group.place = Place::Named;
        assert_eq!(ask(&group, false), Decision::Ask(Role::Owner));
        let late = admit(
            &mut connection,
            "Scout",
            false,
            &group,
            1000 + GROUP_AGE + 1,
        );
        assert_eq!(late, Decision::Ignore);
        assert_eq!(connection.people.len(), 3);
    }

    #[test]
    fn a_long_answer_is_cut_where_a_line_or_a_word_ends() {
        assert_eq!(pieces("  short  ", 10), ["short"]);
        assert_eq!(pieces("one two three", 8), ["one two", "three"]);
        assert_eq!(pieces("abcd\nefgh ij", 8), ["abcd", "efgh ij"]);
        assert_eq!(pieces("ああああああ", 4), ["ああああ", "ああ"]);
        assert_eq!(pieces("", 4), [""; 0]);
    }

    #[test]
    fn a_block_of_code_that_is_cut_is_closed_and_opened_again() {
        let code = format!("```rs\n{}```", "let a = 1;\n".repeat(10));
        let cut = pieces(&code, 60);
        assert!(cut.len() > 1);
        for piece in &cut {
            assert!(piece.chars().count() <= 60, "{piece}");
            assert!(
                piece.starts_with("```rs\n") && piece.ends_with("```"),
                "{piece}"
            );
        }
    }
}
