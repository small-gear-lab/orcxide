//! `orcxide bot set`, `bot chats` and `bot memory forget`, with the names, flags and words of Orca.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 482c3f763: `src/cli/specs/bot.ts`,
//! `src/cli/specs/bot-chats-close.ts`, `src/cli/bots/bot.ts`, `src/cli/bots/bot-set.ts` and
//! `src/cli/bots/bot-chats-format.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fs;
use std::path::{Path, PathBuf};

use orcxide_core::efforts;
use orcxide_core::{
    AGENTS, Bot, BotError, BotSettings, Bots, ChatNotes, MemoryAuthor, Roots, Session,
    conversation, edit_memory_fact, is_bot_opening, memory_facts, read_memory, replace_memory,
    session_cache, session_file_of, sessions_where,
};
use serde_json::json;

use super::asks;
use super::item::Caller;
use super::offer::no_such_effort;
use crate::cli::orca::{Call, Failure, Reply, SPEC, Spec, confirmed};
use crate::config::Config;
use crate::launch::bots_of_user;
use crate::requests::Asked;

pub const SPECS: &[Spec] = &[
    Spec {
        path: "bot set",
        summary: "Set an existing bot’s default agent, model or reasoning effort",
        usage: "bot set --bot <name> [--agent <agent>] [--model <id|default>] [--effort <level|default>] [--code-work self|workers|default] [--questions chat|needs-you|default] [--all-bots] [--force] [--json]",
        flags: "bot agent model effort code-work questions all-bots force",
        switches: "all-bots force",
        notes: &[
            "Pass --agent, --model, --effort, or a combination. A choice you leave out keeps its current value unless --agent switches to another agent (which clears the old agent’s model and effort) or --model switches to a model that does not support the saved effort (which clears that effort).",
            "Pass --model default to reset the saved model and effort (applying any --effort passed in the same call), or --effort default to clear only the saved effort.",
            "A saved model or effort is replaced or cleared only with --force.",
            "--code-work and --questions set how the bot works, apart from the flags above; default follows the setting for all bots. --all-bots sets that setting.",
        ],
        run: |call| set(&World::of_user()?, call),
        ..SPEC
    },
    Spec {
        path: "bot chats",
        summary: "List a bot's chats: each one's id, title, last activity, and what it was last asked and said",
        usage: "bot chats [--bot <name>] [--all] [--json]",
        flags: "bot all",
        switches: "all",
        notes: &[
            "A bot lives on the computer that runs the command.",
            "Run from a bot's chat it lists that bot's own chats, this one marked; --bot lists another bot's.",
            "Closed chats are hidden; --all shows them too.",
        ],
        run: |call| chats(&World::of_user()?, call),
        ..SPEC
    },
    Spec {
        path: "bot asks",
        summary: "List your newest asks: pending, answered or cancelled:<cause>",
        usage: "bot asks [--json]",
        notes: &[
            "Run from a bot's chat; a bot lists only its own asks.",
            "Only the questions that the chats of Claude Code asked with choices are known.",
        ],
        run: |_| asked(&World::of_user()?),
        ..SPEC
    },
    Spec {
        path: "bot chats close",
        summary: "Close chats a bot is done with; their history stays and they can be opened again",
        usage: "bot chats close <chat-id>... [--bot <name>] [--json]",
        flags: "bot chat",
        positional: &["chat..."],
        notes: &[
            "A closed chat leaves `orcxide bot chats` (--all still lists it). `orcxide bot chats open <chat-id>` opens it again with its history. No command deletes a chat.",
            "The chat you run this from is left open. A program that runs in the chat's terminal is not stopped.",
            "Takes up to 100 ids at once, as `orcxide bot chats` prints them.",
        ],
        run: |call| close(&World::of_user()?, call),
        ..SPEC
    },
    Spec {
        path: "bot chats open",
        summary: "Open one of a bot's chats in its tab bar, by the id `orcxide bot chats` prints",
        usage: "bot chats open <chat-id> [--bot <name>] [--focus] [--json]",
        flags: "bot chat focus",
        switches: "focus",
        positional: &["chat"],
        notes: &[
            "Gives a chat its tab in the bot's home again, with its history. It needs an open window, which shows the tab; --focus changes nothing more.",
            "The id may carry its chat: prefix. `orcxide bot chats --all` lists closed chats with their ids.",
        ],
        run: |call| open(&World::of_user()?, call),
        ..SPEC
    },
    Spec {
        path: "bot new-chat",
        summary: "Start a new Home Chat: the bot forgets this conversation but keeps its soul and memory",
        usage: "bot new-chat [--bot <name>] [--json]",
        flags: "bot",
        notes: &[
            "The old chat stays in history. Run from a bot’s Home Chat it starts that bot’s, once its owner asks.",
        ],
        run: |call| new_chat(&World::of_user()?, call),
        ..SPEC
    },
    Spec {
        path: "bot memory forget",
        summary: "Take a fact out of MEMORY.md",
        usage: "bot memory forget --fact <text> [--bot <name>] --force [--json]",
        flags: "fact bot force",
        switches: "force",
        notes: &["Pass the fact’s words, or its whole line. Every line stating it goes."],
        run: |call| forget(&World::of_user()?, call),
        ..SPEC
    },
];

/// The bots, the places that keep their chats, and who asks.
const NOTHING_CHANGED: &str = "In a chat it takes a turn of only their own messages; Settings in orcxide always works. Nothing was changed: tell whoever asked, and leave SOUL.md and MEMORY.md as they are.";

/// What anyone else is told, in Orca's words (`src/shared/bots/settings/bot-work-choice-values.ts` at commit
/// ff0a65441, Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`).
static CHOICES_REFUSAL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!(
        "Only your owner can change \"Use worker agents\" and \"Track tasks and questions\", in orcxide. {NOTHING_CHANGED}"
    )
});
static DEFAULTS_REFUSAL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!(
        "Only your owner can change the default for all their bots, in orcxide. {NOTHING_CHANGED}"
    )
});

/// Whether the command comes of the owner: a shell with no agent in it, or a bot's chat in a turn that their own
/// message opened. It keeps an agent from doing this unasked; it is no wall against a program that goes out of its
/// way.
fn owners_request() -> bool {
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    let bot = set(crate::launch::BOT_VARIABLE);
    let agent =
        bot || set(crate::status::AGENT_VARIABLE) || set("CLAUDECODE") || set("CODEX_THREAD_ID");
    !agent
        || bot
            && crate::status::own_file()
                .is_some_and(|file| crate::turns::owners_turn(std::path::Path::new(&file)))
}

struct World {
    bots: Bots,
    /// Whether how bots work may be changed by who calls: the owner's own shell, or a bot in a turn of the
    /// owner's message.
    may_change_work: bool,
    places: Vec<Roots>,
    cache: Option<PathBuf>,
    caller: Option<Bot>,
    /// The conversation that the command is given in.
    own_chat: Option<String>,
    /// Where an open window is asked.
    window: Option<PathBuf>,
    /// The settings of the user, for what holds for every bot.
    settings_file: Option<PathBuf>,
}

impl World {
    fn of_user() -> Result<Self, Failure> {
        let bots = bots_of_user().ok_or_else(|| Failure::runtime("HOME is not set"))?;
        let here = std::env::current_dir().map_err(Failure::runtime)?;
        let caller = Caller::here(&bots, &here);
        let own_chat = caller.chat.and_then(|file| {
            let said = fs::read_to_string(crate::status::session_file(&file)).ok()?;
            Some(said.trim().to_owned())
        });
        let accounts = Config::load().map_err(Failure::runtime)?.agents.accounts;
        let accounts = accounts.into_iter().map(|account| {
            // Only the directory of its agent is looked in; the others are a path without sessions.
            let mut roots = Roots::under(&account.directory.join("none"));
            if account.agent == "codex" {
                roots.codex = account.directory;
            } else {
                roots.claude = account.directory;
            }
            roots
        });
        Ok(Self {
            may_change_work: owners_request(),
            places: Roots::of_user().into_iter().chain(accounts).collect(),
            cache: session_cache(),
            caller: caller.bot,
            own_chat,
            window: crate::requests::socket(),
            settings_file: Config::user_file(),
            bots,
        })
    }

    /// The bot that `--bot` names, else the one whose chat the command is given in.
    fn bot(&self, call: &Call) -> Result<Bot, Failure> {
        call.optional("bot").map_or_else(
            || {
                let unnamed = || Failure::argument("Missing required --bot");
                self.caller.clone().ok_or_else(unnamed)
            },
            |name| {
                let unknown = |error: BotError| Failure::new("bot_not_found", error.to_string());
                self.bots.find(name).map_err(unknown)
            },
        )
    }

    /// The recorded chats of `bot`, the latest first.
    fn chats(&self, bot: &Bot) -> Vec<(Roots, Session)> {
        let mut found: Vec<(Roots, Session)> = self
            .places
            .iter()
            .flat_map(|roots| {
                let in_home = |s: &Session| s.directory.as_deref() == Some(bot.home.as_path());
                sessions_where(roots, CHATS, self.cache.as_deref(), in_home)
                    .into_iter()
                    .map(|session| (roots.clone(), session))
            })
            .collect();
        found.sort_by_key(|(_, session)| std::cmp::Reverse(session.modified));
        found
    }
}

/// The ids of the recorded chats of `bot`.
pub fn chat_ids(bot: &Bot) -> Vec<String> {
    let Ok(world) = World::of_user() else {
        return Vec::new();
    };
    let chats = world.chats(bot);
    chats.into_iter().map(|(_, session)| session.id).collect()
}

/// How many chats of a bot are looked for.
const CHATS: usize = 500;
/// How many ids `chats close` takes.
const CLOSED_AT_ONCE: usize = 100;

fn set(world: &World, call: &Call) -> Result<Reply, Failure> {
    if call.has("code-work") || call.has("questions") {
        return set_work(world, call);
    }
    let (agent, model) = (call.optional("agent"), call.optional("model"));
    let effort = call.optional("effort");
    if agent.is_none() && model.is_none() && effort.is_none() {
        return Err(Failure::argument("Pass --agent, --model, or --effort."));
    }
    let name = call.required("bot")?;
    let bot = world
        .bots
        .find(name)
        .map_err(|error| Failure::new("bot_not_found", error.to_string()))?;
    let mut settings: BotSettings = bot.settings.clone();
    if let Some(agent) = agent {
        if !AGENTS.iter().any(|known| known.id == agent) {
            return Err(Failure::argument(format!("There is no agent {agent}.")));
        }
        if agent != settings.agent {
            settings.model = None;
            settings.effort = None;
        }
        agent.clone_into(&mut settings.agent);
    }
    if let Some(model) = model {
        settings.model = (!model.eq_ignore_ascii_case("default")).then(|| model.to_owned());
        if settings.model.is_none() {
            settings.effort = None;
        }
    }
    let levels = efforts(
        &settings.agent,
        settings.model.as_deref().unwrap_or_default(),
    );
    if let Some(effort) = effort {
        if effort.eq_ignore_ascii_case("default") {
            settings.effort = None;
        } else if levels.contains(&effort) {
            settings.effort = Some(effort.to_owned());
        } else {
            return Err(Failure::argument(no_such_effort(
                &settings.agent,
                effort,
                levels,
            )));
        }
    } else if settings
        .effort
        .as_deref()
        .is_some_and(|kept| !levels.contains(&kept))
    {
        settings.effort = None;
    }
    // Every saved choice that would go is named before it does.
    let lost: Vec<String> = [
        ("model", &bot.settings.model, &settings.model),
        ("effort", &bot.settings.effort, &settings.effort),
    ]
    .into_iter()
    .filter_map(|(what, before, after)| {
        let before = before
            .as_ref()
            .filter(|before| after.as_ref() != Some(*before))?;
        Some(format!("the {what} {before}"))
    })
    .collect();
    if !lost.is_empty() {
        confirmed(call, &format!("{} of {}", lost.join(" and "), bot.name))?;
    }
    let updated = world
        .bots
        .change(&bot.folder, "", settings)
        .map_err(|error| Failure::runtime(error.to_string()))?;
    let model = updated.settings.model.as_deref();
    let effort = updated.settings.effort.as_deref();
    let with_effort = effort.map_or_default(|effort| format!(" at {effort} effort"));
    let text = format!(
        "Updated {}'s default for future chats and automations to {} with {}{with_effort}.",
        updated.name,
        updated.settings.agent,
        model.unwrap_or("the default model")
    );
    Ok(Reply {
        result: json!({"bot": {"name": updated.name, "agent": updated.settings.agent, "model": model, "effort": effort}}),
        text,
    })
}

/// A title in one line, without what would steer the terminal.
fn one_line(text: &str) -> String {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    let line = words.join(" ");
    if line.chars().count() > 160 {
        format!("{}…", line.chars().take(160).collect::<String>())
    } else {
        line
    }
}

fn ago(modified: u64, now: u64) -> String {
    let seconds = now.saturating_sub(modified);
    match seconds {
        0..60 => "just now".to_owned(),
        60..3600 => format!("{}m ago", seconds / 60),
        3600..86400 => format!("{}h ago", seconds / 3600),
        _ => format!("{}d ago", seconds / 86400),
    }
}

/// What was last asked in a chat, for the agents whose conversation can be read.
fn last_asked(roots: &Roots, session: &Session) -> Option<String> {
    let file = session_file_of(roots, session.agent, &session.id)?;
    let messages = conversation(session.agent, &file);
    let asked = messages.iter().rfind(|m| m.from_user && !m.tool)?;
    Some(one_line(&asked.text))
}

fn title(bot: &Bot, notes: &ChatNotes, session: &Session) -> String {
    let own = (!is_bot_opening(&session.title, &bot.home)).then_some(session.title.as_str());
    one_line(notes.name(&session.id).or(own).unwrap_or_default())
}

fn chats(world: &World, call: &Call) -> Result<Reply, Failure> {
    let bot = world.bot(call)?;
    let notes = ChatNotes::read(&bot.home).map_err(Failure::runtime)?;
    let now = u64::try_from(jiff::Timestamp::now().as_second()).unwrap_or_default();
    let mut rows = Vec::new();
    let mut records = Vec::new();
    for (roots, session) in world.chats(&bot) {
        let closed = notes.removed(&session.id);
        if closed && !call.has("all") {
            continue;
        }
        let title = title(&bot, &notes, &session);
        let own = world.own_chat.as_deref() == Some(&session.id);
        let asked = last_asked(&roots, &session);
        let said = one_line(&session.preview);
        let name = match (closed, title.is_empty()) {
            (true, true) => "earlier chat, closed (takes no mail)".to_owned(),
            (true, false) => format!("earlier chat, closed (takes no mail)  {title:?}"),
            (false, true) => "(untitled)".to_owned(),
            (false, false) => format!("{title:?}"),
        };
        let mut row = format!(
            "chat:{}  {name}  active {}",
            session.id,
            ago(session.modified, now)
        );
        if own {
            row.push_str("  (this chat)");
        }
        for (label, words) in [
            ("last asked: ", asked.clone()),
            ("last said:  ", Some(said.clone())),
        ] {
            if let Some(words) = words.filter(|words| !words.is_empty()) {
                row = format!("{row}\n  {label}{words}");
            }
        }
        rows.push(row);
        records.push(
            json!({"id": session.id, "title": title, "agent": session.agent,
            "lastActivityAt": session.modified.saturating_mul(1000), "lastAsked": asked,
            "lastSaid": said, "closed": closed, "self": own}),
        );
    }
    let text = if rows.is_empty() {
        format!("{} has no chat that takes mail.", bot.name)
    } else {
        rows.push(
            "Titles only help match your owner's words; if more than one chat fits, ask them which."
                .to_owned(),
        );
        rows.join("\n\n")
    };
    Ok(Reply {
        result: json!({"bot": bot.name, "chats": records}),
        text,
    })
}

fn asked(world: &World) -> Result<Reply, Failure> {
    let bot = world.caller.clone().ok_or_else(|| {
        Failure::argument("Run this from the bot's chat; a bot lists only its own asks.")
    })?;
    let now = u64::try_from(jiff::Timestamp::now().as_second()).unwrap_or_default();
    let mut found = Vec::new();
    for (roots, session) in world.chats(&bot) {
        if session.agent != "claude" {
            continue;
        }
        let Some(file) = session_file_of(&roots, session.agent, &session.id) else {
            continue;
        };
        let asks = asks::of_transcript(&file);
        found.extend(asks.into_iter().map(|ask| (session.id.clone(), ask)));
    }
    let (records, text) = asks::said(found, |at| ago(at, now));
    Ok(Reply {
        result: json!({"bot": bot.name, "asks": records}),
        text,
    })
}

fn chat_id(given: &str) -> &str {
    given.strip_prefix("chat:").unwrap_or(given)
}

fn close(world: &World, call: &Call) -> Result<Reply, Failure> {
    let bot = world.bot(call)?;
    let given = call.all("chat");
    if given.is_empty() {
        return Err(Failure::argument("Missing <chat-id>"));
    }
    if given.len() > CLOSED_AT_ONCE {
        return Err(Failure::argument(format!(
            "Takes up to {CLOSED_AT_ONCE} ids at once."
        )));
    }
    let notes = ChatNotes::read(&bot.home).map_err(Failure::runtime)?;
    let known = world.chats(&bot);
    let mut rows = Vec::new();
    let mut records = Vec::new();
    let mut closed = false;
    for id in given.into_iter().map(chat_id) {
        let session = known.iter().find(|(_, s)| s.id == id).map(|(_, s)| s);
        let title = session.map_or_default(|s| title(&bot, &notes, s));
        let (status, reason) = if session.is_none() {
            ("refused", Some("there is no such chat"))
        } else if world.own_chat.as_deref() == Some(id) {
            ("refused", Some("this is the chat you run this from"))
        } else if notes.removed(id) {
            ("already-closed", None)
        } else {
            ChatNotes::close(&bot.home, id).map_err(Failure::runtime)?;
            closed = true;
            ("closed", None)
        };
        let named = if title.is_empty() {
            format!("chat:{id}")
        } else {
            format!("chat:{id}  {title:?}")
        };
        rows.push(match (status, reason) {
            (_, Some(reason)) => format!("Left open: {named}  {reason}"),
            ("closed", None) => format!("Closed: {named}"),
            _ => format!("Already closed: {named}"),
        });
        records.push(json!({"chatId": id, "title": title, "status": status, "reason": reason}));
    }
    if closed {
        rows.push(format!(
            "Open one again: orcxide bot chats open <chat-id> --bot={}",
            bot.folder
        ));
    }
    Ok(Reply {
        result: json!({"bot": bot.name, "chats": records}),
        text: rows.join("\n"),
    })
}

fn new_chat(world: &World, call: &Call) -> Result<Reply, Failure> {
    let bot = world.bot(call)?;
    let asked = Asked::NewChat {
        home: bot.home.clone(),
    };
    let window = world.window.as_deref().unwrap_or_else(|| Path::new(""));
    crate::requests::tell(window, &asked).map_err(|why| Failure::new("no_window", why))?;
    Ok(Reply {
        result: json!({"bot": bot.name}),
        text: "Started a new Home Chat. The old one stays in history.".to_owned(),
    })
}

fn open(world: &World, call: &Call) -> Result<Reply, Failure> {
    let bot = world.bot(call)?;
    let id = chat_id(call.required("chat")?);
    let session = world.chats(&bot).into_iter().find(|(_, s)| s.id == id);
    let (_, session) = session
        .ok_or_else(|| Failure::new("chat_not_found", format!("{} has no chat {id}.", bot.name)))?;
    let asked = Asked::Chat {
        home: bot.home.clone(),
        session: id.to_owned(),
    };
    let window = world.window.as_deref().unwrap_or_else(|| Path::new(""));
    crate::requests::tell(window, &asked).map_err(|why| Failure::new("no_window", why))?;
    ChatNotes::reopen(&bot.home, id).map_err(Failure::runtime)?;
    let notes = ChatNotes::read(&bot.home).map_err(Failure::runtime)?;
    let title = title(&bot, &notes, &session);
    let named = if title.is_empty() {
        id.to_owned()
    } else {
        format!("{title:?}")
    };
    Ok(Reply {
        result: json!({"bot": bot.name, "chatId": id, "title": title, "focused": true}),
        text: format!("Opened and focused {named} in {}'s tabs.", bot.name),
    })
}

fn forget(world: &World, call: &Call) -> Result<Reply, Failure> {
    let fact = call
        .optional("fact")
        .ok_or_else(|| Failure::argument("Missing --fact"))?;
    let bot = world.bot(call)?;
    let before = read_memory(&bot.home).map_err(Failure::runtime)?;
    let lines: Vec<&str> = before.lines().collect();
    let wanted = fact.trim();
    let states: Vec<_> = memory_facts(&before)
        .into_iter()
        .filter(|found| {
            found.text == wanted || lines.get(found.line).is_some_and(|l| l.trim() == wanted)
        })
        .collect();
    if states.is_empty() {
        return Err(Failure::argument(
            "No line in MEMORY.md states that fact. Pass its words as the line has them.",
        ));
    }
    let lost: Vec<&str> = states
        .iter()
        .filter_map(|f| lines.get(f.line).copied())
        .collect();
    confirmed(
        call,
        &format!("from MEMORY.md of {}: {}", bot.name, lost.join(" / ")),
    )?;
    // From the last one, so that the numbers of those above stay.
    let mut next = before.clone();
    for found in states.iter().rev() {
        next = edit_memory_fact(&next, found, "").ok_or_else(|| Failure::runtime("MEMORY.md"))?;
    }
    if !replace_memory(&bot.home, &before, &next).map_err(Failure::runtime)? {
        return Err(Failure::runtime(
            "MEMORY.md changed meanwhile; nothing was written.",
        ));
    }
    let now = jiff::Timestamp::now().as_second();
    let history = world.bots.memory_history(&bot.folder);
    history
        .observe(&next, MemoryAuthor::Owner, now)
        .map_err(Failure::runtime)?;
    Ok(Reply {
        result: json!({"forgot": true}),
        text: "Forgot it.".to_owned(),
    })
}

/// What `--code-work` or `--questions` asks for.
#[derive(Clone, Copy)]
enum Answer {
    Default,
    Own(bool),
}

impl Answer {
    const fn value(self) -> Option<bool> {
        match self {
            Self::Default => None,
            Self::Own(value) => Some(value),
        }
    }
}

/// `--code-work` or `--questions`, when it is given.
fn work_flag(call: &Call, name: &str, on: &str, off: &str) -> Result<Option<Answer>, Failure> {
    let Some(said) = call.optional(name) else {
        return Ok(None);
    };
    match said.to_ascii_lowercase().as_str() {
        said if said == on => Ok(Some(Answer::Own(true))),
        said if said == off => Ok(Some(Answer::Own(false))),
        "default" => Ok(Some(Answer::Default)),
        _ => Err(Failure::argument(
            "Pass --code-work self, workers or default; --questions chat, needs-you or default.",
        )),
    }
}

/// How one bot works, or with `--all-bots` how every bot without its own answer does.
fn set_work(world: &World, call: &Call) -> Result<Reply, Failure> {
    if ["agent", "model", "effort"]
        .iter()
        .any(|flag| call.has(flag))
    {
        return Err(Failure::argument(
            "Set --code-work and --questions apart from --agent, --model and --effort.",
        ));
    }
    if !world.may_change_work {
        return Err(Failure::argument(if call.has("all-bots") {
            DEFAULTS_REFUSAL.as_str()
        } else {
            CHOICES_REFUSAL.as_str()
        }));
    }
    let workers = work_flag(call, "code-work", "workers", "self")?;
    let tasks = work_flag(call, "questions", "needs-you", "chat")?;
    let state = |value: Option<bool>| match value {
        None => "as the default",
        Some(true) => "on",
        Some(false) => "off",
    };
    let saved: Vec<String> = [
        ("Use worker agents", workers),
        ("Track tasks and questions", tasks),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some(format!("\"{name}\" is {}", state(value?.value()))))
    .collect();
    let said = |who: &str| {
        format!(
            "Saved for {who}: {}. Chats that start from now on follow; running workers finish and open items stay. If someone asked you for this in chat, tell them in one line what changed.",
            saved.join(", ")
        )
    };
    if call.has("all-bots") {
        let reset = |answer| matches!(answer, Some(Answer::Default));
        if call.has("bot") || reset(workers) || reset(tasks) {
            return Err(Failure::argument(
                "--all-bots takes no --bot, and self|workers or chat|needs-you, not default.",
            ));
        }
        let file = world
            .settings_file
            .as_deref()
            .ok_or_else(|| Failure::runtime("HOME is not set"))?;
        for (key, value) in [("bots.use_workers", workers), ("bots.track_tasks", tasks)] {
            if let Some(value) = value.and_then(Answer::value) {
                crate::workbench::write_setting(file, key, Some(value.into()))
                    .map_err(Failure::runtime)?;
            }
        }
        return Ok(Reply {
            result: json!({"saved": true}),
            text: said("every bot without its own answer"),
        });
    }
    let bot = world.bot(call)?;
    let mut work = bot.settings.work;
    if let Some(workers) = workers {
        work.use_workers = workers.value();
    }
    if let Some(tasks) = tasks {
        work.track_tasks = tasks.value();
    }
    let settings = BotSettings {
        work,
        ..bot.settings.clone()
    };
    let unsaved = |error: BotError| Failure::runtime(error.to_string());
    let updated = world
        .bots
        .change(&bot.folder, "", settings)
        .map_err(unsaved)?;
    world.bots.refresh_preamble(&updated).map_err(unsaved)?;
    Ok(Reply {
        result: json!({"saved": true}),
        text: said(&updated.name),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::orca::test_call;

    fn world(root: &Path) -> World {
        let mut roots = Roots::under(&root.join("none"));
        roots.claude = root.join("claude");
        World {
            may_change_work: true,
            bots: Bots::new(root.join("bots")),
            places: vec![roots],
            cache: None,
            caller: None,
            own_chat: Some("two".to_owned()),
            window: Some(root.join("window.sock")),
            settings_file: Some(root.join("config.toml")),
        }
    }

    fn settings() -> BotSettings {
        BotSettings {
            agent: "claude".to_owned(),
            model: Some("opus".to_owned()),
            effort: None,
            work: orcxide_core::OwnWork::default(),
            directory: None,
            permissions: None,
            project: None,
            paused: false,
            muted: false,
            notifications: orcxide_core::BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        }
    }

    fn record(root: &Path, home: &Path, id: &str, words: &str) {
        let directory = root.join("claude/projects/bot");
        fs::create_dir_all(&directory).expect("directory");
        let line = json!({"type": "user", "cwd": home, "sessionId": id,
            "message": {"role": "user", "content": words}});
        fs::write(directory.join(format!("{id}.jsonl")), format!("{line}\n")).expect("session");
    }

    #[test]
    fn an_agent_outside_the_owners_turn_changes_nothing_of_how_bots_work() {
        let root = std::env::temp_dir().join(format!("orcxide-work-gate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut world = world(&root);
        world.may_change_work = false;
        world.bots.create("scout", settings()).expect("bot");
        let words = ["--bot", "scout", "--code-work", "self"];
        let call = test_call("bot set", &root, &words);
        let Err(failure) = set_work(&world, &call) else {
            panic!("refused");
        };
        let refused = failure.message;
        assert!(
            refused.starts_with("Only your owner can change"),
            "{refused}"
        );
        let kept = world.bots.get("scout").expect("kept");
        assert_eq!(kept.settings.work.use_workers, None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn how_a_bot_works_is_set_for_all_or_for_one() {
        let root = std::env::temp_dir().join(format!("orcxide-botwork-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let world = world(&root);
        world.bots.create("triage", settings()).expect("bot");
        let call = |command, words: &[&str]| test_call(command, &root, words);
        let ran = |done: Result<Reply, Failure>| done.map(|reply| reply.text);
        let words = ["--code-work", "self", "--all-bots"];
        ran(set(&world, &call("bot set", &words))).expect("every bot");
        let written = fs::read_to_string(root.join("config.toml")).expect("written");
        assert!(written.contains("use_workers = false"), "{written}");
        let words = ["--bot", "triage", "--questions", "chat"];
        let said = ran(set(&world, &call("bot set", &words))).expect("chat");
        assert!(
            said.contains("\"Track tasks and questions\" is off"),
            "{said}"
        );
        let kept = world.bots.find("triage").expect("bot");
        assert_eq!(kept.settings.work.track_tasks, Some(false));
        let preamble = fs::read_to_string(world.bots.write_preamble(&kept).expect("told"));
        let preamble = preamble.expect("read");
        assert!(preamble.contains("Delegate code work"), "{preamble}");
        assert!(preamble.contains("Add no items"), "{preamble}");
        assert!(
            !preamble.contains("--status needs-you --comment"),
            "{preamble}"
        );
        let words = [
            "--bot",
            "triage",
            "--questions",
            "default",
            "--code-work",
            "self",
        ];
        ran(set(&world, &call("bot set", &words))).expect("set");
        let kept = world.bots.find("triage").expect("bot");
        let preamble = fs::read_to_string(world.bots.write_preamble(&kept).expect("told"));
        let preamble = preamble.expect("read");
        assert!(preamble.contains("Do code work yourself"), "{preamble}");
        assert!(
            preamble.contains("--status needs-you --comment"),
            "{preamble}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_bot_is_changed_and_its_chats_and_memory_are_looked_after() {
        let root = std::env::temp_dir().join(format!("orcxide-botorca-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let world = world(&root);
        let bot = world.bots.create("triage", settings()).expect("bot");
        let call = |command, words: &[&str]| test_call(command, &root, words);
        let ran = |done: Result<Reply, Failure>| done.map(|reply| reply.text);

        let words = ["--bot", "triage", "--model", "sonnet"];
        let refused = ran(set(&world, &call("bot set", &words))).expect_err("kept");
        assert!(
            refused.message.contains("the model opus"),
            "{}",
            refused.message
        );
        let words = ["--bot", "triage", "--agent", "codex", "--force"];
        ran(set(&world, &call("bot set", &words))).expect("set");
        let kept = world.bots.find("triage").expect("bot").settings;
        assert_eq!((kept.agent.as_str(), kept.model), ("codex", None));
        let effort_of = || world.bots.find("triage").expect("bot").settings.effort;
        let words = ["--bot", "triage", "--effort", "high"];
        ran(set(&world, &call("bot set", &words))).expect("set");
        assert_eq!(effort_of().as_deref(), Some("high"));
        // A saved effort is named before it is replaced or cleared.
        for gone in [["--effort", "low"], ["--effort", "default"]] {
            let words = ["--bot", "triage", gone[0], gone[1]];
            let refused = ran(set(&world, &call("bot set", &words))).expect_err("kept");
            assert!(
                refused.message.contains("the effort high of triage"),
                "{}",
                refused.message
            );
        }
        let words = ["--bot", "triage", "--effort", "huge", "--force"];
        assert!(ran(set(&world, &call("bot set", &words))).is_err());
        assert_eq!(effort_of().as_deref(), Some("high"));
        let words = ["--bot", "triage", "--effort", "default", "--force"];
        ran(set(&world, &call("bot set", &words))).expect("cleared");
        assert_eq!(effort_of(), None);

        record(&root, &bot.home, "one", "Look at the queue");
        record(&root, &bot.home, "two", "And the logs");
        let listed = ran(chats(&world, &call("bot chats", &["--bot", "triage"]))).expect("chats");
        assert!(
            listed.contains("chat:one  \"Look at the queue\""),
            "{listed}"
        );
        assert!(listed.contains("last asked: And the logs"), "{listed}");
        assert!(listed.contains("(this chat)"), "{listed}");
        let words = ["chat:one", "two", "three", "--bot", "triage"];
        let said = ran(close(&world, &call("bot chats close", &words))).expect("close");
        assert!(said.contains("Closed: chat:one"), "{said}");
        assert!(said.contains("Left open: chat:two"), "{said}");
        assert!(
            said.contains("Left open: chat:three  there is no such chat"),
            "{said}"
        );
        let listed = ran(chats(&world, &call("bot chats", &["--bot", "triage"]))).expect("chats");
        assert!(!listed.contains("chat:one"), "{listed}");
        let words = ["--bot", "triage", "--all"];
        let listed = ran(chats(&world, &call("bot chats", &words))).expect("all");
        assert!(listed.contains("closed (takes no mail)"), "{listed}");

        let words = ["one", "--bot", "triage"];
        let refused = ran(open(&world, &call("bot chats open", &words))).expect_err("no window");
        assert_eq!(refused.code, "no_window");
        let listener = crate::requests::listen(&root.join("window.sock")).expect("listen");
        ran(open(&world, &call("bot chats open", &words))).expect("opened");
        let asked = Asked::Chat {
            home: bot.home.clone(),
            session: "one".to_owned(),
        };
        assert_eq!(crate::requests::take(&listener), [asked]);
        assert!(!ChatNotes::read(&bot.home).expect("notes").removed("one"));

        let memory = "- Deploys are on Friday\n- The queue is triaged daily\n";
        fs::write(bot.home.join("MEMORY.md"), memory).expect("memory");
        let words = ["--bot", "triage", "--fact", "Deploys are on Friday"];
        let refused = ran(forget(&world, &call("bot memory forget", &words))).expect_err("kept");
        assert!(refused.message.contains("Friday"), "{}", refused.message);
        let words = [
            "--bot",
            "triage",
            "--fact",
            "Deploys are on Friday",
            "--force",
        ];
        ran(forget(&world, &call("bot memory forget", &words))).expect("forgot");
        let left = read_memory(&bot.home).expect("memory");
        assert_eq!(left, "- The queue is triaged daily\n");
        assert!(ran(forget(&world, &call("bot memory forget", &words))).is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
