// The commands of the items of a bot follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/cli/specs/bot-items.ts
//   src/cli/bots/bot-item-ask-flags.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! `orcxide bot item ...`: what a bot is doing for its owner, written by the bot from its own chat.

use std::fs;
use std::io::{Read as _, Write};
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use orcxide_core::{
    Bot, Bots, Item, ItemChange, ItemQuestion, ItemReply, ItemStatus, Items, link_pull,
};
use serde_json::json;

use crate::automations::Store;
use crate::cli::orchestration::bots::{Sender, reachable, request};
use crate::cli::usage;
use crate::github::Gh;
use crate::status::conversation;

/// The bot that writes, and the file its chat reports in.
#[derive(Debug, Default)]
pub(super) struct Caller {
    pub bot: Option<Bot>,
    pub chat: Option<PathBuf>,
    /// Where the workers that items link are kept.
    pub store: Option<Store>,
    /// The `gh` that says how the pull requests items link are.
    pub gh: Vec<String>,
    /// Says the ids of the chats of a bot.
    pub chats: Option<fn(&Bot) -> Vec<String>>,
}

impl Caller {
    /// The bot that this terminal was started for, else the one in whose home it is.
    pub(super) fn here(bots: &Bots, here: &Path) -> Self {
        let named = std::env::var(crate::launch::BOT_VARIABLE).ok();
        let bot = named
            .and_then(|folder| bots.get(&folder).ok())
            .or_else(|| here.ancestors().find_map(|at| bots.of_home(at)));
        let chat = crate::status::own_file().map(PathBuf::from);
        let store = crate::cli::automation::store().ok();
        let gh = crate::github::Gh::program();
        Self {
            bot,
            chat,
            store,
            gh,
            chats: Some(crate::cli::bot::orca::chat_ids),
        }
    }

    fn chats(&self, bot: &Bot) -> Vec<String> {
        self.chats.map_or_default(|chats| chats(bot))
    }

    fn sending(&self) -> Sender<'_> {
        Sender {
            bot: self.bot.as_ref().map(|bot| bot.folder.as_str()),
            handle: None,
            status_file: self.chat.as_deref(),
        }
    }
}

/// The options of a command, in the order they were given, which tells which `--ask` an `--option` is of.
fn flags(here: &Path, words: &[&str]) -> Result<Vec<(String, String)>, String> {
    let mut words = words.iter();
    let mut found = Vec::new();
    while let Some(word) = words.next() {
        let name = word.strip_prefix("--").ok_or_else(usage)?;
        if name == "multi" || name == "all" || name == "force" || name == "here" {
            found.push((name.to_owned(), String::new()));
            continue;
        }
        let value = *words.next().ok_or_else(usage)?;
        // Each text has a twin that reads a file, or standard input, so that quotes need no escaping.
        let Some(name) = name.strip_suffix("-file") else {
            found.push((name.to_owned(), value.to_owned()));
            continue;
        };
        let text = if value == "-" {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text).map(|_| text)
        } else {
            fs::read_to_string(here.join(value))
        };
        let text = text.map_err(|error| format!("{value}: {error}"))?;
        found.push((name.to_owned(), text));
    }
    Ok(found)
}

/// The question that an `--option` and its like belong to.
fn last<'a>(change: &'a mut ItemChange, name: &str) -> Result<&'a mut ItemQuestion, String> {
    let asked = change.questions.last_mut();
    asked.ok_or_else(|| format!("--{name} goes after the --ask it belongs to"))
}

fn status(name: &str) -> Result<ItemStatus, String> {
    ItemStatus::named(name).ok_or_else(|| {
        "--status takes planned, in-progress, waiting, needs-you, done or canceled".to_owned()
    })
}

/// The change that the options of `add` or `set` describe.
fn described(options: Vec<(String, String)>) -> Result<ItemChange, String> {
    let mut change = ItemChange::default();
    for (name, value) in options {
        match name.as_str() {
            "title" => change.title = Some(value),
            "description" => change.description = Some(value),
            "done-means" => change.done_means = Some(value),
            "status" => change.status = Some(status(&value)?),
            "note" => change.wait = Some(value),
            "reason" => change.reason = Some(value),
            "comment" => change.comment = Some(value),
            "link" => change.links.push(value),
            "ask" => change.questions.push(ItemQuestion {
                prompt: value,
                ..ItemQuestion::default()
            }),
            "option" => {
                let (label, detail) = value.split_once('|').unwrap_or((&value, ""));
                let detail = detail.trim();
                let reply = ItemReply {
                    label: label.trim().to_owned(),
                    detail: (!detail.is_empty()).then(|| detail.to_owned()),
                };
                last(&mut change, &name)?.options.push(reply);
            }
            "recommended" => {
                let question = last(&mut change, &name)?;
                let chosen = value.parse::<usize>().ok();
                let chosen = chosen.filter(|n| (1..=question.options.len()).contains(n));
                let chosen = chosen.ok_or(
                    "--recommended takes the number of an option given before it, counting from 1",
                )?;
                question.recommended = Some(chosen - 1);
            }
            "multi" => last(&mut change, &name)?.multi = true,
            _ => return Err(usage()),
        }
    }
    Ok(change)
}

fn number(word: &str) -> Result<u64, String> {
    word.trim_start_matches('#')
        .parse()
        .map_err(|_| format!("{word:?} is not the number of an item"))
}

fn line(item: &Item) -> String {
    format!("#{}\t{}\t{}", item.number, item.status.name(), item.title)
}

/// The number of the event `name`, as `show` prints it.
fn event_number(name: &str) -> Result<usize, String> {
    name.trim_start_matches('e')
        .parse()
        .map_err(|_| format!("{name:?} is not an event of an item"))
}

/// One item with what happened to it after its event `after`.
fn shown(item: &Item, after: usize) -> String {
    // The title becomes the words of the link, so it can hold no bracket that would end them.
    let words = item.title.replace(['[', ']'], "");
    let mut text = format!("{}\nLink as: [{words}](item:{})", line(item), item.number);
    let parts = [
        ("Description", &item.description),
        ("Done means", &item.done_means),
        ("Waiting on", &item.wait),
    ];
    for (name, value) in parts.iter().filter(|(_, value)| !value.is_empty()) {
        text = format!("{text}\n{name}: {value}");
    }
    text = format!("{text}\nVersion: {}", item.version());
    if item.assigned_owner {
        text = format!("{text}\nAssigned to the owner.");
    }
    for link in &item.links {
        text = format!("{text}\nLink: {link}");
    }
    for (_, question) in item.asked() {
        let options: Vec<&str> = question.options.iter().map(|o| o.label.as_str()).collect();
        text = format!(
            "{text}\nAsked: {} [{}]",
            question.prompt,
            options.join(" / ")
        );
    }
    for (at_event, event) in item.events.iter().enumerate().skip(after) {
        let who = if event.owner { "owner" } else { "bot" };
        let at = Timestamp::from_second(event.at).map_or_default(|at| at.to_string());
        text = format!("{text}\ne{} {at} {who}: {}", at_event + 1, event.text);
        for file in &event.files {
            text = format!("{text}\n  File: {}", file.display());
        }
    }
    text
}

fn json_of(item: &Item) -> serde_json::Value {
    let mut value = json!(item);
    // Where its chat reports is nothing to a reader.
    if let Some(object) = value.as_object_mut() {
        object.remove("chat");
        object.remove("owed");
        object.remove("changes");
        object.insert("version".to_owned(), json!(item.version()));
    }
    value
}

/// How many items a page of `list` has, and at most.
const PAGE: usize = 50;
const PAGE_MOST: usize = 100;

/// Where an item stands in the list, the last changed first.
const fn place(item: &Item) -> (i64, u64) {
    (item.updated, item.number)
}

/// Whether two links name the same thing: also a pull request by its URL and as `pr:owner/repo#n`.
fn same_link(one: &str, other: &str) -> bool {
    one == other || link_pull(one).is_some_and(|pull| link_pull(other) == Some(pull))
}

/// The items after the `cursor` of an earlier page, at most `limit`, and the cursor of the next page.
fn page(
    mut items: Vec<Item>,
    cursor: Option<&str>,
    limit: usize,
) -> Result<(Vec<Item>, Option<String>), String> {
    if let Some(cursor) = cursor {
        let last = cursor
            .split_once(':')
            .and_then(|(updated, number)| Some((updated.parse().ok()?, number.parse().ok()?)));
        let last: (i64, u64) = last.ok_or_else(|| format!("{cursor:?} is not a cursor"))?;
        items.retain(|item| place(item) < last);
    }
    let more = items.len() > limit;
    items.truncate(limit);
    let next = items.last().filter(|_| more).map(place);
    Ok((items, next.map(|(updated, n)| format!("{updated}:{n}"))))
}

fn list(
    bots: &Bots,
    caller: &Caller,
    options: &[(String, String)],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let mut bot = caller.bot.clone();
    let mut wanted = None;
    let mut all = false;
    let (mut link, mut cursor, mut limit, mut of_chat) = (None, None, PAGE, false);
    let mut chat = None;
    for (name, value) in options {
        match name.as_str() {
            "bot" => bot = Some(bots.find(value).map_err(|error| error.to_string())?),
            "status" => {
                let named = value
                    .split(',')
                    .map(status)
                    .collect::<Result<Vec<_>, _>>()?;
                wanted = Some(named);
            }
            "all" => all = true,
            "here" => of_chat = true,
            "chat" => chat = Some(value.strip_prefix("chat:").unwrap_or(value)),
            "link" => link = Some(value.as_str()),
            "cursor" => cursor = Some(value.as_str()),
            "limit" => {
                let wanted = value.parse::<usize>().ok().filter(|n| *n > 0);
                limit = wanted
                    .ok_or("--limit takes a number above 0")?
                    .min(PAGE_MOST);
            }
            _ => return Err(usage()),
        }
    }
    let mut items = bots.items().list().map_err(|error| error.to_string())?;
    items.retain(|item| {
        bot.as_ref().is_none_or(|bot| bot.folder == item.bot)
            && wanted
                .as_ref()
                .map_or_else(|| all || item.status.open(), |w| w.contains(&item.status))
            && link.is_none_or(|link| item.links.iter().any(|l| same_link(l, link)))
            && (!of_chat || item.chat.is_some() && item.chat == caller.chat)
            && chat.is_none_or(|id| {
                let said = item.chat.as_deref().and_then(conversation);
                said.or_else(|| item.session.clone()).as_deref() == Some(id)
            })
    });
    let (items, next) = page(items, cursor, limit)?;
    let written = if as_json {
        let list: Vec<_> = items.iter().map(json_of).collect();
        let mut page = json!({ "items": list });
        if let Some(next) = next {
            page["nextCursor"] = json!(next);
        }
        writeln!(out, "{page}")
    } else {
        let rows = items
            .iter()
            .try_for_each(|item| writeln!(out, "{}", line(item)));
        rows.and_then(|()| next.map_or(Ok(()), |next| writeln!(out, "More: --cursor {next}")))
    };
    written.map_err(|error| error.to_string())
}

fn show(
    items: &orcxide_core::Items,
    id: u64,
    options: &[(String, String)],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let after = match options {
        [] => 0,
        [(name, event)] if name == "after" => event_number(event)?,
        _ => return Err(usage()),
    };
    let all = items.list().map_err(|error| error.to_string())?;
    let item = all.iter().find(|item| item.number == id);
    let item = item.ok_or_else(|| format!("there is no item {id}"))?;
    let written = if as_json {
        writeln!(out, "{}", json_of(item))
    } else {
        writeln!(out, "{}", shown(item, after))
    };
    written.map_err(|error| error.to_string())
}

/// The version that `--expected-version` names.
fn expected(value: &str) -> Result<u64, String> {
    let version = value.parse().ok().filter(|&version| version > 0);
    version.ok_or_else(|| "--expected-version needs a positive integer.".to_owned())
}

/// Give an item to another bot or to the owner.
fn reassign(
    bots: &Bots,
    caller: &Caller,
    id: u64,
    options: Vec<(String, String)>,
    at: i64,
) -> Result<(), String> {
    let mut items = bots.items();
    let (mut to, mut note, mut chat) = (None, None, None);
    for (name, value) in options {
        match name.as_str() {
            "to" => to = Some(value),
            "note" => note = Some(value),
            "chat" => chat = Some(value),
            "expected-version" => items = items.expecting(id, expected(&value)?),
            _ => return Err(usage()),
        }
    }
    let to = to.ok_or_else(usage)?;
    // The owner, outside a chat of a bot, can move any item.
    let from = caller.bot.as_ref().map(|bot| bot.folder.as_str());
    if to == "owner" {
        if chat.is_some() {
            return Err("--chat goes with --to bot:<name>".to_owned());
        }
        return items.assign_owner(from, id, at);
    }
    let to = to
        .strip_prefix("bot:")
        .ok_or("--to takes bot:<name> or owner")?;
    let to = bots.find(to).map_err(|error| error.to_string())?;
    let chat = chat
        .map(|given| {
            reachable(&caller.sending(), &to, Some(&given), |bot| {
                caller.chats(bot)
            })
        })
        .transpose()
        .map_err(|failure| failure.message)?
        .flatten();
    items.reassign(from, id, &to.folder, note.as_deref(), at)?;
    // The version was that of before this write.
    chat.map_or(Ok(()), |chat| bots.items().move_chat(id, chat))
}

/// What a bot is told when it asks on an item.
fn tips_of_asking(bots: &Bots, bot: &str, out: &mut impl Write) -> Result<(), String> {
    tip_to_ask_in_the_chat(bots, bot, out)?;
    tip_of_the_first_question(bots, bot, out)
}

pub(super) fn run(
    bots: &Bots,
    caller: Caller,
    here: &Path,
    words: &[&str],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let items = bots.items();
    let at = Timestamp::now().as_second();
    match words {
        ["list", options @ ..] => list(bots, &caller, &flags(here, options)?, as_json, out),
        ["show", id, options @ ..] => {
            show(&items, number(id)?, &flags(here, options)?, as_json, out)
        }
        ["reassign", id, options @ ..] => {
            reassign(bots, &caller, number(id)?, flags(here, options)?, at)
        }
        [verb, rest @ ..] => {
            let bot = caller
                .bot
                .clone()
                .ok_or("run this from a chat of a bot")?
                .folder;
            if *verb == "add" {
                let id = add(bots, &caller, &bot, flags(here, rest)?, at)?;
                return writeln!(out, "{id}").map_err(|error| error.to_string());
            }
            let [id, rest @ ..] = rest else {
                return Err(usage());
            };
            let id = number(id)?;
            if *verb == "comment" {
                let (text, files) = commented(here, flags(here, rest)?)?;
                if let Some(item) = items
                    .list()
                    .map_err(|error| error.to_string())?
                    .into_iter()
                    .find(|item| {
                        item.number == id
                            && item.bot != bot
                            && item.made_by.as_ref().is_some_and(|(by, _)| *by == bot)
                    })
                {
                    return maker_comment(bots, &caller, &item, &text, &files, at);
                }
                if !files.is_empty() {
                    return items.attach(&bot, id, &text, &files, at);
                }
            }
            let mut options = match *verb {
                "link" => Vec::new(),
                _ => flags(here, rest)?,
            };
            let asked = options.len();
            options.retain(|(name, _)| name != "force");
            let force = options.len() < asked;
            // Why it is closed over work that runs.
            let forced_why = options
                .iter()
                .position(|(name, _)| force && *verb == "done" && name == "reason")
                .map(|at| options.remove(at).1);
            // Only `set` writes over what was read.
            let mut items = items;
            if *verb == "set"
                && let Some(at) = options
                    .iter()
                    .position(|(name, _)| name == "expected-version")
            {
                items = items.expecting(id, expected(&options.remove(at).1)?);
            }
            let mut change = match *verb {
                "set" => described(options)?,
                "link" if !rest.is_empty() => ItemChange {
                    links: rest.iter().map(|&link| link.to_owned()).collect(),
                    ..ItemChange::default()
                },
                "comment" | "done" | "cancel" => closing(verb, options)?,
                _ => return Err(usage()),
            };
            if change.status.is_some_and(|status| !status.open()) {
                let why = forced_why.as_ref().or(change.reason.as_ref());
                if force && why.is_none() {
                    return Err("--force needs --reason".to_owned());
                }
                if !force {
                    let done = change.status == Some(ItemStatus::Done);
                    let gh = crate::github::Gh::new(&caller.gh, here.to_path_buf());
                    open_work(&items, caller.store.as_ref(), &gh, id, done)?;
                }
            }
            change.reason = change.reason.or(forced_why);
            let asks = change.status == Some(ItemStatus::NeedsYou);
            items.set(&bot, id, change, caller.chat, at)?;
            if asks {
                tips_of_asking(bots, &bot, out)?;
            }
            Ok(())
        }
        [] => Err(usage()),
    }
}

/// What a bot whose owner wants questions in the chat is told after it asked on an item, in Orca's words.
const CHAT_TIP: &str = "Posted. Tip: your owner wants questions in the chat, not on items. Ask it there, and set this item back to In progress or close it.";

fn tip_to_ask_in_the_chat(bots: &Bots, folder: &str, out: &mut impl Write) -> Result<(), String> {
    let in_chat = |b: Bot| !b.settings.work.over(bots.work_choices()).track_tasks;
    if bots.get(folder).is_ok_and(in_chat) {
        writeln!(out, "{CHAT_TIP}").map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Make an item: in the caller's chat, or (`--for`, `--chat`) for another bot or another of its own chats, which is
/// asked for it as `send --to bot:` asks.
fn add(
    bots: &Bots,
    caller: &Caller,
    bot: &str,
    mut options: Vec<(String, String)>,
    at: i64,
) -> Result<u64, String> {
    let mut taken = |wanted: &str| {
        let at = options.iter().position(|(name, _)| name == wanted);
        at.map(|at| options.remove(at).1)
    };
    let (target, chat) = (taken("for"), taken("chat"));
    let change = described(options)?;
    let items = bots.items();
    if target.is_none() && chat.is_none() {
        return items.add(bot, change, caller.chat.clone(), at);
    }
    let target = match &target {
        Some(named) => {
            let named = named.strip_prefix("bot:").ok_or("--for takes bot:<name>")?;
            bots.find(named).map_err(|error| error.to_string())?
        }
        None => bots.get(bot).map_err(|error| error.to_string())?,
    };
    let sending = caller.sending();
    let chat = reachable(&sending, &target, chat.as_deref(), |bot| caller.chats(bot))
        .map_err(|failure| failure.message)?;
    let title = change.title.clone().unwrap_or_default();
    let done_means = change.done_means.clone().filter(|done| !done.is_empty());
    let id = items.add_for(
        &target.folder,
        change,
        chat.clone(),
        (bot, caller.chat.clone()),
        at,
    )?;
    let done = done_means.map_or_default(|done| format!("\nDone means: {done}"));
    let body = format!(
        "An item was added for you: \"{title}\".{done}\nRead it with `orcxide bot item show {id}`, then do it and \
         keep the item current."
    );
    let said = (format!("New item: {title}"), body);
    if let Err(failure) = request(bots, &sending, &target, chat, (&said.0, &said.1)) {
        items.unmake(id)?;
        return Err(failure.message);
    }
    Ok(id)
}

/// A comment of the bot that made an item for another: sent to the item's chat as its request, and kept on the item.
fn maker_comment(
    bots: &Bots,
    caller: &Caller,
    item: &Item,
    text: &str,
    files: &[PathBuf],
    at: i64,
) -> Result<(), String> {
    let maker = caller.bot.as_ref().ok_or("run this from a chat of a bot")?;
    if text.trim().is_empty() && files.is_empty() {
        return Err(usage());
    }
    let target = bots.get(&item.bot).map_err(|error| error.to_string())?;
    let chat = item
        .chat
        .as_deref()
        .and_then(conversation)
        .or_else(|| item.session.clone());
    let sending = caller.sending();
    // Never another chat: the comment is about this one's work.
    let chat = reachable(&sending, &target, chat.as_deref(), |bot| caller.chats(bot)).map_err(|failure| {
        if failure.code == "bot_chat_not_found" {
            format!(
                "The chat item {} is in was closed, so nothing was sent. Ask {} with `orcxide orchestration send \
                 --to bot:<name>` instead.",
                item.number, target.name
            )
        } else {
            failure.message
        }
    })?;
    let items = bots.items();
    items.maker_comment(&maker.folder, item.number, text, files, at)?;
    let subject = format!("Comment on item {}: {}", item.number, item.title);
    let named: Vec<String> = files
        .iter()
        .map(|file| file.display().to_string())
        .collect();
    let body = if named.is_empty() {
        text.to_owned()
    } else {
        format!("{text}\nFiles: {}", named.join(", "))
    };
    request(bots, &sending, &target, chat, (&subject, &body)).map_err(|failure| failure.message)
}

/// What a bot is to say to its owner when this is the first question it put on an item for them.
fn tip_of_the_first_question(
    bots: &Bots,
    folder: &str,
    out: &mut impl Write,
) -> Result<(), String> {
    // Only a bot's own chat speaks for it.
    if std::env::var(crate::launch::BOT_VARIABLE).ok().as_deref() != Some(folder) {
        return Ok(());
    }
    let tip = crate::status::own_file().and_then(|file| {
        crate::work_intro::tip(
            bots,
            folder,
            std::path::Path::new(&file),
            crate::work_intro::Topic::Questions,
        )
    });
    if let Some(tip) = tip {
        writeln!(out, "{tip}").map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Refuse to close an item over workers that run for it, as Orca does
/// (`src/main/bots/items/bot-item-close-guard.ts` at commit 1809e79ac12c, Copyright (c) 2026 Lovecast Inc., MIT
/// License: see `licenses/orca-MIT.txt`).
fn open_work(
    items: &Items,
    store: Option<&Store>,
    gh: &Gh,
    number: u64,
    done: bool,
) -> Result<(), String> {
    let all = items.list().map_err(|error| error.to_string())?;
    let item = all.iter().find(|item| item.number == number);
    let Some(item) = item else {
        return Ok(());
    };
    let pulls = crate::link_facts::open_pulls(gh, &item.links);
    let mut blockers: Vec<String> = pulls.iter().map(|pr| format!("- Open PR: {pr}")).collect();
    if let Some(store) = store {
        let workers = crate::cli::running_workers(store, &item.links);
        blockers.extend(workers.iter().map(|w| format!("- Live worker: {w}")));
        let waits = crate::link_facts::active_waits(store, &item.links);
        blockers.extend(waits.iter().map(|w| format!("- Active wait: {w}")));
    }
    if blockers.is_empty() {
        return Ok(());
    }
    let guidance = if done {
        "Wait for this work to finish, or pass `--force --reason '...'` if closing anyway is intentional (for \
         example, a review-only audit on someone else's open PR)."
    } else {
        "Finish or stop this work first, or pass `--force` with `--reason '...'` if dropping it is intentional."
    };
    Err(format!(
        "Item {number} still has open work attached:\n{}\n{guidance}",
        blockers.join("\n")
    ))
}

/// The text and the files of `comment`.
fn commented(
    here: &Path,
    options: Vec<(String, String)>,
) -> Result<(String, Vec<PathBuf>), String> {
    let (mut text, mut files) = (String::new(), Vec::new());
    for (name, value) in options {
        match name.as_str() {
            "text" => text = value,
            "file" => files.push(here.join(value)),
            _ => return Err(usage()),
        }
    }
    Ok((text, files))
}

/// What `comment`, `done` and `cancel` change.
fn closing(verb: &str, options: Vec<(String, String)>) -> Result<ItemChange, String> {
    let mut change = ItemChange {
        status: match verb {
            "done" => Some(ItemStatus::Done),
            "cancel" => Some(ItemStatus::Canceled),
            _ => None,
        },
        ..ItemChange::default()
    };
    for (name, value) in options {
        match (verb, name.as_str()) {
            ("comment", "text") | ("done", "note") => change.comment = Some(value),
            ("cancel", "reason") => change.reason = Some(value),
            _ => return Err(usage()),
        }
    }
    if verb == "comment" && change.comment.is_none() {
        return Err(usage());
    }
    Ok(change)
}

#[cfg(test)]
mod tests {
    use super::{Caller, run};
    use orcxide_core::{BotSettings, Bots, ItemStatus};
    use std::path::Path;

    #[test]
    fn an_item_is_made_for_another_bot_or_chat_and_asked_for_as_a_request() {
        let root = std::env::temp_dir().join(format!("orcxide-item-for-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        let bots = Bots::new(root.join("bots"));
        let made = |name: &str, paused: bool| {
            let settings = BotSettings {
                agent: "claude".to_owned(),
                model: None,
                effort: None,
                work: orcxide_core::OwnWork::default(),
                directory: None,
                permissions: None,
                project: None,
                secret_grants: Vec::new(),
                paused,
                muted: false,
                notifications: orcxide_core::BotNotifications::default(),
                items_stale: None,
            };
            bots.create(name, settings).expect("bot")
        };
        let (scout, fixer) = (made("scout", false), made("fixer", false));
        made("idle", true);
        let ask = |words: &[&str]| {
            let caller = Caller {
                bot: Some(scout.clone()),
                chat: Some(root.join("status-1")),
                store: None,
                gh: vec!["/nonexistent/gh".to_owned()],
                chats: Some(|_| vec!["two".to_owned()]),
            };
            let mut out = Vec::new();
            run(&bots, caller, Path::new("/"), words, false, &mut out)
                .map(|()| String::from_utf8(out).expect("text"))
        };
        let owed = |bot: &orcxide_core::Bot| orcxide_core::ChatResults::new(&bot.home).owed();
        let add = ["add", "--title", "Fix it", "--for", "bot:fixer"];
        assert_eq!(ask(&add).expect("added"), "1\n");
        assert!(owed(&fixer)[0].words.contains("New item: Fix it"));
        let item = bots.items().list().expect("items").remove(0);
        assert_eq!(item.bot, fixer.folder);
        ask(&["comment", "1", "--text", "Today, please."]).expect("commented");
        assert!(owed(&fixer)[1].words.contains("Today, please."));

        // A refused request makes no item.
        let refused = ask(&["add", "--title", "No", "--for", "bot:idle"]).expect_err("paused");
        assert!(refused.contains("is paused"), "{refused}");
        let unknown = ask(&["add", "--title", "No", "--chat", "three"]).expect_err("chat");
        assert!(unknown.contains("has no chat three"), "{unknown}");
        assert_eq!(bots.items().list().expect("items").len(), 1);

        assert_eq!(
            ask(&["add", "--title", "Later", "--chat", "two"]).expect("added"),
            "2\n"
        );
        assert_eq!(
            ask(&["list", "--chat", "chat:two"]).expect("list"),
            "#2\tplanned\tLater\n"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_bot_that_asks_in_the_chat_is_told_so_when_it_asks_on_an_item() {
        let root = std::env::temp_dir().join(format!("orcxide-item-tip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        let mut bots = Bots::new(root.join("bots"));
        let bot = bots
            .create(
                "scout",
                BotSettings {
                    agent: "claude".to_owned(),
                    model: None,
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
                },
            )
            .expect("bot");
        let told = |bots: &Bots| {
            let mut out = Vec::new();
            super::tip_to_ask_in_the_chat(bots, &bot.folder, &mut out).expect("written");
            String::from_utf8(out).expect("text")
        };
        assert_eq!(told(&bots), "");
        bots.set_work_choices(orcxide_core::WorkChoices {
            use_workers: true,
            track_tasks: false,
        });
        assert_eq!(told(&bots), format!("{}\n", super::CHAT_TIP));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_bot_adds_an_item_and_asks_its_owner() {
        let root = std::env::temp_dir().join(format!("orcxide-item-cli-{}", std::process::id()));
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
            notifications: orcxide_core::BotNotifications::default(),
            secret_grants: Vec::new(),
            items_stale: None,
        };
        let bot = bots.create("scout", settings).expect("bot");
        let ask = |from_bot: bool, words: &[&str]| {
            let caller = Caller {
                bot: from_bot.then(|| bot.clone()),
                chat: None,
                store: None,
                gh: vec!["/nonexistent/gh".to_owned()],
                chats: None,
            };
            let mut out = Vec::new();
            run(&bots, caller, Path::new("/"), words, false, &mut out)
                .map(|()| String::from_utf8(out).expect("text"))
        };
        assert!(ask(false, &["add", "--title", "Ship"]).is_err());
        assert_eq!(
            ask(true, &["add", "--title", "Ship"]).expect("added"),
            "1\n"
        );
        assert!(ask(true, &["set", "1", "--option", "Yes"]).is_err());
        let question = [
            "set",
            "#1",
            "--status",
            "needs-you",
            "--comment",
            "The reviewer is out.",
            "--ask",
            "Merge without?",
            "--option",
            "Merge now | today",
            "--option",
            "Wait",
            "--recommended",
            "2",
        ];
        ask(true, &question).expect("asked");
        let item = bots.items().list().expect("read").remove(0);
        assert_eq!(item.status, ItemStatus::NeedsYou);
        assert_eq!(
            item.questions[0].options[0].detail.as_deref(),
            Some("today")
        );
        assert_eq!(item.questions[0].recommended, Some(1));
        assert!(
            ask(false, &["show", "1"])
                .expect("shown")
                .contains("Asked: Merge without? [Merge now / Wait]")
        );
        assert!(ask(true, &["cancel", "1"]).is_err());
        ask(true, &["done", "1", "--note", "Merged."]).expect("done");
        assert_eq!(ask(true, &["list"]).expect("list"), "");
        assert_eq!(
            ask(true, &["list", "--all"]).expect("list"),
            "#1\tdone\tShip\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_list_comes_in_pages_and_links_match_by_the_pull_request() {
        let item = |number, updated| orcxide_core::Item {
            number,
            updated,
            ..orcxide_core::Item::default()
        };
        let items = vec![item(3, 30), item(2, 20), item(1, 10)];
        let (first, next) = super::page(items.clone(), None, 2).expect("page");
        assert_eq!(first.iter().map(|i| i.number).collect::<Vec<_>>(), [3, 2]);
        let (rest, none) = super::page(items.clone(), next.as_deref(), 2).expect("page");
        assert_eq!(rest.iter().map(|i| i.number).collect::<Vec<_>>(), [1]);
        assert_eq!(none, None);
        assert!(super::page(items, Some("x"), 2).is_err());
        assert!(super::same_link(
            "https://github.com/o/r/pull/4",
            "pr:o/r#4"
        ));
        assert!(!super::same_link("pr:o/r#4", "pr:o/r#5"));
    }

    #[test]
    fn closing_over_open_work_is_refused_unless_forced_with_a_reason() {
        let root = std::env::temp_dir().join(format!("orcxide-item-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("automations")).expect("directory");
        let gh = root.join("gh");
        crate::stand_in::write(
            &gh,
            "#!/bin/sh\necho '{\"state\":\"OPEN\",\"isDraft\":true,\"title\":\"t\",\"statusCheckRollup\":[]}'\n",
        );
        std::fs::write(
            root.join("automations/orchestration-state.json"),
            r#"{"dispatches":[{"id":"ctx_1","task_id":"task_1","status":"dispatched"}],
                "tasks":[{"id":"task_1","display_name":"Fix it","spec":""}]}"#,
        )
        .expect("state");
        let bots = Bots::new(root.join("bots"));
        let settings: BotSettings = BotSettings {
            agent: "claude".to_owned(),
            model: None,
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
        };
        let bot = bots.create("scout", settings).expect("bot");
        let ask = |words: &[&str]| {
            let caller = Caller {
                bot: Some(bot.clone()),
                chat: None,
                store: Some(crate::automations::Store::new(root.join("automations"))),
                gh: vec![gh.display().to_string()],
                chats: None,
            };
            let mut out = Vec::new();
            run(&bots, caller, &root, words, false, &mut out)
        };
        ask(&["add", "--title", "Ship", "--link", "dispatch:ctx_1"]).expect("added");
        ask(&["link", "1", "pr:o/r#7"]).expect("linked");
        let refused = ask(&["done", "1"]).expect_err("open work");
        assert!(
            refused.contains("- Live worker: dispatch:ctx_1 (Fix it)"),
            "{refused}"
        );
        assert!(
            refused.contains("- Open PR: o/r#7 (draft) https://github.com/o/r/pull/7"),
            "{refused}"
        );
        assert!(ask(&["cancel", "1", "--reason", "no"]).is_err());
        assert!(ask(&["set", "1", "--status", "done"]).is_err());
        assert!(ask(&["done", "1", "--force"]).is_err(), "no reason");
        let status = || bots.items().list().expect("read")[0].status;
        assert_eq!(status(), ItemStatus::Planned);
        ask(&["done", "1", "--force", "--reason", "A review only."]).expect("forced");
        assert_eq!(status(), ItemStatus::Done);
        let _ = std::fs::remove_dir_all(&root);
    }
}
