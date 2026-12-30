//! `orcxide bot tools`: a bot's own tools beside those it gets from the agents of its owner.
//!
//! Ported from Orca's `src/cli/bots/bot-tools.ts` at commit f1b33602821c. Copyright (c) 2026 Lovecast Inc. MIT
//! License: see licenses/orca-MIT.txt.

use std::io::Write;
use std::sync::atomic::AtomicBool;

use orcxide_core::{Bots, CardKind};
use serde_json::json;

use super::item::Caller;
use super::keep_card;
use crate::bot_tool_oauth::{Status, Store};
use crate::{bot_tool_paste, bot_tools};

/// `words` follow `bot tools`; the bot is `--bot`, else the one `caller` that runs this.
pub fn run(
    bots: &Bots,
    from: &Caller,
    words: &[&str],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    // What an agent starts in the place of a tool whose values are kept.
    if let ["serve", home, name] = *words {
        return bot_tools::serve(std::path::Path::new(home), name);
    }
    let (verb, mut options) = match words {
        [verb, rest @ ..] if !verb.starts_with("--") => (*verb, rest.iter()),
        rest => ("list", rest.iter()),
    };
    let caller = from.bot.as_ref().map(|bot| bot.folder.as_str());
    let (mut bot, mut name, mut source) = (caller, None, None);
    while let Some(&option) = options.next() {
        let value = options.next().copied();
        match (option, value) {
            ("--bot", Some(value)) => bot = Some(value),
            ("--name", Some(value)) => name = Some(value),
            ("--source", Some(value)) => source = Some(value),
            _ => {
                return Err(format!(
                    "bot tools: unknown option {option}, or it has no value"
                ));
            }
        }
    }
    let bot = bot.ok_or("Name the bot with --bot.")?;
    let bot = bots.find(bot).map_err(|error| error.to_string())?;
    let failed = |error: std::io::Error| error.to_string();
    let store = Store::of_user(&bot.home);
    match verb {
        "list" => {
            let tools = bot_tools::read(&bot.home)?;
            if as_json {
                return writeln!(out, "{}", json!(tools)).map_err(failed);
            }
            if tools.is_empty() {
                return writeln!(out, "No tools of its own yet.").map_err(failed);
            }
            tools
                .iter()
                .try_for_each(|tool| writeln!(out, "{}  {}", tool.name, bot_tools::detail(tool)))
                .map_err(failed)
        }
        "add" => {
            let source = source.ok_or(
                "Give the server with --source: a URL, a start command, JSON or an mcp add line.",
            )?;
            let added = bot_tool_paste::add(&bot.home, source, name, &[], false)?;
            writeln!(out, "Added {}.", added.names.join(", ")).map_err(failed)?;
            for name in &added.names {
                let card = CardKind::Tool {
                    bot: bot.folder.clone(),
                    name: name.clone(),
                };
                keep_card(from.bot.as_ref(), from.chat.clone(), card);
            }
            let tools = bot_tools::read(&bot.home)?;
            for tool in tools.iter().filter(|t| t.url.is_some()) {
                if added.names.contains(&tool.name) {
                    let name = &tool.name;
                    writeln!(
                        out,
                        "If it needs a sign-in: `orcxide bot tools connect --name {name}`."
                    )
                    .map_err(failed)?;
                }
            }
            if added.variables.is_empty() {
                return Ok(());
            }
            let variables = added.variables.join(", ");
            writeln!(
                out,
                "Set in your environment, values are not kept: {variables}"
            )
            .map_err(failed)
        }
        "connect" => {
            let name = name.ok_or("Name the tool with --name.")?;
            connect(&store, name, out)
        }
        "rm" => {
            let name = name.ok_or("Name the tool with --name.")?;
            let signed_in = bot_tools::sign_ins(&bot.home).contains_key(name);
            if !bot_tools::remove(&bot.home, name)? {
                return Err(format!(
                    "This bot has no tool named {name}. Run `orcxide bot tools` to see its tools."
                ));
            }
            if signed_in {
                store.forget(name)?;
            }
            writeln!(out, "Removed {name}.").map_err(failed)
        }
        _ => Err(format!("bot tools: there is no {verb}")),
    }
}

/// Sign the bot in to the tool `name`, and wait for the browser to come back.
fn connect(store: &Store, name: &str, out: &mut impl Write) -> Result<(), String> {
    let tools = bot_tools::read(&store.home)?;
    let tool = tools.iter().find(|tool| tool.name == name);
    let url = tool
        .and_then(|tool| tool.url.as_deref())
        .ok_or_else(|| format!("This bot has no tool at a URL named {name}."))?;
    let attempt = store.begin(name, url).map_err(|why| why.words())?;
    bot_tools::set_sign_in(&store.home, name, Some(Status::SignedOut))?;
    let failed = |error: std::io::Error| error.to_string();
    writeln!(
        out,
        "Open this page in a browser on this computer and sign in to {name}:\n{}",
        attempt.authorization
    )
    .map_err(failed)?;
    out.flush().map_err(failed)?;
    attempt
        .wait(&AtomicBool::new(false))
        .map_err(|why| why.words())?;
    writeln!(out, "Signed in to {name}.").map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_is_given_to_one_bot_listed_and_removed() {
        let root = std::env::temp_dir().join(format!("orcxide-cli-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bots = Bots::new(root.join("bots"));
        let here = root.join("here");
        std::fs::create_dir_all(&here).expect("directory");
        for name in ["one", "two"] {
            super::super::create(&bots, None, &here, name, &[]).expect("made");
        }
        let ask = |words: &[&str]| {
            let mut out = Vec::new();
            let from = Caller {
                bot: bots.get("one").ok(),
                chat: None,
                store: None,
                gh: Vec::new(),
                chats: None,
            };
            run(&bots, &from, words, false, &mut out)
                .map(|()| String::from_utf8_lossy(&out).into_owned())
        };
        let added = ask(&["add", "--source", "uvx mcp-server-fetch"]).expect("added");
        assert_eq!(added, "Added fetch.\n");
        assert_eq!(ask(&[]).expect("listed"), "fetch  uvx mcp-server-fetch\n");
        assert_eq!(
            ask(&["--bot", "two"]).expect("listed"),
            "No tools of its own yet.\n"
        );
        assert!(ask(&["rm", "--name", "other"]).is_err());
        ask(&["rm", "--name", "fetch"]).expect("removed");
        assert_eq!(ask(&["list"]).expect("none"), "No tools of its own yet.\n");
        let _ = std::fs::remove_dir_all(&root);
    }
}
