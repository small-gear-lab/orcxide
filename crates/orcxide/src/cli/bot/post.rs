// `bot post` follows Orca (https://github.com/stablyai/orca), commit 219953a35e:
//   src/cli/bots/bot-post.ts
//   src/cli/specs/bot-post.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! `orcxide bot post --to owner`: a bot writes first to its owner, in the direct chat of a chat app.

use std::io::{Read as _, Write};
use std::path::Path;

use orcxide_core::{Bot, Bots, redact_secrets};
use serde_json::json;

use crate::chat_apps::{App, Connections};

const USAGE: &str = "bot post --to owner (--text <text> | --text-file <path|->) [--bot <name>]";

/// `words` follow `bot post`, run in `here`.
pub fn from_here(
    bots: &Bots,
    here: &Path,
    words: &[&str],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let caller = super::item::Caller::here(bots, here).bot;
    let connections = Connections::of_user(bots);
    run(bots, &connections, caller, here, words, as_json, out)
}

fn run(
    bots: &Bots,
    connections: &Connections,
    caller: Option<Bot>,
    here: &Path,
    words: &[&str],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let (mut to, mut text, mut file, mut name) = (None, None, None, None);
    for pair in words.chunks(2) {
        match *pair {
            ["--to", value] => to = Some(value),
            ["--text", value] => text = Some(value.to_owned()),
            ["--text-file", value] => file = Some(value),
            ["--bot", value] => name = Some(value),
            _ => return Err(USAGE.to_owned()),
        }
    }
    if !to.is_some_and(|to| to.trim().eq_ignore_ascii_case("owner")) {
        return Err("--to must be owner".to_owned());
    }
    let text = match (text, file) {
        (Some(text), None) => text,
        (None, Some("-")) => {
            let mut text = String::new();
            std::io::stdin()
                .read_to_string(&mut text)
                .map_err(|error| error.to_string())?;
            text
        }
        (None, Some(file)) => {
            let path = here.join(file);
            std::fs::read_to_string(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?
        }
        _ => return Err(USAGE.to_owned()),
    };
    if text.trim().is_empty() {
        return Err("The text is empty.".to_owned());
    }
    let bot = match name {
        Some(name) => bots.find(name).map_err(|error| error.to_string())?,
        None => caller.ok_or("Name the bot with --bot, or run this from the bot\u{2019}s chat.")?,
    };
    let now = jiff::Timestamp::now().as_second();
    let app = connections.post_to_owner(&bot.folder, &redact_secrets(text.trim()), now)?;
    let place = match app {
        App::Telegram => "your Telegram DM",
        App::Lark => "your Feishu / Lark DM",
    };
    if as_json {
        let answer = json!({"status": "queued", "source": app.key(), "place": place});
        return writeln!(out, "{answer}").map_err(|error| error.to_string());
    }
    writeln!(out, "Queued for {place}.").map_err(|error| error.to_string())
}
