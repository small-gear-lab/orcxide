//! What the hooks of agents give them to read: a bot's Home Chat the notes of the automation results that arrived,
//! once, and any chat what it needs to know of the bots that a message names. Claude Code and Codex add what their
//! `UserPromptSubmit` hook prints to what the model reads.

use std::path::Path;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use orcxide_core::{
    Addressed, Bot, Bots, ChatNotes, ChatResults, HomeChat, Item, Named, PickedChat, WorkChoices,
    chat_picks, mention_context, mentions, result_preamble, soul_description, work_change,
};
use serde_json::Value;

use crate::status::quote;

/// The variable that says how the bot works as its chat was told: `use_workers,track_tasks`.
pub const WORK_VARIABLE: &str = "ORCXIDE_BOT_WORK";

pub fn work_words(work: WorkChoices) -> String {
    format!("{},{}", work.use_workers, work.track_tasks)
}

fn work_said(words: &str) -> Option<WorkChoices> {
    let (workers, tasks) = words.split_once(',')?;
    Some(WorkChoices {
        use_workers: workers.parse().ok()?,
        track_tasks: tasks.parse().ok()?,
    })
}

/// What the chat of the bot in `folder` that reports in `status` is to be told of a change of how it works, once.
/// `told` is what it was launched with.
pub fn work_note(bots: &Bots, folder: &str, status: &Path, told: &str) -> Option<String> {
    let bot = bots.get(folder).ok()?;
    let now = bot.settings.work.over(bots.work_choices());
    let file = status.with_extension("work");
    // What the last note said, for this launch.
    let kept = std::fs::read_to_string(&file).ok();
    let last = kept.as_deref().and_then(|kept| {
        let (launch, last) = kept.split_once(' ')?;
        (launch == told).then_some(last)
    });
    let before = work_said(last.unwrap_or(told))?;
    let note = work_change(&bot.settings.agent, before, now)?;
    std::fs::write(file, format!("{told} {}", work_words(now))).ok()?;
    Some(note)
}

/// How much of what a bot is for is said.
const PURPOSE: usize = 120;

/// What to print for the hook with `input`, of the agent of the bot in `folder` that reports in `status`.
pub fn context(bots: &Bots, folder: &str, status: &Path, input: &str) -> Option<String> {
    let payload: Value = serde_json::from_str(input).ok()?;
    let field = |name| payload.get(name).and_then(Value::as_str);
    let event = field("hook_event_name")?;
    let cleared = event == "SessionStart" && field("source") == Some("clear");
    if event != "UserPromptSubmit" && !cleared {
        return None;
    }
    let bot = bots.get(folder).ok()?;
    let items = field("prompt")
        .filter(|_| !cleared)
        .and_then(|prompt| item_notes(bots, &bot, status, prompt));
    let results = home_results(&bot, status, field("session_id"), cleared);
    let said: Vec<String> = [results, items].into_iter().flatten().collect();
    (!said.is_empty()).then(|| said.join("\n\n"))
}

/// What the turn is told of the items of its chat.
fn item_notes(bots: &Bots, bot: &Bot, status: &Path, prompt: &str) -> Option<String> {
    let all = bots.items().list().ok()?;
    let own: Vec<Item> = all.into_iter().filter(|i| i.bot == bot.folder).collect();
    if own.is_empty() {
        return None;
    }
    let questions = if bot.settings.work.over(bots.work_choices()).track_tasks {
        crate::bot_item_notes::Questions::NeedsYou
    } else {
        crate::bot_item_notes::Questions::Chat
    };
    let now = Timestamp::now().as_second();
    crate::bot_item_notes::notes(&own, status, prompt, questions, now, |item| {
        // With nothing to ask, an item is not called idle.
        crate::cli::automation::store().map_or(true, |store| {
            !crate::cli::running_workers(&store, &item.links).is_empty()
                || !crate::link_facts::active_waits(&store, &item.links).is_empty()
        })
    })
}

/// The notes of the automation results that arrived, for the Home Chat; `/clear` drops them.
fn home_results(bot: &Bot, status: &Path, session: Option<&str>, cleared: bool) -> Option<String> {
    let home = HomeChat::read(&bot.home)?;
    if home.tab.as_deref() != Some(status)
        && (session.is_none() || home.session.as_deref() != session)
    {
        return None;
    }
    let results = ChatResults::new(&bot.home);
    let told = |error: std::io::Error| eprintln!("orcxide: {}: {error}", bot.home.display());
    if cleared {
        results.clear().map_err(told).ok()?;
        return None;
    }
    let notes = results.read_now().map_err(told).ok()?;
    (!notes.is_empty()).then(|| result_preamble(&notes, when))
}

/// What a bot is for, as the list under `@` and the agent that is told of it read it: the start of its `SOUL.md`.
pub fn purpose(bot: &Bot) -> Option<String> {
    let soul = std::fs::read_to_string(bot.home.join("SOUL.md")).ok()?;
    let text = soul_description(&soul)?;
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= PURPOSE {
        return Some(line);
    }
    let kept: String = line.chars().take(PURPOSE - 1).collect();
    Some(format!("{}…", kept.trim_end()))
}

/// What to print for the hook with `input` when what the agent is told names bots with `@`, or chats of theirs: what
/// each is for and how to ask it. `own` is the folder of the bot the agent is, when it is one.
pub fn mentioned(bots: &Bots, own: Option<&str>, input: &str) -> Option<String> {
    mentioned_among(bots, own, input, crate::cli::bot::orca::chat_ids)
}

/// [`mentioned`], with the chats of a bot as `chats` lists them.
fn mentioned_among(
    bots: &Bots,
    own: Option<&str>,
    input: &str,
    chats: impl Fn(&Bot) -> Vec<String>,
) -> Option<String> {
    let payload: Value = serde_json::from_str(input).ok()?;
    let field = |name| payload.get(name).and_then(Value::as_str);
    if field("hook_event_name")? != "UserPromptSubmit" {
        return None;
    }
    let prompt = field("prompt").filter(|p| p.contains('@') || p.contains("](bot-chat:"))?;
    let all = bots.list();
    let members: Vec<(&str, &str)> = all
        .iter()
        .map(|bot| (bot.folder.as_str(), bot.name.as_str()))
        .collect();
    let mut named: Vec<(&Bot, Option<PickedChat>)> = Vec::new();
    for mention in mentions(prompt, &members) {
        let Addressed::Member(folder) = mention.to else {
            continue;
        };
        let bot = all.iter().find(|bot| bot.folder == folder);
        if let Some(bot) = bot.filter(|bot| !bot.settings.paused && own != Some(&bot.folder))
            && !named.iter().any(|(one, _)| one.folder == bot.folder)
        {
            named.push((bot, None));
        }
    }
    for pick in chat_picks(prompt) {
        let bot = all.iter().find(|bot| bot.folder == pick.bot);
        let Some(bot) = bot.filter(|bot| !bot.settings.paused) else {
            continue;
        };
        let notes = ChatNotes::read(&bot.home).unwrap_or_default();
        let chat = if field("session_id") == Some(&pick.chat) {
            PickedChat::Refused("it is this chat")
        } else if notes.removed(&pick.chat) {
            PickedChat::Refused("it was closed")
        } else if chats(bot).contains(&pick.chat) {
            let title = notes.name(&pick.chat).map(str::to_owned);
            PickedChat::Takes {
                id: pick.chat,
                title,
            }
        } else {
            PickedChat::Refused("it isn't one of this bot's chats")
        };
        named.push((bot, Some(chat)));
    }
    let told: Vec<Named> = named
        .into_iter()
        .map(|(bot, chat)| {
            let address = quote(&format!("bot:{}", bot.name));
            (bot.name.as_str(), purpose(bot), address, chat)
        })
        .collect();
    mention_context(&told)
}

/// When a note arrived, as the agent reads it.
fn when(at: i64) -> String {
    Timestamp::from_second(at).map_or_default(|at| {
        TimeZone::system()
            .to_datetime(at)
            .strftime("%F %R")
            .to_string()
    })
}

#[cfg(test)]
mod tests {
    use orcxide_core::{BotNotifications, BotSettings, ResultNote};
    use serde_json::json;

    use super::*;

    #[test]
    fn an_open_chat_is_told_once_that_its_owner_changed_how_it_works() {
        let root = std::env::temp_dir().join(format!("orcxide-work-note-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let mut bots = Bots::new(root.join("bots"));
        let settings = BotSettings {
            agent: "claude".to_owned(),
            model: None,
            effort: None,
            work: orcxide_core::OwnWork::default(),
            directory: None,
            permissions: None,
            project: None,
            paused: false,
            muted: false,
            notifications: BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        };
        let bot = bots.create("scout", settings).expect("bot");
        let status = root.join("status");
        let told = work_words(bots.work_choices());
        let note = |bots: &Bots| work_note(bots, &bot.folder, &status, &told);
        assert_eq!(note(&bots), None);
        bots.set_work_choices(orcxide_core::WorkChoices {
            use_workers: false,
            track_tasks: true,
        });
        let said = note(&bots).expect("told");
        assert!(said.contains("**Do code work yourself:**"), "{said}");
        assert!(!said.contains("Needs you"), "{said}");
        assert_eq!(note(&bots), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_home_chat_reads_the_notes_once_and_no_other_chat_does() {
        let root = std::env::temp_dir().join(format!("orcxide-bot-hook-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bots = Bots::new(root.join("bots"));
        let settings = BotSettings {
            agent: "claude".to_owned(),
            model: None,
            effort: None,
            work: orcxide_core::OwnWork::default(),
            directory: None,
            permissions: None,
            project: None,
            paused: false,
            muted: false,
            notifications: BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        };
        let bot = bots.create("Scout", settings).expect("bot");
        let status = root.join("status-1");
        let prompt = json!({"hook_event_name": "UserPromptSubmit", "session_id": "s1"}).to_string();
        let say = |status: &Path, input: &str| context(&bots, &bot.folder, status, input);
        let results = ChatResults::new(&bot.home);
        let leave = |run: &str| {
            let note = ResultNote {
                run: run.to_owned(),
                automation: "nightly".to_owned(),
                finished: true,
                result: "All is well.".to_owned(),
                ..ResultNote::default()
            };
            results.leave(note).expect("left");
        };
        leave("1");
        // No Home Chat yet.
        assert_eq!(say(&status, &prompt), None);
        let home = HomeChat {
            agent: "claude".to_owned(),
            tab: Some(status.clone()),
            session: None,
        };
        home.write(&bot.home).expect("kept");
        assert_eq!(say(&root.join("status-2"), &prompt), None);
        assert_eq!(say(&status, r#"{"hook_event_name": "PreToolUse"}"#), None);
        let read = say(&status, &prompt).expect("read");
        assert!(read.contains("nightly, finished: All is well.]"), "{read}");
        assert_eq!(say(&status, &prompt), None);
        leave("2");
        let clear = json!({"hook_event_name": "SessionStart", "source": "clear"}).to_string();
        assert_eq!(say(&status, &clear), None);
        assert_eq!(say(&status, &prompt), None);
        assert_eq!(results.notes()[1].seen, orcxide_core::NoteSeen::Cleared);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_message_that_names_a_bot_tells_how_to_ask_it() {
        let root = std::env::temp_dir().join(format!("orcxide-mention-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bots = Bots::new(root.join("bots"));
        let settings = || orcxide_core::BotSettings {
            agent: "claude".to_owned(),
            model: None,
            effort: None,
            work: orcxide_core::OwnWork::default(),
            directory: None,
            permissions: None,
            project: None,
            paused: false,
            muted: false,
            notifications: BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        };
        let scout = bots.create("Scout", settings()).expect("made");
        bots.create("Scout Two", settings()).expect("made");
        std::fs::write(scout.home.join("SOUL.md"), "Watches <the> repository.\n").expect("soul");
        let told = |own, prompt: &str| {
            let input =
                serde_json::json!({"hook_event_name": "UserPromptSubmit", "prompt": prompt});
            mentioned(&bots, own, &input.to_string())
        };
        assert_eq!(
            told(None, "Ask @scout, please").expect("told"),
            "<orcxide_context>Scout is the user's orcxide bot (\"Watches &lt;the&gt; repository.\"). To ask it, run \
             `\"$ORCXIDE_CLI\" orchestration send --to 'bot:Scout' --subject <text> --body <text>`; don't message it \
             unless asked.</orcxide_context>"
        );
        // The longest name is meant, code names no one, and a bot is not told of itself.
        assert!(
            told(None, "@Scout Two go")
                .expect("told")
                .contains("'bot:Scout Two'")
        );
        assert_eq!(told(None, "run `@Scout`"), None);
        assert_eq!(told(Some(&scout.folder), "@Scout"), None);
        assert_eq!(told(None, "no one"), None);
        // A chat that was picked is named with its id, or with why it takes no mail.
        orcxide_core::ChatNotes::close(&scout.home, "s-2").expect("closed");
        let picked = |chat: &str| {
            let words = orcxide_core::bot_chat_token("Scout", "scout", chat);
            let input = serde_json::json!({"hook_event_name": "UserPromptSubmit",
                "session_id": "s-0", "prompt": format!("ask {words}")});
            let chats = |_: &Bot| vec!["s-0".to_owned(), "s-1".to_owned(), "s-2".to_owned()];
            mentioned_among(&bots, None, &input.to_string(), chats).expect("told")
        };
        assert!(picked("s-1").contains("--to 'bot:Scout' --chat s-1 --subject"));
        for (chat, why) in [
            ("s-0", "it is this chat"),
            ("s-2", "it was closed"),
            ("s-3", "it isn't one of this bot's chats"),
        ] {
            let told = picked(chat);
            assert!(told.contains(why) && !told.contains("--chat"), "{told}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
