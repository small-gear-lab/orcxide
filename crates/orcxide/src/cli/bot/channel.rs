//! `orcxide bot channel`: where a bot's automation can send its results, beside the computer it runs on.

use std::io::{BufRead, Write};

use orcxide_core::Bots;
use serde_json::json;

use crate::result_places::Channels;

/// `words` follow `bot channel`. The address is read from `input`, never taken from the command line.
pub fn run(
    bots: &Bots,
    words: &[&str],
    as_json: bool,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<(), String> {
    const USAGE: &str = "bot channel list --bot X | add --bot X <name> (the address on standard input) | \
         remove --bot X <name> --force";
    let (verb, mut rest) = words.split_first().ok_or(USAGE)?;
    let (mut bot, mut name, mut force) = (None, None, false);
    while let Some((&word, after)) = rest.split_first() {
        rest = after;
        match word {
            "--bot" => {
                let (&value, after) = rest.split_first().ok_or(USAGE)?;
                (bot, rest) = (Some(value), after);
            }
            "--force" => force = true,
            _ if name.is_none() && !word.starts_with('-') => name = Some(word),
            _ => return Err(USAGE.to_owned()),
        }
    }
    let bot = bot.ok_or("Name the bot with --bot.")?;
    let bot = bots.find(bot).map_err(|error| error.to_string())?;
    let channels = Channels::of_user(&bot.home);
    let failed = |error: std::io::Error| error.to_string();
    match (*verb, name) {
        ("list", None) => {
            let names = channels.names();
            if as_json {
                return writeln!(out, "{}", json!(names)).map_err(failed);
            }
            names
                .iter()
                .try_for_each(|name| writeln!(out, "{name}"))
                .map_err(failed)
        }
        ("add", Some(name)) => {
            if channels.names().iter().any(|one| one == name) && !force {
                return Err(format!(
                    "nothing was done. This would be lost: the address kept for {name}. Pass --force to do it anyway."
                ));
            }
            let mut url = String::new();
            input.read_line(&mut url).map_err(failed)?;
            channels.add(name, &url)?;
            writeln!(out, "Added {name}.").map_err(failed)
        }
        ("remove", Some(name)) => {
            if !force {
                return Err(format!(
                    "nothing was done. This would be lost: the address kept for {name}. Pass --force to do it anyway."
                ));
            }
            channels.remove(name)
        }
        _ => Err(USAGE.to_owned()),
    }
}
