//! `orcxide bot ...`: the bots that the window lists too.

mod asks;
mod channel;
pub mod chat_apps;
mod connectors;
pub mod github;
mod google_setup;
mod group;
mod import;
mod item;
pub mod look;
mod offer;
pub mod orca;
mod post;
pub mod reply;
mod share;
mod tools;
mod work;

use std::io::Write;
use std::path::{Path, PathBuf};

use orcxide_core::{Bot, BotError, BotSettings, Bots, CardKind, ChatCards};
use serde_json::json;

use super::agent::{self, Context};
use super::usage;
use crate::launch::{bots_of_user, for_bot, grant_secrets};

fn create(
    bots: &Bots,
    automations: Option<&crate::automations::Store>,
    here: &Path,
    name: &str,
    options: &[&str],
) -> Result<Bot, String> {
    let mut template = None;
    let mut chosen = BotSettings {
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
    for pair in options.chunks(2) {
        match *pair {
            ["--agent", agent] => agent.clone_into(&mut chosen.agent),
            ["--model", model] => chosen.model = Some(model.to_owned()),
            ["--cwd", directory] => chosen.directory = Some(super::absolute(here, directory)?),
            ["--template", id] => {
                let found = orcxide_core::Template::with_id(id);
                let unknown = || format!("there is no template {id}: see `orcxide bot templates`");
                template = Some(found.ok_or_else(unknown)?);
            }
            _ => return Err(usage()),
        }
    }
    // What is typed to name it later is a plain name, and nothing that leads elsewhere.
    let plain = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    if name.is_empty() || name.starts_with('-') || !name.chars().all(plain) {
        return Err(format!("{name:?}: a name of letters, digits, - and _"));
    }
    let made = match template {
        Some(template) => {
            crate::bot_template::make(bots, automations, name, chosen, "", template, &[])?
        }
        None => bots.create(name, chosen).map_err(|error| said(&error))?,
    };
    // As those made in the window do. Without one it has the badge of its name, which is no failure.
    Ok(bots.give_a_mascot(&made.folder).unwrap_or(made))
}

fn said(error: &BotError) -> String {
    error.to_string()
}

/// The bots by name, as `bot list` says them.
fn list(bots: &Bots, as_json: bool, out: &mut impl Write) -> Result<(), String> {
    let failed = |error: std::io::Error| error.to_string();
    let mut found = bots.list();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    if as_json {
        let list: Vec<_> = found
            .iter()
            .map(|bot| {
                let settings = &bot.settings;
                json!({"name": bot.name, "agent": settings.agent, "model": settings.model,
                            "directory": settings.directory, "home": bot.home})
            })
            .collect();
        return writeln!(out, "{}", json!(list)).map_err(failed);
    }
    found
        .iter()
        .try_for_each(|bot| writeln!(out, "{}\t{}", bot.name, bot.settings.agent))
        .map_err(failed)
}

fn start(
    bots: &Bots,
    context: &Context,
    name: &str,
    task: Option<&str>,
    out: &mut impl Write,
) -> Result<(), String> {
    let bot = bots.find(name).map_err(|error| said(&error))?;
    let directory = bot
        .settings
        .directory
        .clone()
        .unwrap_or_else(|| bot.home.clone());
    // A bot that starts another is not the owner.
    let owner = std::env::var_os(crate::launch::BOT_VARIABLE).is_none();
    start_told(
        context,
        bots,
        &bot,
        &directory,
        task.map(str::to_owned),
        (owner, Vec::new()),
        out,
    )
}

/// Start the agent of `bot` in `directory`, told what the bot is told in every chat, with `task` to do.
pub(super) fn start_as(
    context: &Context,
    bots: &Bots,
    bot: &Bot,
    directory: &Path,
    task: Option<String>,
    out: &mut impl Write,
) -> Result<(), String> {
    start_told(
        context,
        bots,
        bot,
        directory,
        task,
        (false, Vec::new()),
        out,
    )
}

/// As [`start_as`], with arguments of the agent that come before those of the bot and so stand in their place.
pub(super) fn start_with(
    context: &Context,
    bots: &Bots,
    bot: &Bot,
    directory: &Path,
    task: Option<String>,
    arguments: Vec<String>,
    out: &mut impl Write,
) -> Result<(), String> {
    start_told(context, bots, bot, directory, task, (false, arguments), out)
}

/// As [`start_as`]; a chat that the `owner` starts also gets the secrets the bot was granted.
fn start_told(
    context: &Context,
    bots: &Bots,
    bot: &Bot,
    directory: &Path,
    task: Option<String>,
    (owner, arguments): (bool, Vec<String>),
    out: &mut impl Write,
) -> Result<(), String> {
    agent::start_in(
        context,
        directory,
        &[bot.settings.agent.as_str()],
        |launch| {
            launch.prompt = task;
            launch.arguments.extend(arguments);
            for_bot(launch, bots, bot, false).map_err(|error| said(&error))?;
            if owner {
                grant_secrets(launch, bot);
            }
            // What is not taken as a prompt is given to it as arguments: nothing can be pasted from here.
            if let Some(prompt) = &launch.prompt
                && !launch.prompt_is_argument(prompt)
            {
                launch.arguments.extend(["--".to_owned(), prompt.clone()]);
            }
            Ok(())
        },
        out,
    )
}

/// `channel`: where a bot's results go is for the owner to say.
fn owners_only(
    bots: &Bots,
    here: &Path,
    rest: &[&str],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    if item::Caller::here(bots, here).bot.is_some() {
        return Err("only the owner sets the channels of a bot".to_owned());
    }
    channel::run(bots, rest, as_json, &mut std::io::stdin().lock(), out)
}

/// Take a bot off the list. Its folder stays, so the soul and memory are not lost.
fn remove(bots: &Bots, folder: &str, out: &mut impl Write) -> Result<(), String> {
    let kept = bots.remove(folder).map_err(|error| said(&error))?;
    let now = jiff::Timestamp::now().as_second();
    bots.items().cancel_all(folder, now)?;
    bots.groups().remove_bot(folder)?;
    bots.github().remove(folder)?;
    forget_reach(bots, &kept, folder)?;
    bots.tidies()
        .remove(folder)
        .map_err(|error| error.to_string())?;
    writeln!(out, "its folder stays at {}", kept.display()).map_err(|error| error.to_string())
}

/// Forget what reaches a bot that is deleted, and what it reaches: its chat apps and its apps at Composio.
fn forget_reach(bots: &Bots, kept: &Path, folder: &str) -> Result<(), String> {
    crate::chat_apps::Connections::of_user(bots).forget(kept, folder)?;
    let composio = crate::composio::Store::default();
    crate::composio::forget(crate::composio::api(), &composio, kept, folder)
}

fn act(
    bots: &Bots,
    context: impl FnOnce() -> Result<Context, String>,
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let failed = |error: std::io::Error| error.to_string();
    let find = |name| bots.find(name).map_err(|error| said(&error));
    match words[..] {
        [
            verb @ ("suggest" | "look-around" | "look-guard"),
            ref rest @ ..,
        ] => {
            let caller = item::Caller::here(bots, here).bot;
            look::run(bots, caller.as_ref(), verb, rest, out)
        }
        ["item", ref rest @ ..] => item::run(
            bots,
            item::Caller::here(bots, here),
            here,
            rest,
            as_json,
            out,
        ),
        ["github", ref rest @ ..] => {
            let caller = item::Caller::here(bots, here).bot;
            let gh = crate::github::Gh::program();
            github::act(bots, &gh, caller.as_ref(), here, rest, as_json, out)
        }
        ["group", ref rest @ ..] => {
            let caller = item::Caller::here(bots, here).bot;
            group::run(bots, caller.as_ref(), here, rest, as_json, out)
        }
        ["work", ref rest @ ..] => work::from_here(bots, here, rest, as_json, out),
        ["post", ref rest @ ..] => post::from_here(bots, here, rest, as_json, out),
        ["channel", ref rest @ ..] => owners_only(bots, here, rest, as_json, out),
        ["google-setup", ref rest @ ..] => {
            google_setup::of_user(&item::Caller::here(bots, here), rest, as_json, out)
        }
        ["connectors", ref rest @ ..] => {
            connectors::run(bots, &item::Caller::here(bots, here), rest, out)
        }
        ["tools", ref rest @ ..] => {
            let caller = item::Caller::here(bots, here);
            tools::run(bots, &caller, rest, as_json, out)
        }
        ["share", name, ref options @ ..] => {
            let bot = find(name)?;
            share::share(&bot, &super::automation::store()?, here, options, out)
        }
        [
            "import",
            verb @ ("sources" | "read" | "plan" | "done"),
            ref rest @ ..,
        ] => {
            let caller = item::Caller::here(bots, here);
            let words: Vec<&str> = std::iter::once(verb).chain(rest.iter().copied()).collect();
            import::run(bots, &caller, here, &words, as_json, out)
        }
        ["import", file, ref options @ ..] => {
            let automations = super::automation::store()?;
            share::import(bots, &automations, here, file, options, out)
        }
        ["templates"] => orcxide_core::TEMPLATES
            .iter()
            .try_for_each(|t| writeln!(out, "{}\t{}\t{}", t.id, t.name, t.line))
            .map_err(failed),
        ["create", "--offer", ref options @ ..] => {
            let caller = item::Caller::here(bots, here);
            let resolve = |selector: &str| super::orca::offered_worktree(here, selector);
            offer::run(caller.bot.as_ref(), caller.chat, options, resolve, out)
        }
        ["create", name, ref options @ ..] => {
            let automations = if options.contains(&"--template") {
                Some(super::automation::store()?)
            } else {
                None
            };
            let bot = create(bots, automations.as_ref(), here, name, options)?;
            writeln!(out, "{}", bot.home.display()).map_err(failed)
        }
        ["list"] => list(bots, as_json, out),
        // Its files are edited with any editor.
        ["show", name] => {
            let bot = find(name)?;
            ["bot.toml", "SOUL.md", "MEMORY.md"]
                .iter()
                .try_for_each(|file| writeln!(out, "{}", bot.home.join(file).display()))
                .map_err(failed)
        }
        ["start", name, ref task @ ..] if task.len() <= 1 => {
            start(bots, &context()?, name, task.first().copied(), out)
        }
        ["remove", name] => remove(bots, &find(name)?.folder, out),
        _ => Err(usage()),
    }
}

/// Keep a card for the chat that a command was run from, when that is a chat of a bot. A card that cannot be kept
/// is told of, and what the command did stands.
pub fn card_for_chat(bots: &Bots, here: &Path, card: CardKind) {
    let caller = item::Caller::here(bots, here);
    keep_card(caller.bot.as_ref(), caller.chat, card);
}

fn keep_card(bot: Option<&Bot>, chat: Option<PathBuf>, card: CardKind) {
    let Some((bot, chat)) = bot.zip(chat) else {
        return;
    };
    let now = jiff::Timestamp::now().as_second();
    if let Err(error) = ChatCards::new(&bot.home).add(now, chat, card) {
        eprintln!("orcxide: {error}");
    }
}

pub fn run(
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let bots = bots_of_user().ok_or("HOME is not set")?;
    act(&bots, Context::of_user, here, words, as_json, out)
}

#[cfg(test)]
mod tests {
    use super::act;
    use orcxide_core::Bots;
    use std::path::Path;

    #[test]
    fn a_bot_is_made_listed_and_removed() {
        let root = std::env::temp_dir().join(format!("orcxide-bots-{}", std::process::id()));
        let bots = Bots::new(root.clone());
        let ask = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(|&w| w.to_owned()).collect();
            let mut out = Vec::new();
            let none = || Err("no daemon here".to_owned());
            act(&bots, none, Path::new("/"), &words, false, &mut out)
                .map(|()| String::from_utf8(out).expect("text"))
        };
        assert_eq!(ask(&["list"]).expect("none"), "");
        ask(&["create", "triage", "--agent", "codex"]).expect("create");
        assert!(ask(&["create", "triage"]).is_err());
        assert!(ask(&["create", "../out"]).is_err());
        assert_eq!(ask(&["list"]).expect("one"), "triage\tcodex\n");
        assert!(ask(&["show", "triage"]).expect("files").contains("SOUL.md"));
        // Starting needs a daemon.
        assert_eq!(ask(&["start", "triage"]), Err("no daemon here".to_owned()));
        std::fs::create_dir_all(root.join("mine")).expect("directory");
        assert!(ask(&["remove", "mine"]).is_err());
        assert!(
            ask(&["remove", "triage"])
                .expect("remove")
                .contains("stays")
        );
        assert_eq!(ask(&["list"]).expect("none"), "");
        assert!(root.join("triage/SOUL.md").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }
}
